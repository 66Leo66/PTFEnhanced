//! Streamlined PTFEnhanced Windows host installer and overlay updater.
//!
//! Works interactively (double-click with automatic UAC elevation and automatic close on success)
//! and silently (`--silent --log <path>` or Inno-compatible `/VERYSILENT /LOG=<path>`). On fresh
//! machines or older upstream baselines, installs/updates official signed Punktfunk first, then
//! atomically applies the PTFEnhanced host binaries and Web Console.

mod apply;
mod payload;
mod upstream;
#[cfg(windows)]
mod windows_ops;

use anyhow::{bail, Context, Result};
use apply::{apply_staged_files, validate_install_dir, Logger};
use payload::{extract_verified_payload, pack_self_extracting, read_footer, UpstreamInstallerMeta};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;
use upstream::{
    download_and_verify_installer, fetch_verified_upstream_meta, is_valid_sha256, plan_upstream,
    resolve_upstream_meta, target_upstream_version, UpstreamPlan,
};

enum Mode {
    Help,
    Version,
    Pack {
        out: PathBuf,
        host: PathBuf,
        worker: PathBuf,
        web: Option<PathBuf>,
        version: String,
        fetch_upstream: bool,
        upstream_url: Option<String>,
        upstream_sha256: Option<String>,
    },
    Install {
        install_dir: Option<PathBuf>,
        payload_path: Option<PathBuf>,
        log_path: Option<PathBuf>,
        upstream_installer: Option<PathBuf>,
        skip_upstream: bool,
        force_upstream: bool,
        silent: bool,
        dry_run: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallOutcome {
    #[cfg_attr(not(windows), allow(dead_code))]
    Relaunched,
    DryRun,
    Completed,
}

fn parse_args(args: &[String]) -> Result<Mode> {
    let mut pack = false;
    let mut out: Option<PathBuf> = None;
    let mut host: Option<PathBuf> = None;
    let mut worker: Option<PathBuf> = None;
    let mut web: Option<PathBuf> = None;
    let mut version: Option<String> = None;
    let mut fetch_upstream = false;
    let mut upstream_url: Option<String> = None;
    let mut upstream_sha256: Option<String> = None;

    let mut install_dir: Option<PathBuf> = None;
    let mut payload_path: Option<PathBuf> = None;
    let mut log_path: Option<PathBuf> = None;
    let mut upstream_installer: Option<PathBuf> = None;
    let mut skip_upstream = false;
    let mut force_upstream = false;
    let mut silent = false;
    let mut dry_run = false;

    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "-h" | "--help" | "/?" => return Ok(Mode::Help),
            "-V" | "--version" => return Ok(Mode::Version),
            "--pack" => pack = true,
            "--fetch-upstream" => fetch_upstream = true,
            "--skip-upstream" => skip_upstream = true,
            "--force-upstream" => force_upstream = true,
            "--out" => {
                i += 1;
                out = Some(PathBuf::from(args.get(i).context("--out requires a path")?));
            }
            "--host" => {
                i += 1;
                host = Some(PathBuf::from(
                    args.get(i).context("--host requires a path")?,
                ));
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
                version = Some(
                    args.get(i)
                        .context("--pack-version requires a string")?
                        .clone(),
                );
            }
            "--upstream-url" => {
                i += 1;
                upstream_url = Some(
                    args.get(i)
                        .context("--upstream-url requires a URL")?
                        .clone(),
                );
            }
            "--upstream-sha256" => {
                i += 1;
                upstream_sha256 = Some(
                    args.get(i)
                        .context("--upstream-sha256 requires a hex digest")?
                        .clone(),
                );
            }
            "--upstream-installer" => {
                i += 1;
                upstream_installer = Some(PathBuf::from(
                    args.get(i).context("--upstream-installer requires a path")?,
                ));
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
                } else if let Some(p) = other
                    .strip_prefix("/DIR=")
                    .or_else(|| other.strip_prefix("/dir="))
                {
                    install_dir = Some(PathBuf::from(p));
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
            fetch_upstream,
            upstream_url,
            upstream_sha256,
        });
    }

