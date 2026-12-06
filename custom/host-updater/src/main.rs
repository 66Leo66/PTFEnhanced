//! Lightweight PTFEnhanced Windows host & web console overlay updater.
//!
//! Works both interactively (double-click with automatic UAC elevation) and silently
//! (`--silent --log <path>` or Inno-compatible `/VERYSILENT /LOG=<path>`) when triggered
//! from the host web panel. Also packs itself via `--pack` during CI builds.

mod apply;
mod payload;
#[cfg(windows)]
mod windows_ops;

use anyhow::{bail, Context, Result};
use apply::{apply_staged_files, validate_install_dir, Logger};
use payload::{extract_verified_payload, pack_self_extracting, read_footer};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

enum Mode {
    Help,
    Version,
    Pack {
        out: PathBuf,
        host: PathBuf,
        worker: PathBuf,
        web: Option<PathBuf>,
        version: String,
    },
    Install {
        install_dir: Option<PathBuf>,
        payload_path: Option<PathBuf>,
        log_path: Option<PathBuf>,
        silent: bool,
        dry_run: bool,
    },
}

fn parse_args(args: &[String]) -> Result<Mode> {
    let mut pack = false;
    let mut out: Option<PathBuf> = None;
    let mut host: Option<PathBuf> = None;
    let mut worker: Option<PathBuf> = None;
    let mut web: Option<PathBuf> = None;
    let mut version: Option<String> = None;

    let mut install_dir: Option<PathBuf> = None;
    let mut payload_path: Option<PathBuf> = None;
    let mut log_path: Option<PathBuf> = None;
    let mut silent = false;
    let mut dry_run = false;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" | "/?" => return Ok(Mode::Help),
            "-V" | "--version" => return Ok(Mode::Version),
            "--pack" => pack = true,
            "--out" => {
                i += 1;
                out = Some(PathBuf::from(args.get(i).context("--out requires a path")?));
            }
            "--host" => {
                i += 1;
                host = Some(PathBuf::from(args.get(i).context("--host requires a path")?));
            }
            "--worker" => {
                i += 1;
                worker = Some(PathBuf::from(
                    args.get(i).context("--worker requires a path")?,
                ));
            }
            "--web" => {
                i += 1;
                web = Some(PathBuf::from(args.get(i).context("--web requires a path")?));
            }
            "--pack-version" => {
                i += 1;
                version = Some(args.get(i).context("--pack-version requires a string")?.clone());
            }
            "--install-dir" => {
                i += 1;
                install_dir = Some(PathBuf::from(
                    args.get(i).context("--install-dir requires a path")?,
                ));
            }
            "--payload" => {
                i += 1;
                payload_path = Some(PathBuf::from(
                    args.get(i).context("--payload requires a path")?,
                ));
            }
            "--log" => {
                i += 1;
                log_path = Some(PathBuf::from(args.get(i).context("--log requires a path")?));
            }
            "--silent" | "/S" | "/s" | "/VERYSILENT" | "/verysilent" | "/SILENT" | "/silent" => {
                silent = true;
            }
            "--dry-run" => dry_run = true,
            // Accepted for compatibility with upstream Windows installer invocations.
            "/SUPPRESSMSGBOXES" | "/NORESTART" | "/SP-" => {}
            other => {
                if let Some(p) = other
                    .strip_prefix("/LOG=")
                    .or_else(|| other.strip_prefix("/log="))
                {
                    log_path = Some(PathBuf::from(p));
                } else if let Some(p) = other.strip_prefix("--install-dir=") {
                    install_dir = Some(PathBuf::from(p));
                } else if let Some(p) = other.strip_prefix("--log=") {
                    log_path = Some(PathBuf::from(p));
                } else {
                    bail!("unknown argument: {other}");
                }
            }
        }
        i += 1;
    }

    if pack {
        return Ok(Mode::Pack {
            out: out.context("--pack requires --out <path>")?,
            host: host.context("--pack requires --host <punktfunk-host.exe>")?,
            worker: worker.context("--pack requires --worker <punktfunk-capture-worker.exe>")?,
            web,
            version: version.context("--pack requires --pack-version <ver>")?,
        });
    }

    Ok(Mode::Install {
        install_dir,
        payload_path,
        log_path,
        silent,
        dry_run,
    })
}

fn print_help() {
    println!("PTFEnhanced Host Overlay Updater");
    println!();
    println!("Usage:");
    println!("  ptfenhanced-host-updater.exe [OPTIONS]");
    println!("  ptfenhanced-host-updater.exe --pack --out <exe> --host <exe> --worker <exe> [--web <dir>] --pack-version <ver>");
    println!();
    println!("Options:");
    println!("  --install-dir <DIR>   Override auto-detected Punktfunk install directory");
    println!("  --silent, /VERYSILENT Run unattended without console prompts");
    println!("  --log <FILE>          Write progress and errors to a log file");
    println!("  --dry-run             Verify embedded payload and install dir without changing files");
    println!("  --version             Show embedded payload version if packed");
}

fn pause_if_interactive(silent: bool) {
    if !silent {
        println!();
        println!("Press Enter to close...");
        let mut buf = [0u8; 1];
        let _ = io::stdin().read(&mut buf);
    }
}

