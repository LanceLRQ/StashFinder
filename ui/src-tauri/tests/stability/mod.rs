use super::{Backend, Layout, ipc};
use anyhow::{Result, ensure};
use stashfinder_core::{Action, Response, assets, index::SearchRequest};
use stashfinder_store::{
    catalog::Catalog,
    tasks::Tasks,
    volume::{Entry, Object},
};
use std::{
    fs,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{FILETIME, HANDLE},
    System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{GetProcessHandleCount, GetProcessTimes},
    },
};

const FILES: usize = 10_000;

pub(super) fn seed(root: &Path) -> Result<String> {
    let mut catalog = Catalog::open(root)?;
    Tasks::open(root)?.set_enabled(false)?;
    let disk = assets::Observation {
        candidate_id: "fixture".into(),
        disk_number: None,
        model: None,
        disk_bytes: None,
        partition_bytes: None,
        volume_label: None,
        mounts: vec![],
        capacity: None,
        error: None,
        identity: assets::Identity {
            layout: assets::Layout::Gpt {
                disk: "soak".into(),
                partition: "fixture".into(),
            },
            filesystem: Some("NTFS".into()),
            serial: Some(assets::Serial {
                source: "ntfs64".into(),
                value: "fixture".into(),
            }),
        },
    };
    let id = catalog.prepare(&disk, "离线测试盘")?.partition_id;
    catalog.finish(&id)?;
    let mut volume = catalog.open_volume(&catalog.get(&id)?)?;
    let generation = volume.begin_generation()?;
    let mut objects = Vec::new();
    let mut entries = Vec::new();
    for number in 0..=FILES {
        let key = number.to_le_bytes().to_vec();
        objects.push(Object {
            id: key.clone(),
            identity: None,
            source: "path".into(),
            kind: if number == 0 { "folder" } else { "file" }.into(),
            size: Some(number as i64),
            created: None,
            modified: None,
            attributes: 0,
        });
        entries.push(Entry {
            id: key.clone(),
            object: key,
            parent: (number != 0).then(|| 0usize.to_le_bytes().to_vec()),
            name: if number == 0 {
                vec![92]
            } else {
                format!("样本-{number:05}.txt").encode_utf16().collect()
            },
        });
    }
    volume.write_batch(generation, &objects, &entries, &[], None)?;
    volume.complete(generation)?;
    volume.publish_snapshot(generation)?;
    Ok(id)
}

fn sample(backend: &Backend, layout: &Layout, elapsed: Duration, rounds: usize) -> Result<()> {
    let handle = HANDLE(backend.0.as_raw_handle());
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let mut handles = 0;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: The borrowed process owns the handle and all output buffers live through the calls.
    unsafe {
        GetProcessHandleCount(handle, &mut handles)?;
        GetProcessMemoryInfo(
            handle,
            (&raw mut memory).cast(),
            size_of_val(&memory) as u32,
        )?;
        GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)?;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    fn bytes(path: &Path) -> std::io::Result<u64> {
        let mut total = 0;
        if path.try_exists()? {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let meta = entry.metadata()?;
                total += if meta.is_dir() {
                    bytes(&entry.path())?
                } else {
                    meta.len()
                };
            }
        }
        Ok(total)
    }
    eprintln!(
        "{}",
        serde_json::json!({
            "pid":backend.0.id(), "elapsed_ms":elapsed.as_millis(), "rounds":rounds,
            "handles":handles, "private_bytes":memory.PrivateUsage, "working_set":memory.WorkingSetSize,
            "cpu_ms":(ticks(kernel)+ticks(user))/10_000, "index_bytes":bytes(&layout.index)?,
            "local_bytes":bytes(&layout.local)?,
            "tasks_wal_bytes":layout.index.join("tasks.sqlite-wal").metadata().map_or(0, |m| m.len())
        })
    );
    Ok(())
}

