use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{
            ACCESS_ALLOWED_ACE, ACL,
            Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        },
        UI::Shell::{FOLDERID_ProgramData, FOLDERID_ProgramFiles},
    },
    core::{GUID, HSTRING, PWSTR},
};

pub fn program_data() -> Result<PathBuf> {
    known_folder(&FOLDERID_ProgramData)
}

pub(crate) fn local_app_data() -> Result<PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_LocalAppData)
}

fn known_folder(id: &GUID) -> Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    // SAFETY: The known folder API returns an allocated, null-terminated path.
    unsafe {
        let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)?;
        let result = path.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        Ok(result?)
    }
}

pub fn is_installed_program(executable: &Path) -> Result<bool> {
    let marker = executable.with_file_name("installed.marker");
    if !marker.is_file() {
        return Ok(false);
    }
    // Tauri also stages the marker next to Cargo's release binaries. The installer
    // accepts only the StashFinder directory under the system Program Files folder.
    let installed = known_folder(&FOLDERID_ProgramFiles)?
        .join("StashFinder")
        .join("installed.marker");
    Ok(installed.is_file() && marker.canonicalize()? == installed.canonicalize()?)
}

pub fn lock_backend(root: &Path) -> Result<File> {
    let lock = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("backend.lock"))?;
    lock.try_lock().context("此索引目录已有后台在运行")?;
    Ok(lock)
}

pub fn use_admin_file_owner() -> Result<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{
            CreateWellKnownSid, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_OWNER, TokenOwner,
            WinBuiltinAdministratorsSid,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    // SAFETY: The SID storage outlives SetTokenInformation, which copies the value.
    unsafe {
        let mut sid = [0u32; 17];
        let mut length = size_of_val(&sid) as u32;
        let owner = TOKEN_OWNER {
            Owner: PSID(sid.as_mut_ptr().cast()),
        };
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            None,
            Some(owner.Owner),
            &mut length,
        )?;
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_DEFAULT, &mut token)?;
        let result = SetTokenInformation(
            token,
            TokenOwner,
            (&owner as *const TOKEN_OWNER).cast(),
            size_of::<TOKEN_OWNER>() as u32,
        );
        CloseHandle(token)?;
        result.context("无法设置索引文件的默认所有者")
    }
}

// Installation provisions a private, direct child of ProgramData. The GUI has no
// database access: all reads and writes go through the authenticated local pipe.
pub fn validate_service_root(root: &Path) -> Result<()> {
    let base = std::fs::canonicalize(program_data()?)?;
    ensure!(root.is_absolute(), "服务数据目录必须为绝对路径");
    ensure!(
        std::fs::canonicalize(root.parent().context("数据目录无父目录")?)? == base,
        "服务数据目录必须直接位于 ProgramData 下"
    );
    ensure!(root.is_dir(), "服务数据目录必须预先创建");
    validate_private_tree(root)
}

