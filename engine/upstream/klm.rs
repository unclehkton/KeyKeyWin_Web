//! Zero-copy memory-mapped binary lexicon (`KeyKeyLexicon.klm`, magic `"KKLM2026"`)
//! plus unified read-only `winsqlite3` `KeyKey.db` fallback loader.
//!
//! When `Databases/KeyKeyLexicon.klm` is present, Windows 11 shares the physical RAM pages
//! across all 64-bit and 32-bit TSF host processes via `CreateFileMappingW`/`MapViewOfFile`.
//! All slice accesses are bounds-checked little-endian reads with zero unsafe struct casts.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use crate::cin::{CinHeader, CinTable};
use crate::tc2sc;
use crate::win_ffi::{klm_file_cache_identity, ReadOnlyMmap, SqliteDb, StepResult};

pub const KLM_MAGIC: &[u8; 8] = b"KKLM2026";
pub const KLM_VERSION: u32 = 2;
pub const KLM_VERSION_V1: u32 = 1;
pub const ENGLISH_KEY_PREFIX: &str = "@E:";
const HEADER_SIZE: usize = 64;
const SECTION_COUNT: usize = 11;
const DIR_ENTRY_SIZE: usize = 16;
const DIR_END: usize = HEADER_SIZE + SECTION_COUNT * DIR_ENTRY_SIZE; // 240

const SEC_STRING_ARENA: usize = 0;
const SEC_UNIGRAM_GROUPS: usize = 1;
const SEC_UNIGRAM_ENTRIES: usize = 2;
const SEC_BIGRAM_ENTRIES: usize = 3;
const SEC_BPMF_FWD_GROUPS: usize = 4;
const SEC_BPMF_FWD_VALS: usize = 5;
const SEC_BPMF_REV_GROUPS: usize = 6;
const SEC_BPMF_REV_KEYS: usize = 7;
const SEC_ASSOC_GROUPS: usize = 8;
const SEC_TC2SC_ENTRIES: usize = 9;
const SEC_AUX_BLOB: usize = 10;
const EXPECTED_ELEM_SIZES: [usize; SECTION_COUNT] = [1, 16, 16, 24, 12, 8, 12, 8, 12, 16, 1];

#[derive(Debug, Clone, Copy)]
pub struct UnigramHit<'a> {
    pub value: &'a str,
    pub log_prob: f32,
    pub backoff: f32,
}

#[derive(Debug, Clone)]
pub struct KlmBuildInput {
    pub version: String,
    pub unigrams: BTreeMap<String, Vec<(String, f32, f32)>>,
    pub bigrams: Vec<(String, String, String, f32)>, // (prev, curr_qstring, curr_value, log_prob)
    pub bpmf_fwd: BTreeMap<String, Vec<String>>,     // abs_key -> chars
    pub bpmf_rev: BTreeMap<String, Vec<String>>,     // char -> abs_keys
    pub assoc: BTreeMap<String, String>,             // headchar -> comma-separated tails
    pub tc2sc_stage0: BTreeMap<String, String>,
    pub tc2sc_stage1: BTreeMap<String, String>,
    pub system_cins: Vec<CinTable>,
    pub canned_messages_xml: String,
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

struct StringArenaBuilder {
    buf: Vec<u8>,
    dedup: HashMap<String, (u32, u16)>,
}

impl StringArenaBuilder {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(1024 * 1024),
            dedup: HashMap::with_capacity(262_144),
        }
    }

    fn intern(&mut self, s: &str) -> (u32, u16) {
        if let Some(&pos) = self.dedup.get(s) {
            return pos;
        }
        let off = self.buf.len() as u32;
        let mut max_len = s.len().min(u16::MAX as usize);
        while max_len > 0 && !s.is_char_boundary(max_len) {
            max_len -= 1;
        }
        let len = max_len as u16;
        self.buf.extend_from_slice(&s.as_bytes()[..max_len]);
        self.dedup.insert(s[..max_len].to_string(), (off, len));
        (off, len)
    }

    fn intern_raw_u32(&mut self, s: &str) -> (u32, u32) {
        let off = self.buf.len() as u32;
        let len = s.len() as u32;
        self.buf.extend_from_slice(s.as_bytes());
        (off, len)
    }
}

pub fn build_klm_bytes(input: &KlmBuildInput) -> Result<Vec<u8>, String> {
    let mut arena = StringArenaBuilder::new();
    let (ver_off, ver_len) = arena.intern_raw_u32(&input.version);

    // 1 & 2. Unigram groups & entries (entries sorted descending by log_prob)
    let mut uni_groups = Vec::<u8>::with_capacity(input.unigrams.len() * 16);
    let mut uni_entries = Vec::<u8>::new();
    let mut uni_total: u32 = 0;

    for (qstr, list) in &input.unigrams {
        if qstr.is_empty() || list.is_empty() {
            continue;
        }
        let mut sorted = list.clone();
        sorted.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        let (q_off, q_len) = arena.intern(qstr);
        let first_entry = uni_total;
        let count = sorted.len().min(u16::MAX as usize) as u16;

        uni_groups.extend_from_slice(&q_off.to_le_bytes());
        uni_groups.extend_from_slice(&q_len.to_le_bytes());
        uni_groups.extend_from_slice(&count.to_le_bytes());
        uni_groups.extend_from_slice(&first_entry.to_le_bytes());
        uni_groups.extend_from_slice(&0u32.to_le_bytes());

        for (val, prob, backoff) in sorted.into_iter().take(count as usize) {
            let (v_off, v_len) = arena.intern(&val);
            uni_entries.extend_from_slice(&v_off.to_le_bytes());
            uni_entries.extend_from_slice(&v_len.to_le_bytes());
            uni_entries.extend_from_slice(&0u16.to_le_bytes());
            uni_entries.extend_from_slice(&prob.to_bits().to_le_bytes());
            uni_entries.extend_from_slice(&backoff.to_bits().to_le_bytes());
            uni_total += 1;
        }
    }

    // 3. Bigrams sorted by (prev, curr_qstring, curr_value), keeping highest prob on duplicates
    let mut bi_dedup: BTreeMap<(String, String, String), f32> = BTreeMap::new();
    for (prev, cq, curr, prob) in &input.bigrams {
        if prev.is_empty() || cq.is_empty() || curr.is_empty() {
            continue;
        }
        let key = (prev.clone(), cq.clone(), curr.clone());
        bi_dedup
            .entry(key)
            .and_modify(|p| {
                if *prob > *p {
                    *p = *prob;
                }
            })
            .or_insert(*prob);
    }
    let mut bi_bytes = Vec::<u8>::with_capacity(bi_dedup.len() * 24);
    for ((prev, cq, curr), prob) in &bi_dedup {
        let (p_off, p_len) = arena.intern(prev);
        let (q_off, q_len) = arena.intern(cq);
        let (c_off, c_len) = arena.intern(curr);
        bi_bytes.extend_from_slice(&p_off.to_le_bytes());
        bi_bytes.extend_from_slice(&p_len.to_le_bytes());
        bi_bytes.extend_from_slice(&q_len.to_le_bytes());
        bi_bytes.extend_from_slice(&q_off.to_le_bytes());
        bi_bytes.extend_from_slice(&c_off.to_le_bytes());
        bi_bytes.extend_from_slice(&c_len.to_le_bytes());
        bi_bytes.extend_from_slice(&0u16.to_le_bytes());
        bi_bytes.extend_from_slice(&prob.to_bits().to_le_bytes());
    }

    // 4 & 5. BPMF forward
    let mut bpmf_fwd_groups = Vec::<u8>::with_capacity(input.bpmf_fwd.len() * 12);
    let mut bpmf_fwd_vals = Vec::<u8>::new();
    let mut fwd_idx: u32 = 0;
    for (k, vals) in &input.bpmf_fwd {
        if k.is_empty() || vals.is_empty() {
            continue;
        }
        let (k_off, k_len) = arena.intern(k);
        let count = vals.len().min(u16::MAX as usize) as u16;
        bpmf_fwd_groups.extend_from_slice(&k_off.to_le_bytes());
        bpmf_fwd_groups.extend_from_slice(&k_len.to_le_bytes());
        bpmf_fwd_groups.extend_from_slice(&count.to_le_bytes());
        bpmf_fwd_groups.extend_from_slice(&fwd_idx.to_le_bytes());
        for v in vals.iter().take(count as usize) {
            let (v_off, v_len) = arena.intern(v);
            bpmf_fwd_vals.extend_from_slice(&v_off.to_le_bytes());
            bpmf_fwd_vals.extend_from_slice(&v_len.to_le_bytes());
            bpmf_fwd_vals.extend_from_slice(&0u16.to_le_bytes());
            fwd_idx += 1;
        }
    }

    // 6 & 7. BPMF reverse
    let mut bpmf_rev_groups = Vec::<u8>::with_capacity(input.bpmf_rev.len() * 12);
    let mut bpmf_rev_keys = Vec::<u8>::new();
    let mut rev_idx: u32 = 0;
    for (ch, keys) in &input.bpmf_rev {
        if ch.is_empty() || keys.is_empty() {
            continue;
        }
        let (c_off, c_len) = arena.intern(ch);
        let count = keys.len().min(u16::MAX as usize) as u16;
        bpmf_rev_groups.extend_from_slice(&c_off.to_le_bytes());
        bpmf_rev_groups.extend_from_slice(&c_len.to_le_bytes());
        bpmf_rev_groups.extend_from_slice(&count.to_le_bytes());
        bpmf_rev_groups.extend_from_slice(&rev_idx.to_le_bytes());
        for k in keys.iter().take(count as usize) {
            let (k_off, k_len) = arena.intern(k);
            bpmf_rev_keys.extend_from_slice(&k_off.to_le_bytes());
            bpmf_rev_keys.extend_from_slice(&k_len.to_le_bytes());
            bpmf_rev_keys.extend_from_slice(&0u16.to_le_bytes());
            rev_idx += 1;
        }
    }

    // 8. Associated phrases
    let mut assoc_groups = Vec::<u8>::with_capacity(input.assoc.len() * 12);
    for (head, data) in &input.assoc {
        if head.is_empty() || data.is_empty() {
            continue;
        }
        let (h_off, h_len) = arena.intern(head);
        let (d_off, d_len) = arena.intern(data);
        assoc_groups.extend_from_slice(&h_off.to_le_bytes());
        assoc_groups.extend_from_slice(&h_len.to_le_bytes());
        assoc_groups.extend_from_slice(&d_len.to_le_bytes());
        assoc_groups.extend_from_slice(&d_off.to_le_bytes());
    }

    // 9. OpenCC TC2SC entries sorted by (stage, src)
    let mut tc2sc_bytes = Vec::<u8>::with_capacity(
        (input.tc2sc_stage0.len() + input.tc2sc_stage1.len()) * 16,
    );
    let mut tc2sc_count: u32 = 0;
    for (stage, map) in [(0u16, &input.tc2sc_stage0), (1u16, &input.tc2sc_stage1)] {
        for (src, dst) in map {
            if src.is_empty() || dst.is_empty() {
                continue;
            }
            let (s_off, s_len) = arena.intern(src);
            let (d_off, d_len) = arena.intern(dst);
            tc2sc_bytes.extend_from_slice(&s_off.to_le_bytes());
            tc2sc_bytes.extend_from_slice(&s_len.to_le_bytes());
            tc2sc_bytes.extend_from_slice(&stage.to_le_bytes());
            tc2sc_bytes.extend_from_slice(&d_off.to_le_bytes());
            tc2sc_bytes.extend_from_slice(&d_len.to_le_bytes());
            tc2sc_bytes.extend_from_slice(&0u16.to_le_bytes());
            tc2sc_count += 1;
        }
    }

    // 10. Aux blob (system .cin tables + canned_messages_xml)
    let mut aux_blob = Vec::<u8>::with_capacity(256 * 1024);
    aux_blob.extend_from_slice(&(input.system_cins.len() as u32).to_le_bytes());
    for cin in &input.system_cins {
        cin.encode_bytes(&mut aux_blob);
    }
    aux_blob.extend_from_slice(&(input.canned_messages_xml.len() as u32).to_le_bytes());
    aux_blob.extend_from_slice(input.canned_messages_xml.as_bytes());

    let sections: [(&[u8], u32, u32); SECTION_COUNT] = [
        (&arena.buf, arena.buf.len() as u32, 1),
        (&uni_groups, (uni_groups.len() / 16) as u32, 16),
        (&uni_entries, uni_total, 16),
        (&bi_bytes, bi_dedup.len() as u32, 24),
        (&bpmf_fwd_groups, (bpmf_fwd_groups.len() / 12) as u32, 12),
        (&bpmf_fwd_vals, fwd_idx, 8),
        (&bpmf_rev_groups, (bpmf_rev_groups.len() / 12) as u32, 12),
        (&bpmf_rev_keys, rev_idx, 8),
        (&assoc_groups, (assoc_groups.len() / 12) as u32, 12),
        (&tc2sc_bytes, tc2sc_count, 16),
        (&aux_blob, aux_blob.len() as u32, 1),
    ];

    let total_payload: usize = sections.iter().map(|(b, _, _)| align8(b.len())).sum();
    let total_bytes = DIR_END + total_payload;
    let mut out = vec![0u8; total_bytes];

    // Write section directory and payloads
    let mut cur = DIR_END;
    for (idx, (bytes, count, elem_size)) in sections.iter().enumerate() {
        let dir_off = HEADER_SIZE + idx * DIR_ENTRY_SIZE;
        out[dir_off..dir_off + 4].copy_from_slice(&(cur as u32).to_le_bytes());
        out[dir_off + 4..dir_off + 8].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        out[dir_off + 8..dir_off + 12].copy_from_slice(&count.to_le_bytes());
        out[dir_off + 12..dir_off + 16].copy_from_slice(&elem_size.to_le_bytes());
        out[cur..cur + bytes.len()].copy_from_slice(bytes);
        cur += align8(bytes.len());
    }

    // Write header fields [32..64] before computing checksum over [32..total_bytes]
    out[32..36].copy_from_slice(&ver_off.to_le_bytes());
    out[36..40].copy_from_slice(&ver_len.to_le_bytes());
    out[40..44].copy_from_slice(&uni_total.to_le_bytes());
    out[44..48].copy_from_slice(&(bi_dedup.len() as u32).to_le_bytes());

    let checksum = fnv1a64(&out[32..]);
    out[0..8].copy_from_slice(KLM_MAGIC);
    out[8..12].copy_from_slice(&KLM_VERSION.to_le_bytes());
    out[12..16].copy_from_slice(&(SECTION_COUNT as u32).to_le_bytes());
    out[16..24].copy_from_slice(&(total_bytes as u64).to_le_bytes());
    out[24..32].copy_from_slice(&checksum.to_le_bytes());

    Ok(out)
}