async fn query(pipe: &str, text: &str, offset: usize, expected: usize) -> Result<()> {
    let action = Action::SearchStart(SearchRequest {
        text: text.into(),
        names_only: true,
        partitions: vec![],
        filesystem_id: None,
        replaces: None,
        options: Default::default(),
    });
    let Response::SearchStarted(id) = ipc::request(pipe, action).await? else {
        anyhow::bail!("expected search id")
    };
    let start = Instant::now();
    loop {
        let action = Action::SearchBatch {
            id,
            offset,
            limit: 1,
            wait_ms: Some(1000),
        };
        let Response::SearchPage(page) = ipc::request(pipe, action).await? else {
            anyhow::bail!("expected search page")
        };
        ensure!(page.error.is_none(), "{page:?}");
        if page.done {
            assert_eq!(page.unavailable, ["离线测试盘：索引待校验"]);
            assert_eq!(page.total, expected, "{page:?}");
            assert_eq!(page.rows.len(), 1);
            assert!(page.rows[0].needs_validation && !page.rows[0].partial);
            assert_eq!(
                page.rows[0].file.name,
                format!("样本-{:05}.txt", offset + 1)
            );
            break;
        }
        ensure!(start.elapsed() < Duration::from_secs(10), "search timeout");
    }
    assert!(matches!(
        ipc::request(pipe, Action::SearchCancel { id }).await?,
        Response::Accepted
    ));
    Ok(())
}

#[tokio::test]
#[ignore = "stress test with a private copy of the portable executable"]
async fn portable_stability() -> Result<()> {
    let seconds = std::env::var("STASHFINDER_SOAK_SECONDS").map_or(Ok(0), |s| s.parse::<u64>())?;
    let folder = tempfile::Builder::new().prefix("便携 压测").tempdir()?;
    let app = folder.path().join("StashFinder.exe");
    fs::copy(super::portable_executable(), &app)?;
    let layout = Layout::discover(&app)?.unwrap();
    let partition = seed(&layout.index)?;
    fs::create_dir_all(&layout.runtime)?;
    let client = fs::File::create_new(layout.runtime.join("clients.lock"))?;
    client.lock_shared()?;
    let spawn = || -> Result<Backend> {
        Ok(Backend(
            Command::new(&app)
                .args(["--portable-shared", &std::process::id().to_string()])
                .creation_flags(0x08000000)
                .spawn()?,
        ))
    };
    let launch = async || -> Result<Backend> {
        let backend = spawn()?;
        let ready = Instant::now();
        loop {
            let status = ipc::status(&layout.pipe).await?;
            assert_eq!(status.process_id, backend.0.id());
            assert_eq!(status.mode, "portable");
            if status.registered_partitions == 1 {
                break;
            }
            ensure!(ready.elapsed() < Duration::from_secs(10), "catalog timeout");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        query(&layout.pipe, "样本-00001.txt", 0, 1).await?;
        Ok(backend)
    };
    {
        let mut backend = launch().await?;
        ipc::request(
            &layout.pipe,
            Action::PartitionPause {
                partition_id: partition.clone(),
                paused: true,
            },
        )
        .await?;
        backend.0.kill()?;
        backend.0.wait()?;
        assert!(Tasks::open(&layout.index)?.paused(&partition)?);
    }
    let tasks_path = layout.index.join("tasks.sqlite");
    let displaced = layout.index.join("displaced.sqlite");
    fs::rename(&tasks_path, &displaced)?;
    let mut incomplete = spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(exit) = incomplete.0.try_wait()? {
            break exit;
        }
        ensure!(!tasks_path.exists(), "missing task database was recreated");
        ensure!(Instant::now() < deadline, "incomplete library accepted");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(status.code(), Some(1));
    assert!(!tasks_path.exists());
    fs::rename(&displaced, &tasks_path)?;
    let mut backend = launch().await?;
    let start = Instant::now();
    let mut last = start;
    let mut rounds = 0;
    sample(&backend, &layout, start.elapsed(), rounds)?;
    loop {
        query(&layout.pipe, "样本", (rounds * 7919) % FILES, FILES).await?;
        rounds += 1;
        if rounds.is_multiple_of(100) {
            ipc::request(
                &layout.pipe,
                Action::PartitionPause {
                    partition_id: partition.clone(),
                    paused: rounds.is_multiple_of(200),
                },
            )
            .await?;
        }
        let done = if seconds == 0 {
            rounds == 1000
        } else {
            start.elapsed().as_secs() >= seconds
        };
        if done
            || rounds == 1
            || last.elapsed().as_secs() >= 60
            || (seconds == 0 && rounds.is_multiple_of(100))
        {
            sample(&backend, &layout, start.elapsed(), rounds)?;
            last = Instant::now();
        }
        if done {
            break;
        }
        if seconds > 0 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    drop(client);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = backend.0.try_wait()? {
            assert!(status.success());
            break;
        }
        ensure!(Instant::now() < deadline, "backend did not exit");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let tasks = Tasks::open(&layout.index)?;
    assert!(!tasks.enabled()?);
    assert_eq!(tasks.paused(&partition)?, (rounds / 100).is_multiple_of(2));
    Ok(())
}
