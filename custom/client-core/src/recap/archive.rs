//! Fixed-width local reports. Only a user-requested export creates a CSV.

use super::{Event, Report, Sample, LIMIT};
use byteorder::{LittleEndian as Le, ReadBytesExt, WriteBytesExt};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const KEEP: usize = 5;
const MAGIC: &[u8] = b"PFNR\x01";
const ROW_SIZE: usize = 29;

#[derive(Clone)]
pub struct Archive(PathBuf);

impl Archive {
    pub fn new(config_dir: &Path) -> Self {
        let archive = Self(config_dir.join("network-recaps"));
        archive.clear_stale();
        archive
    }

    fn scratch(&self) -> PathBuf {
        self.0.join(".tmp")
    }

    // A killed app misses Drop. Leave a day for pickers in another running instance.
    fn clear_stale(&self) {
        let Ok(entries) = fs::read_dir(self.scratch()) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !meta.is_file()
                || !(name.starts_with("saving-")
                    || (name.starts_with("PTFEnhanced-") && name.ends_with(".csv")))
            {
                continue;
            }
            if meta
                .modified()
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age >= Duration::from_secs(86_400))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn path(&self, id: u64) -> PathBuf {
        self.0.join(format!("{id}.pfnr"))
    }

    pub fn list(&self) -> io::Result<Vec<u64>> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            if let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<u64>().ok())
            {
                if self.path(id) == path {
                    ids.push(id);
                }
            }
        }
        ids.sort_unstable_by(|a, b| b.cmp(a));
        Ok(ids)
    }

    pub fn delete(&self, id: u64) -> io::Result<()> {
        fs::remove_file(self.path(id))
    }

    pub fn save(&self, report: &Report) -> io::Result<()> {
        if report.rows.is_empty() || report.rows.len() > LIMIT {
            return Err(invalid());
        }
        fs::create_dir_all(self.scratch())?;
        let partial = self.scratch().join(crate::model::new_id("saving"));
        let mut writer = BufWriter::new(private_file(&partial)?);
        let result = (|| {
            writer.write_all(MAGIC)?;
            writer.write_u8(u8::from(report.grouped()))?;
            if report.grouped() {
                // Old rows cover more windows. Preserve the mean across compaction.
                writer.write_u64::<Le>(report.observations)?;
                writer.write_u64::<Le>(report.rate_sum)?;
            }
            for sample in &report.rows {
                sample.write(&mut writer)?;
            }
            writer.flush()?;
            drop(writer);
            fs::rename(&partial, self.path(report.started_ms))
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
        for id in self.list()?.into_iter().skip(KEEP) {
            self.delete(id)?;
        }
        Ok(())
    }

    pub fn load(&self, id: u64) -> io::Result<Report> {
        let path = self.path(id);
        if !fs::symlink_metadata(&path)?.is_file() {
            return Err(invalid());
        }
        let file = File::open(path)?;
        let max = MAGIC.len() + 1 + 16 + ROW_SIZE * LIMIT;
        let mut bytes = Vec::new();
        file.take(max as u64 + 1).read_to_end(&mut bytes)?;
        let mut input = bytes.strip_prefix(MAGIC).ok_or_else(invalid)?;
        let totals = match input.read_u8()? {
            0 => None,
            1 => {
                let count = input.read_u64::<Le>()?;
                let sum = input.read_u64::<Le>()?;
                if count <= LIMIT as u64 || sum > count.saturating_mul(u64::from(u32::MAX)) {
                    return Err(invalid());
                }
                Some((count, sum))
            }
            _ => return Err(invalid()),
        };
        if input.is_empty() || input.len() > LIMIT * ROW_SIZE || input.len() % ROW_SIZE != 0 {
            return Err(invalid());
        }
        let mut report = Report {
            started_ms: id,
            rows: Vec::with_capacity(input.len() / ROW_SIZE),
            ..Default::default()
        };
        while !input.is_empty() {
            let sample = Sample::read(&mut input)?;
            if sample.loss_bp > 10_000
                || sample.scale_pct > 100
                || sample.flags >> Event::ALL.len() != 0
                || report
                    .rows
                    .last()
                    .is_some_and(|r| r.elapsed_ms > sample.elapsed_ms)
            {
                return Err(invalid());
            }
            report.push(sample);
        }
        if let Some((count, sum)) = totals {
            report.observations = count;
            report.rate_sum = sum;
        }
        Ok(report)
    }

    /// Keep the source alive until the native picker finishes or cancels.
    pub fn export(&self, report: &Report) -> io::Result<Export> {
        fs::create_dir_all(self.scratch())?;
        let path = self.scratch().join(format!(
            "PTFEnhanced-{}-{}.csv",
            report.started_ms,
            crate::model::new_id("net")
        ));
        let mut writer = BufWriter::new(private_file(&path)?);
        let export = Export(path);
        let result = report.csv(&mut writer).and_then(|_| writer.flush());
        drop(writer);
        result?;
        Ok(export)
    }
}

pub struct Export(PathBuf);

impl Export {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "read network recap")
}

impl Sample {
    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_u32::<Le>(self.elapsed_ms)?;
        out.write_u32::<Le>(self.kbps)?;
        out.write_u32::<Le>(self.target_kbps)?;
        out.write_u32::<Le>(self.rtt_us)?;
        out.write_u16::<Le>(self.fps)?;
        out.write_u16::<Le>(self.loss_bp)?;
        out.write_u16::<Le>(self.decode_tenths_ms)?;
        out.write_u8(self.scale_pct)?;
        out.write_u16::<Le>(self.flags)?;
        out.write_u32::<Le>(self.fec_repaired)
    }

    fn read(input: &mut impl Read) -> io::Result<Self> {
        Ok(Self {
            elapsed_ms: input.read_u32::<Le>()?,
            kbps: input.read_u32::<Le>()?,
            target_kbps: input.read_u32::<Le>()?,
            rtt_us: input.read_u32::<Le>()?,
            fps: input.read_u16::<Le>()?,
            loss_bp: input.read_u16::<Le>()?,
            decode_tenths_ms: input.read_u16::<Le>()?,
            scale_pct: input.read_u8()?,
            flags: input.read_u16::<Le>()?,
            fec_repaired: input.read_u32::<Le>()?,
        })
    }
}

impl Report {
    fn csv(&self, out: &mut impl Write) -> io::Result<()> {
        write!(out, "start_unix_ms,elapsed_ms,video_kbps,target_kbps,rtt_ms,fps,loss_pct,decode_ms,scale_pct,fec_repaired_shards")?;
        for event in Event::ALL {
            write!(out, ",{}", event.column())?;
        }
        writeln!(out)?;
        for row in &self.rows {
            write!(out, "{},{},{},", self.started_ms, row.elapsed_ms, row.kbps)?;
            if row.target_kbps != 0 {
                write!(out, "{}", row.target_kbps)?;
            }
            write!(out, ",")?;
            if row.rtt_us != 0 {
                write!(out, "{:.3}", f64::from(row.rtt_us) / 1000.0)?;
            }
            write!(
                out,
                ",{},{:.2},{:.1},",
                row.fps,
                f32::from(row.loss_bp) / 100.0,
                f32::from(row.decode_tenths_ms) / 10.0
            )?;
            if row.scale_pct != 0 {
                write!(out, "{}", row.scale_pct)?;
            }
            write!(out, ",{}", row.fec_repaired)?;
            for event in Event::ALL {
                write!(out, ",{}", u8::from(row.flags & event as u16 != 0))?;
            }
            writeln!(out)?;
        }
        Ok(())
    }
}
