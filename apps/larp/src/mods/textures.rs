//! [nvfix] Mods' texture changes (`.dgtex`, DGTX v2, as VISE's vise-textures reads them), served
//! by the runner itself: each changed `.ttpf` pool is read by the title in a new layout
//! (`larp_hle::overlay`), with the changed textures' data past the stock data.
//!
//! A pool's layout: `RDS5` head (chunk count, address-space size), chunk table, `ETPF` directory
//! (header, 16-byte records, sorted 8-byte keys) and its data, all addressed through the chunk
//! table (word: file offset / 256 in bits 0-25, flags 26-29, address / 4096 in 30-51). A replaced
//! texture's record points at new addresses past the stock ones; new chunk words map those to the
//! `.dgtex` file's data, uncompressed. The table grows, so the directory moves down by whole 256s
//! and every word's file offset moves with it (VISE swaps the title's copy of the table in memory
//! instead; here the title reads the longer one).
//!
//! The title reads a pool's head and table with plain `ReadFile`s (title+0xF43600), and the rest
//! through DirectStorage: the first through a small head file written under
//! `%LOCALAPPDATA%\larp\cache\mod-textures`, the rest from the overlay, whose texture bytes are
//! read from the `.dgtex` files when the title asks for them (none are kept in memory).
//!
//! Found: `<mods>\textures\**\*.dgtex` and `<mods>\<pack>\mods\textures\**\*.dgtex` (a pack folder
//! such as Real Florida Overhaul's). Later paths win a texture two files change. Replacements only:
//! VISE's added textures also need their base mips requested by the script tick (not ported).
//! `LARP_MOD_TEXTURES=0` turns it all off.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use larp_hle::overlay::{Extern, Overlay, Piece, Source};

const HEADER: usize = 512;
const MAX_PIECES: usize = 32;
const MAX_POOL_PATH: usize = 300;

/// One texture change read from a `.dgtex` header.
#[derive(Clone, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub add: bool,
    pub align: u64,
    pub key: u64,
    pub record: [u8; 16],
    pub size: u64,
    pub pieces: Vec<u32>,
    pub pool: String,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// A pool path as `.dgtex` files give it: relative, plain ASCII, no `..`.
pub fn valid_pool(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= MAX_POOL_PATH
        && rel.bytes().all(|c| (0x20..0x7f).contains(&c) && c != b':')
        && rel.split(['\\', '/']).all(|part| !part.is_empty() && part != "..")
}

/// Reads a `.dgtex` header; `len` is the whole file's length.
pub fn parse(head: &[u8], len: u64, path: PathBuf) -> Result<Item, String> {
    if head.len() < HEADER || &head[..4] != b"DGTX" {
        return Err("not a .dgtex file".into());
    }
    let version = u32_at(head, 4);
    if version != 2 {
        return Err(format!("unsupported .dgtex version {version}"));
    }
    let add = match u32_at(head, 8) {
        1 => false,
        2 => true,
        a => return Err(format!("unknown texture action {a}")),
    };
    let align = u64::from(u32_at(head, 12));
    if align != 4096 && align != 65536 {
        return Err(format!("bad texture alignment {align}"));
    }
    let size = u64::from(u32_at(head, 40));
    let count = u32_at(head, 44) as usize;
    let pool_len = usize::from(u16_at(head, 176));
    if count == 0 || count > MAX_PIECES || pool_len == 0 || pool_len > MAX_POOL_PATH {
        return Err("damaged header".into());
    }
    if len != HEADER as u64 + size {
        return Err("the file's size does not match its data size".into());
    }
    let pieces: Vec<u32> = (0..count).map(|i| u32_at(head, 48 + i * 4)).collect();
    if pieces.iter().any(|&p| p == 0 || p % 4096 != 0) {
        return Err("a data piece is not a whole number of 4 KiB pages".into());
    }
    if pieces.iter().map(|&p| u64::from(p)).sum::<u64>() != size {
        return Err("the data pieces do not add up to the texture data".into());
    }
    let pool = String::from_utf8_lossy(&head[178..178 + pool_len]).replace('/', "\\");
    if !valid_pool(&pool) {
        return Err(format!("bad pool path '{pool}'"));
    }
    Ok(Item {
        path,
        add,
        align,
        key: u64_at(head, 16),
        record: head[24..40].try_into().unwrap(),
        size,
        pieces,
        pool,
    })
}

/// The parts of a stock pool its new layout needs.
#[derive(Clone, Debug)]
pub struct Stock {
    pub file_size: u64,
    pub size_word: u64,
    pub chunks: Vec<u64>,
    pub etpf: u64,
    pub records: Vec<u8>,
    pub keys: Vec<u64>,
    /// The 16 bytes after the chunk table.
    pub after_table: [u8; 16],
    /// The ETPF header: magic, ?, texture count, length of what follows the keys.
    pub header: [u8; 16],
}

impl Stock {
    fn virtual_size(&self) -> u64 {
        self.size_word & 0x00FF_FFFF_FFFF_FFFF
    }