fn run_install(
    install_dir_override: Option<PathBuf>,
    payload_path: Option<PathBuf>,
    log_path: Option<PathBuf>,
    silent: bool,
    dry_run: bool,
    raw_args: &[String],
) -> Result<()> {
    let mut log = Logger::new(silent, log_path.as_deref())?;

    #[cfg(windows)]
    if !dry_run && !windows_ops::is_elevated() {
        if silent {
            bail!("administrator privileges required for silent host update");
        }
        log.info("Requesting administrator privileges (UAC)...");
        windows_ops::relaunch_elevated(raw_args)?;
        return Ok(());
    }
    #[cfg(not(windows))]
    let _ = raw_args;

    let container = match payload_path {
        Some(p) => p,
        None => std::env::current_exe().context("resolve current executable path")?,
    };

    let install_dir = match install_dir_override {
        Some(d) => d,
        None => {
            #[cfg(windows)]
            {
                windows_ops::detect_install_dir()
            }
            #[cfg(not(windows))]
            {
                bail!("--install-dir is required on non-Windows platforms");
            }
        }
    };

    log.info("PTFEnhanced Host Overlay Updater");
    log.info(&format!("Target install directory: {}", install_dir.display()));

    validate_install_dir(&install_dir)?;

    let stage_dir = std::env::temp_dir().join(format!("ptfenhanced-stage-{}", std::process::id()));
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }

    log.info("[1/4] Verifying and unpacking embedded payload...");
    let manifest = extract_verified_payload(&container, &stage_dir)?;
    log.info(&format!(
        "Verified PTFEnhanced payload version {} (web bundle: {})",
        manifest.version,
        if manifest.has_web { "yes" } else { "no" }
    ));

    if dry_run {
        let _ = fs::remove_dir_all(&stage_dir);
        log.info("Dry run succeeded; no files were modified.");
        return Ok(());
    }

    let outcome = perform_overlay(&install_dir, &stage_dir, manifest.has_web, &mut log);
    let _ = fs::remove_dir_all(&stage_dir);
    outcome?;

    log.info(&format!(
        "[4/4] PTFEnhanced {} applied successfully.",
        manifest.version
    ));
    Ok(())
}

fn perform_overlay(
    install_dir: &Path,
    stage_dir: &Path,
    has_web: bool,
    log: &mut Logger,
) -> Result<()> {
    #[cfg(windows)]
    {
        log.info("[2/4] Stopping PunktfunkHost service and status tray...");
        let stop_state = windows_ops::stop_host_and_tray(install_dir, log)?;

        log.info("[3/4] Replacing host binaries and web console...");
        let apply_res = apply_staged_files(install_dir, stage_dir, has_web, log);

        // Always restart service and tray even after a rollback so the host stays reachable.
        let restart_res = windows_ops::restart_host_and_tray(install_dir, &stop_state, log);
        apply_res?;
        restart_res?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        log.info("[2/4] Non-Windows test mode: skipping Windows service stop.");
        log.info("[3/4] Replacing host binaries and web console...");
        apply_staged_files(install_dir, stage_dir, has_web, log)?;
        Ok(())
    }
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let mode = match parse_args(&raw_args) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(2);
        }
    };

    match mode {
        Mode::Help => print_help(),
        Mode::Version => {
            let exe = std::env::current_exe().ok();
            let embedded = exe.as_deref().and_then(|p| {
                let mut f = File::open(p).ok()?;
                read_footer(&mut f).ok().flatten()
            });
            match embedded {
                Some(f) => println!("ptfenhanced-host-updater (embedded payload: {} bytes)", f.payload_len),
                None => println!("ptfenhanced-host-updater (unpacked stub)"),
            }
        }
        Mode::Pack {
            out,
            host,
            worker,
            web,
            version,
        } => {
            let stub = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("Error: resolve stub exe: {e}");
                    std::process::exit(1);
                }
            };
            match pack_self_extracting(&stub, &host, &worker, web.as_deref(), &version, &out) {
                Ok(footer) => {
                    println!(
                        "Packed {} ({} bytes payload, version {})",
                        out.display(),
                        footer.payload_len,
                        version
                    );
                }
                Err(e) => {
                    eprintln!("Pack failed: {e:#}");
                    std::process::exit(1);
                }
            }
        }
        Mode::Install {
            install_dir,
            payload_path,
            log_path,
            silent,
            dry_run,
        } => {
            let res = run_install(
                install_dir,
                payload_path,
                log_path.clone(),
                silent,
                dry_run,
                &raw_args,
            );
            match res {
                Ok(()) => {
                    if !dry_run {
                        pause_if_interactive(silent);
                    }
                }
                Err(e) => {
                    if let Ok(mut log) = Logger::new(silent, log_path.as_deref()) {
                        log.error(&format!("{e:#}"));
                    } else {
                        eprintln!("ERROR: {e:#}");
                    }
                    pause_if_interactive(silent);
                    std::process::exit(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_both_cli_and_inno_silent_flags() {
        let m = parse_args(&[
            "/VERYSILENT".into(),
            "/SUPPRESSMSGBOXES".into(),
            "/NORESTART".into(),
            "/SP-".into(),
            "/LOG=C:\\ProgramData\\punktfunk\\logs\\u.log".into(),
        ])
        .unwrap();
        match m {
            Mode::Install {
                silent, log_path, ..
            } => {
                assert!(silent);
                assert_eq!(
                    log_path,
                    Some(PathBuf::from(r"C:\ProgramData\punktfunk\logs\u.log"))
                );
            }
            _ => panic!("expected install mode"),
        }
    }
}
