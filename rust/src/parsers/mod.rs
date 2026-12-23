pub mod antigravity;
pub mod claude;
pub mod codex;
mod json;
pub mod opencode;
pub mod pi;

use crate::cache::{DbStamp, FileStamp};
use crate::model::{day_key_from_epoch_ms, DayKey};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[inline]
pub fn stamp_from_meta(meta: &fs::Metadata) -> FileStamp {
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    FileStamp {
        mtime_nanos,
        size: meta.len(),
    }
}

#[inline]
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    fs::metadata(path).ok().map(|m| stamp_from_meta(&m))
}

#[inline]
pub fn db_stamp(db_path: &Path) -> Option<DbStamp> {
    let db = file_stamp(db_path)?;
    let mut wal_os = db_path.as_os_str().to_os_string();
    wal_os.push("-wal");
    let wal_path = PathBuf::from(wal_os);
    let wal = file_stamp(&wal_path).unwrap_or(FileStamp {
        mtime_nanos: 0,
        size: 0,
    });
    Some(DbStamp {
        db_mtime: db.mtime_nanos,
        db_size: db.size,
        wal_mtime: wal.mtime_nanos,
        wal_size: wal.size,
    })
}

#[inline]
pub fn stamp_day_key(stamp: FileStamp) -> Option<DayKey> {
    let ms = (stamp.mtime_nanos / 1_000_000) as i64;
    day_key_from_epoch_ms(ms)
}

#[derive(Debug, Clone)]
pub struct WalkedFile {
    pub path: PathBuf,
    pub stamp: FileStamp,
}

/// Walks `root` returning files ending with any suffix in `suffixes` whose local mtime day
/// is `>= start_cutoff_day`. Traverses parent-directory files before descending into
/// subdirectories, sorted deterministically by name within each directory.
pub fn walk_matching_files(
    root: &Path,
    start_cutoff_day: DayKey,
    suffixes: &[&str],
) -> Vec<WalkedFile> {
    let mut out = Vec::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut dir_files = Vec::new();
        let mut subdirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                subdirs.push(path);
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !suffixes.iter().any(|sfx| name.ends_with(sfx)) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let stamp = stamp_from_meta(&meta);
            if let Some(dk) = stamp_day_key(stamp) {
                if dk >= start_cutoff_day {
                    dir_files.push(WalkedFile { path, stamp });
                }
            }
        }
        dir_files.sort_by(|a, b| a.path.cmp(&b.path));
        out.extend(dir_files);
        subdirs.sort();
        for sd in subdirs.into_iter().rev() {
            stack.push(sd);
        }
    }
    out
}

pub fn canonical_session_stem(path: &Path) -> String {
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if let Some(s) = base.strip_suffix(".jsonl.zst") {
        s.to_string()
    } else if let Some(s) = base.strip_suffix(".jsonl") {
        s.to_string()
    } else {
        base.to_string()
    }
}

const MAX_LINE_BYTES: usize = 64 * 1024 * 1024; // 64 MiB safety cap per line

/// Reads up to `MAX_LINE_BYTES` until `\n` or EOF. Returns `Err(InvalidData)` if a single line
/// exceeds the safety cap so malformed files cannot OOM the scanner.
fn read_line_bounded(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> std::io::Result<usize> {
    buf.clear();
    let mut total = 0_usize;
    loop {
        let avail = reader.fill_buf()?;
        if avail.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = memchr::memchr(b'\n', avail) {
            let chunk_len = pos + 1;
            total += chunk_len;
            if total > MAX_LINE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "JSONL line exceeded safety limit",
                ));
            }
            buf.extend_from_slice(&avail[..chunk_len]);
            reader.consume(chunk_len);
            return Ok(total);
        } else {
            let chunk_len = avail.len();
            total += chunk_len;
            if total > MAX_LINE_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "JSONL line exceeded safety limit",
                ));
            }
            buf.extend_from_slice(avail);
            reader.consume(chunk_len);
        }
    }
}

/// Streams raw byte lines from a plain or `.zst` file without spawning external processes.
pub fn for_each_line_bytes(path: &Path, mut f: impl FnMut(&[u8])) -> std::io::Result<()> {
    let file = File::open(path)?;
    let is_zst = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s == "zst")
        .unwrap_or(false);
    let mut buf = Vec::with_capacity(16 * 1024);
    if is_zst {
        let decoder = zstd::stream::read::Decoder::new(file)?;
        let mut reader = BufReader::with_capacity(128 * 1024, decoder);
        loop {
            let n = read_line_bounded(&mut reader, &mut buf)?;
            if n == 0 {
                break;
            }
            let line = trim_eol(&buf);
            if !line.is_empty() {
                f(line);
            }
        }
    } else {
        let mut reader = BufReader::with_capacity(128 * 1024, file);
        loop {
            let n = read_line_bounded(&mut reader, &mut buf)?;
            if n == 0 {
                break;
            }
            let line = trim_eol(&buf);
            if !line.is_empty() {
                f(line);
            }
        }
    }
    Ok(())
}

#[inline]
fn trim_eol(mut line: &[u8]) -> &[u8] {
    if let Some(&b'\n') = line.last() {
        line = &line[..line.len() - 1];
    }
    if let Some(&b'\r') = line.last() {
        line = &line[..line.len() - 1];
    }
    line
}

#[inline]
pub fn first_positive_number(values: &[Option<&Value>]) -> f64 {
    for val in values.iter().flatten() {
        let num = match val {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        if let Some(n) = num {
            if n.is_finite() && n > 0.0 {
                return n;
            }
        }
    }
    0.0
}

#[inline]
pub fn parse_json_value_date(val: Option<&Value>) -> Option<DayKey> {
    let v = val?;
    match v {
        Value::Number(n) => {
            let ms = n.as_f64()?;
            if !ms.is_finite() {
                return None;
            }
            day_key_from_epoch_ms(ms as i64)
        }
        Value::String(s) => {
            if let Some(dk) = crate::model::day_key_from_rfc3339(s) {
                return Some(dk);
            }
            if let Ok(ms) = s.trim().parse::<f64>() {
                if ms.is_finite() {
                    return day_key_from_epoch_ms(ms as i64);
                }
            }
            None
        }
        _ => None,
    }
}

#[inline]
pub fn has_unicode_escape(line: &[u8]) -> bool {
    memchr::memmem::find(line, b"\\u").is_some()
}

pub fn open_sqlite_readonly(path: &Path) -> Option<rusqlite::Connection> {
    use rusqlite::{Connection, OpenFlags};
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if let Ok(conn) = Connection::open_with_flags(path, flags) {
        let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
        return Some(conn);
    }
    // Fallback for read-only snapshot directories missing -shm file
    let uri = format!("file:{}?mode=ro&immutable=1", path.display());
    Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
    )
    .ok()
}