    /// Reads a pool's head, chunk table and directory.
    pub fn read(path: &Path) -> Result<Self, String> {
        use std::os::windows::fs::FileExt;
        let file = std::fs::File::open(path).map_err(|e| format!("cannot open the pool: {e}"))?;
        let file_size = file.metadata().map_err(|e| e.to_string())?.len();
        let read = |at: u64, len: usize| -> Result<Vec<u8>, String> {
            let mut buf = vec![0; len];
            let mut done = 0;
            while done < len {
                match file.seek_read(&mut buf[done..], at + done as u64) {
                    Ok(0) => return Err("the pool ends early".into()),
                    Ok(n) => done += n,
                    Err(e) => return Err(e.to_string()),
                }
            }
            Ok(buf)
        };
        let head = read(0, 16)?;
        if &head[..4] != b"RDS5" {
            return Err("no RDS5 head".into());
        }
        let count = u32_at(&head, 4) as usize;
        if !(3..=4_000_000).contains(&count) {
            return Err("impossible chunk count".into());
        }
        let chunks: Vec<u64> = read(16, count * 8)?.chunks_exact(8).map(|c| u64_at(c, 0)).collect();
        let etpf = (24 + (count as u64 - 1) * 8).div_ceil(256) * 256;
        let eh = read(etpf, 16)?;
        if &eh[..4] != b"ETPF" {
            return Err("no ETPF header".into());
        }
        let n = u32_at(&eh, 8) as usize;
        if n == 0 || n > 1_000_000 {
            return Err("impossible texture count".into());
        }
        let records = read(etpf + 16, n * 16)?;
        let keys: Vec<u64> = read(etpf + 16 + n as u64 * 16, n * 8)?.chunks_exact(8).map(|c| u64_at(c, 0)).collect();
        let after_table = read(16 + count as u64 * 8, 16)?.try_into().unwrap();
        let header = eh[..16].try_into().unwrap();
        let stock = Self { file_size, size_word: u64_at(&head, 8), chunks, etpf, records, keys, after_table, header };
        stock.check()?;
        Ok(stock)
    }

    fn check(&self) -> Result<(), String> {
        let end = *self.chunks.last().ok_or("no chunks")?;
        let vsize = self.virtual_size();
        if (end & 0x3FF_FFFF) * 256 != self.file_size || ((end >> 30) & 0x3F_FFFF) * 4096 != vsize || vsize % 4096 != 0 {
            return Err("the chunk table's end word is not as expected".into());
        }
        if self.keys.windows(2).any(|w| w[1] <= w[0]) {
            return Err("the pool's keys are not sorted".into());
        }
        Ok(())
    }
}

fn chunk_word(file_at: u64, virtual_at: u64) -> u64 {
    (file_at / 256) | ((virtual_at / 4096) << 30)
}

/// A pool's new layout.
pub struct Plan {
    pub pieces: Vec<Piece>,
    /// The bytes plain reads of the head and chunk table get.
    pub head_len: u64,
    pub replaced: usize,
    /// The keys of added textures, whose base mips the script tick requests ([`BaseMips`]).
    pub added: Vec<u64>,
    pub skipped: Vec<String>,
}

