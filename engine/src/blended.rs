//! Web driver for upstream's `BlendedMixed` search: 倉頡 exact/prefix + 粵語 + 英譯.
//!
//! The desktop implementation lives inside the 886 KB Windows-bound `engine.rs`. This module keeps
//! the same candidate formula and ordering with the upstream decoder's public pieces:
//!
//! * Cangjie 3 / Cangjie 5 HK come from the landed KLM sidecar (`CinTable`).
//! * Cantonese single syllables use `parse_cantonese_syllable` and `@C:`.
//! * Cantonese phrase acronyms use the upstream `lookup_cantonese_acronym_phrases` helper.
//! * 英譯 uses the upstream `@E:` unigram namespace.
//! * `#2+` context ranking uses `collect_bigram_scores_after_prev`.
//!
//! Nothing is persisted. The composer is a page-lifetime value like the SmartCantonese composer.

use std::collections::{HashMap, HashSet};

use crate::api::Engine;
use crate::cantonese::{
    lookup_cantonese_acronym_phrases, parse_cantonese_syllable, CantoneseScheme,
    CANTONESE_ANCHOR_PREFIX, CANTONESE_KEY_PREFIX,
};
use crate::hkscs::is_big5_or_hkscs;
use crate::klm::{LexiconStore, ENGLISH_KEY_PREFIX};

/// Upstream `BLENDED_MAX_KEY_LEN` / `BLENDED_TOKEN_MAX_LEN`.
const BLENDED_TOKEN_MAX_LEN: usize = 64;
/// Upstream's bound on the `@E:` prefix scan (`lookup_english_translation_candidates`). The
/// v1.0.38 cap of 48 groups cannot reach a common word that sorts behind many rarer ones in the
/// v1.2.0 English table.
const ENGLISH_PREFIX_SCAN_GROUPS: usize = 192;

const CANGJIE_TABLES: [&str; 2] = ["Generic-cj-cin", "Generic-cj5-hk-cin"];

#[derive(Debug, Clone)]
pub struct BlendedChoice {
    pub text: String,
    pub annotation: String,
}

#[derive(Debug, Clone)]
pub struct BlendedComposer {
    scheme: CantoneseScheme,
    abbreviations: bool,
    keys: String,
    last_committed: String,
}

impl BlendedComposer {
    pub fn keys(&self) -> &str {
        &self.keys
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.forget_context();
    }

    /// Drops the adjacent-commit bigram context without touching the composition. The host calls
    /// this when it passes a key through to the document (space, arrows, an unrelated shortcut):
    /// that intervening input ends the adjacency, so the next word must not inherit it.
    pub fn forget_context(&mut self) {
        self.last_committed.clear();
    }

    pub fn set_abbreviations(&mut self, enable: bool) {
        self.abbreviations = enable;
    }

    pub fn backspace(&mut self) -> bool {
        self.keys.pop().is_some()
    }

    pub fn take_raw(&mut self) -> String {
        let text = std::mem::take(&mut self.keys);
        if !text.is_empty() {
            self.last_committed = text.clone();
        }
        text
    }
}

impl Engine {
    /// Loads the lazily fetched Cangjie sidecar into this engine. Returns the table count.
    pub fn load_cangjie_sidecar(&mut self, bytes: Vec<u8>) -> Result<usize, String> {
        let store = LexiconStore::from_owned_bytes(bytes)?;
        let mut loaded = 0usize;
        for id in CANGJIE_TABLES {
            let Some(table) = store.system_cin(id) else {
                return Err(format!("Cangjie sidecar is missing {id}"));
            };
            self.cangjie.insert(id.to_string(), table);
            loaded += 1;
        }
        Ok(loaded)
    }

    pub fn has_cangjie_tables(&self) -> bool {
        CANGJIE_TABLES
            .iter()
            .all(|id| self.cangjie.contains_key(*id))
    }

    pub fn blended_composer(
        &self,
        scheme: CantoneseScheme,
        abbreviations: bool,
    ) -> Result<BlendedComposer, String> {
        if !self.has_cangjie_tables() {
            return Err("Cangjie tables are not loaded".to_string());
        }
        Ok(BlendedComposer {
            scheme,
            abbreviations,
            keys: String::new(),
            last_committed: String::new(),
        })
    }

