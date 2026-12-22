//! Pure-Rust OpenVanilla `.cin` table parser, sorted lookup, wildcard matcher,
//! and user `DataTables/Generic/*.cin` discovery.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Canonical UI language buckets shared across `EngineRust` (normalizing `-` and `_` locale tags).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiLocale {
    ZhHk,
    ZhCn,
    En,
}

impl UiLocale {
    pub fn from_tag(locale: &str) -> Self {
        let trimmed = locale.trim();
        if trimmed.eq_ignore_ascii_case("en")
            || trimmed
                .get(..3)
                .map_or(false, |p| p.eq_ignore_ascii_case("en-") || p.eq_ignore_ascii_case("en_"))
        {
            return Self::En;
        }
        if trimmed.eq_ignore_ascii_case("zh_CN")
            || trimmed.eq_ignore_ascii_case("zh-CN")
            || trimmed.eq_ignore_ascii_case("zh_SG")
            || trimmed.eq_ignore_ascii_case("zh-SG")
            || trimmed.get(..7).map_or(false, |p| {
                p.eq_ignore_ascii_case("zh-Hans") || p.eq_ignore_ascii_case("zh_Hans")
            })
        {
            return Self::ZhCn;
        }
        Self::ZhHk
    }

    pub const fn pick<'a>(self, hk: &'a str, cn: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::ZhHk => hk,
            Self::ZhCn => cn,
            Self::En => en,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CinHeader {
    pub id: String,
    pub ename: String,
    pub cname: String,
    pub tcname: String,
    pub scname: String,
    pub selkey: String,
    pub endkey: String,
    pub case_sensitive: bool,
    pub max_keystroke: Option<usize>,
    pub auto_compose: Option<bool>,
}

impl CinHeader {
    pub fn localized_name(&self, locale: &str) -> String {
        format_cin_localized_name(
            &self.id,
            &self.ename,
            &self.cname,
            &self.tcname,
            &self.scname,
            locale,
        )
    }

    /// Reads the lightweight `.cin` header + metadata and skips `%keyname` + `%chardef`
    /// without allocating maps or entry strings, returning `(header, record_start, record_end)`.
    pub fn decode_header_and_skip_body_versioned(
        buf: &[u8],
        pos: &mut usize,
        has_metadata: bool,
    ) -> Result<(Self, usize, usize), String> {
        let start = *pos;
        let id = read_str(buf, pos)?;
        let ename = read_str(buf, pos)?;
        let cname = read_str(buf, pos)?;
        let tcname = read_str(buf, pos)?;
        let scname = read_str(buf, pos)?;
        let selkey = read_str(buf, pos)?;
        let endkey = read_str(buf, pos)?;
        let (flags, mk_raw) = if has_metadata {
            let next_pos = pos
                .checked_add(4)
                .ok_or_else(|| "CinTable metadata offset overflow".to_string())?;
            if next_pos > buf.len() {
                return Err("truncated CinTable metadata".to_string());
            }
            let f = buf[*pos];
            let mk = u16::from_le_bytes([buf[*pos + 2], buf[*pos + 3]]) as usize;
            *pos = next_pos;
            (f, mk)
        } else {
            (0u8, 0usize)
        };

        let kn_len = read_u32(buf, pos)? as usize;
        for _ in 0..kn_len {
            skip_str(buf, pos)?;
            skip_str(buf, pos)?;
        }
        let ent_len = read_u32(buf, pos)? as usize;
        for _ in 0..ent_len {
            skip_str(buf, pos)?;
            let vc = read_u32(buf, pos)? as usize;
            for _ in 0..vc {
                skip_str(buf, pos)?;
            }
        }
        let end = *pos;

        let case_sensitive = if has_metadata {
            (flags & 0x01) != 0
        } else {
            CinTable::is_case_sensitive_id(&id)
        };
        let max_keystroke = if has_metadata && (flags & 0x02) != 0 && (1..=128).contains(&mk_raw) {
            Some(mk_raw)
        } else {
            None
        };
        let auto_compose = if has_metadata && (flags & 0x04) != 0 {
            Some((flags & 0x08) != 0)
        } else {
            None
        };

        Ok((
            Self {
                id,
                ename,
                cname,
                tcname,
                scname,
                selkey,
                endkey,
                case_sensitive,
                max_keystroke,
                auto_compose,
            },
            start,
            end,
        ))
    }
}

fn format_cin_localized_name(
    id: &str,
    ename: &str,
    cname: &str,
    tcname: &str,
    scname: &str,
    locale: &str,
) -> String {
    match UiLocale::from_tag(locale) {
        UiLocale::ZhHk => {
            if !tcname.is_empty() {
                return tcname.to_string();
            }
            if !cname.is_empty() {
                return cname.to_string();
            }
        }
        UiLocale::ZhCn => {
            if !scname.is_empty() {
                return scname.to_string();
            }
            if !cname.is_empty() {
                return cname.to_string();
            }
        }
        UiLocale::En => {}
    }
    if !ename.is_empty() {
        return ename.to_string();
    }
    if !cname.is_empty() {
        return cname.to_string();
    }
    if !tcname.is_empty() {
        return tcname.to_string();
    }
    if !scname.is_empty() {
        return scname.to_string();
    }
    if id.len() > 12 && id.starts_with("Generic-") && id.ends_with("-cin") {
        return id[8..id.len() - 4].to_string();
    }
    id.to_string()
}

#[derive(Debug, Clone)]
pub struct CinTable {
    pub id: String,
    pub ename: String,
    pub cname: String,
    pub tcname: String,
    pub scname: String,
    pub selkey: String,
    pub endkey: String,
    pub case_sensitive: bool,
    pub max_keystroke: Option<usize>,
    pub auto_compose: Option<bool>,
    pub keynames: BTreeMap<String, String>,
    /// Sorted by `(key, insertion_order)` via `BTreeMap<key, Vec<value>>`.
    pub entries: BTreeMap<String, Vec<String>>,
    /// Reverse lookup `value -> Vec<key>` (deduplicated, preserving order).
    pub reverse: HashMap<String, Vec<String>>,
    /// Precomputed bitmask of printable non-alphanumeric ASCII characters (`b'!'..=b'~'`,
    /// bit `b - b'!'`) used as structural character radicals by this `.cin` table (as
    /// opposed to 1-character punctuation shortcuts like Gen 3 Cangjie `,` -> `，`).
    pub structural_punct_mask: u128,
}

fn contains_cjk_ideograph(s: &str) -> bool {
    s.chars().any(|ch| {
        let u = ch as u32;
        (0x4E00..=0x9FFF).contains(&u)
            || (0x3400..=0x4DBF).contains(&u)
            || (0xF900..=0xFAFF).contains(&u)
            || (0x20000..=0x323AF).contains(&u)
    })
}

fn split_cin_key_val(line: &str) -> (&str, &str) {
    if let Some(pos) = line.find(|c: char| c == ' ' || c == '\t') {
        (&line[..pos], line[pos..].trim())
    } else {
        (line, "")
    }
}

impl CinTable {
    pub fn is_case_sensitive_id(id: &str) -> bool {
        id.to_ascii_lowercase().contains("-casesensitive")
    }

