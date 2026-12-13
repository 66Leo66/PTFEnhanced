//! Self-extracting payload sandwich: `[stub exe][tar.gz][48-byte footer]`.
//!
//! The footer binds the archive length and SHA-256 so the updater rejects truncated or
//! tampered downloads before stopping any Windows service.

use anyhow::{bail, Context, Result};
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

pub const FOOTER_MAGIC: [u8; 8] = *b"PTFUPDT1";
pub const FOOTER_LEN: u64 = 8 + 8 + 32;

pub const HOST_EXE_NAME: &str = "punktfunk-host.exe";
pub const WORKER_EXE_NAME: &str = "punktfunk-capture-worker.exe";
pub const MANIFEST_NAME: &str = "manifest.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpstreamInstallerMeta {
    pub version: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PayloadManifest {
    pub version: String,
    pub has_web: bool,
    #[serde(default)]
    pub upstream: Option<UpstreamInstallerMeta>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Footer {
    pub payload_len: u64,
    pub sha256: [u8; 32],
}

/// Read the trailing 48-byte footer if `file` carries an appended PTFEnhanced payload.
pub fn read_footer(file: &mut File) -> Result<Option<Footer>> {
    let total_len = file.metadata().context("stat payload container")?.len();
    if total_len < FOOTER_LEN {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))
        .context("seek payload footer")?;
    let mut raw = [0u8; FOOTER_LEN as usize];
    file.read_exact(&mut raw).context("read payload footer")?;
    if raw[..8] != FOOTER_MAGIC {
        return Ok(None);
    }
    let payload_len = u64::from_le_bytes(raw[8..16].try_into().unwrap());
    if payload_len == 0 || payload_len > total_len - FOOTER_LEN {
        bail!("embedded payload length {payload_len} is out of range for container size {total_len}");
    }
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&raw[16..48]);
    Ok(Some(Footer {
        payload_len,
        sha256,
    }))
}

/// Pack `stub_exe` + `host_exe` + `worker_exe` + optional `web/.output` into a single executable.
pub fn pack_self_extracting(
    stub_exe: &Path,
    host_exe: &Path,
    worker_exe: &Path,
    web_output_dir: Option<&Path>,
    version: &str,
    upstream: Option<UpstreamInstallerMeta>,
    out_path: &Path,
) -> Result<Footer> {
    if version.trim().is_empty() {
        bail!("pack version must not be empty");
    }
    if !host_exe.is_file() {
        bail!("host binary not found: {}", host_exe.display());
    }
    if !worker_exe.is_file() {
        bail!("capture worker binary not found: {}", worker_exe.display());
    }
    if let Some(web_dir) = web_output_dir
        && !web_dir.is_dir()
    {
        bail!("web output directory not found: {}", web_dir.display());
    }

    // Strip any existing embedded payload so re-packing a packed binary stays idempotent.
    let mut stub_file = File::open(stub_exe)
        .with_context(|| format!("open stub executable {}", stub_exe.display()))?;
    let stub_total = stub_file.metadata().context("stat stub executable")?.len();
    let stub_len = match read_footer(&mut stub_file)? {
        Some(prev) => stub_total - FOOTER_LEN - prev.payload_len,
        None => stub_total,
    };
    stub_file
        .seek(SeekFrom::Start(0))
        .context("rewind stub executable")?;

    let mut tgz_bytes = Vec::new();
    {
        let gz = GzEncoder::new(&mut tgz_bytes, Compression::default());
        let mut tar = tar::Builder::new(gz);

        let manifest = PayloadManifest {
            version: version.trim().to_string(),
            has_web: web_output_dir.is_some(),
            upstream,
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).context("encode manifest")?;
        let mut hdr = tar::Header::new_gnu();
        hdr.set_size(manifest_bytes.len() as u64);
        hdr.set_mode(0o644);
        hdr.set_cksum();
        tar.append_data(&mut hdr, MANIFEST_NAME, manifest_bytes.as_slice())
            .context("append manifest")?;

        tar.append_path_with_name(host_exe, HOST_EXE_NAME)
            .with_context(|| format!("append {}", host_exe.display()))?;
        tar.append_path_with_name(worker_exe, WORKER_EXE_NAME)
            .with_context(|| format!("append {}", worker_exe.display()))?;

        if let Some(web_dir) = web_output_dir {
            append_dir_recursive(&mut tar, web_dir, Path::new("web/.output"))?;
        }

        let gz = tar.into_inner().context("finish tar archive")?;
        gz.finish().context("finish gzip stream")?;
    }

    let payload_len = tgz_bytes.len() as u64;
    let digest = Sha256::digest(&tgz_bytes);
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(digest.as_slice());

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create output dir {}", parent.display()))?;
    }

    let tmp_path = out_path.with_extension("exe.tmp");
    {
        let mut out = File::create(&tmp_path)
            .with_context(|| format!("create output file {}", tmp_path.display()))?;
        let mut limited_stub = stub_file.take(stub_len);
        io::copy(&mut limited_stub, &mut out).context("write stub executable")?;
        out.write_all(&tgz_bytes).context("write payload archive")?;
        out.write_all(&FOOTER_MAGIC).context("write footer magic")?;
        out.write_all(&payload_len.to_le_bytes())
            .context("write footer length")?;
        out.write_all(&sha256).context("write footer checksum")?;
        out.sync_all().context("sync packed executable")?;
    }
    if out_path.exists() {
        let _ = fs::remove_file(out_path);
    }
    fs::rename(&tmp_path, out_path)
        .with_context(|| format!("rename packed executable to {}", out_path.display()))?;

    let mut verify_file = File::open(out_path).context("re-open packed executable")?;
    let verified = read_footer(&mut verify_file)?
        .context("packed executable did not contain a valid footer")?;
    if verified.payload_len != payload_len || verified.sha256 != sha256 {
        bail!("packed executable verification mismatch");
    }
    Ok(verified)
}