fn align8(n: usize) -> usize {
    (n + 7) & !7
}

#[derive(Clone, Copy, Default)]
struct SectionDesc {
    offset: usize,
    byte_len: usize,
    count: usize,
}

enum LexiconBacking {
    Mmap(ReadOnlyMmap),
    Owned(Vec<u8>),
}

impl LexiconBacking {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Mmap(m) => m.as_bytes(),
            Self::Owned(v) => v.as_slice(),
        }
    }

    fn is_mmap(&self) -> bool {
        matches!(self, Self::Mmap(_))
    }

    fn mmap_file_identity(&self) -> Option<(u32, u64, u64, u64, u64)> {
        match self {
            Self::Mmap(m) => m.file_identity(),
            Self::Owned(_) => None,
        }
    }
}

struct LazySystemCin {
    header: CinHeader,
    aux_range: (usize, usize),
    has_metadata: bool,
    decoded: OnceLock<Option<Arc<CinTable>>>,
}

pub struct LexiconStore {
    backing: LexiconBacking,
    sections: [SectionDesc; SECTION_COUNT],
    version: String,
    unigram_total: usize,
    bigram_total: usize,
    tc2sc_stage0_range: (usize, usize),
    tc2sc_stage1_range: (usize, usize),
    tc2sc_max_chars_s0: usize,
    tc2sc_max_chars_s1: usize,
    system_cins: BTreeMap<String, LazySystemCin>,
    pub canned_messages_xml: String,
}

type KlmFileIdentity = (PathBuf, u32, u64, u64, u64, u64);
type SharedMmapCache = HashMap<KlmFileIdentity, Weak<LexiconStore>>;

fn shared_mmap_cache() -> &'static Mutex<SharedMmapCache> {
    static CACHE: OnceLock<Mutex<SharedMmapCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn verified_klm_identities() -> &'static Mutex<HashSet<KlmFileIdentity>> {
    static VERIFIED: OnceLock<Mutex<HashSet<KlmFileIdentity>>> = OnceLock::new();
    VERIFIED.get_or_init(|| Mutex::new(HashSet::new()))
}

fn record_verified_klm_identity(id: KlmFileIdentity) {
    if let Ok(mut set) = verified_klm_identities().lock() {
        if set.len() >= 64 {
            set.clear();
        }
        set.insert(id);
    }
}

fn is_klm_identity_verified(id: &KlmFileIdentity) -> bool {
    verified_klm_identities()
        .lock()
        .map(|set| set.contains(id))
        .unwrap_or(false)
}

impl LexiconStore {
    fn open_mmap_with_mode(klm_path: &Path, index_cins: bool) -> Result<Self, String> {
        let canonical = fs::canonicalize(klm_path).unwrap_or_else(|_| klm_path.to_path_buf());
        let mmap = ReadOnlyMmap::open(klm_path)?;
        let id = mmap
            .file_identity()
            .map(|(vol, fid, wt, sz, csum)| (canonical, vol, fid, wt, sz, csum));
        let already_verified = id.as_ref().map_or(false, is_klm_identity_verified);
        let verify_checksum = !already_verified;
        let store = Self::from_backing_ex(LexiconBacking::Mmap(mmap), index_cins, verify_checksum)?;
        if verify_checksum {
            if let Some(key) = id {
                record_verified_klm_identity(key);
            }
        }
        Ok(store)
    }

    /// Opens `KeyKeyLexicon.klm` via zero-copy `MapViewOfFile`, validating header/section bounds
    /// and full FNV-1a payload checksum once per process for each
    /// `(path, volume_serial, file_index, write_time, size, header_checksum)` identity while
    /// indexing built-in `.cin` headers without decoding `%chardef` rows until first use.
    pub fn open_mmap(klm_path: &Path) -> Result<Self, String> {
        Self::open_mmap_with_mode(klm_path, true)
    }

    /// Lightweight mmap open for `PhraseBridge` queries (`@CR:`, `@CANTO_SCHEME:`, `@CANNED:`, BPMF rev):
    /// validates the KLM header/sections, verifies full FNV-1a checksum once per process for each
    /// `(path, volume_serial, file_index, write_time, size, header_checksum)` identity, and extracts
    /// `canned_messages_xml` while skipping `.cin` indexing.
    pub fn open_mmap_lightweight(klm_path: &Path) -> Result<Self, String> {
        Self::open_mmap_with_mode(klm_path, false)
    }

    /// Opens `KeyKeyLexicon.klm` via zero-copy `MapViewOfFile`, sharing a process-wide
    /// `Weak<LexiconStore>` across concurrent runtimes for the same
    /// `(path, volume_serial, file_index, write_time, size, header_checksum)` while closing
    /// the Win32 mapping handle immediately once the last runtime drops.
    pub fn open_mmap_shared(klm_path: &Path) -> Result<Arc<Self>, String> {
        let canonical = fs::canonicalize(klm_path).unwrap_or_else(|_| klm_path.to_path_buf());
        if let Some((vol, fid, wt, sz, csum)) = klm_file_cache_identity(klm_path) {
            let probe_key = (canonical.clone(), vol, fid, wt, sz, csum);
            if let Ok(cache) = shared_mmap_cache().lock() {
                if let Some(weak) = cache.get(&probe_key) {
                    if let Some(existing) = weak.upgrade() {
                        return Ok(existing);
                    }
                }
            }
        }
        let store = Arc::new(Self::open_mmap(klm_path)?);
        if let Some((vol, fid, wt, sz, csum)) = store.backing.mmap_file_identity() {
            let actual_key = (canonical, vol, fid, wt, sz, csum);
            if let Ok(mut cache) = shared_mmap_cache().lock() {
                cache.retain(|_, v| v.strong_count() > 0);
                cache.insert(actual_key, Arc::downgrade(&store));
            }
        }
        Ok(store)
    }

