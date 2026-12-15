//! Research: which file and offset a byte pattern is read from. `LARP_FIND_BYTES`, or the file
//! `%LOCALAPPDATA%\larp\find-bytes.txt` (the launcher does not pass every variable on), holds hex patterns,
//! comma-separated (e.g. `4a20294208a27864,392c1610`); every DirectStorage destination (decoded) and every `ReadFile` buffer (as read)
//! is searched for them, and each hit goes to `%LOCALAPPDATA%\larp\find-bytes.log` with the file, the offset of the
//! read, the size and the bytes around it (at most 40 hits a pattern). Unset, nothing is searched.
use std::io::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

struct Finder {
    patterns: Vec<Vec<u8>>,
    hits: Vec<AtomicU32>,
    first: [bool; 256],
    log: Mutex<Option<std::fs::File>>,
}

const MOST_HITS: u32 = 40;

fn parse(list: &str) -> Vec<Vec<u8>> {
    list.split(',')
        .map(|p| p.trim().replace(' ', ""))
        .filter(|p| p.len() >= 8 && p.len() % 2 == 0)
        .filter_map(|p| (0..p.len()).step_by(2).map(|i| u8::from_str_radix(&p[i..i + 2], 16).ok()).collect())
        .collect()
}

fn finder() -> Option<&'static Finder> {
    static F: OnceLock<Option<Finder>> = OnceLock::new();
    F.get_or_init(|| {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join("AppData").join("Local")))?;
        let dir = local.join("larp");
        let list = std::env::var("LARP_FIND_BYTES")
            .ok()
            .or_else(|| std::fs::read_to_string(dir.join("find-bytes.txt")).ok())?;
        let patterns = parse(&list);
        if patterns.is_empty() {
            return None;
        }
        let mut first = [false; 256];
        for p in &patterns {
            first[p[0] as usize] = true;
        }
        let path = dir.join("find-bytes.log");
        let log = std::fs::File::create(&path).ok();
        tracing::info!(patterns = patterns.len(), log = %path.display(), "find-bytes: searching every read");
        Some(Finder { hits: patterns.iter().map(|_| AtomicU32::new(0)).collect(), patterns, first, log: Mutex::new(log) })
    })
    .as_ref()
}

/// Whether a search is on (so callers skip naming the file when it is not).
pub fn on() -> bool {
    finder().is_some()
}

/// Searches `bytes`, read from `what` (a file name) at `offset` (`kind`: "decoded" or "read").
pub fn search(kind: &str, what: &str, offset: u64, bytes: &[u8]) {
    let Some(f) = finder() else { return };
    for (s, &b) in bytes.iter().enumerate() {
        if !f.first[b as usize] {
            continue;
        }
        for (k, p) in f.patterns.iter().enumerate() {
            if bytes[s..].starts_with(p) && f.hits[k].fetch_add(1, Ordering::Relaxed) < MOST_HITS {
                let (lo, hi) = (s.saturating_sub(0x40), (s + 0x80).min(bytes.len()));
                let mut line = format!(
                    "{kind} {what} offset {offset:#x} size {:#x}: pattern {k} at +{s:#x}\n",
                    bytes.len()
                );
                for (i, chunk) in bytes[lo..hi].chunks(16).enumerate() {
                    line += &format!("  +{:#07x}:", lo + 16 * i);
                    for c in chunk {
                        line += &format!(" {c:02x}");
                    }
                    line.push('\n');
                }
                if let Ok(mut log) = f.log.lock() {
                    if let Some(file) = log.as_mut() {
                        let _ = file.write_all(line.as_bytes());
                        let _ = file.flush();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn patterns_are_hex_pairs_of_at_least_four_bytes() {
        assert_eq!(parse("4a202942, 08 a2 78 64,abc,12"), vec![vec![0x4a, 0x20, 0x29, 0x42], vec![0x08, 0xa2, 0x78, 0x64]]);
        assert!(parse("zzzzzzzz").is_empty());
    }
}