fn append_dir_recursive<W: Write>(
    tar: &mut tar::Builder<W>,
    src_dir: &Path,
    archive_prefix: &Path,
) -> Result<()> {
    let mut entries: Vec<_> = fs::read_dir(src_dir)
        .with_context(|| format!("read directory {}", src_dir.display()))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .with_context(|| format!("list directory {}", src_dir.display()))?;
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("stat {}", path.display()))?;
        let rel_path = archive_prefix.join(entry.file_name());
        if file_type.is_dir() {
            append_dir_recursive(tar, &path, &rel_path)?;
        } else if file_type.is_file() {
            tar.append_path_with_name(&path, &rel_path)
                .with_context(|| format!("append {}", path.display()))?;
        }
    }
    Ok(())
}

/// Verify SHA-256 and unpack the embedded payload from `container` into `dest_dir`.
pub fn extract_verified_payload(container: &Path, dest_dir: &Path) -> Result<PayloadManifest> {
    let mut file = File::open(container)
        .with_context(|| format!("open payload container {}", container.display()))?;
    let total_len = file.metadata().context("stat payload container")?.len();
    let footer = read_footer(&mut file)?
        .context("this updater executable does not contain an embedded payload")?;
    let payload_offset = total_len - FOOTER_LEN - footer.payload_len;

    // Verify full SHA-256 before extracting anything to disk.
    file.seek(SeekFrom::Start(payload_offset))
        .context("seek payload start for verification")?;
    let mut hasher = Sha256::new();
    let mut remaining = footer.payload_len;
    let mut buf = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        file.read_exact(&mut buf[..want])
            .context("read embedded payload for checksum")?;
        hasher.update(&buf[..want]);
        remaining -= want as u64;
    }
    let actual = hasher.finalize();
    if actual.as_slice() != footer.sha256.as_slice() {
        bail!("embedded payload SHA-256 verification failed");
    }

    fs::create_dir_all(dest_dir)
        .with_context(|| format!("create staging dir {}", dest_dir.display()))?;

    file.seek(SeekFrom::Start(payload_offset))
        .context("seek payload start for extraction")?;
    let limited = file.take(footer.payload_len);
    let gz = GzDecoder::new(limited);
    let mut archive = tar::Archive::new(gz);

    for entry in archive.entries().context("read payload archive entries")? {
        let mut entry = entry.context("read archive entry")?;
        let raw_path = entry.path().context("read archive entry path")?.into_owned();
        let clean_rel = sanitize_relative_path(&raw_path)?;
        let target = dest_dir.join(&clean_rel);
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            fs::create_dir_all(&target)
                .with_context(|| format!("create staged dir {}", target.display()))?;
        } else if entry_type.is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create staged parent {}", parent.display()))?;
            }
            let mut out = File::create(&target)
                .with_context(|| format!("create staged file {}", target.display()))?;
            io::copy(&mut entry, &mut out)
                .with_context(|| format!("extract {}", target.display()))?;
        } else {
            bail!("unsupported entry type in payload: {}", raw_path.display());
        }
    }

    let manifest_raw = fs::read(dest_dir.join(MANIFEST_NAME))
        .context("read extracted payload manifest")?;
    let manifest: PayloadManifest =
        serde_json::from_slice(&manifest_raw).context("parse payload manifest")?;

    if !dest_dir.join(HOST_EXE_NAME).is_file() {
        bail!("payload missing {HOST_EXE_NAME}");
    }
    if !dest_dir.join(WORKER_EXE_NAME).is_file() {
        bail!("payload missing {WORKER_EXE_NAME}");
    }
    if manifest.has_web && !dest_dir.join("web/.output").is_dir() {
        bail!("payload manifest declares web bundle, but web/.output is missing");
    }
    Ok(manifest)
}