/// Plans `items` (one pool's, sorted, one per key) against the stock pool.
pub fn plan(stock: &Stock, items: &[&Item]) -> Result<Plan, String> {
    stock.check()?;
    let count = stock.chunks.len();
    let vsize = stock.virtual_size();
    let mut records = stock.records.clone();
    let mut words: Vec<u64> = stock.chunks[..count - 1].to_vec();
    let mut region: Vec<(u64, Source)> = Vec::new();
    let mut va = vsize;
    let file_of = |v: u64| stock.file_size + (v - vsize);
    let mut skipped = Vec::new();
    let mut replaced = 0;
    let mut keys = stock.keys.clone();
    let mut added = Vec::new();
    // Replacements keep their places; additions go after the last key, in key order (as VISE).
    let ordered = items.iter().filter(|i| !i.add).chain(items.iter().filter(|i| i.add));
    for item in ordered {
        let name = item.path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned());
        let idx = if item.add {
            if keys.last().is_some_and(|&last| item.key <= last) {
                skipped.push(format!("{name}: the new key {:016X} does not sort after the pool's last key", item.key));
                continue;
            }
            keys.push(item.key);
            records.extend_from_slice(&[0; 16]);
            added.push(item.key);
            keys.len() - 1
        } else {
            match stock.keys.binary_search(&item.key) {
                Ok(idx) => idx,
                Err(_) => {
                    skipped.push(format!("{name}: {:016X} is not in this pool", item.key));
                    continue;
                }
            }
        };
        let aligned = va.div_ceil(item.align) * item.align;
        if aligned != va {
            words.push(chunk_word(file_of(va), va));
            region.push((aligned - va, Source::Zero));
            va = aligned;
        }
        if (va + item.size) / 4096 > 0x1F_FFFF || file_of(va + item.size) / 256 > 0x3FF_FFFF {
            return Err("the new data does not fit in the pool's address space".into());
        }
        let mut rec = item.record;
        let word = (u32_at(&rec, 8) & !0x1F_FFFF) | (va / 4096) as u32;
        rec[8..12].copy_from_slice(&word.to_le_bytes());
        records[idx * 16..idx * 16 + 16].copy_from_slice(&rec);
        region.push((item.size, Source::File(Arc::new(Extern::new(item.path.clone(), HEADER as u64)))));
        for &piece in &item.pieces {
            words.push(chunk_word(file_of(va), va));
            va += u64::from(piece);
        }
        if !item.add {
            replaced += 1;
        }
    }
    if replaced + added.len() == 0 {
        return Err("nothing to change".into());
    }
    // The title packs the texture's index above a 15-bit slot in a texture-set reference
    // (1.0.2.1 title+0x513FF10): an added one must not alias another (VISE's limit).
    if !added.is_empty() && keys.len() > 0x8000 {
        return Err("the added textures' indices do not fit a texture-set reference".into());
    }
    // The directory grows by 24 bytes a texture, into what follows the keys (header +12 gives its
    // length; the title's loader skips it, title+0x3BDD5F4): it has to fit there.
    let skip = u64::from(u32_at(&stock.header, 12));
    if added.len() as u64 * 24 > skip {
        return Err("the added textures do not fit in the pool's directory".into());
    }
    let end = stock.chunks[count - 1];
    words.push(chunk_word(file_of(va), va) | (end & !((1u64 << 52) - 1)) | (end & (15 << 26)));

    // The longer table moves the directory down. The title also reads the 16 bytes after the table
    // (into its pool record): they get the stock ones (zeros, or the ETPF header where no gap was).
    let new_count = words.len() as u64;
    let mut new_etpf = (16 + new_count * 8).div_ceil(256) * 256;
    if new_etpf - (16 + new_count * 8) < 16 {
        new_etpf += 256;
    }
    let delta = new_etpf - stock.etpf;
    let after_table = stock.after_table;
    for w in &mut words {
        let at = (*w & 0x3FF_FFFF) + delta / 256;
        if at > 0x3FF_FFFF {
            return Err("the moved data does not fit the chunk table".into());
        }
        *w = (*w & !0x3FF_FFFF) | at;
    }
    let mut prefix = Vec::with_capacity(new_etpf as usize);
    prefix.extend_from_slice(b"RDS5");
    prefix.extend_from_slice(&(new_count as u32).to_le_bytes());
    prefix.extend_from_slice(&((stock.size_word & !0x00FF_FFFF_FFFF_FFFF) | va).to_le_bytes());
    for w in &words {
        prefix.extend_from_slice(&w.to_le_bytes());
    }
    prefix.extend_from_slice(&after_table);
    prefix.resize(new_etpf as usize, 0);

    let n1 = keys.len() as u64;
    let mut header = stock.header;
    header[8..12].copy_from_slice(&(n1 as u32).to_le_bytes());
    let key_bytes: Vec<u8> = keys.iter().flat_map(|k| k.to_le_bytes()).collect();
    let dir = 16 + n1 * 24;
    let mut pieces = vec![
        Piece { at: 0, len: new_etpf, source: Source::Bytes(prefix.into()) },
        Piece { at: new_etpf, len: 16, source: Source::Bytes(header.to_vec().into()) },
        Piece { at: new_etpf + 16, len: n1 * 16, source: Source::Bytes(records.into()) },
        Piece { at: new_etpf + 16 + n1 * 16, len: n1 * 8, source: Source::Bytes(key_bytes.into()) },
        Piece { at: new_etpf + dir, len: stock.file_size - (stock.etpf + dir), source: Source::Base(stock.etpf + dir) },
    ];
    let mut at = stock.file_size + delta;
    for (len, source) in region {
        pieces.push(Piece { at, len, source });
        at += len;
    }
    let head_len = ((0x101f + new_count * 8) & !0xfff).min(at);
    Ok(Plan { pieces, head_len, replaced, added, skipped })
}

/// Added textures' base mips, requested through the title's texture sets on the script tick
/// (VISE vise-textures' `BaseMipSet`, 1.0.2.1): a cloned shader slot names an added key without
/// a reference that would stream it in, so a tier-zero set holds its base mips for the session.
pub mod base_mips {
    use std::sync::Mutex;

    const FIND: usize = 0x4F6_6960;
    const REQUEST: (usize, u64) = (0x2E_AEB0, 0x8348_5355_5756_5641);
    const LOADED: (usize, u64) = (0x4E3_EE00, 0x4804_A8D4_C105_8B48);
    const SET_POOL: usize = 0x98C_C208;
    const NODE_POOL: usize = 0x98C_C210;
    const ENTRY_POOL: usize = 0x98D_26A0;
    const SET_QUEUE: usize = 0x98C_C258;
    const SET_STORAGE: usize = 0x98C_C2C8;
    const NODE_STORAGE: usize = 0x98C_C2D8;
    /// The title copies a set's keys onto its stack and packs their count in 14 bits.
    const MAX_KEYS: usize = 256;
    const INVALID: u32 = 0x8000_0000;

    #[repr(C)]
    struct Keys {
        data: *const u64,
        count: u32,
    }

    struct Api {
        find: extern "C" fn(u64) -> *const std::ffi::c_void,
        request: extern "C" fn(*mut u32, *const Keys, u8, u8, u8),
        loaded: extern "C" fn(u32) -> bool,
    }

