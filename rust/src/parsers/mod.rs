pub mod antigravity;
pub mod claude;
pub mod codex;
mod json;
pub mod opencode;
pub mod pi;

use crate::cache::{CacheFormat, DbStamp, FileStamp};
use crate::model::{day_key_from_epoch_ms, DayKey};
use rayon::prelude::*;
use serde_json::Value;
use std::collections::HashSet;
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

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WalkedFile {
    pub path: PathBuf,
    pub stamp: FileStamp,
}

impl WalkedFile {
    pub fn stat(path: PathBuf) -> Option<Self> {
        let stamp = file_stamp(&path)?;
        Some(Self { path, stamp })
    }
}

/// A partial scan may update individual cache entries, but must never
/// publish an activity index that would suppress retrying failed reads.
pub struct ScanStatus {
    pub dirty: bool,
    pub failed: bool,
}

const SESSION_LISTING: CacheFormat = CacheFormat {
    magic: *b"ABDIR001",
    version: 1,
};

// A listing describes membership only. Never use a directory stamp as a
// substitute for the metadata of any file in it.
#[derive(PartialEq, serde::Serialize, serde::Deserialize)]
enum DirectoryStamp {
    Missing,
    Present {
        device: u64,
        inode: u64,
        mtime: (i64, i64),
        ctime: (i64, i64),
    },
}

#[cfg(unix)]
fn directory_stamp(path: &Path) -> Option<DirectoryStamp> {
    use std::os::unix::fs::MetadataExt;
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => Some(DirectoryStamp::Present {
            device: m.dev(),
            inode: m.ino(),
            mtime: (m.mtime(), m.mtime_nsec()),
            ctime: (m.ctime(), m.ctime_nsec()),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(DirectoryStamp::Missing),
        _ => None,
    }
}

// Without a change timestamp, re-enumerate rather than trust mtime alone.
#[cfg(not(unix))]
fn directory_stamp(_: &Path) -> Option<DirectoryStamp> {
    None
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SessionDirectory {
    path: PathBuf,
    stamp: Option<DirectoryStamp>,
    files: Vec<String>,
}

fn list_tree(path: PathBuf) -> Vec<SessionDirectory> {
    // Stamp before enumeration: a concurrent membership change must cause a
    // fresh walk next time. Never persist an incomplete directory read.
    let mut stamp = directory_stamp(&path);
    let mut files = Vec::new();
    let mut children = Vec::new();
    match fs::read_dir(&path) {
        Ok(entries) => {
            if stamp == Some(DirectoryStamp::Missing) {
                stamp = None;
            }
            for entry in entries {
                let Ok((ft, entry)) = entry.and_then(|e| Ok((e.file_type()?, e))) else {
                    stamp = None;
                    continue;
                };
                if ft.is_dir() {
                    children.push(entry.path());
                } else if ft.is_file() {
                    if let Ok(name) = entry.file_name().into_string() {
                        if name.ends_with(".jsonl") || name.ends_with(".jsonl.zst") {
                            files.push(name);
                        }
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
            && stamp == Some(DirectoryStamp::Missing) => {}
        Err(_) => stamp = None,
    }
    files.sort_unstable();
    let mut dirs = vec![SessionDirectory { path, stamp, files }];
    if !children.is_empty() {
        children.sort_unstable();
        dirs.par_extend(children.into_par_iter().flat_map(list_tree));
    }
    dirs
}

fn session_listing(roots: &[PathBuf], cache: Option<&Path>) -> Vec<Vec<SessionDirectory>> {
    if let Some(trees) = cache.and_then(|p| SESSION_LISTING.read::<Vec<Vec<SessionDirectory>>>(p)) {
        // Include absent roots and empty directories so new sessions cannot
        // hide behind an unchanged parent or a different HOME.
        if trees.len() == roots.len()
            && trees.iter().zip(roots).all(|(tree, root)| {
                tree.first().is_some_and(|dir| dir.path == *root)
            })
            && trees.par_iter().flatten().all(|dir| {
                dir.stamp.is_some() && directory_stamp(&dir.path) == dir.stamp
            })
        {
            return trees;
        }
    }

    let trees: Vec<_> = roots.par_iter().cloned().map(list_tree).collect();
    if let Some(path) = cache {
        if trees.iter().flatten().all(|dir| dir.stamp.is_some()) {
            let _ = SESSION_LISTING.write(path, &trees);
        }
    }
    trees
}

/// Stat every candidate before applying the date cutoff or duplicate
/// precedence, even on a listing hit. Keep parent files ahead of child trees.
pub fn session_files(
    roots: &[PathBuf],
    start_cutoff_day: DayKey,
    cache: Option<&Path>,
) -> Vec<WalkedFile> {
    let trees = session_listing(roots, cache);
    let mut files: Vec<_> = trees
        .into_par_iter()
        .flatten()
        .flat_map(|dir| {
            dir.files.into_par_iter().filter_map(move |name| {
                let file = WalkedFile::stat(dir.path.join(name))?;
                (stamp_day_key(file.stamp)? >= start_cutoff_day).then_some(file)
            })
        })
        .collect();
    let mut seen_stems = HashSet::with_capacity(files.len());
    files.retain(|file| seen_stems.insert(canonical_session_stem(&file.path).to_owned()));
    files
}

fn canonical_session_stem(path: &Path) -> &str {
    let base = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
    base.strip_suffix(".jsonl.zst")
        .or_else(|| base.strip_suffix(".jsonl"))
        .unwrap_or(base)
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
