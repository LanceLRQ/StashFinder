//! Crash-safe, bounded thumbnail packs. Only catalogued space can be reclaimed.
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub type Key = [u8; 32];
pub struct Source {
    pub partition: String,
    pub filesystem: String,
    pub label: String,
    pub proof: Option<Vec<u8>>,
}
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub used: i64,
    pub allocated: i64,
    pub count: i64,
    pub groups: Vec<Group>,
}
#[derive(Clone, Debug)]
pub struct Group {
    pub partition: String,
    pub filesystem: String,
    pub label: String,
    pub count: i64,
    pub bytes: i64,
}
pub struct Candidate {
    pub key: Key,
    pub proof: Vec<u8>,
    pub bytes: i64,
}
struct Slot {
    pack: i64,
    pos: i64,
    len: i64,
    crc: u32,
}
impl Slot {
    fn row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            pack: row.get(0)?,
            pos: row.get(1)?,
            len: row.get(2)?,
            crc: row.get(3)?,
        })
    }
    fn read(&self, file: &mut File) -> Result<Vec<u8>> {
        ensure!((1..=MAX_IMAGE).contains(&self.len), "缩略图长度异常");
        file.seek(SeekFrom::Start(self.pos as u64))?;
        let mut bytes = vec![0; self.len as usize];
        file.read_exact(&mut bytes)?;
        ensure!(crc32fast::hash(&bytes) == self.crc, "长期缩略图校验失败");
        Ok(bytes)
    }
    fn release(&self, tx: &Connection) -> Result<()> {
        let left: Option<i64> = tx
            .query_row(
                "DELETE FROM holes WHERE pack=?1 AND pos+len=?2 RETURNING len",
                params![self.pack, self.pos],
                |r| r.get(0),
            )
            .optional()?;
        let right: Option<i64> = tx
            .query_row(
                "DELETE FROM holes WHERE pack=?1 AND pos=?2 RETURNING len",
                params![self.pack, self.pos + self.len],
                |r| r.get(0),
            )
            .optional()?;
        let left = left.unwrap_or(0);
        tx.execute(
            "INSERT INTO holes VALUES(?1,?2,?3)",
            params![
                self.pack,
                self.pos - left,
                self.len + left + right.unwrap_or(0)
            ],
        )?;
        tx.execute(
            "UPDATE packs SET used=used-?2 WHERE id=?1",
            params![self.pack, self.len],
        )?;
        Ok(())
    }
}
const MAX_IMAGE: i64 = 8 * 1024 * 1024;
pub struct Library {
    root: PathBuf,
    db: Connection,
    _lock: File,
    block_limit: i64,
}
impl Library {
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root)?;
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("writer.lock"))?;
        lock.try_lock().context("长期缩略图库正在使用")?;
        let db = Connection::open(root.join("catalog.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL;
            PRAGMA synchronous=FULL;
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS packs(id INTEGER PRIMARY KEY, bytes INTEGER NOT NULL DEFAULT 0,used INTEGER NOT NULL DEFAULT 0 CHECK(used BETWEEN 0 AND bytes));
            CREATE TABLE IF NOT EXISTS images(key BLOB PRIMARY KEY,partition TEXT,filesystem TEXT,label TEXT,proof BLOB,pack INTEGER REFERENCES packs(id),pos INTEGER,len INTEGER,crc INTEGER);
            CREATE UNIQUE INDEX IF NOT EXISTS by_location ON images(pack,pos);
            CREATE TABLE IF NOT EXISTS holes(pack INTEGER REFERENCES packs(id) ON DELETE CASCADE,pos INTEGER,len INTEGER,PRIMARY KEY(pack,pos));
            CREATE INDEX IF NOT EXISTS by_len ON holes(len);
            CREATE INDEX IF NOT EXISTS by_end ON holes(pack,pos+len);")?;
        let lib = Self {
            root: root.into(),
            db,
            _lock: lock,
            block_limit: 256 * 1024 * 1024,
        };
        lib.reap()?;
        for (id, bytes, _) in lib.blocks()? {
            let path = lib.path(id);
            if path.metadata().is_ok_and(|m| m.len() > bytes as u64) {
                File::options()
                    .write(true)
                    .open(path)?
                    .set_len(bytes as u64)?;
            }
        }
        Ok(lib)
    }
    fn path(&self, id: i64) -> PathBuf {
        self.root.join(format!("{id:016x}.pack"))
    }
    fn blocks(&self) -> Result<Vec<(i64, i64, i64)>> {
        Ok(self
            .db
            .prepare("SELECT id,bytes,used FROM packs")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
    fn new_pack(&self) -> Result<i64> {
        let id = uuid::Uuid::new_v4().as_u128() as i64;
        // Commit an empty staging record first. Recovery never guesses file ownership by suffix.
        self.db.execute("INSERT INTO packs(id) VALUES(?1)", [id])?;
        File::create_new(self.path(id))?;
        Ok(id)
    }
    fn reap(&self) -> Result<()> {
        for (id, _, used) in self.blocks()? {
            if used != 0 {
                continue;
            }
            match fs::remove_file(self.path(id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            self.db.execute("DELETE FROM packs WHERE id=?1", [id])?;
        }
        Ok(())
    }
    pub fn stats(&self) -> Result<Stats> {
        let mut stats = Stats::default();
        for (_, bytes, used) in self.blocks()? {
            stats.used += used;
            stats.allocated += bytes;
        }
        stats.groups=self.db.prepare("SELECT partition,filesystem,max(label),count(*),sum(len) FROM images GROUP BY partition,filesystem ORDER BY 3,1")?
            .query_map([],|r|Ok(Group{partition:r.get(0)?,filesystem:r.get(1)?,label:r.get(2)?,count:r.get(3)?,bytes:r.get(4)?}))?.collect::<rusqlite::Result<_>>()?;
        stats.count = stats.groups.iter().map(|g| g.count).sum();
        Ok(stats)
    }
    fn slot(db: &Connection, key: &Key) -> Result<Option<Slot>> {
        Ok(db
            .query_row(
                "SELECT pack,pos,len,crc FROM images WHERE key=?1",
                [key],
                Slot::row,
            )
            .optional()?)
    }
    pub fn get(&self, key: &Key) -> Result<Option<Vec<u8>>> {
        Self::slot(&self.db, key)?
            .map(|slot| slot.read(&mut File::open(self.path(slot.pack))?))
            .transpose()
    }
    pub fn put(&mut self, key: &Key, source: &Source, bytes: &[u8], limit: i64) -> Result<bool> {
        let len = bytes.len() as i64;
        ensure!(
            (1..=MAX_IMAGE.min(self.block_limit)).contains(&len),
            "缩略图长度异常"
        );
        let old = Self::slot(&self.db, key)?;
        let blocks = self.blocks()?;
        let used: i64 = blocks.iter().map(|b| b.2).sum();
        if used - old.as_ref().map_or(0, |s| s.len) + len > limit {
            return Ok(false);
        }
        let hole: Option<(i64, i64, i64)> = self
            .db
            .query_row(
                "SELECT pack,pos,len FROM holes WHERE len>=?1 ORDER BY len LIMIT 1",
                [len],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let (pack, pos, space) = if let Some(slot) = hole {
            slot
        } else if let Some(&(id, end, _)) = blocks
            .iter()
            .find(|b| b.2 > 0 && b.1 + len <= self.block_limit)
        {
            (id, end, 0)
        } else {
            (self.new_pack()?, 0, 0)
        };
        let mut file = File::options().write(true).open(self.path(pack))?;
        ensure!(
            file.metadata()?.len() >= (pos + space) as u64,
            "缩略图容器已截断"
        );
        file.seek(SeekFrom::Start(pos as u64))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        let tx = self.db.transaction()?;
        if space != 0 {
            tx.execute(
                "DELETE FROM holes WHERE pack=?1 AND pos=?2",
                params![pack, pos],
            )?;
            if space > len {
                tx.execute(
                    "INSERT INTO holes VALUES(?1,?2,?3)",
                    params![pack, pos + len, space - len],
                )?;
            }
        }
        tx.execute(
            "UPDATE packs SET bytes=max(bytes,?2),used=used+?3 WHERE id=?1",
            params![pack, pos + len, len],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO images VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                key,
                source.partition,
                source.filesystem,
                source.label,
                source.proof,
                pack,
                pos,
                len,
                crc32fast::hash(bytes)
            ],
        )?;
        if let Some(slot) = &old {
            slot.release(&tx)?;
        }
        tx.commit()?;
        if old.is_some() {
            self.reap()?;
        }
        Ok(true)
    }
    pub fn candidates(&self) -> Result<Vec<Candidate>> {
        Ok(self
            .db
            .prepare("SELECT key,proof,len FROM images WHERE proof IS NOT NULL")?
            .query_map([], |r| {
                Ok(Candidate {
                    key: r.get(0)?,
                    proof: r.get(1)?,
                    bytes: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn remove(&mut self, keys: &[Key]) -> Result<()> {
        let tx = self.db.transaction()?;
        for key in keys {
            if let Some(slot) = Self::slot(&tx, key)? {
                tx.execute("DELETE FROM images WHERE key=?1", [key])?;
                slot.release(&tx)?;
            }
        }
        tx.commit()?;
        self.reap()
    }
    pub fn clear(&mut self, group: Option<(&str, &str)>) -> Result<()> {
        if let Some((partition, filesystem)) = group {
            let keys = self
                .db
                .prepare("SELECT key FROM images WHERE partition=?1 AND filesystem=?2")?
                .query_map([partition, filesystem], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<Key>>>()?;
            return self.remove(&keys);
        }
        let tx = self.db.transaction()?;
        tx.execute_batch("DELETE FROM images;DELETE FROM holes;UPDATE packs SET used=0;")?;
        tx.commit()?;
        self.reap()
    }
    pub fn verify(&self) -> Result<i64> {
        let mut failed = 0;
        for (pack, bytes, _) in self.blocks()? {
            let mut file = File::open(self.path(pack))?;
            ensure!(
                file.metadata()?.len() >= bytes as u64,
                "容器 {pack:016x} 已截断"
            );
            let mut rows = self
                .db
                .prepare("SELECT pack,pos,len,crc FROM images WHERE pack=?1 ORDER BY pos")?;
            for slot in rows.query_map([pack], Slot::row)? {
                if slot?.read(&mut file).is_err() {
                    failed += 1;
                }
            }
        }
        Ok(failed)
    }
    pub fn compact(&mut self, idle: bool) -> Result<i64> {
        self.reap()?;
        let mut reclaimed = 0;
        for (id, bytes, used) in self.blocks()? {
            if used == bytes
                || (idle && (bytes - used < 8 * 1024 * 1024 || (bytes - used) * 10 < bytes * 3))
            {
                continue;
            }
            let new = self.new_pack()?;
            let mut src = File::open(self.path(id))?;
            let mut dst = File::options().write(true).open(self.path(new))?;
            let slots = self
                .db
                .prepare("SELECT pack,pos,len,crc,key FROM images WHERE pack=?1 ORDER BY pos")?
                .query_map([id], |r| Ok((Slot::row(r)?, r.get::<_, Key>(4)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let tx = self.db.transaction()?;
            let mut offset = 0;
            for (slot, key) in slots {
                dst.write_all(&slot.read(&mut src)?)?;
                tx.execute(
                    "UPDATE images SET pack=?2,pos=?3 WHERE key=?1",
                    params![key, new, offset],
                )?;
                offset += slot.len;
            }
            ensure!(offset == used, "长期库空间统计不一致");
            dst.sync_all()?;
            drop((src, dst));
            tx.execute(
                "UPDATE packs SET used=?2,bytes=?2 WHERE id=?1",
                params![new, used],
            )?;
            tx.execute("UPDATE packs SET used=0 WHERE id=?1", [id])?;
            tx.execute("DELETE FROM holes WHERE pack=?1", [id])?;
            tx.commit()?;
            self.reap()?;
            reclaimed += bytes - used;
            if idle {
                break;
            }
        }
        Ok(reclaimed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn source(partition: &str) -> Source {
        Source {
            partition: partition.into(),
            filesystem: "fs".into(),
            label: "D:".into(),
            proof: None,
        }
    }

    #[test]
    fn bounded_packs_merge_holes_reuse_and_compact() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Library::open(dir.path())?;
        assert!(Library::open(dir.path()).is_err());
        assert_eq!(db.stats()?.allocated, 0);
        db.block_limit = 15;
        for n in 1..=4 {
            assert!(db.put(
                &[n; 32],
                &source(if n <= 2 { "a" } else { "b" }),
                &[n; 5],
                20
            )?);
        }
        assert!(!db.put(&[5; 32], &source("a"), &[0], 20)?);
        assert_eq!(db.blocks()?.len(), 2);
        db.clear(Some(("a", "fs")))?;
        assert_eq!(db.stats()?.used, 10);
        assert!(db.put(&[6; 32], &source("b"), &[6; 9], 20)?);
        assert_eq!(db.stats()?.allocated, 20);
        assert!(db.put(&[4; 32], &source("b"), &[8; 6], 20)?);
        assert_eq!(db.stats()?.used, 20);
        assert_eq!(db.compact(false)?, 6);
        assert_eq!(db.stats()?.allocated, 20);
        drop(db);
        let mut db = Library::open(dir.path())?;
        assert_eq!(db.get(&[4; 32])?, Some(vec![8; 6]));
        assert_eq!(db.get(&[6; 32])?, Some(vec![6; 9]));
        assert_eq!(db.get(&[1; 32])?, None);
        assert_eq!(db.verify()?, 0);
        db.clear(None)?;
        assert_eq!(db.stats()?.allocated, 0);
        Ok(())
    }
    #[test]
    fn corrupt_record_stops_publish_and_uncommitted_tails_are_discarded() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut db = Library::open(dir.path())?;
        for n in 1..=3 {
            db.put(&[n; 32], &source("a"), &[n; 5], 20)?;
        }
        db.remove(&[[1; 32]])?;
        let path = db.path(db.blocks()?[0].0);
        let mut file = File::options().write(true).open(&path)?;
        file.seek(SeekFrom::Start(5))?;
        file.write_all(&[0])?;
        file.set_len(25)?;
        drop(file);
        assert_eq!(db.verify()?, 1);
        assert!(db.compact(false).is_err());
        drop(db);
        let db = Library::open(dir.path())?;
        assert_eq!(path.metadata()?.len(), 15);
        assert!(db.get(&[2; 32]).is_err());
        assert_eq!(db.get(&[3; 32])?, Some(vec![3; 5]));
        Ok(())
    }
}
