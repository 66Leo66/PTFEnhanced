//! Atomic overlay file replacement with backup and rollback.
//!
//! Replaces only `punktfunk-host.exe`, `punktfunk-capture-worker.exe`, and `web/.output`,
//! leaving official signed drivers (`driver/`, `gamepad/`), `bun/`, `punktfunk-tray.exe`,
//! and `%ProgramData%\punktfunk` untouched.

use crate::payload::{HOST_EXE_NAME, WORKER_EXE_NAME};
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

const RETRY_ATTEMPTS: usize = 15;
const RETRY_DELAY: Duration = Duration::from_millis(300);

/// Simple tee logger writing to stdout (when interactive) and an optional log file.
pub struct Logger {
    silent: bool,
    file: Option<fs::File>,
}

impl Logger {
    pub fn new(silent: bool, log_path: Option<&Path>) -> Result<Self> {
        let file = match log_path {
            Some(path) => {
                if let Some(parent) = path.parent()
                    && !parent.as_os_str().is_empty()
                {
                    fs::create_dir_all(parent)
                        .with_context(|| format!("create log dir {}", parent.display()))?;
                }
                let f = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .with_context(|| format!("open log file {}", path.display()))?;
                Some(f)
            }
            None => None,
        };
        Ok(Self { silent, file })
    }

    pub fn info(&mut self, msg: &str) {
        if !self.silent {
            println!("{msg}");
        }
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "[INFO] {msg}");
            let _ = f.flush();
        }
    }

    pub fn error(&mut self, msg: &str) {
        if !self.silent {
            eprintln!("ERROR: {msg}");
        }
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "[ERROR] {msg}");
            let _ = f.flush();
        }
    }
}

/// Extract the install directory from a Windows SCM `ImagePath` string.
///
/// Handles both quoted (`"C:\Program Files\Punktfunk\punktfunk-host.exe" service run`) and
/// unquoted (`C:\Punktfunk\punktfunk-host.exe service run`) forms.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn parse_service_image_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()?
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..idx + 4]
    } else {
        trimmed.split_whitespace().next()?
    };
    let trimmed_exe = exe.trim();
    if trimmed_exe.is_empty() {
        return None;
    }
    // Split on either separator so Linux tests can parse Windows registry strings too.
    let sep = trimmed_exe.rfind(['\\', '/'])?;
    let dir = &trimmed_exe[..sep];
    if dir.is_empty() {
        None
    } else {
        Some(PathBuf::from(dir))
    }
}

/// Verify `install_dir` looks like an existing Punktfunk host installation.
pub fn validate_install_dir(install_dir: &Path) -> Result<()> {
    if !install_dir.is_dir() {
        bail!(
            "Punktfunk installation directory does not exist: {}",
            install_dir.display()
        );
    }
    let has_marker = install_dir.join(HOST_EXE_NAME).is_file()
        || install_dir.join("punktfunk-tray.exe").is_file()
        || install_dir.join("bun").join("bun.exe").is_file();
    if !has_marker {
        bail!(
            "{} does not look like an existing Punktfunk installation (install official Punktfunk first)",
            install_dir.display()
        );
    }
    Ok(())
}

