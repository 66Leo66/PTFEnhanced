//! Windows service, tray, UAC elevation, and install-dir detection helpers.

#![cfg(windows)]

use crate::apply::{parse_service_image_path, Logger};
use anyhow::{bail, Context, Result};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const SERVICE_NAME: &str = "PunktfunkHost";
const DEFAULT_INSTALL_DIR: &str = r"C:\Program Files\Punktfunk";
const HOST_ARP_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{7C9E6A52-1F4B-4E8D-A3C7-2B5D8F1E0A93}_is1";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SERVICE_WAIT_TIMEOUT: Duration = Duration::from_secs(30);
const TRAY_START_WAIT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default)]
pub struct InstalledUpstream {
    pub version: Option<String>,
    pub install_dir: Option<PathBuf>,
}

pub struct StopState {
    pub service_exists: bool,
    pub service_was_running: bool,
}

fn to_wide_nul(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// True when the current process token is elevated (Administrator or SYSTEM).
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle and `token` is a valid out-pointer.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return false;
    }
    let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut out_len = 0u32;
    // SAFETY: `token` is open for `TOKEN_QUERY`; `elev` matches `TokenElevation` layout.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&mut elev as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut out_len,
        )
    };
    // SAFETY: `token` was opened above and is closed exactly once here.
    unsafe {
        CloseHandle(token);
    }
    ok != 0 && elev.TokenIsElevated != 0
}

/// True when running in Session 0 (typically LocalSystem spawned by `PunktfunkHost`).
pub fn is_session_zero() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    let mut session_id = 0u32;
    // SAFETY: `session_id` is a valid out-pointer; `GetCurrentProcessId` always succeeds.
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
    ok != 0 && session_id == 0
}

/// Re-launch this executable with UAC elevation (`runas`) and forward the original CLI args.
pub fn relaunch_elevated(args: &[String]) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = std::env::current_exe().context("resolve current executable path")?;
    let verb = to_wide_nul(OsStr::new("runas"));
    let file = to_wide_nul(exe.as_os_str());
    let joined = args
        .iter()
        .map(|a| quote_win_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    let params = to_wide_nul(OsStr::new(&joined));

    // SAFETY: all pointers are NUL-terminated UTF-16 slices live for the call.
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (rc as isize) <= 32 {
        bail!("UAC elevation was cancelled or refused (ShellExecuteW={rc:?})");
    }
    Ok(())
}

fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c == '"') {
        return arg.to_string();
    }
    let mut out = String::from('"');
    for ch in arg.chars() {
        if ch == '"' {
            out.push_str("\\\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

/// Locate the existing Punktfunk install directory from SCM's `ImagePath`, ARP, or Program Files.
pub fn detect_install_dir() -> PathBuf {
    if let Some(dir) = read_service_image_dir() {
        return dir;
    }
    if let Some(dir) = read_installed_upstream().install_dir {
        return dir;
    }
    PathBuf::from(DEFAULT_INSTALL_DIR)
}

/// Read upstream Punktfunk's Add/Remove Programs version and install directory, if registered.
pub fn read_installed_upstream() -> InstalledUpstream {
    let version = read_hklm_string(HOST_ARP_SUBKEY, "DisplayVersion")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let install_dir = read_hklm_string(HOST_ARP_SUBKEY, "InstallLocation")
        .map(|s| s.trim().trim_end_matches(['\\', '/']).to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    InstalledUpstream {
        version,
        install_dir,
    }
}

/// Run the official upstream `punktfunk-host-setup-<ver>.exe` silently and wait for completion.
pub fn run_upstream_installer(
    installer_exe: &Path,
    install_dir_override: Option<&Path>,
    log_path: Option<&Path>,
    log: &mut Logger,
) -> Result<()> {
    let upstream_log = log_path
        .map(|p| p.with_extension("upstream.log"))
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!(
                "ptfenhanced-upstream-setup-{}.log",
                std::process::id()
            ))
        });

    log.info(&format!(
        "Running official Punktfunk installer silently (log: {})...",
        upstream_log.display()
    ));

    let mut cmd = Command::new(installer_exe);
    cmd.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"])
        .arg(format!("/LOG={}", upstream_log.display()))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(dir) = install_dir_override {
        cmd.arg(format!("/DIR={}", dir.display()));
    }

    let status = cmd
        .status()
        .with_context(|| format!("launch official installer {}", installer_exe.display()))?;
    if !status.success() {
        bail!(
            "official Punktfunk installer exited with {status} (see {})",
            upstream_log.display()
        );
    }
    log.info("Official Punktfunk installer completed.");
    Ok(())
}

fn read_service_image_dir() -> Option<PathBuf> {
    let raw = read_hklm_string(
        r"SYSTEM\CurrentControlSet\Services\PunktfunkHost",
        "ImagePath",
    )?;
    parse_service_image_path(&raw)
}

fn read_hklm_string(subkey_str: &str, value_str: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    let subkey = to_wide_nul(OsStr::new(subkey_str));
    let value_name = to_wide_nul(OsStr::new(value_str));
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is NUL-terminated UTF-16 and `hkey` is a valid out-pointer.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if status != 0 {
        return None;
    }

    let mut byte_len = 0u32;
    let mut reg_type = 0u32;
    // SAFETY: `hkey` is open; querying required buffer size with null data pointer.
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };
    if q1 != 0 || byte_len == 0 {
        // SAFETY: `hkey` was opened above.
        unsafe { RegCloseKey(hkey) };
        return None;
    }

    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let mut out_len = (buf.len() * 2) as u32;
    // SAFETY: `buf` is large enough for `out_len` bytes of UTF-16 registry data.
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null(),
            &mut reg_type,
            buf.as_mut_ptr().cast(),
            &mut out_len,
        )
    };
    // SAFETY: `hkey` was opened above and is closed once here.
    unsafe { RegCloseKey(hkey) };
    if q2 != 0 {
        return None;
    }

    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServiceState {
    Missing,
    Stopped,
    Running,
    Transitioning,
}

fn query_service_state() -> ServiceState {
    let out = Command::new("sc.exe")
        .args(["query", SERVICE_NAME])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let Ok(out) = out else {
        return ServiceState::Missing;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() && text.contains("1060") {
        return ServiceState::Missing;
    }
    for line in text.lines() {
        let upper = line.to_ascii_uppercase();
        if upper.contains("STATE") {
            if upper.contains("STOPPED") {
                return ServiceState::Stopped;
            }
            if upper.contains("RUNNING") {
                return ServiceState::Running;
            }
            return ServiceState::Transitioning;
        }
    }
    if out.status.success() {
        ServiceState::Transitioning
    } else {
        ServiceState::Missing
    }
}

fn wait_service_state(want: ServiceState, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if query_service_state() == want {
            return true;
        }
        thread::sleep(Duration::from_millis(400));
    }
    query_service_state() == want
}

