//! [nvfix] Files the title reads with other bytes than the disk's: a file is
//! laid out again from pieces (its own bytes at other offsets, bytes made here,
//! or bytes of another file), as mods' texture pools need (`mods::textures`).
//!
//! The title reads an overlaid file two ways, and both see the new layout:
//! - DirectStorage (`modules::dstorage`) reads any range of it through
//!   [`Overlay::read`];
//! - a plain `CreateFileW`, which on 1.0.2.1 reads only a pool's head and
//!   chunk table (title+0xF43600: two `ReadFile`s from the start, then
//!   `CloseHandle`), opens [`Overlay::head`] instead: a file holding the
//!   overlay's first bytes ([`Overlay::head_len`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

/// Where a piece's bytes come from.
pub enum Source {
    /// The overlaid file's own bytes from this offset.
    Base(u64),
    /// Bytes made here.
    Bytes(Arc<[u8]>),
    /// Another file's bytes from this offset (opened on first read).
    File(Arc<Extern>),
    /// Zeros.
    Zero,
}

/// Another file read for an overlay, opened once.
pub struct Extern {
    pub path: PathBuf,
    pub offset: u64,
    file: OnceLock<Option<std::fs::File>>,
}

impl Extern {
    pub fn new(path: PathBuf, offset: u64) -> Self {
        Self { path, offset, file: OnceLock::new() }
    }

    fn read(&self, out: &mut [u8], at: u64) -> std::io::Result<()> {
        use std::os::windows::fs::FileExt;
        let file = self.file.get_or_init(|| match std::fs::File::open(&self.path) {
            Ok(f) => Some(f),
            Err(error) => {
                tracing::warn!(path = %self.path.display(), %error, "overlay: a mod file cannot be opened");
                None
            }
        });
        let Some(file) = file else { return Err(std::io::ErrorKind::NotFound.into()) };
        let mut done = 0;
        while done < out.len() {
            match file.seek_read(&mut out[done..], self.offset + at + done as u64)? {
                0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                n => done += n,
            }
        }
        Ok(())
    }
}

/// One run of an overlaid file's bytes.
pub struct Piece {
    /// Where it starts in the overlaid file.
    pub at: u64,
    pub len: u64,
    pub source: Source,
}

/// An overlaid file: its pieces, in order and without gaps, cover `0..len`.
pub struct Overlay {
    pub name: String,
    pieces: Vec<Piece>,
    len: u64,
    head: Option<(PathBuf, u64)>,
}

impl Overlay {
    /// `None` when the pieces leave a gap, overlap or are empty.
    pub fn new(name: String, pieces: Vec<Piece>) -> Option<Self> {
        let mut end = 0;
        for p in &pieces {
            if p.at != end || p.len == 0 {
                return None;
            }
            if let Source::Bytes(b) = &p.source {
                if b.len() as u64 != p.len {
                    return None;
                }
            }
            end = p.at.checked_add(p.len)?;
        }
        (end > 0).then_some(Self { name, pieces, len: end, head: None })
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// The file plain opens get instead, holding the first `len` bytes.
    pub fn set_head(&mut self, path: PathBuf, len: u64) {
        self.head = Some((path, len));
    }

    pub fn head(&self) -> Option<&Path> {
        self.head.as_ref().map(|(p, _)| p.as_path())
    }

    pub fn head_len(&self) -> Option<u64> {
        self.head.as_ref().map(|&(_, n)| n)
    }

    /// Fills `out` from `offset`; `base` reads the overlaid file's own bytes.
    pub fn read(
        &self,
        out: &mut [u8],
        offset: u64,
        mut base: impl FnMut(&mut [u8], u64) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let end = offset
            .checked_add(out.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or(std::io::ErrorKind::UnexpectedEof)?;
        let first = self.pieces.partition_point(|p| p.at + p.len <= offset);
        let mut at = offset;
        for p in &self.pieces[first..] {
            if at >= end {
                break;
            }
            let from = at - p.at;
            let n = (p.len - from).min(end - at) as usize;
            let dst = &mut out[(at - offset) as usize..][..n];
            match &p.source {
                Source::Base(o) => base(dst, o + from)?,
                Source::Bytes(b) => dst.copy_from_slice(&b[from as usize..][..n]),
                Source::File(f) => f.read(dst, from)?,
                Source::Zero => dst.fill(0),
            }
            at += n as u64;
        }
        Ok(())
    }
}

/// A path as overlays compare it: lower case, `\`, no `\.\`, no `\\?\`.
pub fn key(path: &str) -> String {
    let mut s = path.replace('/', "\\").to_lowercase();
    if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_owned();
    }
    while let Some(i) = s.find("\\.\\") {
        s.replace_range(i..i + 2, "");
    }
    s
}

static OVERLAYS: RwLock<Vec<(String, Arc<Overlay>)>> = RwLock::new(Vec::new());

/// Serves `overlay` for the file at `path` (a host path) from now on.
pub fn add(path: &Path, overlay: Overlay) {
    let k = key(&path.to_string_lossy());
    let mut all = OVERLAYS.write().unwrap_or_else(|e| e.into_inner());
    all.retain(|(p, _)| *p != k);
    all.push((k, Arc::new(overlay)));
}

pub fn count() -> usize {
    OVERLAYS.read().map_or(0, |a| a.len())
}

/// The overlay of the file at `path` (a host path), if any.
pub fn find(path: &str) -> Option<Arc<Overlay>> {
    let all = OVERLAYS.read().ok()?;
    if all.is_empty() {
        return None;
    }
    let k = key(path);
    all.iter().find(|(p, _)| *p == k).map(|(_, o)| Arc::clone(o))
}

/// [`find`] for a NUL-less UTF-16 host path.
pub fn find_wide(path: &[u16]) -> Option<Arc<Overlay>> {
    if OVERLAYS.read().map_or(true, |a| a.is_empty()) {
        return None;
    }
    find(&String::from_utf16_lossy(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_across_pieces() {
        let base: Vec<u8> = (0..32).collect();
        let o = Overlay::new(
            "t".into(),
            vec![
                Piece { at: 0, len: 4, source: Source::Bytes(Arc::from(&b"ABCD"[..])) },
                Piece { at: 4, len: 8, source: Source::Base(20) },
                Piece { at: 12, len: 4, source: Source::Zero },
            ],
        )
        .unwrap();
        assert_eq!(o.len(), 16);
        let mut out = [9u8; 10];
        o.read(&mut out, 2, |dst, at| {
            dst.copy_from_slice(&base[at as usize..][..dst.len()]);
            Ok(())
        })
        .unwrap();
        assert_eq!(out, [b'C', b'D', 20, 21, 22, 23, 24, 25, 26, 27]);
        let mut tail = [9u8; 6];
        o.read(&mut tail, 10, |dst, at| {
            dst.copy_from_slice(&base[at as usize..][..dst.len()]);
            Ok(())
        })
        .unwrap();
        assert_eq!(tail, [26, 27, 0, 0, 0, 0]);
        assert!(o.read(&mut [0; 2], 15, |_, _| Ok(())).is_err());
    }

    #[test]
    fn refuses_gaps_and_matches_paths() {
        assert!(Overlay::new("t".into(), vec![Piece { at: 1, len: 1, source: Source::Zero }]).is_none());
        assert_eq!(key("\\\\?\\C:/Games/X/./data/Ttdb/a.TTPF"), "c:\\games\\x\\data\\ttdb\\a.ttpf");
    }
}