    pub fn from_owned_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        Self::from_backing(LexiconBacking::Owned(bytes))
    }

    pub fn load_from_sqlite_readonly(db_path: &Path) -> Result<Self, String> {
        let path_str = db_path
            .to_str()
            .ok_or_else(|| "Non-UTF-8 KeyKey.db path".to_string())?;
        let db = SqliteDb::open_readonly(path_str)?;
        for req in ["unigrams", "bigrams", "Mandarin-bpmf-cin"] {
            if !db.has_table(req)? {
                return Err(format!("KeyKey.db missing required table '{req}'"));
            }
        }

        let mut version = String::from("1.0.38-win11");
        if db.has_table("cooked_information")? {
            if let Ok(mut st) = db.prepare("SELECT value FROM cooked_information WHERE key = 'version' LIMIT 1") {
                if let Ok(StepResult::Row) = st.step() {
                    let v = st.col_text(0);
                    if !v.is_empty() {
                        version = v;
                    }
                }
            }
        }

        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        {
            let mut st = db.prepare("SELECT qstring, current, probability, backoff FROM unigrams")?;
            while st.step()? == StepResult::Row {
                let q = st.col_text(0);
                let cur = st.col_text(1);
                let prob = st.col_f64(2) as f32;
                let back = st.col_f64(3) as f32;
                unigrams.entry(q).or_default().push((cur, prob, back));
            }
        }

        let mut bigrams = Vec::new();
        {
            let mut st = db.prepare("SELECT qstring, previous, current, probability FROM bigrams")?;
            while st.step()? == StepResult::Row {
                let q = st.col_text(0);
                let prev = st.col_text(1);
                let cur = st.col_text(2);
                let prob = st.col_f64(3) as f32;
                // Legacy bigrams store qstring as "q1 q2"; extract trailing q2 for curr_qstring.
                let curr_q = q.rsplit(' ').next().unwrap_or(&q).to_string();
                bigrams.push((prev, curr_q, cur, prob));
            }
        }

        let mut bpmf_fwd: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut bpmf_rev: BTreeMap<String, Vec<String>> = BTreeMap::new();
        {
            let mut st = db.prepare("SELECT key, value FROM \"Mandarin-bpmf-cin\"")?;
            while st.step()? == StepResult::Row {
                let k = st.col_text(0);
                let v = st.col_text(1);
                if k.starts_with("__property_") {
                    continue;
                }
                bpmf_fwd.entry(k.clone()).or_default().push(v.clone());
                if crate::mandarin::is_single_syllable_key(&k) {
                    let rev = bpmf_rev.entry(v).or_default();
                    if !rev.contains(&k) {
                        rev.push(k);
                    }
                }
            }
        }

        let mut assoc: BTreeMap<String, String> = BTreeMap::new();
        if db.has_table("associated_phrases")? {
            let mut st = db.prepare("SELECT headchar, data FROM associated_phrases")?;
            while st.step()? == StepResult::Row {
                assoc.insert(st.col_text(0), st.col_text(1));
            }
        }

        let mut tc2sc_stage0: BTreeMap<String, String> = BTreeMap::new();
        let mut tc2sc_stage1: BTreeMap<String, String> = BTreeMap::new();
        if db.has_table("tc2sc_map")? {
            let mut st = db.prepare("SELECT stage, src, dst FROM tc2sc_map")?;
            while st.step()? == StepResult::Row {
                let stage = st.col_i64(0);
                let src = st.col_text(1);
                let dst = st.col_text(2);
                if stage == 0 {
                    tc2sc_stage0.insert(src, dst);
                } else {
                    tc2sc_stage1.insert(src, dst);
                }
            }
        }
        if tc2sc_stage1.is_empty() {
            tc2sc::seed_builtin_fallback_tc2sc(&mut tc2sc_stage1);
        }

        let mut system_cins = Vec::new();
        for tbl_name in [
            "Generic-Relaxhk-cin",
            "Generic-NewYale-cin",
            "Generic-cj-cin",
            "Generic-simplex-cin",
            "Generic-cj5-hk-cin",
            "Generic-simplex5-hk-cin",
            "Generic-stroke5-cin",
            "Punctuations-cj-halfwidth-cin",
            "Punctuations-cj-mixedwidth-cin",
            "BopomofoCorrection-bopomofo-correction-cin",
        ] {
            if db.has_table(tbl_name)? {
                if let Ok(cin) = read_cin_from_sqlite(&db, tbl_name) {
                    system_cins.push(cin);
                }
            }
        }

        let mut canned_messages_xml = String::new();
        if db.has_table("prepopulated_service_data")? {
            if let Ok(mut st) = db.prepare(
                "SELECT value FROM prepopulated_service_data WHERE key = 'canned_messages' LIMIT 1",
            ) {
                if let Ok(StepResult::Row) = st.step() {
                    canned_messages_xml = st.col_text(0);
                }
            }
        }

        let klm_bytes = build_klm_bytes(&KlmBuildInput {
            version,
            unigrams,
            bigrams,
            bpmf_fwd,
            bpmf_rev,
            assoc,
            tc2sc_stage0,
            tc2sc_stage1,
            system_cins,
            canned_messages_xml,
        })?;
        Self::from_owned_bytes(klm_bytes)
    }

    fn from_backing(backing: LexiconBacking) -> Result<Self, String> {
        Self::from_backing_ex(backing, true, true)
    }

    fn from_backing_ex(
        backing: LexiconBacking,
        index_cins: bool,
        verify_checksum: bool,
    ) -> Result<Self, String> {
        let data = backing.as_bytes();
        if data.len() < DIR_END {
            return Err("KLM file smaller than header".to_string());
        }
        if &data[0..8] != KLM_MAGIC {
            return Err("Invalid KLM magic header".to_string());
        }
        let fmt_ver = read_u32_at(data, 8)?;
        if fmt_ver != KLM_VERSION_V1 && fmt_ver != KLM_VERSION {
            return Err(format!("Unsupported KLM format version {fmt_ver}"));
        }
        let has_cin_metadata = fmt_ver >= 2;
        let sec_cnt = read_u32_at(data, 12)? as usize;
        if sec_cnt != SECTION_COUNT {
            return Err(format!("Unexpected KLM section count {sec_cnt}"));
        }
        let total_bytes_u64 = read_u64_at(data, 16)?;
        if total_bytes_u64 != data.len() as u64 {
            return Err(format!(
                "KLM size mismatch: header={total_bytes_u64}, actual={}",
                data.len()
            ));
        }
        if verify_checksum {
            let expected_sum = read_u64_at(data, 24)?;
            let actual_sum = fnv1a64(&data[32..]);
            if expected_sum != actual_sum {
                return Err("KLM checksum mismatch".to_string());
            }
        }

        let ver_off = read_u32_at(data, 32)? as usize;
        let ver_len = read_u32_at(data, 36)? as usize;
        let unigram_total = read_u32_at(data, 40)? as usize;
        let bigram_total = read_u32_at(data, 44)? as usize;

        let mut sections = [SectionDesc::default(); SECTION_COUNT];
        for (i, sec) in sections.iter_mut().enumerate() {
            let d = HEADER_SIZE + i * DIR_ENTRY_SIZE;
            let offset = read_u32_at(data, d)? as usize;
            let byte_len = read_u32_at(data, d + 4)? as usize;
            let count = read_u32_at(data, d + 8)? as usize;
            let elem_size = read_u32_at(data, d + 12)? as usize;
            if elem_size != EXPECTED_ELEM_SIZES[i] {
                return Err(format!(
                    "KLM section {i} invalid elem_size {elem_size} (expected {})",
                    EXPECTED_ELEM_SIZES[i]
                ));
            }
            if offset.checked_add(byte_len).map_or(true, |e| e > data.len()) {
                return Err(format!("KLM section {i} out of bounds"));
            }
            if count.checked_mul(elem_size).map_or(true, |req| req > byte_len) {
                return Err(format!("KLM section {i} count exceeds byte length"));
            }
            *sec = SectionDesc {
                offset,
                byte_len,
                count,
            };
        }

        let arena = &data[sections[SEC_STRING_ARENA].offset
            ..sections[SEC_STRING_ARENA].offset + sections[SEC_STRING_ARENA].byte_len];
        if ver_off.checked_add(ver_len).map_or(true, |e| e > arena.len()) {
            return Err("KLM version string out of bounds".to_string());
        }
        let version = std::str::from_utf8(&arena[ver_off..ver_off + ver_len])
            .map_err(|_| "Invalid UTF-8 in KLM version".to_string())?
            .to_string();

        // Index lightweight .cin headers (or zero-alloc skip in lightweight mode) without decoding
        // `%chardef` rows on startup, then read canned_messages_xml.
        let aux = &data[sections[SEC_AUX_BLOB].offset
            ..sections[SEC_AUX_BLOB].offset + sections[SEC_AUX_BLOB].byte_len];
        let mut pos = 0usize;
        let cin_count = read_u32_at(aux, pos)? as usize;
        pos += 4;
        let mut system_cins = BTreeMap::new();
        for _ in 0..cin_count {
            if index_cins {
                let (header, start, end) =
                    CinHeader::decode_header_and_skip_body_versioned(aux, &mut pos, has_cin_metadata)?;
                let id = header.id.clone();
                system_cins.insert(
                    id,
                    LazySystemCin {
                        header,
                        aux_range: (start, end),
                        has_metadata: has_cin_metadata,
                        decoded: OnceLock::new(),
                    },
                );
            } else {
                CinTable::skip_bytes_versioned(aux, &mut pos, has_cin_metadata)?;
            }
        }
        let xml_len = read_u32_at(aux, pos)? as usize;
        pos = pos
            .checked_add(4)
            .ok_or_else(|| "KLM aux position overflow".to_string())?;
        let xml_end = pos
            .checked_add(xml_len)
            .ok_or_else(|| "KLM canned_messages_xml length overflow".to_string())?;
        let xml_slice = aux
            .get(pos..xml_end)
            .ok_or_else(|| "KLM canned_messages_xml truncated".to_string())?;
        let canned_messages_xml = std::str::from_utf8(xml_slice)
            .map_err(|_| "Invalid UTF-8 in KLM canned_messages_xml".to_string())?
            .to_string();

        // Partition TC2SC stage 0 and stage 1 slices (skip in lightweight mode)
        let tc_sec = sections[SEC_TC2SC_ENTRIES];
        let tc_slice = &data[tc_sec.offset..tc_sec.offset + tc_sec.byte_len];
        let mut s0_end = 0usize;
        let mut max_s0 = 0usize;
        let mut max_s1 = 0usize;
        if index_cins {
            for i in 0..tc_sec.count {
                let base = i
                    .checked_mul(16)
                    .ok_or_else(|| "KLM tc2sc index overflow".to_string())?;
                let s_off = read_u32_at(tc_slice, base)? as usize;
                let s_len = read_u16_at(tc_slice, base + 4)? as usize;
                let stage = read_u16_at(tc_slice, base + 6)?;
                if let Some(s_end) = s_off.checked_add(s_len) {
                    if let Some(raw) = arena.get(s_off..s_end) {
                        let chars = std::str::from_utf8(raw)
                            .map(|s| s.chars().count())
                            .unwrap_or(0);
                        if stage == 0 {
                            s0_end = i + 1;
                            max_s0 = max_s0.max(chars);
                        } else {
                            max_s1 = max_s1.max(chars);
                        }
                    }
                }
            }
        }

        Ok(Self {
            backing,
            sections,
            version,
            unigram_total,
            bigram_total,
            tc2sc_stage0_range: (0, s0_end),
            tc2sc_stage1_range: (s0_end, tc_sec.count),
            tc2sc_max_chars_s0: max_s0,
            tc2sc_max_chars_s1: max_s1,
            system_cins,
            canned_messages_xml,
        })
    }

    pub fn verify_full_checksum(&self) -> Result<(), String> {
        let data = self.backing.as_bytes();
        if data.len() < DIR_END {
            return Err("KLM file smaller than header".to_string());
        }
        let expected_sum = read_u64_at(data, 24)?;
        let actual_sum = fnv1a64(&data[32..]);
        if expected_sum != actual_sum {
            return Err("KLM checksum mismatch".to_string());
        }
        Ok(())
    }

    fn find_lazy_system_cin(&self, id: &str) -> Option<&LazySystemCin> {
        self.system_cins.get(id).or_else(|| {
            self.system_cins
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(id))
                .map(|(_, v)| v)
        })
    }

    pub fn has_system_cin(&self, id: &str) -> bool {
        self.find_lazy_system_cin(id).is_some()
    }

    pub fn system_cin_count(&self) -> usize {
        self.system_cins.len()
    }

    pub fn decoded_system_cin_count(&self) -> usize {
        self.system_cins
            .values()
            .filter(|entry| entry.decoded.get().is_some())
            .count()
    }

    pub fn system_cin_localized_name(&self, id: &str, locale: &str) -> Option<String> {
        self.find_lazy_system_cin(id)
            .map(|entry| entry.header.localized_name(locale))
    }

    pub fn system_cin(&self, id: &str) -> Option<Arc<CinTable>> {
        let entry = self.find_lazy_system_cin(id)?;
        entry
            .decoded
            .get_or_init(|| {
                let aux = self.sec_bytes(SEC_AUX_BLOB);
                let (start, end) = entry.aux_range;
                if end > aux.len() || start >= end {
                    return None;
                }
                let mut pos = start;
                CinTable::decode_bytes_versioned(aux, &mut pos, entry.has_metadata)
                    .ok()
                    .map(Arc::new)
            })
            .clone()
    }

    pub fn is_mmap_active(&self) -> bool {
        self.backing.is_mmap()
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn unigram_count(&self) -> usize {
        self.unigram_total
    }

    pub fn bigram_count(&self) -> usize {
        self.bigram_total
    }

    #[inline]
    fn arena(&self) -> &[u8] {
        let s = self.sections[SEC_STRING_ARENA];
        &self.backing.as_bytes()[s.offset..s.offset + s.byte_len]
    }

    #[inline]
    fn get_str(&self, off: usize, len: usize) -> Option<&str> {
        let arena = self.arena();
        let end = off.checked_add(len)?;
        if end > arena.len() {
            return None;
        }
        std::str::from_utf8(&arena[off..end]).ok()
    }

    #[inline]
    fn sec_bytes(&self, id: usize) -> &[u8] {
        let s = self.sections[id];
        &self.backing.as_bytes()[s.offset..s.offset + s.byte_len]
    }

    pub fn has_unigrams(&self, qstring: &str) -> bool {
        self.find_unigram_group(qstring).is_some()
    }

    #[cfg(test)]
    pub fn unigram_keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let grp = self.sec_bytes(SEC_UNIGRAM_GROUPS);
        let count = self.sections[SEC_UNIGRAM_GROUPS].count;
        let mut out = Vec::new();
        for i in 0..count {
            let Some(base) = i.checked_mul(16) else {
                break;
            };
            let Some(row) = grp.get(base..base.saturating_add(16)) else {
                break;
            };
            let q_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let q_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            if let Some(s) = self.get_str(q_off, q_len) {
                if s.starts_with(prefix) {
                    out.push(s.to_string());
                }
            }
        }
        out
    }

    fn find_unigram_group(&self, qstring: &str) -> Option<(usize, usize)> {
        let grp = self.sec_bytes(SEC_UNIGRAM_GROUPS);
        let count = self.sections[SEC_UNIGRAM_GROUPS].count;
        let q_bytes = qstring.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let base = mid.checked_mul(16)?;
            let row = grp.get(base..base.checked_add(16)?)?;
            let q_off = u32::from_le_bytes(row[0..4].try_into().ok()?) as usize;
            let q_len = u16::from_le_bytes(row[4..6].try_into().ok()?) as usize;
            let mid_bytes = self.arena().get(q_off..q_off.checked_add(q_len)?)?;
            match mid_bytes.cmp(q_bytes) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let cnt = u16::from_le_bytes(row[6..8].try_into().ok()?) as usize;
                    let first = u32::from_le_bytes(row[8..12].try_into().ok()?) as usize;
                    return Some((first, cnt));
                }
            }
        }
        None
    }

    /// `O(log N + K)` binary-searched prefix scan over sorted `SEC_UNIGRAM_GROUPS`.
    /// Returns up to `max_groups` `(qstring, hits)` pairs whose key starts with `prefix`.
    pub fn find_unigrams_by_prefix<'a>(
        &'a self,
        prefix: &str,
        max_groups: usize,
    ) -> Vec<(&'a str, Vec<UnigramHit<'a>>)> {
        if prefix.is_empty() || max_groups == 0 {
            return Vec::new();
        }
        let grp = self.sec_bytes(SEC_UNIGRAM_GROUPS);
        let count = self.sections[SEC_UNIGRAM_GROUPS].count;
        let p_bytes = prefix.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some(base) = mid.checked_mul(16) else {
                break;
            };
            let Some(row) = grp.get(base..base.saturating_add(16)) else {
                break;
            };
            let q_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let q_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            let Some(mid_bytes) = self.arena().get(q_off..q_off.saturating_add(q_len)) else {
                break;
            };
            if mid_bytes < p_bytes {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let ent = self.sec_bytes(SEC_UNIGRAM_ENTRIES);
        let total = self.sections[SEC_UNIGRAM_ENTRIES].count;
        let mut out = Vec::new();
        for idx in lo..count {
            if out.len() >= max_groups {
                break;
            }
            let Some(base) = idx.checked_mul(16) else {
                break;
            };
            let Some(row) = grp.get(base..base.saturating_add(16)) else {
                break;
            };
            let q_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let q_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            let Some(qstr) = self.get_str(q_off, q_len) else {
                break;
            };
            if !qstr.starts_with(prefix) {
                break;
            }
            let cnt = u16::from_le_bytes(row[6..8].try_into().unwrap()) as usize;
            let first = u32::from_le_bytes(row[8..12].try_into().unwrap()) as usize;
            let end = first.saturating_add(cnt).min(total);
            let mut hits = Vec::with_capacity(end.saturating_sub(first));
            for i in first..end {
                let Some(ebase) = i.checked_mul(16) else {
                    break;
                };
                let Some(erow) = ent.get(ebase..ebase.saturating_add(16)) else {
                    break;
                };
                let v_off = u32::from_le_bytes(erow[0..4].try_into().unwrap()) as usize;
                let v_len = u16::from_le_bytes(erow[4..6].try_into().unwrap()) as usize;
                let prob = f32::from_le_bytes(erow[8..12].try_into().unwrap());
                let backoff = f32::from_le_bytes(erow[12..16].try_into().unwrap());
                if let Some(val) = self.get_str(v_off, v_len) {
                    hits.push(UnigramHit {
                        value: val,
                        log_prob: prob,
                        backoff,
                    });
                }
            }
            out.push((qstr, hits));
        }
        out
    }

    pub fn find_unigrams<'a>(&'a self, qstring: &str) -> Vec<UnigramHit<'a>> {
        let Some((first, cnt)) = self.find_unigram_group(qstring) else {
            return Vec::new();
        };
        let ent = self.sec_bytes(SEC_UNIGRAM_ENTRIES);
        let total = self.sections[SEC_UNIGRAM_ENTRIES].count;
        let end = first.saturating_add(cnt).min(total);
        let mut out = Vec::with_capacity(end.saturating_sub(first));
        for i in first..end {
            let Some(base) = i.checked_mul(16) else {
                break;
            };
            let Some(row) = ent.get(base..base.saturating_add(16)) else {
                break;
            };
            let v_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let v_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            let prob = f32::from_bits(u32::from_le_bytes(row[8..12].try_into().unwrap()));
            let backoff = f32::from_bits(u32::from_le_bytes(row[12..16].try_into().unwrap()));
            if let Some(val) = self.get_str(v_off, v_len) {
                out.push(UnigramHit {
                    value: val,
                    log_prob: prob,
                    backoff,
                });
            }
        }
        out
    }

    pub fn find_bigram(&self, prev: &str, curr_qstring: &str, curr_val: &str) -> Option<f32> {
        let bi = self.sec_bytes(SEC_BIGRAM_ENTRIES);
        let count = self.sections[SEC_BIGRAM_ENTRIES].count;
        let arena = self.arena();
        let target = (prev.as_bytes(), curr_qstring.as_bytes(), curr_val.as_bytes());
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let base = mid.checked_mul(24)?;
            let row = bi.get(base..base.checked_add(24)?)?;
            let p_off = u32::from_le_bytes(row[0..4].try_into().ok()?) as usize;
            let p_len = u16::from_le_bytes(row[4..6].try_into().ok()?) as usize;
            let q_len = u16::from_le_bytes(row[6..8].try_into().ok()?) as usize;
            let q_off = u32::from_le_bytes(row[8..12].try_into().ok()?) as usize;
            let c_off = u32::from_le_bytes(row[12..16].try_into().ok()?) as usize;
            let c_len = u16::from_le_bytes(row[16..18].try_into().ok()?) as usize;
            let key = (
                arena.get(p_off..p_off.checked_add(p_len)?)?,
                arena.get(q_off..q_off.checked_add(q_len)?)?,
                arena.get(c_off..c_off.checked_add(c_len)?)?,
            );
            match key.cmp(&target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let bits = u32::from_le_bytes(row[20..24].try_into().ok()?);
                    return Some(f32::from_bits(bits));
                }
            }
        }
        None
    }

    /// Zero-alloc `O(log N + K)` contiguous range scan over `SEC_BIGRAM_ENTRIES` (sorted by
    /// `(prev, curr_qstring, curr_val)`) returning max bigram `log_prob` per `curr_val` after `prev`.
    pub fn collect_bigram_scores_after_prev<'a>(
        &'a self,
        prev: &str,
        out: &mut HashMap<&'a str, f32>,
    ) {
        if prev.is_empty() {
            return;
        }
        let bi = self.sec_bytes(SEC_BIGRAM_ENTRIES);
        let count = self.sections[SEC_BIGRAM_ENTRIES].count;
        if count == 0 {
            return;
        }
        let arena = self.arena();
        let target = prev.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some(base) = mid.checked_mul(24) else {
                return;
            };
            let Some(row) = bi.get(base..base.saturating_add(24)) else {
                return;
            };
            let p_off = u32::from_le_bytes([row[0], row[1], row[2], row[3]]) as usize;
            let p_len = u16::from_le_bytes([row[4], row[5]]) as usize;
            let Some(p_bytes) = arena.get(p_off..p_off.saturating_add(p_len)) else {
                return;
            };
            if p_bytes < target {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        for idx in lo..count {
            let Some(base) = idx.checked_mul(24) else {
                break;
            };
            let Some(row) = bi.get(base..base.saturating_add(24)) else {
                break;
            };
            let p_off = u32::from_le_bytes([row[0], row[1], row[2], row[3]]) as usize;
            let p_len = u16::from_le_bytes([row[4], row[5]]) as usize;
            let Some(p_bytes) = arena.get(p_off..p_off.saturating_add(p_len)) else {
                break;
            };
            if p_bytes != target {
                break;
            }
            let q_len = u16::from_le_bytes([row[6], row[7]]) as usize;
            let q_off = u32::from_le_bytes([row[8], row[9], row[10], row[11]]) as usize;
            let c_off = u32::from_le_bytes([row[12], row[13], row[14], row[15]]) as usize;
            let c_len = u16::from_le_bytes([row[16], row[17]]) as usize;
            let Some(c_bytes) = arena.get(c_off..c_off.saturating_add(c_len)) else {
                continue;
            };
            let Ok(curr_val) = std::str::from_utf8(c_bytes) else {
                continue;
            };
            let bits = u32::from_le_bytes([row[20], row[21], row[22], row[23]]);
            let mut prob = f32::from_bits(bits);
            if let Some(q_bytes) = arena.get(q_off..q_off.saturating_add(q_len)) {
                if q_bytes.starts_with(b"@C:") {
                    prob += 0.15;
                }
            }
            out.entry(curr_val)
                .and_modify(|best| {
                    if prob > *best {
                        *best = prob;
                    }
                })
                .or_insert(prob);
        }
    }

    pub fn find_bpmf_chars(&self, abs_key: &str) -> Vec<String> {
        let grp = self.sec_bytes(SEC_BPMF_FWD_GROUPS);
        let vals = self.sec_bytes(SEC_BPMF_FWD_VALS);
        let count = self.sections[SEC_BPMF_FWD_GROUPS].count;
        let total_vals = self.sections[SEC_BPMF_FWD_VALS].count;
        let arena = self.arena();
        let target = abs_key.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some(base) = mid.checked_mul(12) else {
                return Vec::new();
            };
            let Some(row) = grp.get(base..base.saturating_add(12)) else {
                return Vec::new();
            };
            let k_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let k_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            let Some(k_end) = k_off.checked_add(k_len) else {
                return Vec::new();
            };
            let Some(k_bytes) = arena.get(k_off..k_end) else {
                return Vec::new();
            };
            match k_bytes.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let cnt = u16::from_le_bytes(row[6..8].try_into().unwrap()) as usize;
                    let first = u32::from_le_bytes(row[8..12].try_into().unwrap()) as usize;
                    let end = first.saturating_add(cnt).min(total_vals);
                    let mut out = Vec::with_capacity(end.saturating_sub(first));
                    for i in first..end {
                        let Some(vb) = i.checked_mul(8) else {
                            break;
                        };
                        let Some(vrow) = vals.get(vb..vb.saturating_add(8)) else {
                            break;
                        };
                        let v_off = u32::from_le_bytes(vrow[0..4].try_into().unwrap()) as usize;
                        let v_len = u16::from_le_bytes(vrow[4..6].try_into().unwrap()) as usize;
                        if let Some(s) = self.get_str(v_off, v_len) {
                            out.push(s.to_string());
                        }
                    }
                    return out;
                }
            }
        }
        Vec::new()
    }

    pub fn find_bpmf_keys_for_char(&self, single_char: &str) -> Vec<String> {
        let grp = self.sec_bytes(SEC_BPMF_REV_GROUPS);
        let keys = self.sec_bytes(SEC_BPMF_REV_KEYS);
        let count = self.sections[SEC_BPMF_REV_GROUPS].count;
        let total_keys = self.sections[SEC_BPMF_REV_KEYS].count;
        let arena = self.arena();
        let target = single_char.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some(base) = mid.checked_mul(12) else {
                return Vec::new();
            };
            let Some(row) = grp.get(base..base.saturating_add(12)) else {
                return Vec::new();
            };
            let c_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let c_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            let Some(c_end) = c_off.checked_add(c_len) else {
                return Vec::new();
            };
            let Some(c_bytes) = arena.get(c_off..c_end) else {
                return Vec::new();
            };
            match c_bytes.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let cnt = u16::from_le_bytes(row[6..8].try_into().unwrap()) as usize;
                    let first = u32::from_le_bytes(row[8..12].try_into().unwrap()) as usize;
                    let end = first.saturating_add(cnt).min(total_keys);
                    let mut out = Vec::with_capacity(end.saturating_sub(first));
                    for i in first..end {
                        let Some(kb) = i.checked_mul(8) else {
                            break;
                        };
                        let Some(krow) = keys.get(kb..kb.saturating_add(8)) else {
                            break;
                        };
                        let k_off = u32::from_le_bytes(krow[0..4].try_into().unwrap()) as usize;
                        let k_len = u16::from_le_bytes(krow[4..6].try_into().unwrap()) as usize;
                        if let Some(s) = self.get_str(k_off, k_len) {
                            out.push(s.to_string());
                        }
                    }
                    return out;
                }
            }
        }
        Vec::new()
    }

    pub fn find_associated_tails(&self, head_char: &str) -> Vec<String> {
        let grp = self.sec_bytes(SEC_ASSOC_GROUPS);
        let count = self.sections[SEC_ASSOC_GROUPS].count;
        let arena = self.arena();
        let target = head_char.as_bytes();
        let mut lo = 0usize;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let Some(base) = mid.checked_mul(12) else {
                return Vec::new();
            };
            let Some(row) = grp.get(base..base.saturating_add(12)) else {
                return Vec::new();
            };
            let h_off = u32::from_le_bytes(row[0..4].try_into().unwrap()) as usize;
            let h_len = u16::from_le_bytes(row[4..6].try_into().unwrap()) as usize;
            let Some(h_end) = h_off.checked_add(h_len) else {
                return Vec::new();
            };
            let Some(h_bytes) = arena.get(h_off..h_end) else {
                return Vec::new();
            };
            match h_bytes.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let d_len = u16::from_le_bytes(row[6..8].try_into().unwrap()) as usize;
                    let d_off = u32::from_le_bytes(row[8..12].try_into().unwrap()) as usize;
                    if let Some(csv) = self.get_str(d_off, d_len) {
                        return csv
                            .split(',')
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .collect();
                    }
                    return Vec::new();
                }
            }
        }
        Vec::new()
    }

    pub fn find_associated_tails_with_mode(
        &self,
        head_char: &str,
        written_mode: bool,
    ) -> Vec<String> {
        if written_mode {
            let mut key = String::with_capacity(3 + head_char.len());
            key.push_str("@W:");
            key.push_str(head_char);
            self.find_associated_tails(&key)
        } else {
            self.find_associated_tails(head_char)
        }
    }

    fn lookup_tc2sc_in_range(&self, range: (usize, usize), key: &str) -> Option<&str> {
        let tc = self.sec_bytes(SEC_TC2SC_ENTRIES);
        let arena = self.arena();
        let target = key.as_bytes();
        let (mut lo, mut hi) = range;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let base = mid.checked_mul(16)?;
            let row = tc.get(base..base.checked_add(16)?)?;
            let s_off = u32::from_le_bytes(row[0..4].try_into().ok()?) as usize;
            let s_len = u16::from_le_bytes(row[4..6].try_into().ok()?) as usize;
            let s_bytes = arena.get(s_off..s_off.checked_add(s_len)?)?;
            match s_bytes.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => {
                    let d_off = u32::from_le_bytes(row[8..12].try_into().ok()?) as usize;
                    let d_len = u16::from_le_bytes(row[12..14].try_into().ok()?) as usize;
                    return self.get_str(d_off, d_len);
                }
            }
        }
        None
    }

    pub fn convert_tc2sc(&self, input: &str) -> String {
        let after_s0 = if self.tc2sc_max_chars_s0 > 0 {
            tc2sc::greedy_convert(input, self.tc2sc_max_chars_s0, |k| {
                self.lookup_tc2sc_in_range(self.tc2sc_stage0_range, k)
            })
        } else {
            input.to_string()
        };
        if self.tc2sc_max_chars_s1 > 0 {
            tc2sc::greedy_convert(&after_s0, self.tc2sc_max_chars_s1, |k| {
                self.lookup_tc2sc_in_range(self.tc2sc_stage1_range, k)
            })
        } else {
            after_s0
        }
    }
}

