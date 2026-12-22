use anyhow::Result;
use stashfinder_service::library::{self, Change};
use stashfinder_store::{backup, catalog::Catalog, tasks::Tasks};
use stashfinder_windows::storage;
use std::fs;

#[test]
fn switching_waits_for_the_backend_preserves_both_libraries_and_can_roll_back() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path().join("base");
    Catalog::open(&base)?;
    Tasks::open(&base)?.set_enabled(false)?;
    let prefs = br#"{"version":1}"#;
    let package = tmp.path().join("backup");
    backup::create(&base, &package, prefs)?;
    let lock = storage::lock_backend(&base)?;
    assert!(
        library::switch(
            &base,
            Change::Migrate {
                parent: tmp.path(),
                preferences: prefs
            },
            false
        )
        .is_err()
    );
    drop(lock);
    let first = library::switch(
        &base,
        Change::Migrate {
            parent: tmp.path(),
            preferences: prefs,
        },
        false,
    )?;
    assert_eq!(library::resolve(&base, false)?, first);
    assert!(base.join("catalog.sqlite").is_file());
    assert!(!Tasks::open(&first)?.enabled()?);
    Tasks::open(&first)?.set_enabled(true)?;
    assert!(!Tasks::open(&base)?.enabled()?);
    let second = library::switch(
        &base,
        Change::Restore {
            package: &package,
            parent: tmp.path(),
            validate_preferences: |_| Ok(()),
        },
        false,
    )?;
    assert_ne!(first, second);
    assert!(!Tasks::open(&second)?.enabled()?);
    fs::write(package.join("catalog.sqlite"), b"bad")?;
    let before = fs::read_dir(tmp.path())?.count();
    assert!(
        library::switch(
            &base,
            Change::Restore {
                package: &package,
                parent: tmp.path(),
                validate_preferences: |_| Ok(())
            },
            false
        )
        .is_err()
    );
    assert_eq!(library::resolve(&base, false)?, second);
    assert_eq!(fs::read_dir(tmp.path())?.count(), before);
    fs::rename(&second, tmp.path().join("disconnected"))?;
    assert!(library::resolve(&base, false).is_err());
    assert!(!second.exists());
    assert_eq!(library::switch(&base, Change::Rollback, false)?, first);
    assert!(Tasks::open(&library::resolve(&base, false)?)?.enabled()?);
    Ok(())
}

#[test]
fn default_library_does_not_reset_policy_or_registrations_after_partial_loss() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let base = tmp.path();
    assert_eq!(library::resolve(base, false)?, base);
    Catalog::open(base)?;
    // A first launch may stop between catalog and task initialization.
    assert_eq!(library::resolve(base, false)?, base);
    Tasks::open(base)?.set_enabled(false)?;
    let child = base.join("volumes/fixture.sqlite");
    stashfinder_store::volume::Volume::create(&child, "{}")?;
    for name in ["tasks.sqlite", "catalog.sqlite", "volumes"] {
        let path = base.join(name);
        let displaced = base.join("missing");
        fs::rename(&path, &displaced)?;
        assert!(library::resolve(base, false).is_err(), "missing {name}");
        assert!(!path.exists());
        fs::rename(&displaced, &path)?;
        assert_eq!(library::resolve(base, false)?, base);
        assert!(!Tasks::open(base)?.enabled()?);
    }
    Ok(())
}

#[test]
fn a_corrupt_selection_cannot_initialize_a_new_catalog() -> Result<()> {
    let root = tempfile::tempdir()?;
    fs::write(root.path().join("library-location.json"), "{")?;
    assert!(library::resolve(root.path(), false).is_err());
    assert!(!root.path().join("catalog.sqlite").exists());
    Catalog::open(root.path())?;
    Tasks::open(root.path())?;
    fs::write(
        root.path().join("library-location.json"),
        r#"{"version":1}"#,
    )?;
    assert!(library::resolve(root.path(), false).is_err());
    Ok(())
}