    struct Set {
        pool: String,
        keys: Vec<u64>,
        handle: u32,
        resident: bool,
        /// Seconds spent waiting for the title to find every key.
        waited: f64,
    }

    /// Seconds a set waits for keys the title does not find before it is requested without them.
    const FIND_WAIT: f64 = 30.0;

    struct State {
        base: usize,
        api: Option<Api>,
        owner: u64,
        sets: Vec<Set>,
        wait: f64,
        failed: bool,
    }

    static STATE: Mutex<Option<State>> = Mutex::new(None);

    fn word(base: usize, rva: usize) -> u64 {
        // SAFETY: a mapped address of the title's image.
        unsafe { std::ptr::read_unaligned((base + rva) as *const u64) }
    }

    /// The start of `find`: its thread-block load (`mov rax, gs:[0x58]`) may be a call to the
    /// loader's thunk and a 4-byte nop where the title is mapped as a library.
    fn is_find(code: &[u8]) -> bool {
        const STOCK: [u8; 23] = [
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48, 0x89, 0xCE, 0x48,
            0x8B, 0x00, 0x83, 0xB8, 0x20,
        ];
        let redirected = code[5] == 0xE8 && code[10..14] == [0x0F, 0x1F, 0x40, 0x00];
        code[..5] == STOCK[..5] && (redirected || code[5..14] == STOCK[5..14]) && code[14..23] == STOCK[14..23]
    }

    fn bind(base: usize) -> Option<Api> {
        // SAFETY: 23 bytes of the title's code.
        let code = unsafe { std::slice::from_raw_parts((base + FIND) as *const u8, 23) };
        if !is_find(code) || word(base, REQUEST.0) != REQUEST.1 || word(base, LOADED.0) != LOADED.1 {
            return None;
        }
        // SAFETY: the title's functions, their first bytes checked.
        unsafe {
            Some(Api {
                find: std::mem::transmute::<usize, extern "C" fn(u64) -> *const std::ffi::c_void>(base + FIND),
                request: std::mem::transmute::<usize, extern "C" fn(*mut u32, *const Keys, u8, u8, u8)>(base + REQUEST.0),
                loaded: std::mem::transmute::<usize, extern "C" fn(u32) -> bool>(base + LOADED.0),
            })
        }
    }

    /// Room in the title's pools for a set of `count` keys (its allocator traps when full).
    fn can_request(base: usize, count: usize) -> bool {
        let available = |rva: usize, needed: usize| {
            let pool = word(base, rva) as usize;
            if pool == 0 {
                return false;
            }
            // SAFETY: the title's pool header (capacity in the high half at +8, used at +16).
            let (capacity, used) = unsafe {
                (std::ptr::read_unaligned((pool + 8) as *const u64) >> 32, u64::from(std::ptr::read_unaligned((pool + 16) as *const u32)))
            };
            capacity >= used + needed as u64
        };
        word(base, SET_STORAGE) != 0
            && word(base, NODE_STORAGE) != 0
            && word(base, SET_QUEUE + 8) != 0
            && word(base, SET_QUEUE + 0x20) != 0
            && (word(base, SET_QUEUE) >> 32) & 0xFFFF != 0xFFFF
            && available(SET_POOL, 1)
            && available(NODE_POOL, count)
            && available(ENTRY_POOL, count)
    }