    pub fn max_chardef_key_len(&self) -> usize {
        self.entries
            .keys()
            .map(|k| k.chars().count())
            .max()
            .unwrap_or(0)
    }

    fn has_chardef_key_len_at_least(&self, min_len: usize) -> bool {
        self.entries.keys().any(|k| k.chars().count() >= min_len)
    }

    fn is_cangjie_like_fields(
        module_id: &str,
        ename: &str,
        cname: &str,
        tcname: &str,
        scname: &str,
        keynames: Option<&BTreeMap<String, String>>,
        has_len_ge_3: bool,
    ) -> bool {
        let lower = module_id.to_ascii_lowercase();
        if lower == "generic-relaxhk-cin"
            || lower == "generic-newyale-cin"
            || lower == "generic-stroke5-cin"
        {
            return false;
        }
        let names = [module_id, ename, cname, tcname, scname];
        for name in names {
            if name.is_empty() {
                continue;
            }
            let nl = name.to_ascii_lowercase();
            if nl.contains("simplex")
                || nl.contains("quick")
                || name.contains("速成")
                || name.contains("簡易")
                || name.contains("简易")
            {
                return false;
            }
        }
        if lower.contains("cj") && lower.ends_with("cin") {
            return true;
        }
        for name in names {
            if name.is_empty() {
                continue;
            }
            let nl = name.to_ascii_lowercase();
            if nl.contains("cangjie")
                || nl.contains("chajei")
                || nl.contains("changjie")
                || name.contains("倉頡")
                || name.contains("仓颉")
            {
                return true;
            }
        }
        if has_len_ge_3 {
            if let Some(kn) = keynames {
                const CJ_RADICALS: &[(&str, &str)] = &[
                    ("a", "日"), ("b", "月"), ("c", "金"), ("d", "木"),
                    ("e", "水"), ("f", "火"), ("g", "土"), ("h", "竹"),
                    ("i", "戈"), ("j", "十"), ("k", "大"), ("l", "中"),
                    ("m", "一"), ("n", "弓"), ("o", "人"), ("p", "心"),
                    ("q", "手"), ("r", "口"), ("s", "尸"), ("t", "廿"),
                    ("u", "山"), ("v", "女"), ("w", "田"), ("y", "卜"),
                ];
                let mut matches = 0usize;
                for &(k, rad) in CJ_RADICALS {
                    let hit = kn
                        .get(k)
                        .or_else(|| {
                            let up = k.to_ascii_uppercase();
                            kn.get(&up)
                        })
                        .map_or(false, |v| v.trim() == rad);
                    if hit {
                        matches += 1;
                        if matches >= 20 {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    pub fn is_cangjie_like_module(
        module_id: &str,
        header: Option<&CinHeader>,
        keynames: Option<&BTreeMap<String, String>>,
        max_key_len: Option<usize>,
    ) -> bool {
        let (ename, cname, tcname, scname) = match header {
            Some(h) => (
                h.ename.as_str(),
                h.cname.as_str(),
                h.tcname.as_str(),
                h.scname.as_str(),
            ),
            None => ("", "", "", ""),
        };
        Self::is_cangjie_like_fields(
            module_id,
            ename,
            cname,
            tcname,
            scname,
            keynames,
            max_key_len.unwrap_or(5) >= 3,
        )
    }

    pub fn is_cangjie_like(&self, module_id: &str) -> bool {
        Self::is_cangjie_like_fields(
            module_id,
            &self.ename,
            &self.cname,
            &self.tcname,
            &self.scname,
            Some(&self.keynames),
            self.has_chardef_key_len_at_least(3),
        )
    }

    fn normalize_key(&self, s: &str) -> String {
        if self.case_sensitive {
            s.to_string()
        } else {
            s.to_ascii_lowercase()
        }
    }

    pub fn localized_name(&self, locale: &str) -> String {
        format_cin_localized_name(
            &self.id,
            &self.ename,
            &self.cname,
            &self.tcname,
            &self.scname,
            locale,
        )
    }

    pub fn decode_cin_bytes(bytes: &[u8]) -> Result<String, String> {
        if bytes.is_empty() {
            return Err("empty .cin file".to_string());
        }
        if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
            let rest = &bytes[3..];
            if rest.contains(&0) {
                return Err("binary NUL byte in UTF-8 .cin file".to_string());
            }
            return std::str::from_utf8(rest)
                .map(|s| s.to_string())
                .map_err(|e| format!("invalid UTF-8 BOM .cin file: {e}"));
        }
        if bytes.starts_with(&[0xFF, 0xFE]) {
            if bytes.len() % 2 != 0 {
                return Err("truncated UTF-16LE .cin file".to_string());
            }
            let units: Vec<u16> = bytes[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            if units.contains(&0) {
                return Err("binary NUL code unit in UTF-16LE .cin file".to_string());
            }
            return String::from_utf16(&units)
                .map_err(|e| format!("invalid UTF-16LE .cin file: {e}"));
        }
        if bytes.starts_with(&[0xFE, 0xFF]) {
            if bytes.len() % 2 != 0 {
                return Err("truncated UTF-16BE .cin file".to_string());
            }
            let units: Vec<u16> = bytes[2..]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            if units.contains(&0) {
                return Err("binary NUL code unit in UTF-16BE .cin file".to_string());
            }
            return String::from_utf16(&units)
                .map_err(|e| format!("invalid UTF-16BE .cin file: {e}"));
        }
        if bytes.contains(&0) {
            return Err("binary NUL byte in .cin file".to_string());
        }
        if let Ok(s) = std::str::from_utf8(bytes) {
            return Ok(s.to_string());
        }
        crate::win_ffi::decode_cp950_strict(bytes)
            .ok_or_else(|| "unsupported or corrupt .cin encoding".to_string())
    }

    pub fn parse_str(id: &str, content: &str) -> Result<Self, String> {
        let mut table = Self {
            id: id.to_string(),
            ename: String::new(),
            cname: String::new(),
            tcname: String::new(),
            scname: String::new(),
            selkey: "1234567890".to_string(),
            endkey: String::new(),
            case_sensitive: Self::is_case_sensitive_id(id),
            max_keystroke: None,
            auto_compose: None,
            keynames: BTreeMap::new(),
            entries: BTreeMap::new(),
            reverse: HashMap::new(),
            structural_punct_mask: 0,
        };

        #[derive(PartialEq, Eq)]
        enum Section {
            Header,
            Keyname,
            Chardef,
        }
        let mut sec = Section::Header;

        for raw_line in content.lines() {
            let stripped = raw_line
                .trim_start_matches('\u{FEFF}')
                .trim_end_matches(|c| c == '\r' || c == '\n');

            if sec == Section::Header {
                let line = stripped.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let (first, rest) = split_cin_key_val(line);
                if first.eq_ignore_ascii_case("%keyname") {
                    if rest.eq_ignore_ascii_case("begin") {
                        sec = Section::Keyname;
                    } else if rest.eq_ignore_ascii_case("end") {
                        sec = Section::Header;
                    }
                    continue;
                }
                if first.eq_ignore_ascii_case("%chardef") {
                    if rest.eq_ignore_ascii_case("begin") {
                        sec = Section::Chardef;
                    } else if rest.eq_ignore_ascii_case("end") {
                        sec = Section::Header;
                    }
                    continue;
                }
                if first.starts_with('%') {
                    let val = rest.trim_matches('"');
                    match first.to_ascii_lowercase().as_str() {
                        "%ename" => table.ename = val.to_string(),
                        "%cname" => table.cname = val.to_string(),
                        "%tcname" => table.tcname = val.to_string(),
                        "%scname" => table.scname = val.to_string(),
                        "%selkey" if !val.is_empty() => table.selkey = val.to_string(),
                        "%endkey" => table.endkey = val.to_string(),
                        "%keep_key_case" => {
                            table.case_sensitive =
                                val.is_empty() || !(val == "0" || val.eq_ignore_ascii_case("false"));
                        }
                        "%max_keystroke" => {
                            if let Ok(n) = val.parse::<usize>() {
                                if (1..=128).contains(&n) {
                                    table.max_keystroke = Some(n);
                                }
                            }
                        }
                        "%auto_compose" => {
                            table.auto_compose = Some(
                                val.is_empty()
                                    || !(val == "0" || val.eq_ignore_ascii_case("false")),
                            );
                        }
                        _ => {}
                    }
                }
                continue;
            }

            let line = stripped.trim_start_matches(|c| c == ' ' || c == '\t');
            if line.is_empty() {
                continue;
            }
            let (first, rest) = split_cin_key_val(line);
            if sec == Section::Keyname
                && first.eq_ignore_ascii_case("%keyname")
                && rest.eq_ignore_ascii_case("end")
            {
                sec = Section::Header;
                continue;
            }
            if sec == Section::Chardef
                && first.eq_ignore_ascii_case("%chardef")
                && rest.eq_ignore_ascii_case("end")
            {
                sec = Section::Header;
                continue;
            }
            if rest.is_empty() || (first.starts_with('#') && first.len() > 1) {
                continue;
            }
            if sec == Section::Chardef
                && first == "#"
                && !table.keynames.is_empty()
                && !table.keynames.contains_key("#")
            {
                continue;
            }

            let k = table.normalize_key(first);
            let v = rest.to_string();
            match sec {
                Section::Keyname => {
                    table.keynames.insert(k, v);
                }
                Section::Chardef => {
                    table.entries.entry(k.clone()).or_default().push(v.clone());
                    let rev = table.reverse.entry(v).or_default();
                    if !rev.contains(&k) {
                        rev.push(k);
                    }
                }
                Section::Header => {}
            }
        }

        table.synthesize_missing_keynames();
        Ok(table)
    }

    /// Synthesizes missing single-character `%keyname` entries from `%chardef` keys whenever a
    /// `.cin` omits `%keyname` completely or partially (e.g., declaring `a..z` / `0..9` while
    /// omitting punctuation radicals like `[]-=`;',./` used in multi-char `%chardef` keys), and
    /// rebuilds `structural_punct_mask`. Internal `_`-prefixed lexicon keys (`_punctuation_list`,
    /// `_ctrl_*`) are skipped when `%keyname` is non-empty, and 1-char non-CJK punctuation entries
    /// (such as offline Cangjie 3 fallback `,` -> `，`) are never synthesized into partial `%keyname`.
    pub fn synthesize_missing_keynames(&mut self) {
        if !self.entries.is_empty() {
            let was_empty = self.keynames.is_empty();
            for (key, vals) in &self.entries {
                if !was_empty && key.starts_with('_') {
                    continue;
                }
                let is_multi = key.chars().count() >= 2;
                let has_cjk_val = !is_multi && vals.iter().any(|v| contains_cjk_ideograph(v));
                for ch in key.chars() {
                    if ch.is_control() || ch.is_whitespace() {
                        continue;
                    }
                    if was_empty || ch.is_ascii_alphanumeric() || is_multi || has_cjk_val {
                        let s = ch.to_string();
                        self.keynames.entry(s.clone()).or_insert(s);
                    }
                }
            }
        }
        self.rebuild_structural_punct_mask();
    }

    /// Recomputes `structural_punct_mask` for printable non-alphanumeric ASCII keys (`'!'..='~'`)
    /// that act as structural character radicals in this table:
    /// 1) appears in any multi-character `%chardef` key (`len >= 2`, non-`_`-prefixed), OR
    /// 2) maps as a 1-character `%chardef` key to at least one CJK Han ideograph, OR
    /// 3) has a 1-character `%keyname` label containing a CJK Han ideograph.
    /// Built-in tables (Cangjie 3/5, Quick 3/5, 5-Stroke, NewYale, RelaxHK) all compute `0`.
    pub fn rebuild_structural_punct_mask(&mut self) {
        let mut mask: u128 = 0;
        let mark = |m: &mut u128, ch: char| {
            if ch.is_ascii() && !ch.is_ascii_alphanumeric() {
                let b = ch as u8;
                if (b'!'..=b'~').contains(&b) {
                    *m |= 1u128 << (b - b'!');
                }
            }
        };
        for (key, vals) in &self.entries {
            if key.starts_with('_') {
                continue;
            }
            let key_len = key.chars().count();
            if key_len >= 2 {
                for ch in key.chars() {
                    mark(&mut mask, ch);
                }
            } else if key_len == 1 {
                if let Some(ch) = key.chars().next() {
                    if vals.iter().any(|v| contains_cjk_ideograph(v)) {
                        mark(&mut mask, ch);
                    }
                }
            }
        }
        for (kn, label) in &self.keynames {
            if kn.chars().count() == 1 && contains_cjk_ideograph(label) {
                if let Some(ch) = kn.chars().next() {
                    mark(&mut mask, ch);
                }
            }
        }
        self.structural_punct_mask = mask;
    }

    /// Returns `true` iff `ch` is a structural non-alphanumeric radical key of this `.cin` table
    /// (and not an active wildcard key), guaranteeing `is_valid_key(ch, ...)` is also `true`.
    pub fn is_structural_radical_key(
        &self,
        ch: char,
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
    ) -> bool {
        if Some(ch) == match_one || Some(ch) == match_zero_or_more {
            return false;
        }
        if !ch.is_ascii() || ch.is_ascii_alphanumeric() {
            return false;
        }
        let b = ch as u8;
        (b'!'..=b'~').contains(&b) && (self.structural_punct_mask & (1u128 << (b - b'!'))) != 0
    }

    pub fn parse_file(id: &str, path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|e| format!("read .cin failed: {e}"))?;
        let text = Self::decode_cin_bytes(&bytes)?;
        Self::parse_str(id, &text)
    }

    pub fn keyname_for(
        &self,
        key: &str,
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
    ) -> Option<String> {
        self.keyname_for_stroke5_aware(key, match_one, match_zero_or_more, false)
    }

    pub fn keyname_for_stroke5_aware(
        &self,
        key: &str,
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
        stroke5_uiojkl: bool,
    ) -> Option<String> {
        let norm = self.normalize_key(key);
        if self.id.eq_ignore_ascii_case("Generic-stroke5-cin") {
            if stroke5_uiojkl {
                match norm.as_str() {
                    "u" => return Some("一".to_string()),
                    "i" => return Some("丨".to_string()),
                    "o" => return Some("丿".to_string()),
                    "j" => return Some("丶".to_string()),
                    "k" => return Some("乛".to_string()),
                    "l" => {
                        return if match_zero_or_more.is_some() {
                            Some("＊".to_string())
                        } else {
                            None
                        };
                    }
                    _ => {}
                }
            } else {
                match norm.as_str() {
                    "j" => return Some("一".to_string()),
                    "k" => return Some("丨".to_string()),
                    "l" => return Some("丿".to_string()),
                    "u" => return Some("丶".to_string()),
                    "i" => return Some("乛".to_string()),
                    "o" => {
                        return if match_zero_or_more.is_some() {
                            Some("＊".to_string())
                        } else {
                            None
                        };
                    }
                    _ => {}
                }
            }
        }
        if let Some(v) = self.keynames.get(&norm) {
            return Some(v.clone());
        }
        if self.id.eq_ignore_ascii_case("Generic-stroke5-cin") {
            let mapped = match norm.as_str() {
                "h" | "w" => Some("一"),
                "s" => Some("丨"),
                "p" | "a" => Some("丿"),
                "n" | "d" => Some("丶"),
                "z" => Some("乛"),
                _ => None,
            };
            if let Some(g) = mapped {
                return Some(g.to_string());
            }
        }
        if key.chars().count() == 1 {
            let ch = key.chars().next().unwrap();
            if Some(ch) == match_one || Some(ch) == match_zero_or_more {
                return Some(ch.to_string());
            }
        }
        None
    }

    pub fn is_valid_key(
        &self,
        ch: char,
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
    ) -> bool {
        self.is_valid_key_stroke5_aware(ch, match_one, match_zero_or_more, false)
    }

    pub fn is_valid_key_stroke5_aware(
        &self,
        ch: char,
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
        stroke5_uiojkl: bool,
    ) -> bool {
        let s = ch.to_string();
        self.keyname_for_stroke5_aware(&s, match_one, match_zero_or_more, stroke5_uiojkl)
            .is_some()
    }

    pub fn is_end_key(&self, ch: char) -> bool {
        self.endkey.contains(ch)
    }

    pub fn combine_reading(
        &self,
        keys: &[char],
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
    ) -> String {
        self.combine_reading_stroke5_aware(keys, match_one, match_zero_or_more, false)
    }

    pub fn combine_reading_stroke5_aware(
        &self,
        keys: &[char],
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
        stroke5_uiojkl: bool,
    ) -> String {
        // Greedy longest-prefix match over `%keyname` (matching `OVIMGenericContext::combineReading`).
        let mut out = String::new();
        let mut i = 0;
        while i < keys.len() {
            let mut matched = false;
            for end in (i + 1..=keys.len()).rev() {
                let slice_str: String = keys[i..end].iter().collect();
                if let Some(name) = self.keyname_for_stroke5_aware(
                    &slice_str,
                    match_one,
                    match_zero_or_more,
                    stroke5_uiojkl,
                ) {
                    out.push_str(&name);
                    i = end;
                    matched = true;
                    break;
                }
            }
            if !matched {
                out.push(keys[i]);
                i += 1;
            }
        }
        out
    }

    pub fn lookup_exact(&self, key: &str) -> Vec<String> {
        let norm = self.normalize_key(key);
        self.entries.get(&norm).cloned().unwrap_or_default()
    }

    pub fn has_key_with_prefix(&self, prefix: &str) -> bool {
        if prefix.is_empty() {
            return false;
        }
        let norm = self.normalize_key(prefix);
        self.entries
            .range(norm.clone()..)
            .next()
            .map(|(k, _)| k.starts_with(&norm))
            .unwrap_or(false)
    }

    pub fn lookup_wildcard(
        &self,
        pattern: &str,
        match_one: Option<char>,
        match_zero_or_more: Option<char>,
        limit: usize,
    ) -> Vec<String> {
        let pat = self.normalize_key(pattern);
        let has_wc = pat
            .chars()
            .any(|c| Some(c) == match_one || Some(c) == match_zero_or_more);
        if !has_wc {
            return self.lookup_exact(&pat);
        }
        let pat_chars: Vec<char> = pat.chars().collect();
        let mut matched: Vec<(usize, &str, &[String])> = Vec::new();
        for (k, vals) in &self.entries {
            let k_chars: Vec<char> = k.chars().collect();
            if wildcard_matches(&pat_chars, &k_chars, match_one, match_zero_or_more) {
                matched.push((k_chars.len(), k.as_str(), vals.as_slice()));
            }
        }
        // Shortest matching codes first, then deterministic key order (preserving each bucket's native
        // character order) so shorter everyday codes like `of` are never truncated behind 5-letter `oaaf`.
        matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        let mut out = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for (_, _, vals) in matched {
            for v in vals {
                if seen.insert(v.as_str()) {
                    out.push(v.clone());
                    if out.len() >= limit {
                        return out;
                    }
                }
            }
        }
        out
    }

    pub fn reverse_lookup_radicals(&self, ch: &str) -> Vec<String> {
        let Some(keys) = self.reverse.get(ch) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for k in keys {
            let mut rad = String::new();
            for c in k.chars() {
                let s = c.to_string();
                if let Some(name) = self.keynames.get(&s) {
                    rad.push_str(name);
                } else {
                    rad.push(c);
                }
            }
            if !rad.is_empty() && !out.contains(&rad) {
                out.push(rad);
            }
        }
        out
    }

    pub fn encode_bytes(&self, out: &mut Vec<u8>) {
        write_str(out, &self.id);
        write_str(out, &self.ename);
        write_str(out, &self.cname);
        write_str(out, &self.tcname);
        write_str(out, &self.scname);
        write_str(out, &self.selkey);
        write_str(out, &self.endkey);
        let mut flags: u8 = 0;
        if self.case_sensitive {
            flags |= 0x01;
        }
        if self.max_keystroke.is_some() {
            flags |= 0x02;
        }
        if let Some(ac) = self.auto_compose {
            flags |= 0x04;
            if ac {
                flags |= 0x08;
            }
        }
        out.push(flags);
        out.push(0u8);
        let mk = self.max_keystroke.unwrap_or(0).min(u16::MAX as usize) as u16;
        out.extend_from_slice(&mk.to_le_bytes());
        out.extend_from_slice(&(self.keynames.len() as u32).to_le_bytes());
        for (k, v) in &self.keynames {
            write_str(out, k);
            write_str(out, v);
        }
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for (k, vals) in &self.entries {
            write_str(out, k);
            out.extend_from_slice(&(vals.len() as u32).to_le_bytes());
            for v in vals {
                write_str(out, v);
            }
        }
    }

    pub fn decode_bytes(buf: &[u8], pos: &mut usize) -> Result<Self, String> {
        Self::decode_bytes_versioned(buf, pos, true)
    }

    pub fn decode_bytes_versioned(
        buf: &[u8],
        pos: &mut usize,
        has_metadata: bool,
    ) -> Result<Self, String> {
        let id = read_str(buf, pos)?;
        let ename = read_str(buf, pos)?;
        let cname = read_str(buf, pos)?;
        let tcname = read_str(buf, pos)?;
        let scname = read_str(buf, pos)?;
        let selkey = read_str(buf, pos)?;
        let endkey = read_str(buf, pos)?;
        let (flags, mk_raw) = if has_metadata {
            let next_pos = pos
                .checked_add(4)
                .ok_or_else(|| "CinTable metadata offset overflow".to_string())?;
            if next_pos > buf.len() {
                return Err("truncated CinTable metadata".to_string());
            }
            let f = buf[*pos];
            let mk = u16::from_le_bytes([buf[*pos + 2], buf[*pos + 3]]) as usize;
            *pos = next_pos;
            (f, mk)
        } else {
            (0u8, 0usize)
        };

        let kn_len = read_u32(buf, pos)? as usize;
        let mut keynames = BTreeMap::new();
        for _ in 0..kn_len {
            let k = read_str(buf, pos)?;
            let v = read_str(buf, pos)?;
            keynames.insert(k, v);
        }

        let ent_len = read_u32(buf, pos)? as usize;
        let mut entries = BTreeMap::new();
        let mut reverse: HashMap<String, Vec<String>> = HashMap::new();
        for _ in 0..ent_len {
            let k = read_str(buf, pos)?;
            let vc = read_u32(buf, pos)? as usize;
            let mut vals = Vec::with_capacity(vc);
            for _ in 0..vc {
                let v = read_str(buf, pos)?;
                let rev = reverse.entry(v.clone()).or_default();
                if !rev.contains(&k) {
                    rev.push(k.clone());
                }
                vals.push(v);
            }
            entries.insert(k, vals);
        }

        let case_sensitive = if has_metadata {
            (flags & 0x01) != 0
        } else {
            Self::is_case_sensitive_id(&id)
        };
        let max_keystroke = if has_metadata && (flags & 0x02) != 0 && (1..=128).contains(&mk_raw) {
            Some(mk_raw)
        } else {
            None
        };
        let auto_compose = if has_metadata && (flags & 0x04) != 0 {
            Some((flags & 0x08) != 0)
        } else {
            None
        };
        let mut table = Self {
            id,
            ename,
            cname,
            tcname,
            scname,
            selkey,
            endkey,
            case_sensitive,
            max_keystroke,
            auto_compose,
            keynames,
            entries,
            reverse,
            structural_punct_mask: 0,
        };
        table.synthesize_missing_keynames();
        Ok(table)
    }

    /// Advances `pos` past an encoded `CinTable` record without allocating strings or maps.
    pub fn skip_bytes(buf: &[u8], pos: &mut usize) -> Result<(), String> {
        Self::skip_bytes_versioned(buf, pos, true)
    }

    /// Versioned zero-alloc skip past an encoded `CinTable` record (KLM v1 lacks 4-byte metadata).
    pub fn skip_bytes_versioned(
        buf: &[u8],
        pos: &mut usize,
        has_metadata: bool,
    ) -> Result<(), String> {
        for _ in 0..7 {
            skip_str(buf, pos)?;
        }
        if has_metadata {
            let next_pos = pos
                .checked_add(4)
                .ok_or_else(|| "CinTable metadata offset overflow".to_string())?;
            if next_pos > buf.len() {
                return Err("truncated CinTable metadata".to_string());
            }
            *pos = next_pos;
        }
        let kn_len = read_u32(buf, pos)? as usize;
        for _ in 0..kn_len {
            skip_str(buf, pos)?;
            skip_str(buf, pos)?;
        }
        let ent_len = read_u32(buf, pos)? as usize;
        for _ in 0..ent_len {
            skip_str(buf, pos)?;
            let vc = read_u32(buf, pos)? as usize;
            for _ in 0..vc {
                skip_str(buf, pos)?;
            }
        }
        Ok(())
    }
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn read_u32(buf: &[u8], pos: &mut usize) -> Result<u32, String> {
    let next_pos = pos
        .checked_add(4)
        .ok_or_else(|| "CinTable u32 offset overflow".to_string())?;
    if next_pos > buf.len() {
        return Err("truncated CinTable u32".to_string());
    }
    let v = u32::from_le_bytes(buf[*pos..next_pos].try_into().unwrap());
    *pos = next_pos;
    Ok(v)
}

fn skip_str(buf: &[u8], pos: &mut usize) -> Result<(), String> {
    let len = read_u32(buf, pos)? as usize;
    let next_pos = pos
        .checked_add(len)
        .ok_or_else(|| "CinTable string offset overflow".to_string())?;
    if next_pos > buf.len() {
        return Err("truncated CinTable string".to_string());
    }
    *pos = next_pos;
    Ok(())
}

fn read_str(buf: &[u8], pos: &mut usize) -> Result<String, String> {
    let len = read_u32(buf, pos)? as usize;
    let next_pos = pos
        .checked_add(len)
        .ok_or_else(|| "CinTable string offset overflow".to_string())?;
    if next_pos > buf.len() {
        return Err("truncated CinTable string".to_string());
    }
    let s = std::str::from_utf8(&buf[*pos..next_pos])
        .map_err(|_| "invalid UTF-8 in CinTable".to_string())?
        .to_string();
    *pos = next_pos;
    Ok(s)
}

pub fn wildcard_matches(
    pat: &[char],
    text: &[char],
    match_one: Option<char>,
    match_zero_or_more: Option<char>,
) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < text.len() {
        if pi < pat.len() && (Some(pat[pi]) == match_one || pat[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && Some(pat[pi]) == match_zero_or_more {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < pat.len() && Some(pat[pi]) == match_zero_or_more {
        pi += 1;
    }
    pi == pat.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cin_parse_and_wildcard() {
        let src = "%gen_inp\n%ename CustomTest\n%cname 自訂測試\n%selkey 123456789\n%keyname begin\nz 測\na 日\n%keyname end\n%chardef begin\nz 測試成功\na 日\naa 昌\naba 明\n%chardef end\n";
        let tbl = CinTable::parse_str("Generic-customtest-cin", src).expect("parse ok");
        assert_eq!(tbl.lookup_exact("z"), vec!["測試成功"]);
        assert_eq!(tbl.combine_reading(&['z'], Some('?'), Some('*')), "測");
        let wc = tbl.lookup_wildcard("a*", Some('?'), Some('*'), 16);
        assert!(wc.contains(&"日".to_string()));
        assert!(wc.contains(&"昌".to_string()));
        assert!(wc.contains(&"明".to_string()));
        let wc1 = tbl.lookup_wildcard("a?a", Some('?'), Some('*'), 16);
        assert_eq!(wc1, vec!["明"]);
    }

    #[test]
    fn test_cin_spaces_hash_percent_case_and_encodings() {
        let src = "# header comment\n%gen_inp\n%selkey 123456789\n%keyname begin\nh H\nk K\nhk 香\n# ＃\n% ％\n%keyname end\n%chardef begin\nhk Hong Kong\n# ＃\n% ％\n%chardef end\n";
        let tbl = CinTable::parse_str("Generic-HK-cin", src).expect("parse ok");
        assert_eq!(tbl.localized_name("zh_HK"), "HK");
        assert_eq!(tbl.localized_name("zh-HK"), "HK");
        assert_eq!(tbl.localized_name("zh_TW"), "HK");
        assert_eq!(tbl.lookup_exact("hk"), vec!["Hong Kong"]);
        assert_eq!(tbl.lookup_exact("#"), vec!["＃"]);
        assert_eq!(tbl.lookup_exact("%"), vec!["％"]);
        assert_eq!(tbl.combine_reading(&['h', 'k'], None, None), "香");

        // Case-sensitive table convention (`*-casesensitive*` and `%keep_key_case` directive)
        let cs_src = "%gen_inp\n%ename CaseDemo\n%keyname begin\na a\nA A\n%keyname end\n%chardef begin\na lower\nA UPPER\n%chardef end\n";
        let cs_tbl = CinTable::parse_str("Generic-demo-casesensitive-cin", cs_src).expect("cs parse");
        assert!(cs_tbl.case_sensitive);
        assert_eq!(cs_tbl.lookup_exact("a"), vec!["lower"]);
        assert_eq!(cs_tbl.lookup_exact("A"), vec!["UPPER"]);

        let keep_case_src = "%gen_inp\n%ename CantoneseCase\n%tcname 廣東話\n%keep_key_case\n%keyname begin\nm m\nM M\n%keyname end\n%chardef begin\nm 唔\nM 乜\n%chardef end\n";
        let kc_tbl = CinTable::parse_str("Generic-cantonese-cin", keep_case_src).expect("keep_key_case parse");
        assert!(kc_tbl.case_sensitive);
        assert_eq!(kc_tbl.localized_name("zh_HK"), "廣東話");
        assert_eq!(kc_tbl.lookup_exact("m"), vec!["唔"]);
        assert_eq!(kc_tbl.lookup_exact("M"), vec!["乜"]);

        // UTF-16LE BOM decode
        let mut utf16le = vec![0xFFu8, 0xFEu8];
        for u in "%ename HK\n%chardef begin\nhk 香港\n%chardef end\n".encode_utf16() {
            utf16le.extend_from_slice(&u.to_le_bytes());
        }
        let decoded16 = CinTable::decode_cin_bytes(&utf16le).expect("utf16le ok");
        assert!(decoded16.contains("香港"));

        // CP950 Big5 decode (`香港` in Big5 = 0xAD 0xBB 0xB4 0xE4)
        let mut big5 = b"%ename HK\n%chardef begin\nhk ".to_vec();
        big5.extend_from_slice(&[0xAD, 0xBB, 0xB4, 0xE4]);
        big5.extend_from_slice(b"\n%chardef end\n");
        let decoded_b5 = CinTable::decode_cin_bytes(&big5).expect("cp950 big5 ok");
        let b5_tbl = CinTable::parse_str("Generic-HK-cin", &decoded_b5).expect("parse b5 ok");
        assert_eq!(b5_tbl.lookup_exact("hk"), vec!["香港"]);

        // Reject binary NUL garbage (raw, UTF-16LE embedded NUL, UTF-16BE embedded NUL, and odd-byte UTF-16)
        assert!(CinTable::decode_cin_bytes(&[0x00, 0x01, 0x02]).is_err());
        assert!(CinTable::decode_cin_bytes(&[0xFF, 0xFE, b'a', 0x00, 0x00, 0x00, b'b', 0x00]).is_err());
        assert!(CinTable::decode_cin_bytes(&[0xFE, 0xFF, 0x00, b'a', 0x00, 0x00, 0x00, b'b']).is_err());
        assert!(CinTable::decode_cin_bytes(&[0xFF, 0xFE, b'a', 0x00, b'b']).is_err());
        assert!(CinTable::decode_cin_bytes(&[0xFE, 0xFF, 0x00, b'a', b'b']).is_err());
    }

    #[test]
    fn test_cin_keyname_synthesis_and_metadata_binary_roundtrip() {
        // Table lacking `%keyname` must synthesize identity keynames for all `%chardef` chars
        let no_kn = "%gen_inp\n%ename NoKeyname\n%max_keystroke 4\n%auto_compose\n%keep_key_case\n%chardef begin\nAb 香港\ncd 測試\n%chardef end\n";
        let tbl = CinTable::parse_str("Generic-nokn-cin", no_kn).expect("parse ok");
        assert!(tbl.case_sensitive);
        assert_eq!(tbl.max_keystroke, Some(4));
        assert_eq!(tbl.auto_compose, Some(true));
        assert!(tbl.is_valid_key('A', None, None));
        assert!(tbl.is_valid_key('b', None, None));
        assert!(tbl.is_valid_key('c', None, None));
        assert!(tbl.is_valid_key('d', None, None));
        assert_eq!(tbl.combine_reading(&['A', 'b'], None, None), "Ab");

        let mut encoded = Vec::new();
        tbl.encode_bytes(&mut encoded);
        let mut pos = 0usize;
        let decoded = CinTable::decode_bytes(&encoded, &mut pos).expect("decode ok");
        assert_eq!(pos, encoded.len());
        assert!(decoded.case_sensitive);
        assert_eq!(decoded.max_keystroke, Some(4));
        assert_eq!(decoded.auto_compose, Some(true));
        assert_eq!(decoded.lookup_exact("Ab"), vec!["香港"]);
        assert!(decoded.is_valid_key('A', None, None));
    }

    #[test]
    fn test_ui_locale_non_ascii_safe_fallback() {
        assert_eq!(UiLocale::from_tag("en"), UiLocale::En);
        assert_eq!(UiLocale::from_tag("en-US"), UiLocale::En);
        assert_eq!(UiLocale::from_tag("en_GB"), UiLocale::En);
        assert_eq!(UiLocale::from_tag("zh-CN"), UiLocale::ZhCn);
        assert_eq!(UiLocale::from_tag("zh_CN"), UiLocale::ZhCn);
        assert_eq!(UiLocale::from_tag("zh-Hans-SG"), UiLocale::ZhCn);
        assert_eq!(UiLocale::from_tag("zh_Hans_CN"), UiLocale::ZhCn);
        assert_eq!(UiLocale::from_tag("zh-HK"), UiLocale::ZhHk);
        // Non-ASCII strings whose byte indices 3 or 7 fall mid-character must never panic.
        assert_eq!(UiLocale::from_tag("繁體中文"), UiLocale::ZhHk);
        assert_eq!(UiLocale::from_tag("简体中文"), UiLocale::ZhHk);
        assert_eq!(UiLocale::from_tag("粵語"), UiLocale::ZhHk);
        assert_eq!(UiLocale::from_tag("e粵語"), UiLocale::ZhHk);
    }

    #[test]
    fn test_wildcard_prefers_shorter_codes_before_truncating() {
        let src = "%gen_inp\n%ename TestCJ\n%keyname begin\na 日\nf 火\no 人\nn 弓\n%keyname end\n%chardef begin\noaaaf 罕\noaaf 僻\nof 伙\nonf 你\n%chardef end\n";
        let tbl = CinTable::parse_str("Generic-test-cin", src).expect("parse ok");
        let hits = tbl.lookup_wildcard("o*f", Some('?'), Some('*'), 2);
        assert_eq!(hits, vec!["伙", "你"]);
    }

    #[test]
    fn test_partial_keyname_synthesis_and_structural_punct_mask() {
        // Partial `%keyname` declaring only a few alphanumeric keys while `%chardef` uses all 11
        // punctuation radicals `[]-=`;',./\` (Issue #19 pattern): missing radical chars must be
        // synthesized and flagged in `structural_punct_mask`, while non-radical symbols stay 0.
        let partial_src = concat!(
            "%gen_inp\n",
            "%ename PunctRadPartial\n",
            "%cname 符號字根測試\n",
            "%selkey !@#$%^&*()\n",
            "%keyname begin\n",
            "a 人\n",
            "o 口\n",
            "8 八\n",
            "9 九\n",
            "%keyname end\n",
            "%chardef begin\n",
            "[n Π\n",
            "]e Σ\n",
            "a- 倆\n",
            "=l 乜\n",
            "9` 丸\n",
            "`5 主\n",
            "o;t 㗎\n",
            ",' ‘\n",
            ".1. ÷\n",
            "/.. 妳\n",
            "0\\ 丈\n",
            "%chardef end\n",
        );
        let tbl = CinTable::parse_str("Generic-punctrad-cin", partial_src).expect("parse ok");
        for ch in ['[', ']', '-', '=', '`', '\\', ';', '\'', ',', '.', '/'] {
            assert!(
                tbl.is_valid_key(ch, Some('?'), Some('*')),
                "expected partial-keyname radical '{ch}' to be valid"
            );
            assert!(
                tbl.is_structural_radical_key(ch, Some('?'), Some('*')),
                "expected '{ch}' to be marked as structural radical"
            );
        }
        // Non-radical symbols and active wildcards must NOT be marked as structural radicals.
        for ch in ['?', '*', '!', ':', '~', '<', '>', '(', ')', '{', '}'] {
            assert!(
                !tbl.is_structural_radical_key(ch, Some('?'), Some('*')),
                "expected non-radical symbol '{ch}' to stay unflagged"
            );
        }
        // Binary encode/decode round-trip must deterministically rebuild `structural_punct_mask`.
        let mut buf = Vec::new();
        tbl.encode_bytes(&mut buf);
        let mut pos = 0usize;
        let decoded = CinTable::decode_bytes(&buf, &mut pos).expect("decode ok");
        assert_eq!(decoded.structural_punct_mask, tbl.structural_punct_mask);

        // Gen-3 Cangjie style 1-char punctuation shortcuts (with `%endkey` or offline fallback)
        // must have `structural_punct_mask == 0` and must NOT synthesize omitted 1-char non-CJK punct.
        let gen3_src = concat!(
            "%gen_inp\n",
            "%ename Gen3PunctTest\n",
            "%endkey ,.;'[]`-=/\n",
            "%keyname begin\n",
            "a 日\n",
            ", ，\n",
            ". 。\n",
            "[ 「\n",
            "] 」\n",
            "%keyname end\n",
            "%chardef begin\n",
            "a 日\n",
            "aa 昌\n",
            ", ，\n",
            ". 。\n",
            "[ 「\n",
            "] 」\n",
            "%chardef end\n",
        );
        let gen3 = CinTable::parse_str("Generic-cj-cin", gen3_src).expect("parse gen3 ok");
        assert_eq!(gen3.structural_punct_mask, 0);

        let offline_cj_src = concat!(
            "%gen_inp\n",
            "%ename OfflineCJ\n",
            "%keyname begin\n",
            "a 日\n",
            "%keyname end\n",
            "%chardef begin\n",
            "a 日\n",
            ", ，\n",
            ". 。\n",
            "%chardef end\n",
        );
        let offline_cj = CinTable::parse_str("Generic-cj-cin", offline_cj_src).expect("parse offline ok");
        assert_eq!(offline_cj.structural_punct_mask, 0);
        assert!(!offline_cj.keynames.contains_key(","));
        assert!(!offline_cj.keynames.contains_key("."));
    }
}
