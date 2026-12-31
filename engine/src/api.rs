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

    /// Builds a composer using the desktop default configuration
    /// (`SmartCantoneseConfig::default()` in upstream `engine.rs`):
    /// `RomanizationScheme = NewYale`, `FuzzyLazySounds = false`,
    /// `EnablePhonologicalAbbreviations = false`, `ComposingTextBufferSize = 15`,
    /// `CandidateCursorAtEndOfTargetBlock = false`, `UseDynamicFrequency = true`,
    /// `AllowNumericToneInput = false`.
    ///
    /// `abbreviations` opts into the upstream experimental `@CI:` initial abbreviations. It is a
    /// separate argument, not the default, so the desktop reference stays the baseline.
    pub fn composer(&self, scheme: CantoneseScheme, abbreviations: bool) -> SmartCantoneseComposer {
        let mut composer = SmartCantoneseComposer::new(
            scheme,
            false,               // FuzzyLazySounds default = false
            DEFAULT_BUFFER_SIZE, // ComposingTextBufferSize default = 15
            false,               // CandidateCursorAtEndOfTargetBlock default = false
        );
        composer.set_phonological_abbreviations(abbreviations);
        composer.set_frequency_and_tone_options(true, false); // UseDynamicFrequency = true, AllowNumericToneInput = false
        composer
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

    /// Convenience: type a whole query into a fresh composer and snapshot the result. Uses the
    /// desktop default configuration, with initial abbreviations off.
    pub fn run_query(&self, scheme: CantoneseScheme, query: &str) -> QueryOutcome {
        let mut composer = self.composer(scheme, false);
        for ch in query.chars() {
            self.feed(&mut composer, ch);
        }
        self.outcome(&composer)
    }
}
