use anyhow::{Result, bail};
use stashfinder_core::search::Query;
use stashfinder_service::scan::{Source, build};
use stashfinder_store::{search::SearchIndex, volume::Volume};
use stashfinder_windows::scan::ScanEntry;
use std::{collections::VecDeque, sync::atomic::AtomicBool};
struct Fixture {
    changes: VecDeque<bool>,
    broken: bool,
    name: String,
}
impl Source for Fixture {
    fn verify(&self) -> Result<()> {
        Ok(())
    }
    fn changed(&mut self) -> Result<bool> {
        Ok(self.changes.pop_front().unwrap_or(false))
    }
    fn enumerate(
        &self,
        relative: &[u16],
        _: &AtomicBool,
        consume: &mut dyn FnMut(&[ScanEntry]) -> Result<()>,
    ) -> Result<()> {
        if self.broken {
            bail!("拒绝访问：test");
        }
        assert!(relative.is_empty());
        consume(&[
            ScanEntry {
                identity: Some(stashfinder_core::file_operations::NativeIdentity {
                    volume: 10,
                    file: 20,
                }),
                name: self.name.encode_utf16().collect(),
                size: Some(0),
                created: None,
                modified: None,
                attributes: 0,
            },
            ScanEntry {
                identity: None,
                name: "junction".encode_utf16().collect(),
                size: None,
                created: None,
                modified: None,
                attributes: 16 | 1024,
            },
        ])
    }
}
fn names(db: &Volume) -> Vec<String> {
    SearchIndex::load(db)
        .unwrap()
        .unwrap()
        .search(
            &Query::parse("", false).unwrap(),
            &[],
            100,
            &AtomicBool::new(false),
        )
        .unwrap()
        .rows
        .into_iter()
        .map(|r| r.name)
        .collect()
}
#[test]
fn scan_reclaims_obsolete_rows_atomically_and_keeps_open_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.sqlite");
    let mut db = Volume::create(&path, "{}").unwrap();
    let mut source = Fixture {
        changes: VecDeque::new(),
        broken: false,
        name: "first.txt".into(),
    };
    let cancel = AtomicBool::new(false);
    build(&mut source, &mut db, &cancel).unwrap();
    let original = SearchIndex::load(&db).unwrap().unwrap();
    let sql = rusqlite::Connection::open(&path).unwrap();
    let count = |table: &str| {
        sql.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    sql.execute_batch(
        "CREATE TRIGGER interrupt BEFORE DELETE ON objects WHEN OLD.generation=1
        BEGIN SELECT RAISE(ABORT, 'cleanup interrupted'); END;",
    )
    .unwrap();
    source.name = "second.txt".into();
    let err = build(&mut source, &mut db, &cancel).unwrap_err();
    assert!(err.to_string().contains("cleanup interrupted"));
    drop(db);
    let mut db = Volume::open(&path).unwrap();
    assert_eq!(db.active_generation().unwrap(), Some(original.generation));
    assert!(names(&db).contains(&"first.txt".into()));
    sql.execute_batch("DROP TRIGGER interrupt").unwrap();
    source.broken = true;
    for _ in 0..4 {
        assert!(build(&mut source, &mut db, &cancel).is_err());
        assert_eq!(count("generations"), 2);
        assert_eq!(count("paths"), 4);
    }
    source.broken = false;
    let mut last = db.index_status().unwrap().generation.unwrap();
    for _ in 0..10 {
        build(&mut source, &mut db, &cancel).unwrap();
        let current = db.active_generation().unwrap().unwrap();
        assert!(current > last);
        last = current;
        assert_eq!(count("generations"), 1);
        assert_eq!(count("paths"), 3);
        assert_eq!(count("objects"), 3);
        assert_eq!(count("native_identity"), 1);
    }
    assert_eq!(count("pragma_foreign_key_check"), 0);
    assert!(names(&db).contains(&"second.txt".into()));
    let first = original
        .search(&Query::parse("first", true).unwrap(), &[], 1, &cancel)
        .unwrap();
    assert_eq!(first.rows[0].path, "first.txt");
}

#[test]
fn scan_replaces_only_after_stable_complete_enumeration_and_preserves_on_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut db = Volume::create(&dir.path().join("v.sqlite"), "{}").unwrap();
    let mut source = Fixture {
        changes: VecDeque::new(),
        broken: false,
        name: "旧.txt".into(),
    };
    build(&mut source, &mut db, &AtomicBool::new(false)).unwrap();
    assert!(names(&db).contains(&"旧.txt".into()));
    let old = db.active_generation().unwrap();
    let object: Vec<u8> = "旧.txt".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert_eq!(
        db.native_identity(old.unwrap(), &object).unwrap(),
        Some(stashfinder_core::file_operations::NativeIdentity {
            volume: 10,
            file: 20
        })
    );
    source.name = "new.txt".into();
    source.broken = true;
    assert!(build(&mut source, &mut db, &AtomicBool::new(false)).is_err());
    assert_eq!(db.active_generation().unwrap(), old);
    assert!(names(&db).contains(&"旧.txt".into()));
    source.broken = false;
    source.changes = VecDeque::from([false, true, false, false]);
    build(&mut source, &mut db, &AtomicBool::new(false)).unwrap();
    assert!(!names(&db).contains(&"旧.txt".into()));
    assert!(names(&db).contains(&"new.txt".into()));
    let stable = db.active_generation().unwrap();
    source.changes = VecDeque::from([true; 8]);
    assert!(build(&mut source, &mut db, &AtomicBool::new(false)).is_err());
    assert_eq!(db.active_generation().unwrap(), stable);
    assert!(build(&mut source, &mut db, &AtomicBool::new(true)).is_err());
}
