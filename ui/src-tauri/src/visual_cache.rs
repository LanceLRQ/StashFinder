use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use stashfinder_core::file_operations::{ThumbnailProof, ThumbnailTypes};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::PathBuf,
    time::{Duration, SystemTime},
};

pub const DEFAULT_LIMIT: u64 = 2_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(pub(crate) [u8; 32]);
impl Key {
    pub fn new(bytes: &[u8]) -> Self {
        Self(Sha256::digest(bytes).into())
    }
    pub fn thumbnail(proof: &ThumbnailProof, size: u32) -> Result<Self> {
        Ok(Self::new(&serde_json::to_vec(&(
            "v2",
            "thumbnail",
            size,
            proof,
        ))?))
    }
    fn filename(self) -> String {
        let hex: String = self.0.iter().map(|b| format!("{b:02x}")).collect();
        format!("{hex}.png")
    }
    fn from_filename(name: &str) -> Option<Self> {
        let hex = name.strip_suffix(".png")?;
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return None;
        }
        let mut bytes = [0; 32];
        for (index, value) in bytes.iter_mut().enumerate() {
            *value = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).ok()?;
        }
        Some(Self(bytes))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u32,
    #[serde(default = "default_limit")]
    limit_bytes: Option<u64>,
    #[serde(default)]
    thumbnail_types: ThumbnailTypes,
}

fn default_limit() -> Option<u64> {
    Some(DEFAULT_LIMIT)
}

#[derive(Clone, Serialize)]
pub struct Stats {
    pub used_bytes: u64,
    pub limit_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub files: usize,
}
#[derive(Clone, Serialize)]
pub struct Progress {
    pub processed: usize,
    pub total: usize,
    pub used_bytes: u64,
    pub limit_bytes: Option<u64>,
}

