use anyhow::{Context, Result, ensure};
use stashfinder_core::{
    Action, PROTOCOL_VERSION, Reply, Request, Response, SNAPSHOT_EXPIRED, Status, assets::Snapshot,
    read_frame, write_frame,
};
use std::{mem::size_of, time::Duration};
use tokio::{
    net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions},
    time::{sleep, timeout},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HLOCAL, LUID, LocalFree},
        Security::{
            AllocateLocallyUniqueId,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
    core::{HSTRING, PWSTR},
};

pub const DEFAULT_PIPE: &str = r"\\.\pipe\StashFinder.M0";
pub const IO_TIMEOUT: Duration = Duration::from_secs(3);

pub fn client_process(pipe: &NamedPipeServer) -> Result<crate::portable::Process> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
    let mut pid = 0;
    // SAFETY: The connected server and writable PID remain valid during the call.
    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid)? };
    crate::portable::Process::open(pid)
}

/// A search or file-selection ID must outlive service restarts while a desktop window is open.
pub fn allocate_operation_id() -> Result<u64> {
    let mut luid = LUID::default();
    // SAFETY: Windows writes a boot-unique LUID to the provided structure.
    unsafe { AllocateLocallyUniqueId(&mut luid)? };
    let id = (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart);
    // The desktop also passes these JSON integers through JavaScript Number.
    ensure!(id < 1_u64 << 53, "操作编号超出界面可精确表示的范围");
    Ok(id)
}

pub fn current_user_sid() -> Result<String> {
    // SAFETY: GetCurrentProcess returns the current process pseudo-handle.
    process_user_sid(unsafe { GetCurrentProcess() })
}

pub(crate) fn process_user_sid(process: HANDLE) -> Result<String> {
    // SAFETY: Query-only token; aligned Windows-sized buffer; the token and allocated
    // SID string are released on every path.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let result = (|| -> Result<String> {
            let mut length = 0;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut length);
            ensure!(length > 0, "token user size unavailable");
            let mut buffer = vec![0usize; (length as usize).div_ceil(size_of::<usize>())];
            GetTokenInformation(
                token,
                TokenUser,
                Some(buffer.as_mut_ptr().cast()),
                length,
                &mut length,
            )?;
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut sid = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
            let value = sid.to_string();
            LocalFree(Some(HLOCAL(sid.0.cast())));
            Ok(value?)
        })();
        CloseHandle(token)?;
        result
    }
}

pub fn create_pipe(name: &str, owner_sid: &str, first: bool) -> Result<NamedPipeServer> {
    ensure!(
        name.starts_with(r"\\.\pipe\StashFinder."),
        "invalid local pipe name"
    );
    ensure!(
        owner_sid.starts_with("S-1-")
            && owner_sid
                .bytes()
                .all(|b| b.is_ascii_digit() || b == b'S' || b == b'-'),
        "invalid account SID"
    );
    let sddl = HSTRING::from(format!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{owner_sid})"));
    // SAFETY: Windows copies the descriptor into the kernel object before this call
    // returns. The descriptor is freed even if pipe creation fails.
    unsafe {
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &sddl,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let result = ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            // Keep the default instance limit: Windows retains closed instances
            // until overlapped IO drains. Only two are owned by the service loop.
            .create_with_security_attributes_raw(
                name,
                (&mut attributes as *mut SECURITY_ATTRIBUTES).cast(),
            );
        LocalFree(Some(HLOCAL(descriptor.0)));
        Ok(result?)
    }
}

pub async fn status(name: &str) -> Result<Status> {
    match request(name, Action::Status).await? {
        Response::Status(status) => Ok(status),
        _ => anyhow::bail!("unexpected status response"),
    }
}

pub async fn snapshot(name: &str) -> Result<Snapshot> {
    let mut result = Snapshot::default();
    let mut offset = 0;
    let mut restarts = 0;
    loop {
        let response = request(
            name,
            Action::Page {
                version: (offset > 0).then_some(result.version),
                offset,
            },
        )
        .await;
        let response = match response {
            Ok(response) => response,
            Err(error) if error.to_string() == SNAPSHOT_EXPIRED && restarts < 3 => {
                // Discard every partial page instead of mixing two device snapshots.
                restarts += 1;
                result = Snapshot::default();
                offset = 0;
                continue;
            }
            Err(error) => return Err(error),
        };
        let Response::Page(page) = response else {
            anyhow::bail!("unexpected asset response")
        };
        result.version = page.version;
        result.busy = page.busy;
        result.error = page.error;
        if let Some(asset) = page.asset {
            result.assets.push(asset);
        }
        if let Some(candidate) = page.candidate {
            result.candidates.push(candidate);
        }
        match page.next {
            Some(next) => offset = next,
            None => break,
        }
        ensure!(offset <= 10000, "too many asset records");
    }
    Ok(result)
}

pub async fn request(name: &str, action: Action) -> Result<Response> {
    timeout(IO_TIMEOUT, async {
        let mut client = loop {
            // SECURITY_IDENTIFICATION prevents server impersonation of the client.
            match ClientOptions::new().security_qos_flags(0x10000).open(name) {
                Ok(client) => break client,
                Err(error) if matches!(error.raw_os_error(), Some(2 | 231)) => {
                    sleep(Duration::from_millis(30)).await
                }
                Err(error) => return Err(error.into()),
            }
        };
        let request = Request {
            version: PROTOCOL_VERSION,
            id: 1,
            action,
        };
        write_frame(&mut client, &serde_json::to_vec(&request)?).await?;
        let response: Reply = serde_json::from_slice(&read_frame(&mut client).await?)?;
        ensure!(
            response.version == PROTOCOL_VERSION,
            "后台协议版本为 {}，当前程序需要 {}，请一起更新后台和界面",
            response.version,
            PROTOCOL_VERSION
        );
        ensure!(response.id == request.id, "后台响应的请求编号不匹配");
        match response.body {
            Response::Error(message) => anyhow::bail!(message),
            Response::Directory(mut page) => {
                for ancestor in &mut page.ancestors {
                    if let Some(len) = ancestor.location_prefix.take() {
                        let entry = page.location.get(..len).context("目录父项标识无效")?;
                        ancestor.entry.extend_from_slice(entry);
                    }
                }
                Ok(Response::Directory(page))
            }
            body => Ok(body),
        }
    })
    .await
    .context("service did not respond within 3 seconds")?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn restricts_pipe_to_owner_and_rejects_duplicate_server() {
        let name = format!(r"\\.\pipe\StashFinder.acl-{}", std::process::id());
        let sid = current_user_sid().unwrap();
        let _server = create_pipe(&name, &sid, true).unwrap();
        assert!(create_pipe(&name, &sid, true).is_err());
        assert!(ClientOptions::new().open(&name).is_ok());
        assert!(create_pipe(&name, "S-1-1-0)(A;;GA;;;WD", false).is_err());
        assert!(create_pipe(r"\\remote\pipe\bad", &sid, false).is_err());
    }

    #[tokio::test]
    async fn unconfigured_ordinary_user_is_denied() {
        // SAFETY: Read-only check of the current effective token.
        if unsafe { windows::Win32::UI::Shell::IsUserAnAdmin().as_bool() } {
            eprintln!("ordinary-user denial case requires an unelevated test process");
            return;
        }
        let name = format!(r"\\.\pipe\StashFinder.denied-{}", std::process::id());
        let _server = create_pipe(&name, "S-1-0-0", true).unwrap();
        let error = ClientOptions::new().open(&name).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(5));
    }
}
