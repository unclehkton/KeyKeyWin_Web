//! Pure-Rust Cantonese Phonetic Engine (`SmartCantonese` — `智慧粵語`).
//!
//! Single Source of Truth for:
//! - Cantonese romanization parsers: NewYale multi-habit (default, uniting Cantonese Yale,
//!   Sidney Lau, Traditional HK / HKID / English-style, EduHK non-`j*`, Guangdong, and 1-hop
//!   spoken mergers, with LSHK Jyutping accommodated last), Cantonese Yale (with native
//!   low-register `-h` and optional numeric tones `1–6`), Sidney Lau / HK Habitual, EduHK / ILE,
//!   and LSHK Jyutping (always last in priority).
//! - Hong Kong lazy-sound fuzzy mergers (`n/l`, `ng/∅`, `m/ng`, `gw/g`, `kw/k`, `-n/-ng`, `-t/-k`).
//! - Yale diacritic & ASCII formatters for offline reverse lookup and `OneKey` `` `y ``.
//! - Continuous multi-syllable character-offset DAG + Viterbi decoder with tone filtering,
//!   cursor editing, `Shift+Arrow` phrase marking, `Ctrl+2..6` quick save, `Tab` `斷詞`,
//!   candidate pinning/learning, and inline exclusions.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;

use crate::klm::LexiconStore;
use crate::user_db::UserLearningCache;

/// Disjoint Cantonese lexicon namespaces inside `"KKLM2026"` v2/v1 KLM and `KeyKey.db`.
pub const CANTONESE_KEY_PREFIX: &str = "@C:";
pub const CANTONESE_TONED_PREFIX: &str = "@CT:";
pub const CANTONESE_REV_PREFIX: &str = "@CR:";
pub const CANTONESE_PHRASE_TONES_PREFIX: &str = "@CP:";
/// Canonical 25-symbol phonological onset anchor index (`@CI:<onset_code>` -> `"<word>\t<bk>"`).
/// Shared across all 5 Cantonese romanization schemes and strictly read-only in KLM/`KeyKey.db`
/// (selected/excluded candidates always bind to their canonical `@C:<bk>` user-DB key).
pub const CANTONESE_ANCHOR_PREFIX: &str = "@CI:";

const MAX_PHRASE_LEN: usize = 6;
const MAX_SYLLABLE_BYTES: usize = 9;
const UNK_SYLLABLE_SCORE: f32 = -12.0;
const INCOMPLETE_PREFIX_SCORE: f32 = -8.5;
const UNK_BACKOFF: f32 = -0.35;
const SYLLABLE_STEP_COST: f32 = -0.30;
const PHRASE_LENGTH_BONUS_PER_EXTRA_SLOT: f32 = 0.35;
const FUZZY_SINGLE_PENALTY: f32 = -0.20;
const FUZZY_DOUBLE_PENALTY: f32 = -0.35;
const FUZZY_NASAL_PENALTY: f32 = -0.25;
const CROSS_HABIT_FALLBACK_PENALTY: f32 = -0.35;
// Strictly below `CROSS_HABIT_FALLBACK_PENALTY` (-0.35) so Jyutping fallback always ranks last.
const CROSS_HABIT_JYUTPING_FALLBACK_PENALTY: f32 = -0.50;
// NewYale multi-habit syllable hierarchy: primary Layer B1..B5 (0.0) > secondary Layer B1..B5
// (-0.08) > Layer A 1-hop spoken initial (-0.18) > Layer A 1-hop spoken coda (-0.24) >
// Layer B6 LSHK Jyutping & academic `j-` last-place tier (-0.40).
const NEWYALE_VARIANT_PENALTY: f32 = -0.08;
const NEWYALE_SPOKEN_INITIAL_PENALTY: f32 = -0.18;
const NEWYALE_SPOKEN_CODA_PENALTY: f32 = -0.24;
const JYUTPING_LAST_SYL_PENALTY: f32 = -0.40;
// Allows up to 6-syllable pure-Jyutping phrases in NewYale (`6 * -0.40 = -2.40 >= -2.60`)
// without pruning while non-Jyutping paths (`0.0` / `-0.08`) strictly outrank them.
const NEWYALE_DAG_FUZZY_BUDGET: f32 = -2.60;
const NON_NEWYALE_DAG_FUZZY_BUDGET: f32 = -0.55;
// Noise floor: max 2-slot `span == 1` boosted bigram (+2.45) minus min attested single (-10.50) = 12.95 < 14.0;
// also keeps normal single syllables ahead of unpinned `span == 2` phrases (which can add up to
// `USER_OVERRIDE_BONUS` +6.5 + freq cap +3.0 = +9.50) while remaining strictly below
// `PINNED_BONUS` (+25.0) and above 2 * (`UNK_SYLLABLE_SCORE` - 4.0) (-32.0).
const UNSEPARATED_SYLLABLE_SPLIT_PENALTY: f32 = -14.0;
// Log10 floor separating BMP Cantonese unigrams (-5.2..-8.35) from rare Ext-A/Plane-2+ glyphs (-9.50).
const TIER3_COMMON_SINGLE_FLOOR: f32 = -8.50;
// Log10 promotion floor for ultra-high-frequency deferred phrases (e.g. `你好` = -3.75 - 0.85 = -4.60
// on Yale `neih`, while keeping `摸黑` = -6.341 on Yale `moh` behind all 10 `磨..麼` single chars).
const DEFERRED_HIGH_CONF_PROMOTE_FLOOR: f32 = -5.00;
const TRAILING_PREFIX_PHRASE_PENALTY: f32 = -0.85;
// Secondary bonus on `@CI:` abbreviation Viterbi nodes (`DagNode.is_abbrev = true`).
// Primary priority is enforced structurally via lexicographic `(is_incomplete, has_abbrev, score)`
// DP ordering in `decode_phonetic_run`, guaranteeing complete non-abbrev full-syllable and
// trailing-prefix decodes unconditionally outrank `@CI:` across all log-probability ranges.
const ABBREV_DAG_NODE_PENALTY: f32 = -6.50;
// Mixed full-syllable + initial-onset (`首字母混拼`) bonus: outranks pure all-onset `@CI:`
// when both switches are enabled while remaining strictly `is_abbrev = true` below complete
// non-abbrev full-syllable and trailing-prefix decodes.
const MIXED_ABBREV_DAG_NODE_PENALTY: f32 = -5.20;
const USER_OVERRIDE_BONUS: f32 = 6.5;
const PINNED_BONUS: f32 = 25.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CantoneseScheme {
    NewYale,
    Yale,
    SidneyLau,
    EduHK,
    Jyutping,
}

impl Default for CantoneseScheme {
    fn default() -> Self {
        Self::NewYale
    }
}

impl CantoneseScheme {
    pub fn from_name(name: &str) -> Self {
        let lower = name.trim().to_ascii_lowercase();
        match lower.as_str() {
            "newyale" | "new yale" | "new-yale" | "新耶魯" | "新耶鲁" => Self::NewYale,
            "yale" | "耶魯" | "耶鲁" => Self::Yale,
            "sidneylau" | "sidney lau" | "sidney-lau" | "lau" | "hk" | "劉錫祥" | "刘锡祥" => {
                Self::SidneyLau
            }
            "eduhk" | "ile" | "教院" => Self::EduHK,
            "jyutping" | "lshk" | "jp" | "粵拼" | "粤拼" => Self::Jyutping,
            _ => Self::NewYale,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::NewYale => "NewYale",
            Self::Yale => "Yale",
            Self::SidneyLau => "SidneyLau",
            Self::EduHK => "EduHK",
            Self::Jyutping => "Jyutping",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::NewYale => "新耶魯（跨習慣融合） (NewYale)",
            Self::Yale => "耶魯粵語 (Yale)",
            Self::SidneyLau => "劉錫祥 / 香港慣用拼音 (Sidney Lau)",
            Self::EduHK => "教育學院拼音 (EduHK / ILE)",
            Self::Jyutping => "香港語言學學會粵拼 (Jyutping)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToneFilter {
    Any,
    Exact(u8),   // 1..=6
    LowRegister, // Yale `-h`: tones 4, 5, 6
}

impl ToneFilter {
    pub fn matches_tone(self, tone: u8) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(t) => t == tone,
            Self::LowRegister => (4..=6).contains(&tone),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParsedCantoneseSyllable {
    pub jyutping_base: String,
    pub tone: ToneFilter,
}

/// Canonical Jyutping initials sorted longest-first for deterministic prefix matching.
const JYUTPING_INITIALS: &[&str] = &[
    "ng", "gw", "kw", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "w", "z", "c", "s",
    "j",
];

/// Canonical Jyutping finals (including colloquial Cantonese finals present in `rime-cantonese`).
const JYUTPING_FINALS: &[&str] = &[
    "aa", "aai", "aau", "aam", "aan", "aang", "aap", "aat", "aak", "a", "ai", "au", "am", "an",
    "ang", "ap", "at", "ak", "e", "ei", "eu", "em", "en", "eng", "ep", "et", "ek", "i", "iu",
    "im", "in", "ing", "ip", "it", "ik", "o", "oi", "ou", "om", "on", "ong", "op", "ot", "ok",
    "u", "ui", "um", "un", "ung", "up", "ut", "uk", "oe", "oeng", "oek", "oet", "eoi", "eon",
    "eot", "yu", "yun", "yut",
];

pub fn is_valid_jyutping_final(f: &str) -> bool {
    JYUTPING_FINALS.contains(&f)
}

/// Returns true iff `base` is a valid toneless canonical Jyutping syllable.
pub fn is_valid_jyutping_base(base: &str) -> bool {
    if base.is_empty() || base.len() > 6 || !base.is_ascii() {
        return false;
    }
    if base == "m" || base == "ng" {
        return true;
    }
    if is_valid_jyutping_final(base) {
        return !matches!(base, "yu" | "yun" | "yut");
    }
    for &init in JYUTPING_INITIALS {
        if let Some(rest) = base.strip_prefix(init) {
            if !rest.is_empty() && is_valid_jyutping_final(rest) {
                return true;
            }
        }
    }
    false
}

/// Splits a Jyutping syllable such as `"hoeng1"`, `"m4"`, `"ng5"`, `"aa"` into `(base, Option<tone>)`.
pub fn split_jyutping_syllable(raw: &str) -> Option<(String, Option<u8>)> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || !trimmed.is_ascii() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let (base, tone) = if bytes.len() >= 2 && (b'1'..=b'6').contains(&bytes[bytes.len() - 1]) {
        (&trimmed[..bytes.len() - 1], Some(bytes[bytes.len() - 1] - b'0'))
    } else {
        (trimmed.as_str(), None)
    };
    if is_valid_jyutping_base(base) {
        Some((base.to_string(), tone))
    } else {
        None
    }
}

/// Strips trailing tone marker:
/// - Numeric digits `1..=6` (or `7..=9` -> `1`/`3`/`6` when `allow_entering_789` is true)
/// - Rime/TypeDuck non-numeric letter tone suffixes (`v`=1, `x`=2, `q`=3, `vv`=4, `xx`=5, `qq`=6),
///   which never occur in any valid Cantonese syllable across Yale, Jyutping, Sidney Lau, or EduHK.
fn strip_trailing_tone_digit(s: &str, allow_entering_789: bool) -> Option<(&str, Option<u8>)> {
    if s.is_empty() {
        return None;
    }
    let b = s.as_bytes();
    let last = b[b.len() - 1];
    let (stem, tone) = if last.is_ascii_digit() {
        if b.len() < 2 {
            return None;
        }
        let tone = match last {
            b'1'..=b'6' => last - b'0',
            b'7' if allow_entering_789 => 1,
            b'8' if allow_entering_789 => 3,
            b'9' if allow_entering_789 => 6,
            _ => return None,
        };
        (&s[..b.len() - 1], Some(tone))
    } else if let Some(st) = s.strip_suffix("vv") {
        (st, Some(4))
    } else if let Some(st) = s.strip_suffix("xx") {
        (st, Some(5))
    } else if let Some(st) = s.strip_suffix("qq") {
        (st, Some(6))
    } else if let Some(st) = s.strip_suffix('v') {
        (st, Some(1))
    } else if let Some(st) = s.strip_suffix('x') {
        (st, Some(2))
    } else if let Some(st) = s.strip_suffix('q') {
        (st, Some(3))
    } else {
        (s, None)
    };
    if stem.is_empty()
        || stem
            .bytes()
            .any(|c| !c.is_ascii_lowercase() || matches!(c, b'v' | b'x' | b'q'))
    {
        return None;
    }
    Some((stem, tone))
}

fn push_unique_parsed(
    out: &mut Vec<ParsedCantoneseSyllable>,
    base: String,
    tone: ToneFilter,
) {
    if !is_valid_jyutping_base(&base) {
        return;
    }
    let item = ParsedCantoneseSyllable {
        jyutping_base: base,
        tone,
    };
    if !out.contains(&item) {
        out.push(item);
    }
}

/// Strips optional Yale low-register `-h` marker from a final string.
/// In standard Cantonese Yale, `-h` sits immediately before the final consonant coda
/// (`ng`, `m`, `n`, `p`, `t`, `k`) or at the very end of an open vowel / diphthong / syllabic nasal.
fn strip_yale_low_h(final_str: &str) -> (&str, bool) {
    if final_str.ends_with('h') && final_str.len() >= 2 {
        return (&final_str[..final_str.len() - 1], true);
    }
    (final_str, false)
}

fn split_yale_final_low_h(final_str: &str) -> Option<(String, bool)> {
    if final_str.is_empty() {
        return None;
    }
    for coda in ["ng", "m", "n", "p", "t", "k"] {
        if let Some(before_coda) = final_str.strip_suffix(coda) {
            if let Some(nuc) = before_coda.strip_suffix('h') {
                if !nuc.is_empty() {
                    return Some((format!("{nuc}{coda}"), true));
                }
            }
            return Some((final_str.to_string(), false));
        }
    }
    let (stripped, had_h) = strip_yale_low_h(final_str);
    Some((stripped.to_string(), had_h))
}

fn map_yale_final(init_jp: &str, yale_fin: &str) -> Option<(&'static str, &'static str)> {
    // Returns (effective_jyutping_initial_override_or_empty_flag, jyutping_final)
    // Special case: empty initial + yu/yun/yut -> Jyutping jyu/jyun/jyut.
    let jp_fin = match yale_fin {
        "a" => "aa",
        "aa" => "aa",
        "aai" => "aai",
        "aau" => "aau",
        "aam" => "aam",
        "aan" => "aan",
        "aang" => "aang",
        "aap" => "aap",
        "aat" => "aat",
        "aak" => "aak",
        "ai" => "ai",
        "au" => "au",
        "am" => "am",
        "an" => "an",
        "ang" => "ang",
        "ap" => "ap",
        "at" => "at",
        "ak" => "ak",
        "e" => "e",
        "ei" => "ei",
        "em" => "em",
        "en" => "en",
        "eng" => "eng",
        "ep" => "ep",
        "et" => "et",
        "ek" => "ek",
        "eu" => "oe",
        "eung" => "oeng",
        "euk" => "oek",
        "eui" => "eoi",
        "eun" => "eon",
        "eut" => "eot",
        "i" => "i",
        "iu" => "iu",
        "im" => "im",
        "in" => "in",
        "ing" => "ing",
        "ip" => "ip",
        "it" => "it",
        "ik" => "ik",
        "o" => "o",
        "oi" => "oi",
        "ou" => "ou",
        "om" => "om",
        "on" => "on",
        "ong" => "ong",
        "op" => "op",
        "ot" => "ot",
        "ok" => "ok",
        "u" => "u",
        "ui" => "ui",
        "um" => "um",
        "un" => "un",
        "ung" => "ung",
        "up" => "up",
        "ut" => "ut",
        "uk" => "uk",
        "yu" => "yu",
        "yun" => "yun",
        "yut" => "yut",
        _ => return None,
    };
    if init_jp.is_empty() && matches!(jp_fin, "yu" | "yun" | "yut") {
        return Some(("j", jp_fin));
    }
    Some(("", jp_fin))
}

fn parse_yale(raw: &str) -> Vec<ParsedCantoneseSyllable> {
    let mut out = Vec::new();
    let Some((stem, digit_tone)) = strip_trailing_tone_digit(raw, false) else {
        return out;
    };
    if stem.is_empty() || stem.len() > MAX_SYLLABLE_BYTES {
        return out;
    }

    // Syllabic nasals: m, mh, ng, ngh
    if stem == "m" || stem == "ng" {
        let tf = match digit_tone {
            Some(t) => ToneFilter::Exact(t),
            None => ToneFilter::Any,
        };
        push_unique_parsed(&mut out, stem.to_string(), tf);
        return out;
    }
    if stem == "mh" || stem == "ngh" {
        let base = &stem[..stem.len() - 1];
        let tf = match digit_tone {
            Some(t) if (4..=6).contains(&t) => ToneFilter::Exact(t),
            Some(_) => return out,
            None => ToneFilter::LowRegister,
        };
        push_unique_parsed(&mut out, base.to_string(), tf);
        return out;
    }

    // Yale `yu` / `yun` / `yut` / `yuh` / `yuhn` / `yuht` collapse initial `y` + `yu`.
    if stem.starts_with("yu") && !stem.starts_with("yung") && !stem.starts_with("yuk") && !stem.starts_with("yuhng") && !stem.starts_with("yuhk") {
        if let Some((clean_fin, had_h)) = split_yale_final_low_h(stem) {
            if matches!(clean_fin.as_str(), "yu" | "yun" | "yut") {
                let tf = match (had_h, digit_tone) {
                    (true, Some(t)) if (4..=6).contains(&t) => Some(ToneFilter::Exact(t)),
                    (true, Some(_)) => None,
                    (true, None) => Some(ToneFilter::LowRegister),
                    (false, Some(t)) => Some(ToneFilter::Exact(t)),
                    (false, None) => Some(ToneFilter::Any),
                };
                if let Some(tf) = tf {
                    push_unique_parsed(&mut out, format!("j{clean_fin}"), tf);
                }
            }
        }
    }

    // Initial table for Yale (longest-first).
    const YALE_INITIALS: &[(&str, &str)] = &[
        ("ch", "c"),
        ("ng", "ng"),
        ("gw", "gw"),
        ("kw", "kw"),
        ("b", "b"),
        ("p", "p"),
        ("m", "m"),
        ("f", "f"),
        ("d", "d"),
        ("t", "t"),
        ("n", "n"),
        ("l", "l"),
        ("g", "g"),
        ("k", "k"),
        ("h", "h"),
        ("w", "w"),
        ("j", "z"),
        ("s", "s"),
        ("y", "j"),
        ("", ""),
    ];

    for &(y_init, jp_init) in YALE_INITIALS {
        let Some(rest) = stem.strip_prefix(y_init) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        // Prevent double-y like `yyu` or empty initial matching after valid initial when vowel absent.
        if y_init == "y" && rest.starts_with("yu") {
            continue;
        }
        if let Some((clean_fin, had_h)) = split_yale_final_low_h(rest) {
            if let Some((init_override, jp_fin)) = map_yale_final(jp_init, &clean_fin) {
                let tf = match (had_h, digit_tone) {
                    (true, Some(t)) if (4..=6).contains(&t) => ToneFilter::Exact(t),
                    (true, Some(_)) => continue,
                    (true, None) => ToneFilter::LowRegister,
                    (false, Some(t)) => ToneFilter::Exact(t),
                    (false, None) => ToneFilter::Any,
                };
                let eff_init = if !init_override.is_empty() {
                    init_override
                } else {
                    jp_init
                };
                // Disallow invalid zero-initial `j` collisions (e.g. `yi` handled by y_init="y").
                if y_init.is_empty() && matches!(clean_fin.as_str(), "yu" | "yun" | "yut") {
                    continue;
                }
                let base = format!("{eff_init}{jp_fin}");
                push_unique_parsed(&mut out, base, tf);
                if clean_fin == "a" {
                    push_unique_parsed(&mut out, format!("{eff_init}a"), tf);
                } else if jp_fin == "oe" {
                    push_unique_parsed(&mut out, format!("{eff_init}eu"), tf);
                } else if jp_fin == "eot" {
                    push_unique_parsed(&mut out, format!("{eff_init}oet"), tf);
                }
                if !y_init.is_empty() {
                    break;
                }
            }
        }
    }
    out
}

fn parse_jyutping(raw: &str) -> Vec<ParsedCantoneseSyllable> {
    let mut out = Vec::new();
    let Some((stem, digit_tone)) = strip_trailing_tone_digit(raw, false) else {
        return out;
    };
    if is_valid_jyutping_base(stem) {
        let tf = match digit_tone {
            Some(t) => ToneFilter::Exact(t),
            None => ToneFilter::Any,
        };
        push_unique_parsed(&mut out, stem.to_string(), tf);
    }
    out
}

fn parse_sidney_lau(raw: &str) -> Vec<ParsedCantoneseSyllable> {
    let mut out = Vec::new();
    let Some((stem, digit_tone)) = strip_trailing_tone_digit(raw, true) else {
        return out;
    };
    if stem.is_empty() || stem.len() > MAX_SYLLABLE_BYTES {
        return out;
    }
    let tf = match digit_tone {
        Some(t) => ToneFilter::Exact(t),
        None => ToneFilter::Any,
    };
    if stem == "m" || stem == "ng" {
        push_unique_parsed(&mut out, stem.to_string(), tf);
        return out;
    }
    // Bare `ue` / `uen` / `uet` or `yue` / `yuen` / `yuet` -> `jyu` / `jyun` / `jyut`
    // Note: in Sidney Lau, `yun` is also `jeon` (e.g. 潤 `jeon6` = `yun6`) and `yut` is `jeot`.
    match stem {
        "ue" | "yue" | "yu" => {
            push_unique_parsed(&mut out, "jyu".to_string(), tf);
            return out;
        }
        "uen" | "yuen" => {
            push_unique_parsed(&mut out, "jyun".to_string(), tf);
            return out;
        }
        "yun" => {
            push_unique_parsed(&mut out, "jeon".to_string(), tf);
            push_unique_parsed(&mut out, "jyun".to_string(), tf);
            return out;
        }
        "uet" | "yuet" => {
            push_unique_parsed(&mut out, "jyut".to_string(), tf);
            return out;
        }
        "yut" => {
            push_unique_parsed(&mut out, "jeot".to_string(), tf);
            push_unique_parsed(&mut out, "jyut".to_string(), tf);
            return out;
        }
        _ => {}
    }

    const LAU_INITIALS: &[(&str, &str)] = &[
        ("ch", "c"),
        ("sh", "s"),
        ("ts", "c"),
        ("ng", "ng"),
        ("gw", "gw"),
        ("kw", "kw"),
        ("b", "b"),
        ("p", "p"),
        ("m", "m"),
        ("f", "f"),
        ("d", "d"),
        ("t", "t"),
        ("n", "n"),
        ("l", "l"),
        ("g", "g"),
        ("k", "k"),
        ("h", "h"),
        ("w", "w"),
        ("j", "z"),
        ("s", "s"),
        ("y", "j"),
        ("", ""),
    ];

    for &(l_init, jp_init) in LAU_INITIALS {
        let Some(rest) = stem.strip_prefix(l_init) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let mapped_finals: &[&str] = match rest {
            "a" | "aa" => &["aa", "a"],
            "oh" | "o" => &["o"],
            "oo" | "u" => &["u"],
            "ooi" => &["ui"],
            "oon" => &["un"],
            "oot" => &["ut"],
            "ui" => &["eoi", "ui"],
            "un" => &["eon", "un"],
            "ut" => &["eot", "ut"],
            "ue" | "yu" => &["yu"],
            "uen" | "yun" => &["yun"],
            "uet" | "yut" => &["yut"],
            "eu" => &["oe", "eu"],
            "eung" => &["oeng"],
            "euk" => &["oek"],
            "eui" => &["eoi"],
            "eun" => &["eon"],
            "eut" => &["eot", "oet"],
            _ if is_valid_jyutping_final(rest) => &[rest],
            _ => &[],
        };
        if !mapped_finals.is_empty() {
            for &jf in mapped_finals {
                push_unique_parsed(&mut out, format!("{jp_init}{jf}"), tf);
            }
            if !l_init.is_empty() {
                break;
            }
        }
    }
    out
}

fn parse_eduhk(raw: &str) -> Vec<ParsedCantoneseSyllable> {
    let mut out = Vec::new();
    let Some((stem, digit_tone)) = strip_trailing_tone_digit(raw, true) else {
        return out;
    };
    if stem.is_empty() || stem.len() > MAX_SYLLABLE_BYTES {
        return out;
    }
    let tf = match digit_tone {
        Some(t) => ToneFilter::Exact(t),
        None => ToneFilter::Any,
    };
    if stem == "m" || stem == "ng" {
        push_unique_parsed(&mut out, stem.to_string(), tf);
        return out;
    }
    // Bare `y` / `yu` / `yue` / `yn` / `yun` / `yuen` / `yt` / `yut` / `yuet` -> `jyu` / `jyun` / `jyut`
    match stem {
        "y" | "yu" | "yue" => {
            push_unique_parsed(&mut out, "jyu".to_string(), tf);
            return out;
        }
        "yn" | "yun" | "yuen" => {
            push_unique_parsed(&mut out, "jyun".to_string(), tf);
            return out;
        }
        "yt" | "yut" | "yuet" => {
            push_unique_parsed(&mut out, "jyut".to_string(), tf);
            return out;
        }
        _ => {}
    }

    const EDU_INITIALS: &[(&str, &str)] = &[
        ("dz", "z"),
        ("ts", "c"),
        ("ng", "ng"),
        ("gw", "gw"),
        ("kw", "kw"),
        ("b", "b"),
        ("p", "p"),
        ("m", "m"),
        ("f", "f"),
        ("d", "d"),
        ("t", "t"),
        ("n", "n"),
        ("l", "l"),
        ("g", "g"),
        ("k", "k"),
        ("h", "h"),
        ("w", "w"),
        ("z", "z"),
        ("s", "s"),
        ("j", "j"),
        ("", ""),
    ];

    for &(e_init, jp_init) in EDU_INITIALS {
        let Some(rest) = stem.strip_prefix(e_init) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let jp_fin = match rest {
            "y" | "yu" | "yue" => "yu",
            "yn" | "yun" | "yuen" => "yun",
            "yt" | "yut" | "yuet" => "yut",
            "oey" => "eoi",
            "oen" => "eon",
            "oet" => "eot",
            _ if is_valid_jyutping_final(rest) => rest,
            _ => continue,
        };
        push_unique_parsed(&mut out, format!("{jp_init}{jp_fin}"), tf);
        if jp_fin == "eot" {
            push_unique_parsed(&mut out, format!("{jp_init}oet"), tf);
        }
        if !e_init.is_empty() {
            break;
        }
    }
    out
}

#[derive(Debug, Clone)]
struct NewYaleSylHit {
    base: String,
    tone: ToneFilter,
    penalty: f32,
    is_fuzzy: bool,
    is_jyutping_last: bool,
}

struct NewYaleIndex {
    entries: HashMap<String, Vec<NewYaleSylHit>>,
    prefixes: HashSet<String>,
    non_jyutping_keys: Vec<String>,
    jyutping_last_keys: Vec<String>,
}

fn newyale_both_habitual_inits(init: &str) -> &'static [&'static str] {
    match init {
        "b" => &["b", "p"],
        "d" => &["d", "t"],
        "g" => &["g", "k"],
        "gw" => &["gw", "kw"],
        "z" => &["j", "ch", "ts"],
        "c" => &["ch", "ts"],
        "s" => &["s", "sh"],
        "j" => &["y"],
        "" => &[""],
        "p" => &["p"],
        "m" => &["m"],
        "f" => &["f"],
        "t" => &["t"],
        "n" => &["n"],
        "l" => &["l"],
        "k" => &["k"],
        "ng" => &["ng"],
        "h" => &["h"],
        "kw" => &["kw"],
        "w" => &["w"],
        _ => &[""],
    }
}

fn newyale_coda_merger(fin: &str) -> Option<&'static str> {
    match fin {
        "aang" => Some("aan"),
        "aan" => Some("aang"),
        "ang" => Some("an"),
        "an" => Some("ang"),
        "eng" => Some("en"),
        "en" => Some("eng"),
        "ing" => Some("in"),
        "in" => Some("ing"),
        "ong" => Some("on"),
        "on" => Some("ong"),
        "aak" => Some("aat"),
        "aat" => Some("aak"),
        "ak" => Some("at"),
        "at" => Some("ak"),
        "ek" => Some("et"),
        "et" => Some("ek"),
        "ik" => Some("it"),
        "it" => Some("ik"),
        "ok" => Some("ot"),
        "ot" => Some("ok"),
        _ => None,
    }
}

fn newyale_spoken_initial_targets(base: &str) -> Vec<String> {
    if base == "m" {
        return vec!["ng".to_string()];
    }
    if base == "ng" {
        return vec!["m".to_string()];
    }
    let (init, fin) = split_jyutping_init_final(base);
    let mut targets = Vec::new();
    let cand = match init {
        "n" => Some(format!("l{fin}")),
        "l" => Some(format!("n{fin}")),
        "ng" if fin.starts_with('a') || fin.starts_with('o') || fin.starts_with('e') => {
            Some(fin.to_string())
        }
        "" if (fin.starts_with('a') || fin.starts_with('o') || fin.starts_with('e'))
            && fin != "m"
            && fin != "ng" =>
        {
            Some(format!("ng{fin}"))
        }
        "gw" if fin.starts_with('o') => Some(format!("g{fin}")),
        "g" if fin.starts_with('o') => Some(format!("gw{fin}")),
        "kw" if fin.starts_with('o') => Some(format!("k{fin}")),
        "k" if fin.starts_with('o') => Some(format!("kw{fin}")),
        _ => None,
    };
    if let Some(c) = cand {
        if is_valid_jyutping_base(&c) {
            targets.push(c);
        }
    }
    targets
}

fn newyale_render_layer_b_non_jyutping(base: &str) -> Vec<(String, ToneFilter, u8)> {
    // Returns (key, tone_filter, tier_rank) where lower tier_rank wins on tie:
    //   0 = Layer B1 primary Yale (exact toneless stem)
    //   1 = Layer B2 primary Sidney Lau
    //   2 = Layer B3 primary Traditional HK / HKID
    //   3 = Secondary Layer B1..B5 variants (`-0.08`)
    let mut map: HashMap<(String, ToneFilter), u8> = HashMap::new();
    let mut add = |key: String, tone: ToneFilter, rank: u8| {
        if !key.is_empty() && key.len() <= 12 && key.bytes().all(|b| b.is_ascii_lowercase()) {
            map.entry((key, tone))
                .and_modify(|r| {
                    if rank < *r {
                        *r = rank;
                    }
                })
                .or_insert(rank);
        }
    };

    if base == "m" || base == "ng" {
        add(base.to_string(), ToneFilter::Any, 0);
        add(format!("{base}h"), ToneFilter::LowRegister, 3);
        return map.into_iter().map(|((k, t), r)| (k, t, r)).collect();
    }

    let (init, fin) = split_jyutping_init_final(base);

    // Layer B1: Cantonese Yale (rank 0 for primary toneless stem, rank 3 for open-aa / low-h)
    let y_stem = jyutping_base_to_yale_stem(base, false);
    add(y_stem.clone(), ToneFilter::Any, 0);
    if fin == "aa" {
        let y_init = match init {
            "z" => "j",
            "c" => "ch",
            "j" => "y",
            o => o,
        };
        add(format!("{y_init}aa"), ToneFilter::Any, 3);
        add(format!("{y_init}aah"), ToneFilter::LowRegister, 3);
    }
    let y_low = jyutping_base_to_yale_stem(base, true);
    add(y_low, ToneFilter::LowRegister, 3);

    // Layer B2: Sidney Lau (rank 1 for primary, rank 3 for secondary)
    if init == "w" && fin == "u" {
        add("woo".to_string(), ToneFilter::Any, 1);
        add("wu".to_string(), ToneFilter::Any, 1);
        add("oo".to_string(), ToneFilter::Any, 3);
    } else if init == "j" && fin == "yu" {
        add("yu".to_string(), ToneFilter::Any, 1);
        add("yue".to_string(), ToneFilter::Any, 1);
        add("ue".to_string(), ToneFilter::Any, 3);
    } else if init == "j" && fin == "yun" {
        add("yuen".to_string(), ToneFilter::Any, 1);
        add("uen".to_string(), ToneFilter::Any, 3);
    } else if init == "j" && fin == "yut" {
        add("yuet".to_string(), ToneFilter::Any, 1);
        add("uet".to_string(), ToneFilter::Any, 3);
    } else {
        let s_init = match init {
            "z" => "j",
            "c" => "ch",
            "j" => "y",
            o => o,
        };
        let s_fins: &[(&str, bool)] = match fin {
            "aa" => &[("a", true)],
            "o" => &[("oh", true), ("o", true)],
            "ou" => &[("o", true)],
            "u" => &[("oo", true), ("u", true)],
            "ui" => &[("ooi", true), ("ui", true)],
            "un" => &[("oon", true), ("un", true)],
            "ut" => &[("oot", true), ("ut", true)],
            "oe" => &[("euh", true), ("eu", true)],
            "oeng" => &[("eung", true)],
            "oek" => &[("euk", true)],
            "eoi" => &[("ui", true)],
            "eon" => &[("un", true)],
            "eot" | "oet" => &[("ut", true)],
            "yu" => &[("ue", true), ("u", false)],
            "yun" => &[("uen", true)],
            "yut" => &[("uet", true)],
            _ => &[],
        };
        if s_fins.is_empty() {
            add(format!("{s_init}{fin}"), ToneFilter::Any, 1);
        } else {
            for &(sf, prim) in s_fins {
                add(format!("{s_init}{sf}"), ToneFilter::Any, if prim { 1 } else { 3 });
            }
        }
        if init == "w" && matches!(fin, "ui" | "un" | "ut") {
            add(format!("oo{}", &fin[1..]), ToneFilter::Any, 3);
        }
    }

    // Layer B3: Two-branch historical HK (Eitel/Dyer-Ball, 1888 SR, Meyer-Wempe) & English habits
    if init == "j" && fin == "yu" {
        add("yu".to_string(), ToneFilter::Any, 2);
        add("yue".to_string(), ToneFilter::Any, 2);
        add("ue".to_string(), ToneFilter::Any, 3);
    } else if init == "j" && fin == "yun" {
        add("yuen".to_string(), ToneFilter::Any, 2);
        add("uen".to_string(), ToneFilter::Any, 3);
        add("un".to_string(), ToneFilter::Any, 3);
    } else if init == "j" && fin == "yut" {
        add("yuet".to_string(), ToneFilter::Any, 2);
        add("uet".to_string(), ToneFilter::Any, 3);
    } else if init == "w" && fin == "u" {
        add("wu".to_string(), ToneFilter::Any, 2);
        add("woo".to_string(), ToneFilter::Any, 3);
        add("u".to_string(), ToneFilter::Any, 3);
        add("oo".to_string(), ToneFilter::Any, 3);
    } else {
        let mut hk_inits: Vec<(&str, bool)> = Vec::new();
        match init {
            "b" => hk_inits.push(("p", true)),
            "d" => hk_inits.push(("t", true)),
            "g" => {
                hk_inits.push(("k", true));
                if matches!(fin, "un" | "ui" | "ut") {
                    hk_inits.push(("kw", true));
                }
            }
            "k" => {
                hk_inits.push(("k", true));
                if matches!(fin, "un" | "ui" | "ut") {
                    hk_inits.push(("kw", false));
                }
            }
            "gw" => hk_inits.push(("kw", true)),
            "z" | "c" => {
                hk_inits.push(("ch", true));
                hk_inits.push(("ts", true));
            }
            "s" => {
                hk_inits.push(("s", true));
                hk_inits.push(("sh", true));
            }
            "j" => {
                hk_inits.push(("y", true));
                if matches!(fin, "i" | "iu" | "ip" | "ik" | "im" | "in" | "ing" | "it") {
                    hk_inits.push(("", false));
                }
            }
            other => hk_inits.push((other, true)),
        }
        let mut hk_fins: Vec<(&str, bool)> = Vec::new();
        match fin {
            "aa" | "a" => {
                hk_fins.push(("a", true));
                if matches!(init, "" | "w") {
                    hk_fins.push(("ah", false));
                }
            }
            "aai" | "aau" | "aam" | "aan" | "aang" | "aap" | "aat" | "aak" => {
                hk_fins.push((&fin[1..], true));
                hk_fins.push((fin, false));
            }
            "ai" | "au" | "am" | "an" | "ang" | "ap" | "at" | "ak" => {
                hk_fins.push((fin, true));
            }
            "ei" => {
                hk_fins.push(("ei", true));
                hk_fins.push(("i", true));
                hk_fins.push(("ee", false));
            }
            "o" => {
                hk_fins.push(("o", true));
                hk_fins.push(("oh", false));
            }
            "ou" => hk_fins.push(("o", true)),
            "u" => {
                hk_fins.push(("u", true));
                hk_fins.push(("oo", false));
            }
            "ui" => {
                hk_fins.push(("ui", true));
                hk_fins.push(("ooi", false));
            }
            "un" => {
                hk_fins.push(("un", true));
                hk_fins.push(("oon", false));
            }
            "ung" => {
                hk_fins.push(("ung", true));
                hk_fins.push(("oong", false));
            }
            "ut" => {
                hk_fins.push(("ut", true));
                hk_fins.push(("oot", false));
            }
            "uk" => {
                hk_fins.push(("uk", true));
                hk_fins.push(("ook", false));
            }
            "oe" => hk_fins.push(("eu", true)),
            "oeng" => hk_fins.push(("eung", true)),
            "oek" => hk_fins.push(("euk", true)),
            "oet" => {
                hk_fins.push(("ut", true));
                hk_fins.push(("eut", false));
            }
            "eoi" => hk_fins.push(("ui", true)),
            "eon" => hk_fins.push(("un", true)),
            "eot" => hk_fins.push(("ut", true)),
            "yu" => {
                hk_fins.push(("u", true));
                hk_fins.push(("ue", true));
            }
            "yun" => hk_fins.push(("uen", true)),
            "yut" => hk_fins.push(("uet", true)),
            other => hk_fins.push((other, true)),
        }
        for &(hi, ip) in &hk_inits {
            for &(hf, fp) in &hk_fins {
                add(format!("{hi}{hf}"), ToneFilter::Any, if ip && fp { 2 } else { 3 });
            }
        }
        if init == "w" && matches!(fin, "ui" | "un" | "ut") {
            add(format!("oo{}", &fin[1..]), ToneFilter::Any, 3);
        }
    }

    let hab_fins: &[&str] = match fin {
        "oi" => &["oy"],
        "am" => &["um"],
        "ap" => &["up"],
        "an" => &["un", "en"],
        "at" => &["ut"],
        "ang" => &["eng"],
        "ak" => &["uck"],
        "au" => &["ow"],
        "aai" => &["ai", "ay"],
        "aau" => &["au"],
        "aam" => &["am"],
        "aan" => &["an"],
        "aang" => &["ang"],
        "aap" => &["ap"],
        "aat" => &["at"],
        "aak" => &["ak"],
        "ou" => &["oo"],
        "o" => &["or", "aw"],
        "ok" => &["ock"],
        "ung" => &["ong"],
        "uk" => &["ok"],
        "e" => &["eah", "ea"],
        "ei" | "ai" => &["ay"],
        "ik" => &["ick"],
        "iu" => &["ew", "iew"],
        "oe" => &["oeh", "ur", "er"],
        "oeng" => &["eong", "oeng", "ueng"],
        "oek" => &["oek", "uek"],
        "i" => &["ee"],
        _ => &[],
    };
    for &hi in newyale_both_habitual_inits(init) {
        for &vf in hab_fins {
            add(format!("{hi}{vf}"), ToneFilter::Any, 3);
        }
    }
    if matches!(init, "" | "g" | "k" | "h" | "ng") {
        if fin == "am" {
            for &hi in newyale_both_habitual_inits(init) {
                add(format!("{hi}om"), ToneFilter::Any, 3);
            }
        } else if fin == "ap" {
            for &hi in newyale_both_habitual_inits(init) {
                add(format!("{hi}op"), ToneFilter::Any, 3);
            }
        }
    }
    match base {
        "zi" | "ci" => {
            add("tsz".to_string(), ToneFilter::Any, 3);
            add("tze".to_string(), ToneFilter::Any, 3);
        }
        "si" => {
            add("sze".to_string(), ToneFilter::Any, 3);
            add("sz".to_string(), ToneFilter::Any, 3);
        }
        "ji" => add("yee".to_string(), ToneFilter::Any, 3),
        "joeng" => add("young".to_string(), ToneFilter::Any, 3),
        "di" => add("d".to_string(), ToneFilter::Any, 3),
        _ => {}
    }

    // Layer B4: EduHK non-academic-j
    if init == "j" {
        match fin {
            "yu" => add("y".to_string(), ToneFilter::Any, 3),
            "yun" => add("yn".to_string(), ToneFilter::Any, 3),
            "yut" => add("yt".to_string(), ToneFilter::Any, 3),
            _ => {}
        }
    } else {
        let e_init = match init {
            "z" => "dz",
            "c" => "ts",
            other => other,
        };
        let e_fins: &[&str] = match fin {
            "eoi" => &["oey"],
            "eon" => &["oen"],
            "eot" | "oet" => &["oet"],
            "yu" => &["y", "yue"],
            "yun" => &["yn", "yuen"],
            "yut" => &["yt", "yuet"],
            _ => &[],
        };
        if e_fins.is_empty() {
            add(format!("{e_init}{fin}"), ToneFilter::Any, 3);
        } else {
            for &ef in e_fins {
                add(format!("{e_init}{ef}"), ToneFilter::Any, 3);
            }
        }
    }

    // Layer B5: Guangdong / Pinyin-influenced
    if init == "gw" || init == "kw" {
        let g_init = if init == "gw" { "gu" } else { "ku" };
        add(format!("{g_init}{fin}"), ToneFilter::Any, 3);
        if let Some(rest) = fin.strip_prefix("aa") {
            add(format!("{g_init}a{rest}"), ToneFilter::Any, 3);
        }
        if fin == "ong" {
            add(format!("{g_init}ang"), ToneFilter::Any, 3);
        }
    }
    if init == "c" || init == "s" {
        let p_init = if init == "c" { "q" } else { "x" };
        if fin.starts_with('i') {
            add(format!("{p_init}{fin}"), ToneFilter::Any, 3);
        } else if let Some(rest) = fin.strip_prefix("yu") {
            add(format!("{p_init}u{rest}"), ToneFilter::Any, 3);
        }
    }
    if fin == "aau" || fin == "au" {
        for &hi in newyale_both_habitual_inits(init) {
            add(format!("{hi}ao"), ToneFilter::Any, 3);
        }
        if init == "z" {
            add("zao".to_string(), ToneFilter::Any, 3);
        }
    }

    map.into_iter().map(|((k, t), r)| (k, t, r)).collect()
}

fn newyale_render_layer_b_jyutping_last(base: &str) -> Vec<String> {
    let mut keys = vec![base.to_string()];
    if base != "m" && base != "ng" {
        let (init, fin) = split_jyutping_init_final(base);
        if init == "j" {
            let e_fins: &[&str] = match fin {
                "eoi" => &["oey"],
                "eon" => &["oen"],
                "eot" | "oet" => &["oet"],
                "yu" => &["y", "yue"],
                "yun" => &["yn", "yuen"],
                "yut" => &["yt", "yuet"],
                _ => &[],
            };
            for &ef in e_fins {
                let k = format!("j{ef}");
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
    }
    keys
}

fn get_newyale_index() -> &'static NewYaleIndex {
    static INDEX: OnceLock<NewYaleIndex> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut all_bases: Vec<String> = vec!["m".to_string(), "ng".to_string()];
        for &fin in JYUTPING_FINALS {
            if is_valid_jyutping_base(fin) && !all_bases.iter().any(|b| b == fin) {
                all_bases.push(fin.to_string());
            }
        }
        for &init in JYUTPING_INITIALS {
            for &fin in JYUTPING_FINALS {
                // Exclude phonotactically impossible Cantonese `j + u/ui/un/ut` (only `jyu`/`jyun`/`jyut` & `jung`/`juk` exist).
                if init == "j" && matches!(fin, "u" | "ui" | "un" | "ut") {
                    continue;
                }
                let b = format!("{init}{fin}");
                if is_valid_jyutping_base(&b) && !all_bases.iter().any(|x| x == &b) {
                    all_bases.push(b);
                }
            }
        }

        let mut raw_entries: HashMap<String, Vec<NewYaleSylHit>> = HashMap::new();
        fn insert_hit(
            raw_entries: &mut HashMap<String, Vec<NewYaleSylHit>>,
            key: String,
            hit: NewYaleSylHit,
        ) {
            let bucket = raw_entries.entry(key).or_default();
            if let Some(ex) = bucket
                .iter_mut()
                .find(|h| h.base == hit.base && h.tone == hit.tone)
            {
                let better = (!hit.is_jyutping_last && ex.is_jyutping_last)
                    || (hit.is_jyutping_last == ex.is_jyutping_last
                        && ((!hit.is_fuzzy && ex.is_fuzzy)
                            || (hit.is_fuzzy == ex.is_fuzzy && hit.penalty > ex.penalty)));
                if better {
                    *ex = hit;
                }
            } else {
                bucket.push(hit);
            }
        }

        // Pass 1: Non-Jyutping Layer B1..B5 + Layer A 1-hop spoken initial/coda expansions.
        for base in &all_bases {
            for (k, tone, rank) in newyale_render_layer_b_non_jyutping(base) {
                let pen = match rank {
                    0 => 0.0,
                    1 => -0.02,
                    2 => -0.04,
                    _ => NEWYALE_VARIANT_PENALTY,
                };
                insert_hit(
                    &mut raw_entries,
                    k,
                    NewYaleSylHit {
                        base: base.clone(),
                        tone,
                        penalty: pen,
                        is_fuzzy: false,
                        is_jyutping_last: false,
                    },
                );
            }
            // Layer A 1-hop spoken initial mergers rendered across non-Jyutping Layer B1..B5.
            for alt_base in newyale_spoken_initial_targets(base) {
                for (k, tone, rank) in newyale_render_layer_b_non_jyutping(&alt_base) {
                    let pen = if rank <= 2 {
                        NEWYALE_SPOKEN_INITIAL_PENALTY
                    } else {
                        NEWYALE_SPOKEN_INITIAL_PENALTY + NEWYALE_VARIANT_PENALTY
                    };
                    insert_hit(
                        &mut raw_entries,
                        k,
                        NewYaleSylHit {
                            base: base.clone(),
                            tone,
                            penalty: pen,
                            is_fuzzy: true,
                            is_jyutping_last: false,
                        },
                    );
                }
            }
            // Layer A 1-hop spoken coda mergers rendered across primary (rank <= 2) non-Jyutping Layer B1..B5.
            if base != "m" && base != "ng" {
                let (init, fin) = split_jyutping_init_final(base);
                if let Some(alt_fin) = newyale_coda_merger(fin) {
                    let alt_base = format!("{init}{alt_fin}");
                    if is_valid_jyutping_base(&alt_base) {
                        for (k, tone, rank) in newyale_render_layer_b_non_jyutping(&alt_base) {
                            if rank <= 2 && tone == ToneFilter::Any {
                                insert_hit(
                                    &mut raw_entries,
                                    k,
                                    NewYaleSylHit {
                                        base: base.clone(),
                                        tone: ToneFilter::Any,
                                        penalty: NEWYALE_SPOKEN_CODA_PENALTY,
                                        is_fuzzy: true,
                                        is_jyutping_last: false,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }

        // Exact key-equivalence unification (`ngo`, `or`, `ngoh`, `ngor`, `oh`) as non-fuzzy Tier-0.
        const EQUIV_NGO: &[&str] = &["ngo", "or", "ngoh", "ngor", "oh"];
        let mut unified_ngo: Vec<NewYaleSylHit> = Vec::new();
        for &ek in EQUIV_NGO {
            if let Some(hits) = raw_entries.get(ek) {
                for h in hits {
                    if !h.is_jyutping_last {
                        let cand = NewYaleSylHit {
                            base: h.base.clone(),
                            tone: ToneFilter::Any,
                            penalty: h.penalty.max(-0.04),
                            is_fuzzy: false,
                            is_jyutping_last: false,
                        };
                        if let Some(ex) = unified_ngo.iter_mut().find(|u| u.base == cand.base) {
                            if cand.penalty > ex.penalty {
                                *ex = cand;
                            }
                        } else {
                            unified_ngo.push(cand);
                        }
                    }
                }
            }
        }
        for &ek in EQUIV_NGO {
            for h in &unified_ngo {
                insert_hit(&mut raw_entries, ek.to_string(), h.clone());
            }
        }

        // Pass 2: Layer B6 LSHK Jyutping & EduHK academic `j- = /j/` strictly in last-place tier.
        for base in &all_bases {
            for k in newyale_render_layer_b_jyutping_last(base) {
                let already_non_jp = raw_entries.get(&k).map_or(false, |v| {
                    v.iter()
                        .any(|h| !h.is_jyutping_last && h.base == *base && h.tone == ToneFilter::Any)
                });
                if !already_non_jp {
                    insert_hit(
                        &mut raw_entries,
                        k,
                        NewYaleSylHit {
                            base: base.clone(),
                            tone: ToneFilter::Any,
                            penalty: JYUTPING_LAST_SYL_PENALTY,
                            is_fuzzy: false,
                            is_jyutping_last: true,
                        },
                    );
                }
            }
            for alt_base in newyale_spoken_initial_targets(base) {
                for k in newyale_render_layer_b_jyutping_last(&alt_base) {
                    let already_non_jp = raw_entries.get(&k).map_or(false, |v| {
                        v.iter().any(|h| !h.is_jyutping_last && h.base == *base)
                    });
                    if !already_non_jp {
                        insert_hit(
                            &mut raw_entries,
                            k,
                            NewYaleSylHit {
                                base: base.clone(),
                                tone: ToneFilter::Any,
                                penalty: JYUTPING_LAST_SYL_PENALTY + NEWYALE_VARIANT_PENALTY,
                                is_fuzzy: true,
                                is_jyutping_last: true,
                            },
                        );
                    }
                }
            }
        }

        let mut prefixes = HashSet::new();
        let mut non_jyutping_keys = Vec::new();
        let mut jyutping_last_keys = Vec::new();
        for (k, hits) in &mut raw_entries {
            hits.sort_by(|a, b| {
                a.is_jyutping_last
                    .cmp(&b.is_jyutping_last)
                    .then_with(|| a.is_fuzzy.cmp(&b.is_fuzzy))
                    .then_with(|| {
                        b.penalty
                            .partial_cmp(&a.penalty)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.base.cmp(&b.base))
            });
            for end in 1..=k.len() {
                prefixes.insert(k[..end].to_string());
            }
            if hits.iter().any(|h| !h.is_jyutping_last) {
                non_jyutping_keys.push(k.clone());
            } else {
                jyutping_last_keys.push(k.clone());
            }
        }
        non_jyutping_keys.sort();
        jyutping_last_keys.sort();

        NewYaleIndex {
            entries: raw_entries,
            prefixes,
            non_jyutping_keys,
            jyutping_last_keys,
        }
    })
}

fn parse_newyale_hits(raw: &str, allow_tone_digit: bool) -> Vec<NewYaleSylHit> {
    let lower = raw.to_ascii_lowercase();
    let ends_with_digit = lower
        .as_bytes()
        .last()
        .map(|b| b.is_ascii_digit())
        .unwrap_or(false);
    if ends_with_digit && !allow_tone_digit {
        return Vec::new();
    }
    let Some((stem, explicit_tone)) = strip_trailing_tone_digit(&lower, false) else {
        return Vec::new();
    };
    let idx = get_newyale_index();
    let Some(hits) = idx.entries.get(stem) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(hits.len());
    for h in hits {
        let tone = match (h.tone, explicit_tone) {
            (ToneFilter::Any, None) => ToneFilter::Any,
            (ToneFilter::LowRegister, None) => ToneFilter::LowRegister,
            (ToneFilter::Any, Some(t)) => ToneFilter::Exact(t),
            (ToneFilter::LowRegister, Some(t)) => {
                if (4..=6).contains(&t) {
                    ToneFilter::Exact(t)
                } else {
                    continue;
                }
            }
            (ToneFilter::Exact(et), None) => ToneFilter::Exact(et),
            (ToneFilter::Exact(et), Some(t)) => {
                if et == t {
                    ToneFilter::Exact(t)
                } else {
                    continue;
                }
            }
        };
        if !out
            .iter()
            .any(|e: &NewYaleSylHit| e.base == h.base && e.tone == tone)
        {
            out.push(NewYaleSylHit {
                base: h.base.clone(),
                tone,
                penalty: h.penalty,
                is_fuzzy: h.is_fuzzy,
                is_jyutping_last: h.is_jyutping_last,
            });
        }
    }
    out
}

fn is_rare_cjk_plane_non_hkscs(text: &str) -> bool {
    const COMMON_HK_HKSCS: &str =
        "𨋢邨埗鰂鱲𠵱𡃁𥄫𠮶𠺢𡁵𠳖𡄯嘅佢唔咗啲嘢嚟俾嗰喺咁噉乜咩哋呢晒掂呃噃喎囉㗎啫啩咪揀搵睇畀";
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    let cp = ch as u32;
    ((0x3400..=0x4DBF).contains(&cp) || cp > 0xFFFF) && !COMMON_HK_HKSCS.contains(ch)
}

/// Parses a single ASCII romanization token under the active `CantoneseScheme`.
pub fn parse_cantonese_syllable(
    scheme: CantoneseScheme,
    raw: &str,
) -> Vec<ParsedCantoneseSyllable> {
    let lower = raw.to_ascii_lowercase();
    match scheme {
        CantoneseScheme::NewYale => parse_newyale_hits(&lower, true)
            .into_iter()
            .map(|h| ParsedCantoneseSyllable {
                jyutping_base: h.base,
                tone: h.tone,
            })
            .collect(),
        CantoneseScheme::Yale => parse_yale(&lower),
        CantoneseScheme::SidneyLau => parse_sidney_lau(&lower),
        CantoneseScheme::EduHK => parse_eduhk(&lower),
        CantoneseScheme::Jyutping => parse_jyutping(&lower),
    }
}

/// Returns true iff `raw` is a valid prefix of at least one syllable in `scheme`
/// (used to keep mid-syllable typing like `"h"`, `"heun"`, `"gw"` as clean preview tails).
pub fn is_valid_cantonese_prefix(scheme: CantoneseScheme, raw: &str) -> bool {
    if raw.is_empty() || raw.len() > MAX_SYLLABLE_BYTES || !raw.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    if scheme == CantoneseScheme::NewYale {
        return get_newyale_index().prefixes.contains(raw);
    }
    if !parse_cantonese_syllable(scheme, raw).is_empty() {
        return true;
    }
    // Check if appending common continuation letters forms a valid syllable
    // (including `h`+vowel completions for Yale/Sidney Lau `ch...` initials and `z`/`s`/`w`+vowel).
    const CONTINUATIONS: &[&str] = &[
        "a", "aa", "ai", "au", "am", "an", "ang", "ap", "at", "ak", "e", "ei", "eu", "eng", "ek",
        "eung", "euk", "eui", "eun", "eut", "i", "iu", "im", "in", "ing", "ip", "it", "ik", "o",
        "oi", "ou", "on", "ong", "ot", "ok", "oh", "oo", "ooi", "oon", "oot", "oe", "oeng", "oek",
        "oey", "oen", "oet", "eoi", "eon", "eot", "u", "ui", "un", "ung", "ut", "uk", "ue", "uen",
        "uet", "yu", "yun", "yut", "y", "yn", "yt", "g", "h", "n", "m", "p", "t", "k", "ng", "hng",
        "hn", "ht", "hk", "hm", "hp", "ha", "haa", "hai", "hau", "ham", "han", "hang", "hap",
        "hat", "hak", "he", "hei", "heu", "heng", "hek", "heung", "heuk", "heui", "heun", "heut",
        "hi", "him", "hin", "hing", "hip", "hit", "hik", "ho", "hoi", "hou", "hon", "hong", "hot",
        "hok", "hoh", "hoo", "hu", "hung", "huk", "hue", "hyu", "hyun", "hyut", "za", "sa", "wa",
    ];
    for &suf in CONTINUATIONS {
        if raw.len() + suf.len() > MAX_SYLLABLE_BYTES {
            continue;
        }
        let probe = format!("{raw}{suf}");
        if !parse_cantonese_syllable(scheme, &probe).is_empty() {
            return true;
        }
    }
    // Cross-habit fallback prefixes (e.g. `z` in Yale, `ch` in Jyutping) without altering
    // `parse_cantonese_syllable` 4-scheme bijection.
    let parse_cross_habit = |s: &str| -> bool {
        (matches!(
            scheme,
            CantoneseScheme::Jyutping | CantoneseScheme::EduHK | CantoneseScheme::Yale
        ) && !parse_sidney_lau(s).is_empty())
            || (matches!(scheme, CantoneseScheme::Yale | CantoneseScheme::SidneyLau)
                && !parse_jyutping(s).is_empty())
    };
    if parse_cross_habit(raw) {
        return true;
    }
    for &suf in CONTINUATIONS {
        if raw.len() + suf.len() > MAX_SYLLABLE_BYTES {
            continue;
        }
        let probe = format!("{raw}{suf}");
        if parse_cross_habit(&probe) {
            return true;
        }
    }
    false
}

/// Splits a canonical Jyutping base into `(initial, final)`.
pub fn split_jyutping_init_final(base: &str) -> (&str, &str) {
    if base == "m" || base == "ng" {
        return ("", base);
    }
    for &init in JYUTPING_INITIALS {
        if let Some(rest) = base.strip_prefix(init) {
            if !rest.is_empty() && is_valid_jyutping_final(rest) {
                return (init, rest);
            }
        }
    }
    ("", base)
}

/// Expands a canonical Jyutping base with Hong Kong lazy-sound fuzzy mergers:
/// `n/l`, `ng/∅`, `m/ng`, `gw/g`, `kw/k`, `-n/-ng`, `-t/-k`.
/// Exact base always carries penalty `0.0`; fuzzy variants carry negative penalties so exact wins.
pub fn expand_fuzzy_jyutping_bases(base: &str, fuzzy: bool) -> Vec<(String, f32)> {
    let mut out = vec![(base.to_string(), 0.0f32)];
    if !fuzzy {
        return out;
    }
    if base == "m" {
        out.push(("ng".to_string(), FUZZY_NASAL_PENALTY));
        return out;
    }
    if base == "ng" {
        out.push(("m".to_string(), FUZZY_NASAL_PENALTY));
        return out;
    }
    let (init, fin) = split_jyutping_init_final(base);

    let mut init_alts: Vec<&str> = Vec::new();
    match init {
        "n" => init_alts.push("l"),
        "l" => init_alts.push("n"),
        "ng" => init_alts.push(""),
        "" if fin.starts_with('a') || fin.starts_with('o') || fin.starts_with('e') => {
            init_alts.push("ng");
        }
        "gw" if fin.starts_with('o') => init_alts.push("g"),
        "g" if fin.starts_with('o') => init_alts.push("gw"),
        "kw" if fin.starts_with('o') => init_alts.push("k"),
        "k" if fin.starts_with('o') => init_alts.push("kw"),
        _ => {}
    }

    let mut fin_alts: Vec<String> = Vec::new();
    if let Some(stem) = fin.strip_suffix("ng") {
        let cand = format!("{stem}n");
        if is_valid_jyutping_final(&cand) {
            fin_alts.push(cand);
        }
    } else if let Some(stem) = fin.strip_suffix('n') {
        let cand = format!("{stem}ng");
        if is_valid_jyutping_final(&cand) {
            fin_alts.push(cand);
        }
    } else if let Some(stem) = fin.strip_suffix('t') {
        let cand = format!("{stem}k");
        if is_valid_jyutping_final(&cand) {
            fin_alts.push(cand);
        }
    } else if let Some(stem) = fin.strip_suffix('k') {
        let cand = format!("{stem}t");
        if is_valid_jyutping_final(&cand) {
            fin_alts.push(cand);
        }
    }

    let mut push_alt = |cand: String, pen: f32| {
        if is_valid_jyutping_base(&cand) && !out.iter().any(|(b, _)| b == &cand) {
            out.push((cand, pen));
        }
    };

    for &ai in &init_alts {
        push_alt(format!("{ai}{fin}"), FUZZY_SINGLE_PENALTY);
    }
    for af in &fin_alts {
        push_alt(format!("{init}{af}"), FUZZY_SINGLE_PENALTY);
    }
    for &ai in &init_alts {
        for af in &fin_alts {
            push_alt(format!("{ai}{af}"), FUZZY_DOUBLE_PENALTY);
        }
    }
    out.truncate(6);
    out
}

/// Converts a canonical Jyutping syllable (e.g. `"hoeng1"`, `"ngo5"`, `"hai6"`, `"m4"`, `"jyut6"`)
/// into plain ASCII Cantonese Yale with `-h` for low tones 4–6 and optional trailing tone digit
/// (e.g. `"heung1"`, `"ngoh5"`, `"haih6"`, `"mh4"`, `"yuht6"`).
pub fn jyutping_to_yale_ascii(jp_toned: &str) -> String {
    let Some((base, tone_opt)) = split_jyutping_syllable(jp_toned) else {
        return jp_toned.to_string();
    };
    let low_h = tone_opt.map(|t| (4..=6).contains(&t)).unwrap_or(false);
    let tone_suffix = tone_opt.map(|t| (b'0' + t) as char);

    let yale_stem = jyutping_base_to_yale_stem(&base, low_h);
    let mut out = yale_stem;
    if let Some(tc) = tone_suffix {
        out.push(tc);
    }
    out
}

fn jyutping_base_to_yale_stem(base: &str, low_h: bool) -> String {
    if base == "m" || base == "ng" {
        return if low_h {
            format!("{base}h")
        } else {
            base.to_string()
        };
    }
    let (init, fin) = split_jyutping_init_final(base);
    let y_init = match init {
        "z" => "j",
        "c" => "ch",
        "j" => {
            if matches!(fin, "yu" | "yun" | "yut") {
                ""
            } else {
                "y"
            }
        }
        other => other,
    };
    let y_fin = match fin {
        "aa" => "a",
        "oe" => "eu",
        "oeng" => "eung",
        "oek" => "euk",
        "oet" => "eut",
        "eoi" => "eui",
        "eon" => "eun",
        "eot" => "eut",
        other => other,
    };
    if !low_h {
        return format!("{y_init}{y_fin}");
    }
    for coda in ["ng", "m", "n", "p", "t", "k"] {
        if let Some(nuc) = y_fin.strip_suffix(coda) {
            return format!("{y_init}{nuc}h{coda}");
        }
    }
    format!("{y_init}{y_fin}h")
}

/// Applies Yale tone diacritic (macron for 1, acute for 2/5, grave for 4) to the first vowel
/// (or syllabic `m`/`n`) of a Yale stem.
fn apply_yale_diacritic(stem: &str, tone: u8) -> String {
    if !matches!(tone, 1 | 2 | 4 | 5) {
        return stem.to_string();
    }
    if stem == "m" || stem == "mh" {
        let comb = match tone {
            1 => '\u{0304}',
            2 | 5 => '\u{0301}',
            4 => '\u{0300}',
            _ => '\0',
        };
        let mut out = String::with_capacity(stem.len() + 2);
        out.push('m');
        out.push(comb);
        if stem.ends_with('h') {
            out.push('h');
        }
        return out;
    }
    if stem == "ng" || stem == "ngh" {
        let lead = match tone {
            1 => "n\u{0304}",
            2 | 5 => "ń",
            4 => "ǹ",
            _ => "n",
        };
        let mut out = String::with_capacity(stem.len() + 3);
        out.push_str(lead);
        out.push_str(&stem[1..]);
        return out;
    }

    let mut out = String::with_capacity(stem.len() + 2);
    let mut marked = false;
    for ch in stem.chars() {
        if !marked && matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u') {
            let rep = match (ch, tone) {
                ('a', 1) => 'ā',
                ('a', 2 | 5) => 'á',
                ('a', 4) => 'à',
                ('e', 1) => 'ē',
                ('e', 2 | 5) => 'é',
                ('e', 4) => 'è',
                ('i', 1) => 'ī',
                ('i', 2 | 5) => 'í',
                ('i', 4) => 'ì',
                ('o', 1) => 'ō',
                ('o', 2 | 5) => 'ó',
                ('o', 4) => 'ò',
                ('u', 1) => 'ū',
                ('u', 2 | 5) => 'ú',
                ('u', 4) => 'ù',
                _ => ch,
            };
            out.push(rep);
            marked = true;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Converts a canonical Jyutping syllable (e.g. `"hoeng1"`, `"ngo5"`, `"hai6"`, `"m4"`)
/// into textbook Cantonese Yale with tone diacritics + low-register `-h`
/// (e.g. `"hēung"`, `"ngóh"`, `"haih"`, `"m̀h"`).
pub fn jyutping_to_yale_diacritic(jp_toned: &str) -> String {
    let Some((base, tone_opt)) = split_jyutping_syllable(jp_toned) else {
        return jp_toned.to_string();
    };
    let tone = tone_opt.unwrap_or(3);
    let low_h = (4..=6).contains(&tone);
    let stem = jyutping_base_to_yale_stem(&base, low_h);
    apply_yale_diacritic(&stem, tone)
}

/// Looks up space-joined canonical toned Jyutping readings for a single Chinese character from `@CR:<char>`.
pub fn lookup_cantonese_readings<'a>(lexicon: &'a LexiconStore, single_char: &str) -> Vec<&'a str> {
    let key = format!("{CANTONESE_REV_PREFIX}{single_char}");
    let hits = lexicon.find_unigrams(&key);
    let mut out = Vec::new();
    for hit in hits {
        for tok in hit.value.split_whitespace() {
            if !tok.is_empty() && !out.contains(&tok) {
                out.push(tok);
            }
        }
    }
    out
}

/// Formats reverse-lookup readings for `ReverseLookup-Cantonese-Yale` (`"hēung (heung1), ..."`).
pub fn format_reverse_lookup_yale(readings: &[&str]) -> String {
    let mut parts = Vec::new();
    for &r in readings.iter().take(4) {
        let dia = jyutping_to_yale_diacritic(r);
        let asc = jyutping_to_yale_ascii(r);
        let item = format!("{dia} ({asc})");
        if !parts.contains(&item) {
            parts.push(item);
        }
    }
    parts.join(", ")
}

/// Formats reverse-lookup readings for `ReverseLookup-Cantonese-Jyutping` (`"hoeng1, ..."`).
pub fn format_reverse_lookup_jyutping(readings: &[&str]) -> String {
    readings
        .iter()
        .take(5)
        .copied()
        .collect::<Vec<_>>()
        .join(", ")
}

fn lookup_cantonese_phrase_tones(
    lexicon: &LexiconStore,
    phrase: &str,
    bases: &[&str],
) -> Option<String> {
    if bases.len() < 2 || !bases.iter().all(|b| is_valid_jyutping_base(b)) {
        return None;
    }
    let mut cp_key = String::from(CANTONESE_PHRASE_TONES_PREFIX);
    for (i, base) in bases.iter().enumerate() {
        if i > 0 {
            cp_key.push('-');
        }
        cp_key.push_str(base);
    }
    for hit in lexicon.find_unigrams(&cp_key) {
        for tok in hit.value.split(' ') {
            if let Some(tones_part) = tok
                .strip_prefix(phrase)
                .and_then(|r| r.strip_prefix(':'))
            {
                for ts in tones_part.split('/') {
                    let tb = ts.as_bytes();
                    if tb.len() == bases.len() && tb.iter().all(|&b| (b'1'..=b'6').contains(&b)) {
                        let mut out = String::new();
                        for (i, base) in bases.iter().enumerate() {
                            if i > 0 {
                                out.push(' ');
                            }
                            out.push_str(base);
                            out.push(tb[i] as char);
                        }
                        return Some(out);
                    }
                }
            }
        }
    }
    None
}

fn format_cantonese_span_jyutping(
    lexicon: &LexiconStore,
    span_chars: &[char],
    span_text: &str,
    span_bases: &[&str],
) -> Option<String> {
    if span_chars.is_empty() || span_chars.len() != span_bases.len() {
        return None;
    }
    if let Some(cp) = lookup_cantonese_phrase_tones(lexicon, span_text, span_bases) {
        return Some(cp);
    }
    let mut parts: Vec<String> = Vec::with_capacity(span_chars.len());
    let mut utf8_buf = [0u8; 4];
    for (i, &ch) in span_chars.iter().enumerate() {
        let ch_str = ch.encode_utf8(&mut utf8_buf);
        let readings = lookup_cantonese_readings(lexicon, ch_str);
        let expected_base = span_bases[i];
        let matched = if !expected_base.is_empty() {
            readings
                .iter()
                .copied()
                .find(|r| {
                    matches!(
                        split_jyutping_syllable(r),
                        Some((ref r_base, Some(_))) if r_base == expected_base
                    )
                })
                .or_else(|| readings.first().copied())
        } else {
            readings.first().copied()
        };

        if let Some(r) = matched {
            parts.push(r.to_string());
        } else if !expected_base.is_empty() && is_valid_jyutping_base(expected_base) {
            parts.push(expected_base.to_string());
        } else {
            return None;
        }
    }
    Some(parts.join(" "))
}

/// Formats canonical space-joined LSHK Jyutping + tone annotations (e.g. `"hoeng1 gong2"`,
/// `"aa3 baa4"`, `"haang4"`) for a `SmartCantonese` candidate choice when
/// `ShowCantonesePronunciation` is enabled.
///
/// Resolution order (reusing existing `@CT:`, `@CP:`, and `@CR:` lexicon tables with zero
/// KLM recook):
/// 1. Skip punctuation or empty candidates immediately.
/// 2. Single-character explicit-tone `@CT:<toned>` hit (`delete_qstring`): honor the exact
///    user-specified tone (e.g. `hou3` for `好` instead of default `hou2`).
/// 3. Full-candidate compound phrase `@CP:<base0>-<base1>-...` delta table: honors spoken
///    changed tones (`pinjam`, e.g. `阿爸` -> `aa3 baa4`, `阿爸阿媽` -> `aa3 baa4 aa3 maa1`).
/// 4. Multi-segment Tier-1 sentence candidates (`segment_char_lens.len() >= 2`): preserves
///    component phrase boundaries so each segment checks its own `@CP:` override before
///    falling back to `@CR:` (e.g. `阿爸` + `香港` -> `aa3 baa4 hoeng1 gong2`).
/// 5. Per-character `@CR:<ch>` lookup filtered against the slot's canonical Jyutping base
///    (disambiguating homographs such as `行` `haang4` vs `hong4`), falling back to `@CR:[0]`
///    (covering lazy-sound fuzzy input and `NewYale.cin` `@C:@ny:` fallback entries), then to
///    the validated base syllable.
/// 6. Noise floor: if any character resolves to neither a `@CR:` reading nor a valid Jyutping
///    base, returns `String::new()` rather than emitting partial misaligned annotations.
pub fn format_cantonese_candidate_jyutping(
    lexicon: &LexiconStore,
    choice: &CantoneseCandidateChoice,
) -> String {
    if choice.is_punctuation || choice.text.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = choice.text.chars().collect();
    if chars.is_empty() {
        return String::new();
    }

    if chars.len() == 1 {
        if let Some(toned) = choice
            .delete_qstring
            .as_deref()
            .and_then(|q| q.strip_prefix(CANTONESE_TONED_PREFIX))
        {
            if let Some((base, Some(tone))) = split_jyutping_syllable(toned) {
                if is_valid_jyutping_base(&base) {
                    return format!("{base}{tone}");
                }
            }
        }
    }

    let q_bases: Vec<&str> = choice
        .qstring
        .strip_prefix(CANTONESE_KEY_PREFIX)
        .filter(|rest| !rest.is_empty() && !rest.starts_with("@ny:"))
        .map(|rest| rest.split('-').collect())
        .unwrap_or_default();

    let resolved_bases: Vec<&str> = (0..chars.len())
        .map(|i| {
            choice
                .slot_bases
                .get(i)
                .map(|s| s.as_str())
                .filter(|b| !b.is_empty())
                .or_else(|| {
                    if q_bases.len() == chars.len() {
                        q_bases.get(i).copied().filter(|b| !b.is_empty())
                    } else {
                        None
                    }
                })
                .unwrap_or("")
        })
        .collect();

    if let Some(full_cp) = lookup_cantonese_phrase_tones(lexicon, &choice.text, &resolved_bases) {
        return full_cp;
    }

    if choice.segment_char_lens.len() >= 2
        && choice.segment_char_lens.iter().all(|&l| l > 0)
        && choice.segment_char_lens.iter().sum::<usize>() == chars.len()
    {
        let mut seg_parts: Vec<String> = Vec::with_capacity(choice.segment_char_lens.len());
        let mut char_off = 0usize;
        let mut byte_off = 0usize;
        for &seg_len in &choice.segment_char_lens {
            let seg_chars = &chars[char_off..char_off + seg_len];
            let seg_byte_len: usize = seg_chars.iter().map(|c| c.len_utf8()).sum();
            let seg_text = &choice.text[byte_off..byte_off + seg_byte_len];
            let seg_bases = &resolved_bases[char_off..char_off + seg_len];
            let Some(formatted) =
                format_cantonese_span_jyutping(lexicon, seg_chars, seg_text, seg_bases)
            else {
                return String::new();
            };
            seg_parts.push(formatted);
            char_off += seg_len;
            byte_off += seg_byte_len;
        }
        return seg_parts.join(" ");
    }

    format_cantonese_span_jyutping(lexicon, &chars, &choice.text, &resolved_bases)
        .unwrap_or_default()
}

/// Converts a canonical Jyutping syllable (e.g. `"hoeng1"`, `"zan1"`, `"hai6"`, `"jyut6"`)
/// into the requested `CantoneseScheme` spelling, optionally including the trailing tone digit.
pub fn jyutping_toned_to_scheme(
    scheme: CantoneseScheme,
    jp_toned: &str,
    include_tone: bool,
) -> String {
    let Some((base, tone_opt)) = split_jyutping_syllable(jp_toned) else {
        return jp_toned.to_string();
    };
    let stem = match scheme {
        CantoneseScheme::NewYale | CantoneseScheme::Yale => {
            let low_h = include_tone && tone_opt.map(|t| (4..=6).contains(&t)).unwrap_or(false);
            jyutping_base_to_yale_stem(&base, low_h)
        }
        CantoneseScheme::SidneyLau => {
            if base == "m" || base == "ng" {
                base.clone()
            } else {
                let (init, fin) = split_jyutping_init_final(&base);
                let l_init = match init {
                    "z" => "j",
                    "c" => "ch",
                    "j" => "y",
                    other => other,
                };
                let l_fin = match fin {
                    "aa" => "a",
                    "o" => "oh",
                    "u" => "oo",
                    "ui" => "ooi",
                    "un" => "oon",
                    "ut" => "oot",
                    "oe" => "eu",
                    "oeng" => "eung",
                    "oek" => "euk",
                    "oet" => "eut",
                    "eoi" => "ui",
                    "eon" => "un",
                    "eot" => "ut",
                    "yu" => "ue",
                    "yun" => "uen",
                    "yut" => "uet",
                    other => other,
                };
                format!("{l_init}{l_fin}")
            }
        }
        CantoneseScheme::EduHK => {
            if base == "m" || base == "ng" {
                base.clone()
            } else {
                let (init, fin) = split_jyutping_init_final(&base);
                let e_init = match init {
                    "z" => "dz",
                    "c" => "ts",
                    other => other,
                };
                let e_fin = match fin {
                    "yu" => "y",
                    "yun" => "yn",
                    "yut" => "yt",
                    "eoi" => "oey",
                    "eon" => "oen",
                    "eot" => "oet",
                    other => other,
                };
                format!("{e_init}{e_fin}")
            }
        }
        CantoneseScheme::Jyutping => base.clone(),
    };
    if include_tone {
        if let Some(t) = tone_opt {
            return format!("{stem}{t}");
        }
    }
    stem
}

/// Formats reverse-lookup readings in a specific `CantoneseScheme`.
pub fn format_reverse_lookup_for_scheme(scheme: CantoneseScheme, readings: &[&str]) -> String {
    match scheme {
        CantoneseScheme::NewYale | CantoneseScheme::Yale => format_reverse_lookup_yale(readings),
        CantoneseScheme::SidneyLau | CantoneseScheme::EduHK => {
            let mut parts = Vec::new();
            for &r in readings.iter().take(5) {
                let s = jyutping_toned_to_scheme(scheme, r, true);
                if !parts.contains(&s) {
                    parts.push(s);
                }
            }
            parts.join(", ")
        }
        CantoneseScheme::Jyutping => format_reverse_lookup_jyutping(readings),
    }
}

/// Returns `true` iff `q` belongs to any Cantonese lexicon namespace (`@C:`, `@CT:`, `@CR:`, `@CP:`, `@CI:`),
/// plus defensive recognition of retired legacy `@CA:` keys so older user DBs never misparse as Bopomofo.
pub fn is_cantonese_qstring(q: &str) -> bool {
    q.starts_with(CANTONESE_KEY_PREFIX)
        || q.starts_with(CANTONESE_TONED_PREFIX)
        || q.starts_with("@CA:") // Defensive guard so legacy @CA: rows in older user DBs never fall through to Mandarin Bopomofo
        || q.starts_with(CANTONESE_REV_PREFIX)
        || q.starts_with(CANTONESE_PHRASE_TONES_PREFIX)
        || q.starts_with(CANTONESE_ANCHOR_PREFIX)
}

/// Maps a validated toneless LSHK Jyutping syllable to its single-byte canonical Cantonese
/// phonological onset symbol (25-symbol alphabet shared by `cooker.rs` and `cantonese.rs`):
/// - Standard 1-letter consonants: `b p m f d t n l g k h w z c s`
/// - Digraph consonants: `ng -> N`, `gw -> G`, `kw -> K`
/// - Palatal glide: `j` before `yu*` -> `Y` (`jyu`/`jyun`/`jyut`), other `j*` -> `j`
/// - Zero-onset vowel finals: `a e i o u` (plus bare `y*` -> `Y`)
pub fn jyutping_base_to_onset_char(base: &str) -> Option<char> {
    if base == "m" {
        return Some('m');
    }
    if base == "ng" {
        return Some('N');
    }
    let (init, fin) = split_jyutping_init_final(base);
    if fin.is_empty() {
        return None;
    }
    match init {
        "b" => Some('b'),
        "p" => Some('p'),
        "m" => Some('m'),
        "f" => Some('f'),
        "d" => Some('d'),
        "t" => Some('t'),
        "n" => Some('n'),
        "l" => Some('l'),
        "g" => Some('g'),
        "k" => Some('k'),
        "ng" => Some('N'),
        "h" => Some('h'),
        "gw" => Some('G'),
        "kw" => Some('K'),
        "w" => Some('w'),
        "z" => Some('z'),
        "c" => Some('c'),
        "s" => Some('s'),
        "j" => Some(if fin.starts_with("yu") { 'Y' } else { 'j' }),
        "" => match fin.chars().next() {
            Some(c @ ('a' | 'e' | 'i' | 'o' | 'u')) => Some(c),
            Some('y') => Some('Y'),
            _ => None,
        },
        _ => None,
    }
}

/// Encodes a 2..=6 syllable Jyutping base sequence into its canonical `@CI:` onset code.
pub fn jyutping_bases_to_onset_code(bases: &[&str]) -> Option<String> {
    if !(2..=MAX_PHRASE_LEN).contains(&bases.len()) {
        return None;
    }
    let mut code = String::with_capacity(bases.len());
    for &b in bases {
        code.push(jyutping_base_to_onset_char(b)?);
    }
    Some(code)
}

/// Formats an internal Cantonese user/exclusion `qstring` for PhraseBridge UI / MJSR export:
/// - `"@C:m-goi-saai"` -> `"粵:m,goi,saai"`
/// - `"@C:@ny:chinwa"` -> `"粵耶:chinwa"`
/// - `"@CT:jat6"` -> `"粵調:jat6"`
pub fn cantonese_qstring_to_user_reading(q: &str) -> Option<String> {
    if let Some(ny_key) = q.strip_prefix("@C:@ny:") {
        if ny_key.is_empty() {
            return None;
        }
        return Some(format!("粵耶:{ny_key}"));
    }
    if let Some(rest) = q.strip_prefix(CANTONESE_KEY_PREFIX) {
        if rest.is_empty() {
            return None;
        }
        return Some(format!("粵:{}", rest.replace('-', ",")));
    }
    if let Some(rest) = q.strip_prefix(CANTONESE_TONED_PREFIX) {
        if rest.is_empty() {
            return None;
        }
        return Some(format!("粵調:{rest}"));
    }
    None
}

/// Parses a user-entered Cantonese reading (e.g., `"粵:m,goi,saai"`, `"粵耶:chinwa"`,
/// `"粵調:jat6"`, `"heung,gong"`, `"ngoh haih"`, `"yale:leuhng,go"`, `"hoeng1-gong2"`) into its
/// canonical `"@C:..."`, `"@C:@ny:..."`, or `"@CT:..."` key.
pub fn parse_user_cantonese_qstring(
    reading: &str,
    expected_syllables: usize,
    enforce_count: bool,
) -> Option<String> {
    let trimmed = reading.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed
        .strip_prefix("粵耶:")
        .or_else(|| trimmed.strip_prefix("粵耶："))
        .or_else(|| trimmed.strip_prefix("粵:@ny:"))
        .or_else(|| trimmed.strip_prefix("粵：@ny:"))
    {
        let key = rest.trim().to_ascii_lowercase();
        if (1..=12).contains(&key.len())
            && key.bytes().all(|b| b.is_ascii_lowercase())
            && (!enforce_count || expected_syllables == 1)
        {
            return Some(format!("{CANTONESE_KEY_PREFIX}@ny:{key}"));
        }
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("粵調:")
        .or_else(|| trimmed.strip_prefix("粵調："))
    {
        if enforce_count && expected_syllables != 1 {
            return None;
        }
        let (base, tone) = split_jyutping_syllable(rest)?;
        let t = tone?;
        return Some(format!("{CANTONESE_TONED_PREFIX}{base}{t}"));
    }

    let (forced_scheme, body) = if let Some(rest) = trimmed
        .strip_prefix("粵:")
        .or_else(|| trimmed.strip_prefix("粵："))
    {
        // Canonical internal export format (`"粵:zan,hai"`) always round-trips as Jyutping keys.
        (Some(CantoneseScheme::Jyutping), rest.trim())
    } else if let Some((pfx, rest)) = trimmed.split_once(':') {
        let lp = pfx.trim().to_ascii_lowercase();
        match lp.as_str() {
            "newyale" | "new-yale" => (Some(CantoneseScheme::NewYale), rest.trim()),
            "yale" => (Some(CantoneseScheme::Yale), rest.trim()),
            "lau" | "sidneylau" => (Some(CantoneseScheme::SidneyLau), rest.trim()),
            "eduhk" | "ile" => (Some(CantoneseScheme::EduHK), rest.trim()),
            "jp" | "jyutping" => (Some(CantoneseScheme::Jyutping), rest.trim()),
            "yue" | "c" | "cantonese" => (None, rest.trim()),
            _ => return None,
        }
    } else {
        // Must contain ASCII letters to be parsed as Cantonese romanization (never hijack Bopomofo).
        if !trimmed.bytes().any(|b| b.is_ascii_alphabetic()) {
            return None;
        }
        (None, trimmed)
    };

    if body.is_empty() {
        return None;
    }
    let raw_tokens: Vec<&str> = body
        .split(|c: char| c == ',' || c == '-' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .collect();
    if raw_tokens.is_empty() {
        return None;
    }
    if enforce_count && raw_tokens.len() != expected_syllables {
        return None;
    }

    let mut bases = Vec::with_capacity(raw_tokens.len());
    for tok in raw_tokens {
        let parsed = if let Some(sc) = forced_scheme {
            parse_cantonese_syllable(sc, tok)
        } else {
            // Unprefixed user input enforces Jyutping-last priority:
            // NewYale (non-Jyutping Tier-0 before Tier-1) -> Yale -> Sidney Lau -> EduHK -> Jyutping.
            let mut p = parse_cantonese_syllable(CantoneseScheme::NewYale, tok);
            if p.is_empty() {
                p = parse_cantonese_syllable(CantoneseScheme::Yale, tok);
            }
            if p.is_empty() {
                p = parse_cantonese_syllable(CantoneseScheme::SidneyLau, tok);
            }
            if p.is_empty() {
                p = parse_cantonese_syllable(CantoneseScheme::EduHK, tok);
            }
            if p.is_empty() {
                p = parse_cantonese_syllable(CantoneseScheme::Jyutping, tok);
            }
            p
        };
        let first = parsed.into_iter().next()?;
        bases.push(first.jyutping_base);
    }

    if bases.is_empty() {
        None
    } else {
        Some(format!("{CANTONESE_KEY_PREFIX}{}", bases.join("-")))
    }
}

/// Checks whether a single Chinese character `ch` has a Cantonese reading matching `(base, tone_filter)`.
fn char_matches_cantonese_tone(
    lexicon: &LexiconStore,
    ch: char,
    expected_base: &str,
    filter: ToneFilter,
) -> bool {
    if filter == ToneFilter::Any {
        return true;
    }
    let mut buf = [0u8; 4];
    let ch_str = ch.encode_utf8(&mut buf);
    let readings = lookup_cantonese_readings(lexicon, ch_str);
    if readings.is_empty() {
        // Unknown character (e.g., user-defined rare CJK) — don't falsely drop user phrases.
        return true;
    }
    for r in readings {
        if let Some((r_base, Some(r_tone))) = split_jyutping_syllable(r) {
            if r_base == expected_base && filter.matches_tone(r_tone) {
                return true;
            }
        }
    }
    false
}

/// Checks whether all characters of `phrase` satisfy non-`Any` tone filters in `specs`.
/// When `use_phrase_tone_table` is true and `specs.len() >= 2`, consults the exact-equivalence
/// `@CP:<bases>` phrase-tone delta table first so compound changed-tone (`pinjam`, e.g. `阿爸` `aa3 baa4`)
/// and polyphonic-character phrases match their dictionary tone sequences exactly.
fn phrase_matches_tone_filters(
    lexicon: &LexiconStore,
    phrase: &str,
    specs: &[(&str, ToneFilter)],
    use_phrase_tone_table: bool,
) -> bool {
    if specs.iter().all(|(_, f)| *f == ToneFilter::Any) {
        return true;
    }
    let chars: Vec<char> = phrase.chars().collect();
    if chars.len() != specs.len() {
        return false;
    }
    if use_phrase_tone_table && specs.len() >= 2 {
        let mut cp_key = String::from(CANTONESE_PHRASE_TONES_PREFIX);
        for (i, &(base, _)) in specs.iter().enumerate() {
            if i > 0 {
                cp_key.push('-');
            }
            cp_key.push_str(base);
        }
        for hit in lexicon.find_unigrams(&cp_key) {
            for tok in hit.value.split(' ') {
                if let Some(tones_part) = tok.strip_prefix(phrase).and_then(|r| r.strip_prefix(':')) {
                    return tones_part.split('/').any(|ts| {
                        let tb = ts.as_bytes();
                        tb.len() == specs.len()
                            && tb.iter().zip(specs.iter()).all(|(&b, &(_, filter))| {
                                (b'1'..=b'6').contains(&b) && filter.matches_tone(b - b'0')
                            })
                    });
                }
            }
        }
    }
    for (i, &ch) in chars.iter().enumerate() {
        let (base, filter) = specs[i];
        if filter != ToneFilter::Any && !char_matches_cantonese_tone(lexicon, ch, base, filter) {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Continuous Multi-Syllable Cantonese Composer (Character-Offset DAG + Viterbi)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum CantoneseEntry {
    Phonetic(String),
    Literal {
        qstring: String,
        text: String,
        raw_text: String,
        is_punctuation: bool,
    },
}

#[derive(Debug, Clone)]
struct CantonesePin {
    entry_idx: usize,
    raw_start: usize,
    raw_end: usize,
    text: String,
    qstring: String,
    slot_bases: Vec<String>,
    slot_raw_spans: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub struct DecodedCantoneseSegment {
    pub entry_idx: usize,
    pub raw_start: usize,
    pub raw_end: usize,
    pub start_slot: usize,
    pub end_slot: usize,
    pub qstring: String,
    pub text: String,
    pub backoff: f32,
    pub is_incomplete: bool,
    pub is_literal: bool,
    pub is_punctuation: bool,
    /// Per-slot canonical Jyutping bases (parallel to `start_slot..end_slot` when known).
    pub slot_bases: Vec<String>,
    /// Per-slot raw byte spans `(raw_start, raw_end)` within `entries[entry_idx]`.
    pub slot_raw_spans: Vec<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub struct CantoneseCandidateChoice {
    pub text: String,
    pub entry_idx: usize,
    pub raw_start: usize,
    pub raw_end: usize,
    pub start_slot: usize,
    pub span_len: usize,
    pub qstring: String,
    /// Optional exact source storage key (e.g. `"@CT:jat6"`) when distinct from base decoding `qstring`.
    pub delete_qstring: Option<String>,
    pub is_punctuation: bool,
    pub score: f32,
    pub slot_bases: Vec<String>,
    pub slot_raw_spans: Vec<(usize, usize)>,
    /// Component segment character lengths when Tier 1 concatenates `>= 2` decoded segments
    /// (preserves component `@CP:` changed-tone phrase boundaries when formatting annotations).
    pub segment_char_lens: Vec<usize>,
}

#[derive(Debug, Clone)]
struct SylEdge {
    start: usize,
    end: usize,
    base: String,
    tone: ToneFilter,
    fuzzy_penalty: f32,
    /// `true` only when produced by `expand_fuzzy_jyutping_bases` lazy-sound mutation
    /// (or `NewYaleIndex` Layer A spoken expansion);
    /// `false` for exact scheme parses and colloquial/cross-habit romanization fallbacks.
    is_fuzzy: bool,
    /// `true` when this syllable edge belongs to the lowest-priority LSHK Jyutping / academic `j-`
    /// tier (`NewYale` Layer B6 or `Yale`/`SidneyLau` cross-habit Jyutping fallback).
    is_jyutping_last: bool,
}

#[derive(Debug, Clone)]
struct AnchorPhraseHit {
    text: String,
    qstring: String,
    slot_bases: Vec<String>,
    slot_raw_spans: Vec<(usize, usize)>,
    score: f32,
    is_jp_last: bool,
    is_user_unigram: bool,
    use_count: i64,
    last_seq: i64,
}

#[derive(Debug, Clone)]
pub struct SmartCantoneseComposer {
    pub scheme: CantoneseScheme,
    pub fuzzy_lazy_sounds: bool,
    pub enable_phonological_abbreviations: bool,
    pub enable_mixed_phonological_abbreviations: bool,
    pub max_buffer_len: usize,
    pub cursor_at_end_of_target_block: bool,
    pub use_dynamic_frequency: bool,
    pub allow_numeric_tone_input: bool,
    entries: Vec<CantoneseEntry>,
    pins: Vec<CantonesePin>,
    /// Forced breaks stored as `(entry_idx, raw_byte_offset)` inside `Phonetic` entries.
    forced_breaks: HashSet<(usize, usize)>,
    segments: Vec<DecodedCantoneseSegment>,
    total_slots: usize,
    cursor: usize,
    mark_anchor: Option<usize>,
}

impl Default for SmartCantoneseComposer {
    fn default() -> Self {
        Self::new(CantoneseScheme::NewYale, true, 15, false)
    }
}

impl SmartCantoneseComposer {
    pub fn new(
        scheme: CantoneseScheme,
        fuzzy_lazy_sounds: bool,
        max_buffer_len: usize,
        cursor_at_end_of_target_block: bool,
    ) -> Self {
        Self {
            scheme,
            fuzzy_lazy_sounds,
            enable_phonological_abbreviations: true,
            enable_mixed_phonological_abbreviations: true,
            max_buffer_len: max_buffer_len.clamp(4, 40),
            cursor_at_end_of_target_block,
            use_dynamic_frequency: true,
            allow_numeric_tone_input: false,
            entries: Vec::new(),
            pins: Vec::new(),
            forced_breaks: HashSet::new(),
            segments: Vec::new(),
            total_slots: 0,
            cursor: 0,
            mark_anchor: None,
        }
    }

    pub fn set_config(
        &mut self,
        scheme: CantoneseScheme,
        fuzzy_lazy_sounds: bool,
        max_buffer_len: usize,
        cursor_at_end_of_target_block: bool,
    ) {
        self.scheme = scheme;
        self.fuzzy_lazy_sounds = fuzzy_lazy_sounds;
        self.max_buffer_len = max_buffer_len.clamp(4, 40);
        self.cursor_at_end_of_target_block = cursor_at_end_of_target_block;
    }

    pub fn set_phonological_abbreviations(&mut self, enable: bool) {
        self.enable_phonological_abbreviations = enable;
    }

    pub fn set_mixed_phonological_abbreviations(&mut self, enable: bool) {
        self.enable_mixed_phonological_abbreviations = enable;
    }

    pub fn set_frequency_and_tone_options(
        &mut self,
        use_dynamic_frequency: bool,
        allow_numeric_tone_input: bool,
    ) {
        self.use_dynamic_frequency = use_dynamic_frequency;
        self.allow_numeric_tone_input = allow_numeric_tone_input;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.pins.clear();
        self.forced_breaks.clear();
        self.segments.clear();
        self.total_slots = 0;
        self.cursor = 0;
        self.mark_anchor = None;
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.total_slots
    }

    pub fn cursor_slot(&self) -> usize {
        self.cursor
    }

    pub fn is_marking(&self) -> bool {
        self.mark_anchor.is_some()
    }

    pub fn cancel_mark(&mut self) {
        self.mark_anchor = None;
    }

    pub fn segments(&self) -> &[DecodedCantoneseSegment] {
        &self.segments
    }

    pub fn has_incomplete_tail(&self) -> bool {
        self.segments.iter().any(|s| s.is_incomplete)
    }

    pub fn full_text(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            out.push_str(&seg.text);
        }
        out
    }

    /// Returns the raw ASCII text typed across all composing entries (for `Shift + Enter` raw commit).
    pub fn raw_ascii_text(&self) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            match entry {
                CantoneseEntry::Phonetic(run) => out.push_str(run),
                CantoneseEntry::Literal { raw_text, .. } => out.push_str(raw_text),
            }
        }
        out
    }

    /// Returns Shift-toggle rescue text:
    /// - When no explicit candidate pins exist (`self.pins.is_empty()`), emits pure `raw_ascii_text()`
    ///   (e.g. `"github"`, `"foo.bar"`, `"heungHk"`, `"xi'an"`).
    /// - When explicit candidate pins exist, preserves pinned Chinese segments (passed through
    ///   `filter_fn` for TC2SC) and punctuation immediately following a pin (e.g. `"我，github.com"`),
    ///   while emitting raw typed ASCII for every unpinned phonetic span and literal (`"我github.com"`).
    pub fn shift_toggle_raw_text<F>(&self, mut filter_fn: F) -> String
    where
        F: FnMut(&str) -> String,
    {
        if self.is_empty() {
            return String::new();
        }
        if self.pins.is_empty() {
            return self.raw_ascii_text();
        }
        let mut out = String::new();
        let mut last_emitted_explicit_pin = false;
        for (eidx, entry) in self.entries.iter().enumerate() {
            match entry {
                CantoneseEntry::Phonetic(run) => {
                    let mut entry_pins: Vec<&CantonesePin> =
                        self.pins.iter().filter(|p| p.entry_idx == eidx).collect();
                    entry_pins.sort_by_key(|p| p.raw_start);
                    let mut pos = 0usize;
                    for p in entry_pins {
                        let ps = p.raw_start.min(run.len());
                        let pe = p.raw_end.min(run.len());
                        if pe <= ps || ps < pos {
                            continue;
                        }
                        if pos < ps {
                            out.push_str(&run[pos..ps]);
                        }
                        out.push_str(&filter_fn(&p.text));
                        pos = pe;
                        last_emitted_explicit_pin = true;
                    }
                    if pos < run.len() {
                        let tail = &run[pos..run.len()];
                        out.push_str(tail);
                        if tail.bytes().any(|b| b != b'\'') {
                            last_emitted_explicit_pin = false;
                        }
                    }
                }
                CantoneseEntry::Literal {
                    text,
                    raw_text,
                    is_punctuation,
                    ..
                } => {
                    if *is_punctuation && last_emitted_explicit_pin {
                        out.push_str(&filter_fn(text));
                    } else {
                        out.push_str(raw_text);
                        last_emitted_explicit_pin = false;
                    }
                }
            }
        }
        out
    }

    /// Returns `true` when `self.cursor` sits at the exact progressive-selection frontier
    /// immediately after a contiguous pinned/literal prefix (ending on a real pinned non-literal
    /// segment, with no straddling segment and no pinned non-literal segment at/after `cursor`).
    pub fn is_at_progressive_pin_frontier(&self) -> bool {
        self.cursor > 0
            && self.cursor < self.total_slots
            && self
                .segments
                .iter()
                .any(|s| s.end_slot == self.cursor && !s.is_literal && self.is_segment_pinned(s))
            && self
                .segments
                .iter()
                .filter(|s| s.start_slot < self.cursor)
                .all(|s| s.end_slot <= self.cursor && (s.is_literal || self.is_segment_pinned(s)))
            && self
                .segments
                .iter()
                .filter(|s| s.start_slot >= self.cursor)
                .all(|s| s.is_literal || !self.is_segment_pinned(s))
    }

    /// Formats a Google Cantonese Input / Rime Weasel-style segmented romanization preedit
    /// header (pinned Chinese segments + space-segmented raw romanization for unpinned slots,
    /// preserving explicit apostrophes and marking an interior cursor with `|`).
    pub fn formatted_preedit(&self) -> String {
        if self.is_empty() || self.segments.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        let show_cursor = self.is_cursor_before_end() && !self.is_at_progressive_pin_frontier();
        let mut cursor_inserted = false;
        let mut prev_was_ascii = false;
        let mut prev_was_pinned_cjk = false;
        let mut prev_entry_raw_end: Option<(usize, usize)> = None;

        let push_cursor_if = |slot: usize,
                              out: &mut String,
                              inserted: &mut bool,
                              prev_ascii: &mut bool,
                              prev_cjk: &mut bool| {
            if show_cursor && !*inserted && slot == self.cursor {
                if (*prev_ascii || *prev_cjk) && !out.ends_with(' ') && !out.ends_with('\'') {
                    out.push(' ');
                }
                out.push('|');
                *inserted = true;
                *prev_ascii = false;
                *prev_cjk = false;
            }
        };

        for seg in &self.segments {
            push_cursor_if(
                seg.start_slot,
                &mut out,
                &mut cursor_inserted,
                &mut prev_was_ascii,
                &mut prev_was_pinned_cjk,
            );
            if seg.is_literal {
                out.push_str(&seg.text);
                prev_was_ascii = false;
                prev_was_pinned_cjk = false;
                prev_entry_raw_end = None;
                continue;
            }
            if self.is_segment_pinned(seg) {
                if prev_was_ascii && !out.ends_with(' ') && !out.ends_with('|') {
                    out.push(' ');
                }
                out.push_str(&seg.text);
                prev_was_ascii = false;
                prev_was_pinned_cjk = true;
                prev_entry_raw_end = Some((seg.entry_idx, seg.raw_end));
                continue;
            }
            let Some(CantoneseEntry::Phonetic(run)) = self.entries.get(seg.entry_idx) else {
                out.push_str(&seg.text);
                prev_was_ascii = false;
                prev_was_pinned_cjk = false;
                prev_entry_raw_end = None;
                continue;
            };
            let use_whole_slice = seg.is_incomplete || seg.slot_raw_spans.is_empty();
            if use_whole_slice {
                let rs = seg.raw_start.min(run.len());
                let re = seg.raw_end.min(run.len());
                if re > rs {
                    let has_apos = prev_entry_raw_end
                        .filter(|&(pe, pre)| pe == seg.entry_idx && pre < rs)
                        .map(|(_, pre)| run[pre..rs].contains('\''))
                        .unwrap_or(false);
                    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('|') {
                        if has_apos {
                            out.push('\'');
                        } else if prev_was_ascii || prev_was_pinned_cjk {
                            out.push(' ');
                        }
                    }
                    out.push_str(&run[rs..re]);
                    prev_was_ascii = true;
                    prev_was_pinned_cjk = false;
                    prev_entry_raw_end = Some((seg.entry_idx, re));
                }
            } else {
                for (si, &(rs_raw, re_raw)) in seg.slot_raw_spans.iter().enumerate() {
                    if si > 0 {
                        push_cursor_if(
                            seg.start_slot + si,
                            &mut out,
                            &mut cursor_inserted,
                            &mut prev_was_ascii,
                            &mut prev_was_pinned_cjk,
                        );
                    }
                    let rs = rs_raw.min(run.len());
                    let re = re_raw.min(run.len());
                    if re <= rs {
                        continue;
                    }
                    let has_apos = prev_entry_raw_end
                        .filter(|&(pe, pre)| pe == seg.entry_idx && pre < rs)
                        .map(|(_, pre)| run[pre..rs].contains('\''))
                        .unwrap_or(false);
                    if !out.is_empty() && !out.ends_with(' ') && !out.ends_with('|') {
                        if has_apos {
                            out.push('\'');
                        } else if prev_was_ascii || prev_was_pinned_cjk {
                            out.push(' ');
                        }
                    }
                    out.push_str(&run[rs..re]);
                    prev_was_ascii = true;
                    prev_was_pinned_cjk = false;
                    prev_entry_raw_end = Some((seg.entry_idx, re));
                }
            }
        }
        out
    }

    /// Returns `true` when the user moved the cursor left inside the composing buffer (`cursor < total_slots`).
    pub fn is_cursor_before_end(&self) -> bool {
        self.total_slots > 0 && self.cursor < self.total_slots
    }

    /// Returns `true` if `seg` is a literal or completely covered by an explicit candidate pin.
    fn is_segment_pinned(&self, seg: &DecodedCantoneseSegment) -> bool {
        if seg.is_literal {
            return true;
        }
        self.pins.iter().any(|p| {
            p.entry_idx == seg.entry_idx && p.raw_start <= seg.raw_start && p.raw_end >= seg.raw_end
        })
    }

    /// Returns the first slot index of the active trailing phonetic clause (after the last literal
    /// segment if phonetic segments follow it; otherwise `0`).
    fn active_clause_start_slot(&self) -> usize {
        if let Some(last_lit) = self.segments.iter().rev().find(|s| s.is_literal) {
            if self
                .segments
                .iter()
                .any(|s| !s.is_literal && s.start_slot >= last_lit.end_slot)
            {
                return last_lit.end_slot;
            }
        }
        0
    }

    /// Returns the first unpinned phonetic slot in the active clause for progressive left-to-right selection.
    pub fn first_unpinned_slot(&self) -> Option<usize> {
        let clause_start = self.active_clause_start_slot();
        self.segments
            .iter()
            .find(|s| s.start_slot >= clause_start && !s.is_literal && !self.is_segment_pinned(s))
            .map(|s| s.start_slot)
    }

    /// Returns the last unpinned phonetic slot in the active clause for end-of-block selection mode.
    pub fn last_unpinned_slot(&self) -> Option<usize> {
        let clause_start = self.active_clause_start_slot();
        self.segments
            .iter()
            .rev()
            .find(|s| s.start_slot >= clause_start && !s.is_literal && !self.is_segment_pinned(s))
            .map(|s| s.end_slot.saturating_sub(1))
    }

    /// Returns `true` when every non-apostrophe byte in phonetic entries belonging to the active
    /// clause (`start_slot >= active_clause_start_slot()`) is covered by a pin.
    pub fn is_active_clause_all_pinned(&self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let clause_start = self.active_clause_start_slot();
        let mut active_entry_indices: Vec<usize> = self
            .segments
            .iter()
            .filter(|s| s.start_slot >= clause_start && !s.is_literal)
            .map(|s| s.entry_idx)
            .collect();
        active_entry_indices.sort_unstable();
        active_entry_indices.dedup();
        if active_entry_indices.is_empty() {
            return false;
        }
        for eidx in active_entry_indices {
            if let Some(CantoneseEntry::Phonetic(run)) = self.entries.get(eidx) {
                for (b, &ch) in run.as_bytes().iter().enumerate() {
                    if ch == b'\'' {
                        continue;
                    }
                    let covered = self
                        .pins
                        .iter()
                        .any(|p| p.entry_idx == eidx && p.raw_start <= b && b < p.raw_end);
                    if !covered {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Returns `true` when every non-apostrophe byte across all phonetic entries is covered by a pin.
    pub fn is_all_phonetic_pinned(&self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        for (eidx, entry) in self.entries.iter().enumerate() {
            if let CantoneseEntry::Phonetic(run) = entry {
                for (b, &ch) in run.as_bytes().iter().enumerate() {
                    if ch == b'\'' {
                        continue;
                    }
                    let covered = self
                        .pins
                        .iter()
                        .any(|p| p.entry_idx == eidx && p.raw_start <= b && b < p.raw_end);
                    if !covered {
                        return false;
                    }
                }
            }
        }
        true
    }

    fn candidate_freq_stats(
        &self,
        user_cache: &UserLearningCache,
        qstring: &str,
        text: &str,
    ) -> (i64, i64) {
        if !self.use_dynamic_frequency || qstring.is_empty() {
            return (0, 0);
        }
        user_cache
            .candidate_freqs
            .get(qstring)
            .and_then(|m| m.get(text))
            .copied()
            .unwrap_or((0, 0))
    }

    fn top_user_freq_candidate<'a>(
        &self,
        user_cache: &'a UserLearningCache,
        qstring: &str,
    ) -> Option<&'a str> {
        if !self.use_dynamic_frequency || qstring.is_empty() {
            return None;
        }
        user_cache.candidate_freqs.get(qstring).and_then(|m| {
            m.iter()
                .max_by(|(ca, &(cnt_a, seq_a)), (cb, &(cnt_b, seq_b))| {
                    cnt_a
                        .cmp(&cnt_b)
                        .then_with(|| seq_a.cmp(&seq_b))
                        .then_with(|| cb.cmp(ca))
                })
                .map(|(k, _)| k.as_str())
        })
    }

    /// Returns whether the immediately preceding keystroke is a lowercase letter
    /// (used to decide if `1..=6` / `7..=9` acts as a tone digit when `allow_numeric_tone_input` is enabled).
    pub fn can_accept_tone_digit(&self, digit: char) -> bool {
        if !self.allow_numeric_tone_input {
            return false;
        }
        let valid_digit = match self.scheme {
            CantoneseScheme::SidneyLau | CantoneseScheme::EduHK => ('1'..='9').contains(&digit),
            CantoneseScheme::NewYale | CantoneseScheme::Yale | CantoneseScheme::Jyutping => {
                ('1'..='6').contains(&digit)
            }
        };
        if !valid_digit || self.entries.is_empty() {
            return false;
        }
        if self.cursor == self.total_slots {
            if let Some(CantoneseEntry::Phonetic(run)) = self.entries.last() {
                return run
                    .bytes()
                    .last()
                    .map(|b| b.is_ascii_lowercase())
                    .unwrap_or(false);
            }
            return false;
        }
        if let Some((eidx, byte_pos)) = self.cursor_phonetic_insert_point() {
            if let Some(CantoneseEntry::Phonetic(run)) = self.entries.get(eidx) {
                if byte_pos > 0 && byte_pos <= run.len() {
                    return run.as_bytes()[byte_pos - 1].is_ascii_lowercase();
                }
            }
        }
        false
    }

    /// Inserts an ASCII phonetic character (`a..=z`, `'`, or tone digit) at the current cursor.
    /// Returns any leftmost text auto-committed due to buffer overflow.
    pub fn insert_key_char(
        &mut self,
        ch: char,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> String {
        self.mark_anchor = None;
        let lc = ch.to_ascii_lowercase();

        if self.cursor >= self.total_slots {
            match self.entries.last_mut() {
                Some(CantoneseEntry::Phonetic(run)) => {
                    run.push(lc);
                }
                _ => {
                    self.entries.push(CantoneseEntry::Phonetic(lc.to_string()));
                }
            }
            self.redecode(lexicon, user_cache);
            self.cursor = self.total_slots;
        } else if let Some((eidx, byte_pos)) = self.cursor_phonetic_insert_point() {
            if let Some(CantoneseEntry::Phonetic(run)) = self.entries.get_mut(eidx) {
                let bp = byte_pos.min(run.len());
                run.insert(bp, lc);
                self.shift_pins_and_breaks_in_entry_insert(eidx, bp, 1);
                let target_byte = bp + 1;
                self.redecode(lexicon, user_cache);
                self.cursor = self.slot_at_entry_byte(eidx, target_byte);
            }
        } else {
            // Insert a new Phonetic entry before the entry containing `cursor`.
            let insert_eidx = self.entry_index_at_slot(self.cursor).unwrap_or(self.entries.len());
            self.entries
                .insert(insert_eidx, CantoneseEntry::Phonetic(lc.to_string()));
            self.shift_entry_indices_insert(insert_eidx);
            self.redecode(lexicon, user_cache);
            self.cursor = self.slot_at_entry_byte(insert_eidx, 1);
        }

        self.enforce_overflow(lexicon, user_cache)
    }

    /// Inserts a punctuation or ASCII literal passthrough slot at the current cursor.
    pub fn insert_literal_slot(
        &mut self,
        qstring: String,
        text: String,
        raw_text: String,
        is_punctuation: bool,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> String {
        self.mark_anchor = None;
        if self.cursor >= self.total_slots {
            self.entries.push(CantoneseEntry::Literal {
                qstring,
                text,
                raw_text,
                is_punctuation,
            });
            self.redecode(lexicon, user_cache);
            self.cursor = self.total_slots;
        } else {
            let insert_eidx = self.split_entry_at_cursor_for_literal();
            self.entries.insert(
                insert_eidx,
                CantoneseEntry::Literal {
                    qstring,
                    text,
                    raw_text,
                    is_punctuation,
                },
            );
            self.shift_entry_indices_insert(insert_eidx);
            let old_cursor = self.cursor;
            self.redecode(lexicon, user_cache);
            self.cursor = (old_cursor + 1).min(self.total_slots);
        }
        self.enforce_overflow(lexicon, user_cache)
    }

    pub fn can_backspace(&self) -> bool {
        if self.cursor == 0 || self.entries.is_empty() {
            return false;
        }
        if self.cursor >= self.total_slots {
            return match self.entries.last() {
                Some(CantoneseEntry::Phonetic(run)) => !run.is_empty(),
                Some(CantoneseEntry::Literal { .. }) => true,
                None => false,
            };
        }
        self.locate_slot(self.cursor - 1).is_some()
    }

    pub fn can_delete_forward(&self) -> bool {
        if self.cursor >= self.total_slots || self.entries.is_empty() {
            return false;
        }
        self.locate_slot(self.cursor).is_some()
    }

    pub fn backspace(&mut self, lexicon: &LexiconStore, user_cache: &UserLearningCache) -> bool {
        self.mark_anchor = None;
        if self.cursor == 0 || self.entries.is_empty() {
            return false;
        }
        if self.cursor >= self.total_slots {
            let last_idx = self.entries.len() - 1;
            match &mut self.entries[last_idx] {
                CantoneseEntry::Phonetic(run) => {
                    if run.pop().is_some() {
                        let new_len = run.len();
                        self.pins.retain(|p| !(p.entry_idx == last_idx && p.raw_end > new_len));
                        self.forced_breaks
                            .retain(|&(ei, b)| !(ei == last_idx && b >= new_len));
                        if run.is_empty() {
                            self.entries.pop();
                            self.shift_entry_indices_remove(last_idx);
                        }
                        self.redecode(lexicon, user_cache);
                        self.cursor = self.total_slots;
                        return true;
                    }
                }
                CantoneseEntry::Literal { .. } => {
                    self.entries.pop();
                    self.shift_entry_indices_remove(last_idx);
                    self.redecode(lexicon, user_cache);
                    self.cursor = self.total_slots;
                    return true;
                }
            }
            return false;
        }

        // Mid-buffer backspace deletes the slot immediately before `cursor`.
        let target_slot = self.cursor - 1;
        self.delete_slot_at(target_slot, lexicon, user_cache)
    }

    pub fn delete_forward(
        &mut self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        self.mark_anchor = None;
        if self.cursor >= self.total_slots || self.entries.is_empty() {
            return false;
        }
        self.delete_slot_at(self.cursor, lexicon, user_cache)
    }

    fn delete_slot_at(
        &mut self,
        slot_idx: usize,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        let Some((eidx, rs, re, is_lit)) = self.locate_slot(slot_idx) else {
            return false;
        };
        if is_lit {
            self.entries.remove(eidx);
            self.shift_entry_indices_remove(eidx);
            self.redecode(lexicon, user_cache);
            self.cursor = slot_idx.min(self.total_slots);
            return true;
        }
        let mut empty_after = false;
        let mut deleted_range: Option<(usize, usize)> = None;
        if let Some(CantoneseEntry::Phonetic(run)) = self.entries.get_mut(eidx) {
            let s = rs.min(run.len());
            let e = re.min(run.len());
            if e > s {
                run.replace_range(s..e, "");
                deleted_range = Some((s, e));
            }
            empty_after = run.is_empty();
        }
        if let Some((s, e)) = deleted_range {
            self.shift_pins_and_breaks_in_entry_delete(eidx, s, e);
        }
        if empty_after {
            self.entries.remove(eidx);
            self.shift_entry_indices_remove(eidx);
            self.redecode(lexicon, user_cache);
            self.cursor = slot_idx.min(self.total_slots);
        } else {
            self.redecode(lexicon, user_cache);
            self.cursor = self.slot_at_entry_byte(eidx, rs).min(self.total_slots);
        }
        true
    }

    pub fn move_left(&mut self, shift: bool) -> bool {
        if shift {
            let anchor = *self.mark_anchor.get_or_insert(self.cursor);
            if self.cursor > 0 {
                let next = self.cursor - 1;
                if anchor.abs_diff(next) <= MAX_PHRASE_LEN {
                    self.cursor = next;
                }
            }
            if self.mark_anchor == Some(self.cursor) {
                self.mark_anchor = None;
            }
            return true;
        }
        self.mark_anchor = None;
        if self.cursor > 0 {
            self.cursor -= 1;
            true
        } else {
            false
        }
    }

    pub fn move_right(&mut self, shift: bool) -> bool {
        if shift {
            let anchor = *self.mark_anchor.get_or_insert(self.cursor);
            if self.cursor < self.total_slots {
                let next = self.cursor + 1;
                if anchor.abs_diff(next) <= MAX_PHRASE_LEN {
                    self.cursor = next;
                }
            }
            if self.mark_anchor == Some(self.cursor) {
                self.mark_anchor = None;
            }
            return true;
        }
        self.mark_anchor = None;
        if self.cursor < self.total_slots {
            self.cursor += 1;
            true
        } else {
            false
        }
    }

    pub fn move_home(&mut self) -> bool {
        self.mark_anchor = None;
        self.cursor = 0;
        true
    }

    pub fn move_end(&mut self) -> bool {
        self.mark_anchor = None;
        self.cursor = self.total_slots;
        true
    }

    /// Toggles a `Tab 斷詞` forced boundary at the cursor (or splits the rightmost multi-slot segment).
    pub fn toggle_forced_break_at_cursor(
        &mut self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> Option<bool> {
        self.mark_anchor = None;
        if self.total_slots < 2 {
            return None;
        }
        if self.cursor > 0 && self.cursor < self.total_slots {
            if let Some((eidx, byte_pos)) = self.cursor_phonetic_insert_point() {
                let run_len = match self.entries.get(eidx) {
                    Some(CantoneseEntry::Phonetic(r)) => r.len(),
                    _ => 0,
                };
                if byte_pos > 0 && byte_pos < run_len {
                    let key = (eidx, byte_pos);
                    if self.forced_breaks.remove(&key) {
                        self.redecode(lexicon, user_cache);
                        return Some(false);
                    }
                    self.forced_breaks.insert(key);
                    self.pins.retain(|p| {
                        !(p.entry_idx == eidx && p.raw_start < byte_pos && byte_pos < p.raw_end)
                    });
                    self.redecode(lexicon, user_cache);
                    return Some(true);
                }
            }
        }
        if self.cursor == self.total_slots {
            // Split rightmost multi-syllable decoded phonetic segment after its first syllable.
            if let Some(seg) = self
                .segments
                .iter()
                .rev()
                .find(|s| !s.is_literal && !s.is_incomplete && s.slot_raw_spans.len() >= 2)
                .cloned()
            {
                let b = seg.slot_raw_spans[0].1;
                if b > seg.raw_start && b < seg.raw_end {
                    let key = (seg.entry_idx, b);
                    self.forced_breaks.insert(key);
                    self.pins.retain(|p| {
                        !(p.entry_idx == seg.entry_idx && p.raw_start < b && b < p.raw_end)
                    });
                    self.redecode(lexicon, user_cache);
                    return Some(true);
                }
            }
            if let Some(&max_key) = self.forced_breaks.iter().max() {
                self.forced_breaks.remove(&max_key);
                self.redecode(lexicon, user_cache);
                return Some(false);
            }
        }
        None
    }

    pub fn unpin_matching(&mut self, entry_idx: usize, raw_start: usize, raw_end: usize, text: &str) {
        self.pins.retain(|p| {
            !(p.entry_idx == entry_idx
                && p.raw_start == raw_start
                && p.raw_end == raw_end
                && p.text == text)
        });
    }

    pub fn marked_preview_text(&self) -> Option<(usize, String)> {
        let anchor = self.mark_anchor?;
        let lo = anchor.min(self.cursor);
        let hi = anchor.max(self.cursor);
        let span = hi.saturating_sub(lo);
        if span == 0 || hi > self.total_slots {
            return None;
        }
        Some((span, self.slice_text_for_slots(lo, hi)))
    }

    /// Returns `("@C:<b1>-<b2>-...", phrase)` for the active Shift+Arrow marked range (2..=6 slots).
    pub fn marked_phrase_and_qstring(&self, lexicon: &LexiconStore) -> Option<(String, String)> {
        let anchor = self.mark_anchor?;
        let lo = anchor.min(self.cursor);
        let hi = anchor.max(self.cursor);
        let span = hi.saturating_sub(lo);
        if !(2..=MAX_PHRASE_LEN).contains(&span) || hi > self.total_slots {
            return None;
        }
        self.extract_phrase_and_qstring(lo, hi, lexicon)
    }

    /// Extracts `("@C:<b1>-<b2>-...", phrase)` for the `span` (2..=6) Cantonese syllables
    /// immediately preceding `cursor` (`Ctrl+2..6`) without mutating pins until persistence succeeds.
    pub fn quick_phrase_before_cursor(
        &self,
        span: usize,
        lexicon: &LexiconStore,
    ) -> Option<(String, String)> {
        if !(2..=MAX_PHRASE_LEN).contains(&span) || self.total_slots < span || self.cursor < span {
            return None;
        }
        let end = self.cursor.min(self.total_slots);
        if end < span {
            return None;
        }
        let start = end - span;
        self.extract_phrase_and_qstring(start, end, lexicon)
    }

    /// Pins the `span` Cantonese syllables immediately preceding `cursor` after quick-save succeeds.
    pub fn pin_quick_phrase_before_cursor(&mut self, span: usize, phrase: &str) {
        if !(2..=MAX_PHRASE_LEN).contains(&span) || self.total_slots < span || self.cursor < span {
            return;
        }
        let end = self.cursor.min(self.total_slots);
        if end < span {
            return;
        }
        let start = end - span;
        self.mark_anchor = None;
        if let (Some((e0, rs0, _, false)), Some((e1, _, re1, false))) =
            (self.locate_slot(start), self.locate_slot(end - 1))
        {
            if e0 == e1 && re1 > rs0 {
                let mut pin_bases = Vec::with_capacity(span);
                let mut pin_spans = Vec::with_capacity(span);
                for slot in start..end {
                    if let Some(seg) = self
                        .segments
                        .iter()
                        .find(|s| slot >= s.start_slot && slot < s.end_slot)
                    {
                        let rel = slot - seg.start_slot;
                        pin_bases.push(seg.slot_bases.get(rel).cloned().unwrap_or_default());
                        if let Some(&sp) = seg.slot_raw_spans.get(rel) {
                            pin_spans.push(sp);
                        }
                    }
                }
                let pin_qstring = if pin_bases.len() == span
                    && pin_bases.iter().all(|b| !b.is_empty())
                {
                    format!("{CANTONESE_KEY_PREFIX}{}", pin_bases.join("-"))
                } else {
                    String::new()
                };
                self.pins
                    .retain(|p| p.entry_idx != e0 || p.raw_end <= rs0 || p.raw_start >= re1);
                self.pins.push(CantonesePin {
                    entry_idx: e0,
                    raw_start: rs0,
                    raw_end: re1,
                    text: phrase.to_string(),
                    qstring: pin_qstring,
                    slot_bases: pin_bases,
                    slot_raw_spans: pin_spans,
                });
                self.forced_breaks
                    .retain(|&(ei, b)| !(ei == e0 && b > rs0 && b < re1));
            }
        }
    }

    fn extract_phrase_and_qstring(
        &self,
        lo: usize,
        hi: usize,
        lexicon: &LexiconStore,
    ) -> Option<(String, String)> {
        let span = hi.saturating_sub(lo);
        let mut bases = Vec::with_capacity(span);
        let mut phrase = String::new();
        for slot in lo..hi {
            let seg = self
                .segments
                .iter()
                .find(|s| slot >= s.start_slot && slot < s.end_slot)?;
            if seg.is_literal || seg.is_punctuation || seg.is_incomplete {
                return None;
            }
            let rel = slot - seg.start_slot;
            let ch = seg.text.chars().nth(rel)?;
            let base = seg
                .slot_bases
                .get(rel)
                .filter(|b| !b.is_empty())
                .cloned()
                .or_else(|| {
                    let mut buf = [0u8; 4];
                    let cs = ch.encode_utf8(&mut buf);
                    let rds = lookup_cantonese_readings(lexicon, cs);
                    rds.first()
                        .and_then(|r| split_jyutping_syllable(r))
                        .map(|(b, _)| b)
                })?;
            bases.push(base);
            phrase.push(ch);
        }
        if phrase.chars().count() == span && bases.len() == span {
            Some((format!("{CANTONESE_KEY_PREFIX}{}", bases.join("-")), phrase))
        } else {
            None
        }
    }

    fn slice_text_for_slots(&self, lo: usize, hi: usize) -> String {
        let mut chars: Vec<char> = Vec::new();
        for seg in &self.segments {
            if seg.end_slot <= lo || seg.start_slot >= hi {
                continue;
            }
            let seg_chars: Vec<char> = seg.text.chars().collect();
            let seg_slots = seg.end_slot - seg.start_slot;
            if seg_chars.len() == seg_slots {
                let s0 = lo.saturating_sub(seg.start_slot);
                let s1 = hi.min(seg.end_slot) - seg.start_slot;
                chars.extend_from_slice(&seg_chars[s0..s1]);
            } else if seg.start_slot >= lo && seg.end_slot <= hi {
                chars.extend_from_slice(&seg_chars);
            }
        }
        chars.into_iter().collect()
    }

    /// Re-runs character-offset DAG + Viterbi decoding across all entries.
    pub fn redecode(&mut self, lexicon: &LexiconStore, user_cache: &UserLearningCache) {
        self.segments.clear();
        let mut next_slot = 0usize;
        let mut prev_text = "!".to_string();
        let mut prev_backoff = 0.0f32;

        for (eidx, entry) in self.entries.iter().enumerate() {
            match entry {
                CantoneseEntry::Literal {
                    qstring,
                    text,
                    is_punctuation,
                    ..
                } => {
                    let seg = DecodedCantoneseSegment {
                        entry_idx: eidx,
                        raw_start: 0,
                        raw_end: 0,
                        start_slot: next_slot,
                        end_slot: next_slot + 1,
                        qstring: qstring.clone(),
                        text: text.clone(),
                        backoff: 0.0,
                        is_incomplete: false,
                        is_literal: true,
                        is_punctuation: *is_punctuation,
                        slot_bases: Vec::new(),
                        slot_raw_spans: vec![(0, 0)],
                    };
                    prev_text = text.clone();
                    prev_backoff = 0.0;
                    next_slot += 1;
                    self.segments.push(seg);
                }
                CantoneseEntry::Phonetic(run) => {
                    let decoded = self.decode_phonetic_run(
                        eidx,
                        run,
                        &prev_text,
                        prev_backoff,
                        lexicon,
                        user_cache,
                    );
                    for mut seg in decoded {
                        let span_slots = if seg.is_incomplete {
                            1
                        } else {
                            seg.text.chars().count().max(1)
                        };
                        seg.start_slot = next_slot;
                        seg.end_slot = next_slot + span_slots;
                        next_slot += span_slots;
                        if !seg.is_incomplete {
                            prev_text = seg.text.clone();
                            prev_backoff = seg.backoff;
                        }
                        self.segments.push(seg);
                    }
                }
            }
        }
        self.total_slots = next_slot;
        if self.cursor > self.total_slots {
            self.cursor = self.total_slots;
        }
    }

    fn edge_is_colliding_jyutping_last(
        edge: &SylEdge,
        syl_edges: &[Vec<SylEdge>],
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        edge.is_jyutping_last
            && syl_edges.get(edge.start).map_or(false, |list| {
                list.iter().any(|o| {
                    if o.end != edge.end || o.is_jyutping_last {
                        return false;
                    }
                    let q = format!("{CANTONESE_KEY_PREFIX}{}", o.base);
                    lexicon.has_unigrams(&q) || user_cache.unigrams.contains_key(&q)
                })
            })
    }

    fn edge_is_unique_jyutping_only(
        edge: &SylEdge,
        syl_edges: &[Vec<SylEdge>],
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        edge.is_jyutping_last
            && !Self::edge_is_colliding_jyutping_last(edge, syl_edges, lexicon, user_cache)
    }

    fn build_syllable_dag(&self, eidx: usize, run: &str) -> Vec<Vec<SylEdge>> {
        let n = run.len();
        let bytes = run.as_bytes();
        let mut edges = vec![Vec::new(); n];
        for i in 0..n {
            if bytes[i] == b'\'' {
                continue;
            }
            let max_end = (i + MAX_SYLLABLE_BYTES).min(n);
            for j in (i + 1)..=max_end {
                if bytes[j - 1] == b'\'' {
                    break;
                }
                // Reject any single-syllable edge that strictly crosses a forced `Tab` break
                // (`i < b < j`), while keeping edges that start or end exactly at `b`.
                if j > i + 1 && self.forced_breaks.contains(&(eidx, j - 1)) {
                    break;
                }
                let slice = &run[i..j];
                if self.scheme == CantoneseScheme::NewYale {
                    let hits = parse_newyale_hits(slice, self.allow_numeric_tone_input);
                    for h in hits {
                        let expanded = if self.fuzzy_lazy_sounds && !h.is_fuzzy && !h.is_jyutping_last {
                            expand_fuzzy_jyutping_bases(&h.base, true)
                        } else {
                            vec![(h.base.clone(), 0.0f32)]
                        };
                        for (fb, expand_pen) in expanded {
                            let pen = h.penalty + expand_pen;
                            let is_fuzzy = h.is_fuzzy || expand_pen < 0.0;
                            let is_jp_last = h.is_jyutping_last;
                            if let Some(existing) = edges[i].iter_mut().find(|e: &&mut SylEdge| {
                                e.end == j && e.base == fb && e.tone == h.tone
                            }) {
                                let better_tier = !is_jp_last && existing.is_jyutping_last;
                                if better_tier
                                    || (is_jp_last == existing.is_jyutping_last
                                        && (pen > existing.fuzzy_penalty
                                            || (!is_fuzzy && existing.is_fuzzy)))
                                {
                                    existing.fuzzy_penalty = if better_tier {
                                        pen
                                    } else {
                                        pen.max(existing.fuzzy_penalty)
                                    };
                                    existing.is_fuzzy = if better_tier {
                                        is_fuzzy
                                    } else {
                                        existing.is_fuzzy && is_fuzzy
                                    };
                                    existing.is_jyutping_last =
                                        existing.is_jyutping_last && is_jp_last;
                                }
                            } else {
                                edges[i].push(SylEdge {
                                    start: i,
                                    end: j,
                                    base: fb,
                                    tone: h.tone,
                                    fuzzy_penalty: pen,
                                    is_fuzzy,
                                    is_jyutping_last: is_jp_last,
                                });
                            }
                        }
                    }
                    continue;
                }
                let mut parsed = parse_cantonese_syllable(self.scheme, slice);
                let mut base_penalty = 0.0f32;
                let mut is_jp_fallback = false;
                let ends_with_digit = slice
                    .as_bytes()
                    .last()
                    .map(|b| b.is_ascii_digit())
                    .unwrap_or(false);
                if parsed.is_empty()
                    && matches!(self.scheme, CantoneseScheme::Jyutping | CantoneseScheme::EduHK)
                {
                    let (stem, tone_digit) = if self.allow_numeric_tone_input && ends_with_digit {
                        (
                            &slice[..slice.len() - 1],
                            slice.as_bytes().last().map(|&b| b as char),
                        )
                    } else {
                        (slice, None)
                    };
                    if stem.len() >= 3
                        && stem.ends_with("oh")
                        && stem.bytes().all(|b| b.is_ascii_lowercase())
                    {
                        let mut probe = String::with_capacity(stem.len());
                        probe.push_str(&stem[..stem.len() - 1]);
                        if let Some(d) = tone_digit {
                            probe.push(d);
                        }
                        let alt = parse_cantonese_syllable(self.scheme, &probe);
                        if !alt.is_empty() {
                            parsed = alt;
                            base_penalty = -0.30;
                        }
                    }
                }
                // Forgiving Google Cantonese Input / HK-habitual fallback (e.g. `cheung`, `heung`,
                // `yuen`, `keui`, `shing`, `tsim`, `moon`, `foo` via Sidney Lau, and symmetric
                // Jyutping `cong`, `caang`, `coeng`, `zoeng`, `hoeng`, `jeoi` in Yale/SidneyLau)
                // strictly when exact scheme parsing returns empty, with Jyutping always last.
                if parsed.is_empty()
                    && slice.len() >= 2
                    && (!ends_with_digit || self.allow_numeric_tone_input)
                {
                    if matches!(
                        self.scheme,
                        CantoneseScheme::Jyutping | CantoneseScheme::EduHK | CantoneseScheme::Yale
                    ) {
                        let alt = parse_sidney_lau(slice);
                        if !alt.is_empty() {
                            parsed = alt;
                            base_penalty = CROSS_HABIT_FALLBACK_PENALTY;
                        }
                    }
                    if parsed.is_empty()
                        && matches!(self.scheme, CantoneseScheme::Yale | CantoneseScheme::SidneyLau)
                    {
                        let alt = parse_jyutping(slice);
                        if !alt.is_empty() {
                            parsed = alt;
                            base_penalty = CROSS_HABIT_JYUTPING_FALLBACK_PENALTY;
                            is_jp_fallback = true;
                        }
                    }
                }
                for p in parsed {
                    let expanded =
                        expand_fuzzy_jyutping_bases(&p.jyutping_base, self.fuzzy_lazy_sounds);
                    for (fb, expand_pen) in expanded {
                        let pen = base_penalty + expand_pen;
                        let is_fuzzy = expand_pen < 0.0;
                        if let Some(existing) = edges[i]
                            .iter_mut()
                            .find(|e: &&mut SylEdge| e.end == j && e.base == fb && e.tone == p.tone)
                        {
                            let better_tier = !is_jp_fallback && existing.is_jyutping_last;
                            if better_tier
                                || (is_jp_fallback == existing.is_jyutping_last
                                    && (pen > existing.fuzzy_penalty
                                        || (!is_fuzzy && existing.is_fuzzy)))
                            {
                                existing.fuzzy_penalty = if better_tier {
                                    pen
                                } else {
                                    pen.max(existing.fuzzy_penalty)
                                };
                                existing.is_fuzzy = if better_tier {
                                    is_fuzzy
                                } else {
                                    existing.is_fuzzy && is_fuzzy
                                };
                                existing.is_jyutping_last =
                                    existing.is_jyutping_last && is_jp_fallback;
                            }
                        } else {
                            edges[i].push(SylEdge {
                                start: i,
                                end: j,
                                base: fb,
                                tone: p.tone,
                                fuzzy_penalty: pen,
                                is_fuzzy,
                                is_jyutping_last: is_jp_fallback,
                            });
                        }
                    }
                }
            }
        }
        edges
    }

    /// Returns `true` iff `run[start..end]` contains no apostrophe or interior forced break
    /// and matches at least one non-fuzzy (exact or colloquial cross-habit) single-syllable
    /// edge in `syl_edges` backed by an unexcluded lexicon or user-cache unigram.
    #[allow(clippy::too_many_arguments)]
    fn has_attested_single_syllable(
        &self,
        eidx: usize,
        run: &str,
        start: usize,
        end: usize,
        syl_edges: &[Vec<SylEdge>],
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        if end <= start || end > run.len() || run[start..end].contains('\'') {
            return false;
        }
        if ((start + 1)..end).any(|b| self.forced_breaks.contains(&(eidx, b))) {
            return false;
        }
        if self.scheme == CantoneseScheme::NewYale {
            let slice = &run[start..end];
            if slice.len() <= 12
                && slice.bytes().all(|b| b.is_ascii_lowercase())
                && lexicon.has_system_cin("Generic-NewYale-cin")
            {
                if let Some(ny) = lexicon.system_cin("Generic-NewYale-cin") {
                    if ny.entries.contains_key(slice) {
                        return true;
                    }
                }
            }
        }
        for e in &syl_edges[start] {
            if e.end != end || e.is_fuzzy {
                continue;
            }
            let qk = format!("{CANTONESE_KEY_PREFIX}{}", e.base);
            if !self
                .query_cantonese_span(
                    &qk,
                    &[(e.base.as_str(), e.tone)],
                    1,
                    None,
                    lexicon,
                    user_cache,
                    1,
                )
                .is_empty()
            {
                return true;
            }
        }
        false
    }

    /// Returns `true` when splitting `prev` + `next` directly (with no apostrophe, tone marker,
    /// or `Tab` forced break) steals a syllabic-nasal onset/coda (`m`/`ng`) or vowel-initial
    /// hiatus (`a/e/i/o/u`) from an attested single-syllable word spanning `prev.start..next.end`.
    #[allow(clippy::too_many_arguments)]
    fn is_unseparated_ambiguous_split(
        &self,
        eidx: usize,
        run: &str,
        prev: &SylEdge,
        next: &SylEdge,
        syl_edges: &[Vec<SylEdge>],
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        if prev.end != next.start || self.forced_breaks.contains(&(eidx, prev.end)) {
            return false;
        }
        let prev_last = run.as_bytes().get(prev.end.saturating_sub(1)).copied();
        if prev_last.map(|b| b.is_ascii_digit()).unwrap_or(false) {
            return false;
        }
        if matches!(prev.tone, ToneFilter::Exact(_))
            && matches!(prev_last, Some(b'v' | b'x' | b'q'))
        {
            return false;
        }
        let boundary_ambiguous = prev.base == "m"
            || prev.base == "ng"
            || next.base == "m"
            || next.base == "ng"
            || matches!(
                run.as_bytes().get(next.start),
                Some(b'a' | b'e' | b'i' | b'o' | b'u')
            );
        if !boundary_ambiguous {
            return false;
        }
        self.has_attested_single_syllable(
            eidx,
            run,
            prev.start,
            next.end,
            syl_edges,
            lexicon,
            user_cache,
        )
    }

    fn scheme_digraph_onsets(&self, tok: &str) -> &'static [(char, f32, bool)] {
        match tok {
            "gw" => &[('G', 0.0, false)],
            "kw" => &[('K', 0.0, false)],
            "ng" => &[('N', 0.0, false)],
            "ch" => match self.scheme {
                CantoneseScheme::NewYale => &[('c', 0.0, false), ('z', -0.20, false)],
                CantoneseScheme::Yale | CantoneseScheme::SidneyLau => &[('c', 0.0, false)],
                CantoneseScheme::EduHK | CantoneseScheme::Jyutping => &[],
            },
            "sh" => match self.scheme {
                CantoneseScheme::NewYale => &[('s', -0.05, false)],
                CantoneseScheme::SidneyLau => &[('s', 0.0, false)],
                CantoneseScheme::Yale => &[('s', -0.20, false)],
                CantoneseScheme::EduHK | CantoneseScheme::Jyutping => &[],
            },
            "ts" => match self.scheme {
                CantoneseScheme::NewYale | CantoneseScheme::SidneyLau => {
                    &[('c', -0.10, false), ('z', -0.10, false)]
                }
                CantoneseScheme::EduHK => &[('c', 0.0, false)],
                CantoneseScheme::Yale => &[('c', -0.25, false), ('z', -0.25, false)],
                CantoneseScheme::Jyutping => &[],
            },
            "dz" => match self.scheme {
                CantoneseScheme::EduHK => &[('z', 0.0, false)],
                CantoneseScheme::NewYale => &[('z', -0.10, false)],
                _ => &[],
            },
            _ => &[],
        }
    }

    fn scheme_single_onsets(&self, ch: u8) -> Vec<(char, f32, bool)> {
        let mut out: Vec<(char, f32, bool)> = Vec::with_capacity(4);
        let allow_lazy_onset = self.fuzzy_lazy_sounds || self.scheme == CantoneseScheme::NewYale;
        let lazy_onset_pen = if self.scheme == CantoneseScheme::NewYale && !self.fuzzy_lazy_sounds {
            NEWYALE_SPOKEN_INITIAL_PENALTY
        } else {
            -0.25
        };
        match ch {
            b'b' | b'f' | b'h' | b'w' | b's' | b'i' | b'u' => {
                out.push((ch as char, 0.0, false));
            }
            b'p' => {
                out.push(('p', 0.0, false));
                if self.scheme == CantoneseScheme::NewYale {
                    // Layer B3 HK Govt / habitual unaspirated stop (`Po -> bou`, `Pok -> bok`: `ssp -> 深水埗`, `tp -> 大埔`, `pfl -> 薄扶林`).
                    out.push(('b', -0.22, false));
                }
            }
            b'a' | b'e' | b'o' => {
                out.push((ch as char, 0.0, false));
                if allow_lazy_onset {
                    out.push(('N', lazy_onset_pen, false));
                }
            }
            b'm' => {
                out.push(('m', 0.0, false));
                if allow_lazy_onset {
                    out.push(('N', lazy_onset_pen, false));
                }
            }
            b'd' => {
                out.push(('d', 0.0, false));
                if self.scheme == CantoneseScheme::EduHK {
                    out.push(('z', -0.10, false));
                }
            }
            b't' => {
                out.push(('t', 0.0, false));
                match self.scheme {
                    CantoneseScheme::NewYale => {
                        // Layer B3 HK Govt / Sidney Lau habitual `ts- -> z/c` (`tst -> 尖沙咀`, `tko -> 將軍澳`, `tw -> 荃灣`, `ty -> 青衣`)
                        // and unaspirated stop `t- -> d` (`tp -> 大埔`, `tkt -> 大角咀`).
                        out.push(('z', -0.22, false));
                        out.push(('c', -0.22, false));
                        out.push(('d', -0.22, false));
                    }
                    CantoneseScheme::SidneyLau => {
                        out.push(('c', -0.18, false));
                        out.push(('z', -0.18, false));
                    }
                    CantoneseScheme::EduHK => {
                        out.push(('c', -0.10, false));
                    }
                    _ => {}
                }
            }
            b'n' => {
                out.push(('n', 0.0, false));
                out.push(('N', -0.10, false));
                if self.fuzzy_lazy_sounds {
                    out.push(('l', -0.25, false));
                }
            }
            b'l' => {
                out.push(('l', 0.0, false));
                if allow_lazy_onset {
                    out.push(('n', lazy_onset_pen, false));
                }
            }
            b'g' => {
                out.push(('g', 0.0, false));
                out.push(('G', -0.10, false));
            }
            b'k' => {
                out.push(('k', 0.0, false));
                out.push(('K', -0.10, false));
                if self.scheme == CantoneseScheme::NewYale {
                    // Layer B3 HK Govt / habitual `k-/kw- -> g/gw` (`tko -> 將軍澳`, `tkw -> 土瓜灣`, `kt -> 觀塘`, `klw -> 九龍灣`, `sk -> 西貢`).
                    out.push(('g', -0.22, false));
                    out.push(('G', -0.26, false));
                }
            }
            b'c' => match self.scheme {
                CantoneseScheme::NewYale => {
                    out.push(('c', 0.0, false));
                    out.push(('z', -0.30, false));
                }
                CantoneseScheme::Yale | CantoneseScheme::SidneyLau | CantoneseScheme::Jyutping => {
                    out.push(('c', 0.0, false));
                }
                CantoneseScheme::EduHK => {
                    out.push(('c', -0.30, false));
                }
            },
            b'j' => match self.scheme {
                CantoneseScheme::NewYale | CantoneseScheme::Yale | CantoneseScheme::SidneyLau => {
                    out.push(('z', 0.0, false));
                    out.push(('j', -1.80, true));
                    out.push(('Y', -1.80, true));
                }
                CantoneseScheme::EduHK | CantoneseScheme::Jyutping => {
                    out.push(('j', 0.0, false));
                    out.push(('Y', 0.0, false));
                }
            },
            b'y' => match self.scheme {
                CantoneseScheme::NewYale | CantoneseScheme::Yale | CantoneseScheme::SidneyLau => {
                    out.push(('j', 0.0, false));
                    out.push(('Y', 0.0, false));
                }
                CantoneseScheme::EduHK => {
                    out.push(('Y', 0.0, false));
                    out.push(('j', -0.20, false));
                }
                CantoneseScheme::Jyutping => {
                    out.push(('j', -0.20, false));
                    out.push(('Y', -0.20, false));
                }
            },
            b'z' => match self.scheme {
                CantoneseScheme::Jyutping => out.push(('z', 0.0, false)),
                CantoneseScheme::EduHK => out.push(('z', -0.15, false)),
                CantoneseScheme::NewYale | CantoneseScheme::Yale | CantoneseScheme::SidneyLau => {
                    out.push(('z', -1.80, true));
                }
            },
            _ => {}
        }
        out
    }

    /// Tokenizes a raw lowercase/apostrophe abbreviation span into up to `96` canonical 25-symbol
    /// `@CI:` onset codes `(code, rel_spans, onset_penalty, is_jp_last)` sorted non-Jyutping first.
    fn tokenize_scheme_onset_queries(
        &self,
        raw_slice: &str,
    ) -> Vec<(String, Vec<(usize, usize)>, f32, bool)> {
        if !self.enable_phonological_abbreviations
            || raw_slice.len() < 2
            || raw_slice.len() > MAX_PHRASE_LEN * 2 + MAX_PHRASE_LEN
        {
            return Vec::new();
        }
        let bytes = raw_slice.as_bytes();
        if !bytes
            .iter()
            .all(|&b| (b.is_ascii_lowercase() && !matches!(b, b'v' | b'x' | b'q')) || b == b'\'')
        {
            return Vec::new();
        }
        if bytes.first() == Some(&b'\'') || bytes.last() == Some(&b'\'') {
            return Vec::new();
        }

        const MAX_TOKENIZATIONS: usize = 24;
        const MAX_PROBES: usize = 96;

        let mut tokenizations: Vec<Vec<(usize, usize, Vec<(char, f32, bool)>)>> = Vec::new();

        if raw_slice.contains('\'') {
            let mut chunks: Vec<(usize, usize, Vec<(char, f32, bool)>)> = Vec::new();
            let mut pos = 0usize;
            while pos < raw_slice.len() {
                let next_apos = raw_slice[pos..]
                    .find('\'')
                    .map(|rel| pos + rel)
                    .unwrap_or(raw_slice.len());
                let chunk = &raw_slice[pos..next_apos];
                if chunk.is_empty() || chunk.len() > 2 || chunks.len() >= MAX_PHRASE_LEN {
                    return Vec::new();
                }
                let opts: Vec<(char, f32, bool)> = if chunk.len() == 2 {
                    self.scheme_digraph_onsets(chunk).to_vec()
                } else {
                    self.scheme_single_onsets(chunk.as_bytes()[0])
                };
                if opts.is_empty() {
                    return Vec::new();
                }
                chunks.push((pos, next_apos, opts));
                pos = next_apos + 1;
            }
            if (2..=MAX_PHRASE_LEN).contains(&chunks.len()) {
                tokenizations.push(chunks);
            }
        } else {
            let mut stack: Vec<(usize, Vec<(usize, usize, Vec<(char, f32, bool)>)>)> =
                vec![(0, Vec::new())];
            while let Some((pos, path)) = stack.pop() {
                if tokenizations.len() >= MAX_TOKENIZATIONS {
                    break;
                }
                if pos == raw_slice.len() {
                    if (2..=MAX_PHRASE_LEN).contains(&path.len()) {
                        tokenizations.push(path);
                    }
                    continue;
                }
                if path.len() >= MAX_PHRASE_LEN {
                    continue;
                }
                let rem_bytes = raw_slice.len() - pos;
                let rem_slots = MAX_PHRASE_LEN - path.len();
                if rem_bytes > rem_slots * 2 {
                    continue;
                }
                // Push 1-byte step first so 2-byte digraph step pops first (LIFO).
                let s_opts = self.scheme_single_onsets(bytes[pos]);
                if !s_opts.is_empty() {
                    let mut p1 = path.clone();
                    p1.push((pos, pos + 1, s_opts));
                    stack.push((pos + 1, p1));
                }
                if pos + 2 <= raw_slice.len() {
                    let d_opts = self.scheme_digraph_onsets(&raw_slice[pos..pos + 2]);
                    if !d_opts.is_empty() {
                        let mut p2 = path;
                        p2.push((pos, pos + 2, d_opts.to_vec()));
                        stack.push((pos + 2, p2));
                    }
                }
            }
        }

        let mut best_by_code: HashMap<String, (Vec<(usize, usize)>, f32, bool)> = HashMap::new();
        for tok_path in tokenizations {
            let spans: Vec<(usize, usize)> = tok_path.iter().map(|&(s, e, _)| (s, e)).collect();
            let mut expanded: Vec<(String, f32, bool)> = vec![(String::with_capacity(spans.len()), 0.0, false)];
            for (_, _, opts) in &tok_path {
                let mut next_exp: Vec<(String, f32, bool)> =
                    Vec::with_capacity((expanded.len() * opts.len()).min(MAX_PROBES * 2));
                for (prefix, pen, jp) in &expanded {
                    for &(och, open, ojp) in opts {
                        let mut s = prefix.clone();
                        s.push(och);
                        next_exp.push((s, *pen + open, *jp || ojp));
                    }
                }
                next_exp.sort_by(|a, b| {
                    a.2.cmp(&b.2)
                        .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                });
                next_exp.truncate(MAX_PROBES);
                expanded = next_exp;
                if expanded.is_empty() {
                    break;
                }
            }
            for (code, pen, jp) in expanded {
                best_by_code
                    .entry(code)
                    .and_modify(|cur| {
                        let better = (!jp && cur.2)
                            || (jp == cur.2 && pen > cur.1);
                        if better {
                            *cur = (spans.clone(), pen, jp);
                        }
                    })
                    .or_insert_with(|| (spans.clone(), pen, jp));
            }
        }

        let mut out: Vec<(String, Vec<(usize, usize)>, f32, bool)> = best_by_code
            .into_iter()
            .map(|(code, (spans, pen, jp))| (code, spans, pen, jp))
            .collect();
        out.sort_by(|a, b| {
            a.3.cmp(&b.3)
                .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.0.cmp(&b.0))
        });
        out.truncate(MAX_PROBES);
        out
    }

    /// Queries scheme-native `@CI:` phonological initial-abbreviation phrases (plus live
    /// `user_cache.unigrams` `@C:` user phrases) strictly on clean clause boundaries, with
    /// hard single-syllable disqualification matching `librime` `Syllabifier`.
    #[allow(clippy::too_many_arguments)]
    fn query_cantonese_anchor_span(
        &self,
        eidx: usize,
        run: &str,
        raw_start: usize,
        raw_end: usize,
        syl_edges: &[Vec<SylEdge>],
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
        cap: usize,
    ) -> Vec<AnchorPhraseHit> {
        if !self.enable_phonological_abbreviations
            || raw_end <= raw_start
            || raw_end > run.len()
            || raw_end - raw_start < 2
        {
            return Vec::new();
        }
        let bytes = run.as_bytes();
        let left_clean = raw_start == 0
            || bytes[raw_start - 1] == b'\''
            || self.forced_breaks.contains(&(eidx, raw_start))
            || self
                .pins
                .iter()
                .any(|p| p.entry_idx == eidx && p.raw_end == raw_start);
        let right_clean = raw_end == run.len()
            || bytes[raw_end] == b'\''
            || self.forced_breaks.contains(&(eidx, raw_end))
            || self
                .pins
                .iter()
                .any(|p| p.entry_idx == eidx && p.raw_start == raw_end);
        if !left_clean || !right_clean {
            return Vec::new();
        }
        if ((raw_start + 1)..raw_end).any(|b| self.forced_breaks.contains(&(eidx, b))) {
            return Vec::new();
        }
        if self
            .pins
            .iter()
            .any(|p| p.entry_idx == eidx && p.raw_start < raw_end && p.raw_end > raw_start)
        {
            return Vec::new();
        }

        let slice = &run[raw_start..raw_end];
        // Hard Single-Syllable Disqualification (`librime` Rule 1): never emit `@CI:` when the
        // unseparated span is an attested single Cantonese syllable or `NewYale.cin` key.
        if !slice.contains('\'')
            && self.has_attested_single_syllable(
                eidx,
                run,
                raw_start,
                raw_end,
                syl_edges,
                lexicon,
                user_cache,
            )
        {
            return Vec::new();
        }

        let probes = self.tokenize_scheme_onset_queries(slice);
        if probes.is_empty() {
            return Vec::new();
        }

        let mut probe_map: HashMap<&str, usize> = HashMap::with_capacity(probes.len());
        for (idx, (code, _, _, _)) in probes.iter().enumerate() {
            probe_map.insert(code.as_str(), idx);
        }

        // Deduplicate by display phrase keeping the best `(non_jp, is_user, score)`.
        let mut by_word: HashMap<String, AnchorPhraseHit> = HashMap::new();
        let mut consider = |word: String,
                            bk: &str,
                            raw_prob: f32,
                            onset_pen: f32,
                            rel_spans: &[(usize, usize)],
                            is_jp_last: bool,
                            is_user_unigram: bool| {
            let slot_bases: Vec<String> = bk.split('-').map(str::to_string).collect();
            if slot_bases.len() != rel_spans.len() || word.chars().count() != slot_bases.len() {
                return;
            }
            let canonical_q = format!("{CANTONESE_KEY_PREFIX}{bk}");
            if user_cache
                .exclusions
                .contains(&(canonical_q.clone(), word.clone()))
            {
                return;
            }
            let abs_spans: Vec<(usize, usize)> = rel_spans
                .iter()
                .map(|&(rs, re)| (raw_start + rs, raw_start + re))
                .collect();
            let eff_score = raw_prob + onset_pen;
            let cand = AnchorPhraseHit {
                text: word.clone(),
                qstring: canonical_q,
                slot_bases,
                slot_raw_spans: abs_spans,
                score: eff_score,
                is_jp_last,
                is_user_unigram,
                use_count: 0,
                last_seq: 0,
            };
            by_word
                .entry(word)
                .and_modify(|cur| {
                    let better = (!cand.is_jp_last && cur.is_jp_last)
                        || (cand.is_jp_last == cur.is_jp_last
                            && (cand.is_user_unigram && !cur.is_user_unigram
                                || (cand.is_user_unigram == cur.is_user_unigram
                                    && cand.score > cur.score)));
                    if better {
                        *cur = cand.clone();
                    }
                })
                .or_insert(cand);
        };

        // 1. Live user-defined multi-syllable `@C:<bk>` phrases in `user_cache.unigrams`.
        for (qstr, entries) in user_cache
            .unigrams
            .range(CANTONESE_KEY_PREFIX.to_string()..)
            .take_while(|(k, _)| k.starts_with(CANTONESE_KEY_PREFIX))
        {
            if qstr.starts_with("@C:@ny:") {
                continue;
            }
            let bk = &qstr[CANTONESE_KEY_PREFIX.len()..];
            if !bk.contains('-') {
                continue;
            }
            let base_refs: Vec<&str> = bk.split('-').collect();
            let Some(code) = jyutping_bases_to_onset_code(&base_refs) else {
                continue;
            };
            let Some(&pidx) = probe_map.get(code.as_str()) else {
                continue;
            };
            let (_, ref rel_spans, onset_pen, is_jp_last) = probes[pidx];
            for (word, prob, _) in entries {
                consider(
                    word.clone(),
                    bk,
                    prob.max(-0.05),
                    onset_pen,
                    rel_spans,
                    is_jp_last,
                    true,
                );
            }
        }

        // 2. Cooked `@CI:<onset_code>` entries in KLM / `KeyKey.db`.
        for (code, rel_spans, onset_pen, is_jp_last) in &probes {
            let ci_key = format!("{CANTONESE_ANCHOR_PREFIX}{code}");
            for hit in lexicon.find_unigrams(&ci_key) {
                let Some((word, bk)) = hit.value.split_once('\t') else {
                    continue;
                };
                if word.is_empty() || bk.is_empty() {
                    continue;
                }
                consider(
                    word.to_string(),
                    bk,
                    hit.log_prob,
                    *onset_pen,
                    rel_spans,
                    *is_jp_last,
                    false,
                );
            }
        }

        if by_word.is_empty() {
            return Vec::new();
        }
        let has_non_jp = by_word.values().any(|c| !c.is_jp_last);
        let mut list: Vec<AnchorPhraseHit> = by_word
            .into_values()
            .map(|mut c| {
                if self.use_dynamic_frequency && !(has_non_jp && c.is_jp_last) {
                    let (uc, ls) = self.candidate_freq_stats(user_cache, &c.qstring, &c.text);
                    c.use_count = uc;
                    c.last_seq = ls;
                }
                c
            })
            .collect();

        list.sort_by(|a, b| {
            a.is_jp_last
                .cmp(&b.is_jp_last)
                .then_with(|| b.is_user_unigram.cmp(&a.is_user_unigram))
                .then_with(|| (b.use_count > 0).cmp(&(a.use_count > 0)))
                .then_with(|| b.last_seq.cmp(&a.last_seq))
                .then_with(|| b.use_count.cmp(&a.use_count))
                .then_with(|| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.text.cmp(&b.text))
        });
        list.truncate(cap);
        list
    }
}

/// Canonical SSOT lookup for scheme-native Cantonese `@CI:` phrase initial acronyms
/// (used by `BlendedMixed` so it shares the exact 25-symbol phonological onset encoder
/// and `"<word>\t<bk>"` payload parsing with `SmartCantoneseComposer`).
pub fn lookup_cantonese_acronym_phrases(
    scheme: CantoneseScheme,
    fuzzy_lazy_sounds: bool,
    lexicon: &LexiconStore,
    raw_slice: &str,
    cap: usize,
) -> Vec<(String, f32)> {
    let mut composer = SmartCantoneseComposer::new(scheme, fuzzy_lazy_sounds, 15, false);
    composer.enable_phonological_abbreviations = true;
    let probes = composer.tokenize_scheme_onset_queries(raw_slice);
    if probes.is_empty() {
        return Vec::new();
    }
    let mut best: HashMap<String, (f32, bool)> = HashMap::new();
    for (code, _spans, onset_pen, is_jp_last) in probes {
        let ci_key = format!("{CANTONESE_ANCHOR_PREFIX}{code}");
        for hit in lexicon.find_unigrams(&ci_key).into_iter().take(32) {
            // Cooked KLM stores `"<word>\t<bk>"`; minimal unit fixtures may store bare `"<word>"`.
            let word = hit
                .value
                .split_once('\t')
                .map(|(w, _)| w)
                .unwrap_or(hit.value);
            if word.is_empty() {
                continue;
            }
            let score = hit.log_prob + onset_pen;
            best.entry(word.to_string())
                .and_modify(|cur| {
                    if (cur.1 && !is_jp_last) || (cur.1 == is_jp_last && score > cur.0) {
                        *cur = (score, is_jp_last);
                    }
                })
                .or_insert((score, is_jp_last));
        }
    }
    let mut out: Vec<(String, f32, bool)> = best
        .into_iter()
        .map(|(w, (sc, jp))| (w, sc, jp))
        .collect();
    out.sort_by(|a, b| {
        a.2.cmp(&b.2)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| a.0.cmp(&b.0))
    });
    out.truncate(cap);
    out.into_iter().map(|(w, sc, _)| (w, sc)).collect()
}

impl SmartCantoneseComposer {

    /// Queries opt-in intra-word mixed full-syllable + initial-onset phrases (`首字母混拼`, e.g.
    /// `dunglc`/`dlcha`/`dunglcha -> 凍檸茶`, `gwongdw`/`gdwaa -> 廣東話`, `sfaan -> 食飯`)
    /// strictly on clean clause boundaries. Every returned phrase is verified slot-by-slot against
    /// `@CI:` / live user `@C:` entries so every full-syllable slot (`>= 2` raw bytes) matches its
    /// exact Jyutping base and tone filter, while pure all-onset (`full_count == 0`) and single
    /// attested syllables (`fuk`, `om`, `moh`, `haang`, `cong`) are strictly excluded.
    #[allow(clippy::too_many_arguments)]
    fn query_cantonese_mixed_span(
        &self,
        eidx: usize,
        run: &str,
        raw_start: usize,
        raw_end: usize,
        syl_edges: &[Vec<SylEdge>],
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
        cap: usize,
    ) -> Vec<AnchorPhraseHit> {
        if !self.enable_mixed_phonological_abbreviations
            || raw_end <= raw_start
            || raw_end > run.len()
            || raw_end - raw_start < 3
            || raw_end - raw_start > MAX_PHRASE_LEN * 5
        {
            return Vec::new();
        }
        let bytes = run.as_bytes();
        let left_clean = raw_start == 0
            || bytes[raw_start - 1] == b'\''
            || self.forced_breaks.contains(&(eidx, raw_start))
            || self
                .pins
                .iter()
                .any(|p| p.entry_idx == eidx && p.raw_end == raw_start);
        let right_clean = raw_end == run.len()
            || bytes[raw_end] == b'\''
            || self.forced_breaks.contains(&(eidx, raw_end))
            || self
                .pins
                .iter()
                .any(|p| p.entry_idx == eidx && p.raw_start == raw_end);
        if !left_clean || !right_clean {
            return Vec::new();
        }
        if ((raw_start + 1)..raw_end).any(|b| self.forced_breaks.contains(&(eidx, b))) {
            return Vec::new();
        }
        if self
            .pins
            .iter()
            .any(|p| p.entry_idx == eidx && p.raw_start < raw_end && p.raw_end > raw_start)
        {
            return Vec::new();
        }

        let slice = &run[raw_start..raw_end];
        if slice.as_bytes().first() == Some(&b'\'') || slice.as_bytes().last() == Some(&b'\'') {
            return Vec::new();
        }
        if !slice.contains('\'')
            && self.has_attested_single_syllable(
                eidx,
                run,
                raw_start,
                raw_end,
                syl_edges,
                lexicon,
                user_cache,
            )
        {
            return Vec::new();
        }

        #[derive(Clone)]
        enum MixedSlot {
            Full {
                start: usize,
                end: usize,
                base: String,
                tone: ToneFilter,
                onset: char,
                pen: f32,
                is_jp_last: bool,
            },
            Onset {
                start: usize,
                end: usize,
                opts: Vec<(char, f32, bool)>,
            },
        }

        const MAX_MIXED_PATHS: usize = 96;
        const MAX_MIXED_VISITS: usize = 1024;
        const MAX_MIXED_PROBES: usize = 160;

        let mut full_edges_by_pos: Vec<Vec<(usize, String, ToneFilter, char, f32, bool)>> =
            vec![Vec::new(); raw_end - raw_start];
        for abs_pos in raw_start..raw_end {
            if abs_pos >= syl_edges.len() || bytes[abs_pos] == b'\'' {
                continue;
            }
            let mut best_by_key: HashMap<(usize, String, ToneFilter), (char, f32, bool)> =
                HashMap::new();
            for e in &syl_edges[abs_pos] {
                if e.end > raw_end || e.end - abs_pos < 2 {
                    continue;
                }
                let Some(och) = jyutping_base_to_onset_char(&e.base) else {
                    continue;
                };
                best_by_key
                    .entry((e.end, e.base.clone(), e.tone))
                    .and_modify(|cur| {
                        let better = (!e.is_jyutping_last && cur.2)
                            || (e.is_jyutping_last == cur.2 && e.fuzzy_penalty > cur.1);
                        if better {
                            *cur = (och, e.fuzzy_penalty, e.is_jyutping_last);
                        }
                    })
                    .or_insert((och, e.fuzzy_penalty, e.is_jyutping_last));
            }
            let mut list: Vec<(usize, String, ToneFilter, char, f32, bool)> = best_by_key
                .into_iter()
                .map(|((end, base, tone), (och, pen, jp))| (end, base, tone, och, pen, jp))
                .collect();
            list.sort_by(|a, b| {
                a.5.cmp(&b.5)
                    .then_with(|| b.4.partial_cmp(&a.4).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| b.0.cmp(&a.0))
                    .then_with(|| a.1.cmp(&b.1))
            });
            list.truncate(6);
            full_edges_by_pos[abs_pos - raw_start] = list;
        }

        let mut mixed_paths: Vec<(Vec<MixedSlot>, usize, usize)> = Vec::new();
        let mut queue: VecDeque<(usize, usize, usize, usize, Vec<MixedSlot>)> = VecDeque::new();
        queue.push_back((raw_start, 0, 0, 0, Vec::new()));
        let mut visits = 0usize;
        while let Some((mut pos, full_cnt, full_bytes, onset_cnt, path)) = queue.pop_front() {
            visits += 1;
            if visits > MAX_MIXED_VISITS || mixed_paths.len() >= MAX_MIXED_PATHS {
                break;
            }
            while pos < raw_end && bytes[pos] == b'\'' {
                pos += 1;
            }
            if pos == raw_end {
                if (2..=MAX_PHRASE_LEN).contains(&path.len()) && full_cnt >= 1 && onset_cnt >= 1 {
                    mixed_paths.push((path, full_cnt, full_bytes));
                }
                continue;
            }
            if path.len() >= MAX_PHRASE_LEN {
                continue;
            }
            let rem_slots = MAX_PHRASE_LEN - path.len();
            if rem_slots == 1 && full_cnt == 0 {
                for (end, base, tone, och, pen, jp) in &full_edges_by_pos[pos - raw_start] {
                    if *end == raw_end {
                        let mut p = path.clone();
                        p.push(MixedSlot::Full {
                            start: pos,
                            end: *end,
                            base: base.clone(),
                            tone: *tone,
                            onset: *och,
                            pen: *pen,
                            is_jp_last: *jp,
                        });
                        queue.push_back((*end, full_cnt + 1, full_bytes + (*end - pos), onset_cnt, p));
                    }
                }
                continue;
            }
            for (end, base, tone, och, pen, jp) in &full_edges_by_pos[pos - raw_start] {
                let mut pf = path.clone();
                pf.push(MixedSlot::Full {
                    start: pos,
                    end: *end,
                    base: base.clone(),
                    tone: *tone,
                    onset: *och,
                    pen: *pen,
                    is_jp_last: *jp,
                });
                queue.push_back((*end, full_cnt + 1, full_bytes + (*end - pos), onset_cnt, pf));
            }
            let b0 = bytes[pos];
            if b0.is_ascii_lowercase() && !matches!(b0, b'v' | b'x' | b'q') {
                let s_opts = self.scheme_single_onsets(b0);
                if !s_opts.is_empty() {
                    let mut p1 = path.clone();
                    p1.push(MixedSlot::Onset {
                        start: pos,
                        end: pos + 1,
                        opts: s_opts,
                    });
                    queue.push_back((pos + 1, full_cnt, full_bytes, onset_cnt + 1, p1));
                }
                if pos + 2 <= raw_end {
                    let b1 = bytes[pos + 1];
                    if b1.is_ascii_lowercase() && !matches!(b1, b'v' | b'x' | b'q') {
                        let d_opts = self.scheme_digraph_onsets(&run[pos..pos + 2]);
                        if !d_opts.is_empty() {
                            let mut p2 = path.clone();
                            p2.push(MixedSlot::Onset {
                                start: pos,
                                end: pos + 2,
                                opts: d_opts.to_vec(),
                            });
                            queue.push_back((pos + 2, full_cnt, full_bytes, onset_cnt + 1, p2));
                        }
                    }
                }
            }
        }

        if mixed_paths.is_empty() {
            return Vec::new();
        }

        struct MixedProbe {
            code: String,
            constraints: Vec<Option<(String, ToneFilter)>>,
            abs_spans: Vec<(usize, usize)>,
            pen: f32,
            full_count: usize,
            full_bytes: usize,
            is_jp_last: bool,
        }

        let mut probes: Vec<MixedProbe> = Vec::new();
        for (path, full_count, full_bytes) in mixed_paths {
            let abs_spans: Vec<(usize, usize)> = path
                .iter()
                .map(|slot| match slot {
                    MixedSlot::Full { start, end, .. } | MixedSlot::Onset { start, end, .. } => {
                        (*start, *end)
                    }
                })
                .collect();
            let constraints: Vec<Option<(String, ToneFilter)>> = path
                .iter()
                .map(|slot| match slot {
                    MixedSlot::Full { base, tone, .. } => Some((base.clone(), *tone)),
                    MixedSlot::Onset { .. } => None,
                })
                .collect();
            let mut expanded: Vec<(String, f32, bool)> =
                vec![(String::with_capacity(path.len()), 0.0, false)];
            for slot in &path {
                let mut next_exp: Vec<(String, f32, bool)> = Vec::new();
                match slot {
                    MixedSlot::Full {
                        onset,
                        pen,
                        is_jp_last,
                        ..
                    } => {
                        for (prefix, cur_pen, cur_jp) in &expanded {
                            let mut s = prefix.clone();
                            s.push(*onset);
                            next_exp.push((s, *cur_pen + *pen, *cur_jp || *is_jp_last));
                        }
                    }
                    MixedSlot::Onset { opts, .. } => {
                        for (prefix, cur_pen, cur_jp) in &expanded {
                            for &(och, open, ojp) in opts {
                                let mut s = prefix.clone();
                                s.push(och);
                                next_exp.push((s, *cur_pen + open, *cur_jp || ojp));
                            }
                        }
                    }
                }
                next_exp.sort_by(|a, b| {
                    a.2.cmp(&b.2)
                        .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                });
                next_exp.truncate(24);
                expanded = next_exp;
                if expanded.is_empty() {
                    break;
                }
            }
            for (code, pen, jp) in expanded {
                probes.push(MixedProbe {
                    code,
                    constraints: constraints.clone(),
                    abs_spans: abs_spans.clone(),
                    pen,
                    full_count,
                    full_bytes,
                    is_jp_last: jp,
                });
            }
        }
        probes.sort_by(|a, b| {
            a.is_jp_last
                .cmp(&b.is_jp_last)
                .then_with(|| b.full_bytes.cmp(&a.full_bytes))
                .then_with(|| b.full_count.cmp(&a.full_count))
                .then_with(|| b.pen.partial_cmp(&a.pen).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.code.cmp(&b.code))
        });
        probes.truncate(MAX_MIXED_PROBES);

        let mut probes_by_code: HashMap<&str, Vec<usize>> = HashMap::new();
        for (idx, p) in probes.iter().enumerate() {
            probes_by_code.entry(p.code.as_str()).or_default().push(idx);
        }

        let mut by_word: HashMap<String, AnchorPhraseHit> = HashMap::new();
        let mut consider = |word: String,
                            bk: &str,
                            raw_prob: f32,
                            probe: &MixedProbe,
                            is_user_unigram: bool| {
            let slot_bases: Vec<String> = bk.split('-').map(str::to_string).collect();
            if slot_bases.len() != probe.constraints.len() || word.chars().count() != slot_bases.len() {
                return;
            }
            let mut has_tone_constraint = false;
            for (sb, req) in slot_bases.iter().zip(probe.constraints.iter()) {
                if let Some((req_base, req_tone)) = req {
                    if sb != req_base {
                        return;
                    }
                    if !matches!(req_tone, ToneFilter::Any) {
                        has_tone_constraint = true;
                    }
                }
            }
            if has_tone_constraint {
                let specs: Vec<(&str, ToneFilter)> = slot_bases
                    .iter()
                    .zip(probe.constraints.iter())
                    .map(|(sb, req)| {
                        let tf = req.as_ref().map(|(_, t)| *t).unwrap_or(ToneFilter::Any);
                        (sb.as_str(), tf)
                    })
                    .collect();
                if !phrase_matches_tone_filters(lexicon, &word, &specs, true) {
                    return;
                }
            }
            let canonical_q = format!("{CANTONESE_KEY_PREFIX}{bk}");
            if user_cache
                .exclusions
                .contains(&(canonical_q.clone(), word.clone()))
            {
                return;
            }
            let eff_score = raw_prob + probe.pen + 0.35 * (probe.full_count as f32);
            let cand = AnchorPhraseHit {
                text: word.clone(),
                qstring: canonical_q,
                slot_bases,
                slot_raw_spans: probe.abs_spans.clone(),
                score: eff_score,
                is_jp_last: probe.is_jp_last,
                is_user_unigram,
                use_count: 0,
                last_seq: 0,
            };
            by_word
                .entry(word)
                .and_modify(|cur| {
                    let better = (!cand.is_jp_last && cur.is_jp_last)
                        || (cand.is_jp_last == cur.is_jp_last
                            && (cand.is_user_unigram && !cur.is_user_unigram
                                || (cand.is_user_unigram == cur.is_user_unigram
                                    && cand.score > cur.score)));
                    if better {
                        *cur = cand.clone();
                    }
                })
                .or_insert(cand);
        };

        // 1. Live user-defined multi-syllable `@C:<bk>` phrases in `user_cache.unigrams`.
        for (qstr, entries) in user_cache
            .unigrams
            .range(CANTONESE_KEY_PREFIX.to_string()..)
            .take_while(|(k, _)| k.starts_with(CANTONESE_KEY_PREFIX))
        {
            if qstr.starts_with("@C:@ny:") {
                continue;
            }
            let bk = &qstr[CANTONESE_KEY_PREFIX.len()..];
            if !bk.contains('-') {
                continue;
            }
            let base_refs: Vec<&str> = bk.split('-').collect();
            let Some(code) = jyutping_bases_to_onset_code(&base_refs) else {
                continue;
            };
            let Some(pidxs) = probes_by_code.get(code.as_str()) else {
                continue;
            };
            for &pidx in pidxs {
                let probe = &probes[pidx];
                for (word, prob, _) in entries {
                    consider(word.clone(), bk, prob.max(-0.05), probe, true);
                }
            }
        }

        // 2. Cooked `@CI:<onset_code>` entries in KLM / `KeyKey.db`.
        for (code, pidxs) in &probes_by_code {
            let ci_key = format!("{CANTONESE_ANCHOR_PREFIX}{code}");
            for hit in lexicon.find_unigrams(&ci_key) {
                let Some((word, bk)) = hit.value.split_once('\t') else {
                    continue;
                };
                if word.is_empty() || bk.is_empty() {
                    continue;
                }
                for &pidx in pidxs {
                    consider(word.to_string(), bk, hit.log_prob, &probes[pidx], false);
                }
            }
        }

        if by_word.is_empty() {
            return Vec::new();
        }
        let has_non_jp = by_word.values().any(|c| !c.is_jp_last);
        let mut list: Vec<AnchorPhraseHit> = by_word
            .into_values()
            .map(|mut c| {
                if self.use_dynamic_frequency && !(has_non_jp && c.is_jp_last) {
                    let (uc, ls) = self.candidate_freq_stats(user_cache, &c.qstring, &c.text);
                    c.use_count = uc;
                    c.last_seq = ls;
                }
                c
            })
            .collect();

        list.sort_by(|a, b| {
            a.is_jp_last
                .cmp(&b.is_jp_last)
                .then_with(|| b.is_user_unigram.cmp(&a.is_user_unigram))
                .then_with(|| (b.use_count > 0).cmp(&(a.use_count > 0)))
                .then_with(|| b.last_seq.cmp(&a.last_seq))
                .then_with(|| b.use_count.cmp(&a.use_count))
                .then_with(|| {
                    b.score
                        .partial_cmp(&a.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.text.cmp(&b.text))
        });
        list.truncate(cap);
        list
    }

    fn decode_phonetic_run(
        &self,
        eidx: usize,
        run: &str,
        bos_prev_text: &str,
        bos_prev_backoff: f32,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> Vec<DecodedCantoneseSegment> {
        let n = run.len();
        if n == 0 {
            return Vec::new();
        }
        let bytes = run.as_bytes();
        let syl_edges = self.build_syllable_dag(eidx, run);
        let mut prefix_cache: HashMap<usize, Vec<(String, bool)>> = HashMap::new();

        #[derive(Clone)]
        struct DagNode {
            start: usize,
            end: usize,
            qstring: String,
            text: String,
            log_prob: f32,
            backoff: f32,
            bonus: f32,
            is_incomplete: bool,
            is_abbrev: bool,
            is_colliding_jp: bool,
            slot_bases: Vec<String>,
            slot_raw_spans: Vec<(usize, usize)>,
            first_edge: Option<SylEdge>,
            last_edge: Option<SylEdge>,
        }

        let mut nodes_by_end: Vec<Vec<DagNode>> = vec![Vec::new(); n + 1];

        // 1. Apostrophe skip edges (`'`) cost 0 and emit empty text.
        for i in 0..n {
            if bytes[i] == b'\'' {
                nodes_by_end[i + 1].push(DagNode {
                    start: i,
                    end: i + 1,
                    qstring: String::new(),
                    text: String::new(),
                    log_prob: 0.0,
                    backoff: 0.0,
                    bonus: 0.0,
                    is_incomplete: false,
                    is_abbrev: false,
                    is_colliding_jp: false,
                    slot_bases: Vec::new(),
                    slot_raw_spans: Vec::new(),
                    first_edge: None,
                    last_edge: None,
                });
            }
        }

        // Helper: collect phrase paths of length 1..=MAX_PHRASE_LEN starting at byte offset `start`.
        for start in 0..n {
            if bytes[start] == b'\'' {
                continue;
            }

            // 2a. Enumerate 1..=MAX_PHRASE_LEN consecutive syllable paths from `start` using
            // dual FIFO queues so zero-penalty exact paths are always explored through span 6
            // without being pruned at span 3 or starved by fuzzy-expanded branches.
            let mut exact_queue: VecDeque<(usize, Vec<SylEdge>)> = VecDeque::new();
            let mut fuzzy_queue: VecDeque<(usize, Vec<SylEdge>)> = VecDeque::new();
            let edge_is_clean = |e: &SylEdge| -> bool {
                if self.scheme == CantoneseScheme::NewYale {
                    !e.is_fuzzy && !e.is_jyutping_last
                } else {
                    e.fuzzy_penalty == 0.0
                }
            };
            for e in &syl_edges[start] {
                if edge_is_clean(e) {
                    exact_queue.push_back((e.end, vec![e.clone()]));
                } else {
                    fuzzy_queue.push_back((e.end, vec![e.clone()]));
                }
            }

            let mut expanded_paths = 0usize;
            const MAX_PATHS_PER_START: usize = 128;

            while let Some((cur_end, path)) = exact_queue
                .pop_front()
                .or_else(|| fuzzy_queue.pop_front())
            {
                expanded_paths += 1;
                if expanded_paths > MAX_PATHS_PER_START {
                    break;
                }
                let span = path.len();
                let mut qstring = String::from(CANTONESE_KEY_PREFIX);
                let mut fuzzy_sum = 0.0f32;
                let mut specs: Vec<(&str, ToneFilter)> = Vec::with_capacity(span);
                let mut slot_bases: Vec<String> = Vec::with_capacity(span);
                let mut slot_raw_spans: Vec<(usize, usize)> = Vec::with_capacity(span);

                for (idx, e) in path.iter().enumerate() {
                    if idx > 0 {
                        qstring.push('-');
                    }
                    qstring.push_str(&e.base);
                    fuzzy_sum += e.fuzzy_penalty;
                    specs.push((e.base.as_str(), e.tone));
                    slot_bases.push(e.base.clone());
                    slot_raw_spans.push((e.start, e.end));
                }

                // Match a user pin ONLY when the phonetic path has the same syllable count as
                // `pin.text` (so a 1-char pin like `奇` on `kei` cannot attach to a 2-syllable
                // split like `ke-i` and corrupt `slot_raw_spans` alignment for following slots).
                let pin_match = self.pins.iter().find(|p| {
                    p.entry_idx == eidx
                        && p.raw_start == start
                        && p.raw_end == cur_end
                        && p.text.chars().count() == span
                });

                let cands = self.query_cantonese_span(
                    &qstring,
                    &specs,
                    span,
                    pin_match.map(|p| p.text.as_str()),
                    lexicon,
                    user_cache,
                    if span == 1 { 12 } else { 6 },
                );

                let has_phrase_hit = !cands.is_empty();
                let top_freq = self.top_user_freq_candidate(user_cache, &qstring);
                let user_override = if self.use_dynamic_frequency {
                    top_freq.or_else(|| user_cache.overrides.get(&qstring).map(|s| s.as_str()))
                } else {
                    None
                };

                let mut split_penalty = 0.0f32;
                for w in path.windows(2) {
                    if self.is_unseparated_ambiguous_split(
                        eidx,
                        run,
                        &w[0],
                        &w[1],
                        &syl_edges,
                        lexicon,
                        user_cache,
                    ) {
                        split_penalty += UNSEPARATED_SYLLABLE_SPLIT_PENALTY;
                    }
                }
                let first_edge = path.first().cloned();
                let last_edge = path.last().cloned();
                let path_has_colliding_jp_last = path.iter().any(|e| {
                    Self::edge_is_colliding_jyutping_last(e, &syl_edges, lexicon, user_cache)
                });
                let path_has_unique_jp_only = path.iter().any(|e| {
                    Self::edge_is_unique_jyutping_only(e, &syl_edges, lexicon, user_cache)
                });

                for (text, log_prob, backoff, _) in cands {
                    let is_pinned = pin_match.map(|p| p.text == text).unwrap_or(false);
                    let is_colliding_jp =
                        !is_pinned && path_has_colliding_jp_last && !path_has_unique_jp_only;
                    let eff_log_prob = if path_has_colliding_jp_last {
                        log_prob.min(-2.50)
                    } else {
                        log_prob
                    };
                    let mut bonus = fuzzy_sum + split_penalty + SYLLABLE_STEP_COST;
                    if span > 1 {
                        bonus += PHRASE_LENGTH_BONUS_PER_EXTRA_SLOT * ((span - 1) as f32);
                    }
                    if is_pinned {
                        bonus += PINNED_BONUS;
                    }
                    if self.use_dynamic_frequency && !path_has_colliding_jp_last {
                        let (use_count, _) =
                            self.candidate_freq_stats(user_cache, &qstring, &text);
                        let is_standalone_single = span == 1 && start == 0 && cur_end == n;
                        if use_count > 0 {
                            let scale = if span == 1 && !is_standalone_single {
                                0.55
                            } else {
                                0.75
                            };
                            let cap_b = if span == 1 && !is_standalone_single {
                                1.8
                            } else {
                                3.0
                            };
                            bonus += (scale * (1.0 + use_count as f32).ln()).min(cap_b);
                        }
                        if let Some(ov) = user_override {
                            if ov == text.as_str() {
                                if span > 1 || is_standalone_single {
                                    bonus += USER_OVERRIDE_BONUS;
                                } else {
                                    bonus += 1.0;
                                }
                            }
                        }
                    }
                    let path_has_1byte_cons = path
                        .iter()
                        .any(|e| e.end == e.start + 1 && matches!(bytes[e.start], b'd' | b'y'));
                    let covers_full_clause = (start == 0
                        || bytes[start - 1] == b'\''
                        || self.forced_breaks.contains(&(eidx, start))
                        || self
                            .pins
                            .iter()
                            .any(|p| p.entry_idx == eidx && p.raw_end == start))
                        && (cur_end == n
                            || bytes[cur_end] == b'\''
                            || self.forced_breaks.contains(&(eidx, cur_end))
                            || self
                                .pins
                                .iter()
                                .any(|p| p.entry_idx == eidx && p.raw_start == cur_end));
                    let is_1byte_cons_shorthand = (self.enable_mixed_phonological_abbreviations
                        || self.enable_phonological_abbreviations)
                        && !is_pinned
                        && n >= 2
                        && path_has_1byte_cons
                        && !(span >= 2 && covers_full_clause);
                    nodes_by_end[cur_end].push(DagNode {
                        start,
                        end: cur_end,
                        qstring: qstring.clone(),
                        text,
                        log_prob: eff_log_prob,
                        backoff,
                        bonus,
                        is_incomplete: false,
                        is_abbrev: is_1byte_cons_shorthand,
                        is_colliding_jp,
                        slot_bases: slot_bases.clone(),
                        slot_raw_spans: slot_raw_spans.clone(),
                        first_edge: first_edge.clone(),
                        last_edge: last_edge.clone(),
                    });
                }

                // Trailing partial-syllable phrase prediction (Gboard / Rime style: e.g.
                // `neih -> 你好`, `heungg`/`hoengg -> 香港`, `mgois -> 唔該晒`, `gwongdungw -> 廣東話`).
                // Skip emitting Viterbi preedit trailing predictions on colliding-Jyutping prefixes
                // (e.g. `janw`, `jiw`, `jig`) so inline preedit never flickers to colliding Jyutping;
                // those phrases remain available behind non-Jyutping candidates in the candidate panel.
                // Gate the fuzzy budget on non-Jyutping penalties so `-0.40`/`-0.50` non-fuzzy
                // unique-Jyutping paths (e.g. `zoengh`, `zoenghokj`) still predict live phrases.
                let non_jp_fuzzy_sum: f32 = path
                    .iter()
                    .map(|e| {
                        if e.is_jyutping_last && !e.is_fuzzy {
                            0.0
                        } else {
                            e.fuzzy_penalty
                        }
                    })
                    .sum();
                if (1..MAX_PHRASE_LEN).contains(&span)
                    && span <= 4
                    && split_penalty == 0.0
                    && (!path_has_colliding_jp_last || path_has_unique_jp_only)
                    && non_jp_fuzzy_sum >= CROSS_HABIT_FALLBACK_PENALTY - 0.01
                    && cur_end < n
                    && !self.forced_breaks.contains(&(eidx, cur_end))
                {
                    let last_syl_start = path.last().map(|e| e.start).unwrap_or(0);
                    let splits_attested_single = bytes[cur_end] != b'\''
                        && self.has_attested_single_syllable(
                            eidx,
                            run,
                            last_syl_start,
                            n,
                            &syl_edges,
                            lexicon,
                            user_cache,
                        );
                    let mut tail_start = cur_end;
                    if bytes[tail_start] == b'\'' {
                        tail_start += 1;
                    }
                    if !splits_attested_single
                        && tail_start < n
                        && (n - tail_start) <= 5
                        && !self.forced_breaks.contains(&(eidx, tail_start))
                        && !((tail_start + 1)..n).any(|b| self.forced_breaks.contains(&(eidx, b)))
                        && bytes[tail_start..n].iter().all(|b| b.is_ascii_lowercase())
                        && syl_edges[tail_start].iter().all(|e| e.end != n)
                    {
                        let tail = &run[tail_start..n];
                        let bases = prefix_cache.entry(tail_start).or_insert_with(|| {
                            self.complete_scheme_prefix_to_jyutping_bases(tail, lexicon, 128)
                        });
                        let has_non_jp_tail = bases.iter().any(|(_, jp)| !*jp);
                        let mut found_non_jp_ext = false;
                        for (b_last, tail_is_jp_last) in bases.iter() {
                            let mut q_ext = String::with_capacity(qstring.len() + 1 + b_last.len());
                            q_ext.push_str(&qstring);
                            q_ext.push('-');
                            q_ext.push_str(b_last);
                            if !lexicon.has_unigrams(&q_ext)
                                && !user_cache.unigrams.contains_key(&q_ext)
                            {
                                continue;
                            }
                            let mut specs_ext = specs.clone();
                            specs_ext.push((b_last.as_str(), ToneFilter::Any));
                            let ext_cands = self.query_cantonese_span(
                                &q_ext,
                                &specs_ext,
                                span + 1,
                                None,
                                lexicon,
                                user_cache,
                                4,
                            );
                            if ext_cands.is_empty() {
                                continue;
                            }
                            if !*tail_is_jp_last {
                                found_non_jp_ext = true;
                            }
                            let tail_collides = *tail_is_jp_last && found_non_jp_ext;
                            let tail_unique_jp = *tail_is_jp_last && !has_non_jp_tail;
                            let is_colliding_jp =
                                tail_collides && !(path_has_unique_jp_only || tail_unique_jp);
                            let jp_tail_pen = if *tail_is_jp_last {
                                JYUTPING_LAST_SYL_PENALTY
                            } else {
                                0.0
                            };
                            let mut ext_bases = slot_bases.clone();
                            ext_bases.push(b_last.clone());
                            let mut ext_spans = slot_raw_spans.clone();
                            ext_spans.push((tail_start, n));
                            for (text, log_prob, backoff, _) in ext_cands {
                                let eff_log_prob = if is_colliding_jp {
                                    log_prob.min(-2.50)
                                } else {
                                    log_prob
                                };
                                let bonus = fuzzy_sum
                                    + jp_tail_pen
                                    + SYLLABLE_STEP_COST
                                    + TRAILING_PREFIX_PHRASE_PENALTY
                                    + PHRASE_LENGTH_BONUS_PER_EXTRA_SLOT * (span as f32);
                                nodes_by_end[n].push(DagNode {
                                    start,
                                    end: n,
                                    qstring: q_ext.clone(),
                                    text,
                                    log_prob: eff_log_prob,
                                    backoff,
                                    bonus,
                                    is_incomplete: false,
                                    is_abbrev: false,
                                    is_colliding_jp,
                                    slot_bases: ext_bases.clone(),
                                    slot_raw_spans: ext_spans.clone(),
                                    first_edge: first_edge.clone(),
                                    last_edge: None,
                                });
                            }
                        }
                    }
                }

                // Extend path to span + 1 if within bounds and not crossing a forced break.
                // Exact paths (`fuzzy_sum == 0.0`) always extend through `MAX_PHRASE_LEN` (6)
                // so 4–6 syllable idioms and `Ctrl+4..6` user phrases whose 3-char prefix is not
                // a standalone phrase are always reachable.
                if span < MAX_PHRASE_LEN && cur_end < n {
                    let mut next_start = cur_end;
                    if bytes[next_start] == b'\'' {
                        next_start += 1;
                    }
                    let blocked = self.forced_breaks.contains(&(eidx, cur_end))
                        || self.forced_breaks.contains(&(eidx, next_start));
                    let is_exact = path.iter().all(|e| edge_is_clean(e));
                    if !blocked && next_start < n && (is_exact || span <= 3 || has_phrase_hit) {
                        let fuzzy_budget = if self.scheme == CantoneseScheme::NewYale {
                            NEWYALE_DAG_FUZZY_BUDGET
                        } else {
                            NON_NEWYALE_DAG_FUZZY_BUDGET
                        };
                        for ne in &syl_edges[next_start] {
                            // Keep fuzzy budget tight on long paths to stay sub-millisecond.
                            let next_fuzzy = fuzzy_sum + ne.fuzzy_penalty;
                            if next_fuzzy < fuzzy_budget {
                                continue;
                            }
                            let mut next_path = path.clone();
                            next_path.push(ne.clone());
                            if is_exact && edge_is_clean(ne) {
                                exact_queue.push_back((ne.end, next_path));
                            } else {
                                fuzzy_queue.push_back((ne.end, next_path));
                            }
                        }
                    }
                }
            }

            // 2b. Trailing incomplete syllable preview at end of run (`start..n`), e.g. `"h"`, `"heun"`, `"g"`.
            // Skip emitting a raw ASCII preview when `start..n` already has a complete decoded node
            // (so rare attested single chars like `jaang -> 𨅝` at `-9.80` never lose to raw `"jaang"` at `-8.50`).
            let tail = &run[start..n];
            let has_interior_break =
                ((start + 1)..n).any(|b| self.forced_breaks.contains(&(eidx, b)));
            let has_complete_span = nodes_by_end[n]
                .iter()
                .any(|nd| nd.start == start && !nd.is_incomplete);
            if !has_interior_break
                && !has_complete_span
                && !tail.contains('\'')
                && tail.len() <= MAX_SYLLABLE_BYTES
            {
                if is_valid_cantonese_prefix(self.scheme, tail) {
                    nodes_by_end[n].push(DagNode {
                        start,
                        end: n,
                        qstring: String::new(),
                        text: tail.to_string(),
                        log_prob: INCOMPLETE_PREFIX_SCORE,
                        backoff: UNK_BACKOFF,
                        bonus: 0.0,
                        is_incomplete: true,
                        is_abbrev: false,
                        is_colliding_jp: false,
                        slot_bases: vec![String::new()],
                        slot_raw_spans: vec![(start, n)],
                        first_edge: None,
                        last_edge: None,
                    });
                }
            }

            // 2d. Fallback single-byte raw escape so the DP graph is ALWAYS connected even on nonsense letters like `q`/`v`/`x`.
            nodes_by_end[start + 1].push(DagNode {
                start,
                end: start + 1,
                qstring: String::new(),
                text: run[start..start + 1].to_string(),
                log_prob: UNK_SYLLABLE_SCORE,
                backoff: UNK_BACKOFF,
                bonus: -4.0,
                is_incomplete: true,
                is_abbrev: false,
                is_colliding_jp: false,
                slot_bases: vec![String::new()],
                slot_raw_spans: vec![(start, start + 1)],
                first_edge: None,
                last_edge: None,
            });
        }

        // 2e. Graph-disqualified scheme-native `@CI:` phonological initial abbreviations
        //     (`mgs -> 唔該晒`, `jhy -> 張學友`, `gdw/gwdw -> 廣東話`, `f'u'k -> 返屋企`) and
        //     independent opt-in mixed full+onset abbreviations (`dunglc`/`dlcha -> 凍檸茶`,
        //     `gwongdw -> 廣東話`, `sfaan -> 食飯`) on clean clause/pin/delimiter boundaries.
        //     Strictly carries `is_abbrev = true` so any complete full-syllable or trailing-prefix
        //     decode always wins preedit, while `!is_incomplete` beats raw incomplete ASCII.
        if self.enable_phonological_abbreviations || self.enable_mixed_phonological_abbreviations {
            let mut clause_bounds: Vec<usize> = vec![0, n];
            for &(pe, pb) in &self.forced_breaks {
                if pe == eidx && pb > 0 && pb < n {
                    clause_bounds.push(pb);
                }
            }
            for p in &self.pins {
                if p.entry_idx == eidx {
                    if p.raw_start > 0 && p.raw_start < n {
                        clause_bounds.push(p.raw_start);
                    }
                    if p.raw_end > 0 && p.raw_end < n {
                        clause_bounds.push(p.raw_end);
                    }
                }
            }
            clause_bounds.sort_unstable();
            clause_bounds.dedup();

            let mut abbrev_spans: Vec<(usize, usize)> = Vec::new();
            let mut push_abbrev_span = |s: usize, e: usize| {
                if e > s + 1 && !abbrev_spans.contains(&(s, e)) {
                    abbrev_spans.push((s, e));
                }
            };
            for w in clause_bounds.windows(2) {
                let mut cs = w[0];
                let mut ce = w[1];
                while cs < ce && bytes[cs] == b'\'' {
                    cs += 1;
                }
                while ce > cs && bytes[ce - 1] == b'\'' {
                    ce -= 1;
                }
                if ce <= cs + 1 {
                    continue;
                }
                push_abbrev_span(cs, ce);
                if run[cs..ce].contains('\'') {
                    let mut sub_s = cs;
                    while sub_s < ce {
                        while sub_s < ce && bytes[sub_s] == b'\'' {
                            sub_s += 1;
                        }
                        if sub_s >= ce {
                            break;
                        }
                        let mut sub_e = sub_s;
                        while sub_e < ce && bytes[sub_e] != b'\'' {
                            sub_e += 1;
                        }
                        push_abbrev_span(sub_s, sub_e);
                        sub_s = sub_e + 1;
                    }
                }
            }

            let mut push_abbrev_hits = |cs: usize, ce: usize, hits: Vec<AnchorPhraseHit>, base_pen: f32| {
                let mut pushed_clean = false;
                let mut pushed_jp = false;
                for h in hits {
                    if !h.is_jp_last && pushed_clean {
                        continue;
                    }
                    if h.is_jp_last && pushed_jp {
                        continue;
                    }
                    let eff_lp = if h.is_jp_last {
                        h.score.min(-2.50)
                    } else if h.is_user_unigram || h.use_count > 0 {
                        (h.score + 0.80).clamp(-4.50, -0.50)
                    } else {
                        h.score.clamp(-7.50, -1.00)
                    };
                    let bonus = base_pen
                        + if h.is_jp_last {
                            JYUTPING_LAST_SYL_PENALTY
                        } else {
                            0.0
                        };
                    nodes_by_end[ce].push(DagNode {
                        start: cs,
                        end: ce,
                        qstring: h.qstring,
                        text: h.text,
                        log_prob: eff_lp,
                        backoff: -0.25,
                        bonus,
                        is_incomplete: false,
                        is_abbrev: true,
                        is_colliding_jp: h.is_jp_last,
                        slot_bases: h.slot_bases,
                        slot_raw_spans: h.slot_raw_spans,
                        first_edge: None,
                        last_edge: None,
                    });
                    if h.is_jp_last {
                        pushed_jp = true;
                    } else {
                        pushed_clean = true;
                    }
                    if pushed_clean && pushed_jp {
                        break;
                    }
                }
            };

            for (cs, ce) in abbrev_spans {
                if self.enable_mixed_phonological_abbreviations {
                    let mixed_hits = self.query_cantonese_mixed_span(
                        eidx,
                        run,
                        cs,
                        ce,
                        &syl_edges,
                        lexicon,
                        user_cache,
                        8,
                    );
                    push_abbrev_hits(cs, ce, mixed_hits, MIXED_ABBREV_DAG_NODE_PENALTY);
                }
                if self.enable_phonological_abbreviations {
                    let hits = self.query_cantonese_anchor_span(
                        eidx,
                        run,
                        cs,
                        ce,
                        &syl_edges,
                        lexicon,
                        user_cache,
                        8,
                    );
                    push_abbrev_hits(cs, ce, hits, ABBREV_DAG_NODE_PENALTY);
                }
            }
        }

        // In `CantoneseScheme::NewYale`, align standalone single-key preedit preview (`0..n`)
        // with the exact vendored `Generic-NewYale-cin` table (lazy-loaded only during active typing)
        // whenever no full-run multi-syllable phrase spans `0..n`.
        if self.scheme == CantoneseScheme::NewYale
            && n <= 12
            && run.bytes().all(|b| b.is_ascii_lowercase())
            && !(1..n).any(|b| self.forced_breaks.contains(&(eidx, b)))
            && lexicon.has_system_cin("Generic-NewYale-cin")
        {
            let has_full_multi = nodes_by_end[n].iter().any(|nd| {
                nd.start == 0
                    && nd.end == n
                    && !nd.is_incomplete
                    && !nd.is_abbrev
                    && nd.slot_bases.len() >= 2
                    && nd.bonus > UNSEPARATED_SYLLABLE_SPLIT_PENALTY * 0.5
            });
            if !has_full_multi {
                if let Some(ny) = lexicon.system_cin("Generic-NewYale-cin") {
                    if let Some(ny_chars) = ny.entries.get(run) {
                        let ny_fallback_q = format!("{CANTONESE_KEY_PREFIX}@ny:{run}");
                        let has_non_jp = syl_edges[0]
                            .iter()
                            .any(|e| e.end == n && !e.is_jyutping_last);
                        let resolve_q_base_and_tier = |ch: &str| -> (String, String, bool) {
                            let rds = lookup_cantonese_readings(lexicon, ch);
                            for e in &syl_edges[0] {
                                if e.end == n
                                    && !e.is_jyutping_last
                                    && rds.iter().any(|r| {
                                        split_jyutping_syllable(r)
                                            .map(|(b, _)| b == e.base)
                                            .unwrap_or(false)
                                    })
                                {
                                    return (
                                        format!("{CANTONESE_KEY_PREFIX}{}", e.base),
                                        e.base.clone(),
                                        false,
                                    );
                                }
                            }
                            for e in &syl_edges[0] {
                                if e.end == n
                                    && e.is_jyutping_last
                                    && rds.iter().any(|r| {
                                        split_jyutping_syllable(r)
                                            .map(|(b, _)| b == e.base)
                                            .unwrap_or(false)
                                    })
                                {
                                    return (
                                        format!("{CANTONESE_KEY_PREFIX}{}", e.base),
                                        e.base.clone(),
                                        true,
                                    );
                                }
                            }
                            (ny_fallback_q.clone(), String::new(), false)
                        };
                        let mut best_pick: Option<(String, String, String, bool, i64, i64, usize)> =
                            None;
                        for (idx, ch) in ny_chars.iter().take(64).enumerate() {
                            let (qstr, base, is_jp_last) = resolve_q_base_and_tier(ch);
                            if user_cache.exclusions.contains(&(qstr.clone(), ch.clone()))
                                || user_cache
                                    .exclusions
                                    .contains(&(ny_fallback_q.clone(), ch.clone()))
                            {
                                continue;
                            }
                            let (uc, ls) = if self.use_dynamic_frequency
                                && !(has_non_jp && is_jp_last)
                            {
                                self.candidate_freq_stats(user_cache, &qstr, ch)
                            } else {
                                (0, 0)
                            };
                            let better = match &best_pick {
                                None => true,
                                Some((_, _, _, b_jp, b_uc, b_ls, b_idx)) => {
                                    (!is_jp_last, uc > 0, uc, ls, std::cmp::Reverse(idx))
                                        > (!*b_jp, *b_uc > 0, *b_uc, *b_ls, std::cmp::Reverse(*b_idx))
                                }
                            };
                            if better {
                                best_pick =
                                    Some((ch.clone(), qstr, base, is_jp_last, uc, ls, idx));
                                if !self.use_dynamic_frequency && !is_jp_last {
                                    break;
                                }
                            }
                        }
                        if let Some((top_ch, top_q, top_base, top_is_jp_last, _, _, _)) = best_pick
                        {
                            let edge = SylEdge {
                                start: 0,
                                end: n,
                                base: top_base.clone(),
                                tone: ToneFilter::Any,
                                fuzzy_penalty: 0.0,
                                is_fuzzy: false,
                                is_jyutping_last: top_is_jp_last,
                            };
                            nodes_by_end[n].push(DagNode {
                                start: 0,
                                end: n,
                                qstring: top_q,
                                text: top_ch,
                                log_prob: -1.95,
                                backoff: -0.30,
                                bonus: SYLLABLE_STEP_COST,
                                is_incomplete: false,
                                is_abbrev: false,
                                is_colliding_jp: has_non_jp && top_is_jp_last,
                                slot_bases: vec![top_base],
                                slot_raw_spans: vec![(0, n)],
                                first_edge: Some(edge.clone()),
                                last_edge: Some(edge),
                            });
                        }
                    }
                }
            }
        }

        // Ensure every explicit user pin (including `@CI:` anchors, trailing-prefix phrases,
        // incomplete prefix completions like `h` -> `香`, or rare homophones below the unpinned
        // shortlist cap) has a dedicated pinned Viterbi node with exact slot metadata intact.
        for pin in &self.pins {
            if pin.entry_idx != eidx || pin.raw_start >= pin.raw_end || pin.raw_end > n {
                continue;
            }
            let mut already = false;
            for nd in &mut nodes_by_end[pin.raw_end] {
                if nd.start == pin.raw_start
                    && nd.end == pin.raw_end
                    && nd.text == pin.text
                    && !nd.is_incomplete
                {
                    if nd.bonus < PINNED_BONUS * 0.5 {
                        nd.bonus += PINNED_BONUS;
                    }
                    nd.is_abbrev = false;
                    nd.is_colliding_jp = false;
                    already = true;
                }
            }
            if !already {
                let ch_cnt = pin.text.chars().count().max(1);
                let len = pin.raw_end - pin.raw_start;
                let spans_valid = pin.slot_raw_spans.len() == ch_cnt
                    && pin.slot_raw_spans.first().map(|x| x.0) == Some(pin.raw_start)
                    && pin.slot_raw_spans.last().map(|x| x.1) == Some(pin.raw_end)
                    && pin
                        .slot_raw_spans
                        .iter()
                        .all(|&(s, e)| s < e && s >= pin.raw_start && e <= pin.raw_end)
                    && pin.slot_raw_spans.windows(2).all(|w| w[0].1 <= w[1].0);
                let slot_raw_spans = if spans_valid {
                    pin.slot_raw_spans.clone()
                } else {
                    (0..ch_cnt)
                        .map(|k| {
                            (
                                pin.raw_start + (k * len) / ch_cnt,
                                pin.raw_start + ((k + 1) * len) / ch_cnt,
                            )
                        })
                        .collect()
                };
                let slot_bases = if pin.slot_bases.len() == ch_cnt {
                    pin.slot_bases.clone()
                } else {
                    vec![String::new(); ch_cnt]
                };
                nodes_by_end[pin.raw_end].push(DagNode {
                    start: pin.raw_start,
                    end: pin.raw_end,
                    qstring: pin.qstring.clone(),
                    text: pin.text.clone(),
                    log_prob: -0.01,
                    backoff: 0.0,
                    bonus: PINNED_BONUS,
                    is_incomplete: false,
                    is_abbrev: false,
                    is_colliding_jp: false,
                    slot_bases,
                    slot_raw_spans,
                    first_edge: None,
                    last_edge: None,
                });
            }
        }

        // Enforce active user pins as hard non-crossing Viterbi boundaries so unpinned
        // trailing-prefix or multi-syllable nodes (e.g. `3..7` `"陰枝"` with `is_incomplete = false`)
        // can never cross or override an explicit user pin (e.g. `0..6` `"讀音"` followed by
        // incomplete `6..7` `"j"`). Because `self.pins` is pairwise disjoint, every active pin
        // is guaranteed present above, and every unpinned byte has a `start..start+1` fallback
        // node, `dp[n]` remains strictly connected.
        let active_pins: Vec<&CantonesePin> = self
            .pins
            .iter()
            .filter(|p| p.entry_idx == eidx && p.raw_start < p.raw_end && p.raw_end <= n)
            .collect();
        if !active_pins.is_empty() {
            for end_nodes in nodes_by_end.iter_mut().skip(1) {
                end_nodes.retain(|nd| {
                    active_pins.iter().all(|pin| {
                        if nd.end <= pin.raw_start || nd.start >= pin.raw_end {
                            true
                        } else {
                            nd.start == pin.raw_start
                                && nd.end == pin.raw_end
                                && nd.text == pin.text
                                && !nd.is_incomplete
                        }
                    })
                });
            }
        }

        // Prune nodes per `end` position to keep Viterbi sub-millisecond while preventing
        // colliding-Jyutping or `@CI:` abbreviation nodes from evicting/shadowing non-colliding
        // full-syllable nodes.
        for end_nodes in nodes_by_end.iter_mut().skip(1) {
            end_nodes.sort_by(|a, b| {
                a.is_incomplete
                    .cmp(&b.is_incomplete)
                    .then_with(|| a.is_abbrev.cmp(&b.is_abbrev))
                    .then_with(|| a.is_colliding_jp.cmp(&b.is_colliding_jp))
                    .then_with(|| {
                        (b.log_prob + b.bonus)
                            .partial_cmp(&(a.log_prob + a.bonus))
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.text.cmp(&b.text))
            });
            // Deduplicate identical (start, end, text) keeping best non-abbrev/non-colliding tier,
            // preserving top node per `(start, is_non_fuzzy_single, is_abbrev, !is_colliding_jp)`
            // plus trailing/single-byte incomplete connectivity nodes.
            let mut kept: Vec<DagNode> = Vec::with_capacity(end_nodes.len().min(32));
            let mut seen_start_kinds: HashSet<(usize, bool, bool, bool)> = HashSet::new();
            for node in end_nodes.drain(..) {
                if kept
                    .iter()
                    .any(|k| k.start == node.start && k.end == node.end && k.text == node.text)
                {
                    continue;
                }
                let is_non_fuzzy_single = node
                    .first_edge
                    .as_ref()
                    .map(|e| e.start == node.start && e.end == node.end && !e.is_fuzzy)
                    .unwrap_or(false);
                let kind_key = (
                    node.start,
                    is_non_fuzzy_single,
                    node.is_abbrev,
                    !node.is_colliding_jp,
                );
                let is_first_for_kind = !seen_start_kinds.contains(&kind_key);
                let keep_incomplete_conn =
                    node.is_incomplete && (node.end == n || node.start + 1 == node.end);
                if kept.len() < 28 || (is_first_for_kind && !node.is_incomplete) || keep_incomplete_conn {
                    seen_start_kinds.insert(kind_key);
                    kept.push(node);
                }
            }
            *end_nodes = kept;
        }

        // 3. 2-Slot Lexicographic Viterbi DP over byte positions `0..=n`:
        //    - Slot 0 (`clean_*`): best path using ZERO `is_colliding_jp` nodes
        //    - Slot 1 (`any_*`):   best path overall (allowing `is_colliding_jp` nodes)
        //    Within each slot, paths are strictly ordered by `(!has_incomplete, !has_abbrev, score)`,
        //    so complete non-abbrev full-syllable / trailing-prefix decodes unconditionally outrank
        //    `@CI:` abbreviations regardless of log10 probability gaps, while complete `@CI:` still
        //    unconditionally outranks raw incomplete ASCII.
        #[derive(Clone, Copy)]
        struct DpCell {
            clean_score: f32,
            clean_has_incomplete: bool,
            clean_has_abbrev: bool,
            clean_prev_end: usize,
            clean_prev_idx: usize,
            any_score: f32,
            any_has_incomplete: bool,
            any_has_abbrev: bool,
            any_prev_end: usize,
            any_prev_idx: usize,
            any_prev_used_clean: bool,
        }

        let is_better_path = |cand_inc: bool,
                              cand_abbr: bool,
                              cand_sc: f32,
                              best_inc: bool,
                              best_abbr: bool,
                              best_sc: f32|
         -> bool {
            if !best_sc.is_finite() {
                return cand_sc.is_finite();
            }
            if cand_inc != best_inc {
                return !cand_inc;
            }
            if cand_abbr != best_abbr {
                return !cand_abbr;
            }
            cand_sc > best_sc
        };

        let mut dp: Vec<Vec<DpCell>> = Vec::with_capacity(n + 1);
        dp.push(vec![DpCell {
            clean_score: 0.0,
            clean_has_incomplete: false,
            clean_has_abbrev: false,
            clean_prev_end: 0,
            clean_prev_idx: 0,
            any_score: 0.0,
            any_has_incomplete: false,
            any_has_abbrev: false,
            any_prev_end: 0,
            any_prev_idx: 0,
            any_prev_used_clean: true,
        }]);

        for end in 1..=n {
            let cur_nodes = &nodes_by_end[end];
            let mut row = Vec::with_capacity(cur_nodes.len());
            for node in cur_nodes {
                let mut best_clean_score = f32::NEG_INFINITY;
                let mut best_clean_inc = true;
                let mut best_clean_abbr = true;
                let mut best_clean_pe = 0usize;
                let mut best_clean_pi = 0usize;

                let mut best_any_score = f32::NEG_INFINITY;
                let mut best_any_inc = true;
                let mut best_any_abbr = true;
                let mut best_any_pe = 0usize;
                let mut best_any_pi = 0usize;
                let mut best_any_used_clean = true;

                if node.start == 0 {
                    let trans = if node.is_incomplete || node.qstring.is_empty() || node.is_colliding_jp
                    {
                        node.log_prob
                    } else {
                        lookup_cantonese_transition(
                            bos_prev_text,
                            bos_prev_backoff,
                            &node.qstring,
                            &node.text,
                            node.log_prob,
                            lexicon,
                            user_cache,
                        )
                    };
                    let sc = trans + node.bonus;
                    if !node.is_colliding_jp {
                        best_clean_score = sc;
                        best_clean_inc = node.is_incomplete;
                        best_clean_abbr = node.is_abbrev;
                    }
                    best_any_score = sc;
                    best_any_inc = node.is_incomplete;
                    best_any_abbr = node.is_abbrev;
                    best_any_used_clean = true;
                } else {
                    let prev_nodes = &nodes_by_end[node.start];
                    let prev_dp = &dp[node.start];
                    for (pi, pnode) in prev_nodes.iter().enumerate() {
                        let pcell = prev_dp[pi];
                        let has_clean_prev = pcell.clean_score.is_finite();
                        let has_any_prev = pcell.any_score.is_finite();
                        if !has_clean_prev && !has_any_prev {
                            continue;
                        }
                        let trans = if node.is_incomplete || node.qstring.is_empty() || pnode.text.is_empty() {
                            node.log_prob
                        } else if node.is_colliding_jp {
                            pnode.backoff + node.log_prob
                        } else {
                            lookup_cantonese_transition(
                                &pnode.text,
                                pnode.backoff,
                                &node.qstring,
                                &node.text,
                                node.log_prob,
                                lexicon,
                                user_cache,
                            )
                        };
                        let mut step_delta = trans + node.bonus;
                        if let (Some(pe), Some(ne)) = (&pnode.last_edge, &node.first_edge) {
                            if self.is_unseparated_ambiguous_split(
                                eidx,
                                run,
                                pe,
                                ne,
                                &syl_edges,
                                lexicon,
                                user_cache,
                            ) {
                                step_delta += UNSEPARATED_SYLLABLE_SPLIT_PENALTY;
                            }
                        }
                        if !node.is_colliding_jp && has_clean_prev {
                            let cand_clean = pcell.clean_score + step_delta;
                            let cand_inc = pcell.clean_has_incomplete || node.is_incomplete;
                            let cand_abbr = pcell.clean_has_abbrev || node.is_abbrev;
                            if is_better_path(
                                cand_inc,
                                cand_abbr,
                                cand_clean,
                                best_clean_inc,
                                best_clean_abbr,
                                best_clean_score,
                            ) {
                                best_clean_score = cand_clean;
                                best_clean_inc = cand_inc;
                                best_clean_abbr = cand_abbr;
                                best_clean_pe = node.start;
                                best_clean_pi = pi;
                            }
                        }
                        if has_clean_prev {
                            let cand = pcell.clean_score + step_delta;
                            let cand_inc = pcell.clean_has_incomplete || node.is_incomplete;
                            let cand_abbr = pcell.clean_has_abbrev || node.is_abbrev;
                            if is_better_path(
                                cand_inc,
                                cand_abbr,
                                cand,
                                best_any_inc,
                                best_any_abbr,
                                best_any_score,
                            ) {
                                best_any_score = cand;
                                best_any_inc = cand_inc;
                                best_any_abbr = cand_abbr;
                                best_any_pe = node.start;
                                best_any_pi = pi;
                                best_any_used_clean = true;
                            }
                        }
                        if has_any_prev {
                            let cand = pcell.any_score + step_delta;
                            let cand_inc = pcell.any_has_incomplete || node.is_incomplete;
                            let cand_abbr = pcell.any_has_abbrev || node.is_abbrev;
                            if is_better_path(
                                cand_inc,
                                cand_abbr,
                                cand,
                                best_any_inc,
                                best_any_abbr,
                                best_any_score,
                            ) {
                                best_any_score = cand;
                                best_any_inc = cand_inc;
                                best_any_abbr = cand_abbr;
                                best_any_pe = node.start;
                                best_any_pi = pi;
                                best_any_used_clean = false;
                            }
                        }
                    }
                }
                row.push(DpCell {
                    clean_score: best_clean_score,
                    clean_has_incomplete: best_clean_inc,
                    clean_has_abbrev: best_clean_abbr,
                    clean_prev_end: best_clean_pe,
                    clean_prev_idx: best_clean_pi,
                    any_score: best_any_score,
                    any_has_incomplete: best_any_inc,
                    any_has_abbrev: best_any_abbr,
                    any_prev_end: best_any_pe,
                    any_prev_idx: best_any_pi,
                    any_prev_used_clean: best_any_used_clean,
                });
            }
            dp.push(row);
        }

        // 4. Backtrack best path from `n` in strict 6-tier lexicographic order:
        //    (1) complete clean non-abbrev -> (2) complete any non-abbrev ->
        //    (3) complete clean abbrev -> (4) complete any abbrev ->
        //    (5) incomplete clean -> (6) incomplete any.
        let last_dp = &dp[n];
        if last_dp.is_empty() {
            return Vec::new();
        }
        let mut best_clean_full: Option<(usize, f32)> = None;
        let mut best_any_full: Option<(usize, f32)> = None;
        let mut best_clean_abbrev: Option<(usize, f32)> = None;
        let mut best_any_abbrev: Option<(usize, f32)> = None;
        let mut best_clean_incomplete: Option<(usize, bool, f32)> = None;
        let mut best_any_incomplete: Option<(usize, bool, f32)> = None;
        for (i, cell) in last_dp.iter().enumerate() {
            if cell.clean_score.is_finite() {
                if !cell.clean_has_incomplete {
                    if !cell.clean_has_abbrev {
                        if best_clean_full.map_or(true, |(_, sc)| cell.clean_score > sc) {
                            best_clean_full = Some((i, cell.clean_score));
                        }
                    } else if best_clean_abbrev.map_or(true, |(_, sc)| cell.clean_score > sc) {
                        best_clean_abbrev = Some((i, cell.clean_score));
                    }
                } else if best_clean_incomplete.map_or(true, |(_, abbr, sc)| {
                    is_better_path(true, cell.clean_has_abbrev, cell.clean_score, true, abbr, sc)
                }) {
                    best_clean_incomplete = Some((i, cell.clean_has_abbrev, cell.clean_score));
                }
            }
            if cell.any_score.is_finite() {
                if !cell.any_has_incomplete {
                    if !cell.any_has_abbrev {
                        if best_any_full.map_or(true, |(_, sc)| cell.any_score > sc) {
                            best_any_full = Some((i, cell.any_score));
                        }
                    } else if best_any_abbrev.map_or(true, |(_, sc)| cell.any_score > sc) {
                        best_any_abbrev = Some((i, cell.any_score));
                    }
                } else if best_any_incomplete.map_or(true, |(_, abbr, sc)| {
                    is_better_path(true, cell.any_has_abbrev, cell.any_score, true, abbr, sc)
                }) {
                    best_any_incomplete = Some((i, cell.any_has_abbrev, cell.any_score));
                }
            }
        }
        let (mut cur_idx, mut in_clean) = if let Some((i, _)) = best_clean_full {
            (i, true)
        } else if let Some((i, _)) = best_any_full {
            (i, false)
        } else if let Some((i, _)) = best_clean_abbrev {
            (i, true)
        } else if let Some((i, _)) = best_any_abbrev {
            (i, false)
        } else if let Some((i, _, _)) = best_clean_incomplete {
            (i, true)
        } else if let Some((i, _, _)) = best_any_incomplete {
            (i, false)
        } else {
            (0usize, false)
        };

        let mut rev = Vec::new();
        let mut cur_end = n;
        while cur_end > 0 {
            let node = &nodes_by_end[cur_end][cur_idx];
            if !node.text.is_empty() {
                rev.push(DecodedCantoneseSegment {
                    entry_idx: eidx,
                    raw_start: node.start,
                    raw_end: node.end,
                    start_slot: 0,
                    end_slot: 0,
                    qstring: node.qstring.clone(),
                    text: node.text.clone(),
                    backoff: node.backoff,
                    is_incomplete: node.is_incomplete,
                    is_literal: false,
                    is_punctuation: false,
                    slot_bases: node.slot_bases.clone(),
                    slot_raw_spans: node.slot_raw_spans.clone(),
                });
            }
            let cell = dp[cur_end][cur_idx];
            if in_clean {
                cur_end = cell.clean_prev_end;
                cur_idx = cell.clean_prev_idx;
            } else {
                cur_end = cell.any_prev_end;
                cur_idx = cell.any_prev_idx;
                in_clean = cell.any_prev_used_clean;
            }
        }
        rev.reverse();
        rev
    }

    #[allow(clippy::too_many_arguments)]
    fn query_cantonese_span(
        &self,
        qstring: &str,
        specs: &[(&str, ToneFilter)],
        span: usize,
        pinned_text: Option<&str>,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
        cap: usize,
    ) -> Vec<(String, f32, f32, Option<String>)> {
        let mut seen: HashMap<String, (f32, f32, Option<String>)> = HashMap::new();
        let active_single_tones: &[u8] = if span == 1 {
            match specs[0].1 {
                ToneFilter::Exact(1) => &[1],
                ToneFilter::Exact(2) => &[2],
                ToneFilter::Exact(3) => &[3],
                ToneFilter::Exact(4) => &[4],
                ToneFilter::Exact(5) => &[5],
                ToneFilter::Exact(6) => &[6],
                ToneFilter::LowRegister => &[4, 5, 6],
                ToneFilter::Any => &[1, 2, 3, 4, 5, 6],
                ToneFilter::Exact(_) => &[],
            }
        } else {
            &[]
        };

        // 1. User unigrams under base `@C:` key (boosted so user phrases beat system splits).
        if let Some(u_list) = user_cache.unigrams.get(qstring) {
            for (val, prob, back) in u_list {
                if user_cache
                    .exclusions
                    .contains(&(qstring.to_string(), val.clone()))
                {
                    continue;
                }
                if span == 1 && specs[0].1 != ToneFilter::Any {
                    let base = specs[0].0;
                    let all_tones_excluded = !active_single_tones.is_empty()
                        && active_single_tones.iter().all(|&t| {
                            let tk = format!("{CANTONESE_TONED_PREFIX}{base}{t}");
                            user_cache.exclusions.contains(&(tk, val.clone()))
                        });
                    if all_tones_excluded {
                        continue;
                    }
                }
                if !phrase_matches_tone_filters(lexicon, val, specs, false) {
                    continue;
                }
                let boosted = prob.max(-0.05);
                seen.entry(val.clone())
                    .and_modify(|e| {
                        if boosted > e.0 {
                            *e = (boosted, *back, None);
                        }
                    })
                    .or_insert((boosted, *back, None));
            }
        }

        // 1b. Single-syllable user unigrams saved directly under exact-tone `@CT:<base><tone>`.
        if span == 1 {
            let base = specs[0].0;
            for &t in active_single_tones {
                let tk = format!("{CANTONESE_TONED_PREFIX}{base}{t}");
                if let Some(u_list) = user_cache.unigrams.get(&tk) {
                    for (val, prob, back) in u_list {
                        if user_cache
                            .exclusions
                            .contains(&(qstring.to_string(), val.clone()))
                            || user_cache
                                .exclusions
                                .contains(&(tk.clone(), val.clone()))
                        {
                            continue;
                        }
                        let boosted = prob.max(-0.05);
                        seen.entry(val.clone())
                            .and_modify(|e| {
                                if boosted > e.0 {
                                    *e = (boosted, *back, Some(tk.clone()));
                                }
                            })
                            .or_insert_with(|| (boosted, *back, Some(tk.clone())));
                    }
                }
            }
        }

        // 2. Single-syllable toned lookup (`@CT:<base><tone>`) when ToneFilter is Exact or LowRegister.
        if span == 1 && specs[0].1 != ToneFilter::Any {
            let base = specs[0].0;
            for &t in active_single_tones {
                let tk = format!("{CANTONESE_TONED_PREFIX}{base}{t}");
                for hit in lexicon.find_unigrams(&tk) {
                    if user_cache
                        .exclusions
                        .contains(&(qstring.to_string(), hit.value.to_string()))
                        || user_cache
                            .exclusions
                            .contains(&(tk.clone(), hit.value.to_string()))
                    {
                        continue;
                    }
                    seen.entry(hit.value.to_string())
                        .and_modify(|e| {
                            if hit.log_prob > e.0 {
                                *e = (hit.log_prob, hit.backoff, Some(tk.clone()));
                            }
                        })
                        .or_insert_with(|| (hit.log_prob, hit.backoff, Some(tk.clone())));
                }
            }
        } else {
            // 3. Toneless `@C:` lookup (with `@CP:` / `@CR:` tone filter when any slot specifies tone/`-h`).
            let sys_hits = lexicon.find_unigrams(qstring);
            let filter_exclusions = if span >= 2 {
                true
            } else {
                let has_u = user_cache
                    .unigrams
                    .get(qstring)
                    .map(|l| {
                        l.iter()
                            .any(|(v, _, _)| !user_cache.exclusions.contains(&(qstring.to_string(), v.clone())))
                    })
                    .unwrap_or(false)
                    || !seen.is_empty();
                let has_s = sys_hits
                    .iter()
                    .any(|h| !user_cache.exclusions.contains(&(qstring.to_string(), h.value.to_string())));
                has_u || has_s
            };
            let mut added = 0usize;
            for hit in sys_hits {
                if filter_exclusions
                    && user_cache
                        .exclusions
                        .contains(&(qstring.to_string(), hit.value.to_string()))
                {
                    continue;
                }
                if !phrase_matches_tone_filters(lexicon, hit.value, specs, true) {
                    continue;
                }
                seen.entry(hit.value.to_string())
                    .and_modify(|e| {
                        if hit.log_prob > e.0 {
                            *e = (hit.log_prob, hit.backoff, None);
                        }
                    })
                    .or_insert((hit.log_prob, hit.backoff, None));
                added += 1;
                if added >= cap * 2 {
                    break;
                }
            }
        }

        if let Some(pt) = pinned_text {
            // Keep synthesized fallback pins below real lexicon unigrams so an attested reading
            // (e.g. `@C:kei` for `奇`) always beats a non-attested fuzzy reading, while
            // `PINNED_BONUS` (+25.0) still guarantees the pin wins over unpinned paths.
            seen.entry(pt.to_string())
                .or_insert((UNK_SYLLABLE_SCORE, 0.0, None));
        }

        let mut list: Vec<(String, f32, f32, Option<String>)> = seen
            .into_iter()
            .map(|(t, (p, b, src_q))| (t, p, b, src_q))
            .collect();
        if self.use_dynamic_frequency {
            list.sort_by(|a, b| {
                let pin_a = pinned_text.map(|pt| pt == a.0.as_str()).unwrap_or(false);
                let pin_b = pinned_text.map(|pt| pt == b.0.as_str()).unwrap_or(false);
                let (cnt_a, seq_a) = self.candidate_freq_stats(user_cache, qstring, &a.0);
                let (cnt_b, seq_b) = self.candidate_freq_stats(user_cache, qstring, &b.0);
                pin_b
                    .cmp(&pin_a)
                    .then_with(|| (cnt_b > 0).cmp(&(cnt_a > 0)))
                    .then_with(|| cnt_b.cmp(&cnt_a))
                    .then_with(|| seq_b.cmp(&seq_a))
                    .then_with(|| {
                        b.1.partial_cmp(&a.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.0.cmp(&b.0))
            });
        } else {
            list.sort_by(|a, b| {
                let pin_a = pinned_text.map(|pt| pt == a.0.as_str()).unwrap_or(false);
                let pin_b = pinned_text.map(|pt| pt == b.0.as_str()).unwrap_or(false);
                pin_b
                    .cmp(&pin_a)
                    .then_with(|| {
                        b.1.partial_cmp(&a.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.0.cmp(&b.0))
            });
        }
        list.truncate(cap);
        list
    }

    /// Completes an incomplete lowercase scheme prefix (e.g. `"h"`, `"gw"`, `"heun"`) to valid
    /// lexicon Jyutping bases tagged with `is_jyutping_last` so live candidate lists never flicker
    /// empty mid-syllable while keeping LSHK Jyutping strictly last.
    fn complete_scheme_prefix_to_jyutping_bases(
        &self,
        prefix: &str,
        lexicon: &LexiconStore,
        max_bases: usize,
    ) -> Vec<(String, bool)> {
        let mut bases: Vec<(String, bool)> = Vec::new();
        if prefix.is_empty()
            || prefix.len() > MAX_SYLLABLE_BYTES
            || !prefix.bytes().all(|b| b.is_ascii_lowercase())
            || prefix.bytes().any(|b| matches!(b, b'v' | b'x' | b'q'))
        {
            return bases;
        }
        if self.scheme == CantoneseScheme::NewYale {
            let idx = get_newyale_index();
            let mut seen: HashSet<String> = HashSet::new();
            // Pass 1: strictly non-Jyutping Layer B1..B5 bases.
            for k in &idx.non_jyutping_keys {
                if !k.starts_with(prefix) {
                    continue;
                }
                if let Some(hits) = idx.entries.get(k) {
                    for h in hits {
                        if h.is_fuzzy || h.is_jyutping_last {
                            continue;
                        }
                        if !seen.contains(&h.base) {
                            let q = format!("{CANTONESE_KEY_PREFIX}{}", h.base);
                            if lexicon.has_unigrams(&q) && seen.insert(h.base.clone()) {
                                bases.push((h.base.clone(), false));
                                if bases.len() >= max_bases {
                                    return bases;
                                }
                            }
                        }
                    }
                }
            }
            // Pass 2: Jyutping-last Layer B6 bases (both colliding keys in `non_jyutping_keys`
            // and unique Jyutping keys in `jyutping_last_keys`).
            for key_list in [&idx.non_jyutping_keys, &idx.jyutping_last_keys] {
                for k in key_list {
                    if !k.starts_with(prefix) {
                        continue;
                    }
                    if let Some(hits) = idx.entries.get(k) {
                        for h in hits {
                            if h.is_fuzzy || !h.is_jyutping_last {
                                continue;
                            }
                            if !seen.contains(&h.base) {
                                let q = format!("{CANTONESE_KEY_PREFIX}{}", h.base);
                                if lexicon.has_unigrams(&q) && seen.insert(h.base.clone()) {
                                    bases.push((h.base.clone(), true));
                                    if bases.len() >= max_bases {
                                        return bases;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            return bases;
        }
        let first = prefix.as_bytes()[0];
        let cand_initials: &[&str] = match first {
            b'a' | b'e' | b'i' | b'o' | b'u' => &[""],
            b'b' => &["b"],
            b'p' => &["p"],
            b'm' => &["m"],
            b'f' => &["f"],
            b'd' => &["d", "z"],
            b't' => &["t", "c"],
            b'n' => &["n", "ng"],
            b'l' => &["l"],
            b'g' => &["g", "gw"],
            b'k' => &["k", "kw"],
            b'h' => &["h"],
            b'w' => &["w"],
            b'z' => &["z"],
            b'c' => &["c"],
            b's' => &["s"],
            b'j' => &["z", "j"],
            b'y' => &["j", ""],
            _ => &[],
        };
        let mut seen: HashSet<String> = HashSet::new();
        for pass in 0..3u8 {
            if bases.len() >= max_bases {
                break;
            }
            if pass >= 1 && self.scheme == CantoneseScheme::Jyutping && !bases.is_empty() {
                break;
            }
            let is_jp_last =
                pass == 2 && matches!(self.scheme, CantoneseScheme::Yale | CantoneseScheme::SidneyLau);
            let mut try_base = |base: &str| -> bool {
                if bases.len() >= max_bases {
                    return true;
                }
                if !is_valid_jyutping_base(base) || seen.contains(base) {
                    return false;
                }
                let matches_prefix = if pass == 0 {
                    let sp = jyutping_toned_to_scheme(self.scheme, base, false);
                    sp.starts_with(prefix)
                        || (self.scheme == CantoneseScheme::Yale
                            && jyutping_base_to_yale_stem(base, true).starts_with(prefix))
                        || (self.scheme == CantoneseScheme::SidneyLau
                            && ((sp.starts_with('s')
                                && prefix.starts_with("sh")
                                && format!("sh{}", &sp[1..]).starts_with(prefix))
                                || (sp.starts_with("ch")
                                    && prefix.starts_with("ts")
                                    && format!("ts{}", &sp[2..]).starts_with(prefix))))
                        || (self.scheme == CantoneseScheme::EduHK
                            && base.starts_with('z')
                            && prefix.starts_with('z')
                            && base.starts_with(prefix))
                } else {
                    // Demote Jyutping cross-habit prefix matches strictly behind Sidney Lau.
                    let sl = jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, base, false);
                    let sl_match = self.scheme != CantoneseScheme::SidneyLau
                        && (sl.starts_with(prefix)
                            || (sl.starts_with('s')
                                && prefix.starts_with("sh")
                                && format!("sh{}", &sl[1..]).starts_with(prefix))
                            || (sl.starts_with("ch")
                                && prefix.starts_with("ts")
                                && format!("ts{}", &sl[2..]).starts_with(prefix)));
                    if pass == 1 {
                        sl_match
                    } else {
                        matches!(self.scheme, CantoneseScheme::Yale | CantoneseScheme::SidneyLau)
                            && base.starts_with(prefix)
                    }
                };
                if !matches_prefix {
                    return false;
                }
                let q = format!("{CANTONESE_KEY_PREFIX}{base}");
                if lexicon.has_unigrams(&q) && seen.insert(base.to_string()) {
                    bases.push((base.to_string(), is_jp_last));
                }
                bases.len() >= max_bases
            };
            if first == b'm' {
                let _ = try_base("m");
            } else if first == b'n' {
                let _ = try_base("ng");
            }
            'outer: for &init in cand_initials {
                for &fin in JYUTPING_FINALS {
                    let b = format!("{init}{fin}");
                    if try_base(&b) {
                        break 'outer;
                    }
                }
            }
        }
        bases
    }

    fn candidate_anchor(&self) -> (bool, usize) {
        let trailing_punct = self.cursor >= self.total_slots
            && self
                .segments
                .last()
                .map(|s| s.is_literal && s.is_punctuation)
                .unwrap_or(false);
        let use_ending = self.cursor_at_end_of_target_block || trailing_punct;
        let anchor_slot = if use_ending {
            if self.cursor == 0 {
                0
            } else if !trailing_punct && self.cursor >= self.total_slots {
                self.last_unpinned_slot()
                    .unwrap_or_else(|| (self.cursor - 1).min(self.total_slots - 1))
            } else {
                (self.cursor - 1).min(self.total_slots - 1)
            }
        } else if self.cursor >= self.total_slots {
            self.first_unpinned_slot()
                .unwrap_or_else(|| self.active_clause_start_slot().min(self.total_slots - 1))
        } else {
            self.cursor.min(self.total_slots - 1)
        };
        (use_ending, anchor_slot)
    }

    /// Collects ranked Cantonese candidates anchored for authentic live left-to-right progressive
    /// selection (when cursor is at end) or cursor-anchored editing (when cursor is mid-buffer).
    pub fn collect_candidates(
        &self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> Vec<CantoneseCandidateChoice> {
        if self.total_slots == 0 || self.segments.is_empty() {
            return Vec::new();
        }
        let (use_ending, anchor_slot) = self.candidate_anchor();

        let Some(anchor_seg) = self
            .segments
            .iter()
            .find(|s| anchor_slot >= s.start_slot && anchor_slot < s.end_slot)
        else {
            return Vec::new();
        };
        if anchor_seg.is_literal {
            if !anchor_seg.is_punctuation {
                return Vec::new();
            }
            let mut punct_choices: Vec<CantoneseCandidateChoice> = Vec::new();
            let mut seen_p: HashSet<String> = HashSet::new();
            let mut push_p = |text: &str, score: f32| {
                if !text.is_empty() && seen_p.insert(text.to_string()) {
                    punct_choices.push(CantoneseCandidateChoice {
                        text: text.to_string(),
                        entry_idx: anchor_seg.entry_idx,
                        raw_start: 0,
                        raw_end: 0,
                        start_slot: anchor_seg.start_slot,
                        span_len: 1,
                        qstring: String::new(),
                        delete_qstring: None,
                        is_punctuation: true,
                        score,
                        slot_bases: Vec::new(),
                        slot_raw_spans: Vec::new(),
                        segment_char_lens: Vec::new(),
                    });
                }
            };
            push_p(&anchor_seg.text, 0.0);
            if !anchor_seg.qstring.is_empty() {
                for hit in lexicon.find_unigrams(&anchor_seg.qstring) {
                    push_p(hit.value, hit.log_prob);
                }
            }
            const PUNCT_GROUPS: &[&[&str]] = &[
                &["，", "、", ",", "﹐"],
                &["。", "．", ".", "……", "⋯"],
                &["《", "〈", "＜", "<", "「", "『"],
                &["》", "〉", "＞", ">", "」", "』"],
                &["「", "『", "【", "〔", "《", "［", "["],
                &["」", "』", "】", "〕", "》", "］", "]"],
                &["『", "「", "《", "〈", "【", "｛", "{"],
                &["』", "」", "》", "〉", "】", "｝", "}"],
                &["（", "【", "〔", "｛", "("],
                &["）", "】", "〕", "｝", ")"],
                &["？", "?", "﹖"],
                &["！", "!", "﹗"],
                &["：", "；", ":", "﹕"],
                &["；", "：", ";", "﹔"],
                &["、", "，", "＼", "／", "\\"],
            ];
            let alts: &[&str] = match anchor_seg.text.as_str() {
                "，" => PUNCT_GROUPS[0],
                "。" => PUNCT_GROUPS[1],
                "《" => PUNCT_GROUPS[2],
                "》" => PUNCT_GROUPS[3],
                "「" => PUNCT_GROUPS[4],
                "」" => PUNCT_GROUPS[5],
                "『" => PUNCT_GROUPS[6],
                "』" => PUNCT_GROUPS[7],
                "（" => PUNCT_GROUPS[8],
                "）" => PUNCT_GROUPS[9],
                "？" => PUNCT_GROUPS[10],
                "！" => PUNCT_GROUPS[11],
                "：" => PUNCT_GROUPS[12],
                "；" => PUNCT_GROUPS[13],
                "、" => PUNCT_GROUPS[14],
                other => PUNCT_GROUPS
                    .iter()
                    .copied()
                    .find(|grp| grp.contains(&other))
                    .unwrap_or(&[]),
            };
            for (i, &alt) in alts.iter().enumerate() {
                push_p(alt, -1.0 - 0.05 * (i as f32));
            }
            return punct_choices;
        }

        let eidx = anchor_seg.entry_idx;
        let CantoneseEntry::Phonetic(run) = &self.entries[eidx] else {
            return Vec::new();
        };

        let mut out: Vec<CantoneseCandidateChoice> = Vec::new();
        let mut seen_texts: HashSet<String> = HashSet::new();

        // Gather all slots belonging to this phonetic run.
        let run_slots: Vec<(usize, usize, usize)> = self
            .segments
            .iter()
            .filter(|s| s.entry_idx == eidx && !s.is_literal)
            .flat_map(|s| {
                s.slot_raw_spans
                    .iter()
                    .enumerate()
                    .map(move |(i, &(rs, re))| (s.start_slot + i, rs, re))
            })
            .collect();
        if run_slots.is_empty() {
            return Vec::new();
        }
        let Some(anchor_pos_in_run) = run_slots.iter().position(|&(sl, _, _)| sl == anchor_slot)
        else {
            return Vec::new();
        };

        let syl_edges = self.build_syllable_dag(eidx, run);

        // Tier 1: if cursor is at end in progressive forward mode and the remaining unpinned
        // span is a multi-segment or multi-character complete decode, prepend it at #1.
        if !use_ending && self.cursor >= self.total_slots {
            let rem_segs: Vec<&DecodedCantoneseSegment> = self
                .segments
                .iter()
                .skip_while(|s| s.start_slot < anchor_seg.start_slot)
                .take_while(|s| s.entry_idx == eidx && !s.is_literal && !self.is_segment_pinned(s))
                .collect();
            let all_complete = !rem_segs.is_empty() && rem_segs.iter().all(|s| !s.is_incomplete);
            let is_multi = rem_segs.len() >= 2
                || (rem_segs.len() == 1 && rem_segs[0].text.chars().count() >= 2);
            if all_complete && is_multi {
                let mut sent_text = String::new();
                let sent_raw_start = rem_segs.first().unwrap().raw_start;
                let sent_raw_end = rem_segs.last().unwrap().raw_end;
                let sent_span_len =
                    rem_segs.last().unwrap().end_slot - rem_segs.first().unwrap().start_slot;
                let mut sent_bases: Vec<String> = Vec::with_capacity(sent_span_len);
                let mut sent_spans: Vec<(usize, usize)> = Vec::with_capacity(sent_span_len);
                let mut sent_seg_lens: Vec<usize> = if rem_segs.len() >= 2 {
                    Vec::with_capacity(rem_segs.len())
                } else {
                    Vec::new()
                };
                for s in &rem_segs {
                    sent_text.push_str(&s.text);
                    sent_bases.extend(s.slot_bases.iter().cloned());
                    sent_spans.extend(s.slot_raw_spans.iter().copied());
                    if rem_segs.len() >= 2 {
                        sent_seg_lens.push(s.text.chars().count());
                    }
                }
                let sent_qstring = if rem_segs.len() == 1
                    && rem_segs[0].qstring.starts_with(CANTONESE_KEY_PREFIX)
                {
                    rem_segs[0].qstring.clone()
                } else {
                    String::new()
                };
                if !sent_text.is_empty() && seen_texts.insert(sent_text.clone()) {
                    out.push(CantoneseCandidateChoice {
                        text: sent_text,
                        entry_idx: eidx,
                        raw_start: sent_raw_start,
                        raw_end: sent_raw_end,
                        start_slot: anchor_seg.start_slot,
                        span_len: sent_span_len,
                        qstring: sent_qstring,
                        delete_qstring: None,
                        is_punctuation: false,
                        score: 100.0,
                        slot_bases: sent_bases,
                        slot_raw_spans: sent_spans,
                        segment_char_lens: sent_seg_lens,
                    });
                }
            }
        }

        // Tiers 2 & 3: DAG-driven multi-length enumeration independent of winning Viterbi `run_slots`,
        // matching Google Cantonese Input (Gboard) and Rime `script_translator` ordering:
        //   Tier 2: clean attested multi-syllable phrases (`span = 6..=2`, longest first)
        //   Tier 3: all valid 1-syllable candidates covering the active raw anchor (non-fuzzy &
        //           longest raw syllable first — e.g. `mo` before `m`, `moh` before `mo`)
        //   Deferred: multi-syllable phrases that cross an unseparated single-syllable boundary
        //             (e.g. `下午` on `haang`, `錯誤` on `cong`, `午安` on `ngon`)
        if use_ending {
            let target_raw_end = run_slots[anchor_pos_in_run].2.min(run.len());
            let anchor_pinned = self.is_segment_pinned(anchor_seg);
            let min_bound = self
                .pins
                .iter()
                .filter(|p| {
                    p.entry_idx == eidx
                        && p.raw_end
                            <= if anchor_pinned {
                                anchor_seg.raw_start
                            } else {
                                run_slots[anchor_pos_in_run].1
                            }
                })
                .map(|p| p.raw_end)
                .max()
                .unwrap_or(0);

            let (clean_phrases, deferred_phrases) = self.collect_multi_syllable_dag_phrases(
                eidx,
                run,
                &syl_edges,
                min_bound,
                target_raw_end,
                true,
                lexicon,
                user_cache,
            );
            let had_clean_phrases = !clean_phrases.is_empty();
            for item in clean_phrases {
                if seen_texts.insert(item.text.clone()) {
                    out.push(item);
                }
            }

            let mut single_starts: Vec<(usize, bool)> = Vec::new();
            for rs in min_bound..target_raw_end {
                let mut has_edge = false;
                let mut has_non_fuzzy = false;
                for e in &syl_edges[rs] {
                    if e.end == target_raw_end {
                        has_edge = true;
                        if !e.is_fuzzy {
                            has_non_fuzzy = true;
                        }
                    }
                }
                if has_edge {
                    single_starts.push((rs, has_non_fuzzy));
                }
            }
            let mut can_reach_prefix = vec![false; target_raw_end + 1];
            if min_bound <= target_raw_end {
                can_reach_prefix[min_bound] = true;
                let run_bytes = run.as_bytes();
                let skip_1byte_cons = self.enable_mixed_phonological_abbreviations
                    || self.enable_phonological_abbreviations;
                for pos in min_bound..target_raw_end {
                    if !can_reach_prefix[pos] {
                        continue;
                    }
                    if run_bytes[pos] == b'\'' {
                        can_reach_prefix[pos + 1] = true;
                    } else if pos < syl_edges.len() {
                        for e in &syl_edges[pos] {
                            if e.end <= target_raw_end
                                && !(skip_1byte_cons
                                    && e.end == pos + 1
                                    && matches!(run_bytes[pos], b'd' | b'y'))
                            {
                                can_reach_prefix[e.end] = true;
                            }
                        }
                    }
                }
            }
            let anchor_slot_raw_start = run_slots[anchor_pos_in_run].1.max(min_bound);
            single_starts.sort_by(|a, b| {
                let a_anchor = !anchor_seg.is_incomplete && a.0 == anchor_slot_raw_start;
                let b_anchor = !anchor_seg.is_incomplete && b.0 == anchor_slot_raw_start;
                b.1.cmp(&a.1)
                    .then_with(|| can_reach_prefix[b.0].cmp(&can_reach_prefix[a.0]))
                    .then_with(|| b_anchor.cmp(&a_anchor))
                    .then_with(|| (target_raw_end - b.0).cmp(&(target_raw_end - a.0)))
            });
            let mut tier3_singles: Vec<(CantoneseCandidateChoice, bool, bool)> = Vec::new();
            let mut seen_tier3: HashSet<String> = seen_texts.clone();
            for (rs, _) in single_starts {
                let st_slot = self.slot_at_entry_byte(eidx, rs);
                let mut span_buf: Vec<CantoneseCandidateChoice> = Vec::new();
                self.push_cantonese_span_candidates(
                    eidx,
                    run,
                    &syl_edges,
                    rs,
                    target_raw_end,
                    st_slot,
                    1,
                    lexicon,
                    user_cache,
                    &mut seen_tier3,
                    &mut span_buf,
                );
                let full_reach = can_reach_prefix[rs];
                let has_non_jp = syl_edges[rs]
                    .iter()
                    .any(|e| e.end == target_raw_end && !e.is_jyutping_last);
                for item in span_buf {
                    let suppress_freq = has_non_jp
                        && item
                            .qstring
                            .strip_prefix(CANTONESE_KEY_PREFIX)
                            .map(|base| {
                                !syl_edges[rs].iter().any(|e| {
                                    e.end == target_raw_end && !e.is_jyutping_last && e.base == base
                                }) && syl_edges[rs].iter().any(|e| {
                                    e.end == target_raw_end && e.is_jyutping_last && e.base == base
                                })
                            })
                            .unwrap_or(false);
                    tier3_singles.push((item, full_reach, suppress_freq));
                }
            }
            let no_full_reach_parse =
                !had_clean_phrases && tier3_singles.iter().all(|(_, reach, _)| !*reach);
            let emit_anchor_tier = |out: &mut Vec<CantoneseCandidateChoice>,
                                    seen_texts: &mut HashSet<String>| {
                if (self.enable_phonological_abbreviations
                    || self.enable_mixed_phonological_abbreviations)
                    && target_raw_end > min_bound + 1
                {
                    let run_bytes = run.as_bytes();
                    let clause_min_bound = self
                        .forced_breaks
                        .iter()
                        .filter(|&&(ei, b)| ei == eidx && b > min_bound && b < target_raw_end)
                        .map(|&(_, b)| b)
                        .max()
                        .unwrap_or(min_bound);
                    let mut a_start = clause_min_bound;
                    let mut a_end = target_raw_end;
                    while a_start < a_end && run_bytes[a_start] == b'\'' {
                        a_start += 1;
                    }
                    while a_end > a_start && run_bytes[a_end - 1] == b'\'' {
                        a_end -= 1;
                    }
                    let mut probe_ranges: Vec<(usize, usize)> = Vec::new();
                    if a_end > a_start + 1 {
                        probe_ranges.push((a_start, a_end));
                        if let Some(rel_last) = run[a_start..a_end].rfind('\'') {
                            let tail_s = a_start + rel_last + 1;
                            if a_end > tail_s + 1 {
                                probe_ranges.push((tail_s, a_end));
                            }
                        }
                    }
                    for (ps, pe) in probe_ranges {
                        let mut combined: Vec<AnchorPhraseHit> = Vec::new();
                        if self.enable_mixed_phonological_abbreviations {
                            combined.extend(self.query_cantonese_mixed_span(
                                eidx,
                                run,
                                ps,
                                pe,
                                &syl_edges,
                                lexicon,
                                user_cache,
                                64,
                            ));
                        }
                        if self.enable_phonological_abbreviations {
                            combined.extend(self.query_cantonese_anchor_span(
                                eidx,
                                run,
                                ps,
                                pe,
                                &syl_edges,
                                lexicon,
                                user_cache,
                                120,
                            ));
                        }
                        if !combined.is_empty() {
                            let st_slot = self.slot_at_entry_byte(eidx, ps);
                            for h in combined {
                                if seen_texts.insert(h.text.clone()) {
                                    let span_len = h.slot_bases.len();
                                    out.push(CantoneseCandidateChoice {
                                        text: h.text,
                                        entry_idx: eidx,
                                        raw_start: ps,
                                        raw_end: pe,
                                        start_slot: st_slot,
                                        span_len,
                                        qstring: h.qstring,
                                        delete_qstring: None,
                                        is_punctuation: false,
                                        score: h.score,
                                        slot_bases: h.slot_bases,
                                        slot_raw_spans: h.slot_raw_spans,
                                        segment_char_lens: Vec::new(),
                                    });
                                }
                            }
                            break;
                        }
                    }
                }
            };
            let clause_min_b = self
                .forced_breaks
                .iter()
                .filter(|&&(ei, b)| ei == eidx && b > min_bound && b < target_raw_end)
                .map(|&(_, b)| b)
                .max()
                .unwrap_or(min_bound);
            let only_one_byte_syllables = target_raw_end >= clause_min_b + 2
                && (clause_min_b..target_raw_end).all(|pos| {
                    pos >= syl_edges.len()
                        || syl_edges[pos]
                            .iter()
                            .all(|e| e.end > target_raw_end || e.end - pos <= 1)
                });
            let anchor_before_singles = no_full_reach_parse || only_one_byte_syllables;
            if anchor_before_singles {
                emit_anchor_tier(&mut out, &mut seen_texts);
            }
            self.emit_tier3_with_deferred(
                tier3_singles,
                deferred_phrases,
                user_cache,
                &mut seen_texts,
                &mut out,
            );
            if !anchor_before_singles {
                emit_anchor_tier(&mut out, &mut seen_texts);
            }
        } else {
            let target_raw_start = run_slots[anchor_pos_in_run].1.min(run.len());
            let anchor_pinned = self.is_segment_pinned(anchor_seg);
            let limit_raw_end = self
                .pins
                .iter()
                .filter(|p| {
                    p.entry_idx == eidx
                        && p.raw_start
                            >= if anchor_pinned {
                                anchor_seg.raw_end
                            } else {
                                target_raw_start + 1
                            }
                })
                .map(|p| p.raw_start)
                .min()
                .unwrap_or(run.len())
                .min(run.len());

            let (clean_phrases, deferred_phrases) = self.collect_multi_syllable_dag_phrases(
                eidx,
                run,
                &syl_edges,
                target_raw_start,
                limit_raw_end,
                false,
                lexicon,
                user_cache,
            );
            let had_clean_phrases = !clean_phrases.is_empty();
            for item in clean_phrases {
                if seen_texts.insert(item.text.clone()) {
                    out.push(item);
                }
            }

            let mut single_ends_map: HashMap<usize, bool> = HashMap::new();
            if target_raw_start < syl_edges.len() {
                let run_bytes = run.as_bytes();
                for e in &syl_edges[target_raw_start] {
                    let valid_end = e.end == limit_raw_end
                        || !matches!(run_bytes.get(e.end), Some(b'0'..=b'9' | b'v' | b'x' | b'q'));
                    if e.end <= limit_raw_end && valid_end {
                        single_ends_map
                            .entry(e.end)
                            .and_modify(|nf| *nf = *nf || !e.is_fuzzy)
                            .or_insert(!e.is_fuzzy);
                    }
                }
            }
            let mut can_reach_rem = vec![false; limit_raw_end + 1];
            can_reach_rem[limit_raw_end] = true;
            if target_raw_start < limit_raw_end {
                let run_bytes = run.as_bytes();
                let skip_1byte_cons = self.enable_mixed_phonological_abbreviations
                    || self.enable_phonological_abbreviations;
                for pos in (target_raw_start..limit_raw_end).rev() {
                    if run_bytes[pos] == b'\'' {
                        can_reach_rem[pos] = can_reach_rem[pos + 1];
                    } else if pos < syl_edges.len() {
                        can_reach_rem[pos] = syl_edges[pos].iter().any(|e| {
                            e.end <= limit_raw_end
                                && !(skip_1byte_cons
                                    && e.end == pos + 1
                                    && matches!(run_bytes[pos], b'd' | b'y'))
                                && can_reach_rem[e.end]
                        });
                    }
                }
            }
            let anchor_slot_raw_end = run_slots[anchor_pos_in_run].2.min(limit_raw_end);
            let mut single_ends: Vec<(usize, bool)> = single_ends_map.into_iter().collect();
            single_ends.sort_by(|a, b| {
                let a_anchor = !anchor_seg.is_incomplete && a.0 == anchor_slot_raw_end;
                let b_anchor = !anchor_seg.is_incomplete && b.0 == anchor_slot_raw_end;
                b.1.cmp(&a.1)
                    .then_with(|| can_reach_rem[b.0].cmp(&can_reach_rem[a.0]))
                    .then_with(|| b_anchor.cmp(&a_anchor))
                    .then_with(|| b.0.cmp(&a.0))
            });
            let st_slot = run_slots[anchor_pos_in_run].0;
            let mut tier3_singles: Vec<(CantoneseCandidateChoice, bool, bool)> = Vec::new();
            let mut seen_tier3: HashSet<String> = seen_texts.clone();
            for (re, _) in single_ends {
                let mut span_buf: Vec<CantoneseCandidateChoice> = Vec::new();
                self.push_cantonese_span_candidates(
                    eidx,
                    run,
                    &syl_edges,
                    target_raw_start,
                    re,
                    st_slot,
                    1,
                    lexicon,
                    user_cache,
                    &mut seen_tier3,
                    &mut span_buf,
                );
                let full_reach = can_reach_rem[re];
                let has_non_jp = syl_edges[target_raw_start]
                    .iter()
                    .any(|e| e.end == re && !e.is_jyutping_last);
                for item in span_buf {
                    let suppress_freq = has_non_jp
                        && item
                            .qstring
                            .strip_prefix(CANTONESE_KEY_PREFIX)
                            .map(|base| {
                                !syl_edges[target_raw_start].iter().any(|e| {
                                    e.end == re && !e.is_jyutping_last && e.base == base
                                }) && syl_edges[target_raw_start].iter().any(|e| {
                                    e.end == re && e.is_jyutping_last && e.base == base
                                })
                            })
                            .unwrap_or(false);
                    tier3_singles.push((item, full_reach, suppress_freq));
                }
            }
            let no_full_reach_parse =
                !had_clean_phrases && tier3_singles.iter().all(|(_, reach, _)| !*reach);
            let emit_anchor_tier = |out: &mut Vec<CantoneseCandidateChoice>,
                                    seen_texts: &mut HashSet<String>| {
                if (self.enable_phonological_abbreviations
                    || self.enable_mixed_phonological_abbreviations)
                    && limit_raw_end > target_raw_start + 1
                {
                    let run_bytes = run.as_bytes();
                    let clause_limit_end = self
                        .forced_breaks
                        .iter()
                        .filter(|&&(ei, b)| ei == eidx && b > target_raw_start && b < limit_raw_end)
                        .map(|&(_, b)| b)
                        .min()
                        .unwrap_or(limit_raw_end);
                    let mut a_start = target_raw_start;
                    let mut a_end = clause_limit_end;
                    while a_start < a_end && run_bytes[a_start] == b'\'' {
                        a_start += 1;
                    }
                    while a_end > a_start && run_bytes[a_end - 1] == b'\'' {
                        a_end -= 1;
                    }
                    let mut probe_ranges: Vec<(usize, usize)> = Vec::new();
                    if a_end > a_start + 1 {
                        probe_ranges.push((a_start, a_end));
                        if let Some(rel_first) = run[a_start..a_end].find('\'') {
                            let head_e = a_start + rel_first;
                            if head_e > a_start + 1 {
                                probe_ranges.push((a_start, head_e));
                            }
                        }
                    }
                    for (ps, pe) in probe_ranges {
                        let mut combined: Vec<AnchorPhraseHit> = Vec::new();
                        if self.enable_mixed_phonological_abbreviations {
                            combined.extend(self.query_cantonese_mixed_span(
                                eidx,
                                run,
                                ps,
                                pe,
                                &syl_edges,
                                lexicon,
                                user_cache,
                                64,
                            ));
                        }
                        if self.enable_phonological_abbreviations {
                            combined.extend(self.query_cantonese_anchor_span(
                                eidx,
                                run,
                                ps,
                                pe,
                                &syl_edges,
                                lexicon,
                                user_cache,
                                120,
                            ));
                        }
                        if !combined.is_empty() {
                            let st_slot = self.slot_at_entry_byte(eidx, ps);
                            for h in combined {
                                if seen_texts.insert(h.text.clone()) {
                                    let span_len = h.slot_bases.len();
                                    out.push(CantoneseCandidateChoice {
                                        text: h.text,
                                        entry_idx: eidx,
                                        raw_start: ps,
                                        raw_end: pe,
                                        start_slot: st_slot,
                                        span_len,
                                        qstring: h.qstring,
                                        delete_qstring: None,
                                        is_punctuation: false,
                                        score: h.score,
                                        slot_bases: h.slot_bases,
                                        slot_raw_spans: h.slot_raw_spans,
                                        segment_char_lens: Vec::new(),
                                    });
                                }
                            }
                            break;
                        }
                    }
                }
            };
            let clause_lim_e = self
                .forced_breaks
                .iter()
                .filter(|&&(ei, b)| ei == eidx && b > target_raw_start && b < limit_raw_end)
                .map(|&(_, b)| b)
                .min()
                .unwrap_or(limit_raw_end);
            let only_one_byte_syllables = clause_lim_e >= target_raw_start + 2
                && (target_raw_start..clause_lim_e).all(|pos| {
                    pos >= syl_edges.len()
                        || syl_edges[pos]
                            .iter()
                            .all(|e| e.end > clause_lim_e || e.end - pos <= 1)
                });
            let anchor_before_singles = no_full_reach_parse || only_one_byte_syllables;
            if anchor_before_singles {
                emit_anchor_tier(&mut out, &mut seen_texts);
            }
            self.emit_tier3_with_deferred(
                tier3_singles,
                deferred_phrases,
                user_cache,
                &mut seen_texts,
                &mut out,
            );
            if !anchor_before_singles {
                emit_anchor_tier(&mut out, &mut seen_texts);
            }
        }

        // Tier 4: Zero-flicker incomplete prefix completion when typing a partial syllable like
        // `"h"`, `"gw"`, or `"heun"`, keeping LSHK Jyutping strictly behind non-Jyutping matches.
        if out.len() < 18
            && anchor_seg.is_incomplete
            && anchor_seg.raw_end > anchor_seg.raw_start
            && anchor_seg.raw_end <= run.len()
        {
            let prefix = &run[anchor_seg.raw_start..anchor_seg.raw_end];
            let matching_bases =
                self.complete_scheme_prefix_to_jyutping_bases(prefix, lexicon, 128);
            let has_non_jp_base = matching_bases.iter().any(|(_, jp)| !*jp);
            let mut pref_local: Vec<(CantoneseCandidateChoice, i64, i64, bool)> = Vec::new();
            for (base, is_jp_last) in matching_bases {
                let qk = format!("{CANTONESE_KEY_PREFIX}{base}");
                let specs = [(base.as_str(), ToneFilter::Any)];
                for (text, log_prob, _, src_q) in
                    self.query_cantonese_span(&qk, &specs, 1, None, lexicon, user_cache, 4)
                {
                    let (use_count, last_seq) = if has_non_jp_base && is_jp_last {
                        (0, 0)
                    } else {
                        self.candidate_freq_stats(user_cache, &qk, &text)
                    };
                    pref_local.push((
                        CantoneseCandidateChoice {
                            text,
                            entry_idx: eidx,
                            raw_start: anchor_seg.raw_start,
                            raw_end: anchor_seg.raw_end,
                            start_slot: anchor_seg.start_slot,
                            span_len: 1,
                            qstring: qk.clone(),
                            delete_qstring: src_q,
                            is_punctuation: false,
                            score: log_prob,
                            slot_bases: vec![base.clone()],
                            slot_raw_spans: vec![(anchor_seg.raw_start, anchor_seg.raw_end)],
                            segment_char_lens: Vec::new(),
                        },
                        use_count,
                        last_seq,
                        is_jp_last,
                    ));
                }
            }
            if self.use_dynamic_frequency {
                pref_local.sort_by(|a, b| {
                    a.3.cmp(&b.3)
                        .then_with(|| (b.1 > 0).cmp(&(a.1 > 0)))
                        .then_with(|| b.1.cmp(&a.1))
                        .then_with(|| b.2.cmp(&a.2))
                        .then_with(|| {
                            b.0.score
                                .partial_cmp(&a.0.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.0.text.cmp(&b.0.text))
                });
            } else {
                pref_local.sort_by(|a, b| {
                    a.3.cmp(&b.3)
                        .then_with(|| {
                            b.0.score
                                .partial_cmp(&a.0.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.0.text.cmp(&b.0.text))
                });
            }
            for (item, _, _, _) in pref_local {
                if seen_texts.insert(item.text.clone()) {
                    out.push(item);
                    if out.len() >= 18 {
                        break;
                    }
                }
            }
        }

        out
    }

    /// Emits Tier 3a (full-reach common/user-used single chars, always keeping `#1` and
    /// interleaving up to 2 high-confidence non-Jyutping deferred phrases like `你好` `-4.60`
    /// when they outrank the next non-user-used single), Tier 3b (remaining non-Jyutping
    /// deferred phrases followed by Jyutping-last deferred phrases), and Tier 3c (rare/partial
    /// single chars below `TIER3_COMMON_SINGLE_FLOOR`).
    fn emit_tier3_with_deferred(
        &self,
        tier3_singles: Vec<(CantoneseCandidateChoice, bool, bool)>,
        deferred_phrases: Vec<(CantoneseCandidateChoice, bool)>,
        user_cache: &UserLearningCache,
        seen_texts: &mut HashSet<String>,
        out: &mut Vec<CantoneseCandidateChoice>,
    ) {
        let mut eligible: Vec<CantoneseCandidateChoice> = Vec::new();
        let mut rest_deferred_non_jp: Vec<CantoneseCandidateChoice> = Vec::new();
        let mut rest_deferred_jp: Vec<CantoneseCandidateChoice> = Vec::new();
        for (d, is_jp_last) in deferred_phrases {
            if !is_jp_last
                && d.score >= DEFERRED_HIGH_CONF_PROMOTE_FLOOR
                && !seen_texts.contains(&d.text)
            {
                if let Some(pos) = eligible.iter().position(|e| e.text == d.text) {
                    if d.score > eligible[pos].score {
                        let prev = std::mem::replace(&mut eligible[pos], d);
                        rest_deferred_non_jp.push(prev);
                    } else {
                        rest_deferred_non_jp.push(d);
                    }
                } else {
                    eligible.push(d);
                }
            } else if is_jp_last {
                rest_deferred_jp.push(d);
            } else {
                rest_deferred_non_jp.push(d);
            }
        }
        eligible.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.text.cmp(&b.text))
        });
        let high_deferred: Vec<CantoneseCandidateChoice> = if eligible.len() > 2 {
            let overflow: Vec<CantoneseCandidateChoice> = eligible.drain(2..).collect();
            rest_deferred_non_jp.splice(0..0, overflow);
            eligible
        } else {
            eligible
        };

        let mut tier3_rare: Vec<CantoneseCandidateChoice> = Vec::new();
        let mut emitted_first_single = false;
        let mut hd_idx = 0usize;
        for (item, full_reach, suppress_freq) in tier3_singles {
            let is_user_used = !suppress_freq
                && self
                    .candidate_freq_stats(user_cache, &item.qstring, &item.text)
                    .0
                    > 0;
            if emitted_first_single && !is_user_used {
                while hd_idx < high_deferred.len() && high_deferred[hd_idx].score > item.score {
                    let hd = high_deferred[hd_idx].clone();
                    if seen_texts.insert(hd.text.clone()) {
                        out.push(hd);
                    }
                    hd_idx += 1;
                }
            }
            let is_common = !emitted_first_single
                || (full_reach && (is_user_used || item.score >= TIER3_COMMON_SINGLE_FLOOR));
            if is_common {
                if seen_texts.insert(item.text.clone()) {
                    emitted_first_single = true;
                    out.push(item);
                }
            } else {
                tier3_rare.push(item);
            }
        }
        for hd in high_deferred.into_iter().skip(hd_idx) {
            if seen_texts.insert(hd.text.clone()) {
                out.push(hd);
            }
        }
        for item in rest_deferred_non_jp {
            if seen_texts.insert(item.text.clone()) {
                out.push(item);
            }
        }
        for item in rest_deferred_jp {
            if seen_texts.insert(item.text.clone()) {
                out.push(item);
            }
        }
        for item in tier3_rare {
            if seen_texts.insert(item.text.clone()) {
                out.push(item);
            }
        }
    }

    /// Enumerates attested multi-syllable phrases (`span = 2..=MAX_PHRASE_LEN`, plus optional
    /// trailing partial-syllable phrase completions in forward mode) directly over `syl_edges`,
    /// returning `(clean_phrases, deferred_hiatus_phrases_with_jp_flag)`.
    #[allow(clippy::too_many_arguments)]
    fn collect_multi_syllable_dag_phrases(
        &self,
        eidx: usize,
        run: &str,
        syl_edges: &[Vec<SylEdge>],
        bound_start: usize,
        bound_end: usize,
        anchor_at_end: bool,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> (Vec<CantoneseCandidateChoice>, Vec<(CantoneseCandidateChoice, bool)>) {
        if bound_end <= bound_start || bound_end > run.len() {
            return (Vec::new(), Vec::new());
        }
        let bytes = run.as_bytes();
        let n = run.len();
        let mut clean_raw: Vec<(CantoneseCandidateChoice, i64, bool, i64, bool, bool)> =
            Vec::new();
        let mut deferred_raw: Vec<(CantoneseCandidateChoice, i64, bool, i64, bool, bool)> =
            Vec::new();
        let mut prefix_cache: HashMap<usize, Vec<(String, bool)>> = HashMap::new();

        let start_positions: Vec<usize> = if anchor_at_end {
            (bound_start..bound_end).collect()
        } else {
            vec![bound_start]
        };

        for raw_start in start_positions {
            if bytes[raw_start] == b'\'' {
                continue;
            }
            let mut exact_queue: VecDeque<(usize, Vec<SylEdge>, f32)> = VecDeque::new();
            let mut fuzzy_queue: VecDeque<(usize, Vec<SylEdge>, f32)> = VecDeque::new();
            let edge_is_clean = |e: &SylEdge| -> bool {
                if self.scheme == CantoneseScheme::NewYale {
                    !e.is_fuzzy && !e.is_jyutping_last
                } else {
                    !e.is_fuzzy && e.fuzzy_penalty == 0.0
                }
            };
            for e in &syl_edges[raw_start] {
                if e.end <= bound_end {
                    if edge_is_clean(e) {
                        exact_queue.push_back((e.end, vec![e.clone()], e.fuzzy_penalty));
                    } else {
                        fuzzy_queue.push_back((e.end, vec![e.clone()], e.fuzzy_penalty));
                    }
                }
            }
            let mut expanded = 0usize;
            const MAX_DAG_PATHS: usize = 192;
            while let Some((cur, path, fsum)) = exact_queue
                .pop_front()
                .or_else(|| fuzzy_queue.pop_front())
            {
                expanded += 1;
                if expanded > MAX_DAG_PATHS {
                    break;
                }
                let span = path.len();
                let mut qstring = String::from(CANTONESE_KEY_PREFIX);
                let mut specs: Vec<(&str, ToneFilter)> = Vec::with_capacity(span);
                for (i, e) in path.iter().enumerate() {
                    if i > 0 {
                        qstring.push('-');
                    }
                    qstring.push_str(&e.base);
                    specs.push((e.base.as_str(), e.tone));
                }

                let has_hiatus_split = path.windows(2).any(|w| {
                    self.is_unseparated_ambiguous_split(
                        eidx,
                        run,
                        &w[0],
                        &w[1],
                        syl_edges,
                        lexicon,
                        user_cache,
                    )
                });
                let valid_phrase_end = if anchor_at_end {
                    cur == bound_end
                } else {
                    cur == bound_end
                        || !matches!(bytes.get(cur), Some(b'0'..=b'9' | b'v' | b'x' | b'q'))
                };
                let path_is_jp_last = path.iter().any(|e| e.is_jyutping_last);
                let path_has_colliding_jp_last = path.iter().any(|e| {
                    Self::edge_is_colliding_jyutping_last(e, syl_edges, lexicon, user_cache)
                });
                let path_has_unique_jp_only = path.iter().any(|e| {
                    Self::edge_is_unique_jyutping_only(e, syl_edges, lexicon, user_cache)
                });
                let path_is_colliding_jp =
                    path_has_colliding_jp_last && !path_has_unique_jp_only;
                let has_phrase_hit = if span >= 2 && valid_phrase_end {
                    if lexicon.has_unigrams(&qstring) || user_cache.unigrams.contains_key(&qstring) {
                        let hits = self.query_cantonese_span(
                            &qstring,
                            &specs,
                            span,
                            None,
                            lexicon,
                            user_cache,
                            16,
                        );
                        let is_exact = fsum == 0.0;
                        let top_freq = self.top_user_freq_candidate(user_cache, &qstring);
                        let ov = if self.use_dynamic_frequency && !path_has_colliding_jp_last {
                            top_freq
                                .or_else(|| user_cache.overrides.get(&qstring).map(|s| s.as_str()))
                        } else {
                            None
                        };
                        let st_slot = self.slot_at_entry_byte(eidx, raw_start);
                        let target = if has_hiatus_split {
                            &mut deferred_raw
                        } else {
                            &mut clean_raw
                        };
                        let found = !hits.is_empty();
                        let path_bases: Vec<String> = path.iter().map(|e| e.base.clone()).collect();
                        let path_spans: Vec<(usize, usize)> =
                            path.iter().map(|e| (e.start, e.end)).collect();
                        for (text, log_prob, _, src_q) in hits {
                            let eff_log_prob = if path_has_colliding_jp_last {
                                log_prob.min(-2.50)
                            } else {
                                log_prob
                            };
                            let (use_count, last_seq) = if path_has_colliding_jp_last {
                                (0, 0)
                            } else {
                                self.candidate_freq_stats(user_cache, &qstring, &text)
                            };
                            let boost = if self.use_dynamic_frequency
                                && !path_has_colliding_jp_last
                                && ov.map(|s| s == text.as_str()).unwrap_or(false)
                            {
                                USER_OVERRIDE_BONUS
                            } else {
                                0.0
                            };
                            target.push((
                                CantoneseCandidateChoice {
                                    text,
                                    entry_idx: eidx,
                                    raw_start,
                                    raw_end: cur,
                                    start_slot: st_slot,
                                    span_len: span,
                                    qstring: qstring.clone(),
                                    delete_qstring: src_q,
                                    is_punctuation: false,
                                    score: eff_log_prob + fsum + boost,
                                    slot_bases: path_bases.clone(),
                                    slot_raw_spans: path_spans.clone(),
                                    segment_char_lens: Vec::new(),
                                },
                                use_count,
                                is_exact,
                                last_seq,
                                path_is_colliding_jp,
                                path_is_jp_last,
                            ));
                        }
                        found
                    } else {
                        false
                    }
                } else {
                    false
                };

                // Trailing partial-syllable phrase completions in forward mode when touching `run.len()`.
                // Gate the fuzzy budget on non-Jyutping penalties so non-fuzzy Jyutping-last paths
                // (`janw -> 因為`, `jauh -> 有好`, `zoengh`, `zoenghokj -> 張學友`) remain discoverable
                // in strict Jyutping-last order rather than being dropped at `-0.36`.
                let non_jp_fsum: f32 = path
                    .iter()
                    .map(|e| {
                        if e.is_jyutping_last && !e.is_fuzzy {
                            0.0
                        } else {
                            e.fuzzy_penalty
                        }
                    })
                    .sum();
                if !anchor_at_end
                    && bound_end == n
                    && (1..MAX_PHRASE_LEN).contains(&span)
                    && span <= 4
                    && !has_hiatus_split
                    && non_jp_fsum >= CROSS_HABIT_FALLBACK_PENALTY - 0.01
                    && cur < n
                    && !self.forced_breaks.contains(&(eidx, cur))
                {
                    let last_syl_start = path.last().map(|e| e.start).unwrap_or(0);
                    let splits_attested_single = bytes[cur] != b'\''
                        && self.has_attested_single_syllable(
                            eidx,
                            run,
                            last_syl_start,
                            n,
                            syl_edges,
                            lexicon,
                            user_cache,
                        );
                    let mut tail_start = cur;
                    if bytes[tail_start] == b'\'' {
                        tail_start += 1;
                    }
                    if tail_start < n
                        && (n - tail_start) <= 5
                        && !self.forced_breaks.contains(&(eidx, tail_start))
                        && !((tail_start + 1)..n).any(|b| self.forced_breaks.contains(&(eidx, b)))
                        && bytes[tail_start..n].iter().all(|b| b.is_ascii_lowercase())
                        && syl_edges[tail_start].iter().all(|e| e.end != n)
                    {
                        let tail = &run[tail_start..n];
                        let bases = prefix_cache.entry(tail_start).or_insert_with(|| {
                            self.complete_scheme_prefix_to_jyutping_bases(tail, lexicon, 128)
                        });
                        let has_non_jp_tail = bases.iter().any(|(_, jp)| !*jp);
                        let st_slot = self.slot_at_entry_byte(eidx, raw_start);
                        let target = if splits_attested_single {
                            &mut deferred_raw
                        } else {
                            &mut clean_raw
                        };
                        for (b_last, tail_is_jp_last) in bases.iter() {
                            let mut q_ext = String::with_capacity(qstring.len() + 1 + b_last.len());
                            q_ext.push_str(&qstring);
                            q_ext.push('-');
                            q_ext.push_str(b_last);
                            if !lexicon.has_unigrams(&q_ext)
                                && !user_cache.unigrams.contains_key(&q_ext)
                            {
                                continue;
                            }
                            let mut specs_ext = specs.clone();
                            specs_ext.push((b_last.as_str(), ToneFilter::Any));
                            let tail_collides = *tail_is_jp_last && has_non_jp_tail;
                            let tail_unique_jp = *tail_is_jp_last && !has_non_jp_tail;
                            let ext_is_jp_last = path_is_jp_last || *tail_is_jp_last;
                            let ext_is_colliding_jp = (path_has_colliding_jp_last || tail_collides)
                                && !(path_has_unique_jp_only || tail_unique_jp);
                            let suppress_ext_freq =
                                path_has_colliding_jp_last || tail_collides;
                            let tail_jp_pen = if *tail_is_jp_last {
                                JYUTPING_LAST_SYL_PENALTY
                            } else {
                                0.0
                            };
                            let mut ext_bases: Vec<String> =
                                path.iter().map(|e| e.base.clone()).collect();
                            ext_bases.push(b_last.clone());
                            let mut ext_spans: Vec<(usize, usize)> =
                                path.iter().map(|e| (e.start, e.end)).collect();
                            ext_spans.push((tail_start, n));
                            for (text, log_prob, _, src_q) in self.query_cantonese_span(
                                &q_ext,
                                &specs_ext,
                                span + 1,
                                None,
                                lexicon,
                                user_cache,
                                4,
                            ) {
                                let (use_count, last_seq) = if suppress_ext_freq {
                                    (0, 0)
                                } else {
                                    self.candidate_freq_stats(user_cache, &q_ext, &text)
                                };
                                target.push((
                                    CantoneseCandidateChoice {
                                        text,
                                        entry_idx: eidx,
                                        raw_start,
                                        raw_end: n,
                                        start_slot: st_slot,
                                        span_len: span + 1,
                                        qstring: q_ext.clone(),
                                        delete_qstring: src_q,
                                        is_punctuation: false,
                                        score: log_prob
                                            + fsum
                                            + tail_jp_pen
                                            + TRAILING_PREFIX_PHRASE_PENALTY,
                                        slot_bases: ext_bases.clone(),
                                        slot_raw_spans: ext_spans.clone(),
                                        segment_char_lens: Vec::new(),
                                    },
                                    use_count,
                                    false,
                                    last_seq,
                                    ext_is_colliding_jp,
                                    ext_is_jp_last,
                                ));
                            }
                        }
                    }
                }

                if span < MAX_PHRASE_LEN && cur < bound_end {
                    let mut next = cur;
                    if bytes[next] == b'\'' {
                        next += 1;
                    }
                    let blocked = self.forced_breaks.contains(&(eidx, cur))
                        || self.forced_breaks.contains(&(eidx, next));
                    let is_exact = path.iter().all(|e| edge_is_clean(e));
                    if !blocked && next < bound_end && (is_exact || span <= 3 || has_phrase_hit) {
                        let fuzzy_budget = if self.scheme == CantoneseScheme::NewYale {
                            NEWYALE_DAG_FUZZY_BUDGET
                        } else {
                            NON_NEWYALE_DAG_FUZZY_BUDGET
                        };
                        for ne in &syl_edges[next] {
                            if ne.end <= bound_end {
                                let next_fuzzy = fsum + ne.fuzzy_penalty;
                                if next_fuzzy < fuzzy_budget {
                                    continue;
                                }
                                let mut np = path.clone();
                                np.push(ne.clone());
                                if is_exact && edge_is_clean(ne) {
                                    exact_queue.push_back((ne.end, np, next_fuzzy));
                                } else {
                                    fuzzy_queue.push_back((ne.end, np, next_fuzzy));
                                }
                            }
                        }
                    }
                }
            }
        }

        let sort_bucket = |mut bucket: Vec<(CantoneseCandidateChoice, i64, bool, i64, bool, bool)>| -> Vec<(CantoneseCandidateChoice, bool)> {
            if self.use_dynamic_frequency {
                bucket.sort_by(|a, b| {
                    a.4.cmp(&b.4)
                        .then_with(|| b.0.span_len.cmp(&a.0.span_len))
                        .then_with(|| (b.0.raw_end - b.0.raw_start).cmp(&(a.0.raw_end - a.0.raw_start)))
                        .then_with(|| a.5.cmp(&b.5))
                        .then_with(|| (b.1 > 0).cmp(&(a.1 > 0)))
                        .then_with(|| b.1.cmp(&a.1))
                        .then_with(|| b.2.cmp(&a.2))
                        .then_with(|| b.3.cmp(&a.3))
                        .then_with(|| {
                            b.0.score
                                .partial_cmp(&a.0.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.0.text.cmp(&b.0.text))
                });
            } else {
                bucket.sort_by(|a, b| {
                    a.4.cmp(&b.4)
                        .then_with(|| b.0.span_len.cmp(&a.0.span_len))
                        .then_with(|| (b.0.raw_end - b.0.raw_start).cmp(&(a.0.raw_end - a.0.raw_start)))
                        .then_with(|| a.5.cmp(&b.5))
                        .then_with(|| {
                            b.0.score
                                .partial_cmp(&a.0.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.0.text.cmp(&b.0.text))
                });
            }
            bucket
                .into_iter()
                .map(|(item, _, _, _, _, is_jp_last)| (item, is_jp_last))
                .collect()
        };

        (
            sort_bucket(clean_raw)
                .into_iter()
                .map(|(item, _)| item)
                .collect(),
            sort_bucket(deferred_raw),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn push_cantonese_span_candidates(
        &self,
        eidx: usize,
        run: &str,
        syl_edges: &[Vec<SylEdge>],
        raw_start: usize,
        raw_end: usize,
        start_slot: usize,
        span: usize,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
        seen_texts: &mut HashSet<String>,
        out: &mut Vec<CantoneseCandidateChoice>,
    ) {
        if raw_end <= raw_start || raw_end > run.len() {
            return;
        }
        // In `CantoneseScheme::NewYale`, emit exact 4-tier single-character candidates directly from
        // the vendored `Generic-NewYale-cin` table (lazy-loaded only during active typing) so
        // SmartCantonese single-char rankings match `NewYale.cin` 100% with zero Jyutping interleaving.
        if self.scheme == CantoneseScheme::NewYale && span == 1 {
            let slice = &run[raw_start..raw_end];
            let has_tone_suffix = slice
                .as_bytes()
                .last()
                .map(|b| b.is_ascii_digit() || matches!(b, b'v' | b'x' | b'q'))
                .unwrap_or(false);
            if !has_tone_suffix
                && slice.len() <= 12
                && slice.bytes().all(|b| b.is_ascii_lowercase())
                && lexicon.has_system_cin("Generic-NewYale-cin")
            {
                if let Some(ny) = lexicon.system_cin("Generic-NewYale-cin") {
                    if let Some(ny_chars) = ny.entries.get(slice) {
                        if !ny_chars.is_empty() {
                            let ny_fallback_q = format!("{CANTONESE_KEY_PREFIX}@ny:{slice}");
                            let has_non_jp_edge = syl_edges[raw_start]
                                .iter()
                                .any(|e| e.end == raw_end && !e.is_jyutping_last);
                            let resolve_q_and_tier = |ch: &str| -> (String, bool) {
                                let rds = lookup_cantonese_readings(lexicon, ch);
                                for e in &syl_edges[raw_start] {
                                    if e.end == raw_end
                                        && !e.is_jyutping_last
                                        && rds.iter().any(|r| {
                                            split_jyutping_syllable(r)
                                                .map(|(b, _)| b == e.base)
                                                .unwrap_or(false)
                                        })
                                    {
                                        return (format!("{CANTONESE_KEY_PREFIX}{}", e.base), false);
                                    }
                                }
                                for e in &syl_edges[raw_start] {
                                    if e.end == raw_end
                                        && e.is_jyutping_last
                                        && rds.iter().any(|r| {
                                            split_jyutping_syllable(r)
                                                .map(|(b, _)| b == e.base)
                                                .unwrap_or(false)
                                        })
                                    {
                                        return (format!("{CANTONESE_KEY_PREFIX}{}", e.base), true);
                                    }
                                }
                                (ny_fallback_q.clone(), false)
                            };

                            let mut used_items: Vec<(CantoneseCandidateChoice, i64, i64, usize)> =
                                Vec::new();
                            let mut colliding_jp_user_items: Vec<CantoneseCandidateChoice> =
                                Vec::new();
                            let mut base_items: Vec<(CantoneseCandidateChoice, bool)> =
                                Vec::with_capacity(ny_chars.len());
                            let mut local_seen: HashSet<String> = HashSet::new();

                            // Include any user-added 1-char `@C:<base>` unigrams for matching edges,
                            // keeping colliding Jyutping-last user unigrams strictly behind Tier-0 non-Jyutping.
                            for e in &syl_edges[raw_start] {
                                if e.end != raw_end || e.is_fuzzy {
                                    continue;
                                }
                                let qk = format!("{CANTONESE_KEY_PREFIX}{}", e.base);
                                if let Some(u_list) = user_cache.unigrams.get(&qk) {
                                    for (val, prob, _) in u_list {
                                        if val.chars().count() == 1
                                            && !user_cache
                                                .exclusions
                                                .contains(&(qk.clone(), val.clone()))
                                            && local_seen.insert(val.clone())
                                        {
                                            let choice = CantoneseCandidateChoice {
                                                text: val.clone(),
                                                entry_idx: eidx,
                                                raw_start,
                                                raw_end,
                                                start_slot,
                                                span_len: 1,
                                                qstring: qk.clone(),
                                                delete_qstring: None,
                                                is_punctuation: false,
                                                score: prob.max(-5.05),
                                                slot_bases: vec![e.base.clone()],
                                                slot_raw_spans: vec![(raw_start, raw_end)],
                                                segment_char_lens: Vec::new(),
                                            };
                                            if has_non_jp_edge && e.is_jyutping_last {
                                                colliding_jp_user_items.push(choice);
                                            } else {
                                                let (uc, ls) =
                                                    self.candidate_freq_stats(user_cache, &qk, val);
                                                used_items.push((choice, uc.max(1), ls, 0));
                                            }
                                        }
                                    }
                                }
                            }

                            for (idx, ch) in ny_chars.iter().enumerate() {
                                if !local_seen.insert(ch.clone()) {
                                    continue;
                                }
                                let (qstr, is_jp_last) = resolve_q_and_tier(ch);
                                if user_cache.exclusions.contains(&(qstr.clone(), ch.clone()))
                                    || user_cache
                                        .exclusions
                                        .contains(&(ny_fallback_q.clone(), ch.clone()))
                                {
                                    continue;
                                }
                                let score = if is_rare_cjk_plane_non_hkscs(ch) {
                                    (-9.00 - (idx as f32) * 0.001).max(-9.90)
                                } else {
                                    (-5.05 - (idx as f32) * 0.004).max(-8.45)
                                };
                                let single_base = qstr
                                    .strip_prefix(CANTONESE_KEY_PREFIX)
                                    .filter(|b| !b.starts_with("@ny:"))
                                    .unwrap_or("")
                                    .to_string();
                                let choice = CantoneseCandidateChoice {
                                    text: ch.clone(),
                                    entry_idx: eidx,
                                    raw_start,
                                    raw_end,
                                    start_slot,
                                    span_len: 1,
                                    qstring: qstr.clone(),
                                    delete_qstring: None,
                                    is_punctuation: false,
                                    score,
                                    slot_bases: vec![single_base],
                                    slot_raw_spans: vec![(raw_start, raw_end)],
                                    segment_char_lens: Vec::new(),
                                };
                                if self.use_dynamic_frequency && !(has_non_jp_edge && is_jp_last) {
                                    let (uc, ls) =
                                        self.candidate_freq_stats(user_cache, &qstr, ch);
                                    if uc > 0 {
                                        used_items.push((choice, uc, ls, idx));
                                        continue;
                                    }
                                }
                                base_items.push((choice, is_jp_last));
                            }

                            used_items.sort_by(|a, b| {
                                b.1.cmp(&a.1)
                                    .then_with(|| b.2.cmp(&a.2))
                                    .then_with(|| a.3.cmp(&b.3))
                                    .then_with(|| a.0.text.cmp(&b.0.text))
                            });
                            for (item, _, _, _) in used_items {
                                if seen_texts.insert(item.text.clone()) {
                                    out.push(item);
                                }
                            }
                            let mut flushed_jp_users = false;
                            for (item, is_jp_last) in base_items {
                                if is_jp_last && !flushed_jp_users {
                                    flushed_jp_users = true;
                                    for u_item in colliding_jp_user_items.drain(..) {
                                        if seen_texts.insert(u_item.text.clone()) {
                                            out.push(u_item);
                                        }
                                    }
                                }
                                if seen_texts.insert(item.text.clone()) {
                                    out.push(item);
                                }
                            }
                            for u_item in colliding_jp_user_items {
                                if seen_texts.insert(u_item.text.clone()) {
                                    out.push(u_item);
                                }
                            }
                            return;
                        }
                    }
                }
            }
        }
        let bytes = run.as_bytes();
        // Find syllable paths from `raw_start` to `raw_end` of length `span`, exploring
        // zero-penalty exact paths first via dual FIFO queues so fuzzy branches cannot starve them.
        let mut paths: Vec<Vec<SylEdge>> = Vec::new();
        let mut exact_queue: VecDeque<(usize, Vec<SylEdge>, f32)> = VecDeque::new();
        let mut fuzzy_queue: VecDeque<(usize, Vec<SylEdge>, f32)> = VecDeque::new();
        let edge_is_clean = |e: &SylEdge| -> bool {
            if self.scheme == CantoneseScheme::NewYale {
                !e.is_fuzzy && !e.is_jyutping_last
            } else {
                e.fuzzy_penalty == 0.0
            }
        };
        for e in &syl_edges[raw_start] {
            if e.end <= raw_end {
                if edge_is_clean(e) {
                    exact_queue.push_back((e.end, vec![e.clone()], e.fuzzy_penalty));
                } else {
                    fuzzy_queue.push_back((e.end, vec![e.clone()], e.fuzzy_penalty));
                }
            }
        }
        while let Some((cur, path, fsum)) = exact_queue
            .pop_front()
            .or_else(|| fuzzy_queue.pop_front())
        {
            if path.len() == span {
                if cur == raw_end {
                    paths.push(path);
                    if paths.len() >= 16 {
                        break;
                    }
                }
                continue;
            }
            if cur >= raw_end {
                continue;
            }
            let mut next = cur;
            if bytes[next] == b'\'' {
                next += 1;
            }
            if next < raw_end {
                let is_exact = path.iter().all(|e| edge_is_clean(e));
                let fuzzy_budget = if self.scheme == CantoneseScheme::NewYale {
                    NEWYALE_DAG_FUZZY_BUDGET
                } else {
                    NON_NEWYALE_DAG_FUZZY_BUDGET
                };
                for ne in &syl_edges[next] {
                    if ne.end <= raw_end {
                        let next_fuzzy = fsum + ne.fuzzy_penalty;
                        if next_fuzzy < fuzzy_budget {
                            continue;
                        }
                        let mut np = path.clone();
                        np.push(ne.clone());
                        if is_exact && edge_is_clean(ne) {
                            exact_queue.push_back((ne.end, np, next_fuzzy));
                        } else {
                            fuzzy_queue.push_back((ne.end, np, next_fuzzy));
                        }
                    }
                }
            }
        }

        let mut local: Vec<(CantoneseCandidateChoice, i64, bool, i64, bool)> = Vec::new();
        for path in paths {
            let mut qstring = String::from(CANTONESE_KEY_PREFIX);
            let mut fuzzy_sum = 0.0f32;
            let mut specs: Vec<(&str, ToneFilter)> = Vec::with_capacity(span);
            let is_jp_last_path = path.iter().any(|e| e.is_jyutping_last);
            let has_colliding_jp_last = path.iter().any(|e| {
                Self::edge_is_colliding_jyutping_last(e, syl_edges, lexicon, user_cache)
            });
            for (i, e) in path.iter().enumerate() {
                if i > 0 {
                    qstring.push('-');
                }
                qstring.push_str(&e.base);
                fuzzy_sum += e.fuzzy_penalty;
                specs.push((e.base.as_str(), e.tone));
            }
            let top_freq = self.top_user_freq_candidate(user_cache, &qstring);
            let ov = if self.use_dynamic_frequency && !has_colliding_jp_last {
                top_freq.or_else(|| user_cache.overrides.get(&qstring).map(|s| s.as_str()))
            } else {
                None
            };
            let hits = self.query_cantonese_span(
                &qstring,
                &specs,
                span,
                None,
                lexicon,
                user_cache,
                if span == 1 { 256 } else { 32 },
            );
            let is_exact = fuzzy_sum == 0.0;
            let path_bases: Vec<String> = path.iter().map(|e| e.base.clone()).collect();
            let path_spans: Vec<(usize, usize)> = path.iter().map(|e| (e.start, e.end)).collect();
            for (text, log_prob, _, src_q) in hits {
                let eff_log_prob = if has_colliding_jp_last {
                    log_prob.min(-2.50)
                } else {
                    log_prob
                };
                let (use_count, last_seq) = if has_colliding_jp_last {
                    (0, 0)
                } else {
                    self.candidate_freq_stats(user_cache, &qstring, &text)
                };
                let boost = if self.use_dynamic_frequency
                    && !has_colliding_jp_last
                    && ov.map(|s| s == text.as_str()).unwrap_or(false)
                {
                    USER_OVERRIDE_BONUS
                } else {
                    0.0
                };
                local.push((
                    CantoneseCandidateChoice {
                        text,
                        entry_idx: eidx,
                        raw_start,
                        raw_end,
                        start_slot,
                        span_len: span,
                        qstring: qstring.clone(),
                        delete_qstring: src_q,
                        is_punctuation: false,
                        score: eff_log_prob + fuzzy_sum + boost,
                        slot_bases: path_bases.clone(),
                        slot_raw_spans: path_spans.clone(),
                        segment_char_lens: Vec::new(),
                    },
                    use_count,
                    is_exact,
                    last_seq,
                    is_jp_last_path,
                ));
            }
        }

        if self.use_dynamic_frequency {
            local.sort_by(|a, b| {
                a.4.cmp(&b.4)
                    .then_with(|| (b.1 > 0).cmp(&(a.1 > 0)))
                    .then_with(|| b.1.cmp(&a.1))
                    .then_with(|| b.2.cmp(&a.2))
                    .then_with(|| b.3.cmp(&a.3))
                    .then_with(|| {
                        b.0.score
                            .partial_cmp(&a.0.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.0.text.cmp(&b.0.text))
            });
        } else {
            local.sort_by(|a, b| {
                a.4.cmp(&b.4)
                    .then_with(|| {
                        b.0.score
                            .partial_cmp(&a.0.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.0.text.cmp(&b.0.text))
            });
        }

        for (item, _, _, _, _) in local {
            if seen_texts.insert(item.text.clone()) {
                out.push(item);
            }
        }
    }

    /// Pins a chosen Cantonese candidate, learns override + bigram delta, and re-decodes.
    pub fn apply_candidate_choice(
        &mut self,
        choice: &CantoneseCandidateChoice,
        move_cursor_after: bool,
        lexicon: &LexiconStore,
        user_cache: &mut UserLearningCache,
    ) {
        let was_at_end = self.cursor >= self.total_slots;
        self.mark_anchor = None;
        if let Some(CantoneseEntry::Literal { text, .. }) = self.entries.get_mut(choice.entry_idx) {
            *text = choice.text.clone();
            self.redecode(lexicon, user_cache);
            if was_at_end {
                self.cursor = self.total_slots;
            } else if move_cursor_after {
                self.cursor = (choice.start_slot + 1).min(self.total_slots);
            }
            return;
        }
        self.pins.retain(|p| {
            p.entry_idx != choice.entry_idx
                || p.raw_end <= choice.raw_start
                || p.raw_start >= choice.raw_end
        });
        self.pins.push(CantonesePin {
            entry_idx: choice.entry_idx,
            raw_start: choice.raw_start,
            raw_end: choice.raw_end,
            text: choice.text.clone(),
            qstring: choice.qstring.clone(),
            slot_bases: choice.slot_bases.clone(),
            slot_raw_spans: choice.slot_raw_spans.clone(),
        });

        if self.use_dynamic_frequency
            && !choice.qstring.is_empty()
            && !user_cache.candidate_freqs.contains_key(&choice.qstring)
        {
            user_cache
                .overrides
                .insert(choice.qstring.clone(), choice.text.clone());
            user_cache.push_dirty_override(choice.qstring.clone(), choice.text.clone());
        }

        self.redecode(lexicon, user_cache);

        if choice.qstring.starts_with(CANTONESE_KEY_PREFIX) {
            if let Some(prev_seg) = self.segments.iter().find(|s| {
                s.end_slot == choice.start_slot
                    && !s.is_literal
                    && !s.is_incomplete
                    && s.qstring.starts_with(CANTONESE_KEY_PREFIX)
            }) {
                let key = (
                    prev_seg.text.clone(),
                    choice.qstring.clone(),
                    choice.text.clone(),
                );
                let learned_prob = -0.15f32;
                user_cache.bigrams.insert(key.clone(), learned_prob);
                user_cache.push_dirty_bigram(key.0, key.1, key.2, learned_prob);
            }
        }

        if was_at_end {
            self.cursor = self.total_slots;
        } else if move_cursor_after {
            self.cursor = self
                .slot_at_entry_byte(choice.entry_idx, choice.raw_end)
                .min(self.total_slots);
        }
    }

    /// Computes combined UTF-16 composition string, UTF-16 cursor offset, and solid underline ranges.
    pub fn build_utf16_view(&self) -> (String, usize, Vec<(usize, usize)>) {
        let mut slot_utf16 = vec![0usize; self.total_slots + 1];
        let mut full = String::new();
        let mut cur_u16 = 0usize;
        let mut seg_u16_ranges: Vec<(usize, usize, bool)> = Vec::with_capacity(self.segments.len());

        for seg in &self.segments {
            let start_u16 = cur_u16;
            let seg_len_u16: usize = seg.text.encode_utf16().count();
            let seg_slots = (seg.end_slot - seg.start_slot).max(1);
            let seg_chars: Vec<char> = seg.text.chars().collect();
            if !seg.is_incomplete && seg_chars.len() == seg_slots {
                let mut acc = start_u16;
                for (i, ch) in seg_chars.iter().enumerate() {
                    slot_utf16[seg.start_slot + i] = acc;
                    acc += ch.len_utf16();
                }
                slot_utf16[seg.end_slot] = acc;
            } else {
                for s in seg.start_slot..seg.end_slot {
                    slot_utf16[s] = start_u16;
                }
                slot_utf16[seg.end_slot] = start_u16 + seg_len_u16;
            }
            full.push_str(&seg.text);
            cur_u16 += seg_len_u16;
            seg_u16_ranges.push((start_u16, seg_len_u16, seg.is_incomplete));
        }

        let cursor_u16 = slot_utf16[self.cursor.min(self.total_slots)];
        let mut highlights = Vec::new();
        if let Some(anchor) = self.mark_anchor {
            let lo = anchor.min(self.cursor).min(self.total_slots);
            let hi = anchor.max(self.cursor).min(self.total_slots);
            let u0 = slot_utf16[lo];
            let u1 = slot_utf16[hi];
            if u1 > u0 {
                highlights.push((u0, u1 - u0));
            }
        }
        if highlights.is_empty() && !self.pins.is_empty() && self.cursor >= self.total_slots {
            let (_, target_slot) = self.candidate_anchor();
            if let Some((idx, _)) = self
                .segments
                .iter()
                .enumerate()
                .find(|(_, s)| target_slot >= s.start_slot && target_slot < s.end_slot)
            {
                let (start, len, _) = seg_u16_ranges[idx];
                if len > 0 {
                    highlights.push((start, len));
                }
            }
        }
        if highlights.is_empty() {
            for &(start, len, is_inc) in &seg_u16_ranges {
                if is_inc && len > 0 {
                    highlights.push((start, len));
                }
            }
        }
        if highlights.is_empty() {
            for &(start, len, _) in &seg_u16_ranges {
                if len == 0 {
                    continue;
                }
                let end = start + len;
                if (cursor_u16 >= start && cursor_u16 < end)
                    || (cursor_u16 == cur_u16 && end == cur_u16)
                {
                    highlights.push((start, len));
                    break;
                }
            }
        }
        (full, cursor_u16, highlights)
    }

    // --- Internal slot <-> entry/raw-byte mapping helpers ---

    fn locate_slot(&self, slot_idx: usize) -> Option<(usize, usize, usize, bool)> {
        for seg in &self.segments {
            if slot_idx >= seg.start_slot && slot_idx < seg.end_slot {
                if seg.is_literal {
                    return Some((seg.entry_idx, 0, 0, true));
                }
                let rel = slot_idx - seg.start_slot;
                let (rs, re) = seg
                    .slot_raw_spans
                    .get(rel)
                    .copied()
                    .unwrap_or((seg.raw_start, seg.raw_end));
                return Some((seg.entry_idx, rs, re, false));
            }
        }
        None
    }

    fn cursor_phonetic_insert_point(&self) -> Option<(usize, usize)> {
        if let Some((eidx, rs, _, false)) = self.locate_slot(self.cursor) {
            return Some((eidx, rs));
        }
        if self.cursor > 0 {
            if let Some((eidx, _, re, false)) = self.locate_slot(self.cursor - 1) {
                return Some((eidx, re));
            }
        }
        None
    }

    fn entry_index_at_slot(&self, slot_idx: usize) -> Option<usize> {
        self.segments
            .iter()
            .find(|s| slot_idx >= s.start_slot && slot_idx < s.end_slot)
            .map(|s| s.entry_idx)
    }

    fn slot_at_entry_byte(&self, eidx: usize, byte_pos: usize) -> usize {
        for seg in &self.segments {
            if seg.entry_idx != eidx {
                continue;
            }
            if byte_pos <= seg.raw_start {
                return seg.start_slot;
            }
            if byte_pos >= seg.raw_end {
                continue;
            }
            for (i, &(rs, re)) in seg.slot_raw_spans.iter().enumerate() {
                if byte_pos <= rs {
                    return seg.start_slot + i;
                }
                if byte_pos <= re {
                    return seg.start_slot + i + 1;
                }
            }
            return seg.end_slot;
        }
        self.segments
            .iter()
            .rfind(|s| s.entry_idx <= eidx)
            .map(|s| s.end_slot)
            .unwrap_or(self.total_slots)
    }

    fn split_entry_at_cursor_for_literal(&mut self) -> usize {
        let Some((eidx, rs, _, is_lit)) = self.locate_slot(self.cursor) else {
            return self.entries.len();
        };
        if is_lit || rs == 0 {
            return eidx;
        }
        if let Some(CantoneseEntry::Phonetic(run)) = self.entries.get_mut(eidx) {
            if rs < run.len() {
                let tail = run.split_off(rs);
                self.entries.insert(eidx + 1, CantoneseEntry::Phonetic(tail));
                self.pins.retain_mut(|p| {
                    if p.entry_idx > eidx {
                        p.entry_idx += 1;
                        true
                    } else if p.entry_idx == eidx {
                        if p.raw_end <= rs {
                            true
                        } else if p.raw_start >= rs {
                            p.entry_idx += 1;
                            p.raw_start -= rs;
                            p.raw_end -= rs;
                            for (s, e) in &mut p.slot_raw_spans {
                                *s = s.saturating_sub(rs);
                                *e = e.saturating_sub(rs);
                            }
                            true
                        } else {
                            false
                        }
                    } else {
                        true
                    }
                });
                let mut next_breaks = HashSet::new();
                for &(ei, b) in &self.forced_breaks {
                    if ei > eidx {
                        next_breaks.insert((ei + 1, b));
                    } else if ei == eidx {
                        if b < rs {
                            next_breaks.insert((ei, b));
                        } else if b > rs {
                            next_breaks.insert((ei + 1, b - rs));
                        }
                    } else {
                        next_breaks.insert((ei, b));
                    }
                }
                self.forced_breaks = next_breaks;
                return eidx + 1;
            }
        }
        eidx + 1
    }

    fn shift_entry_indices_insert(&mut self, inserted_at: usize) {
        for p in &mut self.pins {
            if p.entry_idx >= inserted_at {
                p.entry_idx += 1;
            }
        }
        self.forced_breaks = self
            .forced_breaks
            .iter()
            .map(|&(ei, b)| (if ei >= inserted_at { ei + 1 } else { ei }, b))
            .collect();
    }

    fn shift_entry_indices_remove(&mut self, removed_at: usize) {
        self.pins.retain_mut(|p| {
            if p.entry_idx == removed_at {
                false
            } else {
                if p.entry_idx > removed_at {
                    p.entry_idx -= 1;
                }
                true
            }
        });
        self.forced_breaks = self
            .forced_breaks
            .iter()
            .filter_map(|&(ei, b)| {
                if ei == removed_at {
                    None
                } else if ei > removed_at {
                    Some((ei - 1, b))
                } else {
                    Some((ei, b))
                }
            })
            .collect();
    }

    fn shift_pins_and_breaks_in_entry_insert(&mut self, eidx: usize, bp: usize, delta: usize) {
        self.pins.retain_mut(|p| {
            if p.entry_idx != eidx {
                return true;
            }
            if bp <= p.raw_start {
                p.raw_start += delta;
                p.raw_end += delta;
                for (s, e) in &mut p.slot_raw_spans {
                    *s += delta;
                    *e += delta;
                }
                true
            } else if bp >= p.raw_end {
                true
            } else {
                false
            }
        });
        self.forced_breaks = self
            .forced_breaks
            .iter()
            .map(|&(ei, b)| {
                if ei == eidx && b > bp {
                    (ei, b + delta)
                } else {
                    (ei, b)
                }
            })
            .collect();
    }

    fn shift_pins_and_breaks_in_entry_delete(&mut self, eidx: usize, s: usize, e: usize) {
        let len = e - s;
        self.pins.retain_mut(|p| {
            if p.entry_idx != eidx {
                return true;
            }
            if e <= p.raw_start {
                p.raw_start -= len;
                p.raw_end -= len;
                for (ps, pe) in &mut p.slot_raw_spans {
                    *ps = ps.saturating_sub(len);
                    *pe = pe.saturating_sub(len);
                }
                true
            } else if s >= p.raw_end {
                true
            } else {
                false
            }
        });
        self.forced_breaks = self
            .forced_breaks
            .iter()
            .filter_map(|&(ei, b)| {
                if ei != eidx {
                    Some((ei, b))
                } else if b <= s {
                    Some((ei, b))
                } else if b >= e {
                    Some((ei, b - len))
                } else {
                    None
                }
            })
            .collect();
    }

    fn enforce_overflow(
        &mut self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> String {
        let mut overflow = String::new();
        while self.total_slots > self.max_buffer_len && !self.segments.is_empty() {
            let first = self.segments[0].clone();
            let drop_slots = (first.end_slot - first.start_slot).max(1);
            overflow.push_str(&first.text);
            if first.is_literal {
                self.entries.remove(first.entry_idx);
                self.shift_entry_indices_remove(first.entry_idx);
            } else {
                let mut empty_after = false;
                let mut dropped_bytes = 0usize;
                if let Some(CantoneseEntry::Phonetic(run)) = self.entries.get_mut(first.entry_idx) {
                    let mut drop_bytes = first.raw_end.min(run.len());
                    run.drain(0..drop_bytes);
                    while run.starts_with('\'') {
                        run.remove(0);
                        drop_bytes += 1;
                    }
                    dropped_bytes = drop_bytes;
                    empty_after = run.is_empty();
                }
                if dropped_bytes > 0 {
                    self.shift_pins_and_breaks_in_entry_delete(first.entry_idx, 0, dropped_bytes);
                }
                if empty_after {
                    self.entries.remove(first.entry_idx);
                    self.shift_entry_indices_remove(first.entry_idx);
                }
            }
            self.cursor = self.cursor.saturating_sub(drop_slots);
            self.redecode(lexicon, user_cache);
        }
        overflow
    }
}

fn lookup_cantonese_transition(
    prev_text: &str,
    prev_backoff: f32,
    curr_qstring: &str,
    curr_text: &str,
    curr_unigram_prob: f32,
    lexicon: &LexiconStore,
    user_cache: &UserLearningCache,
) -> f32 {
    if let Some(&bi) = user_cache.bigrams.get(&(
        prev_text.to_string(),
        curr_qstring.to_string(),
        curr_text.to_string(),
    )) {
        return bi;
    }
    if let Some(bi) = lexicon.find_bigram(prev_text, curr_qstring, curr_text) {
        return bi;
    }
    prev_backoff + curr_unigram_prob
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::klm::{build_klm_bytes, KlmBuildInput};
    use std::collections::BTreeMap;

    #[test]
    fn test_all_four_cantonese_schemes_and_yale_low_h() {
        // Yale low-register `-h`
        let yaht = parse_cantonese_syllable(CantoneseScheme::Yale, "yaht");
        assert_eq!(yaht.len(), 1);
        assert_eq!(yaht[0].jyutping_base, "jat");
        assert_eq!(yaht[0].tone, ToneFilter::LowRegister);

        let mh = parse_cantonese_syllable(CantoneseScheme::Yale, "mh");
        assert_eq!(mh[0].jyutping_base, "m");
        assert_eq!(mh[0].tone, ToneFilter::LowRegister);

        let leuhng = parse_cantonese_syllable(CantoneseScheme::Yale, "leuhng");
        assert_eq!(leuhng[0].jyutping_base, "loeng");
        assert_eq!(leuhng[0].tone, ToneFilter::LowRegister);

        let haih = parse_cantonese_syllable(CantoneseScheme::Yale, "haih");
        assert_eq!(haih[0].jyutping_base, "hai");
        assert_eq!(haih[0].tone, ToneFilter::LowRegister);

        let yuht = parse_cantonese_syllable(CantoneseScheme::Yale, "yuht");
        assert_eq!(yuht[0].jyutping_base, "jyut");
        assert_eq!(yuht[0].tone, ToneFilter::LowRegister);

        let keuih = parse_cantonese_syllable(CantoneseScheme::Yale, "keuih");
        assert_eq!(keuih[0].jyutping_base, "keoi");
        assert_eq!(keuih[0].tone, ToneFilter::LowRegister);

        // Yale open `a` -> `aa`, `j` -> `z`, `ch` -> `c`, `y` -> `j`
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::Yale, "ba")[0].jyutping_base,
            "baa"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::Yale, "jeung")[0].jyutping_base,
            "zoeng"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::Yale, "cheut")[0].jyutping_base,
            "ceot"
        );

        // Contradictory Yale low-h + high tone 1 must be rejected
        assert!(parse_cantonese_syllable(CantoneseScheme::Yale, "yaht1").is_empty());
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::Yale, "yaht6")[0].tone,
            ToneFilter::Exact(6)
        );

        // Jyutping
        let jp = parse_cantonese_syllable(CantoneseScheme::Jyutping, "hoeng1");
        assert_eq!(jp[0].jyutping_base, "hoeng");
        assert_eq!(jp[0].tone, ToneFilter::Exact(1));

        // Sidney Lau
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::SidneyLau, "ngoh")[0].jyutping_base,
            "ngo"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::SidneyLau, "ngoh")[0].tone,
            ToneFilter::Any
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::SidneyLau, "yuet")[0].jyutping_base,
            "jyut"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::SidneyLau, "booi")[0].jyutping_base,
            "bui"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::SidneyLau, "sui")[0].jyutping_base,
            "seoi"
        );

        // EduHK / ILE
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::EduHK, "dzoeng")[0].jyutping_base,
            "zoeng"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::EduHK, "tsoet7")[0],
            ParsedCantoneseSyllable {
                jyutping_base: "ceot".to_string(),
                tone: ToneFilter::Exact(1),
            }
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::EduHK, "koey")[0].jyutping_base,
            "keoi"
        );
        assert_eq!(
            parse_cantonese_syllable(CantoneseScheme::EduHK, "jyt9")[0],
            ParsedCantoneseSyllable {
                jyutping_base: "jyut".to_string(),
                tone: ToneFilter::Exact(6),
            }
        );
    }

    #[test]
    fn test_yale_diacritic_and_ascii_formatting() {
        assert_eq!(jyutping_to_yale_diacritic("hoeng1"), "hēung");
        assert_eq!(jyutping_to_yale_ascii("hoeng1"), "heung1");
        assert_eq!(jyutping_to_yale_diacritic("gong2"), "góng");
        assert_eq!(jyutping_to_yale_diacritic("ngo5"), "ngóh");
        assert_eq!(jyutping_to_yale_ascii("ngo5"), "ngoh5");
        assert_eq!(jyutping_to_yale_diacritic("hai6"), "haih");
        assert_eq!(jyutping_to_yale_ascii("hai6"), "haih6");
        assert_eq!(jyutping_to_yale_diacritic("jyut6"), "yuht");
        assert_eq!(jyutping_to_yale_diacritic("jat6"), "yaht");
        assert_eq!(jyutping_to_yale_diacritic("m4"), "m\u{0300}h");
        assert_eq!(jyutping_to_yale_ascii("m4"), "mh4");
    }

    #[test]
    fn test_user_cantonese_qstring_roundtrip() {
        let q1 = parse_user_cantonese_qstring("粵:m,goi,saai", 3, true).unwrap();
        assert_eq!(q1, "@C:m-goi-saai");
        assert_eq!(
            cantonese_qstring_to_user_reading(&q1).as_deref(),
            Some("粵:m,goi,saai")
        );
        let q2 = parse_user_cantonese_qstring("heung,gong", 2, true).unwrap();
        assert_eq!(q2, "@C:hoeng-gong");
        let q3 = parse_user_cantonese_qstring("yale:ngoh,haih", 2, true).unwrap();
        assert_eq!(q3, "@C:ngo-hai");
        // Retired `@CA:` initial abbreviations are rejected on parse/format while still recognized
        // by `is_cantonese_qstring` so legacy user DB rows never fall through to Mandarin Bopomofo.
        assert!(is_cantonese_qstring("@CA:hk"));
        assert!(is_cantonese_qstring("@CA:mgs"));
        assert_eq!(cantonese_qstring_to_user_reading("@CA:hk"), None);
        assert_eq!(cantonese_qstring_to_user_reading("@CA:mgs"), None);
        assert_eq!(parse_user_cantonese_qstring("粵簡:hk", 2, true), None);
        assert_eq!(parse_user_cantonese_qstring("粵簡:mgs", 3, true), None);
        assert_eq!(parse_user_cantonese_qstring("ca:mgs", 3, true), None);
        // NewYale `@C:@ny:<key>` multi-syllable ligature round-trip (plus legacy `"粵:@ny:"` fallback)
        assert_eq!(
            cantonese_qstring_to_user_reading("@C:@ny:chinwa").as_deref(),
            Some("粵耶:chinwa")
        );
        assert_eq!(
            parse_user_cantonese_qstring("粵耶:chinwa", 0, false).as_deref(),
            Some("@C:@ny:chinwa")
        );
        assert_eq!(
            parse_user_cantonese_qstring("粵耶:chinwa", 1, true).as_deref(),
            Some("@C:@ny:chinwa")
        );
        assert_eq!(
            parse_user_cantonese_qstring("粵:@ny:chinwa", 0, false).as_deref(),
            Some("@C:@ny:chinwa")
        );
        assert!(parse_user_cantonese_qstring("ㄘㄜˋ,ㄕˋ", 2, true).is_none());
    }

    fn build_mini_cantonese_store() -> LexiconStore {
        let mut unigrams = BTreeMap::new();
        unigrams.insert("@C:ngo".to_string(), vec![("我".to_string(), -1.5, -0.2)]);
        unigrams.insert("@C:hai".to_string(), vec![("係".to_string(), -1.6, -0.2)]);
        unigrams.insert("@C:nei".to_string(), vec![("你".to_string(), -1.5, -0.2)]);
        unigrams.insert("@C:hoeng".to_string(), vec![("香".to_string(), -2.0, -0.2)]);
        unigrams.insert("@C:gong".to_string(), vec![("港".to_string(), -2.0, -0.2), ("講".to_string(), -2.2, -0.2)]);
        unigrams.insert("@C:jan".to_string(), vec![("人".to_string(), -1.8, -0.2)]);
        unigrams.insert("@C:m".to_string(), vec![("唔".to_string(), -1.7, -0.2)]);
        unigrams.insert("@C:goi".to_string(), vec![("該".to_string(), -2.3, -0.2)]);
        unigrams.insert("@C:saai".to_string(), vec![("晒".to_string(), -2.4, -0.2)]);
        unigrams.insert("@C:jat".to_string(), vec![("一".to_string(), -1.4, -0.2), ("日".to_string(), -2.1, -0.2)]);
        unigrams.insert("@C:loeng".to_string(), vec![("兩".to_string(), -2.0, -0.2)]);
        unigrams.insert("@C:go".to_string(), vec![("個".to_string(), -1.8, -0.2)]);
        unigrams.insert("@C:keoi".to_string(), vec![("佢".to_string(), -0.5, -0.2), ("區".to_string(), -1.5, -0.2)]);
        unigrams.insert("@C:geoi".to_string(), vec![("句".to_string(), -0.6, -0.2), ("居".to_string(), -0.9, -0.2)]);

        unigrams.insert("@C:ngo-hai".to_string(), vec![("我係".to_string(), -1.1, -0.1)]);
        unigrams.insert("@C:hoeng-gong".to_string(), vec![("香港".to_string(), -1.0, -0.1)]);
        unigrams.insert("@C:hoeng-gong-jan".to_string(), vec![("香港人".to_string(), -0.9, -0.1)]);
        unigrams.insert("@C:m-goi-saai".to_string(), vec![("唔該晒".to_string(), -0.9, -0.1)]);
        unigrams.insert("@C:gwong-dung-waa".to_string(), vec![("廣東話".to_string(), -0.9, -0.1)]);
        unigrams.insert("@C:loeng-go".to_string(), vec![("兩個".to_string(), -1.2, -0.1)]);
        // 4-syllable idiom whose 3-syllable prefix `@C:gung-hei-faat` is intentionally absent,
        // plus fuzzy neighbor syllables to verify BFS exact priority over fuzzy branches.
        unigrams.insert("@C:gung".to_string(), vec![("公".to_string(), -1.6, -0.2), ("恭".to_string(), -2.4, -0.2)]);
        unigrams.insert("@C:gun".to_string(), vec![("官".to_string(), -1.7, -0.2)]);
        unigrams.insert("@C:hei".to_string(), vec![("起".to_string(), -1.5, -0.2), ("喜".to_string(), -2.3, -0.2)]);
        unigrams.insert("@C:faat".to_string(), vec![("發".to_string(), -1.8, -0.2)]);
        unigrams.insert("@C:faak".to_string(), vec![("發".to_string(), -2.5, -0.2)]);
        unigrams.insert("@C:coi".to_string(), vec![("才".to_string(), -1.7, -0.2), ("財".to_string(), -2.2, -0.2)]);
        unigrams.insert("@C:gung-hei-faat-coi".to_string(), vec![("恭喜發財".to_string(), -0.9, -0.1)]);
        unigrams.insert("@C:maa".to_string(), vec![("媽".to_string(), -1.2, -0.2)]);
        unigrams.insert("@C:aa".to_string(), vec![("吖".to_string(), -1.9, -0.2), ("阿".to_string(), -1.8, -0.2)]);
        unigrams.insert("@C:baa".to_string(), vec![("爸".to_string(), -2.0, -0.2)]);
        unigrams.insert("@C:aa-baa".to_string(), vec![("阿爸".to_string(), -1.1, -0.1)]);
        // `@CI:` canonical 25-symbol phonological onset index entries (`"<word>\t<bk>"`)
        unigrams.insert(
            "@CI:mgs".to_string(),
            vec![
                ("唔該晒\tm-goi-saai".to_string(), -0.9, -0.1),
                ("唔敢想\tm-gam-soeng".to_string(), -2.4, -0.1),
            ],
        );
        unigrams.insert(
            "@CI:Gdw".to_string(),
            vec![("廣東話\tgwong-dung-waa".to_string(), -0.9, -0.1)],
        );
        unigrams.insert(
            "@CI:zhj".to_string(),
            vec![("張學友\tzoeng-hok-jau".to_string(), -1.1, -0.1)],
        );
        unigrams.insert(
            "@CI:csb".to_string(),
            vec![("叉燒包\tcaa-siu-baau".to_string(), -1.2, -0.1)],
        );
        unigrams.insert(
            "@CI:hg".to_string(),
            vec![
                ("香港\thoeng-gong".to_string(), -1.0, -0.1),
                ("行街\thaang-gaai".to_string(), -1.8, -0.1),
            ],
        );
        // `@CP:` exact phrase-tone delta entry (`阿爸` = `aa3 baa4`) while `@CR:爸` only lists `baa1`
        unigrams.insert("@CP:aa-baa".to_string(), vec![("阿爸:34".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:阿".to_string(), vec![("aa3".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:爸".to_string(), vec![("baa1".to_string(), 0.0, 0.0)]);

        unigrams.insert("@CT:jat1".to_string(), vec![("一".to_string(), -1.4, -0.2)]);
        unigrams.insert("@CT:jat6".to_string(), vec![("日".to_string(), -2.1, -0.2), ("逸".to_string(), -3.0, -0.2)]);
        unigrams.insert("@CT:m4".to_string(), vec![("唔".to_string(), -1.7, -0.2)]);
        unigrams.insert("@CT:loeng5".to_string(), vec![("兩".to_string(), -2.0, -0.2)]);

        unigrams.insert("@CR:一".to_string(), vec![("jat1".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:日".to_string(), vec![("jat6".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:我".to_string(), vec![("ngo5".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:係".to_string(), vec![("hai6".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:唔".to_string(), vec![("m4".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:兩".to_string(), vec![("loeng5".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:香".to_string(), vec![("hoeng1".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:港".to_string(), vec![("gong2".to_string(), 0.0, 0.0)]);
        unigrams.insert("@CR:人".to_string(), vec![("jan4".to_string(), 0.0, 0.0)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test-canto".to_string(),
            unigrams,
            bigrams: vec![("我係".to_string(), "@C:hoeng-gong-jan".to_string(), "香港人".to_string(), -0.3)],
            bpmf_fwd: BTreeMap::new(),
            bpmf_rev: BTreeMap::new(),
            assoc: BTreeMap::new(),
            tc2sc_stage0: BTreeMap::new(),
            tc2sc_stage1: BTreeMap::new(),
            system_cins: Vec::new(),
            canned_messages_xml: String::new(),
        })
        .unwrap();
        LexiconStore::from_owned_bytes(bytes).unwrap()
    }

    #[test]
    fn test_smart_cantonese_yale_continuous_viterbi_and_fuzzy() {
        let store = build_mini_cantonese_store();
        let cache = UserLearningCache::default();
        let mut comp = SmartCantoneseComposer::default(); // NewYale + fuzzy

        // Continuous sentence in Yale (toneless + low-h)
        for ch in "ngohaiheunggongyan".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "我係香港人");

        // Yale low-register `-h` separates `yaht` (日) from `yat` (一)
        comp.clear();
        for ch in "yat".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "一");

        comp.clear();
        for ch in "yaht".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "日");

        // Scheme-native `@CI:` initial abbreviations default ON (`mgs`/`gdw`/`gwdw`/`jhy`
        // decode out of the box) and disable cleanly via `set_phonological_abbreviations(false)`.
        for (seq, expected) in [
            ("mgs", "唔該晒"),
            ("gdw", "廣東話"),
            ("gwdw", "廣東話"),
            ("jhy", "張學友"),
        ] {
            comp.clear();
            for ch in seq.chars() {
                comp.insert_key_char(ch, &store, &cache);
            }
            assert_eq!(comp.full_text(), expected, "default-ON @CI: abbrev {seq}");
        }
        // `mgs` surfaces secondary `@CI:mgs` phrase `唔敢想` right at #2 (ahead of dead-end `m` singles)
        comp.clear();
        for ch in "mgs".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        let mgs_cands = comp.collect_candidates(&store, &cache);
        assert_eq!(mgs_cands.first().map(|c| c.text.as_str()), Some("唔該晒"));
        assert_eq!(mgs_cands.get(1).map(|c| c.text.as_str()), Some("唔敢想"));

        comp.set_phonological_abbreviations(false);
        for (seq, disabled) in [
            ("mgs", "唔該晒"),
            ("gdw", "廣東話"),
            ("jhy", "張學友"),
            ("zhj", "張學友"),
        ] {
            comp.clear();
            for ch in seq.chars() {
                comp.insert_key_char(ch, &store, &cache);
            }
            assert_ne!(comp.full_text(), disabled, "explicit-OFF @CI: abbrev {seq}");
        }

        // HK lazy sound fuzzy (`lei` -> `你`)
        comp.clear();
        for ch in "lei".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "你");

        // `Shift+Arrow` phrase marking + `Ctrl+3` quick phrase
        comp.clear();
        for ch in "ngohaiheunggongyan".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        let qp = comp.quick_phrase_before_cursor(3, &store).expect("last 3 chars");
        assert_eq!(qp, ("@C:hoeng-gong-jan".to_string(), "香港人".to_string()));

        // 4-syllable idiom without 3-syllable prefix (`gungheifaatchoi` -> `恭喜發財`) + candidate list
        comp.clear();
        for ch in "gungheifaatchoi".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "恭喜發財");
        comp.move_home();
        let cands4 = comp.collect_candidates(&store, &cache);
        assert!(
            cands4.iter().any(|c| c.text == "恭喜發財" && c.span_len == 4),
            "4-syllable exact idiom must appear in candidate list"
        );

        // 4-syllable user-saved (`Ctrl+4`) phrase whose 3-char prefix is absent from system lexicon
        let mut user_cache = UserLearningCache::default();
        user_cache.unigrams.insert(
            "@C:ngo-hai-loeng-go".to_string(),
            vec![("我係兩個".to_string(), -0.4, -0.1)],
        );
        comp.clear();
        for ch in "ngohaileuhnggo".chars() {
            comp.insert_key_char(ch, &store, &user_cache);
        }
        assert_eq!(comp.full_text(), "我係兩個");

        // 1. Forced `Tab` break strictly inside `maa` (`m | aa`) must reject single-syllable `maa -> 媽`.
        comp.clear();
        for ch in "maa".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "媽");
        comp.forced_breaks.insert((0, 1));
        comp.redecode(&store, &cache);
        assert_eq!(comp.full_text(), "唔阿");
        comp.move_home();
        let maa_cands = comp.collect_candidates(&store, &cache);
        assert!(
            !maa_cands.iter().any(|c| c.text == "媽"),
            "Forced break at byte 1 must also block `maa -> 媽` in candidate list"
        );

        // 1b. Trailing incomplete-prefix edge (`2c`) must also respect interior forced breaks:
        //     `m | h` (Yale) -> `唔h` and `m | a` (Jyutping) -> `唔a` (never merging across the break).
        comp.clear();
        comp.set_config(CantoneseScheme::Yale, true, 15, false);
        for ch in "mh".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        comp.forced_breaks.insert((0, 1));
        comp.redecode(&store, &cache);
        assert_eq!(comp.full_text(), "唔h");

        comp.clear();
        comp.set_config(CantoneseScheme::Jyutping, true, 15, false);
        for ch in "ma".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        comp.forced_breaks.insert((0, 1));
        comp.redecode(&store, &cache);
        assert_eq!(comp.full_text(), "唔a");

        // 2. `@CP:` phrase-tone delta matches `阿爸` on `aa3baa4` (Jyutping) & `abaah` (Yale)
        //    even though `@CR:爸` only lists `baa1`.
        comp.clear();
        comp.set_config(CantoneseScheme::Jyutping, true, 15, false);
        for ch in "aa3baa4".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "阿爸");
        comp.clear();
        comp.set_config(CantoneseScheme::Yale, true, 15, false);
        for ch in "abaah".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "阿爸");

        // 3. Exact-tone `@CT:` user phrases and exclusions (`粵調:jat6`).
        let mut ct_cache = UserLearningCache::default();
        ct_cache.unigrams.insert(
            "@CT:jat6".to_string(),
            vec![("晵".to_string(), -0.001, 0.0)],
        );
        ct_cache
            .exclusions
            .insert(("@CT:jat6".to_string(), "日".to_string()));
        comp.clear();
        comp.set_config(CantoneseScheme::Jyutping, true, 15, false);
        for ch in "jat6".chars() {
            comp.insert_key_char(ch, &store, &ct_cache);
        }
        assert_eq!(comp.full_text(), "晵");
        let jat6_cands = comp.collect_candidates(&store, &ct_cache);
        let q_cand = jat6_cands
            .iter()
            .find(|c| c.text == "晵")
            .expect("user @CT:jat6 candidate present");
        assert_eq!(q_cand.qstring, "@C:jat");
        assert_eq!(q_cand.delete_qstring.as_deref(), Some("@CT:jat6"));
        assert!(!jat6_cands.iter().any(|c| c.text == "日"));
    }

    #[test]
    fn test_sidney_lau_eduhk_extensions_and_raw_ascii_punct_helpers() {
        // Sidney Lau `sh` -> `s` and `ts` -> `c`
        let sh = parse_cantonese_syllable(CantoneseScheme::SidneyLau, "shing");
        assert!(sh.iter().any(|p| p.jyutping_base == "sing"), "Sidney Lau shing -> sing: {sh:?}");
        let ts = parse_cantonese_syllable(CantoneseScheme::SidneyLau, "tsin");
        assert!(ts.iter().any(|p| p.jyutping_base == "cin"), "Sidney Lau tsin -> cin: {ts:?}");

        // EduHK `z` alias + bare `y` / `yu` / `yue` / `yun` / `yut`
        let ez = parse_cantonese_syllable(CantoneseScheme::EduHK, "zan");
        assert!(ez.iter().any(|p| p.jyutping_base == "zan"), "EduHK zan -> zan: {ez:?}");
        for (inp, expect) in [
            ("y", "jyu"),
            ("yu", "jyu"),
            ("yue", "jyu"),
            ("yun", "jyun"),
            ("yuen", "jyun"),
            ("yut", "jyut"),
            ("yuet", "jyut"),
        ] {
            let p = parse_cantonese_syllable(CantoneseScheme::EduHK, inp);
            assert!(
                p.iter().any(|x| x.jyutping_base == expect),
                "EduHK '{inp}' should parse as '{expect}', got {p:?}"
            );
        }

        // Scheme-formatted single-syllable conversion for Phrase Editor & Reverse Lookup
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::Yale, "zan1", false), "jan");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::Jyutping, "zan1", false), "zan");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "ho2", false), "hoh");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::EduHK, "zan1", false), "dzan");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::EduHK, "zyu1", false), "dzy");
        assert!(format_reverse_lookup_for_scheme(CantoneseScheme::SidneyLau, &["ho2"]).contains("hoh2"));
        assert!(format_reverse_lookup_for_scheme(CantoneseScheme::EduHK, &["zan1"]).contains("dzan1"));

        // Raw ASCII text and punctuation candidate cycling
        let store = build_mini_cantonese_store();
        let mut cache = UserLearningCache::default();
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::Yale, true, 15, false);
        for ch in "heunggong".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        comp.insert_literal_slot(
            "_punctuation_,".to_string(),
            "，".to_string(),
            ",".to_string(),
            true,
            &store,
            &cache,
        );
        assert_eq!(comp.raw_ascii_text(), "heunggong,");
        assert!(!comp.is_cursor_before_end());
        assert!(comp.move_left(false));
        assert!(comp.is_cursor_before_end());

        // Move back to end over the punctuation literal and verify candidates include `，` and `、`
        comp.move_right(false);
        let p_cands = comp.collect_candidates(&store, &cache);
        assert!(p_cands.iter().all(|c| c.is_punctuation && c.qstring.is_empty()));
        assert!(p_cands.iter().any(|c| c.text == "，"));
        assert!(p_cands.iter().any(|c| c.text == "、"));
        if let Some(alt) = p_cands.iter().find(|c| c.text == "、").cloned() {
            comp.apply_candidate_choice(&alt, false, &store, &mut cache);
            assert!(comp.full_text().ends_with('、'));
        }
        // Selecting `……` after `。` and re-opening candidates still surfaces sibling alternatives (`。`, `.`, `⋯`)
        comp.insert_literal_slot(
            "_punctuation_>".to_string(),
            "。".to_string(),
            ".".to_string(),
            true,
            &store,
            &cache,
        );
        let dot_cands = comp.collect_candidates(&store, &cache);
        let ellipsis_choice = dot_cands
            .iter()
            .find(|c| c.text == "……")
            .expect("period alternatives should include ……")
            .clone();
        comp.apply_candidate_choice(&ellipsis_choice, false, &store, &mut cache);
        assert!(comp.full_text().ends_with("……"));
        let reopened = comp.collect_candidates(&store, &cache);
        assert_eq!(reopened[0].text, "……");
        assert!(reopened.iter().any(|c| c.text == "。"), "re-opened …… must still offer 。");
        assert!(reopened.iter().any(|c| c.text == "⋯"), "re-opened …… must still offer ⋯");
    }

    #[test]
    fn test_authentic_sidney_lau_and_all_syllable_four_scheme_bijection() {
        // Authentic Sidney Lau `kui` -> `keoi` (佢), `gui` -> `geoi` (句/居), `gooi` -> `gui` (攰), `wooi` -> `wui` (會)
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "keoi5", true), "kui5");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "geoi3", true), "gui3");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "gui6", true), "gooi6");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "wui6", true), "wooi6");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "bun2", true), "boon2");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::SidneyLau, "fu1", true), "foo1");

        let parsed_kui5 = parse_cantonese_syllable(CantoneseScheme::SidneyLau, "kui5");
        assert!(
            parsed_kui5.iter().any(|p| p.jyutping_base == "keoi" && p.tone == ToneFilter::Exact(5)),
            "Sidney Lau kui5 must parse to keoi5 (佢): {parsed_kui5:?}"
        );
        let parsed_gui3 = parse_cantonese_syllable(CantoneseScheme::SidneyLau, "gui3");
        assert!(
            parsed_gui3.iter().any(|p| p.jyutping_base == "geoi" && p.tone == ToneFilter::Exact(3)),
            "Sidney Lau gui3 must parse to geoi3 (句/據): {parsed_gui3:?}"
        );
        let parsed_gooi6 = parse_cantonese_syllable(CantoneseScheme::SidneyLau, "gooi6");
        assert!(
            parsed_gooi6.iter().any(|p| p.jyutping_base == "gui" && p.tone == ToneFilter::Exact(6)),
            "Sidney Lau gooi6 must parse to gui6 (攰): {parsed_gooi6:?}"
        );

        // End-to-end composer verification: typing `kui` in Sidney Lau decodes `佢` and `gui` decodes `句`/`居`
        let store = build_mini_cantonese_store();
        let cache = UserLearningCache::default();
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::SidneyLau, true, 15, false);
        for ch in "kui".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "佢", "Sidney Lau `kui` must decode 佢");
        comp.clear();
        for ch in "gui".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        let gui_cands = comp.collect_candidates(&store, &cache);
        assert!(gui_cands.iter().any(|c| c.text == "句"), "Sidney Lau `gui` must offer 句");
        assert!(gui_cands.iter().any(|c| c.text == "居"), "Sidney Lau `gui` must offer 居");

        // Exhaustive 4-scheme bijection check across all canonical syllables in cooked `KeyKeyLexicon.klm`
        // (when present on disk) plus a comprehensive built-in fallback inventory covering every final class.
        let mut toned_syllables: Vec<String> = vec![
            "m4", "ng5", "aa1", "hoeng1", "gong2", "zan1", "hai6", "keoi5", "geoi3", "geoi1",
            "gui6", "wui6", "bui1", "bun2", "gun1", "mut6", "fu1", "jyu1", "jyun4", "jyut6",
            "zyu1", "cyu5", "syu1", "zeoi1", "ceoi1", "seoi2", "deoi3", "neoi5", "leoi5",
            "ceon1", "seon3", "ceot1", "seot6", "goet4", "gwo3", "kwaa1", "gwai3", "kwai1",
            "ngo5", "ngoi3", "nei5", "hou2", "ji1", "jing1", "jit6", "juk6", "jung6", "waa6",
            "wan4", "wat6", "bing1", "ping4", "ming4", "fung1", "dung1", "tung4", "nung4",
            "lung4", "gok3", "kok3", "hok6", "soeng2", "coeng4", "zoeng1", "joeng4", "loek6",
        ]
        .into_iter()
        .map(|s| s.to_string())
        .collect();

        let klm_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("build")
            .join("data")
            .join("Databases")
            .join("KeyKeyLexicon.klm");
        if klm_path.exists() {
            if let Ok(klm) = LexiconStore::open_mmap_lightweight(&klm_path) {
                let mut seen: HashSet<String> = toned_syllables.iter().cloned().collect();
                for k in klm.unigram_keys_with_prefix(CANTONESE_TONED_PREFIX) {
                    if let Some(syl) = k.strip_prefix(CANTONESE_TONED_PREFIX) {
                        if seen.insert(syl.to_string()) {
                            toned_syllables.push(syl.to_string());
                        }
                    }
                }
                assert!(
                    toned_syllables.len() >= 500,
                    "Expected >= 500 @CT:* toned syllables from cooked KeyKeyLexicon.klm, got {}",
                    toned_syllables.len()
                );
            }
        }

        let schemes = [
            CantoneseScheme::Yale,
            CantoneseScheme::Jyutping,
            CantoneseScheme::SidneyLau,
            CantoneseScheme::EduHK,
        ];
        let mut failures: Vec<String> = Vec::new();
        for syl in &toned_syllables {
            let Some((base, Some(tone))) = split_jyutping_syllable(syl) else {
                continue;
            };
            for &scheme in &schemes {
                let formatted = jyutping_toned_to_scheme(scheme, syl, true);
                let parsed = parse_cantonese_syllable(scheme, &formatted);
                if !parsed
                    .iter()
                    .any(|p| p.jyutping_base == base && p.tone == ToneFilter::Exact(tone))
                {
                    failures.push(format!(
                        "{scheme:?}: '{syl}' -> '{formatted}' -> {parsed:?}"
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "Bijection failures ({}):\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn test_wave2a_all_scheme_prefixes_and_zero_initial_yu() {
        // A-10: Bare "c" in Yale & Sidney Lau (`ch...` initials) must be a valid Cantonese prefix.
        assert!(is_valid_cantonese_prefix(CantoneseScheme::Yale, "c"));
        assert!(is_valid_cantonese_prefix(CantoneseScheme::SidneyLau, "c"));
        assert!(is_valid_cantonese_prefix(CantoneseScheme::Yale, "ch"));
        assert!(is_valid_cantonese_prefix(CantoneseScheme::SidneyLau, "ch"));

        // A-15: Bare zero-initial "yu"/"yun"/"yut" are NOT canonical Jyutping bases so unprefixed
        // Yale `"yu,gwok"` resolves to `@C:jyu-gwok` (not nonexistent `@C:yu-gwok`).
        assert!(!is_valid_jyutping_base("yu"));
        assert!(!is_valid_jyutping_base("yun"));
        assert!(!is_valid_jyutping_base("yut"));
        assert!(is_valid_jyutping_base("jyu"));
        assert!(is_valid_jyutping_base("jyun"));
        assert!(is_valid_jyutping_base("jyut"));
        assert_eq!(
            parse_user_cantonese_qstring("yu,gwok", 2, true),
            Some("@C:jyu-gwok".to_string())
        );

        // Exhaustive all-syllables x 4-schemes x all-prefixes check over canonical syllables.
        let mut bases: Vec<String> = vec!["m".to_string(), "ng".to_string()];
        for &fin in JYUTPING_FINALS {
            if is_valid_jyutping_base(fin) {
                bases.push(fin.to_string());
            }
            for &init in JYUTPING_INITIALS {
                let b = format!("{init}{fin}");
                if is_valid_jyutping_base(&b) {
                    bases.push(b);
                }
            }
        }
        let schemes = [
            CantoneseScheme::Yale,
            CantoneseScheme::Jyutping,
            CantoneseScheme::SidneyLau,
            CantoneseScheme::EduHK,
        ];
        let mut prefix_failures = Vec::new();
        for base in &bases {
            let toned = format!("{base}1");
            for &scheme in &schemes {
                let surface = jyutping_toned_to_scheme(scheme, &toned, false);
                if surface.is_empty() || !surface.bytes().all(|b| b.is_ascii_lowercase()) {
                    continue;
                }
                for k in 1..=surface.len() {
                    let pfx = &surface[..k];
                    if !is_valid_cantonese_prefix(scheme, pfx) {
                        prefix_failures.push(format!("{scheme:?}: '{base}' -> '{surface}' failed at prefix '{pfx}'"));
                    }
                }
            }
        }
        assert!(
            prefix_failures.is_empty(),
            "Exhaustive 4-scheme prefix failures ({}):\n{}",
            prefix_failures.len(),
            prefix_failures.iter().take(20).cloned().collect::<Vec<_>>().join("\n")
        );
    }

    #[test]
    fn test_gboard_rime_syllable_integrity_4tier_dag_prefix_and_preedit() {
        let store = build_mini_cantonese_store();
        let mut cache = UserLearningCache::default();
        let mut comp = SmartCantoneseComposer::default();

        // 1. Minimal-store `formatted_preedit()` segmentation, apostrophe preservation, and cursor bar `|`.
        comp.set_config(CantoneseScheme::Yale, true, 20, false);
        for ch in "ngohaiheunggongyan".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.formatted_preedit(), "ngo hai heung gong yan");
        comp.move_left(false);
        assert_eq!(comp.formatted_preedit(), "ngo hai heung gong |yan");
        comp.clear();
        for ch in "ngo'hai".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.formatted_preedit(), "ngo'hai");

        // Interior cursor inside a leading multi-syllable segment (`heunggong` -> `香港` `0..2`, cursor=1)
        // must still show `|` (no vacuous `.all()` suppression).
        comp.clear();
        for ch in "heunggong".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "香港");
        assert_eq!(comp.formatted_preedit(), "heung gong");
        comp.move_left(false);
        assert_eq!(comp.formatted_preedit(), "heung |gong");

        // Cursor right after a leading punctuation literal with no pinned segment must show `|`.
        comp.clear();
        comp.insert_literal_slot(
            "_punctuation_,".to_string(),
            "，".to_string(),
            ",".to_string(),
            true,
            &store,
            &cache,
        );
        for ch in "heunggong".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        comp.move_home();
        comp.move_right(false);
        assert!(
            comp.formatted_preedit().contains('|'),
            "Cursor right after leading literal with no pins must show `|`, got {:?}",
            comp.formatted_preedit()
        );

        // 2. Full-corpus cooked lexicon checks (all 706 syllables, 4 schemes x 4 (fuzzy, abbrev) combos).
        let klm_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("build")
            .join("data")
            .join("Databases")
            .join("KeyKeyLexicon.klm");
        if !klm_path.exists() {
            return;
        }
        let klm = LexiconStore::open_mmap_lightweight(&klm_path).expect("open cooked KLM");
        let type_str = |c: &mut SmartCantoneseComposer, s: &str, u: &UserLearningCache| {
            c.clear();
            for ch in s.chars() {
                c.insert_key_char(ch, &klm, u);
            }
            (c.full_text(), c.collect_candidates(&klm, u))
        };

        // 2a. `mo` & `moh` across all 4 schemes x fuzzy={false, true} -> `麼` in Page 1, never `"唔我"`.
        for scheme in [
            CantoneseScheme::Yale,
            CantoneseScheme::Jyutping,
            CantoneseScheme::SidneyLau,
            CantoneseScheme::EduHK,
        ] {
            for fuzzy in [false, true] {
                comp.set_config(scheme, fuzzy, 20, false);
                for input in ["mo", "moh"] {
                    let (full, cands) = type_str(&mut comp, input, &cache);
                    let top10: Vec<&str> = cands.iter().take(10).map(|c| c.text.as_str()).collect();
                    assert_ne!(
                        full, "唔我",
                        "{scheme:?} fuzzy={fuzzy} `{input}` must never hijack to 唔我 (top10={top10:?})"
                    );
                    assert!(
                        top10.contains(&"麼"),
                        "{scheme:?} fuzzy={fuzzy} `{input}` missing 麼 in Page 1 (top10={top10:?})"
                    );
                    assert!(
                        !top10.contains(&"唔我") || top10.iter().position(|t| *t == "麼").unwrap() < top10.iter().position(|t| *t == "唔我").unwrap(),
                        "{scheme:?} fuzzy={fuzzy} `{input}` ranked 唔我 ahead of 麼 (top10={top10:?})"
                    );
                }
            }
        }

        // 2b. Previously hijacked Jyutping single syllables stay 1-syllable even when fuzzy=true.
        comp.set_config(CantoneseScheme::Jyutping, true, 20, false);
        for syl in [
            "mo", "haang", "cong", "jing", "caang", "caan", "haan", "gaam", "jim", "nim", "meng",
            "mak", "muk", "ngong", "ngon", "jeoi", "jaang",
        ] {
            let (full, cands) = type_str(&mut comp, syl, &cache);
            let top5: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            assert_eq!(
                full.chars().count(),
                1,
                "Jyutping fuzzy=true `{syl}` must stay 1-syllable, got `{full}` (top5={top5:?})"
            );
            assert_eq!(
                cands.first().map(|c| c.text.chars().count()),
                Some(1),
                "Jyutping fuzzy=true `{syl}` #1 candidate must be 1-char, got {top5:?}"
            );
        }

        // 2c. Explicit apostrophe cleanly unlocks 2-syllable phrases (`haa'ng` -> `下午`, `co'ng` -> `錯誤`).
        let (haa_ng, haa_cands) = type_str(&mut comp, "haa'ng", &cache);
        assert!(
            haa_ng == "下午" || haa_cands.iter().take(5).any(|c| c.text == "下午"),
            "`haa'ng` must produce 下午, got `{haa_ng}` top5={:?}",
            haa_cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
        assert_eq!(comp.formatted_preedit(), "haa'ng");
        let (co_ng, co_cands) = type_str(&mut comp, "co'ng", &cache);
        assert!(
            co_ng == "錯誤" || co_cands.iter().take(5).any(|c| c.text == "錯誤"),
            "`co'ng` must produce 錯誤, got `{co_ng}` top5={:?}",
            co_cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );

        // 2d. Unattested lazy strings still resolve cleanly without apostrophe (`maam` -> `唔啱`, `moi` -> `唔愛`, `msap` -> `五十`).
        for (input, expected) in [("maam", "唔啱"), ("moi", "唔愛"), ("msap", "五十")] {
            let (full, cands) = type_str(&mut comp, input, &cache);
            let top5: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            assert!(
                full == expected || top5.contains(&expected),
                "Unattested lazy `{input}` should surface `{expected}`, got `{full}` top5={top5:?}"
            );
        }

        // 2e. Forgiving cross-habit fallbacks in Jyutping (SidneyLau/Yale spellings when exact parse is empty).
        for (input, expected) in [
            ("cheung", "長"),
            ("jeung", "張"),
            ("heung", "香"),
            ("yuen", "完"),
            ("keui", "佢"),
            ("tsim", "簽"),
            ("foo", "夫"),
            ("shing", "成"),
            ("moon", "滿"),
        ] {
            let (_full, cands) = type_str(&mut comp, input, &cache);
            let top10: Vec<&str> = cands.iter().take(10).map(|c| c.text.as_str()).collect();
            assert!(
                top10.contains(&expected),
                "Jyutping cross-habit fallback `{input}` should include `{expected}` in top 10, got {top10:?}"
            );
        }

        // 2f. Trailing partial-syllable phrase prediction.
        for (input, expected) in [
            ("neih", "你好"),
            ("hoengg", "香港"),
            ("heungg", "香港"),
            ("mgois", "唔該晒"),
            ("gwongdungw", "廣東話"),
        ] {
            let (full, cands) = type_str(&mut comp, input, &cache);
            let top5: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            assert!(
                full == expected || top5.contains(&expected),
                "Trailing prefix `{input}` should surface `{expected}`, got `{full}` top5={top5:?}"
            );
        }

        // 2g. `@CI:` defaults ON, never hijacks phonetic syllables (`noh`/`goh`/`gok`),
        //     decodes `mgs`/`gdw`/`zhj` (Jyutping) + `jhy` (Yale) out of the box, and disables cleanly on explicit OFF.
        for (input, forbidden) in [
            ("noh", "南澳鄉"),
            ("goh", "吉安鄉"),
            ("gok", "膠氨芹"),
        ] {
            let (full, cands) = type_str(&mut comp, input, &cache);
            assert_ne!(
                full, forbidden,
                "Input `{input}` must not be hijacked by @CI: `{forbidden}`"
            );
            assert_ne!(
                cands.first().map(|c| c.text.as_str()),
                Some(forbidden),
                "Input `{input}` #1 candidate must not be `{forbidden}`"
            );
        }
        for (input, expected) in [("mgs", "唔該晒"), ("gdw", "廣東話"), ("zhj", "張學友")] {
            let (full, cands) = type_str(&mut comp, input, &cache);
            assert_eq!(full, expected, "Jyutping default-ON @CI: `{input}` should decode `{expected}`");
            assert_eq!(cands.first().map(|c| c.text.as_str()), Some(expected));
        }
        comp.set_phonological_abbreviations(false);
        for (input, disabled) in [("mgs", "唔該晒"), ("gdw", "廣東話"), ("zhj", "張學友")] {
            let (full, cands) = type_str(&mut comp, input, &cache);
            assert_ne!(full, disabled, "Explicit-OFF Jyutping `{input}` must not decode `{disabled}`");
            assert_ne!(cands.first().map(|c| c.text.as_str()), Some(disabled));
        }
        comp.set_phonological_abbreviations(true);
        comp.set_config(CantoneseScheme::Yale, true, 20, false);
        let (jhy_full, jhy_cands) = type_str(&mut comp, "jhy", &cache);
        assert_eq!(jhy_full, "張學友", "Yale default-ON @CI: `jhy` should decode `張學友`");
        assert_eq!(jhy_cands.first().map(|c| c.text.as_str()), Some("張學友"));
        comp.set_phonological_abbreviations(false);
        let (jhy_off, jhy_off_cands) = type_str(&mut comp, "jhy", &cache);
        assert_ne!(jhy_off, "張學友", "Disabled Yale `jhy` must not decode `張學友`");
        assert_ne!(jhy_off_cands.first().map(|c| c.text.as_str()), Some("張學友"));

        // 2h. Pinning first syllable in `keimo` updates `formatted_preedit()` to `"奇 mo"`.
        comp.set_config(CantoneseScheme::Yale, true, 20, false);
        let (_full, _cands) = type_str(&mut comp, "keimo", &cache);
        assert_eq!(comp.formatted_preedit(), "kei mo");
        comp.move_home();
        let kei_cands = comp.collect_candidates(&klm, &cache);
        let kei_choice = kei_cands.into_iter().find(|c| c.text == "奇").expect("奇");
        comp.apply_candidate_choice(&kei_choice, true, &klm, &mut cache);
        assert_eq!(comp.formatted_preedit(), "奇 mo");

        // Post-pin multi-syllable segment: frontier stays cursor-free, stepping inside `香港` shows `|`.
        // Also verifies Yale `keih` / `ngoh` edges never steal the `'h'` onset from `heunggong` / `hai`.
        let (_f2, _c2) = type_str(&mut comp, "keiheunggong", &cache);
        comp.move_home();
        let kc2 = comp.collect_candidates(&klm, &cache).into_iter().find(|c| c.text == "奇").expect("奇");
        comp.apply_candidate_choice(&kc2, true, &klm, &mut cache);
        assert_eq!(comp.formatted_preedit(), "奇 heung gong");
        assert!(comp.is_at_progressive_pin_frontier());
        comp.move_right(false);
        assert_eq!(comp.formatted_preedit(), "奇 heung |gong");
        assert!(!comp.is_at_progressive_pin_frontier());

        let (_f_nh, _c_nh) = type_str(&mut comp, "ngohai", &cache);
        comp.move_home();
        let ngo_c = comp.collect_candidates(&klm, &cache).into_iter().find(|c| c.text == "我").expect("我");
        comp.apply_candidate_choice(&ngo_c, true, &klm, &mut cache);
        assert_eq!(comp.formatted_preedit(), "我 hai");

        // Cursor between two already-pinned segments must show `|` (not treated as progressive frontier).
        let (_f3, _c3) = type_str(&mut comp, "sikfaanyat", &cache);
        comp.move_home();
        let p0 = comp.collect_candidates(&klm, &cache).into_iter().find(|c| c.text == "食").expect("食");
        comp.apply_candidate_choice(&p0, true, &klm, &mut cache);
        let p1 = comp.collect_candidates(&klm, &cache).into_iter().find(|c| c.text == "飯").expect("飯");
        comp.apply_candidate_choice(&p1, true, &klm, &mut cache);
        assert!(comp.is_at_progressive_pin_frontier());
        comp.move_left(false);
        assert!(!comp.is_at_progressive_pin_frontier());
        assert!(
            comp.formatted_preedit().contains('|'),
            "Cursor between two pinned segments must show `|`, got {:?}",
            comp.formatted_preedit()
        );
    }

    #[test]
    fn test_keith_exact_yale_plist_userdata_and_all_claimed_examples() {
        let klm_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("build")
            .join("data")
            .join("Databases")
            .join("KeyKeyLexicon.klm");
        if !klm_path.exists() {
            return;
        }
        let klm = LexiconStore::open_mmap_lightweight(&klm_path).expect("open cooked KLM");

        // Keith's exact SmartCantonese.plist: Yale, fuzzy=true, buf=15,
        // cursor_at_end=false, use_dynamic_frequency=true, allow_numeric_tone_input=false.
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::Yale, true, 15, false);
        comp.set_frequency_and_tone_options(true, false);

        // Populate Keith's exact user DB rows + extreme stress counts (80) & learned bigram (-0.15)
        // on `唔` + `我` to verify UNSEPARATED_SYLLABLE_SPLIT_PENALTY (-14.0) immunity.
        let mut cache = UserLearningCache::default();
        for (q, val, cnt, seq) in [
            ("@C:nei", "你", 3i64, 39i64),
            ("@C:ng", "唔", 80, 37),
            ("@C:mo", "麼", 9, 36),
            ("@C:kei", "奇", 3, 35),
            ("@C:ngo", "我", 80, 26),
            ("@C:m", "唔", 80, 4),
        ] {
            cache.overrides.insert(q.to_string(), val.to_string());
            cache
                .candidate_freqs
                .entry(q.to_string())
                .or_default()
                .insert(val.to_string(), (cnt, seq));
        }
        cache
            .bigrams
            .insert(("唔".to_string(), "@C:ngo".to_string(), "我".to_string()), -0.15);

        let type_str = |c: &mut SmartCantoneseComposer, s: &str, u: &UserLearningCache| {
            c.clear();
            for ch in s.chars() {
                c.insert_key_char(ch, &klm, u);
            }
            (c.full_text(), c.collect_candidates(&klm, u))
        };

        // Bullet 1 (Yale + heavy 唔/我 stress): mo/moh never hijack to 唔我, 麼 is #1 with Keith's freq.
        for inp in ["mo", "moh"] {
            let (full, cands) = type_str(&mut comp, inp, &cache);
            let top10: Vec<&str> = cands.iter().take(10).map(|c| c.text.as_str()).collect();
            assert_ne!(full, "唔我", "Yale `{inp}` must never hijack to 唔我 (top10={top10:?})");
            assert_eq!(full, "麼", "Yale `{inp}` with Keith's @C:mo freq must decode 麼 (top10={top10:?})");
            assert_eq!(cands.first().map(|c| c.text.as_str()), Some("麼"));
        }
        // Empty-cache Bullet 1: 麼/魔/摩/摸/磨 on Page 1 for `mo` (and low-register 麼/魔/摩/磨 for `moh`).
        let empty = UserLearningCache::default();
        let (mo_empty_full, mo_empty_cands) = type_str(&mut comp, "mo", &empty);
        let mo_top10: Vec<&str> = mo_empty_cands.iter().take(10).map(|c| c.text.as_str()).collect();
        assert_ne!(mo_empty_full, "唔我");
        for ch in ["麼", "魔", "摩", "摸", "磨"] {
            assert!(
                mo_top10.contains(&ch),
                "Yale empty-cache `mo` missing `{ch}` on Page 1 (top10={mo_top10:?})"
            );
        }
        let (_moh_f, moh_c) = type_str(&mut comp, "moh", &empty);
        let moh_top10: Vec<&str> = moh_c.iter().take(10).map(|c| c.text.as_str()).collect();
        for ch in ["麼", "魔", "摩", "磨"] {
            assert!(
                moh_top10.contains(&ch),
                "Yale empty-cache `moh` missing `{ch}` on Page 1 (top10={moh_top10:?})"
            );
        }

        // Single syllables including cross-habit Jyutping `cong`/`caang`/`coeng`/`zoeng`/`jeoi` stay 1-char in Yale.
        for syl in ["haang", "cong", "jing", "caang", "jaang", "coeng", "zoeng", "jeoi"] {
            let (full, cands) = type_str(&mut comp, syl, &cache);
            let top5: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            assert_eq!(
                full.chars().count(),
                1,
                "Yale `{syl}` must stay 1-char, got `{full}` (top5={top5:?})"
            );
            assert!(!matches!(full.as_str(), "下午" | "錯誤" | "也唔"));
        }
        // Explicit apostrophe and unattested lazy splits in Yale.
        for (inp, expected) in [
            ("haa'ng", "下午"),
            ("co'ng", "錯誤"),
            ("maam", "唔啱"),
            ("moi", "唔愛"),
            ("msap", "五十"),
        ] {
            let (full, cands) = type_str(&mut comp, inp, &empty);
            let top5: Vec<&str> = cands.iter().take(5).map(|c| c.text.as_str()).collect();
            assert!(
                full == expected || top5.contains(&expected),
                "Yale `{inp}` should surface `{expected}`, got `{full}` (top5={top5:?})"
            );
        }

        // Bullet 2: `@CI:` defaults ON, never hijacks colloquial syllables, decodes `mgs`/`gdw`
        // + Yale `jhy` / Jyutping `zhj` out of the box, and disables cleanly on explicit OFF.
        assert!(comp.enable_phonological_abbreviations);
        for (inp, forbidden) in [("noh", "南澳鄉"), ("goh", "吉安鄉"), ("gok", "膠氨芹")] {
            let (full, cands) = type_str(&mut comp, inp, &empty);
            assert_ne!(full, forbidden, "Yale `{inp}` hijacked by @CI: `{forbidden}`");
            assert_ne!(cands.first().map(|c| c.text.as_str()), Some(forbidden));
        }
        for (scheme, seqs) in [
            (
                CantoneseScheme::Yale,
                [("mgs", "唔該晒"), ("gdw", "廣東話"), ("jhy", "張學友")],
            ),
            (
                CantoneseScheme::Jyutping,
                [("mgs", "唔該晒"), ("gdw", "廣東話"), ("zhj", "張學友")],
            ),
        ] {
            comp.set_config(scheme, true, 15, false);
            comp.set_phonological_abbreviations(true);
            for (inp, expected) in seqs {
                let (full, cands) = type_str(&mut comp, inp, &empty);
                assert_eq!(full, expected, "{scheme:?} default-ON @CI: `{inp}` should decode `{expected}`");
                assert_eq!(cands.first().map(|c| c.text.as_str()), Some(expected));
            }
            comp.set_phonological_abbreviations(false);
            for (inp, disabled) in seqs {
                let (full, cands) = type_str(&mut comp, inp, &empty);
                assert_ne!(full, disabled, "{scheme:?} explicit-OFF `{inp}` must not decode `{disabled}`");
                assert_ne!(cands.first().map(|c| c.text.as_str()), Some(disabled));
            }
        }

        // Bullet 3: cross-habit Jyutping spellings work in Yale, and SidneyLau spellings work in Jyutping.
        comp.set_config(CantoneseScheme::Yale, true, 15, false);
        assert!(is_valid_cantonese_prefix(CantoneseScheme::Yale, "z"));
        for (inp, expected) in [
            ("cong", "倉"),
            ("caang", "撐"),
            ("coeng", "長"),
            ("zoeng", "張"),
            ("zeoi", "最"),
        ] {
            let (_f, cands) = type_str(&mut comp, inp, &empty);
            let top15: Vec<&str> = cands.iter().take(15).map(|c| c.text.as_str()).collect();
            assert!(
                top15.contains(&expected),
                "Yale cross-habit `{inp}` should include `{expected}` in top 15, got {top15:?}"
            );
        }

        // Trailing-prefix predictions in BOTH Yale and Jyutping.
        // In Yale, `neih` keeps `#1 == 你` AND puts `你好` on Page 1 (`top 10`).
        for (inp, expected) in [
            ("hoengg", "香港"),
            ("heungg", "香港"),
            ("mgois", "唔該晒"),
            ("gwongdungw", "廣東話"),
        ] {
            let (full, cands) = type_str(&mut comp, inp, &empty);
            let top10: Vec<&str> = cands.iter().take(10).map(|c| c.text.as_str()).collect();
            assert!(
                full == expected || top10.contains(&expected),
                "Yale trailing-prefix `{inp}` should surface `{expected}` in top 10, got `{full}` ({top10:?})"
            );
        }
        let (y_neih_full, y_neih_cands) = type_str(&mut comp, "neih", &empty);
        let y_neih_top10: Vec<&str> = y_neih_cands.iter().take(10).map(|c| c.text.as_str()).collect();
        assert_eq!(y_neih_full, "你", "Yale `neih` must decode #1 `你`, got `{y_neih_full}`");
        assert_eq!(y_neih_cands.first().map(|c| c.text.as_str()), Some("你"));
        assert!(
            y_neih_top10.contains(&"你好"),
            "Yale `neih` must surface `你好` on Page 1 (top10={y_neih_top10:?})"
        );

        // Regression for head-of-line blocking & user-used low-score trailing-prefix phrases:
        // Heavy user frequency on `@C:nei-hai -> 你喺` (-7.265) must NOT block `你好` (-4.60) off
        // Page 1 on Yale `neih`, and heavy `@C:mo-hak -> 摸黑` / `@C:mo-hap -> 磨合` must NOT push
        // `麼` off Page 1 on Yale `moh` even when `@C:mo` has no user frequency.
        let mut hol_cache = cache.clone();
        for (q, val, cnt, seq) in [
            ("@C:nei-hai", "你喺", 12i64, 50i64),
            ("@C:mo-hak", "摸黑", 12, 51),
            ("@C:mo-hap", "磨合", 12, 52),
        ] {
            hol_cache
                .candidate_freqs
                .entry(q.to_string())
                .or_default()
                .insert(val.to_string(), (cnt, seq));
        }
        let (yn_hol_full, yn_hol_cands) = type_str(&mut comp, "neih", &hol_cache);
        let yn_hol_top10: Vec<&str> = yn_hol_cands.iter().take(10).map(|c| c.text.as_str()).collect();
        assert_eq!(yn_hol_full, "你", "Yale populated-cache `neih` must keep #1 `你`");
        assert!(
            yn_hol_top10.contains(&"你好"),
            "Yale populated-cache `neih` must keep `你好` on Page 1 despite lower-scoring user-used `你喺` (top10={yn_hol_top10:?})"
        );
        let mut moh_phrase_cache = UserLearningCache::default();
        for (q, val, cnt, seq) in [
            ("@C:mo-hak", "摸黑", 12i64, 51i64),
            ("@C:mo-hap", "磨合", 12, 52),
        ] {
            moh_phrase_cache
                .candidate_freqs
                .entry(q.to_string())
                .or_default()
                .insert(val.to_string(), (cnt, seq));
        }
        let (_ym_f, ym_c) = type_str(&mut comp, "moh", &moh_phrase_cache);
        let ym_top10: Vec<&str> = ym_c.iter().take(10).map(|c| c.text.as_str()).collect();
        assert!(
            ym_top10.contains(&"麼"),
            "Yale `moh` must keep `麼` on Page 1 despite heavy user-used `摸黑`/`磨合` (top10={ym_top10:?})"
        );

        // Sidney Lau cross-habit spellings also resolve directly under Yale.
        for (inp, expected) in [
            ("cheung", "長"),
            ("jeung", "張"),
            ("heung", "香"),
            ("yuen", "完"),
            ("keui", "佢"),
            ("tsim", "簽"),
            ("foo", "夫"),
            ("shing", "成"),
            ("moon", "滿"),
        ] {
            let (_f, cands) = type_str(&mut comp, inp, &empty);
            let top15: Vec<&str> = cands.iter().take(15).map(|c| c.text.as_str()).collect();
            assert!(
                top15.contains(&expected),
                "Yale cross-habit `{inp}` should include `{expected}` in top 15, got {top15:?}"
            );
        }

        // In Jyutping, `neih` decodes/surfaces `#1 你好`.
        comp.set_config(CantoneseScheme::Jyutping, true, 15, false);
        let (j_neih_full, j_neih_cands) = type_str(&mut comp, "neih", &empty);
        assert!(
            j_neih_full == "你好" || j_neih_cands.first().map(|c| c.text.as_str()) == Some("你好"),
            "Jyutping `neih` must put `你好` at #1, got `{j_neih_full}` top5={:?}",
            j_neih_cands.iter().take(5).map(|c| &c.text).collect::<Vec<_>>()
        );
        for (inp, expected) in [
            ("cheung", "長"),
            ("jeung", "張"),
            ("heung", "香"),
            ("yuen", "完"),
            ("keui", "佢"),
            ("tsim", "簽"),
            ("foo", "夫"),
            ("shing", "成"),
            ("moon", "滿"),
        ] {
            let (_f, cands) = type_str(&mut comp, inp, &empty);
            let top10: Vec<&str> = cands.iter().take(10).map(|c| c.text.as_str()).collect();
            assert!(
                top10.contains(&expected),
                "Jyutping cross-habit `{inp}` should include `{expected}` in top 10, got {top10:?}"
            );
        }

        // Tone suffixes (`yatv`, `sikqq`) never leak candidates ending immediately before a tone
        // suffix (`0..9`/`v`/`x`/`q`, e.g. `raw_end == 3` on `yatv` -> `日` tone 6); valid shorter
        // syllable prefixes like `ya` (`raw_end == 2`, before `'t'`) stay allowed in Tier 3c.
        comp.set_config(CantoneseScheme::Yale, true, 15, false);
        for (inp, expected, forbidden_tone) in [("yatv", "一", "日"), ("sikqq", "食", "色")] {
            let (full, cands) = type_str(&mut comp, inp, &empty);
            assert_eq!(full, expected);
            let bad: Vec<(&str, usize)> = cands
                .iter()
                .filter(|c| {
                    matches!(
                        inp.as_bytes().get(c.raw_end),
                        Some(b'0'..=b'9' | b'v' | b'x' | b'q')
                    )
                })
                .map(|c| (c.text.as_str(), c.raw_end))
                .collect();
            assert!(
                bad.is_empty() && !cands.iter().any(|c| c.text == forbidden_tone),
                "Yale `{inp}` leaked pre-tone-suffix candidate or wrong tone `{forbidden_tone}`: bad={bad:?}"
            );
        }

        // Progressive live pin at end of buffer (`was_at_end == true`, NO `move_home()`):
        // pinning `奇` on `keimo` keeps cursor at end for BOTH move_cursor_after=true and false,
        // so subsequent letters append at the end (`keimoyat`, never `keiyatmo`) and Backspace deletes tail.
        let mut mut_cache = cache.clone();
        for move_after in [true, false] {
            let (_f, cands) = type_str(&mut comp, "keimo", &mut_cache);
            let kei = cands.into_iter().find(|c| c.text == "奇").expect("奇 in keimo");
            comp.apply_candidate_choice(&kei, move_after, &klm, &mut mut_cache);
            assert!(!comp.is_cursor_before_end(), "was_at_end pin must keep cursor at end (move_after={move_after})");
            assert_eq!(comp.formatted_preedit(), "奇 mo");
            for ch in "yat".chars() {
                comp.insert_key_char(ch, &klm, &mut_cache);
            }
            assert_eq!(comp.raw_ascii_text(), "keimoyat", "typing after end-of-buffer pin must append (move_after={move_after})");
            assert!(comp.backspace(&klm, &mut_cache));
            assert_eq!(comp.raw_ascii_text(), "keimoya", "backspace after end-of-buffer pin must delete tail");
        }
        // `MoveCursorAfterSelection = false` progressive completion on `keimo` -> `奇麼`.
        let (_f, cands) = type_str(&mut comp, "keimo", &mut_cache);
        let kei = cands.into_iter().find(|c| c.text == "奇").expect("奇");
        comp.apply_candidate_choice(&kei, false, &klm, &mut mut_cache);
        let mo_cands = comp.collect_candidates(&klm, &mut_cache);
        let me = mo_cands.into_iter().find(|c| c.text == "麼").expect("麼");
        comp.apply_candidate_choice(&me, false, &klm, &mut mut_cache);
        assert!(comp.is_active_clause_all_pinned() && !comp.is_cursor_before_end());
        assert_eq!(comp.full_text(), "奇麼");
    }

    #[test]
    fn test_newyale_default_multi_habit_and_jyutping_last_rules() {
        assert_eq!(CantoneseScheme::default(), CantoneseScheme::NewYale);
        assert_eq!(CantoneseScheme::from_name(""), CantoneseScheme::NewYale);
        assert_eq!(CantoneseScheme::from_name("NewYale"), CantoneseScheme::NewYale);
        assert_eq!(CantoneseScheme::from_name("新耶魯"), CantoneseScheme::NewYale);
        assert_eq!(CantoneseScheme::from_name("Yale"), CantoneseScheme::Yale);
        assert_eq!(CantoneseScheme::from_name("Jyutping"), CantoneseScheme::Jyutping);
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::NewYale, "zan1", false), "jan");
        assert_eq!(jyutping_toned_to_scheme(CantoneseScheme::NewYale, "hai6", false), "hai");

        // Unprefixed user phrase reading obeys Jyutping-last (`jan hai` -> Yale `zan-hai` 真係),
        // while canonical DB export `"粵:zan,hai"` round-trips losslessly as `@C:zan-hai` and
        // `"粵:jan,hai"` round-trips as `@C:jan-hai`.
        assert_eq!(
            parse_user_cantonese_qstring("jan hai", 2, true),
            Some("@C:zan-hai".to_string())
        );
        assert_eq!(
            parse_user_cantonese_qstring("newyale:jan,hai", 2, true),
            Some("@C:zan-hai".to_string())
        );
        assert_eq!(
            parse_user_cantonese_qstring("粵:zan,hai", 2, true),
            Some("@C:zan-hai".to_string())
        );
        assert_eq!(
            parse_user_cantonese_qstring("粵:jan,hai", 2, true),
            Some("@C:jan-hai".to_string())
        );
        assert_eq!(
            parse_user_cantonese_qstring("zeon git", 2, true),
            Some("@C:zeon-git".to_string())
        );

        // NewYale `parse_cantonese_syllable` places non-Jyutping readings strictly before Jyutping on colliding `j-` keys.
        for (key, non_jp_base, jp_base) in [
            ("jan", "zan", "jan"),
            ("jau", "zau", "jau"),
            ("jat", "zat", "jat"),
            ("ji", "zi", "ji"),
            ("jyu", "zyu", "jyu"),
        ] {
            let parsed = parse_cantonese_syllable(CantoneseScheme::NewYale, key);
            let pos_non = parsed
                .iter()
                .position(|p| p.jyutping_base == non_jp_base)
                .unwrap_or_else(|| panic!("NewYale `{key}` missing non-Jyutping `{non_jp_base}`: {parsed:?}"));
            let pos_jp = parsed
                .iter()
                .position(|p| p.jyutping_base == jp_base)
                .unwrap_or_else(|| panic!("NewYale `{key}` missing Jyutping `{jp_base}`: {parsed:?}"));
            assert!(
                pos_non < pos_jp,
                "NewYale `{key}` must rank non-Jyutping `{non_jp_base}` (#{pos_non}) before Jyutping `{jp_base}` (#{pos_jp})"
            );
        }

        // NewYale v1.0.0 everyday HK & historical two-branch 1888/1947 spellings.
        for (key, expected_base) in [
            ("ho", "hou"),
            ("euh", "oe"),
            ("oon", "wun"),
            ("hom", "ham"),
            ("hop", "hap"),
            ("shueng", "soeng"),
            ("dong", "dung"),
            ("lok", "luk"),
            ("hock", "hok"),
            ("yick", "jik"),
        ] {
            let parsed = parse_cantonese_syllable(CantoneseScheme::NewYale, key);
            assert!(
                parsed.iter().any(|p| p.jyutping_base == expected_base),
                "NewYale v1.0.0 `{key}` must parse `{expected_base}`, got: {parsed:?}"
            );
        }

        // Default composer (`CantoneseScheme::NewYale`) decodes multi-habit HK phrases (`orhaiheungkongyan`)
        // and prioritizes Yale `真係` over Jyutping `人係` on `janhai`, while still accommodating Jyutping `zoenghokjau`.
        let mut store_unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        store_unigrams.insert("@C:ngo".to_string(), vec![("我".to_string(), -2.1, -0.3)]);
        store_unigrams.insert("@C:hai".to_string(), vec![("係".to_string(), -2.2, -0.3)]);
        store_unigrams.insert("@C:hoeng".to_string(), vec![("香".to_string(), -2.5, -0.3)]);
        store_unigrams.insert("@C:gong".to_string(), vec![("港".to_string(), -2.5, -0.3)]);
        store_unigrams.insert("@C:jan".to_string(), vec![("人".to_string(), -2.0, -0.3)]);
        store_unigrams.insert("@C:zan".to_string(), vec![("真".to_string(), -2.3, -0.3)]);
        store_unigrams.insert("@C:zoeng".to_string(), vec![("張".to_string(), -2.5, -0.3)]);
        store_unigrams.insert("@C:hok".to_string(), vec![("學".to_string(), -2.5, -0.3)]);
        store_unigrams.insert("@C:jau".to_string(), vec![("友".to_string(), -2.5, -0.3)]);
        store_unigrams.insert("@C:ngo-hai".to_string(), vec![("我係".to_string(), -1.8, -0.25)]);
        store_unigrams.insert("@C:hoeng-gong-jan".to_string(), vec![("香港人".to_string(), -1.7, -0.25)]);
        store_unigrams.insert("@C:zan-hai".to_string(), vec![("真係".to_string(), -2.1, -0.25)]);
        store_unigrams.insert("@C:jan-hai".to_string(), vec![("人係".to_string(), -2.1, -0.25)]);
        store_unigrams.insert("@C:zoeng-hok-jau".to_string(), vec![("張學友".to_string(), -1.8, -0.25)]);
        let bytes = crate::klm::build_klm_bytes(&crate::klm::KlmBuildInput {
            version: "newyale-test".to_string(),
            unigrams: store_unigrams,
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
        let cache = UserLearningCache::default();
        let mut comp = SmartCantoneseComposer::default();
        assert_eq!(comp.scheme, CantoneseScheme::NewYale);

        for ch in "orhaiheungkongyan".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "我係香港人");

        comp.clear();
        for ch in "janhai".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "真係", "NewYale `janhai` must prefer Yale `真係` over Jyutping `人係`");

        for seq in ["cheonghokyow", "jeunghokyau", "zoenghokjau"] {
            comp.clear();
            for ch in seq.chars() {
                comp.insert_key_char(ch, &store, &cache);
            }
            assert_eq!(comp.full_text(), "張學友", "NewYale `{seq}` must decode `張學友`");
        }
    }

    #[test]
    fn test_scheme_native_phonological_initial_abbreviations() {
        // 1. Canonical 25-symbol onset code helper
        assert_eq!(jyutping_bases_to_onset_code(&["m", "goi", "saai"]).as_deref(), Some("mgs"));
        assert_eq!(jyutping_bases_to_onset_code(&["gwong", "dung", "waa"]).as_deref(), Some("Gdw"));
        assert_eq!(jyutping_bases_to_onset_code(&["kwong", "wing"]).as_deref(), Some("Kw"));
        assert_eq!(jyutping_bases_to_onset_code(&["ngo", "hai"]).as_deref(), Some("Nh"));
        assert_eq!(jyutping_bases_to_onset_code(&["zoeng", "hok", "jau"]).as_deref(), Some("zhj"));
        assert_eq!(jyutping_bases_to_onset_code(&["jyun", "long"]).as_deref(), Some("Yl"));
        assert_eq!(jyutping_bases_to_onset_code(&["caa", "siu", "baau"]).as_deref(), Some("csb"));
        assert_eq!(jyutping_bases_to_onset_code(&["ngo"]), None); // <2 syllables rejected
        assert_eq!(jyutping_bases_to_onset_code(&["a", "b", "c", "d", "e", "f", "g"]), None); // >6 rejected
        assert!(is_cantonese_qstring("@CI:mgs"));

        // 2. Self-contained KLM verifying all 5 schemes, digraphs, Jyutping-last, hard single-syllable
        //    disqualification, apostrophe escape, trailing-prefix priority, fuzzy `n<->l`, live user
        //    phrases, dynamic frequency promotion, and canonical `@C:` exclusions.
        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        unigrams.insert("@C:fuk".to_string(), vec![("福".to_string(), -2.0, -0.2)]);
        unigrams.insert("@C:mo".to_string(), vec![("摸".to_string(), -5.27, -0.30)]);
        unigrams.insert("@C:ho".to_string(), vec![("可".to_string(), -2.50, -0.30)]);
        unigrams.insert("@C:fo".to_string(), vec![("火".to_string(), -4.20, -0.30)]);
        unigrams.insert("@C:m".to_string(), vec![("唔".to_string(), -2.28, -0.30)]);
        unigrams.insert("@C:sik".to_string(), vec![("食".to_string(), -1.8, -0.2)]);
        unigrams.insert("@C:faan".to_string(), vec![("飯".to_string(), -1.9, -0.2)]);
        unigrams.insert("@C:sik-faan".to_string(), vec![("食飯".to_string(), -6.50, -0.1)]);
        unigrams.insert("@CI:mgs".to_string(), vec![("唔該晒\tm-goi-saai".to_string(), -1.0, -0.1)]);
        unigrams.insert("@CI:Gdw".to_string(), vec![("廣東話\tgwong-dung-waa".to_string(), -1.0, -0.1)]);
        unigrams.insert("@CI:zhj".to_string(), vec![("張學友\tzoeng-hok-jau".to_string(), -1.1, -0.1)]);
        unigrams.insert("@CI:jhj".to_string(), vec![("一號印\tjat-hou-jan".to_string(), -0.5, -0.1)]);
        unigrams.insert("@CI:csb".to_string(), vec![("叉燒包\tcaa-siu-baau".to_string(), -1.2, -0.1)]);
        unigrams.insert("@CI:cst".to_string(), vec![("叉燒湯\tcaa-siu-tong".to_string(), -1.2, -0.1)]);
        unigrams.insert("@CI:fuk".to_string(), vec![("返屋企\tfaan-uk-kei".to_string(), -1.0, -0.1)]);
        unigrams.insert("@CI:nh".to_string(), vec![("你好\tnei-hou".to_string(), -1.0, -0.1)]);
        unigrams.insert("@CI:sikf".to_string(), vec![("四億工夫\tsei-jik-gung-fu".to_string(), -0.5, -0.1)]);
        unigrams.insert("@CI:moho".to_string(), vec![("賣屋換屋\tmaai-ok-wun-ok".to_string(), -0.5, -0.1)]);
        unigrams.insert("@CI:fom".to_string(), vec![("返澳門\tfaan-ou-mun".to_string(), -0.5, -0.1)]);
        unigrams.insert(
            "@CI:hg".to_string(),
            vec![
                ("香港\thoeng-gong".to_string(), -1.0, -0.1),
                ("行街\thaang-gaai".to_string(), -1.9, -0.1),
            ],
        );

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test-ci-2026".to_string(),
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
        let mut cache = UserLearningCache::default();

        let type_str = |c: &mut SmartCantoneseComposer, s: &str, u: &UserLearningCache| {
            c.clear();
            for ch in s.chars() {
                c.insert_key_char(ch, &store, u);
            }
            (c.full_text(), c.collect_candidates(&store, u))
        };

        // All 5 schemes + 2-letter digraphs + Jyutping-last (`jhy`: Yale `張學友` beats Jyutping `一號印`
        // even though `@CI:jhj` has higher corpus log_prob -0.5 vs -1.1!).
        for (scheme, seq, expected) in [
            (CantoneseScheme::NewYale, "jhy", "張學友"),
            (CantoneseScheme::NewYale, "dzhj", "張學友"),
            (CantoneseScheme::NewYale, "chsb", "叉燒包"),
            (CantoneseScheme::NewYale, "gwdw", "廣東話"),
            (CantoneseScheme::NewYale, "gdw", "廣東話"),
            (CantoneseScheme::Yale, "jhy", "張學友"),
            (CantoneseScheme::Yale, "chsb", "叉燒包"),
            (CantoneseScheme::Yale, "gwdw", "廣東話"),
            (CantoneseScheme::SidneyLau, "chsb", "叉燒包"),
            (CantoneseScheme::SidneyLau, "tsst", "叉燒湯"),
            (CantoneseScheme::EduHK, "dzhj", "張學友"),
            (CantoneseScheme::EduHK, "tssb", "叉燒包"),
            (CantoneseScheme::Jyutping, "zhj", "張學友"),
            (CantoneseScheme::Jyutping, "csb", "叉燒包"),
        ] {
            let mut comp = SmartCantoneseComposer::new(scheme, false, 20, false);
            assert!(comp.enable_phonological_abbreviations, "{scheme:?} must default @CI: ON");
            let (full, cands) = type_str(&mut comp, seq, &cache);
            assert_eq!(full, expected, "{scheme:?} `{seq}` should decode `{expected}` by default");
            assert_eq!(cands.first().map(|c| c.text.as_str()), Some(expected));
            comp.set_phonological_abbreviations(false);
            assert_ne!(
                type_str(&mut comp, seq, &cache).0,
                expected,
                "{scheme:?} explicit-OFF `{seq}` must not decode `{expected}`"
            );
        }

        // Hard Single-Syllable Disqualification: unseparated `fuk` stays `福` (never `返屋企`),
        // while explicit apostrophe `f'u'k` unlocks `返屋企`.
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::NewYale, false, 20, false);
        assert!(SmartCantoneseComposer::default().enable_phonological_abbreviations);
        assert!(SmartCantoneseComposer::default().enable_mixed_phonological_abbreviations);
        let (fuk_full, fuk_cands) = type_str(&mut comp, "fuk", &cache);
        assert_eq!(fuk_full, "福");
        assert!(!fuk_cands.iter().any(|c| c.text == "返屋企"));
        let (fuk_apos, fuk_apos_cands) = type_str(&mut comp, "f'u'k", &cache);
        assert_eq!(fuk_apos, "返屋企");
        assert_eq!(fuk_apos_cands.first().map(|c| c.text.as_str()), Some("返屋企"));

        // Structural lexicographic DP invariant (`!has_abbrev` > `has_abbrev`):
        // even when `@CI:` phrases have user-used `-0.50` scores, BOTH low-scoring 2-syllable
        // unphrased full decodes (`moho` -> `摸可` -8.67, `fom` -> `火唔` -7.38) AND lower-prob
        // trailing-prefix phrases (`sikf` -> `食飯` -6.50, total -7.30) strictly win preedit & #1!
        let mut boosted_cache = cache.clone();
        for (q, txt) in [
            ("@C:sei-jik-gung-fu", "四億工夫"),
            ("@C:maai-ok-wun-ok", "賣屋換屋"),
            ("@C:faan-ou-mun", "返澳門"),
        ] {
            boosted_cache
                .candidate_freqs
                .entry(q.to_string())
                .or_default()
                .insert(txt.to_string(), (5, 50));
        }
        let (moho_full, moho_cands) = type_str(&mut comp, "moho", &boosted_cache);
        assert_eq!(moho_full, "摸可", "unphrased full decode `moho` (-8.67) must strictly beat @CI:");
        assert_eq!(moho_cands.first().map(|c| c.text.as_str()), Some("摸可"));
        let (fom_full, fom_cands) = type_str(&mut comp, "fom", &boosted_cache);
        assert_eq!(fom_full, "火唔", "unphrased full decode `fom` (-7.38) must strictly beat user-used @CI:");
        assert_eq!(fom_cands.first().map(|c| c.text.as_str()), Some("火唔"));
        let (sikf_full, sikf_cands) = type_str(&mut comp, "sikf", &boosted_cache);
        assert_eq!(sikf_full, "食飯", "lower-prob trailing-prefix `sikf` (-6.50) must strictly beat user-used @CI:");
        assert_eq!(sikf_cands.first().map(|c| c.text.as_str()), Some("食飯"));

        // Strict `Jyutping` (`FuzzyLazySounds = false`) keeps `lh` distinct from `nh` (`你好`)
        // until `FuzzyLazySounds = true`, whereas default `NewYale` includes 1-hop spoken lazy
        // onsets out of the box (`lh -> 你好`).
        comp.set_config(CantoneseScheme::Jyutping, false, 20, false);
        let (lh_jp_off, _) = type_str(&mut comp, "lh", &cache);
        assert_ne!(lh_jp_off, "你好");
        comp.set_config(CantoneseScheme::Jyutping, true, 20, false);
        let (lh_jp_on, _) = type_str(&mut comp, "lh", &cache);
        assert_eq!(lh_jp_on, "你好");
        comp.set_config(CantoneseScheme::NewYale, false, 20, false);
        let (lh_ny_default, _) = type_str(&mut comp, "lh", &cache);
        assert_eq!(lh_ny_default, "你好");
        comp.set_config(CantoneseScheme::NewYale, true, 20, false);

        // Live `user_cache.unigrams` `@C:` custom phrase (`glw -> 九龍灣`) works automatically.
        cache.unigrams.insert(
            "@C:gau-lung-waan".to_string(),
            vec![("九龍灣".to_string(), -0.5, -0.1)],
        );
        let (glw_full, glw_cands) = type_str(&mut comp, "glw", &cache);
        assert_eq!(glw_full, "九龍灣");
        assert_eq!(glw_cands[0].qstring, "@C:gau-lung-waan");

        // Dynamic user frequency on canonical `@C:haang-gaai` promotes `行街` over `香港` on `hg`,
        // and canonical `@C:` exclusion hides `香港`.
        let (hg_before, hg_cands_before) = type_str(&mut comp, "hg", &cache);
        assert_eq!(hg_before, "香港");
        assert_eq!(hg_cands_before[1].text, "行街");
        assert_eq!(hg_cands_before[1].qstring, "@C:haang-gaai");
        cache
            .candidate_freqs
            .entry("@C:haang-gaai".to_string())
            .or_default()
            .insert("行街".to_string(), (1, 10));
        let (hg_after, hg_cands_after) = type_str(&mut comp, "hg", &cache);
        assert_eq!(hg_after, "行街");
        assert_eq!(hg_cands_after.first().map(|c| c.text.as_str()), Some("行街"));
        cache
            .exclusions
            .insert(("@C:hoeng-gong".to_string(), "香港".to_string()));
        let (_, hg_after_excl) = type_str(&mut comp, "hg", &cache);
        assert!(!hg_after_excl.iter().any(|c| c.text == "香港"));
    }

    #[test]
    fn test_cantonese_anchor_pin_metadata_and_forced_break_bounds() {
        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        unigrams.insert("@C:m".to_string(), vec![("唔".to_string(), -2.28, -0.30)]);
        unigrams.insert(
            "@CI:Gdw".to_string(),
            vec![("廣東話\tgwong-dung-waa".to_string(), -1.0, -0.1)],
        );
        unigrams.insert(
            "@CI:mgs".to_string(),
            vec![
                ("唔該晒\tm-goi-saai".to_string(), -1.0, -0.1),
                ("唔敢想\tm-gam-soeng".to_string(), -1.8, -0.1),
            ],
        );
        unigrams.insert(
            "@CI:hg".to_string(),
            vec![
                ("香港\thoeng-gong".to_string(), -1.0, -0.1),
                ("行街\thaang-gaai".to_string(), -1.9, -0.1),
            ],
        );

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test-ci-pin-break-2026".to_string(),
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
        let mut cache = UserLearningCache::default();

        // 1. Pinning digraph-onset `@CI:Gdw` (`gwdw` -> `廣東話`) retains exact canonical bases,
        //    `@C:gwong-dung-waa` qstring, and `[(0,2),(2,3),(3,4)]` spans across redecode so
        //    mid-buffer deletion of `東` deletes `d` (leaving `gww`, NOT `gdw` -> `廣東話`).
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::NewYale, false, 20, false);
        comp.set_phonological_abbreviations(true);
        for ch in "gwdw".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "廣東話");
        let cands = comp.collect_candidates(&store, &cache);
        let gdw_choice = cands
            .iter()
            .find(|c| c.text == "廣東話")
            .expect("廣東話 candidate must appear on gwdw")
            .clone();
        assert_eq!(gdw_choice.slot_raw_spans, vec![(0, 2), (2, 3), (3, 4)]);
        assert_eq!(gdw_choice.slot_bases, vec!["gwong", "dung", "waa"]);
        comp.apply_candidate_choice(&gdw_choice, false, &store, &mut cache);
        assert_eq!(comp.segments().len(), 1);
        assert_eq!(comp.segments()[0].qstring, "@C:gwong-dung-waa");
        assert_eq!(comp.segments()[0].slot_bases, vec!["gwong", "dung", "waa"]);
        assert_eq!(comp.segments()[0].slot_raw_spans, vec![(0, 2), (2, 3), (3, 4)]);

        // Move left once (`cursor = 2`, right after `東`) and press Backspace: removes `d` (`2..3`).
        assert!(comp.move_left(false));
        assert_eq!(comp.cursor_slot(), 2);
        assert!(comp.backspace(&store, &cache));
        assert_eq!(comp.raw_ascii_text(), "gww");
        assert_ne!(comp.full_text(), "廣東話");

        // 2. Post-pin bigram learning: pinning `香港` on `hg` right after pinned `廣東話` on `gwdwhg`
        //    records `("廣東話", "@C:hoeng-gong", "香港")` because the pinned segment kept `@C:gwong-dung-waa`.
        comp.clear();
        for ch in "gwdw".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        let gdw_pin = comp
            .collect_candidates(&store, &cache)
            .into_iter()
            .find(|c| c.text == "廣東話")
            .unwrap();
        comp.apply_candidate_choice(&gdw_pin, false, &store, &mut cache);
        for ch in "hg".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "廣東話香港");
        let hg_choice = comp
            .collect_candidates(&store, &cache)
            .into_iter()
            .find(|c| c.text == "香港" && c.raw_start == 4 && c.raw_end == 6)
            .expect("香港 anchor candidate must appear on trailing hg after pinned 廣東話");
        comp.apply_candidate_choice(&hg_choice, false, &store, &mut cache);
        assert!(
            cache.bigrams.contains_key(&(
                "廣東話".to_string(),
                "@C:hoeng-gong".to_string(),
                "香港".to_string()
            )),
            "pinned @CI: segment must preserve @C: qstring for downstream bigram learning"
        );

        // 3. Forced `Tab` break between `mgs` and `hg` in `mgshg` must bound `@CI:` candidate
        //    queries on both sides in forward and end-of-block modes.
        comp.clear();
        for ch in "mgshg".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        comp.forced_breaks.insert((0, 3));
        comp.redecode(&store, &cache);
        assert_eq!(comp.full_text(), "唔該晒香港");

        // Forward mode (cursor at end -> progressive anchor at 0, and explicit cursor = 0): offers `唔敢想`.
        let fwd_end_cands = comp.collect_candidates(&store, &cache);
        assert!(
            fwd_end_cands.iter().any(|c| c.text == "唔敢想"),
            "forward progressive mode must offer `唔敢想` for left forced-break clause `mgs`"
        );
        comp.move_home();
        let fwd_home_cands = comp.collect_candidates(&store, &cache);
        assert!(
            fwd_home_cands.iter().any(|c| c.text == "唔敢想"),
            "forward cursor=0 mode must offer `唔敢想` for left forced-break clause `mgs`"
        );

        // Forward mode at slot 3 (`hg` clause): offers `行街`.
        comp.move_right(false);
        comp.move_right(false);
        comp.move_right(false);
        assert_eq!(comp.cursor_slot(), 3);
        let fwd_right_cands = comp.collect_candidates(&store, &cache);
        assert!(
            fwd_right_cands.iter().any(|c| c.text == "行街"),
            "forward cursor=3 mode must offer `行街` for right forced-break clause `hg`"
        );

        // End-of-block mode (`cursor_at_end_of_target_block = true`, cursor at end): offers `行街`.
        comp.set_config(CantoneseScheme::NewYale, false, 20, true);
        comp.move_end();
        let end_block_cands = comp.collect_candidates(&store, &cache);
        assert!(
            end_block_cands.iter().any(|c| c.text == "行街"),
            "end-of-block mode must offer `行街` for right forced-break clause `hg`"
        );
    }

    #[test]
    fn test_lazy_onset_abbreviations_and_opt_in_mixed_spelling() {
        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        for (q, ch, p) in [
            ("@C:fuk", "福", -2.0),
            ("@C:om", "庵", -2.5),
            ("@C:dung", "凍", -2.4),
            ("@C:ning", "檸", -2.7),
            ("@C:caa", "茶", -2.4),
            ("@C:gwong", "廣", -2.3),
            ("@C:waa", "話", -2.3),
            ("@C:sik", "食", -2.2),
            ("@C:faan", "飯", -2.3),
            ("@C:saai", "晒", -2.5),
            ("@C:baau", "包", -2.5),
            ("@C:zoeng", "張", -2.4),
            ("@C:jau", "友", -2.4),
            ("@C:m", "唔", -2.1),
            ("@C:goi", "該", -2.4),
            ("@C:mo", "摸", -2.6),
            ("@C:ho", "可", -2.6),
            ("@C:fo", "火", -2.6),
            ("@C:zim", "尖", -2.8),
            ("@C:saa", "沙", -2.8),
            ("@C:zeoi", "咀", -2.9),
            ("@C:sam", "深", -2.8),
            ("@C:seoi", "水", -2.8),
            ("@C:bou", "埗", -3.0),
            ("@C:gwan", "軍", -2.8),
            ("@C:ou", "澳", -2.8),
            ("@C:gong", "講", -2.72),
            ("@C:hou", "好", -2.35),
        ] {
            unigrams.insert(q.to_string(), vec![(ch.to_string(), p, -0.2)]);
        }
        unigrams.insert(
            "@C:sik-faan".to_string(),
            vec![("食飯".to_string(), -2.3, -0.2)],
        );
        unigrams.insert(
            "@C:ngo".to_string(),
            vec![("我".to_string(), -2.15, -0.2)],
        );
        unigrams.insert(
            "@C:di".to_string(),
            vec![("啲".to_string(), -2.38, -0.2)],
        );
        unigrams.insert(
            "@C:ngo-di".to_string(),
            vec![("我啲".to_string(), -3.04, -0.2)],
        );
        unigrams.insert(
            "@C:gong-di".to_string(),
            vec![("講啲".to_string(), -4.46, -0.2)],
        );
        unigrams.insert(
            "@C:hou-di".to_string(),
            vec![("好啲".to_string(), -2.40, -0.2)],
        );
        unigrams.insert(
            "@C:o".to_string(),
            (0..15u32)
                .map(|i| {
                    let ch = char::from_u32(0x5500 + i).unwrap();
                    (ch.to_string(), -4.5 - 0.05 * (i as f32), -0.2)
                })
                .collect(),
        );
        unigrams.insert(
            "@CI:nh".to_string(),
            vec![("你好\tnei-hou".to_string(), -1.9, -0.1)],
        );
        unigrams.insert(
            "@CI:nd".to_string(),
            vec![("你哋\tnei-dei".to_string(), -2.0, -0.1)],
        );
        unigrams.insert(
            "@CI:dnc".to_string(),
            vec![("凍檸茶\tdung-ning-caa".to_string(), -2.2, -0.1)],
        );
        unigrams.insert(
            "@CI:Nd".to_string(),
            vec![("我哋\tngo-dei".to_string(), -1.95, -0.1)],
        );
        unigrams.insert(
            "@CI:Nm".to_string(),
            vec![("外賣\tngoi-maai".to_string(), -2.2, -0.1)],
        );
        unigrams.insert(
            "@CI:fuk".to_string(),
            vec![("返屋企\tfaan-uk-kei".to_string(), -2.0, -0.1)],
        );
        unigrams.insert(
            "@CI:mgs".to_string(),
            vec![("唔該晒\tm-goi-saai".to_string(), -1.8, -0.1)],
        );
        unigrams.insert(
            "@CI:Gdw".to_string(),
            vec![("廣東話\tgwong-dung-waa".to_string(), -1.8, -0.1)],
        );
        unigrams.insert(
            "@CI:sf".to_string(),
            vec![
                ("舒服\tsyu-fuk".to_string(), -1.7, -0.1),
                ("食飯\tsik-faan".to_string(), -2.3, -0.1),
            ],
        );
        unigrams.insert(
            "@CI:csb".to_string(),
            vec![("叉燒包\tcaa-siu-baau".to_string(), -2.1, -0.1)],
        );
        unigrams.insert(
            "@CI:zhj".to_string(),
            vec![("張學友\tzoeng-hok-jau".to_string(), -2.0, -0.1)],
        );
        unigrams.insert(
            "@CI:zsz".to_string(),
            vec![("尖沙咀\tzim-saa-zeoi".to_string(), -2.1, -0.1)],
        );
        unigrams.insert(
            "@CI:ssb".to_string(),
            vec![("深水埗\tsam-seoi-bou".to_string(), -2.2, -0.1)],
        );
        unigrams.insert(
            "@CI:zGo".to_string(),
            vec![("將軍澳\tzoeng-gwan-ou".to_string(), -2.15, -0.1)],
        );
        unigrams.insert(
            "@CI:sg".to_string(),
            (0..30u32)
                .map(|i| {
                    if i == 26 {
                        ("收工\tsau-gung".to_string(), -3.8, -0.1)
                    } else {
                        let ch2 = char::from_u32(0x4E00 + i).unwrap();
                        (format!("詞{ch2}\tsi-go"), -2.0 - 0.05 * (i as f32), -0.1)
                    }
                })
                .collect(),
        );
        unigrams.insert(
            "@CI:moho".to_string(),
            vec![("賣屋換屋\tmaai-ok-wun-ok".to_string(), -0.5, -0.1)],
        );
        unigrams.insert(
            "@CI:fom".to_string(),
            vec![("返澳門\tfaan-ou-mun".to_string(), -0.5, -0.1)],
        );
        unigrams.insert(
            "@CI:sikf".to_string(),
            vec![("四億工夫\tsei-jik-gung-fu".to_string(), -0.5, -0.1)],
        );

        let klm_bytes = build_klm_bytes(&KlmBuildInput {
            version: "test-lazy-mixed-2026".to_string(),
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
        .expect("build lazy/mixed test klm");
        let store = LexiconStore::from_owned_bytes(klm_bytes).expect("load lazy/mixed test klm");
        let mut cache = UserLearningCache::default();

        let type_str = |comp: &mut SmartCantoneseComposer, s: &str, c: &UserLearningCache| {
            comp.clear();
            for ch in s.chars() {
                comp.insert_key_char(ch, &store, c);
            }
            (comp.full_text(), comp.collect_candidates(&store, c))
        };

        // 1. Both switches default ON and disable cleanly when explicitly set OFF.
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::NewYale, false, 20, false);
        assert!(comp.enable_phonological_abbreviations);
        assert!(comp.enable_mixed_phonological_abbreviations);
        assert_eq!(type_str(&mut comp, "dlc", &cache).0, "凍檸茶");
        assert_eq!(type_str(&mut comp, "dunglc", &cache).0, "凍檸茶");
        comp.set_phonological_abbreviations(false);
        comp.set_mixed_phonological_abbreviations(false);
        assert_ne!(type_str(&mut comp, "dlc", &cache).0, "凍檸茶");
        assert_ne!(type_str(&mut comp, "dunglc", &cache).0, "凍檸茶");

        // 2. Default NewYale (`fuzzy_lazy_sounds = false`) with `首字母簡拼` ON (and mixed OFF):
        comp.set_phonological_abbreviations(true);
        assert_eq!(type_str(&mut comp, "lh", &cache).0, "你好");
        assert_eq!(type_str(&mut comp, "ld", &cache).0, "你哋");
        assert_eq!(type_str(&mut comp, "dlc", &cache).0, "凍檸茶");
        assert_eq!(type_str(&mut comp, "tst", &cache).0, "尖沙咀");
        assert_eq!(type_str(&mut comp, "ssp", &cache).0, "深水埗");
        assert_eq!(type_str(&mut comp, "tko", &cache).0, "將軍澳");
        let mut sl_comp = SmartCantoneseComposer::new(CantoneseScheme::SidneyLau, false, 20, false);
        sl_comp.set_phonological_abbreviations(true);
        assert_eq!(type_str(&mut sl_comp, "tst", &cache).0, "尖沙咀");
        let mut jp_abbr = SmartCantoneseComposer::new(CantoneseScheme::Jyutping, false, 20, false);
        jp_abbr.set_phonological_abbreviations(true);
        assert_ne!(
            type_str(&mut jp_abbr, "tst", &cache).0,
            "尖沙咀",
            "strict Jyutping `tst` must not alias `zsz` (`尖沙咀`)"
        );
        let (_, od_cands) = type_str(&mut comp, "od", &cache);
        assert!(
            od_cands.iter().take(10).any(|c| c.text == "我哋"),
            "default NewYale `od` must surface 我哋 on Page 1 ahead of single-char `o` homophones, got {:?}",
            od_cands.iter().take(10).map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        let (_, om_apos_cands) = type_str(&mut comp, "o'm", &cache);
        assert!(
            om_apos_cands.iter().take(10).any(|c| c.text == "外賣"),
            "default NewYale `o'm` must surface 外賣 on Page 1 ahead of single-char `o` homophones, got {:?}",
            om_apos_cands.iter().take(10).map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        let (om_full, om_cands) = type_str(&mut comp, "om", &cache);
        assert_eq!(om_full, "庵", "unseparated `om` must stay single-syllable `庵`");
        assert!(!om_cands.iter().any(|c| c.text == "外賣"));
        let (fuk_full, _) = type_str(&mut comp, "fuk", &cache);
        assert_eq!(fuk_full, "福");
        assert_eq!(type_str(&mut comp, "f'u'k", &cache).0, "返屋企");

        // Deep `@CI:sg` (>24 entries) surfaces `收工` at #27 and 1-pick MRU promotes it to #1!
        let (_, sg_cands) = type_str(&mut comp, "sg", &cache);
        assert!(
            sg_cands.len() >= 30 && sg_cands.iter().any(|c| c.text == "收工"),
            "deep @CI:sg must expose >24 candidates including 收工, got {}",
            sg_cands.len()
        );
        cache
            .candidate_freqs
            .entry("@C:sau-gung".to_string())
            .or_default()
            .insert("收工".to_string(), (1, 10));
        let (sg_after, sg_after_cands) = type_str(&mut comp, "sg", &cache);
        assert_eq!(sg_after, "收工", "1-pick @C: MRU must promote 收工 to preedit #1 on sg");
        assert_eq!(sg_after_cands.first().map(|c| c.text.as_str()), Some("收工"));

        // 3. Independent `首字母混拼` (`enable_phonological_abbreviations = false`,
        //    `enable_mixed_phonological_abbreviations = true`):
        comp.set_phonological_abbreviations(false);
        comp.set_mixed_phonological_abbreviations(true);
        assert_ne!(
            type_str(&mut comp, "mgs", &cache).0,
            "唔該晒",
            "pure all-onset `mgs` must stay inactive when only mixed spelling is enabled"
        );
        assert_ne!(type_str(&mut comp, "dlc", &cache).0, "凍檸茶");
        for (inp, expected) in [
            ("mgsaai", "唔該晒"),
            ("dunglc", "凍檸茶"),
            ("dlcha", "凍檸茶"),
            ("dunglcha", "凍檸茶"),
            ("gwongdw", "廣東話"),
            ("gdwaa", "廣東話"),
            ("gwongdwaa", "廣東話"),
            ("sfaan", "食飯"),
            ("chasb", "叉燒包"),
            ("csbaau", "叉燒包"),
            ("jeunghy", "張學友"),
            ("jhyau", "張學友"),
            ("tsimst", "尖沙咀"),
            ("tstsui", "尖沙咀"),
        ] {
            let (full, cands) = type_str(&mut comp, inp, &cache);
            assert_eq!(full, expected, "NewYale opt-in mixed `{inp}` must decode `{expected}`");
            assert_eq!(
                cands.first().map(|c| c.text.as_str()),
                Some(expected),
                "NewYale opt-in mixed `{inp}` candidate #1 must be `{expected}`"
            );
        }
        let (_, sfaan_cands) = type_str(&mut comp, "sfaan", &cache);
        assert!(
            !sfaan_cands.iter().any(|c| c.text == "舒服"),
            "slot-by-slot verification must reject 舒服 on sfaan"
        );
        assert_eq!(type_str(&mut comp, "fuk", &cache).0, "福");
        assert_eq!(type_str(&mut comp, "om", &cache).0, "庵");
        let moho_full = type_str(&mut comp, "moho", &cache).0;
        assert!(
            moho_full == "摸可" || moho_full == "摸我",
            "full-syllable `moho` must stay a 2-char full decode (never @CI:moho 賣屋換屋), got {moho_full}"
        );
        assert_eq!(type_str(&mut comp, "fom", &cache).0, "火唔");
        assert_eq!(type_str(&mut comp, "houd", &cache).0, "好啲");
        assert_eq!(type_str(&mut comp, "sikf", &cache).0, "食飯");

        let mut jp_comp = SmartCantoneseComposer::new(CantoneseScheme::Jyutping, true, 20, false);
        jp_comp.set_mixed_phonological_abbreviations(true);
        assert_eq!(type_str(&mut jp_comp, "dlcaa", &cache).0, "凍檸茶");
        assert_eq!(type_str(&mut jp_comp, "caasb", &cache).0, "叉燒包");
        assert_eq!(type_str(&mut jp_comp, "zoenghj", &cache).0, "張學友");
    }

    #[test]
    fn test_v1031_issue30_jyutping_pin_boundary_and_no_sidney_lau_j_leak() {
        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        unigrams.insert("@C:duk".to_string(), vec![("讀".to_string(), -2.0, -0.1)]);
        unigrams.insert(
            "@C:jam".to_string(),
            vec![("音".to_string(), -2.2, -0.1), ("陰".to_string(), -2.0, -0.1)],
        );
        unigrams.insert("@C:jiu".to_string(), vec![("要".to_string(), -1.5, -0.1)]);
        unigrams.insert("@C:jan".to_string(), vec![("人".to_string(), -1.7, -0.1)]);
        unigrams.insert("@C:zi".to_string(), vec![("枝".to_string(), -1.4, -0.1)]);
        unigrams.insert("@C:coeng".to_string(), vec![("長".to_string(), -1.8, -0.1)]);
        unigrams.insert("@C:hoeng".to_string(), vec![("香".to_string(), -1.8, -0.1)]);
        unigrams.insert("@C:gong".to_string(), vec![("港".to_string(), -1.8, -0.1)]);
        unigrams.insert("@C:duk-jam".to_string(), vec![("讀音".to_string(), -2.5, -0.1)]);
        // Deliberately high-frequency Sidney Lau `jam` + `zi` (`枝`) and `duk-jam-zi` (`讀陰枝`)
        // plus a competing Jyutping `jam-jiu` (`陰要`) to prove BOTH fixes independently:
        // (1) strict Jyutping `j` must not leak Sidney Lau `zi` (`枝`), and
        // (2) pinning `0..6` (`讀音`) must never be crossed by an unpinned `3..7` trailing-prefix node.
        unigrams.insert("@C:jam-zi".to_string(), vec![("陰枝".to_string(), -1.2, -0.1)]);
        unigrams.insert("@C:duk-jam-zi".to_string(), vec![("讀陰枝".to_string(), -1.0, -0.1)]);
        unigrams.insert("@C:jam-jiu".to_string(), vec![("陰要".to_string(), -1.1, -0.1)]);
        unigrams.insert("@C:hoeng-gong".to_string(), vec![("香港".to_string(), -1.2, -0.1)]);

        let klm_bytes = build_klm_bytes(&KlmBuildInput {
            version: "test-issue30-2026".to_string(),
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
        .expect("build issue30 test klm");
        let store = LexiconStore::from_owned_bytes(klm_bytes).expect("load issue30 test klm");
        let mut cache = UserLearningCache::default();

        // 1. Strict Jyutping: `dukjamj` must NEVER leak Sidney Lau `zi` (`枝` / `讀陰枝`).
        let mut jp = SmartCantoneseComposer::new(CantoneseScheme::Jyutping, true, 20, false);
        for ch in "dukjamj".chars() {
            jp.insert_key_char(ch, &store, &cache);
        }
        let cands0 = jp.collect_candidates(&store, &cache);
        assert!(
            !cands0.iter().any(|c| c.text.contains('枝')),
            "Strict Jyutping `dukjamj` must not leak Sidney Lau `枝`, got {:?}",
            cands0.iter().map(|c| c.text.as_str()).collect::<Vec<_>>()
        );
        let dukjam_choice = cands0
            .iter()
            .find(|c| c.text == "讀音" && c.raw_start == 0 && c.raw_end == 6)
            .cloned()
            .expect("Strict Jyutping `dukjamj` must offer `讀音` (0..6)");

        // 2. Pinning `讀音` (0..6) on `dukjamj` must NOT be overridden by unpinned `3..7` (`陰要`),
        //    even though `6..7` (`j`) is incomplete (`is_incomplete = true`).
        jp.apply_candidate_choice(&dukjam_choice, false, &store, &mut cache);
        assert_eq!(
            jp.full_text(),
            "讀音j",
            "Pinning `讀音` (0..6) must keep `讀音` pinned + trailing `j` (never revert to `讀` + `陰要`)"
        );
        let cands_after_pin = jp.collect_candidates(&store, &cache);
        assert!(
            cands_after_pin.iter().any(|c| c.text == "要" && c.raw_start == 6 && c.raw_end == 7),
            "After pinning `讀音`, candidates must advance to trailing `j` (6..7) including `要`, got {:?}",
            cands_after_pin
                .iter()
                .map(|c| (&c.text, c.raw_start, c.raw_end))
                .collect::<Vec<_>>()
        );
        assert!(
            !cands_after_pin.iter().any(|c| c.text == "枝"),
            "Trailing `j` prefix candidates in strict Jyutping must not contain Sidney Lau `枝`"
        );

        // Selecting `要` (6..7) completes `讀音要` cleanly with zero reset loop back to `dukjamj`.
        let jiu_choice = cands_after_pin
            .iter()
            .find(|c| c.text == "要" && c.raw_start == 6 && c.raw_end == 7)
            .cloned()
            .expect("trailing `j` must offer `要`");
        jp.apply_candidate_choice(&jiu_choice, false, &store, &mut cache);
        assert_eq!(jp.full_text(), "讀音要");
        assert!(
            jp.first_unpinned_slot().is_none(),
            "Selecting `讀音` then `要` must pin all slots cleanly"
        );

        // 3. Forgiving non-Jyutping cross-habit fallback in Jyutping still works when Pass 0 is empty.
        jp.clear();
        for ch in "cheung".chars() {
            jp.insert_key_char(ch, &store, &cache);
        }
        assert!(
            jp.collect_candidates(&store, &cache).iter().any(|c| c.text == "長"),
            "Jyutping cross-habit fallback `cheung` must still surface `長`"
        );
        jp.clear();
        for ch in "heungg".chars() {
            jp.insert_key_char(ch, &store, &cache);
        }
        assert!(
            jp.full_text() == "香港"
                || jp.collect_candidates(&store, &cache).iter().any(|c| c.text == "香港"),
            "Jyutping cross-habit trailing prefix `heungg` must still surface `香港`"
        );

        // 4. NewYale still maps `j` prefix to `z` (`枝`).
        let mut ny = SmartCantoneseComposer::new(CantoneseScheme::NewYale, true, 20, false);
        ny.insert_key_char('j', &store, &cache);
        assert!(
            ny.collect_candidates(&store, &cache).iter().any(|c| c.text == "枝"),
            "NewYale `j` must retain Yale `j -> z` (`枝`)"
        );
    }

    #[test]
    fn test_v114_format_cantonese_candidate_jyutping_homographs_pinjam_and_guards() {
        use crate::klm::{build_klm_bytes, KlmBuildInput};
        use std::collections::BTreeMap;

        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        unigrams.insert("@C:aa".into(), vec![("阿".into(), -2.5, 0.0)]);
        unigrams.insert("@C:baa".into(), vec![("爸".into(), -2.5, 0.0)]);
        unigrams.insert("@C:aa-baa".into(), vec![("阿爸".into(), -1.5, 0.0)]);
        unigrams.insert("@C:hoeng".into(), vec![("香".into(), -2.5, 0.0)]);
        unigrams.insert("@C:gong".into(), vec![("港".into(), -2.5, 0.0)]);
        unigrams.insert("@C:hoeng-gong".into(), vec![("香港".into(), -1.5, 0.0)]);
        unigrams.insert("@CR:行".into(), vec![("haang4 hong4 hang4".into(), -1.0, 0.0)]);
        unigrams.insert("@CR:好".into(), vec![("hou2 hou3".into(), -1.0, 0.0)]);
        unigrams.insert("@CR:香".into(), vec![("hoeng1".into(), -1.0, 0.0)]);
        unigrams.insert("@CR:港".into(), vec![("gong2".into(), -1.0, 0.0)]);
        unigrams.insert("@CR:阿".into(), vec![("aa3".into(), -1.0, 0.0)]);
        unigrams.insert("@CR:爸".into(), vec![("baa1".into(), -1.0, 0.0)]);
        unigrams.insert("@CR:女".into(), vec![("neoi5".into(), -1.0, 0.0)]);
        unigrams.insert("@CP:aa-baa".into(), vec![("阿爸:34".into(), -1.0, 0.0)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "1.1.4-test".into(),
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

        let mk = |text: &str,
                  qstring: &str,
                  delete_qstring: Option<&str>,
                  slot_bases: &[&str],
                  is_punctuation: bool| CantoneseCandidateChoice {
            text: text.to_string(),
            entry_idx: 0,
            raw_start: 0,
            raw_end: 1,
            start_slot: 0,
            span_len: text.chars().count().max(1),
            qstring: qstring.to_string(),
            delete_qstring: delete_qstring.map(|s| s.to_string()),
            is_punctuation,
            score: 0.0,
            slot_bases: slot_bases.iter().map(|s| s.to_string()).collect(),
            slot_raw_spans: Vec::new(),
            segment_char_lens: Vec::new(),
        };

        // 1. Homograph disambiguation via slot_bases (`行`: `haang4` vs `hong4`).
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("行", "@C:haang", None, &["haang"], false)),
            "haang4"
        );
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("行", "@C:hong", None, &["hong"], false)),
            "hong4"
        );

        // 2. Explicit numeric-tone `@CT:` overrides default `@CR:[0]` (`好` typed as `hou3` -> `hou3`).
        assert_eq!(
            format_cantonese_candidate_jyutping(
                &store,
                &mk("好", "@C:hou", Some("@CT:hou3"), &["hou"], false)
            ),
            "hou3"
        );
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("好", "@C:hou", None, &["hou"], false)),
            "hou2"
        );

        // 3. Compound changed-tone `@CP:` (`阿爸` -> `aa3 baa4`, NOT `aa3 baa1`).
        assert_eq!(
            format_cantonese_candidate_jyutping(
                &store,
                &mk("阿爸", "@C:aa-baa", None, &["aa", "baa"], false)
            ),
            "aa3 baa4"
        );

        // 4. Multi-character standard phrase via `@CR:` (`香港` -> `hoeng1 gong2`).
        assert_eq!(
            format_cantonese_candidate_jyutping(
                &store,
                &mk("香港", "@C:hoeng-gong", None, &["hoeng", "gong"], false)
            ),
            "hoeng1 gong2"
        );

        // 5. Lazy-sound fuzzy input (`leoi` -> `女` `@CR:` `neoi5`) and `@C:@ny:` empty slot_bases fallback.
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("女", "@C:leoi", None, &["leoi"], false)),
            "neoi5"
        );
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("女", "@C:@ny:nui", None, &[""], false)),
            "neoi5"
        );

        // 6. Punctuation and unindexed non-Jyutping tokens return empty string (noise floor).
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("，", "@C:,", None, &[], true)),
            ""
        );
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, &mk("ABC", "", None, &[], false)),
            ""
        );

        // 7. Combined multi-segment Tier-1 sentence (`阿爸` + `香港`) preserves component `@CP:aa-baa`
        //    changed-tone (`aa3 baa4`) even when `@CP:aa-baa-hoeng-gong` is absent.
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::Jyutping, false, 15, false);
        let cache = UserLearningCache::default();
        for ch in "aabaahoenggong".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        let cands = comp.collect_candidates(&store, &cache);
        let combined = cands
            .iter()
            .find(|c| c.text == "阿爸香港")
            .expect("combined Tier-1 candidate `阿爸香港` must be produced");
        assert_eq!(combined.segment_char_lens, vec![2, 2]);
        assert_eq!(
            format_cantonese_candidate_jyutping(&store, combined),
            "aa3 baa4 hoeng1 gong2"
        );
    }

    #[test]
    fn test_v116_spoken_sentence_bigram_homophone_vs_phrase_preservation() {
        let mut unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        unigrams.insert("@C:keoi".into(), vec![("佢".into(), -2.25, -0.30)]);
        // Deliberately rank `華` slightly above `話` in unigram so ONLY the spoken bigram flips `佢話`.
        unigrams.insert(
            "@C:waa".into(),
            vec![("華".into(), -2.60, -0.30), ("話".into(), -2.75, -0.30)],
        );
        unigrams.insert("@C:ngo".into(), vec![("我".into(), -2.15, -0.30)]);
        unigrams.insert("@C:hai".into(), vec![("係".into(), -2.20, -0.30)]);
        // Attested 2-char phrase `我係` must NEVER be split by an anchored spoken bigram `我 -> 係`.
        unigrams.insert("@C:ngo-hai".into(), vec![("我係".into(), -2.10, -0.25)]);
        // Weaker attested phrase (`佢知` at -5.50 vs `佢`=-2.25, `知`=-2.75) with phrase-bounded bigram (-2.65)
        // must STILL decode as 1 single phrase segment (phrase -5.45 > split -5.50).
        unigrams.insert(
            "@C:zi".into(),
            vec![("之".into(), -2.60, -0.30), ("知".into(), -2.75, -0.30)],
        );
        unigrams.insert("@C:keoi-zi".into(), vec![("佢知".into(), -5.50, -0.25)]);

        let bigrams = vec![
            ("佢".to_string(), "@C:waa".to_string(), "話".to_string(), -2.35),
            ("我".to_string(), "@C:hai".to_string(), "係".to_string(), -1.90),
            ("佢".to_string(), "@C:zi".to_string(), "知".to_string(), -2.65),
        ];
        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "1.1.6-spoken-bi".into(),
            unigrams,
            bigrams,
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
        let cache = UserLearningCache::default();
        let mut comp = SmartCantoneseComposer::new(CantoneseScheme::Jyutping, false, 15, false);

        for ch in "keoiwaa".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(
            comp.full_text(),
            "佢話",
            "anchored spoken bigram must disambiguate `佢話` over higher-unigram `佢華`"
        );

        comp.clear();
        for ch in "ngohai".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "我係");
        assert_eq!(
            comp.segments().len(),
            1,
            "anchored spoken bigram `我 -> 係` must never split attested 2-char phrase `我係`"
        );

        comp.clear();
        for ch in "keoizi".chars() {
            comp.insert_key_char(ch, &store, &cache);
        }
        assert_eq!(comp.full_text(), "佢知");
        assert_eq!(
            comp.segments().len(),
            1,
            "phrase-bounded spoken bigram (-2.65) must preserve weaker attested phrase `佢知` (-5.50) as 1 segment"
        );
    }
}