    if skip_upstream && force_upstream {
        bail!("--skip-upstream and --force-upstream can't be used together");
    }

    Ok(Mode::Install {
        install_dir,
        payload_path,
        log_path,
        upstream_installer,
        skip_upstream,
        force_upstream,
        silent,
        dry_run,
    })
}

fn print_help() {
    println!("PTFEnhanced Host Installer & Updater");
    println!();
    println!("Usage:");
    println!("  ptfenhanced-host-updater.exe [OPTIONS]");
    println!("  ptfenhanced-host-updater.exe --pack --out <exe> --host <exe> --worker <exe> [--web <dir>] --pack-version <ver> [--fetch-upstream]");
    println!();
    println!("Options:");
    println!("  --install-dir <DIR>         Override Punktfunk install directory");
    println!("  --upstream-installer <EXE>  Use a local official Punktfunk setup executable");
    println!("  --force-upstream            Always install/update official Punktfunk first");
    println!("  --skip-upstream             Skip official Punktfunk install/upgrade (overlay only)");
    println!("  --silent, /VERYSILENT       Run unattended without console prompts");
    println!("  --log <FILE>                Write progress and errors to a log file");
    println!("  --dry-run                   Verify embedded payload and plan without changing files");
    println!("  --version                   Show embedded payload version if packed");
}

