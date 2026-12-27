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
        let stock = Self { file_size, size_word: u64_at(&head, 8), chunks, etpf, records, keys, after_table };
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
    pub skipped: Vec<String>,
}

/// Plans `items` (one pool's, sorted, one per key) against the stock pool.
pub fn plan(stock: &Stock, items: &[&Item]) -> Result<Plan, String> {
    stock.check()?;
    let count = stock.chunks.len();
    let n = stock.keys.len();
    let vsize = stock.virtual_size();
    let mut records = stock.records.clone();
    let mut words: Vec<u64> = stock.chunks[..count - 1].to_vec();
    let mut region: Vec<(u64, Source)> = Vec::new();
    let mut va = vsize;
    let file_of = |v: u64| stock.file_size + (v - vsize);
    let mut skipped = Vec::new();
    let mut replaced = 0;
    for item in items {
        let name = item.path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned());
        if item.add {
            skipped.push(format!("{name}: adds a texture (not supported yet)"));
            continue;
        }
        let Ok(idx) = stock.keys.binary_search(&item.key) else {
            skipped.push(format!("{name}: {:016X} is not in this pool", item.key));
            continue;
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
        replaced += 1;
    }
    if replaced == 0 {
        return Err("nothing to change".into());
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

    let dir = 16 + n as u64 * 16;
    let mut pieces = vec![
        Piece { at: 0, len: new_etpf, source: Source::Bytes(prefix.into()) },
        Piece { at: new_etpf, len: 16, source: Source::Base(stock.etpf) },
        Piece { at: new_etpf + 16, len: n as u64 * 16, source: Source::Bytes(records.into()) },
        Piece { at: new_etpf + dir, len: stock.file_size - (stock.etpf + dir), source: Source::Base(stock.etpf + dir) },
    ];
    let mut at = stock.file_size + delta;
    for (len, source) in region {
        pieces.push(Piece { at, len, source });
        at += len;
    }
    let head_len = ((0x101f + new_count * 8) & !0xfff).min(at);
    Ok(Plan { pieces, head_len, replaced, skipped })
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

/// Plans and serves every mod's texture changes. Call before the title runs (1.0.2.1).
pub fn start(game_dir: Option<&Path>) {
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
    let pools = by_pool(read_items(&files));
    let heads = head_dir();
    let _ = std::fs::create_dir_all(&heads);
    let (mut served, mut textures) = (0, 0);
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
        tracing::info!(pool = rel, replaced = planned.replaced, len = overlay.len(), "mod textures: pool changed");
        larp_hle::overlay::add(&path, overlay);
        served += 1;
        textures += planned.replaced;
    }
    tracing::info!(files = files.len(), pools = served, textures, ms = started.elapsed().as_millis() as u64, "mod textures: ready");
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for (i, k) in [10u64, 20].iter().enumerate() {
            file[e + 16 + i * 16..e + 32 + i * 16].copy_from_slice(&[i as u8 + 1; 16]);
            file[e + 48 + i * 8..e + 56 + i * 8].copy_from_slice(&k.to_le_bytes());
        }
        for (i, b) in file[e + dir_len..].iter_mut().enumerate() {
            *b = (i % 251) as u8;
        }
        let records = file[e + 16..e + 48].to_vec();
        (Stock { file_size, size_word: (0x16 << 56) | vsize, chunks, etpf, records, keys: vec![10, 20], after_table: [0; 16] }, file)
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
        };
        s.check()?;
        Ok(s)
    }
}