/// Replace the two host binaries and optional `web/.output` atomically with rollback on error.
pub fn apply_staged_files(
    install_dir: &Path,
    stage_dir: &Path,
    has_web: bool,
    log: &mut Logger,
) -> Result<()> {
    let pid = std::process::id();
    let backup_dir = install_dir.join(format!(".ptfenhanced-backup-{pid}"));
    fs::create_dir_all(&backup_dir)
        .with_context(|| format!("create backup dir {}", backup_dir.display()))?;

    let mut replaced_bins: Vec<&str> = Vec::new();
    let web_dir = install_dir.join("web");
    let web_target = web_dir.join(".output");
    let web_new = web_dir.join(format!(".output.new-{pid}"));
    let web_bak = web_dir.join(format!(".output.bak-{pid}"));
    let mut web_swapped = false;

    let result: Result<()> = (|| {
        for bin in [HOST_EXE_NAME, WORKER_EXE_NAME] {
            let dst = install_dir.join(bin);
            let src = stage_dir.join(bin);
            if dst.exists() {
                fs::copy(&dst, backup_dir.join(bin))
                    .with_context(|| format!("backup {}", dst.display()))?;
            }
            replace_file_with_retry(&src, &dst)?;
            replaced_bins.push(bin);
            log.info(&format!("Replaced {bin}"));
        }

        if has_web {
            let staged_web = stage_dir.join("web").join(".output");
            if !staged_web.is_dir() {
                bail!("staged web bundle missing: {}", staged_web.display());
            }
            fs::create_dir_all(&web_dir)
                .with_context(|| format!("create web dir {}", web_dir.display()))?;
            if web_new.exists() {
                let _ = fs::remove_dir_all(&web_new);
            }
            move_or_copy_dir(&staged_web, &web_new)
                .with_context(|| format!("stage web bundle into {}", web_new.display()))?;

            if web_target.exists() {
                if web_bak.exists() {
                    let _ = fs::remove_dir_all(&web_bak);
                }
                rename_with_retry(&web_target, &web_bak)
                    .with_context(|| format!("backup {}", web_target.display()))?;
            }
            rename_with_retry(&web_new, &web_target)
                .with_context(|| format!("activate {}", web_target.display()))?;
            web_swapped = true;
            log.info("Replaced web/.output");
        }

        Ok(())
    })();

    if let Err(err) = result {
        log.error(&format!("Replacement failed ({err:#}); rolling back..."));
        for bin in replaced_bins {
            let bak = backup_dir.join(bin);
            if bak.is_file()
                && let Err(re) = replace_file_with_retry(&bak, &install_dir.join(bin))
            {
                log.error(&format!("Rollback failed for {bin}: {re:#}"));
            }
        }
        if web_new.exists() {
            let _ = fs::remove_dir_all(&web_new);
        }
        if web_bak.exists() {
            if web_swapped && web_target.exists() {
                let _ = fs::remove_dir_all(&web_target);
            }
            if !web_target.exists()
                && let Err(re) = rename_with_retry(&web_bak, &web_target)
            {
                log.error(&format!("Rollback failed for web/.output: {re:#}"));
            }
        }
        let _ = fs::remove_dir_all(&backup_dir);
        return Err(err);
    }

    if web_bak.exists() {
        let _ = fs::remove_dir_all(&web_bak);
    }
    let _ = fs::remove_dir_all(&backup_dir);
    Ok(())
}

fn replace_file_with_retry(src: &Path, dst: &Path) -> Result<()> {
    let mut last_err = None;
    for attempt in 0..RETRY_ATTEMPTS {
        let old = dst.with_extension("exe.old");
        if old.exists() {
            let _ = fs::remove_file(&old);
        }
        let moved_old = if dst.exists() {
            match fs::rename(dst, &old) {
                Ok(()) => true,
                Err(e) => {
                    last_err = Some(e);
                    if attempt + 1 < RETRY_ATTEMPTS {
                        thread::sleep(RETRY_DELAY);
                        continue;
                    }
                    break;
                }
            }
        } else {
            false
        };

        match fs::copy(src, dst) {
            Ok(_) => {
                if moved_old {
                    let _ = fs::remove_file(&old);
                }
                return Ok(());
            }
            Err(e) => {
                if moved_old && !dst.exists() {
                    let _ = fs::rename(&old, dst);
                }
                last_err = Some(e);
                if attempt + 1 < RETRY_ATTEMPTS {
                    thread::sleep(RETRY_DELAY);
                }
            }
        }
    }
    Err(anyhow::anyhow!(
        "replace {} with {}: {}",
        dst.display(),
        src.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown I/O error".into())
    ))
}

fn rename_with_retry(from: &Path, to: &Path) -> Result<()> {
    let mut last_err = None;
    for attempt in 0..RETRY_ATTEMPTS {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt + 1 < RETRY_ATTEMPTS {
                    thread::sleep(RETRY_DELAY);
                }
            }
        }
    }
    Err(anyhow::anyhow!(
        "rename {} to {}: {}",
        from.display(),
        to.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "unknown I/O error".into())
    ))
}