    /// Feeds one key. Returns text the host must commit immediately (punctuation or an ASCII
    /// token boundary); the composition is already cleared in that case. `english` must be the
    /// live switch, so the punctuation boundary commits the same first candidate the page shows.
    pub fn blended_feed(&self, composer: &mut BlendedComposer, ch: char, english: bool) -> String {
        if ch.is_ascii_control() {
            return String::new();
        }
        if composer.keys.len() >= BLENDED_TOKEN_MAX_LEN {
            return String::new();
        }
        if composer.keys.is_empty() {
            if ch.is_ascii_alphanumeric() || is_token_punctuation(ch) {
                composer.keys.push(ch);
                return String::new();
            }
            return chinese_punctuation(ch)
                .map(|punct| {
                    // A direct punctuation commit is an intervening input: it replaces the adjacent
                    // bigram context instead of leaving the previous word's context alive.
                    composer.last_committed = punct.to_string();
                    punct.to_string()
                })
                .unwrap_or_default();
        }
        if ch.is_ascii_alphanumeric() || ch.is_ascii_lowercase() || ch.is_ascii_uppercase() {
            composer.keys.push(ch);
            return String::new();
        }
        let token_mode = composer
            .keys
            .chars()
            .any(|c| !c.is_ascii_lowercase() && c != '?' && c != '*');
        // Upstream lets `?` and `*` extend a live Cangjie composition as wildcard matchers; only
        // a token that already carries a non-code character treats them as literal punctuation.
        if !token_mode && matches!(ch, '?' | '*') {
            composer.keys.push(ch);
            return String::new();
        }
        if token_mode && is_token_punctuation(ch) {
            composer.keys.push(ch);
            return String::new();
        }
        if !token_mode && token_extends_idle(&composer.keys, ch) {
            composer.keys.push(ch);
            return String::new();
        }
        let Some(punct) = chinese_punctuation(ch) else {
            return String::new();
        };
        let mut out = String::new();
        let choices = self.blended_candidates(composer, english);
        if let Some(first) = choices.first() {
            out.push_str(&first.text);
        } else {
            out.push_str(&composer.keys);
        }
        composer.keys.clear();
        // The punctuation is the last thing committed, so it replaces the word context the same
        // way a direct punctuation commit does. Keeping `out` here would let the next word inherit
        // a bigram adjacency the user already ended.
        composer.last_committed = punct.to_string();
        out.push_str(punct);
        out
    }