fn process_running(image_name: &str) -> bool {
    let out = Command::new("tasklist.exe")
        .args(["/FI", &format!("IMAGENAME eq {image_name}"), "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout)
            .to_ascii_lowercase()
            .contains(&image_name.to_ascii_lowercase()),
        Err(_) => false,
    }
}

fn kill_image(image_name: &str) {
    let _ = Command::new("taskkill.exe")
        .args(["/F", "/IM", image_name])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Gracefully stop `PunktfunkHost` service (and its supervised web console) and `punktfunk-tray.exe`.
pub fn stop_host_and_tray(install_dir: &Path, log: &mut Logger) -> Result<StopState> {
    let initial = query_service_state();
    let service_exists = initial != ServiceState::Missing;
    let service_was_running = matches!(initial, ServiceState::Running | ServiceState::Transitioning);

    if service_was_running {
        log.info("Stopping PunktfunkHost Windows service...");
        let _ = Command::new("sc.exe")
            .args(["stop", SERVICE_NAME])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !wait_service_state(ServiceState::Stopped, SERVICE_WAIT_TIMEOUT) {
            bail!("PunktfunkHost service did not stop within 30 s");
        }
        log.info("PunktfunkHost service stopped.");
    } else if service_exists {
        log.info("PunktfunkHost service is already stopped.");
    } else {
        log.info("PunktfunkHost service is not registered; continuing with file replacement.");
    }

    // Ask the tray to close cleanly so Windows removes its notification icon without a ghost.
    let tray_exe = install_dir.join("punktfunk-tray.exe");
    if process_running("punktfunk-tray.exe") {
        log.info("Stopping punktfunk-tray.exe cleanly...");
        if tray_exe.is_file() {
            let _ = Command::new(&tray_exe)
                .arg("--quit")
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && process_running("punktfunk-tray.exe") {
            thread::sleep(Duration::from_millis(200));
        }
        if process_running("punktfunk-tray.exe") {
            log.info("Tray still running; terminating punktfunk-tray.exe...");
            kill_image("punktfunk-tray.exe");
        }
    }

    // Ensure no standalone host or capture worker holds open file handles.
    for img in ["punktfunk-capture-worker.exe", "punktfunk-host.exe"] {
        if process_running(img) {
            log.info(&format!("Stopping lingering {img}..."));
            kill_image(img);
        }
    }

    // Brief pause for Windows/Defender to release final handles on binaries and web/.output.
    thread::sleep(Duration::from_millis(600));

    Ok(StopState {
        service_exists,
        service_was_running,
    })
}

/// Start `PunktfunkHost` service and restart `punktfunk-tray.exe` cleanly.
pub fn restart_host_and_tray(
    install_dir: &Path,
    stop_state: &StopState,
    log: &mut Logger,
) -> Result<()> {
    if stop_state.service_exists {
        log.info("Starting PunktfunkHost Windows service...");
        let status = Command::new("sc.exe")
            .args(["start", SERVICE_NAME])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("start PunktfunkHost service")?;
        if !status.success() && query_service_state() != ServiceState::Running {
            bail!("sc start PunktfunkHost exited with {status}");
        }
        if !wait_service_state(ServiceState::Running, SERVICE_WAIT_TIMEOUT) {
            bail!("PunktfunkHost service did not reach RUNNING within 30 s");
        }
        log.info("PunktfunkHost service is running.");
    }

    // In Session 0 (SYSTEM web-panel update), PunktfunkHost's own WTS tray supervisor starts
    // the tray under the signed-in user token. In interactive runs, start it immediately too.
    if is_session_zero() {
        log.info("Running in Session 0; PunktfunkHost service will relaunch the user tray.");
    } else {
        let host_exe = install_dir.join("punktfunk-host.exe");
        if host_exe.is_file() {
            log.info("Starting punktfunk-tray.exe...");
            // Never capture stdio here: punktfunk-tray.exe inherits handles from `tray start`
            // and would keep a stdout/stderr pipe open forever, hanging `.output()`.
            match Command::new(&host_exe)
                .args(["tray", "start"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    let deadline = Instant::now() + TRAY_START_WAIT_TIMEOUT;
                    let mut exited = None;
                    while Instant::now() < deadline {
                        match child.try_wait() {
                            Ok(Some(status)) => {
                                exited = Some(status);
                                break;
                            }
                            Ok(None) => thread::sleep(Duration::from_millis(100)),
                            Err(_) => break,
                        }
                    }
                    match exited {
                        Some(status) if status.success() => {
                            log.info("Status tray started.");
                        }
                        Some(status) => {
                            log.info(&format!(
                                "Tray start returned {status} (service supervisor will retry)."
                            ));
                        }
                        None => {
                            log.info("Status tray launch requested.");
                        }
                    }
                }
                Err(e) => {
                    log.info(&format!(
                        "Tray start did not launch ({e}); service supervisor will retry."
                    ));
                }
            }
        }
    }
    Ok(())
}
