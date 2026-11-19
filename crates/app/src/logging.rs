//! Logging (§3.3, §9): English, default `info`, non-blocking file writer with
//! size-based rotation (5 MB per file, 3 files kept).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;

pub const MAX_FILE: u64 = 5 * 1024 * 1024;
pub const KEEP: usize = 3;

/// `name.log`, rotated to `name.1.log`, `name.2.log`.
pub struct RotatingFile {
    dir: PathBuf,
    stem: String,
    file: Option<File>,
    size: u64,
    max: u64,
    keep: usize,
}

impl RotatingFile {
    pub fn new(dir: &Path, stem: &str, max: u64, keep: usize) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut r = RotatingFile {
            dir: dir.to_owned(),
            stem: stem.to_owned(),
            file: None,
            size: 0,
            max,
            keep,
        };
        r.open()?;
        Ok(r)
    }

    fn path(&self, n: usize) -> PathBuf {
        if n == 0 {
            self.dir.join(format!("{}.log", self.stem))
        } else {
            self.dir.join(format!("{}.{n}.log", self.stem))
        }
    }

    fn open(&mut self) -> io::Result<()> {
        let p = self.path(0);
        let f = OpenOptions::new().create(true).append(true).open(&p)?;
        self.size = f.metadata().map(|m| m.len()).unwrap_or(0);
        self.file = Some(f);
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        let _ = fs::remove_file(self.path(self.keep - 1));
        for n in (0..self.keep - 1).rev() {
            let _ = fs::rename(self.path(n), self.path(n + 1));
        }
        self.open()
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.size + buf.len() as u64 > self.max && self.size > 0 {
            self.rotate()?;
        }
        let n = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("log file closed"))?
            .write(buf)?;
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        match self.file.as_mut() {
            Some(f) => f.flush(),
            None => Ok(()),
        }
    }
}

/// Install the global subscriber; keep the guard alive for the process.
pub fn init(dir: &Path, stem: &str) -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_env("ISM_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    match RotatingFile::new(dir, stem, MAX_FILE, KEEP) {
        Ok(file) => {
            let (nb, guard) = tracing_appender::non_blocking(file);
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(nb)
                .try_init();
            Some(guard)
        }
        Err(_) => {
            let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_keeps_three() {
        let d = std::env::temp_dir().join(format!("ism-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let mut r = RotatingFile::new(&d, "t", 10, 3).unwrap();
        for _ in 0..10 {
            r.write_all(b"12345678").unwrap();
        }
        let files: Vec<_> = fs::read_dir(&d).unwrap().collect();
        assert_eq!(files.len(), 3);
        assert!(d.join("t.2.log").exists());
    }
}