fn sanitize_relative_path(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("unsafe path inside payload archive: {}", path.display());
            }
        }
    }
    if out.as_os_str().is_empty() {
        bail!("empty path inside payload archive");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_and_extract_roundtrip_and_tamper_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let stub = tmp.path().join("stub.exe");
        let host = tmp.path().join("punktfunk-host.exe");
        let worker = tmp.path().join("punktfunk-capture-worker.exe");
        let web_out = tmp.path().join("web_output");
        fs::create_dir_all(web_out.join("server")).unwrap();
        fs::create_dir_all(web_out.join("public/assets")).unwrap();

        fs::write(&stub, b"MZ-FAKE-STUB-EXE-BYTES").unwrap();
        fs::write(&host, b"NEW-HOST-BINARY").unwrap();
        fs::write(&worker, b"NEW-WORKER-BINARY").unwrap();
        fs::write(web_out.join("server/index.mjs"), b"console.log('ok');").unwrap();
        fs::write(web_out.join("public/assets/app.js"), b"export {};").unwrap();

        let packed = tmp.path().join("ptfenhanced-host-updater-win-x64-0.48.0-ptfenhanced.5.exe");
        let footer = pack_self_extracting(
            &stub,
            &host,
            &worker,
            Some(&web_out),
            "0.48.0-ptfenhanced.5",
            None,
            &packed,
        )
        .unwrap();
        assert!(footer.payload_len > 0);

        let stage = tmp.path().join("stage");
        let manifest = extract_verified_payload(&packed, &stage).unwrap();
        assert_eq!(manifest.version, "0.48.0-ptfenhanced.5");
        assert!(manifest.has_web);
        assert_eq!(fs::read(stage.join(HOST_EXE_NAME)).unwrap(), b"NEW-HOST-BINARY");
        assert_eq!(fs::read(stage.join(WORKER_EXE_NAME)).unwrap(), b"NEW-WORKER-BINARY");
        assert_eq!(
            fs::read(stage.join("web/.output/server/index.mjs")).unwrap(),
            b"console.log('ok');"
        );

        // Flip a payload byte and verify extraction fails closed before writing files.
        let mut corrupted = fs::read(&packed).unwrap();
        let flip_idx = corrupted.len() - FOOTER_LEN as usize - 1;
        corrupted[flip_idx] ^= 0xFF;
        let bad_packed = tmp.path().join("corrupted.exe");
        fs::write(&bad_packed, corrupted).unwrap();
        let bad_stage = tmp.path().join("bad_stage");
        let err = extract_verified_payload(&bad_packed, &bad_stage).unwrap_err();
        assert!(err.to_string().contains("SHA-256"));
        assert!(!bad_stage.exists());
    }
}