fn move_or_copy_dir(src: &Path, dst: &Path) -> Result<()> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dst)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("create dir {}", dst.display()))?;
    for entry in fs::read_dir(src).with_context(|| format!("read dir {}", src.display()))? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)
                .with_context(|| format!("copy {} to {}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quoted_and_unquoted_service_image_paths() {
        assert_eq!(
            parse_service_image_path(
                r#""C:\Program Files\Punktfunk\punktfunk-host.exe" service run"#
            ),
            Some(PathBuf::from(r"C:\Program Files\Punktfunk"))
        );
        assert_eq!(
            parse_service_image_path(r"D:\Apps\Punktfunk\punktfunk-host.exe service run"),
            Some(PathBuf::from(r"D:\Apps\Punktfunk"))
        );
        assert_eq!(parse_service_image_path(""), None);
    }

    #[test]
    fn overlay_replaces_only_host_worker_and_web_and_preserves_siblings() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Punktfunk");
        let stage = tmp.path().join("stage");
        fs::create_dir_all(install.join("driver")).unwrap();
        fs::create_dir_all(install.join("bun")).unwrap();
        fs::create_dir_all(install.join("web/.output/server")).unwrap();
        fs::create_dir_all(stage.join("web/.output/server")).unwrap();

        fs::write(install.join(HOST_EXE_NAME), b"OLD-HOST").unwrap();
        fs::write(install.join(WORKER_EXE_NAME), b"OLD-WORKER").unwrap();
        fs::write(install.join("punktfunk-tray.exe"), b"OFFICIAL-TRAY").unwrap();
        fs::write(install.join("driver/pf-vdisplay.sys"), b"SIGNED-DRIVER").unwrap();
        fs::write(install.join("bun/bun.exe"), b"BUN").unwrap();
        fs::write(install.join("web/.output/server/index.mjs"), b"OLD-WEB").unwrap();

        fs::write(stage.join(HOST_EXE_NAME), b"NEW-HOST").unwrap();
        fs::write(stage.join(WORKER_EXE_NAME), b"NEW-WORKER").unwrap();
        fs::write(stage.join("web/.output/server/index.mjs"), b"NEW-WEB").unwrap();

        validate_install_dir(&install).unwrap();
        let mut log = Logger::new(true, None).unwrap();
        apply_staged_files(&install, &stage, true, &mut log).unwrap();

        assert_eq!(fs::read(install.join(HOST_EXE_NAME)).unwrap(), b"NEW-HOST");
        assert_eq!(
            fs::read(install.join(WORKER_EXE_NAME)).unwrap(),
            b"NEW-WORKER"
        );
        assert_eq!(
            fs::read(install.join("web/.output/server/index.mjs")).unwrap(),
            b"NEW-WEB"
        );
        // Official siblings stay intact.
        assert_eq!(
            fs::read(install.join("punktfunk-tray.exe")).unwrap(),
            b"OFFICIAL-TRAY"
        );
        assert_eq!(
            fs::read(install.join("driver/pf-vdisplay.sys")).unwrap(),
            b"SIGNED-DRIVER"
        );
        assert_eq!(fs::read(install.join("bun/bun.exe")).unwrap(), b"BUN");
    }

    #[test]
    fn rolls_back_host_binaries_if_web_staging_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("Punktfunk");
        let stage = tmp.path().join("stage");
        fs::create_dir_all(install.join("web/.output/server")).unwrap();
        fs::create_dir_all(&stage).unwrap();

        fs::write(install.join(HOST_EXE_NAME), b"OLD-HOST").unwrap();
        fs::write(install.join(WORKER_EXE_NAME), b"OLD-WORKER").unwrap();
        fs::write(install.join("web/.output/server/index.mjs"), b"OLD-WEB").unwrap();

        fs::write(stage.join(HOST_EXE_NAME), b"NEW-HOST").unwrap();
        fs::write(stage.join(WORKER_EXE_NAME), b"NEW-WORKER").unwrap();
        // Intentionally omit stage/web/.output while claiming has_web = true.

        let mut log = Logger::new(true, None).unwrap();
        assert!(apply_staged_files(&install, &stage, true, &mut log).is_err());

        // Host and worker binaries must be rolled back to OLD.
        assert_eq!(fs::read(install.join(HOST_EXE_NAME)).unwrap(), b"OLD-HOST");
        assert_eq!(
            fs::read(install.join(WORKER_EXE_NAME)).unwrap(),
            b"OLD-WORKER"
        );
        assert_eq!(
            fs::read(install.join("web/.output/server/index.mjs")).unwrap(),
            b"OLD-WEB"
        );
    }
}