// Canonical v2 PNGs can be reviewed after restart without storing any source path.
fn proof_name(proof: &ThumbnailProof) -> Option<String> {
    for id in [&proof.partition_id, &proof.filesystem_id] {
        if id.is_empty()
            || id.len() > 36
            || !id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            return None;
        }
    }
    Some(format!(
        "v2.{}.{}.{}.{}.{}.png",
        proof.partition_id,
        proof.filesystem_id,
        proof.frn,
        proof.base,
        proof
            .version
            .map_or_else(|| "none".into(), |v| v.to_string())
    ))
}
fn parse_proof(name: &str) -> Option<ThumbnailProof> {
    let mut parts = name.strip_prefix("v2.")?.strip_suffix(".png")?.split('.');
    let proof = ThumbnailProof {
        partition_id: parts.next()?.into(),
        filesystem_id: parts.next()?.into(),
        frn: parts.next()?.parse().ok()?,
        base: parts.next()?.parse().ok()?,
        version: match parts.next()? {
            "none" => None,
            v => Some(v.parse().ok()?),
        },
    };
    (proof_name(&proof)?.as_str() == name).then_some(proof)
}
struct Entry {
    name: String,
    proof: Option<ThumbnailProof>,
    bytes: u64,
    touched: SystemTime,
}
pub struct Cache {
    root: PathBuf,
    config: PathBuf,
    settings: Config,
    used: u64,
    entries: HashMap<Key, Entry>,
    clock: SystemTime,
}
impl Cache {
    pub fn open(root: PathBuf, config: PathBuf) -> Result<Self> {
        let settings = match fs::read(&config) {
            Ok(bytes) => {
                let mut stored: Config =
                    serde_json::from_slice(&bytes).context("图片缓存设置损坏，请检查缓存配置")?;
                ensure!(stored.version == 1, "图片缓存设置版本不受支持");
                validate_limit(stored.limit_bytes)?;
                stored.thumbnail_types.normalize()?;
                stored
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config {
                version: 1,
                limit_bytes: default_limit(),
                thumbnail_types: ThumbnailTypes::default(),
            },
            Err(error) => return Err(error).context("无法读取图片缓存设置"),
        };
        fs::create_dir_all(&root).context("无法创建图片缓存目录")?;
        let mut entries = HashMap::new();
        let mut used = 0;
        for item in fs::read_dir(&root)? {
            let item = item?;
            if !item.file_type()?.is_file() {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            let proof = parse_proof(&name);
            let key = if let Some(p) = &proof {
                Key::thumbnail(p, crate::visuals::THUMBNAIL_SIZE)?
            } else if let Some(k) = Key::from_filename(&name) {
                k
            } else {
                continue;
            };
            let metadata = item.metadata()?;
            used += metadata.len();
            entries.insert(
                key,
                Entry {
                    name,
                    proof,
                    bytes: metadata.len(),
                    touched: metadata.modified()?,
                },
            );
        }
        let mut cache = Self {
            root,
            config,
            settings,
            used,
            entries,
            clock: SystemTime::now(),
        };
        if let Some(limit) = cache.settings.limit_bytes {
            cache.trim(limit, |_| {})?;
        }
        Ok(cache)
    }
    pub fn stats(&self) -> Stats {
        Stats {
            used_bytes: self.used,
            limit_bytes: self.settings.limit_bytes,
            free_bytes: self.free_bytes(),
            files: self.entries.len(),
        }
    }
    pub fn free_bytes(&self) -> Option<u64> {
        stashfinder_windows::volumes::available_disk_space(&self.root).ok()
    }
    pub fn thumbnail_types(&self) -> &ThumbnailTypes {
        &self.settings.thumbnail_types
    }
    pub fn get(&mut self, key: Key) -> Result<Option<Vec<u8>>> {
        if !self.entries.contains_key(&key) {
            return Ok(None);
        }
        let path = self.root.join(&self.entries[&key].name);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.used -= self.entries.remove(&key).unwrap().bytes;
                return Ok(None);
            }
            Err(error) => return Err(error).context("无法读取图片缓存"),
        };
        self.clock = SystemTime::now().max(self.clock + Duration::from_micros(1));
        fs::OpenOptions::new()
            .write(true)
            .open(&path)?
            .set_times(fs::FileTimes::new().set_modified(self.clock))?;
        self.entries.get_mut(&key).unwrap().touched = self.clock;
        Ok(Some(bytes))
    }
    pub fn candidates(&self) -> Vec<(Key, ThumbnailProof, u64)> {
        self.entries
            .iter()
            .filter_map(|(key, e)| Some((*key, e.proof.clone()?, e.bytes)))
            .collect()
    }
    #[cfg(test)]
    pub fn put(&mut self, key: Key, bytes: &[u8]) -> Result<bool> {
        self.put_thumbnail(key, bytes, None)
    }
    pub fn put_thumbnail(
        &mut self,
        key: Key,
        bytes: &[u8],
        proof: Option<ThumbnailProof>,
    ) -> Result<bool> {
        let name = proof
            .as_ref()
            .and_then(proof_name)
            .unwrap_or_else(|| key.filename());
        if self
            .settings
            .limit_bytes
            .is_some_and(|limit| bytes.len() as u64 > limit)
        {
            self.remove(key)?;
            return Ok(false);
        }
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        temporary.write_all(bytes)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(self.root.join(&name))
            .map_err(|e| e.error)
            .context("无法保存图片缓存")?;
        if let Some(old) = self.entries.remove(&key) {
            self.used -= old.bytes;
        }
        self.clock = SystemTime::now().max(self.clock + Duration::from_micros(1));
        self.used += bytes.len() as u64;
        self.entries.insert(
            key,
            Entry {
                name,
                proof,
                bytes: bytes.len() as u64,
                touched: self.clock,
            },
        );
        if let Some(limit) = self.settings.limit_bytes {
            self.trim(limit, |_| {})?;
        }
        Ok(true)
    }
    pub fn fits_without_eviction(&self, key: Key, bytes: usize) -> bool {
        let replaced = self.entries.get(&key).map_or(0, |entry| entry.bytes);
        self.settings
            .limit_bytes
            .is_none_or(|limit| self.used - replaced + bytes as u64 <= limit)
    }
    pub fn set_limit(&mut self, limit: Option<u64>, progress: impl FnMut(Progress)) -> Result<()> {
        validate_limit(limit)?;
        self.write_config(Config {
            limit_bytes: limit,
            ..self.settings.clone()
        })?;
        if let Some(limit) = limit {
            self.trim(limit, progress)?;
        }
        Ok(())
    }
    pub fn set_thumbnail_types(&mut self, mut types: ThumbnailTypes) -> Result<()> {
        types.normalize()?;
        self.write_config(Config {
            thumbnail_types: types,
            ..self.settings.clone()
        })
    }
    fn write_config(&mut self, settings: Config) -> Result<()> {
        let parent = self.config.parent().context("缓存配置路径无父目录")?;
        fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        temporary.write_all(&serde_json::to_vec(&settings)?)?;
        temporary.as_file().sync_all()?;
        temporary
            .persist(&self.config)
            .map_err(|e| e.error)
            .context("无法保存图片缓存设置")?;
        self.settings = settings;
        Ok(())
    }
    pub fn clear(&mut self, progress: impl FnMut(Progress)) -> Result<()> {
        self.trim(0, progress)
    }
    pub fn remove(&mut self, key: Key) -> Result<()> {
        if let Some(entry) = self.entries.get(&key) {
            match fs::remove_file(self.root.join(&entry.name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("无法整理图片缓存"),
            }
            self.used -= entry.bytes;
            self.entries.remove(&key);
        }
        Ok(())
    }
    fn trim(&mut self, ceiling: u64, mut progress: impl FnMut(Progress)) -> Result<()> {
        if self.used <= ceiling {
            progress(Progress {
                processed: 0,
                total: 0,
                used_bytes: self.used,
                limit_bytes: self.settings.limit_bytes,
            });
            return Ok(());
        }
        let mut entries: Vec<_> = self
            .entries
            .iter()
            .map(|(key, entry)| (*key, entry.touched))
            .collect();
        entries.sort_unstable_by_key(|(_, touched)| *touched);
        let mut remaining = self.used;
        let victims: Vec<_> = entries
            .into_iter()
            .take_while(|(key, _)| {
                if remaining <= ceiling {
                    return false;
                }
                remaining -= self.entries[key].bytes;
                true
            })
            .map(|(key, _)| key)
            .collect();
        let total = victims.len();
        progress(Progress {
            processed: 0,
            total,
            used_bytes: self.used,
            limit_bytes: self.settings.limit_bytes,
        });
        for (index, key) in victims.into_iter().enumerate() {
            self.remove(key)?;
            progress(Progress {
                processed: index + 1,
                total,
                used_bytes: self.used,
                limit_bytes: self.settings.limit_bytes,
            });
        }
        Ok(())
    }
}
fn validate_limit(limit: Option<u64>) -> Result<()> {
    ensure!(
        limit.is_none_or(|bytes| bytes > 0 && bytes <= 9_007_199_254_740_991),
        "缓存上限必须是可精确表示的正整数字节数"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_proof_survives_restart_and_legacy_entries_stay_unclassified() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Cache::open(dir.path().join("temp"), dir.path().join("config")).unwrap();
        let proof = ThumbnailProof {
            partition_id: "p".into(),
            filesystem_id: "fs".into(),
            frn: u64::MAX,
            base: i64::MIN,
            version: Some(0),
        };
        let key = Key::thumbnail(&proof, 512).unwrap();
        let mut db = open();
        db.put_thumbnail(key, b"test", Some(proof.clone())).unwrap();
        db.put(Key::new(b"old"), b"before").unwrap();
        drop(db);
        let mut db = open();
        assert_eq!(db.candidates(), vec![(key, proof, 4)]);
        db.remove(key).unwrap();
        assert_eq!(open().stats().files, 1);
    }

    #[test]
    fn persisted_unlimited_keeps_preexisting_pngs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("cache");
        let config = temp.path().join("visual-cache.json");
        let key = Key::new(b"phase-one-preview");
        fs::write(&config, br#"{"version":1,"limit_bytes":2000000000}"#).unwrap();
        let mut cache = Cache::open(root.clone(), config.clone()).unwrap();
        assert_eq!(cache.thumbnail_types(), &ThumbnailTypes::default());
        assert_eq!(cache.stats().limit_bytes, Some(DEFAULT_LIMIT));
        let image = stashfinder_windows::visuals::type_icon("existing.png", false, 32).unwrap();
        cache.put(key, &image).unwrap();
        let mut types = ThumbnailTypes {
            videos: false,
            extensions: vec![".JXL, jxl".into()],
            ..Default::default()
        };
        cache.set_thumbnail_types(types.clone()).unwrap();
        cache.set_limit(None, |_| {}).unwrap();
        drop(cache);
        let mut cache = Cache::open(root.clone(), config.clone()).unwrap();
        assert_eq!(cache.stats().limit_bytes, None);
        types.extensions = vec!["jxl".into()];
        assert_eq!(cache.thumbnail_types(), &types);
        assert_eq!(cache.get(key).unwrap().unwrap(), image);
        assert!(cache.fits_without_eviction(Key::new(b"next"), 2_000_000_001));
        cache.clear(|_| {}).unwrap();
        let reopened = Cache::open(root, config).unwrap();
        assert_eq!(reopened.stats().files, 0);
        assert_eq!(reopened.stats().limit_bytes, None);
        assert_eq!(reopened.thumbnail_types(), &types);
    }

    #[test]
    fn maintenance_progress_counts_the_actual_batch_and_remaining_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let mut cache =
            Cache::open(temp.path().join("cache"), temp.path().join("config.json")).unwrap();
        cache.put(Key::new(b"first"), b"123").unwrap();
        cache.put(Key::new(b"second"), b"1234").unwrap();
        cache.put(Key::new(b"third"), b"12345").unwrap();
        let mut events = Vec::new();
        cache
            .set_limit(Some(7), |progress| events.push(progress))
            .unwrap();
        assert_eq!(events.first().unwrap().processed, 0);
        assert_eq!(events.last().unwrap().processed, 2);
        assert_eq!(events.last().unwrap().total, 2);
        assert_eq!(events.last().unwrap().used_bytes, 5);
        events.clear();
        cache.clear(|progress| events.push(progress)).unwrap();
        assert_eq!(events.last().unwrap().processed, 1);
        assert_eq!(events.last().unwrap().total, 1);
        assert_eq!(events.last().unwrap().used_bytes, 0);
    }