fn pause_on_error_if_interactive(silent: bool) {
    if !silent {
        println!();
        println!("Press Enter to close...");
        let mut buf = [0u8; 1];
        let _ = io::stdin().read(&mut buf);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_install(
    install_dir_override: Option<PathBuf>,
    payload_path: Option<PathBuf>,
    log_path: Option<PathBuf>,
    upstream_installer: Option<PathBuf>,
    skip_upstream: bool,
    force_upstream: bool,
    silent: bool,
    dry_run: bool,
    raw_args: &[String],
) -> Result<InstallOutcome> {
    let mut log = Logger::new(silent, log_path.as_deref())?;

    #[cfg(windows)]
    if !dry_run && !windows_ops::is_elevated() {
        if silent {
            bail!("administrator privileges required for silent host update");
        }
        log.info("Requesting administrator privileges (UAC)...");
        windows_ops::relaunch_elevated(raw_args)?;
        return Ok(InstallOutcome::Relaunched);
    }
    #[cfg(not(windows))]
    let _ = raw_args;

    let container = match payload_path {
        Some(p) => p,
        None => std::env::current_exe().context("resolve current executable path")?,
    };

    log.info("PTFEnhanced Host Installer & Updater");

    let stage_dir = std::env::temp_dir().join(format!("ptfenhanced-stage-{}", std::process::id()));
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }

    log.info("[1/5] Verifying and unpacking embedded payload...");
    let manifest = extract_verified_payload(&container, &stage_dir)?;
    log.info(&format!(
        "Verified PTFEnhanced payload version {} (web bundle: {})",
        manifest.version,
        if manifest.has_web { "yes" } else { "no" }
    ));

    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut install_dir = match install_dir_override.clone() {
        Some(d) => d,
        None => {
            #[cfg(windows)]
            {
                windows_ops::detect_install_dir()
            }
            #[cfg(not(windows))]
            {
                let _ = fs::remove_dir_all(&stage_dir);
                bail!("--install-dir is required on non-Windows platforms");
            }
        }
    };

    let has_existing_install = validate_install_dir(&install_dir).is_ok();
    let installed_upstream_ver: Option<String> = {
        #[cfg(windows)]
        {
            windows_ops::read_installed_upstream().version
        }
        #[cfg(not(windows))]
        {
            None
        }
    };

    let target_base = manifest
        .upstream
        .as_ref()
        .map(|u| u.version.clone())
        .or_else(|| target_upstream_version(&manifest.version));

    let plan = plan_upstream(
        has_existing_install,
        installed_upstream_ver.as_deref(),
        target_base.as_deref(),
        force_upstream || upstream_installer.is_some(),
        skip_upstream,
    )?;

    log.info("[2/5] Checking official Punktfunk baseline...");
    match &plan {
        UpstreamPlan::Skip { reason } => log.info(reason),
        UpstreamPlan::Run { reason, .. } => log.info(reason),
    }

    if dry_run {
        let _ = fs::remove_dir_all(&stage_dir);
        log.info(&format!("Target install directory: {}", install_dir.display()));
        log.info("Dry run succeeded; no files were modified.");
        return Ok(InstallOutcome::DryRun);
    }

    let outcome: Result<()> = (|| {
        if let UpstreamPlan::Run {
            target_version,
            required,
            ..
        } = plan
        {
            let upstream_res = run_upstream_step(
                &stage_dir,
                upstream_installer.as_deref(),
                manifest.upstream.as_ref(),
                &target_version,
                install_dir_override.as_deref(),
                log_path.as_deref(),
                &mut log,
            );
            if let Err(err) = upstream_res {
                if required {
                    return Err(err);
                }
                log.info(&format!(
                    "Official Punktfunk upgrade skipped ({err:#}); continuing with PTFEnhanced overlay."
                ));
            } else {
                #[cfg(windows)]
                if install_dir_override.is_none() {
                    install_dir = windows_ops::detect_install_dir();
                }
            }
        }

        log.info(&format!("Target install directory: {}", install_dir.display()));
        validate_install_dir(&install_dir)?;
        perform_overlay(&install_dir, &stage_dir, manifest.has_web, &mut log)
    })();

    let _ = fs::remove_dir_all(&stage_dir);
    outcome?;

    log.info(&format!(
        "[5/5] PTFEnhanced {} applied successfully.",
        manifest.version
    ));
    Ok(InstallOutcome::Completed)
}

#[allow(clippy::too_many_arguments)]
fn run_upstream_step(
    stage_dir: &Path,
    local_installer: Option<&Path>,
    embedded: Option<&UpstreamInstallerMeta>,
    target_version: &str,
    install_dir_override: Option<&Path>,
    log_path: Option<&Path>,
    log: &mut Logger,
) -> Result<()> {
    let installer_path = if let Some(local) = local_installer {
        if !local.is_file() {
            bail!("upstream installer not found: {}", local.display());
        }
        log.info(&format!(
            "Using local official installer: {}",
            local.display()
        ));
        local.to_path_buf()
    } else {
        let meta = resolve_upstream_meta(embedded, target_version)?;
        let dst = stage_dir.join(format!("punktfunk-host-setup-{}.exe", meta.version));
        download_and_verify_installer(&meta, &dst, log)?;
        dst
    };

    #[cfg(windows)]
    {
        windows_ops::run_upstream_installer(&installer_path, install_dir_override, log_path, log)?;
        // Brief settle window after the official installer finishes before overlay stop/swap.
        thread::sleep(Duration::from_millis(800));
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (installer_path, install_dir_override, log_path);
        bail!("executing official Windows installer is only supported on Windows");
    }
}

fn perform_overlay(
    install_dir: &Path,
    stage_dir: &Path,
    has_web: bool,
    log: &mut Logger,
) -> Result<()> {
    #[cfg(windows)]
    {
        log.info("[3/5] Stopping PunktfunkHost service and status tray...");
        let stop_state = windows_ops::stop_host_and_tray(install_dir, log)?;

        log.info("[4/5] Replacing host binaries and web console...");
        let apply_res = apply_staged_files(install_dir, stage_dir, has_web, log);

        // Always restart service and tray even after a rollback so the host stays reachable.
        let restart_res = windows_ops::restart_host_and_tray(install_dir, &stop_state, log);
        apply_res?;
        restart_res?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        log.info("[3/5] Non-Windows test mode: skipping Windows service stop.");
        log.info("[4/5] Replacing host binaries and web console...");
        apply_staged_files(install_dir, stage_dir, has_web, log)?;
        Ok(())
    }
}

fn main() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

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
                Some(f) => println!(
                    "ptfenhanced-host-updater (embedded payload: {} bytes)",
                    f.payload_len
                ),
                None => println!("ptfenhanced-host-updater (unpacked stub)"),
            }
        }
        Mode::Pack {
            out,
            host,
            worker,
            web,
            version,
            fetch_upstream,
            upstream_url,
            upstream_sha256,
        } => {
            let stub = match std::env::current_exe() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("Error: resolve stub exe: {e}");
                    std::process::exit(1);
                }
            };
            let upstream = match (upstream_url, upstream_sha256, fetch_upstream) {
                (Some(url), Some(sha256), _) => {
                    if !url.starts_with("https://") || !is_valid_sha256(&sha256) {
                        eprintln!("Pack failed: invalid --upstream-url or --upstream-sha256");
                        std::process::exit(1);
                    }
                    let base = target_upstream_version(&version).unwrap_or_else(|| version.clone());
                    Some(UpstreamInstallerMeta {
                        version: base,
                        url,
                        sha256: sha256.to_ascii_lowercase(),
                    })
                }
                (None, None, true) => {
                    let Some(base) = target_upstream_version(&version) else {
                        eprintln!("Pack failed: --fetch-upstream needs a semver --pack-version");
                        std::process::exit(1);
                    };
                    match fetch_verified_upstream_meta(&base) {
                        Ok(meta) => {
                            println!(
                                "Pinned official upstream {} installer (sha256={}...)",
                                meta.version,
                                &meta.sha256[..16]
                            );
                            Some(meta)
                        }
                        Err(e) => {
                            eprintln!(
                                "Warning: couldn't pin upstream {base} metadata at pack time ({e:#}); updater will resolve it at runtime"
                            );
                            None
                        }
                    }
                }
                (None, None, false) => None,
                _ => {
                    eprintln!("Pack failed: --upstream-url and --upstream-sha256 must be set together");
                    std::process::exit(1);
                }
            };
            match pack_self_extracting(
                &stub,
                &host,
                &worker,
                web.as_deref(),
                &version,
                upstream,
                &out,
            ) {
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
            upstream_installer,
            skip_upstream,
            force_upstream,
            silent,
            dry_run,
        } => {
            let res = run_install(
                install_dir,
                payload_path,
                log_path.clone(),
                upstream_installer,
                skip_upstream,
                force_upstream,
                silent,
                dry_run,
                &raw_args,
            );
            match res {
                Ok(InstallOutcome::Relaunched) | Ok(InstallOutcome::DryRun) => {}
                Ok(InstallOutcome::Completed) => {
                    if !silent {
                        println!("Closing automatically in 2 seconds...");
                        thread::sleep(Duration::from_secs(2));
                    }
                }
                Err(e) => {
                    if let Ok(mut log) = Logger::new(silent, log_path.as_deref()) {
                        log.error(&format!("{e:#}"));
                    } else {
                        eprintln!("ERROR: {e:#}");
                    }
                    pause_on_error_if_interactive(silent);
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
            "/DIR=D:\\Punktfunk".into(),
        ])
        .unwrap();
        match m {
            Mode::Install {
                silent,
                log_path,
                install_dir,
                skip_upstream,
                force_upstream,
                ..
            } => {
                assert!(silent);
                assert!(!skip_upstream);
                assert!(!force_upstream);
                assert_eq!(
                    log_path,
                    Some(PathBuf::from(r"C:\ProgramData\punktfunk\logs\u.log"))
                );
                assert_eq!(install_dir, Some(PathBuf::from(r"D:\Punktfunk")));
            }
            _ => panic!("expected install mode"),
        }
    }

    #[test]
    fn rejects_conflicting_upstream_flags() {
        assert!(parse_args(&["--skip-upstream".into(), "--force-upstream".into()]).is_err());
    }
}
