use super::*;
use anyhow::Context;
use stashfinder_store::thumbnail_library::{Library, Source, Stats as PackStats};
use std::{
    fs,
    io::{Cursor, Write},
};

pub const GB: i64 = 1_000_000_000;
fn suggested(total: Option<u64>) -> i64 {
    let total = total.unwrap_or_default();
    GB * if total <= 256 << 30 {
        2
    } else if total <= 512 << 30 {
        4
    } else if total <= 1024 << 30 {
        6
    } else {
        8
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    pub limit: i64,
}
#[derive(Clone, Debug)]
pub struct Status {
    pub settings: Settings,
    pub stats: PackStats,
    pub path: PathBuf,
    pub free: Option<u64>,
}
impl Paths {
    pub fn library_root(&self) -> PathBuf {
        self.root.with_file_name("thumbnail-library")
    }
    fn library_config(&self) -> PathBuf {
        self.config.with_file_name("thumbnail-library.json")
    }
    pub fn library_settings(&self) -> Result<Settings> {
        match fs::read(self.library_config()) {
            Ok(bytes) => {
                let settings: Settings =
                    serde_json::from_slice(&bytes).context("长期缩略图库设置损坏")?;
                ensure!(settings.limit > 0, "长期库上限无效");
                Ok(settings)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let total = self
                    .library_root()
                    .ancestors()
                    .find(|p| p.is_dir())
                    .and_then(|dir| stashfinder_windows::volumes::total_disk_space(dir).ok());
                Ok(Settings {
                    enabled: false,
                    limit: suggested(total),
                })
            }
            Err(e) => Err(e.into()),
        }
    }
}
#[derive(Default)]
pub(super) struct Storage {
    checked: bool,
    db: Option<Library>,
}
impl Storage {
    fn existing(&mut self, paths: &Paths) -> Result<Option<&mut Library>> {
        if !self.checked {
            let root = paths.library_root();
            if root.join("catalog.sqlite").try_exists()? {
                self.db = Some(Library::open(&root)?);
            }
            self.checked = true;
        }
        Ok(self.db.as_mut())
    }
}
pub(super) fn valid_png(bytes: &[u8]) -> bool {
    let Ok(mut reader) = png::Decoder::new(Cursor::new(bytes)).read_info() else {
        return false;
    };
    if reader.info().width > 1024 || reader.info().height > 1024 {
        return false;
    }
    reader.output_buffer_size().is_some_and(|size| {
        reader.next_frame(&mut vec![0; size]).is_ok() && reader.finish().is_ok()
    })
}
impl Shared {
    fn storage(&self) -> std::sync::MutexGuard<'_, Storage> {
        self.library.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) fn library_status(&self, paths: &Paths) -> Result<Status> {
        let path = paths.library_root();
        let free = path
            .ancestors()
            .find(|p| p.is_dir())
            .and_then(|p| stashfinder_windows::volumes::available_disk_space(p).ok());
        let stats = self
            .storage()
            .existing(paths)?
            .map(|db| db.stats())
            .transpose()?
            .unwrap_or_default();
        Ok(Status {
            settings: paths.library_settings()?,
            stats,
            path,
            free,
        })
    }
    pub(super) fn configure(&self, paths: &Paths, settings: Settings) -> Result<()> {
        ensure!(
            (1..=9_007_199_254_740_991).contains(&settings.limit),
            "请填写有效的长期库容量上限"
        );
        let mut storage = self.storage();
        if let Some(db) = storage.existing(paths)? {
            ensure!(
                db.stats()?.used <= settings.limit,
                "上限小于已保存的图片，请先清理长期库"
            );
        }
        if !settings.enabled {
            self.ensure_library_idle(false)?;
        }
        let path = paths.library_config();
        let dir = path.parent().context("配置目录无效")?;
        fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec(&settings)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
    fn ensure_library_idle(&self, allow_waiting: bool) -> Result<()> {
        ensure!(
            !self.batch.lock().as_ref().is_some_and(|job| job.permanent
                && !job.state.finished()
                && !(allow_waiting
                    && matches!(
                        job.state,
                        batch::BatchState::Quota | batch::BatchState::Full
                    ))),
            "请先停止长期缩略图任务"
        );
        Ok(())
    }
    pub(super) fn saved(&self, paths: &Paths, key: Key) -> Result<Option<Vec<u8>>> {
        match self.storage().existing(paths)? {
            Some(db) => db.get(&key.0),
            None => Ok(None),
        }
    }
    pub(super) fn temporary(
        &self,
        paths: &Paths,
        row: &VisualRecord,
        size: u32,
    ) -> Result<Option<Vec<u8>>> {
        let key = file_key(row, Kind::Thumbnail, size)?;
        self.cached(paths, |cache| {
            let bytes = cache.get(key)?;
            if bytes.is_none() && row.target.file.thumbnail_proof().is_some() {
                return cache.get(legacy_key(row, Kind::Thumbnail, size)?);
            }
            Ok(bytes)
        })
    }
    pub(super) fn keep(
        &self,
        paths: &Paths,
        row: &VisualRecord,
        bytes: &[u8],
        active: impl Fn() -> bool,
    ) -> Result<batch::Outcome> {
        use batch::Outcome;
        let file = &row.target.file;
        ensure!(
            file.thumbnail_proof().is_some()
                || (file.identity.is_some()
                    && !file.folder
                    && file.size.is_some()
                    && file.modified.is_some()),
            "文件身份或元数据不足，不能长期保存"
        );
        let key = file_key(row, Kind::Thumbnail, THUMBNAIL_SIZE)?;
        let source = Source {
            partition: file.reference.partition_id.clone(),
            filesystem: file.reference.filesystem_id.clone(),
            label: row.target.partition_name.clone(),
            proof: file
                .thumbnail_proof()
                .map(|v| serde_json::to_vec(&v))
                .transpose()?,
        };
        let mut storage = self.storage();
        let settings = paths.library_settings()?;
        ensure!(settings.enabled, "请在设置的「图片缓存」中开启长期保存");
        if !active() {
            return Ok(Outcome::Interrupted);
        }
        if storage.existing(paths)?.is_none() {
            storage.db = Some(Library::open(&paths.library_root())?);
        }
        let db = storage.db.as_mut().unwrap();
        match db.put(&key.0, &source, bytes, settings.limit) {
            Ok(true) => {}
            Ok(false) => return Ok(Outcome::Quota),
            Err(e)
                if e.chain().any(|cause| {
                    cause
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|io| matches!(io.raw_os_error(), Some(39 | 112)))
                }) =>
            {
                return Ok(Outcome::Full);
            }
            Err(e) => return Err(e),
        }
        ensure!(
            db.get(&key.0)?.as_deref() == Some(bytes),
            "转存后校验失败，已保留临时图"
        );
        drop(storage);
        self.cached(paths, |cache| {
            cache.remove(key)?;
            if file.thumbnail_proof().is_some() {
                cache.remove(legacy_key(row, Kind::Thumbnail, THUMBNAIL_SIZE)?)?;
            }
            Ok(())
        })?;
        Ok(Outcome::Saved)
    }
}
pub async fn status(visuals: &Visuals, paths: Paths) -> Result<Status, String> {
    let shared = visuals.0.clone();
    background(move || shared.library_status(&paths)).await
}
pub async fn configure(visuals: &Visuals, paths: Paths, settings: Settings) -> Result<(), String> {
    let shared = visuals.0.clone();
    background(move || shared.configure(&paths, settings)).await
}
pub async fn promote(visuals: &Visuals, paths: Paths, reference: EntryRef) -> Result<(), String> {
    let shared = visuals.0.clone();
    let Response::VisualRecord(row) = crate::runtime::request(Action::FileInspect(reference))
        .await
        .map_err(|e| e.to_string())?
    else {
        return Err("条目已变化".into());
    };
    background(move || {
        let key = file_key(&row, Kind::Thumbnail, THUMBNAIL_SIZE)?;
        let _guard = shared.image_lock(key);
        if shared.saved(&paths, key)?.is_some() {
            return Ok(());
        }
        let bytes = shared
            .temporary(&paths, &row, THUMBNAIL_SIZE)?
            .filter(|b| valid_png(b))
            .context("没有可转存的缩略图，请先预览文件")?;
        ensure!(
            shared.keep(&paths, &row, &bytes, || true)? == batch::Outcome::Saved,
            "长期库已达到上限"
        );
        Ok(())
    })
    .await
}
type Proof = stashfinder_core::file_operations::ThumbnailProof;
#[derive(Clone)]
pub struct Item {
    key: Key,
    proof: Proof,
    bytes: u64,
    permanent: bool,
}
pub enum Operation {
    ClearTemporary,
    Check,
    Compact,
    Clear(Option<(String, String)>),
    Preview,
    Remove(Vec<Item>),
}
pub struct Report {
    pub status: CacheStatus,
    pub changed: bool,
    pub message: String,
    pub confirm: Vec<Item>,
}

