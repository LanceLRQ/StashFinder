use stashfinder_windows::{ipc, portable::Layout};
use std::{
    fs::File,
    os::windows::process::CommandExt,
    process::{Child, Command},
    time::{Duration, Instant},
};

struct Backend(Child);

mod stability;

fn portable_executable() -> std::path::PathBuf {
    std::env::var_os("STASHFINDER_TEST_PORTABLE")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_stashfinder-desktop").into())
        .into()
}

#[tokio::test]
#[ignore = "opens maintenance result dialogs on an interactive Windows desktop"]
async fn portable_maintenance_switches_only_after_exit_and_keeps_the_previous_index()
-> anyhow::Result<()> {
    use stashfinder_service::library::resolve;
    use stashfinder_store::{catalog::Catalog, tasks::Tasks};
    use windows::{
        Win32::{Foundation::WPARAM, UI::WindowsAndMessaging::*},
        core::{PCWSTR, w},
    };
    let folder = tempfile::Builder::new().prefix("目录库 测试").tempdir()?;
    let app = folder.path().join("StashFinder.exe");
    std::fs::copy(portable_executable(), &app)?;
    let layout = Layout::discover(&app)?.unwrap();
    let partition = stability::seed(&layout.index)?;
    std::fs::create_dir_all(&layout.runtime)?;
    let client = File::create_new(layout.runtime.join("clients.lock"))?;
    client.lock_shared()?;
    let mut backend = Backend(
        Command::new(&app)
            .args(["--portable-shared", &std::process::id().to_string()])
            .creation_flags(0x08000000)
            .spawn()?,
    );
    assert_eq!(ipc::status(&layout.pipe).await?.process_id, backend.0.id());
    let launch = |action: &str, paths: &[&std::path::Path]| -> anyhow::Result<Backend> {
        Ok(Backend(
            Command::new(&app)
                .args(["--library-worker", action])
                .args(paths)
                .creation_flags(0x08000000)
                .spawn()?,
        ))
    };
    let finish = |mut child: Backend| -> anyhow::Result<bool> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(exit) = child.0.try_wait()? {
                return Ok(exit.success());
            }
            let mut after = None;
            // SAFETY: Close only the test child's own result message box.
            unsafe {
                while let Ok(hwnd) = FindWindowExW(None, after, w!("#32770"), PCWSTR::null()) {
                    let mut pid = 0;
                    GetWindowThreadProcessId(hwnd, Some(&mut pid));
                    if pid == child.0.id() && IsWindowVisible(hwnd).as_bool() {
                        let mut title = [0; 64];
                        let len = GetWindowTextW(hwnd, &mut title);
                        let name = String::from_utf16_lossy(&title[..len as usize]);
                        if matches!(name.as_str(), "StashFinder" | "StashFinder 目录库") {
                            PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), Default::default())?;
                        }
                        break;
                    }
                    after = Some(hwnd);
                }
            }
            assert!(Instant::now() < deadline, "maintenance did not exit");
            std::thread::sleep(Duration::from_millis(80));
        }
    };
    let parent = folder.path();
    assert!(finish(launch("--library-backup", &[parent])?)?);
    let package = std::fs::read_dir(parent)?
        .flatten()
        .map(|e| e.path())
        .find(|d| d.join("manifest.json").is_file())
        .unwrap();
    ipc::request(
        &layout.pipe,
        stashfinder_core::Action::PartitionPause {
            partition_id: partition.clone(),
            paused: true,
        },
    )
    .await?;
    let migration = launch("--library-migrate", &[parent])?;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(resolve(&layout.index, false)?, layout.index);
    drop(client);
    assert!(finish(migration)?);
    assert!(backend.0.wait()?.success());
    let first = resolve(&layout.index, false)?;
    assert_ne!(first, layout.index);
    assert!(Tasks::open(&first)?.paused(&partition)?);
    assert!(finish(launch("--library-restore", &[&package, parent])?)?);
    let second = resolve(&layout.index, false)?;
    assert_ne!(first, second);
    assert!(!Tasks::open(&second)?.paused(&partition)?);
    for root in [&layout.index, &first, &second] {
        let catalog = Catalog::read(root)?;
        let volume = catalog.open_volume(&catalog.get(&partition)?)?;
        assert_eq!(
            volume.object_count(volume.active_generation()?.unwrap())?,
            10_001
        );
    }
    std::fs::write(package.join("catalog.sqlite"), b"corrupt")?;
    assert!(!finish(launch("--library-restore", &[&package, parent])?)?);
    assert_eq!(resolve(&layout.index, false)?, second);
    assert!(finish(launch("--library-rollback", &[])?)?);
    assert_eq!(resolve(&layout.index, false)?, first);
    assert!(second.join("catalog.sqlite").is_file());
    Ok(())
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn desktop_executable_hosts_the_portable_index_by_itself() {
    exercise_portable_backend(true).await;
}

#[tokio::test]
async fn copying_only_the_executable_starts_a_portable_index() {
    exercise_portable_backend(false).await;
}

async fn exercise_portable_backend(keep_marker: bool) {
    let folder = tempfile::tempdir().unwrap();
    let app = folder.path().join("StashFinder.exe");
    std::fs::copy(portable_executable(), &app).unwrap();
    std::fs::write(folder.path().join("portable.json"), br#"{"version":1}"#).unwrap();
    let layout = Layout::discover(&app).unwrap().unwrap();
    if !keep_marker {
        std::fs::remove_file(folder.path().join("portable.json")).unwrap();
    }
    std::fs::create_dir_all(&layout.runtime).unwrap();
    let client = File::create_new(layout.runtime.join("clients.lock")).unwrap();
    client.lock_shared().unwrap();
    let mut backend = Backend(
        Command::new(&app)
            .args(["--portable-shared", &std::process::id().to_string()])
            .creation_flags(0x08000000)
            .spawn()
            .unwrap(),
    );
    let status = ipc::status(&layout.pipe)
        .await
        .expect("the only executable must host the index");
    assert_eq!(
        (status.mode.as_str(), status.process_id),
        ("portable", backend.0.id())
    );
    assert!(layout.index.join("catalog.sqlite").is_file());
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(exit) = backend.0.try_wait().unwrap() {
            assert!(exit.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the backend outlived its last client"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
