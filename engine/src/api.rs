//! Thin driver shared by the native reference harness and the wasm build.
//!
//! Everything the decoder does lives in the unmodified upstream modules; this file only supplies
//! the desktop-equivalent session configuration and a stable, serialisable result shape so the two
//! targets can be compared keystroke-for-keystroke.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::cantonese::{
    jyutping_toned_to_scheme, lookup_cantonese_readings, CantoneseCandidateChoice, CantoneseScheme,
    SmartCantoneseComposer,
};
use crate::cin::CinTable;
use crate::klm::LexiconStore;
use crate::user_db::UserLearningCache;

/// Upstream `SmartCantoneseConfig::default().buffer_size`.
pub const DEFAULT_BUFFER_SIZE: usize = 15;

/// Minimal JSON string escaper so the harness needs no external crates.
pub fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 2);
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Result of typing one whole query into a fresh composer.
#[derive(Debug, Clone)]
pub struct QueryOutcome {
    pub text: String,
    pub preedit: String,
    pub incomplete: bool,
    pub candidates: Vec<String>,
}

impl QueryOutcome {
    pub fn to_json(&self, query: &str, candidate_limit: usize) -> String {
        let candidates: Vec<String> = self
            .candidates
            .iter()
            .take(candidate_limit)
            .map(|c| format!("\"{}\"", json_escape(c)))
            .collect();
        format!(
            "{{\"q\":\"{}\",\"text\":\"{}\",\"preedit\":\"{}\",\"incomplete\":{},\"candidates\":[{}]}}",
            json_escape(query),
            json_escape(&self.text),
            json_escape(&self.preedit),
            self.incomplete,
            candidates.join(",")
        )
    }
}

/// A loaded lexicon plus the (empty, session-only) learning cache.
pub struct Engine {
    pub(crate) lexicon: LexiconStore,
    pub(crate) cache: UserLearningCache,
    /// Cangjie 3 / Cangjie 5 HK tables for the 混 mode, loaded from a lazy sidecar. Empty until the
    /// host asks for that mode, so plain SmartCantonese never pays for them.
    pub(crate) cangjie: BTreeMap<String, Arc<CinTable>>,
}

impl Engine {
    /// Loads a KKLM2026 lexicon entirely from memory. The web build decodes the compressed
    /// download in wasm first and hands the raw bytes here.
    pub fn load(bytes: Vec<u8>) -> Result<Engine, String> {
        let lexicon = LexiconStore::from_owned_bytes(bytes)?;
        Ok(Engine {
            lexicon,
            cache: UserLearningCache::default(),
            cangjie: BTreeMap::new(),
        })
    }

    pub fn version(&self) -> &str {
        self.lexicon.version()
    }

    pub fn unigram_count(&self) -> usize {
        self.lexicon.unigram_count()
    }

    pub fn bigram_count(&self) -> usize {
        self.lexicon.bigram_count()
    }

    /// Builds a composer with every romanisation helper off: no lazy-sound tolerance, no initial
    /// abbreviations and no mixed abbreviations. This is the v1.1.3 baseline the reference fixture
    /// was captured with, so a later sync can compare like for like. Buffer size, cursor and
    /// frequency settings follow `SmartCantoneseConfig::default()` in upstream `engine.rs`.
    ///
    /// `abbreviations` opts into the upstream `@CI:` initial abbreviations.
    pub fn composer(&self, scheme: CantoneseScheme, abbreviations: bool) -> SmartCantoneseComposer {
        self.composer_with(scheme, false, abbreviations, false)
    }

    /// Builds a composer from the three romanisation helpers the v1.2.1 desktop preferences expose:
    /// lazy-sound tolerance, initial abbreviations and mixed abbreviations. The page sends its own
    /// switch values, so no desktop default is assumed here.
    pub fn composer_with(
        &self,
        scheme: CantoneseScheme,
        fuzzy: bool,
        abbreviations: bool,
        mixed: bool,
    ) -> SmartCantoneseComposer {
        let mut composer = SmartCantoneseComposer::new(scheme, fuzzy, DEFAULT_BUFFER_SIZE, false);
        composer.set_phonological_abbreviations(abbreviations);
        composer.set_mixed_phonological_abbreviations(mixed);
        composer.set_frequency_and_tone_options(true, false);
        composer
    }

    /// Applies the mixed-abbreviation switch to a live composer and re-decodes the current
    /// entries, like [`Engine::set_abbreviations`].
    pub fn set_mixed_abbreviations(&self, composer: &mut SmartCantoneseComposer, enable: bool) {
        composer.set_mixed_phonological_abbreviations(enable);
        composer.redecode(&self.lexicon, &self.cache);
    }

    /// Applies the experimental initial-abbreviation switch to a live composer and re-decodes the
    /// current entries, so the change is visible immediately instead of at the next keystroke.
    pub fn set_abbreviations(&self, composer: &mut SmartCantoneseComposer, enable: bool) {
        composer.set_phonological_abbreviations(enable);
        composer.redecode(&self.lexicon, &self.cache);
    }

    /// Drops every learned candidate override, bigram delta and frequency, leaving the loaded
    /// lexicon intact. The host calls this when the page is leaving, so a kept Worker cannot carry
    /// a trace of what the user chose into a restored page.
    pub fn forget_learning(&mut self) {
        self.cache = UserLearningCache::default();
    }

    /// Feeds one ASCII key. Returns any text auto-committed by buffer overflow (empty while the
    /// composition stays under the buffer size).
    pub fn feed(&self, composer: &mut SmartCantoneseComposer, ch: char) -> String {
        composer.insert_key_char(ch, &self.lexicon, &self.cache)
    }