    pub fn blended_candidates(
        &self,
        composer: &BlendedComposer,
        english: bool,
    ) -> Vec<BlendedChoice> {
        let pat = composer.keys.as_str();
        if pat.is_empty() {
            return Vec::new();
        }
        let token_mode = pat
            .chars()
            .any(|c| !c.is_ascii_lowercase() && c != '?' && c != '*');
        if token_mode {
            return vec![BlendedChoice {
                text: pat.to_string(),
                annotation: "EN".to_string(),
            }];
        }

        let mut items: Vec<BlendedChoice> = Vec::new();
        let mut text_to_idx: HashMap<String, usize> = HashMap::new();
        let mut cangjie_exact_count = 0usize;
        let has_wildcard = pat.contains('?') || pat.contains('*');
        let is_zx = pat.starts_with("zx");
        let is_plain_z = pat.starts_with('z') && !is_zx;
        let en_hits = if english && pat.bytes().all(|b| b.is_ascii_lowercase()) {
            self.english_candidates(pat, pat.len() >= 2, 36)
        } else {
            Vec::new()
        };
        let en_exact_present = en_hits.iter().any(|(_, key)| key == pat);

        if has_wildcard {
            if let Some(choices) = self.cangjie_wildcard(pat) {
                if !choices.is_empty() {
                    return choices;
                }
            }
            return Vec::new();
        }

        if is_zx {
            self.push_cangjie_exact(pat, &mut items, &mut text_to_idx, Some(pat));
        } else if !is_plain_z {
            let before = items.len();
            self.push_cangjie_exact(pat, &mut items, &mut text_to_idx, Some(pat));
            cangjie_exact_count = items.len() - before;
            // An exact English word outranks Cangjie prefix completions. Without this, `but`
            // would show six `but*` Cangjie codes before 但係. An exact Cangjie code still wins.
            if cangjie_exact_count == 0 && (3..=4).contains(&pat.len()) && !en_exact_present {
                self.push_cangjie_prefix(pat, &mut items, &mut text_to_idx, 6);
            }
        }

        // Where the post-Cantonese/English Cangjie tail starts. The bigram boost stops before it,
        // so a context match can never hoist a completion over 粵語 / 英譯.
        let mut cangjie_tail_start: Option<usize> = None;
        if pat.bytes().all(|b| b.is_ascii_lowercase()) {
            if en_exact_present {
                for (text, key_en) in en_hits.iter().filter(|(_, key)| key == pat) {
                    if let Some(&idx) = text_to_idx.get(text) {
                        if items[idx].annotation.ends_with(" · 粵") {
                            items[idx].annotation = format!("{key_en} · 英譯·粵");
                        }
                    } else {
                        text_to_idx.insert(text.clone(), items.len());
                        items.push(BlendedChoice {
                            text: text.clone(),
                            annotation: format!("{key_en} · 英譯"),
                        });
                    }
                }
            }

            let mut canto = self.cantonese_layer(composer, pat);
            canto.sort_by(|a, b| {
                b.0.partial_cmp(&a.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            for (_, text, annotation) in canto {
                if let Some(&idx) = text_to_idx.get(&text) {
                    if items[idx].annotation.ends_with(" · 英譯") {
                        items[idx].annotation = format!("{pat} · 英譯·粵");
                    }
                    continue;
                }
                text_to_idx.insert(text.clone(), items.len());
                items.push(BlendedChoice { text, annotation });
            }

            for (text, key_en) in en_hits {
                if let Some(&idx) = text_to_idx.get(&text) {
                    if items[idx].annotation.ends_with(" · 粵") {
                        items[idx].annotation = format!("{key_en} · 英譯·粵");
                    }
                    continue;
                }
                text_to_idx.insert(text.clone(), items.len());
                items.push(BlendedChoice {
                    text,
                    annotation: format!("{key_en} · 英譯"),
                });
            }

            // A 3–4-key Cangjie code that already has an exact character still completes into the
            // longer BIG5-HKSCS codes, but only after Cantonese and English so `tlw` keeps
            // `#2 銅鑼灣` ahead of `黄`.
            if !is_zx && !is_plain_z && cangjie_exact_count > 0 && (3..=4).contains(&pat.len()) {
                cangjie_tail_start = Some(items.len());
                self.push_cangjie_prefix(pat, &mut items, &mut text_to_idx, 12);
            }

            if pat.len() >= 2 && !text_to_idx.contains_key(pat) {
                items.push(BlendedChoice {
                    text: pat.to_string(),
                    annotation: "EN".to_string(),
                });
            }
        }

        self.boost_bigrams(composer, &mut items, cangjie_tail_start);
        items
    }

    pub fn blended_select(
        &self,
        composer: &mut BlendedComposer,
        index: usize,
        english: bool,
    ) -> Result<String, ()> {
        let choices = self.blended_candidates(composer, english);
        let Some(choice) = choices.get(index) else {
            return Err(());
        };
        let text = choice.text.clone();
        composer.last_committed = text.clone();
        composer.keys.clear();
        Ok(text)
    }

    pub fn blended_commit_raw(&self, composer: &mut BlendedComposer) -> String {
        composer.take_raw()
    }

    fn push_cangjie_exact(
        &self,
        pat: &str,
        items: &mut Vec<BlendedChoice>,
        seen: &mut HashMap<String, usize>,
        dynamic_key: Option<&str>,
    ) {
        for id in CANGJIE_TABLES {
            let Some(cin) = self.cangjie.get(id) else {
                continue;
            };
            for value in cin.lookup_exact(pat) {
                if !is_big5_or_hkscs(&value) || seen.contains_key(&value) {
                    continue;
                }
                let annotation = match dynamic_key {
                    Some(code) => format!("{code} · 倉"),
                    None => "倉".to_string(),
                };
                seen.insert(value.clone(), items.len());
                items.push(BlendedChoice {
                    text: value,
                    annotation,
                });
            }
        }
    }

    /// Dual-code Cangjie `3..=4`-key prefix collector, shared by the no-exact layer (`max_added`
    /// 6) and the post-exact tail (`max_added` 12). Mirrors upstream v1.1.3: per-table 4- and
    /// 5-key buckets capped at 12 each, shortest key first, then generation, then key text.
    fn push_cangjie_prefix(
        &self,
        pat: &str,
        items: &mut Vec<BlendedChoice>,
        seen: &mut HashMap<String, usize>,
        max_added: usize,
    ) {
        let mut hits: Vec<(usize, u8, String, String, String)> = Vec::new();
        for (gen_rank, id) in CANGJIE_TABLES.iter().enumerate() {
            let Some(cin) = self.cangjie.get(*id) else {
                continue;
            };
            let mut seen_len4: HashSet<String> = HashSet::new();
            let mut seen_len5: HashSet<String> = HashSet::new();
            for (key, values) in cin.entries.range(pat.to_string()..) {
                if !key.starts_with(pat) {
                    break;
                }
                if key.len() <= pat.len()
                    || key.len() > 5
                    || !key.bytes().all(|b| (b'a'..=b'y').contains(&b))
                {
                    continue;
                }
                let is_len4 = key.len() == 4;
                let bucket_full = if is_len4 {
                    seen_len4.len() >= 12
                } else {
                    seen_len5.len() >= 12
                };
                if bucket_full {
                    if pat.len() == 4 || (seen_len4.len() >= 12 && seen_len5.len() >= 12) {
                        break;
                    }
                    continue;
                }
                let rem: String = key[pat.len()..]
                    .chars()
                    .map(|rad| {
                        let symbol = rad.to_string();
                        cin.keynames.get(&symbol).cloned().unwrap_or(symbol)
                    })
                    .collect();
                let bucket = if is_len4 {
                    &mut seen_len4
                } else {
                    &mut seen_len5
                };
                for value in values {
                    if is_big5_or_hkscs(value) && bucket.insert(value.clone()) {
                        hits.push((
                            key.len(),
                            gen_rank as u8,
                            key.clone(),
                            value.clone(),
                            rem.clone(),
                        ));
                        if bucket.len() >= 12 {
                            break;
                        }
                    }
                }
                if (pat.len() == 4 && seen_len5.len() >= 12)
                    || (seen_len4.len() >= 12 && seen_len5.len() >= 12)
                {
                    break;
                }
            }
        }
        hits.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        let mut added = 0usize;
        for (_, _, key, value, rem) in hits {
            if added >= max_added {
                break;
            }
            if seen.contains_key(&value) {
                continue;
            }
            let annotation = if rem.is_empty() {
                format!("{key} · 倉")
            } else {
                format!("{key} (+{rem}) · 倉")
            };
            seen.insert(value.clone(), items.len());
            items.push(BlendedChoice {
                text: value,
                annotation,
            });
            added += 1;
        }
    }

    fn cangjie_wildcard(&self, pat: &str) -> Option<Vec<BlendedChoice>> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for id in CANGJIE_TABLES {
            let Some(cin) = self.cangjie.get(id) else {
                continue;
            };
            for value in cin.lookup_wildcard(pat, Some('?'), Some('*'), 128) {
                if is_big5_or_hkscs(&value) && seen.insert(value.clone()) {
                    out.push(BlendedChoice {
                        text: value,
                        annotation: format!("{pat} · 倉"),
                    });
                }
            }
        }
        Some(out)
    }

    /// `(score, text, annotation)` for the Cantonese layer.
    fn cantonese_layer(&self, composer: &BlendedComposer, pat: &str) -> Vec<(f32, String, String)> {
        let mut scored: Vec<(f32, String, String)> = Vec::new();
        if pat.len() <= 8 {
            let mut seen_jyutping: HashSet<String> = HashSet::new();
            for syl in parse_cantonese_syllable(composer.scheme, pat) {
                if !seen_jyutping.insert(syl.jyutping_base.clone()) {
                    continue;
                }
                let query = format!("{CANTONESE_KEY_PREFIX}{}", syl.jyutping_base);
                for hit in self.lexicon.find_unigrams(&query).into_iter().take(16) {
                    if is_big5_or_hkscs(hit.value) {
                        scored.push((hit.log_prob, hit.value.to_string(), format!("{pat} · 粵")));
                    }
                }
            }
        }
        if composer.abbreviations && (2..=10).contains(&pat.len()) {
            for (word, score) in
                lookup_cantonese_acronym_phrases(composer.scheme, false, &self.lexicon, pat, 24)
            {
                if is_big5_or_hkscs(&word) {
                    scored.push((score + 0.35, word, format!("{pat} · 粵")));
                }
            }
            if pat.len() >= 3 {
                let exact = format!("{CANTONESE_ANCHOR_PREFIX}{pat}");
                for (query, hits) in self.lexicon.find_unigrams_by_prefix(&exact, 12) {
                    if query == exact {
                        continue;
                    }
                    let Some(top) = hits.first() else {
                        continue;
                    };
                    let code = query.strip_prefix(CANTONESE_ANCHOR_PREFIX).unwrap_or(query);
                    let word = top
                        .value
                        .split_once('\t')
                        .map(|(word, _)| word)
                        .unwrap_or(top.value);
                    if !word.is_empty() && is_big5_or_hkscs(word) {
                        scored.push((
                            top.log_prob - 0.50,
                            word.to_string(),
                            format!("{code} · 粵"),
                        ));
                    }
                }
            }
        }
        scored
    }

    /// Exact `@E:` hits, then bounded prefix hits (upstream order: score, then shorter key, then
    /// key text). Returns `(candidate text, matched English key)`.
    pub fn english_candidates(
        &self,
        raw_pat: &str,
        allow_prefix: bool,
        limit: usize,
    ) -> Vec<(String, String)> {
        let pat = raw_pat.trim().to_ascii_lowercase();
        if pat.is_empty()
            || pat.len() > BLENDED_TOKEN_MAX_LEN
            || limit == 0
            || !pat.bytes().all(|b| b.is_ascii_lowercase())
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let exact = format!("{ENGLISH_KEY_PREFIX}{pat}");
        for hit in self.lexicon.find_unigrams(&exact) {
            if seen.insert(hit.value.to_string()) {
                out.push((hit.value.to_string(), pat.clone()));
                if out.len() >= limit {
                    return out;
                }
            }
        }
        if !allow_prefix || pat.len() < 2 {
            return out;
        }
        let groups = self.lexicon.find_unigrams_by_prefix(&exact, ENGLISH_PREFIX_SCAN_GROUPS);
        let mut scored: Vec<(f32, usize, String, String)> = Vec::new();
        for (query, hits) in groups {
            if query == exact {
                continue;
            }
            let key = query.strip_prefix(ENGLISH_KEY_PREFIX).unwrap_or(query);
            for hit in hits.into_iter().take(2) {
                scored.push((
                    hit.log_prob,
                    key.len(),
                    hit.value.to_string(),
                    key.to_string(),
                ));
            }
        }
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.3.cmp(&b.3))
        });
        for (_, _, text, key) in scored {
            if seen.insert(text.clone()) {
                out.push((text, key));
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    fn boost_bigrams(
        &self,
        composer: &BlendedComposer,
        items: &mut [BlendedChoice],
        cangjie_tail_start: Option<usize>,
    ) {
        let en_tail_idx = items
            .iter()
            .rposition(|item| item.annotation == "EN")
            .filter(|idx| *idx + 1 == items.len())
            .unwrap_or(items.len());
        let end = cangjie_tail_start.unwrap_or(en_tail_idx).min(en_tail_idx);
        self.boost_bigrams_range(composer, items, end);
    }

    fn boost_bigrams_range(
        &self,
        composer: &BlendedComposer,
        items: &mut [BlendedChoice],
        end: usize,
    ) {
        if end <= 2 || composer.last_committed.is_empty() {
            return;
        }
        let mut lex_map: HashMap<&str, f32> = HashMap::new();
        self.lexicon
            .collect_bigram_scores_after_prev(&composer.last_committed, &mut lex_map);
        if composer.last_committed.chars().count() > 1 {
            if let Some(last) = composer.last_committed.chars().last() {
                let last = last.to_string();
                self.lexicon
                    .collect_bigram_scores_after_prev(&last, &mut lex_map);
            }
        }
        let mut scores: HashMap<String, f32> = HashMap::new();
        for (key, score) in lex_map {
            if score > -9.0 {
                scores
                    .entry(key.to_string())
                    .and_modify(|best| {
                        if score > *best {
                            *best = score;
                        }
                    })
                    .or_insert(score);
            }
        }
        for ((prev, _, curr), score) in &self.cache.bigrams {
            if *score > -9.0
                && (prev == &composer.last_committed
                    || composer
                        .last_committed
                        .chars()
                        .last()
                        .map(|c| c.to_string())
                        .as_deref()
                        == Some(prev.as_str()))
            {
                let boosted = *score + 0.25;
                scores
                    .entry(curr.clone())
                    .and_modify(|best| {
                        if boosted > *best {
                            *best = boosted;
                        }
                    })
                    .or_insert(boosted);
            }
        }
        if scores.is_empty() {
            return;
        }
        let mut middle: Vec<(bool, f32, usize, BlendedChoice)> = items[1..end]
            .iter()
            .cloned()
            .enumerate()
            .map(|(idx, item)| {
                let score = scores.get(&item.text).copied();
                (
                    score.is_some(),
                    score.unwrap_or(f32::NEG_INFINITY),
                    idx,
                    item,
                )
            })
            .collect();
        if !middle.iter().any(|(hit, _, _, _)| *hit) {
            return;
        }
        middle.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
                .then_with(|| a.2.cmp(&b.2))
        });
        let tail: Vec<BlendedChoice> = items[end..].to_vec();
        for (offset, (_, _, _, item)) in middle.into_iter().enumerate() {
            items[1 + offset] = item;
        }
        for (offset, item) in tail.into_iter().enumerate() {
            items[end + offset] = item;
        }
    }
}

