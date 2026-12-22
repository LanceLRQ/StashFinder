use super::*;
use std::process::{Command, Stdio};

fn cursor(next: i64) -> Cursor {
    Cursor {
        journal: vec![7; 8],
        next,
    }
}

fn record(id: u64) -> (Object, Entry) {
    let key = id.to_le_bytes().to_vec();
    let root = id == 1;
    let object = Object {
        id: key.clone(),
        source: "ntfs".into(),
        kind: if root { "folder" } else { "file" }.into(),
        identity: None,
        attributes: if root { 16 } else { 0 },
        size: None,
        created: None,
        modified: None,
    };
    let entry = Entry {
        id: key.clone(),
        object: key,
        parent: (!root).then(|| 1u64.to_le_bytes().to_vec()),
        name: if root {
            vec![92]
        } else {
            format!("文件-{id}").encode_utf16().collect()
        },
    };
    (object, entry)
}

fn replace_file(db: &mut Volume, generation: i64) -> Result<()> {
    let (file, entry) = record(3);
    db.apply_incremental(
        generation,
        Changes {
            pending: std::slice::from_ref(&file.id),
            objects: std::slice::from_ref(&file),
            entries: &[entry],
            removed: &[2u64.to_le_bytes().to_vec()],
            cursor: Some(&cursor(20)),
            replace_links: true,
        },
    )
}

#[test]
fn incremental_commit_survives_full_database_and_process_exit() -> Result<()> {
    const CHILD: &str = "STASHFINDER_TEST_INCREMENTAL_CHILD";
    if let Some(path) = std::env::var_os(CHILD) {
        let mut db = Volume::create(Path::new(&path), "{}")?;
        let generation = db.begin_generation()?;
        let (root, root_path) = record(1);
        let (old, old_path) = record(2);
        db.write_batch(
            generation,
            &[root, old],
            &[root_path, old_path],
            &[],
            Some(&cursor(10)),
        )?;
        db.complete(generation)?;
        db.publish(generation)?;
        let fault = std::env::var("STASHFINDER_TEST_INCREMENTAL_FAULT")?;
        // Inject the fault after the last cursor write, before COMMIT. The small
        // cache forces dirty pages into the WAL even before the transaction ends.
        db.db
            .execute_batch("PRAGMA cache_size=4; CREATE TABLE pressure(data BLOB)")?;
        if fault == "full" {
            let pages: u32 = db.db.query_row("PRAGMA page_count", [], |row| row.get(0))?;
            db.db.pragma_update(None, "max_page_count", pages)?;
        }
        if fault != "committed" {
            db.db.create_scalar_function(
                "stop_writer",
                0,
                rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                |_| -> rusqlite::Result<i32> { std::process::exit(41) },
            )?;
            db.db.execute_batch(
                "CREATE TEMP TRIGGER interrupt AFTER UPDATE OF next_usn ON generations
                BEGIN INSERT INTO pressure VALUES(zeroblob(524288)); SELECT stop_writer(); END;",
            )?;
        }
        if fault == "full" {
            let error = replace_file(&mut db, generation).unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<rusqlite::Error>()
                    .unwrap()
                    .sqlite_error_code(),
                Some(rusqlite::ErrorCode::DiskFull)
            );
            std::process::exit(40);
        }
        replace_file(&mut db, generation)?;
        std::process::exit(42);
    }
    for (fault, exit) in [("full", 40), ("uncommitted", 41), ("committed", 42)] {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("volume.sqlite");
        let status = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "volume::tests::incremental_commit_survives_full_database_and_process_exit",
            ])
            .env(CHILD, &path)
            .env("STASHFINDER_TEST_INCREMENTAL_FAULT", fault)
            .stdout(Stdio::null())
            .status()?;
        assert_eq!(status.code(), Some(exit), "{fault}");
        let mut db = Volume::open(&path)?;
        let generation = db.active_generation()?.unwrap();
        if fault != "committed" {
            assert_eq!(db.cursor(generation)?.unwrap().next, 10);
            assert!(db.has_path(generation, &2u64.to_le_bytes())?);
            assert!(!db.has_path(generation, &3u64.to_le_bytes())?);
            assert!(!db.has_pending_metadata(generation)?);
            replace_file(&mut db, generation)?;
        }
        assert_eq!(db.cursor(generation)?.unwrap().next, 20);
        assert_eq!(db.pending_metadata(generation)?, [3]);
        assert!(!db.has_path(generation, &2u64.to_le_bytes())?);
        assert!(db.has_path(generation, &3u64.to_le_bytes())?);
        db.finish_incremental(generation)?;
        assert_eq!(db.object_count(generation)?, 2);
        assert!(!db.db.prepare("PRAGMA foreign_key_check")?.exists([])?);
    }
    Ok(())
}