fn read_cin_from_sqlite(db: &SqliteDb, table_name: &str) -> Result<CinTable, String> {
    let mut table = CinTable {
        id: table_name.to_string(),
        ename: String::new(),
        cname: String::new(),
        tcname: String::new(),
        scname: String::new(),
        selkey: "1234567890".to_string(),
        endkey: String::new(),
        case_sensitive: CinTable::is_case_sensitive_id(table_name),
        max_keystroke: None,
        auto_compose: None,
        keynames: BTreeMap::new(),
        entries: BTreeMap::new(),
        reverse: HashMap::new(),
        structural_punct_mask: 0,
    };
    let sql = format!("SELECT key, value FROM \"{}\"", table_name.replace('"', "\"\""));
    let mut st = db.prepare(&sql)?;
    let mut raw_keynames: Vec<(String, String)> = Vec::new();
    let mut raw_entries: Vec<(String, String)> = Vec::new();
    while st.step()? == StepResult::Row {
        let k = st.col_text(0);
        let v = st.col_text(1);
        if let Some(prop) = k.strip_prefix("__property_") {
            if let Some(kn) = prop.strip_prefix("keyname-") {
                raw_keynames.push((kn.to_string(), v));
            } else {
                match prop {
                    "ename" => table.ename = v,
                    "cname" => table.cname = v,
                    "tcname" => table.tcname = v,
                    "scname" => table.scname = v,
                    "selkey" if !v.is_empty() => table.selkey = v,
                    "endkey" => table.endkey = v,
                    "keep_key_case" => {
                        table.case_sensitive =
                            v.is_empty() || !(v == "0" || v.eq_ignore_ascii_case("false"));
                    }
                    "max_keystroke" => {
                        if let Ok(n) = v.parse::<usize>() {
                            if (1..=128).contains(&n) {
                                table.max_keystroke = Some(n);
                            }
                        }
                    }
                    "auto_compose" => {
                        table.auto_compose =
                            Some(v.is_empty() || !(v == "0" || v.eq_ignore_ascii_case("false")));
                    }
                    _ => {}
                }
            }
        } else {
            raw_entries.push((k, v));
        }
    }
    for (kn, v) in raw_keynames {
        let norm = if table.case_sensitive {
            kn
        } else {
            kn.to_ascii_lowercase()
        };
        table.keynames.insert(norm, v);
    }
    for (k, v) in raw_entries {
        let norm = if table.case_sensitive {
            k
        } else {
            k.to_ascii_lowercase()
        };
        table.entries.entry(norm.clone()).or_default().push(v.clone());
        let rev = table.reverse.entry(v).or_default();
        if !rev.contains(&norm) {
            rev.push(norm);
        }
    }
    table.synthesize_missing_keynames();
    Ok(table)
}