    #[test]
    fn byte_limit_lru_restart_and_clear_preserve_configuration_and_other_data() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("cache");
        let config = temp.path().join("config/cache.json");
        let index = temp.path().join("index.sqlite");
        std::fs::write(&index, b"index must survive").unwrap();
        let mut cache = Cache::open(root.clone(), config.clone()).unwrap();
        assert_eq!(cache.stats().limit_bytes, Some(2_000_000_000));
        let a = Key::new(b"a");
        let b = Key::new(b"b");
        cache.put(a, b"first").unwrap();
        cache.put(b, b"second").unwrap();
        assert_eq!(cache.get(a).unwrap().unwrap(), b"first");
        cache.set_limit(Some(6), |_| {}).unwrap();
        assert!(cache.get(b).unwrap().is_none());
        assert_eq!(cache.stats().used_bytes, 5);
        assert!(!cache.put(b, b"too large").unwrap());
        assert_eq!(cache.stats().files, 1);
        drop(cache);
        let mut cache = Cache::open(root, config.clone()).unwrap();
        assert_eq!(cache.stats().limit_bytes, Some(6));
        assert_eq!(cache.get(a).unwrap().unwrap(), b"first");
        cache.clear(|_| {}).unwrap();
        assert_eq!(cache.stats().used_bytes, 0);
        assert_eq!(cache.stats().files, 0);
        assert_eq!(std::fs::read(index).unwrap(), b"index must survive");
        assert!(config.exists());
        assert_eq!(
            Cache::open(cache.root.clone(), config)
                .unwrap()
                .stats()
                .limit_bytes,
            Some(6)
        );
    }

    #[test]
    fn invalid_configuration_is_reported_and_unknown_files_are_not_deleted() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("cache");
        let config = temp.path().join("config.json");
        std::fs::write(&config, b"corrupt").unwrap();
        assert!(Cache::open(root.clone(), config.clone()).is_err());
        assert_eq!(std::fs::read(&config).unwrap(), b"corrupt");
        std::fs::remove_file(&config).unwrap();
        let mut cache = Cache::open(root.clone(), config).unwrap();
        let outside = root.join("unrelated.txt");
        std::fs::write(&outside, b"keep").unwrap();
        cache.put(Key::new(b"known"), b"image").unwrap();
        assert!(cache.set_limit(Some(0), |_| {}).is_err());
        cache.clear(|_| {}).unwrap();
        assert_eq!(std::fs::read(outside).unwrap(), b"keep");
    }

    #[test]
    fn replacement_and_missing_cache_files_keep_byte_accounting_correct() {
        let temp = tempfile::tempdir().unwrap();
        let mut cache =
            Cache::open(temp.path().join("cache"), temp.path().join("config.json")).unwrap();
        let key = Key::new(b"same");
        cache.put(key, b"old").unwrap();
        cache.put(key, b"replacement").unwrap();
        assert_eq!(cache.stats().used_bytes, 11);
        assert_eq!(cache.stats().files, 1);
        assert_eq!(cache.get(key).unwrap().unwrap(), b"replacement");
        std::fs::remove_file(cache.root.join(key.filename())).unwrap();
        assert!(cache.get(key).unwrap().is_none());
        assert_eq!(cache.stats().used_bytes, 0);
    }
}
