use crate::preferences;
use anyhow::{Context, Result, ensure};
use stashfinder_service::library::{self, Change};
use stashfinder_windows::{
    portable::{Layout, Process, is_elevated},
    scm, shell, storage,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    Win32::{Foundation::HWND, UI::WindowsAndMessaging::*},
    core::HSTRING,
};

pub fn display_path(path: &Path) -> String {
    let value = path.to_string_lossy();
    if let Some(local) = value.strip_prefix(r"\\?\")
        && local.as_bytes().get(1) == Some(&b':')
    {
        return local.to_owned();
    }
    value.into_owned()
}

pub fn launch(owner: HWND, flag: &str) -> Result<bool> {
    ensure!(!is_elevated(), "请以普通权限打开目录库维护");
    let program = std::env::current_exe()?;
    let installed = storage::is_installed_program(&program)?;
    ensure!(
        installed || Layout::discover(&program)?.is_some(),
        "请在安装版或完整便携版中管理目录库"
    );
    let mut args = vec!["--library-worker".to_string(), flag.to_string()];
    let title = match flag {
        "--library-backup" => "备份目录库",
        "--library-restore" => "从备份恢复",
        "--library-migrate" => "迁移目录库",
        "--library-rollback" => "回退到上次位置",
        _ => anyhow::bail!("未知目录库操作"),
    };
    if flag == "--library-restore" {
        let Some(package) =
            shell::choose_directory(owner.0 as usize, "选择包含 manifest.json 的备份文件夹")?
        else {
            return Ok(false);
        };
        ensure!(
            package.join("manifest.json").is_file(),
            "未找到备份清单，请选择完整的备份文件夹"
        );
        args.push(package.to_string_lossy().into_owned());
    }
    let backup = flag == "--library-backup";
    if flag != "--library-rollback" {
        let prompt = if backup {
            "选择备份存放位置，将自动新建文件夹"
        } else {
            "选择本地固定磁盘上的位置，将自动新建目录库文件夹"
        };
        let Some(parent) = shell::choose_directory(owner.0 as usize, prompt)? else {
            return Ok(false);
        };
        args.push(parent.to_string_lossy().into_owned());
    }
    let details = match &args[2..] {
        [from, to] => format!("备份文件夹：{from}\n新库位置：{to}"),
        [to] => to.to_owned(),
        _ => "回退后可再次切换到此位置。".to_owned(),
    };
    let message = if backup {
        format!(
            "备份包含文件名、路径和个人设置，不包含原文件。请将备份保存在可信位置。\n\n{details}\n\n开始备份？"
        )
    } else {
        format!(
            "请先退出快速搜索。继续将关闭主窗口，停止后台写入并切换整套目录库。原库保留，两边的更改不会合并。\n\n{details}\n\n确认{title}？"
        )
    };
    // SAFETY: The optional owner is the live workspace. Both strings outlive the dialog.
    if unsafe {
        MessageBoxW(
            (!owner.0.is_null()).then_some(owner),
            &HSTRING::from(message),
            &HSTRING::from(title),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    } != IDYES
    {
        return Ok(false);
    }
    if installed {
        Ok(Process::launch_elevated(&program, &args)?.is_some())
    } else {
        std::process::Command::new(program).args(args).spawn()?;
        Ok(true)
    }
}

pub fn worker(args: &[String]) -> Result<()> {
    let operation = match args {
        [flag, parent] if flag == "--library-backup" => Operation::Backup(Path::new(parent)),
        [flag, parent] if flag == "--library-migrate" => Operation::Migrate(Path::new(parent)),
        [flag, package, parent] if flag == "--library-restore" => {
            Operation::Restore(Path::new(package), Path::new(parent))
        }
        [flag] if flag == "--library-rollback" => Operation::Rollback,
        _ => anyhow::bail!("无效的目录库维护参数"),
    };
    let program = std::env::current_exe()?;
    let (base, config, protected) = if let Some(layout) = Layout::discover(&program)? {
        ensure!(!is_elevated(), "请以普通权限维护便携版");
        if matches!(operation, Operation::Restore(..)) {
            std::fs::create_dir_all(&layout.index)?;
        }
        (layout.index, layout.config, false)
    } else {
        ensure!(
            storage::is_installed_program(&program)? && is_elevated(),
            "请通过安装版申请目录库维护权限"
        );
        let base = storage::program_data()?.join("StashFinder");
        storage::use_admin_file_owner()?;
        storage::validate_service_root(&base)?;
        let owner = std::fs::read_to_string(base.join("owner.sid"))?;
        let paths = storage::desktop_data_directories(owner.trim())?;
        let config = paths.get(1).context("无法确定安装账户的设置目录")?.clone();
        (base, config, true)
    };
    let message = match operation {
        Operation::Backup(_) => "正在备份目录库并校验文件…",
        Operation::Migrate(_) => "正在等待后台退出、复制并校验目录库…",
        Operation::Restore(..) => "正在等待后台退出、校验并恢复备份…",
        Operation::Rollback => "正在等待后台退出并检查上次使用的目录库…",
    };
    let backup = matches!(operation, Operation::Backup(_));
    let run = || {
        if !backup {
            let deadline = Instant::now() + Duration::from_secs(15);
            while let Err(error) = storage::lock_backend(&base) {
                if Instant::now() >= deadline
                    || error.downcast_ref::<std::fs::TryLockError>().is_none()
                {
                    return Err(error.context("请退出主窗口和快速搜索后重试，未切换目录库"));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        execute(&base, &config, protected, operation)
    };
    let selected = shell::with_progress(message, || {
        if !backup && protected && scm::registered()? {
            scm::with_stopped_service(run)
        } else {
            run()
        }
    })?;
    let label = if backup {
        "备份完成"
    } else {
        "目录库已切换，请重新打开 StashFinder"
    };
    let text = format!("{label}\n\n{}", display_path(&selected));
    // SAFETY: This standalone maintenance process has no owner window.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(text),
            &HSTRING::from("StashFinder 目录库"),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
    }
    Ok(())
}

enum Operation<'a> {
    Backup(&'a Path),
    Restore(&'a Path, &'a Path),
    Migrate(&'a Path),
    Rollback,
}

fn execute(
    base: &Path,
    config: &Path,
    protected: bool,
    operation: Operation<'_>,
) -> Result<PathBuf> {
    let settings = |root: &Path| -> Result<Vec<u8>> {
        let mut path = preferences::profile_path(config, root);
        if library::profile_id(root).is_some() && !path.try_exists()? {
            path = root.join("preferences.json");
            ensure!(path.is_file(), "新目录库缺少初始设置");
        }
        Ok(serde_json::to_vec_pretty(&preferences::read(&path)?)?)
    };
    match operation {
        Operation::Backup(parent) => {
            let root = library::resolve(base, protected)?;
            let directory = parent.canonicalize()?;
            ensure!(
                !directory.starts_with(base.canonicalize()?)
                    && !directory.starts_with(root.canonicalize()?),
                "备份不能保存在目录库内部"
            );
            let stamp = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
            let path = parent.join(format!(
                "StashFinder-备份-{}",
                stamp.format("%Y%m%d-%H%M%S-%3fZ")
            ));
            stashfinder_store::backup::create(&root, &path, &settings(&root)?)?;
            Ok(path)
        }
        Operation::Migrate(parent) => {
            let root = library::resolve(base, protected)?;
            library::switch(
                base,
                Change::Migrate {
                    parent,
                    preferences: &settings(&root)?,
                },
                protected,
            )
        }
        Operation::Restore(package, parent) => library::switch(
            base,
            Change::Restore {
                package,
                parent,
                validate_preferences: |file| preferences::read(file).map(drop),
            },
            protected,
        ),
        Operation::Rollback => library::switch(base, Change::Rollback, protected),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{Preferences, ThemeMode};
    use stashfinder_store::{catalog::Catalog, tasks::Tasks};

    #[test]
    fn library_transfer_preserves_user_edits_and_restores_bookmarks_and_original_profile()
    -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("index");
        let config = dir.path().join("config");
        Catalog::open(&base)?;
        Tasks::open(&base)?;
        let original = config.join("preferences.json");
        let saved: Preferences = serde_json::from_value(serde_json::json!({
            "version":1,"collapsed":false,"start_page":"overview","include_path":true,
            "search_bookmarks":[{"id":"a-1","name":"离线文档","query":{"text":"report","names_only":true,"options":{}}}]
        }))?;
        preferences::write(&original, &saved)?;
        let transfer = |op| execute(&base, &config, false, op);
        let package = transfer(Operation::Backup(dir.path()))?;
        preferences::write(&original, &Preferences::default())?;
        let restored = transfer(Operation::Restore(&package, dir.path()))?;
        let seed = std::fs::read_to_string(restored.join("preferences.json"))?;
        let profile = preferences::initialize_profile(&config, &restored, Some(&seed))?;
        assert_eq!(preferences::read(&profile)?, saved);
        let edited = Preferences {
            theme: ThemeMode::Dark,
            ..saved
        };
        preferences::write(&profile, &edited)?;
        preferences::initialize_profile(&config, &restored, Some(&seed))?;
        let migrated = transfer(Operation::Migrate(dir.path()))?;
        assert_eq!(
            preferences::read(&migrated.join("preferences.json"))?,
            edited
        );
        assert_eq!(transfer(Operation::Rollback)?, restored);
        assert_eq!(preferences::read(&profile)?, edited);
        assert_eq!(preferences::read(&original)?, Preferences::default());
        Ok(())
    }

    #[test]
    fn library_transfer_rejects_invalid_preferences_before_switch() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().join("index");
        Catalog::open(&base)?;
        Tasks::open(&base)?;
        let package = dir.path().join("backup");
        stashfinder_store::backup::create(&base, &package, br#"{"version":1}"#)?;
        assert!(
            execute(
                &base,
                dir.path(),
                false,
                Operation::Restore(&package, dir.path())
            )
            .is_err()
        );
        assert_eq!(library::resolve(&base, false)?, base);
        Ok(())
    }
}