impl Shared {
    fn candidates(&self, paths: &Paths) -> Result<(Vec<Item>, usize)> {
        let (mut items, mut total) = self.cached(paths, |cache| {
            Ok((
                cache
                    .candidates()
                    .into_iter()
                    .map(|(key, proof, bytes)| Item {
                        key,
                        proof,
                        bytes,
                        permanent: false,
                    })
                    .collect::<Vec<_>>(),
                cache.stats().files,
            ))
        })?;
        if let Some(db) = self.storage().existing(paths)? {
            total += db.stats()?.count as usize;
            for c in db.candidates()? {
                if let Ok(proof) = serde_json::from_slice::<Proof>(&c.proof)
                    && Key::thumbnail(&proof, THUMBNAIL_SIZE)?.0 == c.key
                {
                    items.push(Item {
                        key: Key(c.key),
                        proof,
                        bytes: c.bytes as u64,
                        permanent: true,
                    });
                }
            }
        }
        items.sort_unstable_by(|a, b| a.proof.partition_id.cmp(&b.proof.partition_id));
        Ok((items, total))
    }
}
async fn review(items: &[Item]) -> Result<(Vec<Item>, usize), String> {
    let mut expired = Vec::new();
    let mut known = 0;
    for group in items.chunk_by(|a, b| a.proof.partition_id == b.proof.partition_id) {
        for chunk in group.chunks(256) {
            let proofs = chunk.iter().map(|it| it.proof.clone()).collect();
            let result = crate::runtime::request(Action::ThumbnailReview(proofs))
                .await
                .map_err(|e| e.to_string())?;
            let Response::ThumbnailReview(outcomes) = result else {
                continue;
            };
            for (item, stale) in chunk.iter().zip(outcomes) {
                if let Some(stale) = stale {
                    known += 1;
                    if stale {
                        expired.push(item.clone());
                    }
                }
            }
        }
    }
    Ok((expired, known))
}
pub async fn maintain(visuals: &Visuals, paths: Paths, op: Operation) -> Result<Report, String> {
    let shared = visuals.0.clone();
    if matches!(op, Operation::ClearTemporary) {
        let status = super::cache_clear(visuals, paths, |_| {}).await?;
        return Ok(Report {
            status,
            changed: true,
            message: "临时浏览缓存已清空。".into(),
            confirm: vec![],
        });
    }
    shared
        .ensure_library_idle(true)
        .map_err(|e| e.to_string())?;
    if matches!(op, Operation::Preview) {
        let (items, total, status) = background(move || {
            let (items, total) = shared.candidates(&paths)?;
            Ok((items, total, shared.status(&paths)?))
        })
        .await?;
        let (confirm, known) = review(&items).await?;
        let bytes: u64 = confirm.iter().map(|i| i.bytes).sum();
        let saved = confirm.iter().filter(|it| it.permanent).count();
        let message = format!(
            "已确认失效 {} 张，其中长期库 {saved} 张、临时缓存 {} 张，共 {bytes} 字节。\r\n无法确认 {} 张，全部保留。",
            confirm.len(),
            confirm.len() - saved,
            total - known
        );
        return Ok(Report {
            changed: false,
            status,
            message,
            confirm,
        });
    }
    let op = if let Operation::Remove(items) = op {
        let (confirmed, _) = review(&items).await?;
        Operation::Remove(confirmed)
    } else {
        op
    };
    background(move || {
        shared.ensure_library_idle(true)?;
        let mut storage = shared.storage();
        let db = storage.existing(&paths)?;
        let changed = matches!(op, Operation::Clear(_) | Operation::Remove(_));
        let message = match op {
            Operation::Remove(items) => {
                if let Some(db) = db {
                    db.remove(
                        &items
                            .iter()
                            .filter(|it| it.permanent)
                            .map(|it| it.key.0)
                            .collect::<Vec<_>>(),
                    )?;
                }
                shared.cached(&paths, |cache| {
                    for item in items.iter().filter(|it| !it.permanent) {
                        cache.remove(item.key)?;
                    }
                    Ok(())
                })?;
                format!("已清理复核后仍失效的 {} 张图片。", items.len())
            }
            Operation::ClearTemporary | Operation::Preview => unreachable!(),
            _ if db.is_none() => "长期库为空。".into(),
            Operation::Check => format!(
                "检查完成，发现 {} 张损坏图片。未删除任何图片。",
                db.unwrap().verify()?
            ),
            Operation::Compact => format!("整理完成，回收 {} 字节。", db.unwrap().compact(false)?),
            Operation::Clear(group) => {
                db.unwrap()
                    .clear(group.as_ref().map(|(p, f)| (p.as_str(), f.as_str())))?;
                "清理完成。剩余空洞可复用，也可通过整理归还磁盘空间。".into()
            }
        };
        drop(storage);
        Ok(Report {
            changed,
            status: shared.status(&paths)?,
            message,
            confirm: vec![],
        })
    })
    .await
}
pub async fn compact_idle(visuals: &Visuals) -> Result<(), String> {
    let shared = visuals.0.clone();
    background(move || {
        if shared.active.load(Ordering::Acquire) == 0
            && shared.waiting.load(Ordering::Acquire) == 0
            && shared.ensure_library_idle(false).is_ok()
            && let Ok(mut storage) = shared.library.try_lock()
            && let Some(db) = &mut storage.db
        {
            db.compact(true)?;
        }
        Ok(())
    })
    .await
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::visuals::tests::{paths, record};
    #[test]
    fn suggested_limit_respects_exact_volume_boundaries() {
        for (gib, gb) in [(256, 2), (512, 4), (1024, 6)] {
            let size = gib * 1024u64.pow(3);
            assert_eq!(suggested(Some(size - 1)), gb * GB);
            assert_eq!(suggested(Some(size)), gb * GB);
            assert_eq!(suggested(Some(size + 1)), (gb + 2) * GB);
        }
        assert_eq!(suggested(None), 2 * GB);
    }
    #[test]
    fn opt_in_does_not_allocate_and_disabled_library_survives_temp_clear() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = paths(&temp);
        let row = record();
        let key = file_key(&row, Kind::Thumbnail, THUMBNAIL_SIZE)?;
        let visuals = Visuals::default();
        let shared = &visuals.0;
        assert!(!shared.library_status(&paths)?.settings.enabled);
        let mut config = Settings {
            enabled: true,
            limit: 1_500_000_000,
        };
        shared.configure(&paths, config)?;
        assert!(!paths.library_root().exists());
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
            encoder.set_color(png::ColorType::Rgb);
            encoder.write_header()?.write_image_data(&[0, 1, 2])?;
        }
        shared.cached(&paths, |cache| cache.put(key, &bytes))?;
        shared.keep(&paths, &row, &bytes, || true)?;
        assert!(shared.cached(&paths, |cache| cache.get(key))?.is_none());
        assert!(
            shared
                .configure(&paths, Settings { limit: 1, ..config })
                .is_err()
        );
        config.enabled = false;
        shared.configure(&paths, config)?;
        assert!(shared.keep(&paths, &row, &bytes, || true).is_err());
        shared.clear(&paths, |_| {})?;
        drop(visuals);
        let restarted = Visuals::default();
        assert_eq!(restarted.0.library_status(&paths)?.settings, config);
        let mut offline = row;
        offline.online = false;
        let image = restarted.0.load_file(
            &paths,
            &offline,
            Kind::Thumbnail,
            96,
            &AtomicBool::new(false),
            &|_| {},
        )?;
        assert!(image.historical && image.data_url.is_some());
        Ok(())
    }
}