fn read_u16_at(data: &[u8], off: usize) -> Result<u16, String> {
    let end = off
        .checked_add(2)
        .ok_or_else(|| "KLM u16 offset overflow".to_string())?;
    let slice = data
        .get(off..end)
        .ok_or_else(|| "KLM u16 out of bounds".to_string())?;
    Ok(u16::from_le_bytes(slice.try_into().unwrap()))
}

fn read_u32_at(data: &[u8], off: usize) -> Result<u32, String> {
    let end = off
        .checked_add(4)
        .ok_or_else(|| "KLM u32 offset overflow".to_string())?;
    let slice = data
        .get(off..end)
        .ok_or_else(|| "KLM u32 out of bounds".to_string())?;
    Ok(u32::from_le_bytes(slice.try_into().unwrap()))
}

fn read_u64_at(data: &[u8], off: usize) -> Result<u64, String> {
    let end = off
        .checked_add(8)
        .ok_or_else(|| "KLM u64 offset overflow".to_string())?;
    let slice = data
        .get(off..end)
        .ok_or_else(|| "KLM u64 out of bounds".to_string())?;
    Ok(u64::from_le_bytes(slice.try_into().unwrap()))
}

pub fn write_klm_file(path: &Path, input: &KlmBuildInput) -> Result<usize, String> {
    let bytes = build_klm_bytes(input)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("create klm dir failed: {e}"))?;
        }
    }
    fs::write(path, &bytes).map_err(|e| format!("write klm failed: {e}"))?;
    Ok(bytes.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_klm_build_and_query_roundtrip() {
        let mut unigrams = BTreeMap::new();
        unigrams.insert(
            "ab".to_string(),
            vec![("你".to_string(), -1.5, -0.3), ("擬".to_string(), -3.0, -0.3)],
        );
        let mut tc1 = BTreeMap::new();
        tc2sc::seed_builtin_fallback_tc2sc(&mut tc1);
        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "2.1.0-test".to_string(),
            unigrams,
            bigrams: vec![("你".to_string(), "cd".to_string(), "好".to_string(), -0.5)],
            bpmf_fwd: BTreeMap::from([("ab".to_string(), vec!["你".to_string()])]),
            bpmf_rev: BTreeMap::from([("你".to_string(), vec!["ab".to_string()])]),
            assoc: BTreeMap::from([("你".to_string(), "好,們".to_string())]),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: tc1,
            system_cins: Vec::new(),
            canned_messages_xml: "<plist version=\"1.0\"><dict/></plist>".to_string(),
        })
        .expect("build ok");

        let store = LexiconStore::from_owned_bytes(bytes).expect("load ok");
        assert_eq!(store.version(), "2.1.0-test");
        let hits = store.find_unigrams("ab");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].value, "你");
        assert_eq!(store.find_bigram("你", "cd", "好"), Some(-0.5));
        assert_eq!(store.find_associated_tails("你"), vec!["好", "們"]);
        assert_eq!(store.convert_tc2sc("台灣國語輸入法"), "台湾国语输入法");
    }

    #[test]
    fn test_open_mmap_shared_detects_same_path_same_size_replacement() {
        let root = std::env::temp_dir().join(format!(
            "kk_klm_replace_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let klm_path = root.join("KeyKeyLexicon.klm");
        let klm_tmp = root.join("KeyKeyLexicon.klm.tmp");

        let make_klm = |ver: &str| {
            build_klm_bytes(&KlmBuildInput {
                version: ver.to_string(),
                unigrams: BTreeMap::from([(
                    "ab".to_string(),
                    vec![("你".to_string(), -1.5, -0.3)],
                )]),
                bigrams: Vec::new(),
                bpmf_fwd: BTreeMap::new(),
                bpmf_rev: BTreeMap::new(),
                assoc: BTreeMap::new(),
                tc2sc_stage0: BTreeMap::new(),
                tc2sc_stage1: BTreeMap::new(),
                system_cins: Vec::new(),
                canned_messages_xml: String::new(),
            })
            .unwrap()
        };

        let bytes_v1 = make_klm("2.1.0-v1");
        let bytes_v2 = make_klm("2.1.0-v2");
        assert_eq!(bytes_v1.len(), bytes_v2.len());

        fs::write(&klm_path, &bytes_v1).unwrap();
        let s1 = LexiconStore::open_mmap_shared(&klm_path).expect("open v1");
        let s1_again = LexiconStore::open_mmap_shared(&klm_path).expect("share v1");
        assert!(Arc::ptr_eq(&s1, &s1_again));
        assert_eq!(s1.version(), "2.1.0-v1");

        // Replace at the exact same path with exact same byte length while s1 stays mapped:
        // Windows NTFS permits renaming an open FILE_SHARE_DELETE mapped file aside and moving
        // the replacement into the original path, exercising cache invalidation unconditionally.
        let klm_old = root.join("KeyKeyLexicon.klm.old");
        fs::write(&klm_tmp, &bytes_v2).unwrap();
        fs::rename(&klm_path, &klm_old).expect("rename mapped v1 aside");
        fs::rename(&klm_tmp, &klm_path).expect("move v2 into place");
        let s2 = LexiconStore::open_mmap_shared(&klm_path).expect("open v2");
        assert_eq!(s2.version(), "2.1.0-v2");
        assert!(!Arc::ptr_eq(&s1, &s2));
        drop(s2);
        drop(s1_again);
        drop(s1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_klm_and_sqlite_preserve_cin_metadata_and_synthesize_keynames() {
        let root = std::env::temp_dir().join(format!("kk_klm_cinmeta_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db_path = root.join("cinmeta.db");

        {
            let db = SqliteDb::open_readwrite_create(db_path.to_str().unwrap()).unwrap();
            db.execute("CREATE TABLE \"Generic-meta-cin\" (key TEXT, value TEXT);").unwrap();
            for (k, v) in [
                ("__property_ename", "MetaTest"),
                ("__property_keep_key_case", "1"),
                ("__property_max_keystroke", "3"),
                ("__property_auto_compose", "1"),
                ("Az", "測"),
            ] {
                let mut st = db.prepare("INSERT INTO \"Generic-meta-cin\" VALUES (?, ?)").unwrap();
                st.bind_text(1, k).unwrap();
                st.bind_text(2, v).unwrap();
                st.step().unwrap();
            }
            let tbl = read_cin_from_sqlite(&db, "Generic-meta-cin").expect("read sqlite cin");
            assert!(tbl.case_sensitive);
            assert_eq!(tbl.max_keystroke, Some(3));
            assert_eq!(tbl.auto_compose, Some(true));
            assert!(tbl.is_valid_key('A', None, None));
            assert!(tbl.is_valid_key('z', None, None));
            assert_eq!(tbl.lookup_exact("Az"), vec!["測"]);

            let klm_bytes = build_klm_bytes(&KlmBuildInput {
                version: "2.1.0-meta".to_string(),
                unigrams: BTreeMap::new(),
                bigrams: Vec::new(),
                bpmf_fwd: BTreeMap::new(),
                bpmf_rev: BTreeMap::new(),
                assoc: BTreeMap::new(),
                tc2sc_stage0: BTreeMap::new(),
                tc2sc_stage1: BTreeMap::new(),
                system_cins: vec![tbl],
                canned_messages_xml: String::new(),
            })
            .unwrap();
            let store = LexiconStore::from_owned_bytes(klm_bytes).unwrap();
            assert_eq!(store.decoded_system_cin_count(), 0);
            assert_eq!(
                store.system_cin_localized_name("Generic-meta-cin", "en").as_deref(),
                Some("MetaTest")
            );
            assert_eq!(store.decoded_system_cin_count(), 0);
            let loaded = store
                .system_cin("Generic-meta-cin")
                .expect("cin in klm");
            assert_eq!(store.decoded_system_cin_count(), 1);
            assert!(loaded.case_sensitive);
            assert_eq!(loaded.max_keystroke, Some(3));
            assert_eq!(loaded.auto_compose, Some(true));
            assert_eq!(loaded.lookup_exact("Az"), vec!["測"]);
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_klm_v1_legacy_cin_layout_backward_compatible() {
        // Construct an actual pre-v2 (format version 1) KLM payload whose SEC_AUX_BLOB omits
        // the 4-byte CinTable metadata block, and verify both full decode and lightweight mmap open.
        let sample_cin = CinTable::parse_str(
            "Generic-v1legacy-cin",
            "%ename V1Legacy\n%cname 舊版\n%selkey 123456789\n%keyname begin\na 日\n%keyname end\n%chardef begin\na 日\n%chardef end\n",
        )
        .expect("parse sample cin");
        let xml = "<plist><array><dict><key>Name</key><string>常用標點</string></dict></array></plist>".to_string();
        let v2_bytes = build_klm_bytes(&KlmBuildInput {
            version: "2.1.0-v1compat".to_string(),
            unigrams: BTreeMap::new(),
            bigrams: Vec::new(),
            bpmf_fwd: BTreeMap::new(),
            bpmf_rev: BTreeMap::new(),
            assoc: BTreeMap::new(),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: BTreeMap::new(),
            system_cins: vec![sample_cin],
            canned_messages_xml: xml.clone(),
        })
        .unwrap();

        // Build legacy v1 aux_blob (omitting the 4 metadata bytes after the 7 header strings)
        let write_s = |out: &mut Vec<u8>, s: &str| {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        };
        let mut v1_aux = Vec::<u8>::new();
        v1_aux.extend_from_slice(&1u32.to_le_bytes()); // cin_count = 1
        write_s(&mut v1_aux, "Generic-v1legacy-cin");
        write_s(&mut v1_aux, "V1Legacy");
        write_s(&mut v1_aux, "舊版");
        write_s(&mut v1_aux, "舊版");
        write_s(&mut v1_aux, "舊版");
        write_s(&mut v1_aux, "123456789");
        write_s(&mut v1_aux, "");
        // No 4-byte metadata block in format version 1!
        v1_aux.extend_from_slice(&1u32.to_le_bytes()); // kn_len = 1
        write_s(&mut v1_aux, "a");
        write_s(&mut v1_aux, "日");
        v1_aux.extend_from_slice(&1u32.to_le_bytes()); // ent_len = 1
        write_s(&mut v1_aux, "a");
        v1_aux.extend_from_slice(&1u32.to_le_bytes()); // val_count = 1
        write_s(&mut v1_aux, "日");
        v1_aux.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        v1_aux.extend_from_slice(xml.as_bytes());

        // Splice v1_aux into SEC_AUX_BLOB (last section) and rewrite version=1, total_bytes, and checksum
        let aux_dir_off = HEADER_SIZE + SEC_AUX_BLOB * DIR_ENTRY_SIZE;
        let aux_off = read_u32_at(&v2_bytes, aux_dir_off).unwrap() as usize;
        let mut v1_bytes = v2_bytes[..aux_off].to_vec();
        v1_bytes.extend_from_slice(&v1_aux);
        while v1_bytes.len() % 8 != 0 {
            v1_bytes.push(0);
        }
        let v1_len = v1_aux.len() as u32;
        v1_bytes[aux_dir_off + 4..aux_dir_off + 8].copy_from_slice(&v1_len.to_le_bytes());
        v1_bytes[aux_dir_off + 8..aux_dir_off + 12].copy_from_slice(&v1_len.to_le_bytes());
        v1_bytes[8..12].copy_from_slice(&KLM_VERSION_V1.to_le_bytes());
        let total = v1_bytes.len() as u64;
        v1_bytes[16..24].copy_from_slice(&total.to_le_bytes());
        let csum = fnv1a64(&v1_bytes[32..]);
        v1_bytes[24..32].copy_from_slice(&csum.to_le_bytes());

        let loaded_v1 = LexiconStore::from_owned_bytes(v1_bytes.clone()).expect("decode legacy v1 KLM");
        assert_eq!(loaded_v1.canned_messages_xml, xml);
        assert_eq!(loaded_v1.decoded_system_cin_count(), 0);
        let cin_v1 = loaded_v1
            .system_cin("Generic-v1legacy-cin")
            .expect("v1 cin decoded");
        assert_eq!(loaded_v1.decoded_system_cin_count(), 1);
        assert_eq!(cin_v1.lookup_exact("a"), vec!["日"]);
        assert_eq!(cin_v1.max_keystroke, None);

        // Also verify lightweight mmap open skips v1 CinTable records without misalignment
        let root = std::env::temp_dir().join(format!("kk_klm_v1compat_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let klm_file = root.join("legacy_v1.klm");
        fs::write(&klm_file, &v1_bytes).unwrap();
        let light_v1 = LexiconStore::open_mmap_lightweight(&klm_file).expect("lightweight v1 KLM open");
        assert_eq!(light_v1.system_cin_count(), 0);
        assert_eq!(light_v1.canned_messages_xml, xml);
        assert!(light_v1.verify_full_checksum().is_ok());
        drop(light_v1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_open_mmap_and_lightweight_reject_corrupted_payload_byte() {
        let mut unigrams = BTreeMap::new();
        unigrams.insert(
            "t".to_string(),
            vec![("測試".to_string(), -1.0f32, 0.0f32)],
        );
        let mut klm_bytes = build_klm_bytes(&KlmBuildInput {
            version: "2.3.1-corrupt-test".to_string(),
            unigrams,
            bigrams: Vec::new(),
            bpmf_fwd: BTreeMap::new(),
            bpmf_rev: BTreeMap::new(),
            assoc: BTreeMap::new(),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: BTreeMap::new(),
            system_cins: Vec::new(),
            canned_messages_xml: "<plist><dict><key>CannedMessages</key><array></array></dict></plist>".to_string(),
        })
        .unwrap();

        // Flip one ASCII byte inside the string arena (version string) while keeping
        // magic, format version, section bounds, total_bytes, and UTF-8 validity intact.
        let arena_off = read_u32_at(&klm_bytes, HEADER_SIZE + SEC_STRING_ARENA * DIR_ENTRY_SIZE).unwrap() as usize;
        klm_bytes[arena_off] ^= 0x01;

        let root = std::env::temp_dir().join(format!("kk_klm_corrupt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let klm_file = root.join("corrupted.klm");
        fs::write(&klm_file, &klm_bytes).unwrap();

        let err_full = LexiconStore::open_mmap(&klm_file)
            .err()
            .expect("open_mmap must reject corrupted KLM payload byte");
        assert!(
            err_full.contains("checksum mismatch"),
            "unexpected open_mmap error: {err_full}"
        );

        let err_light = LexiconStore::open_mmap_lightweight(&klm_file)
            .err()
            .expect("open_mmap_lightweight must reject corrupted KLM payload byte");
        assert!(
            err_light.contains("checksum mismatch"),
            "unexpected open_mmap_lightweight error: {err_light}"
        );

        // Restore valid byte and verify first + repeated open_mmap reuse verified identity cleanly.
        klm_bytes[arena_off] ^= 0x01;
        let valid_file = root.join("valid.klm");
        fs::write(&valid_file, &klm_bytes).unwrap();
        let ok1 = LexiconStore::open_mmap(&valid_file).expect("first valid open_mmap");
        assert_eq!(ok1.version(), "2.3.1-corrupt-test");
        drop(ok1);
        let ok2 = LexiconStore::open_mmap(&valid_file).expect("second verified open_mmap");
        assert_eq!(ok2.version(), "2.3.1-corrupt-test");
        drop(ok2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_klm_rejects_corrupt_elem_size_and_total_bytes_upper_bits() {
        let mut unigrams = BTreeMap::new();
        unigrams.insert(
            "t".to_string(),
            vec![("測試".to_string(), -1.0f32, 0.0f32)],
        );
        let base = build_klm_bytes(&KlmBuildInput {
            version: "1.0.1-wave1-hdr".to_string(),
            unigrams,
            bigrams: Vec::new(),
            bpmf_fwd: BTreeMap::new(),
            bpmf_rev: BTreeMap::new(),
            assoc: BTreeMap::new(),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: BTreeMap::new(),
            system_cins: Vec::new(),
            canned_messages_xml: "<plist><dict><key>CannedMessages</key><array></array></dict></plist>".to_string(),
        })
        .unwrap();

        let recompute_checksum = |buf: &mut [u8]| {
            let sum = fnv1a64(&buf[32..]);
            buf[24..32].copy_from_slice(&sum.to_le_bytes());
        };

        // 1. Corrupt SEC_UNIGRAM_GROUPS elem_size = 0 (with valid checksum)
        let mut zero_elem = base.clone();
        let ug_dir = HEADER_SIZE + SEC_UNIGRAM_GROUPS * DIR_ENTRY_SIZE;
        zero_elem[ug_dir + 12..ug_dir + 16].copy_from_slice(&0u32.to_le_bytes());
        recompute_checksum(&mut zero_elem);
        let err_zero = LexiconStore::from_owned_bytes(zero_elem)
            .err()
            .expect("elem_size=0 must be rejected");
        assert!(err_zero.contains("elem_size"), "unexpected error: {err_zero}");

        // 2. Corrupt SEC_UNIGRAM_GROUPS elem_size = 4 (smaller than expected 16)
        let mut small_elem = base.clone();
        small_elem[ug_dir + 12..ug_dir + 16].copy_from_slice(&4u32.to_le_bytes());
        recompute_checksum(&mut small_elem);
        let err_small = LexiconStore::from_owned_bytes(small_elem)
            .err()
            .expect("elem_size=4 must be rejected");
        assert!(err_small.contains("elem_size"), "unexpected error: {err_small}");

        // 3. Upper 32 bits set in total_bytes (catches 32-bit `as usize` truncation on i686)
        let mut high_total = base.clone();
        let bogus_total: u64 = (1u64 << 32) | (high_total.len() as u64);
        high_total[16..24].copy_from_slice(&bogus_total.to_le_bytes());
        let err_total = LexiconStore::from_owned_bytes(high_total)
            .err()
            .expect("upper-32-bit total_bytes mismatch must be rejected");
        assert!(err_total.contains("size mismatch"), "unexpected error: {err_total}");
    }

    #[test]
    fn test_klm_corrupt_arena_offsets_never_panic() {
        let mut unigrams = BTreeMap::new();
        unigrams.insert(
            "ab".to_string(),
            vec![("你".to_string(), -1.0f32, 0.0f32)],
        );
        let bigrams = vec![("你".to_string(), "cd".to_string(), "好".to_string(), -0.5f32)];
        let mut bpmf_fwd = BTreeMap::new();
        bpmf_fwd.insert("a".to_string(), vec!["你".to_string()]);
        let mut bpmf_rev = BTreeMap::new();
        bpmf_rev.insert("你".to_string(), vec!["a".to_string()]);
        let mut assoc = BTreeMap::new();
        assoc.insert("你".to_string(), "好,們".to_string());
        let mut tc1 = BTreeMap::new();
        tc1.insert("繁".to_string(), "繁".to_string());

        let mut bytes = build_klm_bytes(&KlmBuildInput {
            version: "1.0.1-oob".to_string(),
            unigrams,
            bigrams,
            bpmf_fwd,
            bpmf_rev,
            assoc,
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: tc1,
            system_cins: Vec::new(),
            canned_messages_xml: "<plist><dict><key>CannedMessages</key><array></array></dict></plist>".to_string(),
        })
        .unwrap();

        // Corrupt the first u32 (string arena offset) of each table record to u32::MAX
        // while keeping section bounds and FNV-1a checksum valid.
        for &sec in &[
            SEC_UNIGRAM_GROUPS,
            SEC_UNIGRAM_ENTRIES,
            SEC_BIGRAM_ENTRIES,
            SEC_BPMF_FWD_GROUPS,
            SEC_BPMF_FWD_VALS,
            SEC_BPMF_REV_GROUPS,
            SEC_BPMF_REV_KEYS,
            SEC_ASSOC_GROUPS,
            SEC_TC2SC_ENTRIES,
        ] {
            let dir = HEADER_SIZE + sec * DIR_ENTRY_SIZE;
            let off = read_u32_at(&bytes, dir).unwrap() as usize;
            let len = read_u32_at(&bytes, dir + 4).unwrap() as usize;
            if len >= 4 {
                bytes[off..off + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            }
        }
        let sum = fnv1a64(&bytes[32..]);
        bytes[24..32].copy_from_slice(&sum.to_le_bytes());

        let store = LexiconStore::from_owned_bytes(bytes).expect("structurally bounded KLM loads");
        assert!(store.find_unigrams("ab").is_empty());
        assert!(store.unigram_keys_with_prefix("a").is_empty());
        assert_eq!(store.find_bigram("你", "cd", "好"), None);
        assert!(store.find_bpmf_chars("a").is_empty());
        assert!(store.find_bpmf_keys_for_char("你").is_empty());
        assert!(store.find_associated_tails("你").is_empty());
        assert_eq!(store.lookup_tc2sc_in_range(store.tc2sc_stage1_range, "繁"), None);
        assert_eq!(store.convert_tc2sc("繁"), "繁");
    }

    #[test]
    fn test_read_only_mmap_denies_concurrent_write_allows_delete_rename() {
        let mut unigrams = BTreeMap::new();
        unigrams.insert("t".to_string(), vec![("測".to_string(), -1.0f32, 0.0f32)]);
        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "1.0.1-share".to_string(),
            unigrams,
            bigrams: Vec::new(),
            bpmf_fwd: BTreeMap::new(),
            bpmf_rev: BTreeMap::new(),
            assoc: BTreeMap::new(),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: BTreeMap::new(),
            system_cins: Vec::new(),
            canned_messages_xml: "<plist><dict><key>CannedMessages</key><array></array></dict></plist>".to_string(),
        })
        .unwrap();

        let root = std::env::temp_dir().join(format!("kk_klm_share_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let klm_file = root.join("lexicon.klm");
        let renamed_file = root.join("lexicon.klm.old");
        fs::write(&klm_file, &bytes).unwrap();

        let mmap = ReadOnlyMmap::open(&klm_file).expect("ReadOnlyMmap::open");
        let single_handle_id = mmap.file_identity().expect("single-handle file_identity");
        let path_id = klm_file_cache_identity(&klm_file).expect("klm_file_cache_identity");
        assert_eq!(single_handle_id, path_id);

        // Concurrent write open MUST fail with ERROR_SHARING_VIOLATION (Win32 32) on Windows because
        // ReadOnlyMmap omits FILE_SHARE_WRITE (prevents in-place SIGBUS/UB mutation).
        // On POSIX/macOS, mmap(PROT_READ, MAP_SHARED) has no mandatory OS share-mode write lock.
        #[cfg(windows)]
        {
            let write_err = fs::OpenOptions::new()
                .write(true)
                .open(&klm_file)
                .expect_err("concurrent write open must be denied while mmap is active");
            assert_eq!(
                write_err.raw_os_error(),
                Some(32),
                "expected Win32 ERROR_SHARING_VIOLATION (32), got: {write_err}"
            );
        }

        // Atomic rename-aside MUST succeed while mmap is active (FILE_SHARE_DELETE preserved
        // for zero-downtime hot-swap upgrade/uninstall).
        fs::rename(&klm_file, &renamed_file)
            .expect("rename-aside must succeed while ReadOnlyMmap is held");
        assert_eq!(&mmap.as_bytes()[..8], KLM_MAGIC);

        drop(mmap);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_string_arena_intern_utf8_boundary_truncation() {
        let mut arena = StringArenaBuilder::new();
        // 1 ASCII byte + 22,000 x 3-byte CJK chars = 66,001 bytes; byte index 65,535 lands
        // inside a 3-byte UTF-8 sequence, so truncation must back off to a char boundary.
        let mut long_s = String::with_capacity(66_001);
        long_s.push('a');
        for _ in 0..22_000 {
            long_s.push('粵');
        }
        let (off, len) = arena.intern(&long_s);
        let slice = &arena.buf[off as usize..(off as usize + len as usize)];
        let decoded = std::str::from_utf8(slice).expect("truncated interned slice must be valid UTF-8");
        assert!(decoded.starts_with('a'));
        assert!(decoded.len() <= u16::MAX as usize);
        assert!(decoded.len() >= (u16::MAX as usize) - 2);
    }

    #[test]
    fn test_sqlite_readonly_fallback_loads_generic_relaxhk_cin() {
        let root = std::env::temp_dir().join(format!("kk_klm_sql_rhk_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db_path = root.join("KeyKey.db");
        {
            let db = SqliteDb::open_readwrite_create(db_path.to_str().unwrap()).unwrap();
            db.execute("CREATE TABLE unigrams (qstring TEXT, current TEXT, probability REAL, backoff REAL)").unwrap();
            db.execute("INSERT INTO unigrams VALUES ('@C:ngo', '我', -1.0, 0.0)").unwrap();
            db.execute("CREATE TABLE bigrams (qstring TEXT, previous TEXT, current TEXT, probability REAL)").unwrap();
            db.execute("CREATE TABLE \"Mandarin-bpmf-cin\" (key TEXT, value TEXT)").unwrap();
            db.execute("CREATE TABLE cooked_information (key TEXT, value TEXT)").unwrap();
            db.execute("INSERT INTO cooked_information VALUES ('version', '1.0.8-win11-2026')").unwrap();
            db.execute("CREATE TABLE \"Generic-Relaxhk-cin\" (key TEXT, value TEXT)").unwrap();
            for (k, v) in [
                ("__property_ename", "RelaxHK"),
                ("__property_cname", "鬆馳耶魯"),
                ("__property_tcname", "鬆馳耶魯"),
                ("__property_scname", "松驰耶鲁"),
                ("__property_selkey", "1234567890"),
                ("__property_endkey", "123456"),
                ("__property_keyname-n", "n"),
                ("__property_keyname-g", "g"),
                ("__property_keyname-o", "o"),
                ("ngo", "我"),
                ("ngo", "傲"),
            ] {
                let mut ins = db
                    .prepare("INSERT INTO \"Generic-Relaxhk-cin\" (key, value) VALUES (?, ?)")
                    .unwrap();
                ins.bind_text(1, k).unwrap();
                ins.bind_text(2, v).unwrap();
                ins.step().unwrap();
            }
        }

        let store = LexiconStore::load_from_sqlite_readonly(&db_path)
            .expect("load_from_sqlite_readonly should load Generic-Relaxhk-cin");
        assert!(store.has_system_cin("Generic-Relaxhk-cin"));
        assert_eq!(store.system_cin_localized_name("Generic-Relaxhk-cin", "zh_HK").as_deref(), Some("鬆馳耶魯"));
        assert_eq!(store.system_cin_localized_name("Generic-Relaxhk-cin", "zh_CN").as_deref(), Some("松驰耶鲁"));
        assert_eq!(store.system_cin_localized_name("Generic-Relaxhk-cin", "en").as_deref(), Some("RelaxHK"));
        assert_eq!(store.decoded_system_cin_count(), 0);
        let tbl = store
            .system_cin("Generic-Relaxhk-cin")
            .expect("Generic-Relaxhk-cin table decodes cleanly from SQLite fallback");
        assert_eq!(tbl.lookup_exact("ngo"), vec!["我".to_string(), "傲".to_string()]);

        drop(store);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_find_unigrams_by_prefix_english_namespace() {
        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        unigrams.insert("@E:but".to_string(), vec![("但係".to_string(), -1.1, 0.0)]);
        unigrams.insert("@E:butter".to_string(), vec![("牛油".to_string(), -1.3, 0.0)]);
        unigrams.insert("@E:button".to_string(), vec![("掣".to_string(), -1.5, 0.0)]);
        unigrams.insert("@E:cat".to_string(), vec![("貓".to_string(), -1.2, 0.0)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "1.0.36-win11-test".to_string(),
            unigrams,
            bigrams: Vec::new(),
            bpmf_fwd: BTreeMap::new(),
            bpmf_rev: BTreeMap::new(),
            assoc: BTreeMap::new(),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: BTreeMap::new(),
            system_cins: Vec::new(),
            canned_messages_xml: String::new(),
        })
        .unwrap();
        let store = LexiconStore::from_owned_bytes(bytes).unwrap();
        let rows = store.find_unigrams_by_prefix("@E:but", 8);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, "@E:but");
        assert_eq!(rows[0].1[0].value, "但係");
        assert_eq!(rows[1].0, "@E:butter");
        assert_eq!(rows[2].0, "@E:button");
    }
}