    /// Deletes one character before the cursor. Returns false when there is nothing to delete.
    pub fn backspace(&self, composer: &mut SmartCantoneseComposer) -> bool {
        composer.backspace(&self.lexicon, &self.cache)
    }

    /// The candidate list for the current cursor, in desktop order.
    pub fn candidates(&self, composer: &SmartCantoneseComposer) -> Vec<CantoneseCandidateChoice> {
        composer.collect_candidates(&self.lexicon, &self.cache)
    }

    /// Applies the candidate at `index` and returns the text that should be committed to the
    /// document, if the desktop session would commit here (`apply_candidate_index` in upstream
    /// `engine.rs`): a non-punctuation choice that leaves the cursor at the end of an all-pinned
    /// clause commits the whole sentence.
    pub fn select_candidate(
        &mut self,
        composer: &mut SmartCantoneseComposer,
        index: usize,
    ) -> Result<String, ()> {
        let choices = self.candidates(composer);
        let Some(choice) = choices.get(index).cloned() else {
            return Err(());
        };
        composer.apply_candidate_choice(&choice, true, &self.lexicon, &mut self.cache);
        if !choice.is_punctuation
            && !composer.is_cursor_before_end()
            && composer.is_active_clause_all_pinned()
        {
            let text = composer.full_text();
            composer.clear();
            return Ok(text);
        }
        Ok(String::new())
    }

    /// Commits the composed sentence and clears the composition (`Enter` / `Space`).
    pub fn commit_composed(&self, composer: &mut SmartCantoneseComposer) -> String {
        if composer.is_empty() {
            return String::new();
        }
        let text = composer.full_text();
        composer.clear();
        text
    }

    /// Commits the raw typed romanisation and clears the composition (`Shift + Enter`).
    pub fn commit_raw(&self, composer: &mut SmartCantoneseComposer) -> String {
        if composer.is_empty() {
            return String::new();
        }
        let text = composer.raw_ascii_text();
        composer.clear();
        text
    }

    /// Space-joined Jyutping with tone digits for one candidate, from the upstream formatter
    /// (`format_cantonese_candidate_jyutping`, the `ShowCantonesePronunciation` option). Empty for
    /// punctuation and for text with a character that has no readable syllable, so the page shows
    /// no partial annotation.
    pub fn candidate_jyutping(&self, choice: &CantoneseCandidateChoice) -> String {
        crate::cantonese::format_cantonese_candidate_jyutping(&self.lexicon, choice)
    }

    /// First canonical reading of each character of `text`, space-joined with tone digits, for the
    /// single-character Cantonese candidates of 混 mode. Empty when any character has no `@CR:`
    /// entry, so the page shows no partial annotation.
    pub fn text_jyutping(&self, text: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        for ch in text.chars() {
            let readings = lookup_cantonese_readings(&self.lexicon, &ch.to_string());
            match readings.first() {
                Some(reading) => parts.push(reading.to_string()),
                None => return String::new(),
            }
        }
        parts.join(" ")
    }

    /// Canonical readings for committed text, one `character reading` pair per character, in the
    /// live scheme. The page shows this after a commit so the user can see how the character they
    /// just typed is spelled. Characters without a `@CR:` entry (ASCII, punctuation) are skipped.
    /// At most ten pairs are shown; a longer commit ends with an ellipsis.
    pub fn reading_hint(&self, text: &str, scheme: CantoneseScheme) -> String {
        const MAX_PAIRS: usize = 10;
        let mut parts: Vec<String> = Vec::new();
        let mut readable = 0usize;
        for ch in text.chars() {
            let readings = lookup_cantonese_readings(&self.lexicon, &ch.to_string());
            if readings.is_empty() {
                continue;
            }
            readable += 1;
            if parts.len() >= MAX_PAIRS {
                continue;
            }
            let mut shown: Vec<String> = Vec::new();
            for reading in readings.into_iter().take(2) {
                let spelling = jyutping_toned_to_scheme(scheme, reading, true);
                if !shown.contains(&spelling) {
                    shown.push(spelling);
                }
            }
            parts.push(format!("{ch} {}", shown.join("/")));
        }
        if readable > parts.len() {
            parts.push("…".to_string());
        }
        parts.join(" · ")
    }

    /// Snapshot after the whole query has been typed.
    pub fn outcome(&self, composer: &SmartCantoneseComposer) -> QueryOutcome {
        QueryOutcome {
            text: composer.full_text(),
            preedit: composer.formatted_preedit(),
            incomplete: composer.has_incomplete_tail(),
            candidates: self
                .candidates(composer)
                .into_iter()
                .map(|c| c.text)
                .collect(),
        }
    }

    /// Convenience: type a whole query into a fresh composer and snapshot the result, with every
    /// romanisation helper off (the v1.1.3 baseline).
    pub fn run_query(&self, scheme: CantoneseScheme, query: &str) -> QueryOutcome {
        self.run_query_with(scheme, query, false, false, false)
    }

    /// Types a whole query with the three romanisation helpers set to the given values.
    pub fn run_query_with(
        &self,
        scheme: CantoneseScheme,
        query: &str,
        fuzzy: bool,
        abbreviations: bool,
        mixed: bool,
    ) -> QueryOutcome {
        let mut composer = self.composer_with(scheme, fuzzy, abbreviations, mixed);
        for ch in query.chars() {
            self.feed(&mut composer, ch);
        }
        self.outcome(&composer)
    }
}
