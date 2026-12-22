//! SmartMandarin bigram + backoff Viterbi lattice decoder and sentence composer.
//!
//! Operates directly over zero-copy `LexiconStore` unigrams/bigrams merged with
//! `UserLearningCache` user phrases, learned bigrams, and candidate overrides.

use std::collections::{HashMap, HashSet};

use crate::klm::LexiconStore;
use crate::mandarin::{
    is_single_syllable_key, is_special_lexicon_key, BopomofoSyllable, PASSTHRU_KEY_PREFIX,
};
use crate::user_db::UserLearningCache;

const MAX_PHRASE_LEN: usize = 6;
const UNK_UNIGRAM_SCORE: f32 = -9.5;
const UNK_BACKOFF: f32 = -0.35;
const USER_OVERRIDE_BONUS: f32 = 6.5;
const SINGLE_CHAR_MULTI_RUN_OVERRIDE_BONUS: f32 = 1.0;
const PINNED_BONUS: f32 = 25.0;
const PHRASE_LENGTH_BONUS_PER_EXTRA_SLOT: f32 = 0.30;

#[derive(Debug, Clone)]
pub struct SyllableSlot {
    pub qstring: String,
    pub fallback_text: String,
    pub is_punctuation: bool,
}

#[derive(Debug, Clone)]
pub struct DecodedSegment {
    pub start_slot: usize,
    pub end_slot: usize,
    pub qstring: String,
    pub text: String,
    pub backoff: f32,
}

#[derive(Debug, Clone)]
pub struct CandidateChoice {
    pub text: String,
    pub start_slot: usize,
    pub span_len: usize,
    pub qstring: String,
    pub score: f32,
}

#[derive(Debug, Clone)]
struct PinnedSpan {
    start_slot: usize,
    span_len: usize,
    text: String,
}

#[derive(Debug, Clone)]
pub struct SmartMandarinComposer {
    slots: Vec<SyllableSlot>,
    cursor: usize, // slot index 0..=slots.len()
    pinned: Vec<PinnedSpan>,
    forced_breaks: HashSet<usize>,
    segments: Vec<DecodedSegment>,
    mark_anchor: Option<usize>,
    pub max_buffer_len: usize,
    pub cursor_at_end_of_target_block: bool,
}

impl Default for SmartMandarinComposer {
    fn default() -> Self {
        Self::new(15, false)
    }
}

impl SmartMandarinComposer {
    pub fn new(max_buffer_len: usize, cursor_at_end_of_target_block: bool) -> Self {
        Self {
            slots: Vec::new(),
            cursor: 0,
            pinned: Vec::new(),
            forced_breaks: HashSet::new(),
            segments: Vec::new(),
            mark_anchor: None,
            max_buffer_len: max_buffer_len.clamp(4, 40),
            cursor_at_end_of_target_block,
        }
    }