pub fn validate_private_tree(root: &Path) -> Result<()> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata = std::fs::symlink_metadata(&path)?;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "服务数据目录不能包含重解析点"
        );
        // SAFETY: Windows supplies a self-contained descriptor. All ACE/SID pointers
        // are used only while it is alive; both allocated buffers are freed below.
        unsafe {
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            let mut owner = PSID::default();
            let mut acl: *mut ACL = std::ptr::null_mut();
            GetNamedSecurityInfoW(
                &HSTRING::from(path.as_os_str()),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                Some(&mut owner),
                None,
                Some(&mut acl),
                None,
                &mut descriptor,
            )
            .ok()?;
            let result = (|| -> Result<()> {
                let sid_text = |sid: PSID| -> Result<String> {
                    let mut text = PWSTR::null();
                    ConvertSidToStringSidW(sid, &mut text)?;
                    let result = text.to_string();
                    LocalFree(Some(HLOCAL(text.0.cast())));
                    Ok(result?)
                };
                ensure!(
                    matches!(sid_text(owner)?.as_str(), "S-1-5-18" | "S-1-5-32-544"),
                    "服务数据所有者必须为 SYSTEM 或 Administrators"
                );
                ensure!(
                    !acl.is_null() && (*acl).AceCount == 2,
                    "服务数据 ACL 必须仅授予 SYSTEM 和 Administrators"
                );
                let mut trustees = Vec::new();
                for index in 0..u32::from((*acl).AceCount) {
                    let mut pointer = std::ptr::null_mut();
                    GetAce(acl, index, &mut pointer)?;
                    let ace = &*pointer.cast::<ACCESS_ALLOWED_ACE>();
                    ensure!(
                        ace.Header.AceType == 0
                            && ace.Header.AceSize as usize
                                >= std::mem::size_of::<ACCESS_ALLOWED_ACE>(),
                        "服务数据 ACL 类型无效"
                    );
                    ensure!(
                        ace.Mask == 0x1f01ff && ace.Header.AceFlags & 8 == 0,
                        "服务数据 ACL 权限无效"
                    );
                    if metadata.is_dir() {
                        ensure!(ace.Header.AceFlags & 3 == 3, "目录 ACL 必须向子项继承");
                    }
                    let sid = PSID(std::ptr::addr_of!(ace.SidStart).cast_mut().cast());
                    trustees.push(sid_text(sid)?);
                }
                trustees.sort();
                ensure!(
                    trustees == ["S-1-5-18", "S-1-5-32-544"],
                    "服务数据 ACL 受托人无效"
                );
                if path == root {
                    let (mut control, mut revision) = (0, 0);
                    GetSecurityDescriptorControl(descriptor, &mut control, &mut revision)?;
                    ensure!(control & 0x1000 != 0, "服务数据根目录必须禁用继承");
                }
                Ok(())
            })();
            LocalFree(Some(HLOCAL(descriptor.0)));
            result.with_context(|| format!("数据目录权限检查失败：{}", path.display()))?;
        }
        if metadata.is_dir() {
            for child in std::fs::read_dir(path)? {
                pending.push(child?.path());
            }
        }
    }
    Ok(())
}

pub fn create_private_directory(path: &Path) -> Result<()> {
    use windows::Win32::{
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::CreateDirectoryW,
    };
    // SAFETY: The descriptor remains allocated until CreateDirectoryW copies it.
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows::core::w!("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let result = CreateDirectoryW(&HSTRING::from(path.as_os_str()), Some(&attributes));
        LocalFree(Some(HLOCAL(descriptor.0)));
        result?;
    }
    validate_private_tree(path)
}

/// Resolve the registered desktop user's runtime directories, including a service running as SYSTEM.
pub fn desktop_data_directories(owner: &str) -> Result<Vec<PathBuf>> {
    use windows::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*};
    ensure!(
        owner.starts_with("S-1-")
            && owner
                .bytes()
                .all(|c| c.is_ascii_digit() || c == b'S' || c == b'-'),
        "桌面账户 SID 无效"
    );
    let key = HSTRING::from(format!(
        r"{owner}\Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders"
    ));
    let mut paths = Vec::new();
    for value in ["Local AppData", "AppData"] {
        let mut buffer = vec![0u16; 32768];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: The predefined registry handle and bounded output buffer remain valid for the call.
        let status = unsafe {
            RegGetValueW(
                HKEY_USERS,
                &key,
                &HSTRING::from(value),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            continue; // An unloaded profile has no running desktop cache to exclude.
        }
        status.ok()?;
        ensure!(
            size >= 2 && size.is_multiple_of(2),
            "用户数据目录注册表长度无效"
        );
        buffer.truncate(size as usize / 2 - 1);
        use std::os::windows::ffi::OsStringExt;
        paths.push(
            PathBuf::from(std::ffi::OsString::from_wide(&buffer))
                .join("io.github.lancelrq.stashfinder"),
        );
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    #[test]
    fn staged_installer_resources_do_not_turn_a_build_into_an_installation() {
        let build = tempfile::tempdir().unwrap();
        std::fs::write(build.path().join("installed.marker"), "1").unwrap();
        let exe = build.path().join("stashfinder-native-search.exe");
        assert!(!super::is_installed_program(&exe).unwrap());
    }

    #[test]
    fn installed_backends_cannot_write_the_same_catalog_concurrently() {
        let directory = tempfile::tempdir().unwrap();
        let first = super::lock_backend(directory.path()).unwrap();
        assert!(super::lock_backend(directory.path()).is_err());
        drop(first);
        assert!(super::lock_backend(directory.path()).is_ok());
    }
}
