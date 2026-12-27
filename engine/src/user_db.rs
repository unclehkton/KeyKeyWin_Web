//! Session-only substitute for upstream `user_db` (Windows `winsqlite3`-backed learning store).
//!
//! Upstream persists user phrases, learned bigrams, candidate overrides and per-key frequency to
//! `SmartMandarinUserData.db` on disk. KeyKeyWeb's iron rule is **zero local storage**: nothing may
//! be written to `localStorage`, `IndexedDB`, or any file, because the product runs on shared and
//! regulated computers. So this module keeps the upstream [`UserLearningCache`] **shape** (the
//! decoder reads and writes its fields directly) but stores everything purely in memory for the
//! lifetime of the page. A reload or a tab close forgets it.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};

/// One entry of the generic (non-Cantonese) candidate order, kept for struct compatibility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericOrderEntry {
    pub candidate: String,
    pub use_count: u32,
    pub last_seq: i64,
}

/// In-memory, page-lifetime learning cache. Field-for-field compatible with the upstream struct
/// that `cantonese.rs` and `viterbi.rs` read, minus the SQLite persistence columns.
#[derive(Debug, Clone, Default)]
pub struct UserLearningCache {
    pub data_version: i64,
    pub phrase_epoch: i64,
    pub import_epoch: i64,
    pub unigrams: BTreeMap<String, Vec<(String, f32, f32)>>,
    pub bigrams: HashMap<(String, String, String), f32>,
    pub overrides: HashMap<String, String>,
    pub exclusions: HashSet<(String, String)>,
    pub generic_orders: HashMap<(String, String), Vec<GenericOrderEntry>>,
    pub generic_next_seq: i64,
    pub candidate_freqs: HashMap<String, HashMap<String, (i64, i64)>>,
    pub freq_next_seq: i64,
    pub dirty_bigrams: Vec<(String, String, String, f32)>,
    pub dirty_overrides: Vec<(String, String)>,
    pub dirty_generic_orders: Vec<(String, String, String, u32, i64)>,
    pub dirty_candidate_freqs: Vec<(String, String, i64, i64)>,
}

impl UserLearningCache {
    /// Upstream `user_db` queues a persistent write here. The page-lifetime cache has no writer,
    /// so it keeps the queue for shape compatibility but it is never flushed anywhere.
    pub fn push_dirty_override(&mut self, qstring: String, text: String) {
        self.dirty_overrides.push((qstring, text));
    }

    /// See [`Self::push_dirty_override`]; the queue stays in memory only.
    pub fn push_dirty_bigram(&mut self, prev: String, curr_q: String, curr: String, prob: f32) {
        self.dirty_bigrams.push((prev, curr_q, curr, prob));
    }
}