    pub fn clear(&mut self) {
        self.slots.clear();
        self.cursor = 0;
        self.pinned.clear();
        self.forced_breaks.clear();
        self.segments.clear();
        self.mark_anchor = None;
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn len(&self) -> usize {
        self.slots.len()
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

    pub fn segments(&self) -> &[DecodedSegment] {
        &self.segments
    }

    pub fn full_text(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            out.push_str(&seg.text);
        }
        out
    }

    /// Inserts a literal ASCII/digit passthrough slot (`\x1Fpassthru:<ch>`) that never merges
    /// across adjacent Chinese syllables.
    pub fn insert_passthrough_char(
        &mut self,
        ch: char,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> String {
        self.insert_slot(
            format!("{PASSTHRU_KEY_PREFIX}{ch}"),
            ch.to_string(),
            lexicon,
            user_cache,
        )
    }

    /// Inserts a syllable or punctuation qstring at the current cursor.
    /// Returns any leftmost segment text auto-committed due to buffer overflow.
    pub fn insert_slot(
        &mut self,
        qstring: String,
        fallback_text: String,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> String {
        self.mark_anchor = None;
        let idx = self.cursor.min(self.slots.len());
        let is_punctuation = is_special_lexicon_key(&qstring);
        self.slots.insert(
            idx,
            SyllableSlot {
                qstring,
                fallback_text,
                is_punctuation,
            },
        );
        // Shift/invalidate pinned spans affected by insertion.
        self.pinned.retain_mut(|p| {
            let p_end = p.start_slot + p.span_len;
            if idx <= p.start_slot {
                p.start_slot += 1;
                true
            } else if idx >= p_end {
                true
            } else {
                false
            }
        });
        // Shift forced breaks located strictly after insertion point.
        let mut next_breaks = HashSet::with_capacity(self.forced_breaks.len());
        for &b in &self.forced_breaks {
            let mapped = if b > idx { b + 1 } else { b };
            if mapped > 0 && mapped < self.slots.len() {
                next_breaks.insert(mapped);
            }
        }
        self.forced_breaks = next_breaks;
        self.cursor = idx + 1;
        self.redecode(lexicon, user_cache);

        let mut overflow_commit = String::new();
        while self.slots.len() > self.max_buffer_len && !self.segments.is_empty() {
            let first = self.segments[0].clone();
            let drop_slots = (first.end_slot - first.start_slot).max(1);
            overflow_commit.push_str(&first.text);
            self.slots.drain(0..drop_slots);
            self.cursor = self.cursor.saturating_sub(drop_slots);
            self.pinned.retain_mut(|p| {
                if p.start_slot >= drop_slots {
                    p.start_slot -= drop_slots;
                    true
                } else {
                    false
                }
            });
            let mut drained_breaks = HashSet::with_capacity(self.forced_breaks.len());
            for &b in &self.forced_breaks {
                if b > drop_slots {
                    let mapped = b - drop_slots;
                    if mapped > 0 && mapped < self.slots.len() {
                        drained_breaks.insert(mapped);
                    }
                }
            }
            self.forced_breaks = drained_breaks;
            self.redecode(lexicon, user_cache);
        }
        overflow_commit
    }

    pub fn can_backspace(&self) -> bool {
        self.cursor > 0 && !self.slots.is_empty()
    }

    pub fn can_delete_forward(&self) -> bool {
        self.cursor < self.slots.len()
    }

    pub fn backspace(&mut self, lexicon: &LexiconStore, user_cache: &UserLearningCache) -> bool {
        self.mark_anchor = None;
        if self.cursor == 0 || self.slots.is_empty() {
            return false;
        }
        let remove_idx = self.cursor - 1;
        self.slots.remove(remove_idx);
        self.cursor -= 1;
        self.adjust_pins_after_delete(remove_idx);
        self.adjust_breaks_after_delete(remove_idx);
        self.redecode(lexicon, user_cache);
        true
    }

    pub fn delete_forward(
        &mut self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> bool {
        self.mark_anchor = None;
        if self.cursor >= self.slots.len() {
            return false;
        }
        let remove_idx = self.cursor;
        self.slots.remove(remove_idx);
        self.adjust_pins_after_delete(remove_idx);
        self.adjust_breaks_after_delete(remove_idx);
        self.redecode(lexicon, user_cache);
        true
    }

    fn adjust_pins_after_delete(&mut self, remove_idx: usize) {
        self.pinned.retain_mut(|p| {
            let p_end = p.start_slot + p.span_len;
            if remove_idx < p.start_slot {
                p.start_slot -= 1;
                true
            } else if remove_idx >= p_end {
                true
            } else {
                false
            }
        });
    }

    fn adjust_breaks_after_delete(&mut self, remove_idx: usize) {
        let new_len = self.slots.len();
        let mut next = HashSet::with_capacity(self.forced_breaks.len());
        for &b in &self.forced_breaks {
            let mapped = if b > remove_idx { b - 1 } else { b };
            if mapped > 0 && mapped < new_len {
                next.insert(mapped);
            }
        }
        self.forced_breaks = next;
    }

    /// Toggles a `Tab 斷詞` forced word boundary at the current cursor (or splits the rightmost
    /// multi-syllable segment when the cursor sits at the end of the buffer).
    /// Returns `Some(true)` if a break was inserted, `Some(false)` if removed, or `None` if no-op.
    pub fn toggle_forced_break_at_cursor(
        &mut self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> Option<bool> {
        self.mark_anchor = None;
        let n = self.slots.len();
        if n < 2 {
            return None;
        }
        if self.cursor > 0 && self.cursor < n {
            if self.forced_breaks.remove(&self.cursor) {
                self.redecode(lexicon, user_cache);
                return Some(false);
            }
            self.forced_breaks.insert(self.cursor);
            // Drop pins crossing the newly forced break.
            let b = self.cursor;
            self.pinned.retain(|p| !(p.start_slot < b && b < p.start_slot + p.span_len));
            self.redecode(lexicon, user_cache);
            return Some(true);
        }
        if self.cursor == n {
            if let Some(seg) = self
                .segments
                .iter()
                .rev()
                .find(|s| s.end_slot.saturating_sub(s.start_slot) >= 2)
                .cloned()
            {
                let b = seg.start_slot + 1;
                if b > 0 && b < n {
                    self.forced_breaks.insert(b);
                    self.pinned
                        .retain(|p| !(p.start_slot < b && b < p.start_slot + p.span_len));
                    self.redecode(lexicon, user_cache);
                    return Some(true);
                }
            }
            if let Some(&max_b) = self.forced_breaks.iter().max() {
                self.forced_breaks.remove(&max_b);
                self.redecode(lexicon, user_cache);
                return Some(false);
            }
        }
        None
    }

    pub fn unpin_matching(&mut self, start_slot: usize, span_len: usize, text: &str) {
        self.pinned
            .retain(|p| !(p.start_slot == start_slot && p.span_len == span_len && p.text == text));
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
            if self.cursor < self.slots.len() {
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
        if self.cursor < self.slots.len() {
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
        self.cursor = self.slots.len();
        true
    }

    /// Returns `(span, display_text)` for any non-empty `Shift+Arrow` marked range (including 1 char).
    pub fn marked_preview_text(&self) -> Option<(usize, String)> {
        let anchor = self.mark_anchor?;
        let (lo, hi) = if anchor < self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };
        let span = hi.saturating_sub(lo);
        if span == 0 || hi > self.slots.len() {
            return None;
        }
        Some((span, self.slice_text_for_slots(lo, hi)))
    }

    /// Extracts `(qstring, phrase)` for the `span` (2..=6) pure Bopomofo syllables immediately
    /// preceding `cursor` (for `Ctrl+2..6` quick phrase addition) without mutating pins until
    /// persistence succeeds.
    pub fn quick_phrase_before_cursor(&self, span: usize) -> Option<(String, String)> {
        if !(2..=MAX_PHRASE_LEN).contains(&span) || self.slots.len() < span || self.cursor < span {
            return None;
        }
        let end = self.cursor.min(self.slots.len());
        if end < span {
            return None;
        }
        let start = end - span;
        let mut q = String::with_capacity(span * 2);
        for s in &self.slots[start..end] {
            if s.is_punctuation || !is_single_syllable_key(&s.qstring) {
                return None;
            }
            q.push_str(&s.qstring);
        }
        let phrase = self.slice_text_for_slots(start, end);
        if phrase.chars().count() != span {
            return None;
        }
        Some((q, phrase))
    }

    /// Pins the `span` syllables immediately preceding `cursor` after quick-save persistence succeeds.
    pub fn pin_quick_phrase_before_cursor(&mut self, span: usize, phrase: &str) {
        if !(2..=MAX_PHRASE_LEN).contains(&span) || self.slots.len() < span || self.cursor < span {
            return;
        }
        let end = self.cursor.min(self.slots.len());
        if end < span {
            return;
        }
        let start = end - span;
        self.mark_anchor = None;
        self.pinned.retain(|p| {
            let pe = p.start_slot + p.span_len;
            pe <= start || p.start_slot >= end
        });
        self.pinned.push(PinnedSpan {
            start_slot: start,
            span_len: span,
            text: phrase.to_string(),
        });
        for b in (start + 1)..end {
            self.forced_breaks.remove(&b);
        }
    }

    /// Returns `(qstring, display_phrase)` for the active Shift+Arrow marked range if valid (2..=6 syllables).
    pub fn marked_phrase_and_qstring(&self) -> Option<(String, String)> {
        let anchor = self.mark_anchor?;
        let (lo, hi) = if anchor < self.cursor {
            (anchor, self.cursor)
        } else {
            (self.cursor, anchor)
        };
        let span = hi.saturating_sub(lo);
        if span < 2 || span > MAX_PHRASE_LEN || hi > self.slots.len() {
            return None;
        }
        // Only allow pure Bopomofo syllables (not punctuation/special slots).
        let mut q = String::new();
        for s in &self.slots[lo..hi] {
            if s.is_punctuation || !is_single_syllable_key(&s.qstring) {
                return None;
            }
            q.push_str(&s.qstring);
        }
        let phrase = self.slice_text_for_slots(lo, hi);
        if phrase.chars().count() == span {
            Some((q, phrase))
        } else {
            None
        }
    }

    fn slice_text_for_slots(&self, lo: usize, hi: usize) -> String {
        let mut chars: Vec<char> = Vec::new();
        for seg in &self.segments {
            let seg_chars: Vec<char> = seg.text.chars().collect();
            let seg_slots = seg.end_slot - seg.start_slot;
            if seg.end_slot <= lo || seg.start_slot >= hi {
                continue;
            }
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

    /// Re-runs Viterbi bigram + backoff decoding across `self.slots`.
    pub fn redecode(&mut self, lexicon: &LexiconStore, user_cache: &UserLearningCache) {
        self.segments.clear();
        let n = self.slots.len();
        if n == 0 {
            return;
        }

        // Collect candidate spans ending at each position `end` (1..=n).
        #[derive(Clone)]
        struct LatticeNode {
            start: usize,
            end: usize,
            qstring: String,
            text: String,
            log_prob: f32,
            backoff: f32,
            bonus: f32,
        }

        let mut nodes_by_end: Vec<Vec<LatticeNode>> = vec![Vec::new(); n + 1];

        for start in 0..n {
            let max_len = MAX_PHRASE_LEN.min(n - start);
            let mut qbuf = String::with_capacity(max_len * 2);

            for span in 1..=max_len {
                let slot = &self.slots[start + span - 1];
                if span > 1
                    && (slot.is_punctuation
                        || self.slots[start].is_punctuation
                        || self.forced_breaks.contains(&(start + span - 1)))
                {
                    break;
                }
                qbuf.push_str(&slot.qstring);
                let end = start + span;

                let pin_match = self
                    .pinned
                    .iter()
                    .find(|p| p.start_slot == start && p.span_len == span);
                let user_override = user_cache.overrides.get(&qbuf);

                // Merge candidates from user unigrams + system KLM unigrams (keep top-K per span for fast DP).
                let mut seen: HashMap<String, (f32, f32)> = HashMap::new();
                let sys_hits = lexicon.find_unigrams(&qbuf);
                let filter_exclusions = if span >= 2 {
                    true
                } else {
                    // For single-syllable slots, only apply exclusions when >=1 non-excluded candidate remains.
                    let has_non_excluded_user = user_cache
                        .unigrams
                        .get(&qbuf)
                        .map(|list| {
                            list.iter()
                                .any(|(v, _, _)| !user_cache.exclusions.contains(&(qbuf.clone(), v.clone())))
                        })
                        .unwrap_or(false);
                    let has_non_excluded_sys = sys_hits
                        .iter()
                        .any(|h| !user_cache.exclusions.contains(&(qbuf.clone(), h.value.to_string())));
                    has_non_excluded_user || has_non_excluded_sys
                };

                if let Some(u_list) = user_cache.unigrams.get(&qbuf) {
                    for (val, prob, back) in u_list {
                        if filter_exclusions
                            && user_cache
                                .exclusions
                                .contains(&(qbuf.clone(), val.clone()))
                        {
                            continue;
                        }
                        // User unigrams should win strongly over single-char splits.
                        let boosted = prob.max(-0.05);
                        seen.entry(val.clone())
                            .and_modify(|e| {
                                if boosted > e.0 {
                                    *e = (boosted, *back);
                                }
                            })
                            .or_insert((boosted, *back));
                    }
                }

                let mut added_sys = 0usize;
                let sys_cap = if span == 1 { 16 } else { 8 };
                for hit in sys_hits.iter() {
                    if filter_exclusions
                        && user_cache
                            .exclusions
                            .contains(&(qbuf.clone(), hit.value.to_string()))
                    {
                        continue;
                    }
                    seen.entry(hit.value.to_string())
                        .and_modify(|e| {
                            if hit.log_prob > e.0 {
                                *e = (hit.log_prob, hit.backoff);
                            }
                        })
                        .or_insert((hit.log_prob, hit.backoff));
                    added_sys += 1;
                    if added_sys >= sys_cap {
                        break;
                    }
                }

                if let Some(pin) = pin_match {
                    seen.entry(pin.text.clone()).or_insert((-0.01, 0.0));
                }

                if seen.is_empty() && span == 1 {
                    if slot.qstring.starts_with(PASSTHRU_KEY_PREFIX) {
                        seen.insert(slot.fallback_text.clone(), (0.0, 0.0));
                    } else {
                        let fb = if !slot.fallback_text.is_empty() {
                            slot.fallback_text.clone()
                        } else if !slot.is_punctuation && is_single_syllable_key(&slot.qstring) {
                            BopomofoSyllable::from_absolute_order_string(&slot.qstring)
                                .composed_string()
                        } else {
                            slot.qstring.clone()
                        };
                        seen.insert(fb, (UNK_UNIGRAM_SCORE, UNK_BACKOFF));
                    }
                }

                // Prune to top 10 by (bonus + log_prob) to keep decoding sub-millisecond.
                let mut ranked: Vec<LatticeNode> = seen
                    .into_iter()
                    .map(|(text, (log_prob, backoff))| {
                        let mut bonus = 0.0f32;
                        if span > 1 && !is_special_lexicon_key(&qbuf) {
                            bonus += PHRASE_LENGTH_BONUS_PER_EXTRA_SLOT * ((span - 1) as f32);
                        }
                        if let Some(pin) = pin_match {
                            if pin.text == text {
                                bonus += PINNED_BONUS;
                            }
                        }
                        if let Some(ov) = user_override {
                            if ov == &text {
                                if span > 1 || n == 1 {
                                    bonus += USER_OVERRIDE_BONUS;
                                } else {
                                    bonus += SINGLE_CHAR_MULTI_RUN_OVERRIDE_BONUS;
                                }
                            }
                        }
                        LatticeNode {
                            start,
                            end,
                            qstring: qbuf.clone(),
                            text,
                            log_prob,
                            backoff,
                            bonus,
                        }
                    })
                    .collect();

                ranked.sort_by(|a, b| {
                    (b.log_prob + b.bonus)
                        .partial_cmp(&(a.log_prob + a.bonus))
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.text.cmp(&b.text))
                });
                ranked.truncate(if span == 1 { 10 } else { 6 });
                nodes_by_end[end].extend(ranked);
            }
        }

        // DP tables: dp[end][node_idx] = (best_score, prev_end, prev_node_idx)
        let mut dp: Vec<Vec<(f32, usize, usize)>> = Vec::with_capacity(n + 1);
        dp.push(vec![(0.0, 0, 0)]); // BOS sentinel at end = 0

        for end in 1..=n {
            let cur_nodes = &nodes_by_end[end];
            let mut row = Vec::with_capacity(cur_nodes.len());
            for node in cur_nodes {
                let mut best_score = f32::NEG_INFINITY;
                let mut best_prev_end = 0usize;
                let mut best_prev_idx = 0usize;

                if node.start == 0 {
                    // Transition from BOS ("!")
                    let trans = lookup_transition_score(
                        "!",
                        0.0,
                        &node.qstring,
                        &node.text,
                        node.log_prob,
                        lexicon,
                        user_cache,
                    );
                    best_score = trans + node.bonus;
                    best_prev_end = 0;
                    best_prev_idx = 0;
                } else {
                    let prev_nodes = &nodes_by_end[node.start];
                    let prev_dp = &dp[node.start];
                    for (pi, pnode) in prev_nodes.iter().enumerate() {
                        let base = prev_dp[pi].0;
                        if !base.is_finite() {
                            continue;
                        }
                        let trans = lookup_transition_score(
                            &pnode.text,
                            pnode.backoff,
                            &node.qstring,
                            &node.text,
                            node.log_prob,
                            lexicon,
                            user_cache,
                        );
                        let cand_score = base + trans + node.bonus;
                        if cand_score > best_score {
                            best_score = cand_score;
                            best_prev_end = node.start;
                            best_prev_idx = pi;
                        }
                    }
                }
                row.push((best_score, best_prev_end, best_prev_idx));
            }
            dp.push(row);
        }

        // Backtrack from best node at end == n
        let last_dp = &dp[n];
        if last_dp.is_empty() {
            return;
        }
        let mut best_idx = 0usize;
        let mut best_total = f32::NEG_INFINITY;
        for (i, &(sc, _, _)) in last_dp.iter().enumerate() {
            if sc > best_total {
                best_total = sc;
                best_idx = i;
            }
        }

        let mut rev_segs = Vec::new();
        let mut cur_end = n;
        let mut cur_idx = best_idx;
        while cur_end > 0 {
            let node = &nodes_by_end[cur_end][cur_idx];
            rev_segs.push(DecodedSegment {
                start_slot: node.start,
                end_slot: node.end,
                qstring: node.qstring.clone(),
                text: node.text.clone(),
                backoff: node.backoff,
            });
            let (_, prev_end, prev_idx) = dp[cur_end][cur_idx];
            cur_end = prev_end;
            cur_idx = prev_idx;
        }
        rev_segs.reverse();
        self.segments = rev_segs;
    }

    /// Collects ranked candidates at the current cursor position (longest-first or ending-at-cursor).
    pub fn collect_candidates(
        &self,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
    ) -> Vec<CandidateChoice> {
        let n = self.slots.len();
        if n == 0 {
            return Vec::new();
        }

        let mut out: Vec<CandidateChoice> = Vec::new();
        let mut seen_texts: HashSet<String> = HashSet::new();

        // Target anchor position:
        // - If cursor_at_end_of_target_block (McBopomofo/KeyKey "before cursor" mode) or cursor == n:
        //   inspect spans ENDING at target_end (default cursor, or 1 if cursor == 0).
        // - Otherwise inspect spans STARTING at target_start (cursor, clamped to n - 1).
        let use_ending = self.cursor_at_end_of_target_block || self.cursor >= n;

        if use_ending {
            let end = if self.cursor == 0 { 1 } else { self.cursor.min(n) };
            let max_span = MAX_PHRASE_LEN.min(end);
            for span in (1..=max_span).rev() {
                let start = end - span;
                if span > 1
                    && (self.slots[start..end].iter().any(|s| s.is_punctuation)
                        || ((start + 1)..end).any(|b| self.forced_breaks.contains(&b)))
                {
                    continue;
                }
                let qstring = self.concat_qstring(start, end);
                self.push_span_candidates(
                    start,
                    span,
                    &qstring,
                    lexicon,
                    user_cache,
                    &mut seen_texts,
                    &mut out,
                );
            }
        } else {
            let start = self.cursor.min(n - 1);
            let max_span = MAX_PHRASE_LEN.min(n - start);
            for span in (1..=max_span).rev() {
                let end = start + span;
                if span > 1
                    && (self.slots[start..end].iter().any(|s| s.is_punctuation)
                        || ((start + 1)..end).any(|b| self.forced_breaks.contains(&b)))
                {
                    continue;
                }
                let qstring = self.concat_qstring(start, end);
                self.push_span_candidates(
                    start,
                    span,
                    &qstring,
                    lexicon,
                    user_cache,
                    &mut seen_texts,
                    &mut out,
                );
            }
        }

        out
    }

    #[allow(clippy::too_many_arguments)]
    fn push_span_candidates(
        &self,
        start: usize,
        span: usize,
        qstring: &str,
        lexicon: &LexiconStore,
        user_cache: &UserLearningCache,
        seen: &mut HashSet<String>,
        out: &mut Vec<CandidateChoice>,
    ) {
        let mut local: Vec<CandidateChoice> = Vec::new();
        let ov = user_cache.overrides.get(qstring);
        let sys_hits = lexicon.find_unigrams(qstring);
        let filter_exclusions = if span >= 2 {
            true
        } else {
            let has_non_excluded_user = user_cache
                .unigrams
                .get(qstring)
                .map(|list| {
                    list.iter()
                        .any(|(v, _, _)| !user_cache.exclusions.contains(&(qstring.to_string(), v.clone())))
                })
                .unwrap_or(false);
            let has_non_excluded_sys = sys_hits
                .iter()
                .any(|h| !user_cache.exclusions.contains(&(qstring.to_string(), h.value.to_string())));
            has_non_excluded_user || has_non_excluded_sys
        };

        if let Some(u_list) = user_cache.unigrams.get(qstring) {
            for (val, prob, _) in u_list {
                if filter_exclusions
                    && user_cache
                        .exclusions
                        .contains(&(qstring.to_string(), val.clone()))
                {
                    continue;
                }
                let boost = if ov.map(|s| s == val).unwrap_or(false) {
                    USER_OVERRIDE_BONUS
                } else {
                    1.0
                };
                local.push(CandidateChoice {
                    text: val.clone(),
                    start_slot: start,
                    span_len: span,
                    qstring: qstring.to_string(),
                    score: *prob + boost,
                });
            }
        }

        for hit in sys_hits {
            if filter_exclusions
                && user_cache
                    .exclusions
                    .contains(&(qstring.to_string(), hit.value.to_string()))
            {
                continue;
            }
            let boost = if ov.map(|s| s == hit.value).unwrap_or(false) {
                USER_OVERRIDE_BONUS
            } else {
                0.0
            };
            local.push(CandidateChoice {
                text: hit.value.to_string(),
                start_slot: start,
                span_len: span,
                qstring: qstring.to_string(),
                score: hit.log_prob + boost,
            });
        }

        local.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.text.cmp(&b.text))
        });

        for item in local {
            if seen.insert(item.text.clone()) {
                out.push(item);
            }
        }
    }

    fn concat_qstring(&self, start: usize, end: usize) -> String {
        let mut q = String::with_capacity((end - start) * 2);
        for s in &self.slots[start..end] {
            q.push_str(&s.qstring);
        }
        q
    }

    /// Pins a user-chosen candidate, records learned override & bigram delta, and re-decodes.
    pub fn apply_candidate_choice(
        &mut self,
        choice: &CandidateChoice,
        move_cursor_after: bool,
        lexicon: &LexiconStore,
        user_cache: &mut UserLearningCache,
    ) {
        self.mark_anchor = None;
        let end = choice.start_slot + choice.span_len;
        // Remove overlapping pinned spans.
        self.pinned.retain(|p| {
            let pe = p.start_slot + p.span_len;
            pe <= choice.start_slot || p.start_slot >= end
        });
        self.pinned.push(PinnedSpan {
            start_slot: choice.start_slot,
            span_len: choice.span_len,
            text: choice.text.clone(),
        });

        // Learn candidate override for non-punctuation queries.
        if !is_special_lexicon_key(&choice.qstring) {
            user_cache
                .overrides
                .insert(choice.qstring.clone(), choice.text.clone());
            user_cache
                .dirty_overrides
                .push((choice.qstring.clone(), choice.text.clone()));
        }

        self.redecode(lexicon, user_cache);

        // Learn adjacent bigram transition if preceded by another decoded segment.
        if !is_special_lexicon_key(&choice.qstring) {
            if let Some(prev_seg) = self
                .segments
                .iter()
                .find(|s| s.end_slot == choice.start_slot && !is_special_lexicon_key(&s.qstring))
            {
                let key = (
                    prev_seg.text.clone(),
                    choice.qstring.clone(),
                    choice.text.clone(),
                );
                let learned_prob = -0.15f32;
                user_cache.bigrams.insert(key.clone(), learned_prob);
                user_cache
                    .dirty_bigrams
                    .push((key.0, key.1, key.2, learned_prob));
            }
        }

        if move_cursor_after {
            self.cursor = end.min(self.slots.len());
        }
    }

    /// Computes combined UTF-16 composition string, UTF-16 cursor offset, and solid underline ranges
    /// with an optional active reading string inserted at the cursor position.
    pub fn build_utf16_view(&self, active_reading: &str) -> (String, usize, Vec<(usize, usize)>) {
        // Compute UTF-16 slot boundary offsets over decoded segments.
        let mut slot_utf16 = vec![0usize; self.slots.len() + 1];
        let mut full = String::new();
        let mut cur_u16 = 0usize;
        let mut seg_u16_ranges: Vec<(usize, usize)> = Vec::with_capacity(self.segments.len());

        for seg in &self.segments {
            let start_u16 = cur_u16;
            let seg_len_u16: usize = seg.text.encode_utf16().count();
            let seg_slots = (seg.end_slot - seg.start_slot).max(1);
            let seg_chars: Vec<char> = seg.text.chars().collect();
            if seg_chars.len() == seg_slots {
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
            seg_u16_ranges.push((start_u16, seg_len_u16));
        }

        let insert_u16 = slot_utf16[self.cursor.min(self.slots.len())];
        let reading_u16 = active_reading.encode_utf16().count();

        if reading_u16 == 0 {
            let mut highlights = Vec::new();
            if let Some(anchor) = self.mark_anchor {
                let lo = anchor.min(self.cursor).min(self.slots.len());
                let hi = anchor.max(self.cursor).min(self.slots.len());
                let u0 = slot_utf16[lo];
                let u1 = slot_utf16[hi];
                if u1 > u0 {
                    highlights.push((u0, u1 - u0));
                }
            }
            if highlights.is_empty() {
                // Match KeyKeyEngine.cpp behavior: highlight cursor-containing WordSegment.
                for &(start, len) in &seg_u16_ranges {
                    if len == 0 {
                        continue;
                    }
                    let end = start + len;
                    if (insert_u16 >= start && insert_u16 < end)
                        || (insert_u16 == cur_u16 && end == cur_u16)
                    {
                        highlights.push((start, len));
                        break;
                    }
                }
            }
            return (full, insert_u16, highlights);
        }

        // Insert active_reading at UTF-16 offset `insert_u16`.
        let split_byte = utf16_offset_to_byte(&full, insert_u16);
        let mut combined = String::with_capacity(full.len() + active_reading.len());
        combined.push_str(&full[..split_byte]);
        combined.push_str(active_reading);
        combined.push_str(&full[split_byte..]);

        let cursor_after_reading = insert_u16 + reading_u16;
        let highlights = vec![(insert_u16, reading_u16)];
        (combined, cursor_after_reading, highlights)
    }
}

fn lookup_transition_score(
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

fn utf16_offset_to_byte(s: &str, utf16_target: usize) -> usize {
    let mut u16_pos = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if u16_pos >= utf16_target {
            return byte_idx;
        }
        u16_pos += ch.len_utf16();
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::klm::{build_klm_bytes, KlmBuildInput};
    use crate::mandarin::KeyboardLayout;
    use std::collections::BTreeMap;

    #[test]
    fn test_viterbi_bigram_disambiguation_and_user_override() {
        let q_ni = KeyboardLayout::Standard
            .syllable_from_key_sequence("su3")
            .absolute_order_string();
        let q_hao = KeyboardLayout::Standard
            .syllable_from_key_sequence("cl3")
            .absolute_order_string();
        let q_nihao = format!("{q_ni}{q_hao}");

        let mut unigrams = BTreeMap::new();
        unigrams.insert(
            q_ni.clone(),
            vec![("擬".to_string(), -2.0, -0.3), ("你".to_string(), -2.2, -0.3)],
        );
        unigrams.insert(
            q_hao.clone(),
            vec![("號".to_string(), -2.0, -0.3), ("好".to_string(), -2.1, -0.3)],
        );
        unigrams.insert(q_nihao.clone(), vec![("你好".to_string(), -1.2, -0.2)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test".to_string(),
            unigrams,
            bigrams: vec![("你".to_string(), q_hao.clone(), "好".to_string(), -0.3)],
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

        let mut comp = SmartMandarinComposer::default();
        comp.insert_slot(q_ni.clone(), "ㄋㄧˇ".to_string(), &store, &cache);
        comp.insert_slot(q_hao.clone(), "ㄏㄠˇ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "你好");

        let cands = comp.collect_candidates(&store, &cache);
        assert!(!cands.is_empty());
        assert_eq!(cands[0].text, "你好");

        // User adds custom phrase override -> must win cleanly.
        cache
            .unigrams
            .insert(q_nihao, vec![("擬好".to_string(), -0.001, 0.0)]);
        comp.redecode(&store, &cache);
        assert_eq!(comp.full_text(), "擬好");
    }

    #[test]
    fn test_viterbi_underscore_leading_syllables_decode_phrases() {
        // ㄒㄧㄢˋ + ㄗㄞˋ ("_d") -> 現在; ㄒㄧㄣ ("_;") + ㄨㄣˊ -> 新聞
        let q_xian = BopomofoSyllable::from_composed_string("ㄒㄧㄢˋ").absolute_order_string();
        let q_zai = BopomofoSyllable::from_composed_string("ㄗㄞˋ").absolute_order_string();
        let q_xin = BopomofoSyllable::from_composed_string("ㄒㄧㄣ").absolute_order_string();
        let q_wen = BopomofoSyllable::from_composed_string("ㄨㄣˊ").absolute_order_string();
        assert_eq!(q_zai, "_d");
        assert_eq!(q_xin, "_;");

        let mut unigrams = BTreeMap::new();
        unigrams.insert(q_xian.clone(), vec![("線".to_string(), -2.0, -0.3)]);
        unigrams.insert(q_zai.clone(), vec![("在".to_string(), -2.0, -0.3)]);
        unigrams.insert(format!("{q_xian}{q_zai}"), vec![("現在".to_string(), -1.0, -0.2)]);
        unigrams.insert(q_xin.clone(), vec![("心".to_string(), -2.0, -0.3)]);
        unigrams.insert(q_wen.clone(), vec![("文".to_string(), -2.0, -0.3)]);
        unigrams.insert(format!("{q_xin}{q_wen}"), vec![("新聞".to_string(), -1.0, -0.2)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test".to_string(),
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
        let cache = UserLearningCache::default();

        let mut comp = SmartMandarinComposer::default();
        comp.insert_slot(q_xian, "ㄒㄧㄢˋ".to_string(), &store, &cache);
        comp.insert_slot(q_zai, "ㄗㄞˋ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "現在");
        assert_eq!(comp.collect_candidates(&store, &cache)[0].text, "現在");

        comp.clear();
        comp.insert_slot(q_xin, "ㄒㄧㄣ".to_string(), &store, &cache);
        comp.insert_slot(q_wen, "ㄨㄣˊ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "新聞");
        assert_eq!(comp.collect_candidates(&store, &cache)[0].text, "新聞");
    }

    #[test]
    fn test_passthru_forced_breaks_and_exclusions() {
        let q_cha = BopomofoSyllable::from_composed_string("ㄔㄚˊ").absolute_order_string();
        let q_xiang = BopomofoSyllable::from_composed_string("ㄒㄧㄤ").absolute_order_string();
        let q_gan = BopomofoSyllable::from_composed_string("ㄍㄢ").absolute_order_string();
        let q_chun = BopomofoSyllable::from_composed_string("ㄔㄨㄣˊ").absolute_order_string();

        let mut unigrams = BTreeMap::new();
        unigrams.insert(q_cha.clone(), vec![("查".to_string(), -3.0, -0.3), ("茶".to_string(), -3.5, -0.3)]);
        unigrams.insert(q_xiang.clone(), vec![("香".to_string(), -3.1, -0.3)]);
        unigrams.insert(q_gan.clone(), vec![("甘".to_string(), -3.2, -0.3)]);
        unigrams.insert(q_chun.clone(), vec![("純".to_string(), -3.1, -0.3)]);
        unigrams.insert(format!("{q_xiang}{q_gan}"), vec![("相干".to_string(), -0.5, 0.0)]);
        unigrams.insert(format!("{q_cha}{q_xiang}"), vec![("茶香".to_string(), -4.5, -0.25)]);
        unigrams.insert(format!("{q_gan}{q_chun}"), vec![("甘醇".to_string(), -4.5, -0.25)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test".to_string(),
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

        // 1. Default decodes 查相干純 because 相干 (-1.5) dominates; Tab at slot 2 splits 相干 -> 茶香甘醇!
        let mut comp = SmartMandarinComposer::default();
        comp.insert_slot(q_cha.clone(), "ㄔㄚˊ".to_string(), &store, &cache);
        comp.insert_slot(q_xiang.clone(), "ㄒㄧㄤ".to_string(), &store, &cache);
        comp.insert_slot(q_gan.clone(), "ㄍㄢ".to_string(), &store, &cache);
        comp.insert_slot(q_chun.clone(), "ㄔㄨㄣˊ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "查相干純");

        comp.move_left(false);
        comp.move_left(false);
        assert_eq!(comp.cursor_slot(), 2);
        assert_eq!(comp.toggle_forced_break_at_cursor(&store, &cache), Some(true));
        assert_eq!(comp.full_text(), "茶香甘醇");

        // Toggle again removes break and restores 查相干純.
        assert_eq!(comp.toggle_forced_break_at_cursor(&store, &cache), Some(false));
        assert_eq!(comp.full_text(), "查相干純");

        // End-of-buffer Tab convenience splits rightmost multi-syllable segment (相干 -> slot 2).
        comp.move_end();
        assert_eq!(comp.toggle_forced_break_at_cursor(&store, &cache), Some(true));
        assert_eq!(comp.full_text(), "茶香甘醇");

        // Mid-sentence passthrough char never merges across adjacent syllables.
        comp.clear();
        comp.insert_slot(q_cha.clone(), "ㄔㄚˊ".to_string(), &store, &cache);
        comp.insert_slot(q_xiang.clone(), "ㄒㄧㄤ".to_string(), &store, &cache);
        comp.insert_passthrough_char('2', &store, &cache);
        comp.insert_passthrough_char('6', &store, &cache);
        comp.insert_slot(q_gan.clone(), "ㄍㄢ".to_string(), &store, &cache);
        comp.insert_slot(q_chun.clone(), "ㄔㄨㄣˊ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "茶香26甘醇");

        // Exclusion of multi-char phrase 相干 forces 茶香甘醇 without Tab, while single-char
        // exclusion keeps at least one char when excluding the sole candidate.
        comp.clear();
        cache
            .exclusions
            .insert((format!("{q_xiang}{q_gan}"), "相干".to_string()));
        comp.insert_slot(q_cha, "ㄔㄚˊ".to_string(), &store, &cache);
        comp.insert_slot(q_xiang, "ㄒㄧㄤ".to_string(), &store, &cache);
        comp.insert_slot(q_gan, "ㄍㄢ".to_string(), &store, &cache);
        comp.insert_slot(q_chun.clone(), "ㄔㄨㄣˊ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "茶香甘醇");

        cache.exclusions.insert((q_chun.clone(), "純".to_string()));
        comp.clear();
        comp.insert_slot(q_chun, "ㄔㄨㄣˊ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "純", "Sole 1-char candidate must not be dropped");

        // quick_phrase_before_cursor must return None when cursor < span instead of grabbing trailing slots.
        comp.clear();
        let q1 = BopomofoSyllable::from_composed_string("ㄔㄚˊ").absolute_order_string();
        let q2 = BopomofoSyllable::from_composed_string("ㄒㄧㄤ").absolute_order_string();
        let q3 = BopomofoSyllable::from_composed_string("ㄍㄢ").absolute_order_string();
        comp.insert_slot(q1, "ㄔㄚˊ".to_string(), &store, &cache);
        comp.insert_slot(q2, "ㄒㄧㄤ".to_string(), &store, &cache);
        comp.insert_slot(q3, "ㄍㄢ".to_string(), &store, &cache);
        comp.move_home();
        assert!(comp.quick_phrase_before_cursor(2).is_none());
        comp.move_right(false);
        assert_eq!(comp.cursor_slot(), 1);
        assert!(comp.quick_phrase_before_cursor(2).is_none());
        comp.move_right(false);
        assert_eq!(comp.cursor_slot(), 2);
        let qp = comp.quick_phrase_before_cursor(2).expect("2 syllables precede cursor");
        assert_eq!(qp.1, "茶香");
    }

    #[test]
    fn test_viterbi_single_char_override_does_not_split_two_char_phrase() {
        let q_dian = BopomofoSyllable::from_composed_string("ㄉㄧㄢˋ").absolute_order_string();
        let q_nao = BopomofoSyllable::from_composed_string("ㄋㄠˇ").absolute_order_string();
        let q_zai = BopomofoSyllable::from_composed_string("ㄗㄞˋ").absolute_order_string();
        let q_diannao = format!("{q_dian}{q_nao}");

        let mut unigrams = BTreeMap::new();
        unigrams.insert(
            q_dian.clone(),
            vec![("電".to_string(), -2.8, -0.35), ("店".to_string(), -3.4, -0.35)],
        );
        unigrams.insert(q_nao.clone(), vec![("腦".to_string(), -3.6, -0.35)]);
        unigrams.insert(q_zai.clone(), vec![("在".to_string(), -2.9, -0.35)]);
        unigrams.insert(q_diannao, vec![("電腦".to_string(), -3.2, -0.25)]);

        let bytes = build_klm_bytes(&KlmBuildInput {
            version: "test".to_string(),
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
        cache.overrides.insert(q_dian.clone(), "店".to_string());

        // 1. Standalone 1-syllable (`n == 1`) gets full USER_OVERRIDE_BONUS -> decodes "店".
        let mut comp = SmartMandarinComposer::default();
        comp.insert_slot(q_dian.clone(), "ㄉㄧㄢˋ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "店");

        // 2. Multi-syllable 2-char phrase (`n == 2`) stays intact -> decodes "電腦" (NOT "店腦").
        comp.insert_slot(q_nao, "ㄋㄠˇ".to_string(), &store, &cache);
        assert_eq!(
            comp.full_text(),
            "電腦",
            "Single-char override must not split a valid 2-char Mandarin phrase"
        );

        // 3. Multi-syllable non-phrase (`ㄉㄧㄢˋ ㄗㄞˋ`) still prefers overridden "店" -> "店在".
        comp.clear();
        comp.insert_slot(q_dian, "ㄉㄧㄢˋ".to_string(), &store, &cache);
        comp.insert_slot(q_zai, "ㄗㄞˋ".to_string(), &store, &cache);
        assert_eq!(comp.full_text(), "店在");
    }
}