    /// Holds `keys` (per pool) for requests once the title has their pools' index.
    pub fn start(base: usize, keys: Vec<(String, Vec<u64>)>) {
        let sets: Vec<Set> = keys
            .into_iter()
            .flat_map(|(pool, keys)| {
                keys.chunks(MAX_KEYS).map(|c| Set { pool: pool.clone(), keys: c.to_vec(), handle: INVALID, resident: false, waited: 0.0 }).collect::<Vec<_>>()
            })
            .collect();
        if sets.is_empty() || base == 0 {
            return;
        }
        *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State { base, api: None, owner: 0, sets, wait: 0.0, failed: false });
        larp_hle::script::on_tick(std::sync::Arc::new(tick));
    }

    fn tick(dt: f64) {
        let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_mut() else { return };
        st.wait -= dt;
        if st.failed || st.wait > 0.0 || st.sets.iter().all(|s| s.resident) {
            return;
        }
        st.wait = 0.25;
        if st.api.is_none() {
            st.api = bind(st.base);
            if st.api.is_none() {
                st.failed = true;
                tracing::warn!("mod textures: the title's texture-set functions are not as expected; added textures' base mips not requested");
                return;
            }
        }
        // Handles index one instance of the title's set pools, which it can make again.
        let owner = word(st.base, SET_POOL);
        if st.owner != 0 && owner != st.owner {
            for s in &mut st.sets {
                s.handle = INVALID;
                s.resident = false;
            }
            st.owner = 0;
        }
        let (base, api) = (st.base, st.api.as_ref().unwrap());
        for s in &mut st.sets {
            if s.resident {
                continue;
            }
            if s.handle & 0x1FFF_FFFF != 0 {
                s.resident = (api.loaded)(s.handle);
                if s.resident {
                    tracing::info!(pool = s.pool, textures = s.keys.len(), "mod textures: added textures' base mips loaded");
                }
                continue;
            }
            // The keys go in the index before it is published: wait until the title finds them all,
            // or for a while, then request the ones it finds.
            let missing = s.keys.iter().filter(|&&k| (api.find)(k).is_null()).count();
            if missing > 0 {
                s.waited += 0.25;
                if missing == s.keys.len() || s.waited < FIND_WAIT {
                    continue;
                }
                let lost: Vec<String> = s.keys.iter().filter(|&&k| (api.find)(k).is_null()).map(|k| format!("{k:016X}")).collect();
                tracing::warn!(pool = s.pool, keys = lost.join(" "), "mod textures: added keys the title does not find; the set requested without them");
                s.keys.retain(|&k| !(api.find)(k).is_null());
            }
            if !can_request(base, s.keys.len()) {
                continue;
            }
            st.owner = owner;
            let keys = Keys { data: s.keys.as_ptr(), count: s.keys.len() as u32 };
            (api.request)(&mut s.handle, &keys, 0, 0, 0);
            tracing::info!(pool = s.pool, textures = s.keys.len(), "mod textures: added textures' base mips requested");
        }
    }

    /// Says where each set of added keys that holds one of `keys` is (the log's start is gone by
    /// the time a player looks at a phone).
    pub fn say(keys: &[u64]) {
        let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(st) = guard.as_ref() else {
            tracing::info!("mod textures: no added textures' base mips to request");
            return;
        };
        for s in st.sets.iter().filter(|s| s.keys.iter().any(|k| keys.contains(k))) {
            tracing::info!(
                pool = s.pool,
                textures = s.keys.len(),
                requested = s.handle & 0x1FFF_FFFF != 0,
                resident = s.resident,
                waited = s.waited,
                failed = st.failed,
                "mod textures: added textures' base mips"
            );
        }
    }

    #[cfg(test)]
    #[test]
    fn keys_layout_and_find_check() {
        assert_eq!(std::mem::offset_of!(Keys, count), 8);
        let mut stock = [
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48, 0x89, 0xCE, 0x48,
            0x8B, 0x00, 0x83, 0xB8, 0x20,
        ];
        assert!(is_find(&stock));
        stock[5] = 0xE8;
        stock[10..14].copy_from_slice(&[0x0F, 0x1F, 0x40, 0x00]);
        assert!(is_find(&stock));
        stock[20] = 0;
        assert!(!is_find(&stock));
    }
}

/// Every `.dgtex` under `dir`, sorted by path.
fn dgtex_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            dgtex_files(&path, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dgtex")) {
            out.push(path);
        }
    }
}

/// The texture folders of the mods folders.
pub fn texture_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for root in super::mod_dirs() {
        dirs.push(root.join("textures"));
        if let Ok(entries) = std::fs::read_dir(&root) {
            let mut packs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            packs.sort();
            dirs.extend(packs.into_iter().map(|p| p.join("mods").join("textures")));
        }
    }
    dirs.retain(|d| d.is_dir());
    dirs
}

fn read_items(files: &[PathBuf]) -> Vec<Item> {
    use std::io::Read;
    let mut items = Vec::new();
    for path in files {
        let result = std::fs::File::open(path).map_err(|e| e.to_string()).and_then(|mut f| {
            let len = f.metadata().map_err(|e| e.to_string())?.len();
            let mut head = [0; HEADER];
            f.read_exact(&mut head).map_err(|e| e.to_string())?;
            parse(&head, len, path.clone())
        });
        match result {
            Ok(item) => items.push(item),
            Err(why) => tracing::warn!(file = %path.display(), why, "mod textures: skipped"),
        }
    }
    items
}

/// Groups items by pool (case ignored), the later file winning a key two change.
pub fn by_pool(items: Vec<Item>) -> BTreeMap<String, Vec<Item>> {
    let mut pools: BTreeMap<String, BTreeMap<u64, Item>> = BTreeMap::new();
    for item in items {
        pools.entry(item.pool.to_ascii_lowercase()).or_default().insert(item.key, item);
    }
    pools.into_iter().map(|(k, v)| (k, v.into_values().collect())).collect()
}

fn head_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("larp"))
        .unwrap_or_else(std::env::temp_dir)
        .join("cache")
        .join("mod-textures")
}

/// A phone's own pictures (a `phone-<id>` folder, `super::phones`): each goes in as a texture of
/// its own beside the one it changes, under a key of its own (in the top of the key range, as a
/// pool's added keys sort after its own), and the GPU layer shows it in that one's place while
/// the phone is the player's (`larp_gpu::alternates`).
fn phone_pictures(items: Vec<Item>) -> Vec<Item> {
    let mut pairs = Vec::new();
    let items: Vec<Item> = items
        .into_iter()
        .map(|mut item| {
            if let Some(phone) = super::phones::profile_of(&item.path).filter(|_| !item.add) {
                let ours = phone_key(&phone, item.key);
                pairs.push((phone, item.key, ours));
                item.add = true;
                item.key = ours;
            }
            item
        })
        .collect();
    if !pairs.is_empty() {
        tracing::info!(pictures = pairs.len(), "mod textures: phones' own pictures, shown while that phone is the player's");
        larp_hle::alternates::set(pairs);
        // Their whole chains, which the GPU layer makes into textures of its own: the title's
        // streaming brings only the small levels of a texture nothing of its draws.
        let files = items
            .iter()
            .filter(|i| i.add && super::phones::profile_of(&i.path).is_some())
            .filter_map(|i| match std::fs::read(&i.path) {
                Ok(bytes) if bytes.len() > HEADER => Some((i.key, i.record, bytes[HEADER..].to_vec())),
                Ok(_) => None,
                Err(e) => {
                    tracing::warn!(file = %i.path.display(), error = %e, "mod textures: a phone's picture not read");
                    None
                }
            })
            .collect();
        larp_hle::alternates::files(files);
    }
    items
}