fn is_token_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '_' | '@' | '/' | '-' | '.' | ':' | '?' | '=' | '&' | '%' | '+' | '#' | '~'
    )
}

/// Idle (non-token) punctuation that continues an ASCII token instead of becoming Chinese
/// punctuation. Mirrors upstream `blended_should_extend_ascii_token`.
fn token_extends_idle(keys: &str, ch: char) -> bool {
    match ch {
        '_' | '@' | '/' | '-' => true,
        '.' => keys == "www",
        ':' => matches!(keys, "http" | "https" | "ftp" | "mailto" | "file"),
        _ => false,
    }
}

/// Upstream `generic_chinese_punctuation` for the keys the mixed mode reaches.
fn chinese_punctuation(ch: char) -> Option<&'static str> {
    match ch {
        ',' => Some("，"),
        '.' => Some("。"),
        '?' => Some("？"),
        '!' => Some("！"),
        ':' => Some("："),
        ';' => Some("；"),
        '(' => Some("（"),
        ')' => Some("）"),
        '[' => Some("「"),
        ']' => Some("」"),
        '{' => Some("『"),
        '}' => Some("』"),
        '<' => Some("《"),
        '>' => Some("》"),
        '\'' | '\\' => Some("、"),
        '~' => Some("～"),
        '`' => Some("‘"),
        '"' => Some("“"),
        '#' => Some("＃"),
        '$' => Some("＄"),
        '%' => Some("％"),
        '^' => Some("︿"),
        '&' => Some("＆"),
        '*' => Some("＊"),
        '_' => Some("＿"),
        '+' => Some("＋"),
        '|' => Some("｜"),
        _ => None,
    }
}