/// The keys the phones' pictures went in under.
static PHONE_KEYS: std::sync::OnceLock<Vec<u64>> = std::sync::OnceLock::new();

/// Says whether the phones' pictures' base mips are in (`base_mips::say`).
pub fn say_phone_mips() {
    if let Some(keys) = PHONE_KEYS.get().filter(|k| !k.is_empty()) {
        base_mips::say(keys);
    }
}

/// The key a phone's picture for the title's texture `key` goes in under: in the top 2^40 of
/// the key range, above a pool's own keys (a large pool's last key is near 0xFFF8…, and keys
/// below it are not added: `plan`).
fn phone_key(phone: &str, key: u64) -> u64 {
    0xFFFF_FF00_0000_0000 | larp_hle::pictures::key(&format!("larp_phone_{phone}_{key:016x}")) >> 24
}

/// Plans and serves every mod's texture changes. Call before the title runs (1.0.2.1).
pub fn start(game_dir: Option<&Path>, image_base: usize) {
    if std::env::var("LARP_MOD_TEXTURES").is_ok_and(|v| v.trim() == "0") {
        tracing::info!("mod textures: off (LARP_MOD_TEXTURES=0)");
        return;
    }
    let mut files = Vec::new();
    for dir in texture_dirs() {
        dgtex_files(&dir, &mut files);
    }
    if files.is_empty() {
        return;
    }
    let Some(game_dir) = game_dir else {
        tracing::warn!("mod textures: no game folder; nothing changed");
        return;
    };
    let started = std::time::Instant::now();
    let items = phone_pictures(read_items(&files));
    // The phones' pictures are requested in sets of their own, so another mod's key the title
    // does not find cannot hold them back (`base_mips`).
    let phone_keys: std::collections::HashSet<u64> =
        items.iter().filter(|i| i.add && super::phones::profile_of(&i.path).is_some()).map(|i| i.key).collect();
    let _ = PHONE_KEYS.set(phone_keys.iter().copied().collect());
    let pools = by_pool(items);
    let heads = head_dir();
    let _ = std::fs::create_dir_all(&heads);
    let (mut served, mut textures) = (0, 0);
    let mut added = Vec::new();
    for (key, items) in pools {
        let rel = items[0].pool.clone();
        let path = game_dir.join(&rel);
        let refs: Vec<&Item> = items.iter().collect();
        let result = Stock::read(&path).and_then(|stock| plan(&stock, &refs).map(|p| (stock, p)));
        let (_, planned) = match result {
            Ok(r) => r,
            Err(why) => {
                tracing::warn!(pool = rel, files = items.len(), why, "mod textures: pool not changed");
                continue;
            }
        };
        for s in &planned.skipped {
            tracing::warn!(pool = rel, "mod textures: {s}");
        }
        let Some(mut overlay) = Overlay::new(rel.clone(), planned.pieces) else {
            tracing::warn!(pool = rel, "mod textures: bad layout; pool not changed");
            continue;
        };
        let head_path = heads.join(format!("{}.head", key.replace(['\\', '/'], "_")));
        let mut head = vec![0; planned.head_len as usize];
        let base = std::fs::File::open(&path);
        let wrote = base.map_err(|e| e.to_string()).and_then(|base| {
            use std::os::windows::fs::FileExt;
            overlay
                .read(&mut head, 0, |dst, at| {
                    let mut done = 0;
                    while done < dst.len() {
                        match base.seek_read(&mut dst[done..], at + done as u64)? {
                            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                            n => done += n,
                        }
                    }
                    Ok(())
                })
                .map_err(|e| e.to_string())?;
            std::fs::write(&head_path, &head).map_err(|e| e.to_string())
        });
        if let Err(why) = wrote {
            tracing::warn!(pool = rel, why, "mod textures: cannot write the pool's head; pool not changed");
            continue;
        }
        overlay.set_head(head_path, planned.head_len);
        tracing::info!(pool = rel, replaced = planned.replaced, added = planned.added.len(), len = overlay.len(), "mod textures: pool changed");
        let (phones, others): (Vec<u64>, Vec<u64>) = planned.added.iter().partition(|k| phone_keys.contains(k));
        for keys in [phones, others] {
            if !keys.is_empty() {
                added.push((rel.clone(), keys));
            }
        }
        larp_hle::overlay::add(&path, overlay);
        served += 1;
        textures += planned.replaced + planned.added.len();
    }
    tracing::info!(files = files.len(), pools = served, textures, ms = started.elapsed().as_millis() as u64, "mod textures: ready");
    base_mips::start(image_base, added);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_s_pictures_go_in_beside_the_title_s() {
        let item = |path: &str| Item { path: path.into(), add: false, align: 4096, key: 0x1234, record: [0; 16], size: 4096, pieces: vec![4096], pool: "p".into() };
        let out = phone_pictures(vec![item(r"C:\m\textures\phone-iphone_18_pro\a.dgtex"), item(r"C:\m\textures\b.dgtex")]);
        assert!(out[0].add && out[0].key >= 0xFFFF_FF00_0000_0000 && out[0].key != phone_key("s23_ultra", 0x1234));
        assert!(!out[1].add && out[1].key == 0x1234);
    }

    fn dgtex(key: u64, pool: &str, pieces: &[u32]) -> Vec<u8> {
        let size: u32 = pieces.iter().sum();
        let mut h = vec![0u8; HEADER];
        h[..4].copy_from_slice(b"DGTX");
        h[4..8].copy_from_slice(&2u32.to_le_bytes());
        h[8..12].copy_from_slice(&1u32.to_le_bytes());
        h[12..16].copy_from_slice(&4096u32.to_le_bytes());
        h[16..24].copy_from_slice(&key.to_le_bytes());
        h[24..40].copy_from_slice(&[0xAB; 16]);
        h[40..44].copy_from_slice(&size.to_le_bytes());
        h[44..48].copy_from_slice(&(pieces.len() as u32).to_le_bytes());
        for (i, p) in pieces.iter().enumerate() {
            h[48 + i * 4..52 + i * 4].copy_from_slice(&p.to_le_bytes());
        }
        h[176..178].copy_from_slice(&(pool.len() as u16).to_le_bytes());
        h[178..178 + pool.len()].copy_from_slice(pool.as_bytes());
        h
    }

    /// A small stock pool: 3 chunks (directory, data, end), 2 textures.
    fn stock() -> (Stock, Vec<u8>) {
        let count = 3u64;
        let etpf = (24 + (count - 1) * 8).div_ceil(256) * 256;
        let dir_len = 16 + 2 * 16 + 2 * 8;
        let file_size = etpf + 4096 + 8192;
        let vsize = 4096 + 8192;
        let chunks = vec![chunk_word(etpf, 0), chunk_word(etpf + 4096, 4096), chunk_word(file_size, vsize) | (0x16u64 << 56)];
        let mut file = vec![0u8; file_size as usize];
        file[..4].copy_from_slice(b"RDS5");
        file[4..8].copy_from_slice(&(count as u32).to_le_bytes());
        file[8..16].copy_from_slice(&((0x16u64 << 56) | vsize).to_le_bytes());
        for (i, w) in chunks.iter().enumerate() {
            file[16 + i * 8..24 + i * 8].copy_from_slice(&w.to_le_bytes());
        }
        let e = etpf as usize;
        file[e..e + 4].copy_from_slice(b"ETPF");
        file[e + 8..e + 12].copy_from_slice(&2u32.to_le_bytes());
        file[e + 12..e + 16].copy_from_slice(&48u32.to_le_bytes());
        for (i, k) in [10u64, 20].iter().enumerate() {
            file[e + 16 + i * 16..e + 32 + i * 16].copy_from_slice(&[i as u8 + 1; 16]);
            file[e + 48 + i * 8..e + 56 + i * 8].copy_from_slice(&k.to_le_bytes());
        }
        for (i, b) in file[e + dir_len..].iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        let records = file[e + 16..e + 48].to_vec();
        (Stock { file_size, size_word: (0x16 << 56) | vsize, chunks, etpf, records, keys: vec![10, 20], after_table: [0; 16], header: file[e..e + 16].try_into().unwrap() }, file)
    }

    #[test]
    fn parses_and_refuses() {
        let h = dgtex(20, "data\\ttdb\\a.ttpf", &[4096, 8192]);
        let item = parse(&h, 512 + 12288, "x.dgtex".into()).unwrap();
        assert_eq!((item.key, item.size, item.pieces.len(), item.add), (20, 12288, 2, false));
        assert!(parse(&h, 512 + 4096, "x".into()).is_err());
        assert!(parse(&dgtex(1, "..\\x", &[4096]), 512 + 4096, "x".into()).is_err());
        assert!(!valid_pool("C:\\x"));
    }

    #[test]
    fn a_replacement_moves_the_directory_and_maps_the_new_data() {
        let (stock, file) = stock();
        let tmp = std::env::temp_dir().join(format!("larp-dgtex-{}", std::process::id()));
        let data: Vec<u8> = (0..12288u32).map(|i| (i * 7) as u8).collect();
        let mut body = dgtex(20, "p.ttpf", &[4096, 8192]);
        body.extend_from_slice(&data);
        std::fs::write(&tmp, &body).unwrap();
        let mut item = parse(&body[..512], body.len() as u64, tmp.clone()).unwrap();
        let missing = Item { key: 15, ..item.clone() };
        item.path = tmp.clone();
        let p = plan(&stock, &[&missing, &item]).unwrap();
        assert_eq!((p.replaced, p.skipped.len()), (1, 1));
        let o = Overlay::new("p".into(), p.pieces).unwrap();
        let mut all = vec![0u8; o.len() as usize];
        o.read(&mut all, 0, |dst, at| {
            dst.copy_from_slice(&file[at as usize..][..dst.len()]);
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&tmp).ok();
        // Read back as the title would.
        let new = Stock::read_bytes(&all).unwrap();
        assert_eq!(new.chunks.len(), 2 + 2 + 1);
        assert_eq!(new.keys, vec![10, 20]);
        assert_eq!(new.records[..16], stock.records[..16]);
        let addr = u32_at(&new.records, 16 + 8) & 0x1F_FFFF;
        assert_eq!(u64::from(addr) * 4096, 12288);
        // Every stock chunk still finds its stock bytes; the new ones find the texture.
        let resolve = |v: u64| {
            let i = new.chunks.iter().rposition(|w| ((w >> 30) & 0x3F_FFFF) * 4096 <= v).unwrap();
            let w = new.chunks[i];
            (w & 0x3FF_FFFF) * 256 + (v - ((w >> 30) & 0x3F_FFFF) * 4096)
        };
        assert_eq!(all[resolve(4096 + 100) as usize], file[(stock.etpf + 4096 + 100) as usize]);
        assert_eq!(&all[resolve(12288) as usize..][..12288], &data[..]);
        assert_eq!(p.head_len, 4096);
    }

    #[test]
    fn an_addition_goes_after_the_last_key_with_its_record() {
        let (stock, file) = stock();
        let tmp = std::env::temp_dir().join(format!("larp-dgtex-add-{}", std::process::id()));
        let data: Vec<u8> = (0..4096u32).map(|i| (i * 3) as u8).collect();
        let mut body = dgtex(30, "p.ttpf", &[4096]);
        body[8..12].copy_from_slice(&2u32.to_le_bytes());
        body.extend_from_slice(&data);
        std::fs::write(&tmp, &body).unwrap();
        let item = parse(&body[..512], body.len() as u64, tmp.clone()).unwrap();
        assert!(item.add);
        let low = Item { key: 5, ..item.clone() };
        let p = plan(&stock, &[&low, &item]).unwrap();
        assert_eq!((p.replaced, p.added.clone(), p.skipped.len()), (0, vec![30], 1));
        let o = Overlay::new("p".into(), p.pieces).unwrap();
        let mut all = vec![0u8; o.len() as usize];
        o.read(&mut all, 0, |dst, at| {
            dst.copy_from_slice(&file[at as usize..][..dst.len()]);
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&tmp).ok();
        let new = Stock::read_bytes(&all).unwrap();
        assert_eq!(new.keys, vec![10, 20, 30]);
        assert_eq!(u32_at(&new.header, 8), 3);
        assert_eq!(new.records[..32], stock.records[..]);
        assert_eq!(u64::from(u32_at(&new.records, 32 + 8) & 0x1F_FFFF) * 4096, 12288);
    }

    /// The real pack against the real game (both outside the repository), read only.
    #[test]
    fn the_real_pools_plan_when_present() {
        let (Some(pack), Some(game)) = (std::env::var_os("LARP_FLORIDA_TEST_DIR"), std::env::var_os("LARP_GAME_TEST_DIR")) else { return };
        let mut files = Vec::new();
        dgtex_files(&PathBuf::from(pack).join("mods").join("textures"), &mut files);
        let pools = by_pool(read_items(&files));
        let (mut ok, mut replaced) = (0, 0);
        for items in pools.values() {
            let path = PathBuf::from(&game).join(&items[0].pool);
            let Ok(stock) = Stock::read(&path) else { continue };
            let refs: Vec<&Item> = items.iter().collect();
            let p = plan(&stock, &refs).unwrap_or_else(|e| panic!("{}: {e}", items[0].pool));
            assert!(Overlay::new(String::new(), p.pieces).is_some());
            ok += 1;
            replaced += p.replaced;
        }
        eprintln!("{ok} pools, {replaced} textures");
        assert!(ok >= 30 && replaced > 2800, "{ok} {replaced}");
    }
}

#[cfg(test)]
impl Stock {
    /// [`Stock::read`] over bytes in memory.
    fn read_bytes(b: &[u8]) -> Result<Self, String> {
        let count = u32_at(b, 4) as usize;
        let chunks: Vec<u64> = b[16..16 + count * 8].chunks_exact(8).map(|c| u64_at(c, 0)).collect();
        let etpf = (24 + (count as u64 - 1) * 8).div_ceil(256) * 256;
        let e = etpf as usize;
        if &b[e..e + 4] != b"ETPF" {
            return Err("no ETPF".into());
        }
        let n = u32_at(b, e + 8) as usize;
        let s = Self {
            file_size: b.len() as u64,
            size_word: u64_at(b, 8),
            chunks,
            etpf,
            records: b[e + 16..e + 16 + n * 16].to_vec(),
            keys: b[e + 16 + n * 16..e + 16 + n * 24].chunks_exact(8).map(|c| u64_at(c, 0)).collect(),
            after_table: b[16 + count * 8..32 + count * 8].try_into().unwrap(),
            header: b[e..e + 16].try_into().unwrap(),
        };
        s.check()?;
        Ok(s)
    }
}
