//! `wasm32-unknown-unknown` C ABI for the SmartCantonese engine.
//!
//! No wasm-bindgen: plain `extern "C"` exports over exported linear memory. The host (browser or
//! Node) writes the Brotli-compressed lexicon into the module's memory, calls [`kk_load_brotli`],
//! then drives the composer with [`kk_key`] / [`kk_backspace`] / [`kk_select`] and reads the
//! result back with the `*_len` / copy pairs. [`kk_set_abbreviations`] switches the upstream
//! experimental initial abbreviations on or off for the live session. [`kk_forget`] drops the
//! composition and every learned choice when the host page leaves.
//!
//! The engine keeps the whole session in `State`: the loaded lexicon, the composer cursor, the
//! cached candidate list that `kk_select` indexes into, the initial-abbreviation switch, and the
//! "pending commit" text the host should insert into the document. Nothing is persisted anywhere.

use std::sync::Mutex;

use crate::api::Engine;
use crate::blended::BlendedComposer;
use crate::cantonese::{CantoneseCandidateChoice, CantoneseScheme, SmartCantoneseComposer};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Smart,
    Blended,
}

#[derive(Clone)]
enum Choice {
    Cantonese(CantoneseCandidateChoice),
    Direct { text: String, annotation: String },
}

struct State {
    engine: Option<Engine>,
    composer: Option<SmartCantoneseComposer>,
    blended: Option<BlendedComposer>,
    mode: Mode,
    /// The scheme the live SmartCantonese composer was built with.
    scheme: CantoneseScheme,
    /// Candidate list matching the last `kk_candidates` read; `kk_select` indexes into it.
    choices: Vec<Choice>,
    /// Set whenever the composition moves, so the list is rebuilt on the next read.
    choices_stale: bool,
    /// The `@CI:` initial abbreviations, switched by the host page.
    abbreviations: bool,
    /// Mixed abbreviations (`dunglc` -> 凍檸茶), the upstream v1.2.1 default. The page's 簡拼
    /// switch drives this and `abbreviations` together.
    mixed_abbreviations: bool,
    /// Lazy-sound tolerance (`FuzzyLazySounds`), the upstream v1.2.1 default. The host sets it on
    /// every reset; it starts off so the v1.1.3 baseline stays reachable.
    fuzzy: bool,
    /// Jyutping with tone digits under each Cantonese candidate (`ShowCantonesePronunciation`),
    /// off by default like upstream.
    pronunciation: bool,
    /// Opt-in English translation layer (`@E:`), off by default like upstream.
    english: bool,
    /// Text to insert into the host document (buffer overflow, or an auto-commit).
    pending_commit: String,
    /// Canonical readings of the last committed text, formatted in the live scheme. Derived from
    /// the user's commit for immediate display, and dropped with the rest of the page state.
    reading_hint: String,
    last_error: String,
}

static STATE: Mutex<State> = Mutex::new(State {
    engine: None,
    composer: None,
    blended: None,
    mode: Mode::Smart,
    scheme: CantoneseScheme::NewYale,
    choices: Vec::new(),
    choices_stale: true,
    abbreviations: false,
    mixed_abbreviations: false,
    fuzzy: false,
    pronunciation: false,
    english: false,
    pending_commit: String::new(),
    reading_hint: String::new(),
    last_error: String::new(),
});

const ERR_NO_ENGINE: i32 = -1;
const ERR_NO_COMPOSER: i32 = -2;
const ERR_BAD_INDEX: i32 = -3;

fn scheme_from_id(id: u32) -> CantoneseScheme {
    match id {
        1 => CantoneseScheme::Yale,
        2 => CantoneseScheme::SidneyLau,
        3 => CantoneseScheme::EduHK,
        4 => CantoneseScheme::Jyutping,
        _ => CantoneseScheme::NewYale,
    }
}

/// Allocates `len` bytes in the module's linear memory for the host to fill.
#[no_mangle]
pub extern "C" fn kk_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::null_mut();
    }
    let layout = std::alloc::Layout::from_size_align(len, 1).expect("valid layout");
    unsafe { std::alloc::alloc(layout) }
}

/// Frees a buffer previously returned by [`kk_alloc`].
#[no_mangle]
pub extern "C" fn kk_dealloc(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let layout = std::alloc::Layout::from_size_align(len, 1).expect("valid layout");
    unsafe { std::alloc::dealloc(ptr, layout) };
}

/// Decompresses a Brotli stream from `[ptr, ptr+len)` and loads it as the lexicon.
/// Returns 0 on success, negative on error (see [`kk_error`]).
#[no_mangle]
pub extern "C" fn kk_load_brotli(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        STATE.lock().unwrap().last_error = "empty compressed lexicon".to_string();
        return ERR_NO_ENGINE;
    }
    let input = unsafe { std::slice::from_raw_parts(ptr, len) };
    let raw = match crate::brotli::decompress(input) {
        Ok(raw) => raw,
        Err(err) => {
            STATE.lock().unwrap().last_error = err;
            return ERR_NO_ENGINE;
        }
    };
    match Engine::load(raw) {
        Ok(engine) => {
            let mut state = STATE.lock().unwrap();
            state.engine = Some(engine);
            state.composer = None;
            state.blended = None;
            state.choices.clear();
            state.choices_stale = true;
            state.abbreviations = false;
            state.mixed_abbreviations = false;
            state.fuzzy = false;
            state.pronunciation = false;
            state.english = false;
            state.pending_commit.clear();
            state.reading_hint.clear();
            state.last_error.clear();
            0
        }
        Err(err) => {
            STATE.lock().unwrap().last_error = err;
            ERR_NO_ENGINE
        }
    }
}

/// Selects the engine that [`kk_reset`] builds: 0 = SmartCantonese, 1 = 混 (BlendedMixed).
/// Both composers are dropped so a mode switch cannot carry a stale composition across.
#[no_mangle]
pub extern "C" fn kk_set_mode(mode: u32) -> i32 {
    let mut state = STATE.lock().unwrap();
    state.mode = if mode == 1 {
        Mode::Blended
    } else {
        Mode::Smart
    };
    state.composer = None;
    state.blended = None;
    state.choices.clear();
    state.choices_stale = true;
    state.pending_commit.clear();
    state.reading_hint.clear();
    0
}

/// Decompresses a Brotli KLM sidecar holding the Cangjie 3/5 tables and attaches it to the loaded
/// engine. Returns 0 on success, negative on error (see [`kk_error`]).
#[no_mangle]
pub extern "C" fn kk_load_cin_brotli(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        STATE.lock().unwrap().last_error = "empty Cangjie sidecar".to_string();
        return ERR_NO_ENGINE;
    }
    let input = unsafe { std::slice::from_raw_parts(ptr, len) };
    let raw = match crate::brotli::decompress(input) {
        Ok(raw) => raw,
        Err(err) => {
            STATE.lock().unwrap().last_error = err;
            return ERR_NO_ENGINE;
        }
    };
    let mut state = STATE.lock().unwrap();
    let Some(engine) = state.engine.as_mut() else {
        state.last_error = "no lexicon loaded".to_string();
        return ERR_NO_ENGINE;
    };
    match engine.load_cangjie_sidecar(raw) {
        Ok(_) => 0,
        Err(err) => {
            state.last_error = err;
            ERR_NO_ENGINE
        }
    }
}

/// Enables or disables the opt-in English translation layer (`@E:`). Applies to the live
/// SmartCantonese list, the 混 mode and every later reset. Returns 0 on success.
#[no_mangle]
pub extern "C" fn kk_set_english(enable: i32) -> i32 {
    let mut state = STATE.lock().unwrap();
    state.english = enable != 0;
    state.choices.clear();
    state.choices_stale = true;
    0
}

/// Starts a fresh composer with the romanisation helpers the host has set (see
/// [`kk_set_abbreviations`], [`kk_set_mixed_abbreviations`] and [`kk_set_fuzzy`]) for the given
/// scheme. Clears the pending commit text.
#[no_mangle]
pub extern "C" fn kk_reset(scheme: u32) -> i32 {
    let (smart, blended, err) = {
        let state = STATE.lock().unwrap();
        let Some(engine) = state.engine.as_ref() else {
            return ERR_NO_ENGINE;
        };
        match state.mode {
            Mode::Smart => (
                Some(engine.composer_with(
                    scheme_from_id(scheme),
                    state.fuzzy,
                    state.abbreviations,
                    state.mixed_abbreviations,
                )),
                None,
                String::new(),
            ),
            Mode::Blended => {
                match engine.blended_composer(scheme_from_id(scheme), state.abbreviations) {
                    Ok(composer) => (None, Some(composer), String::new()),
                    Err(message) => (None, None, message),
                }
            }
        }
    };
    if !err.is_empty() {
        STATE.lock().unwrap().last_error = err;
        return ERR_NO_ENGINE;
    }
    let mut state = STATE.lock().unwrap();
    state.scheme = scheme_from_id(scheme);
    state.composer = smart;
    state.blended = blended;
    state.choices.clear();
    state.choices_stale = true;
    state.pending_commit.clear();
    state.reading_hint.clear();
    0
}

/// Enables or disables the upstream experimental phonological initial abbreviations (`@CI:`).
/// The setting applies to the live composer at once (re-decoding the current entries) and to
/// every later [`kk_reset`]. Returns 0 on success, negative when no engine is loaded.
#[no_mangle]
pub extern "C" fn kk_set_abbreviations(enable: i32) -> i32 {
    let mut state = STATE.lock().unwrap();
    let enable = enable != 0;
    state.abbreviations = enable;
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return ERR_NO_ENGINE;
    };
    if let Some(composer) = composer.as_mut() {
        engine.set_abbreviations(composer, enable);
    }
    if let Some(blended) = blended.as_mut() {
        blended.set_abbreviations(enable);
    }
    choices.clear();
    *choices_stale = true;
    0
}

/// Enables or disables the upstream mixed abbreviations (`dunglc` -> 凍檸茶). Applies to the live
/// composer at once and to every later [`kk_reset`]. Returns 0 on success, negative when no engine
/// is loaded.
#[no_mangle]
pub extern "C" fn kk_set_mixed_abbreviations(enable: i32) -> i32 {
    let mut state = STATE.lock().unwrap();
    let enable = enable != 0;
    state.mixed_abbreviations = enable;
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return ERR_NO_ENGINE;
    };
    if let Some(composer) = composer.as_mut() {
        engine.set_mixed_abbreviations(composer, enable);
    }
    choices.clear();
    *choices_stale = true;
    0
}

/// Enables or disables lazy-sound tolerance (`n`/`l`, `ng`/`null` initial and the like). The next
/// [`kk_reset`] builds its composer with it. A live composer is rebuilt under the same keys, so
/// the change shows at once. Returns 0 on success, negative when no engine is loaded.
#[no_mangle]
pub extern "C" fn kk_set_fuzzy(enable: i32) -> i32 {
    let mut state = STATE.lock().unwrap();
    let fuzzy = enable != 0;
    state.fuzzy = fuzzy;
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        scheme,
        abbreviations,
        mixed_abbreviations,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return ERR_NO_ENGINE;
    };
    if let Some(old) = composer.as_ref() {
        let raw = old.raw_ascii_text();
        let mut rebuilt = engine.composer_with(*scheme, fuzzy, *abbreviations, *mixed_abbreviations);
        for ch in raw.chars() {
            engine.feed(&mut rebuilt, ch);
        }
        *composer = Some(rebuilt);
    }
    choices.clear();
    *choices_stale = true;
    0
}

/// Enables or disables the Jyutping annotation on Cantonese candidates (upstream
/// `ShowCantonesePronunciation`, off by default). Returns 0 on success, negative when no engine is
/// loaded.
#[no_mangle]
pub extern "C" fn kk_set_pronunciation(enable: i32) -> i32 {
    let mut state = STATE.lock().unwrap();
    if state.engine.is_none() {
        return ERR_NO_ENGINE;
    }
    state.pronunciation = enable != 0;
    state.choices_stale = true;
    0
}

/// Loads a raw (uncompressed) KKLM2026 lexicon from `[ptr, ptr+len)`. Returns 0 on success.
#[no_mangle]
pub extern "C" fn kk_load_raw(ptr: *const u8, len: usize) -> i32 {
    if ptr.is_null() || len == 0 {
        STATE.lock().unwrap().last_error = "empty lexicon".to_string();
        return ERR_NO_ENGINE;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
    match Engine::load(bytes) {
        Ok(engine) => {
            let mut state = STATE.lock().unwrap();
            state.engine = Some(engine);
            state.composer = None;
            state.blended = None;
            state.choices.clear();
            state.choices_stale = true;
            state.abbreviations = false;
            state.mixed_abbreviations = false;
            state.fuzzy = false;
            state.pronunciation = false;
            state.english = false;
            state.pending_commit.clear();
            state.reading_hint.clear();
            state.last_error.clear();
            0
        }
        Err(err) => {
            STATE.lock().unwrap().last_error = err;
            ERR_NO_ENGINE
        }
    }
}

/// Clears the composition and the pending commit text.
#[no_mangle]
pub extern "C" fn kk_clear() -> i32 {
    let mut state = STATE.lock().unwrap();
    let State {
        composer,
        blended,
        choices,
        choices_stale,
        pending_commit,
        reading_hint,
        ..
    } = &mut *state;
    if let Some(composer) = composer.as_mut() {
        composer.clear();
    }
    if let Some(blended) = blended.as_mut() {
        blended.clear();
    }
    choices.clear();
    *choices_stale = true;
    pending_commit.clear();
    reading_hint.clear();
    0
}

/// Forgets the adjacent-commit bigram context while keeping the live composition. A key the page
/// passes through to the document (space, an arrow, an unrelated shortcut) ends the adjacency, so
/// the next 混 word must not inherit it. No-op outside 混. Returns 0.
#[no_mangle]
pub extern "C" fn kk_forget_context() -> i32 {
    let mut state = STATE.lock().unwrap();
    if let Some(blended) = state.blended.as_mut() {
        blended.forget_context();
    }
    0
}

/// Forgets the whole page session: the composition, the cached candidates, the pending commit
/// text, the English and pronunciation switches and every learned choice the engine's in-memory
/// cache holds. Unlike [`kk_clear`], which only drops the composition so the user's session
/// learning survives a mode switch, this is for a host that is leaving the page and keeps the
/// module alive. The helper switches (abbreviations, mixed, lazy sounds) stay as the host set them;
/// they hold nothing of the user's input.
#[no_mangle]
pub extern "C" fn kk_forget() -> i32 {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        english,
        pronunciation,
        pending_commit,
        reading_hint,
        ..
    } = &mut *state;
    if let Some(engine) = engine.as_mut() {
        engine.forget_learning();
    }
    if let Some(composer) = composer.as_mut() {
        composer.clear();
    }
    if let Some(blended) = blended.as_mut() {
        blended.clear();
    }
    *english = false;
    *pronunciation = false;
    choices.clear();
    *choices_stale = true;
    pending_commit.clear();
    reading_hint.clear();
    0
}

/// Feeds one Unicode code point as a key. Returns 1 when handled, 0 when ignored, negative on error.
#[no_mangle]
pub extern "C" fn kk_key(cp: u32) -> i32 {
    let Some(ch) = char::from_u32(cp) else {
        return 0;
    };
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        pending_commit,
        english,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return ERR_NO_ENGINE;
    };
    let committed = match (composer.as_mut(), blended.as_mut()) {
        (Some(composer), _) => engine.feed(composer, ch),
        (_, Some(blended)) => engine.blended_feed(blended, ch, *english),
        _ => return ERR_NO_COMPOSER,
    };
    if !committed.is_empty() {
        pending_commit.push_str(&committed);
    }
    choices.clear();
    *choices_stale = true;
    1
}

/// Deletes one character before the cursor. Returns 1 when something was deleted, 0 when there is
/// nothing to delete, negative on error.
#[no_mangle]
pub extern "C" fn kk_backspace() -> i32 {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return ERR_NO_ENGINE;
    };
    let removed = match (composer.as_mut(), blended.as_mut()) {
        (Some(composer), _) => engine.backspace(composer),
        (_, Some(blended)) => blended.backspace(),
        _ => return ERR_NO_COMPOSER,
    };
    choices.clear();
    *choices_stale = true;
    if removed {
        1
    } else {
        0
    }
}

/// Reads the current candidate list, rebuilding it if the composition has moved.
fn ensure_choices(state: &mut State) {
    if !state.choices_stale {
        return;
    }
    let english = state.english;
    let mode = state.mode;
    let choices = match mode {
        Mode::Smart => match (state.engine.as_ref(), state.composer.as_ref()) {
            (Some(engine), Some(composer)) => {
                let mut list: Vec<Choice> = engine
                    .candidates(composer)
                    .into_iter()
                    .map(Choice::Cantonese)
                    .collect();
                if english {
                    let raw = composer.raw_ascii_text();
                    if raw.len() >= 3
                        && raw.bytes().all(|b| b.is_ascii_lowercase())
                        && !composer.is_cursor_before_end()
                    {
                        let existing: std::collections::HashSet<String> = list
                            .iter()
                            .map(|choice| choice_text(choice).to_string())
                            .collect();
                        for (text, key) in engine.english_candidates(&raw, false, 12) {
                            if !existing.contains(&text) {
                                list.push(Choice::Direct {
                                    text,
                                    annotation: format!("{key} · 英譯"),
                                });
                            }
                        }
                    }
                }
                list
            }
            _ => Vec::new(),
        },
        Mode::Blended => match (state.engine.as_ref(), state.blended.as_ref()) {
            (Some(engine), Some(blended)) => engine
                .blended_candidates(blended, english)
                .into_iter()
                .map(|choice| Choice::Direct {
                    text: choice.text,
                    annotation: choice.annotation,
                })
                .collect(),
            _ => Vec::new(),
        },
    };
    state.choices = choices;
    state.choices_stale = false;
}

fn choice_text(choice: &Choice) -> &str {
    match choice {
        Choice::Cantonese(c) => c.text.as_str(),
        Choice::Direct { text, .. } => text.as_str(),
    }
}

/// Applies the candidate at `index` from the last candidate list.
/// Returns 1 on success, 0 when the engine has no composition, negative on error.
#[no_mangle]
pub extern "C" fn kk_select(index: usize) -> i32 {
    let mut state = STATE.lock().unwrap();
    ensure_choices(&mut state);
    if state.choices.is_empty() {
        return 0;
    }
    if index >= state.choices.len() {
        return ERR_BAD_INDEX;
    }
    let mode = state.mode;
    let english = state.english;
    let choice = state.choices[index].clone();
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_mut() else {
        return ERR_NO_ENGINE;
    };
    let text = match choice {
        Choice::Cantonese(_) => {
            if mode != Mode::Smart {
                return ERR_NO_COMPOSER;
            }
            let Some(composer) = composer.as_mut() else {
                return ERR_NO_COMPOSER;
            };
            match engine.select_candidate(composer, index) {
                Ok(text) => text,
                Err(()) => return ERR_BAD_INDEX,
            }
        }
        Choice::Direct { text, .. } => {
            if mode == Mode::Blended {
                let Some(blended) = blended.as_mut() else {
                    return ERR_NO_COMPOSER;
                };
                match engine.blended_select(blended, index, english) {
                    Ok(text) => text,
                    Err(()) => return ERR_BAD_INDEX,
                }
            } else {
                let Some(composer) = composer.as_mut() else {
                    return ERR_NO_COMPOSER;
                };
                composer.clear();
                text
            }
        }
    };
    if !text.is_empty() {
        pending_commit.push_str(&text);
    }
    choices.clear();
    *choices_stale = true;
    1
}

/// Commits `Space`: the composed sentence in SmartCantonese, the first candidate in 混.
/// Returns the number of bytes appended (0 when there was nothing to commit).
#[no_mangle]
pub extern "C" fn kk_commit_composed() -> usize {
    let mut state = STATE.lock().unwrap();
    ensure_choices(&mut state);
    let mode = state.mode;
    let english = state.english;
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return 0;
    };
    let committed = match mode {
        Mode::Smart => match composer.as_mut() {
            Some(composer) => engine.commit_composed(composer),
            None => String::new(),
        },
        Mode::Blended => match blended.as_mut() {
            Some(blended) if !choices.is_empty() => engine
                .blended_select(blended, 0, english)
                .unwrap_or_default(),
            Some(blended) => engine.blended_commit_raw(blended),
            None => String::new(),
        },
    };
    let len = committed.len();
    if len > 0 {
        pending_commit.push_str(&committed);
        choices.clear();
        *choices_stale = true;
    }
    len
}

/// Commits the raw typed text (`Enter` in 混, `Shift` + `Enter` in SmartCantonese). Returns the
/// appended byte count.
#[no_mangle]
pub extern "C" fn kk_commit_raw() -> usize {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        blended,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return 0;
    };
    let committed = match (composer.as_mut(), blended.as_mut()) {
        (Some(composer), _) => engine.commit_raw(composer),
        (_, Some(blended)) => engine.blended_commit_raw(blended),
        _ => String::new(),
    };
    let len = committed.len();
    if len > 0 {
        pending_commit.push_str(&committed);
        choices.clear();
        *choices_stale = true;
    }
    len
}

fn copy_out(text: &str, ptr: *mut u8, cap: usize) -> usize {
    let bytes = text.as_bytes();
    if ptr.is_null() || cap < bytes.len() {
        return bytes.len();
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    }
    bytes.len()
}

/// The blended composer's typed keys, or the SmartCantonese raw romanisation.
fn raw_text(state: &State) -> String {
    if let Some(composer) = state.composer.as_ref() {
        composer.raw_ascii_text()
    } else if let Some(blended) = state.blended.as_ref() {
        blended.keys().to_string()
    } else {
        String::new()
    }
}

#[no_mangle]
pub extern "C" fn kk_text_len() -> usize {
    if let Some(composer) = STATE.lock().unwrap().composer.as_ref() {
        composer.full_text().len()
    } else {
        0
    }
}

#[no_mangle]
pub extern "C" fn kk_text(ptr: *mut u8, cap: usize) -> usize {
    let text = STATE
        .lock()
        .unwrap()
        .composer
        .as_ref()
        .map(|composer| composer.full_text())
        .unwrap_or_default();
    copy_out(&text, ptr, cap)
}

#[no_mangle]
pub extern "C" fn kk_preedit_len() -> usize {
    let state = STATE.lock().unwrap();
    if let Some(composer) = state.composer.as_ref() {
        composer.formatted_preedit().len()
    } else {
        raw_text(&state).len()
    }
}

#[no_mangle]
pub extern "C" fn kk_preedit(ptr: *mut u8, cap: usize) -> usize {
    let state = STATE.lock().unwrap();
    let text = if let Some(composer) = state.composer.as_ref() {
        composer.formatted_preedit()
    } else {
        raw_text(&state)
    };
    copy_out(&text, ptr, cap)
}

/// The raw keys the user has typed, so the host can mirror them in the composition field.
#[no_mangle]
pub extern "C" fn kk_raw_len() -> usize {
    raw_text(&STATE.lock().unwrap()).len()
}

#[no_mangle]
pub extern "C" fn kk_raw(ptr: *mut u8, cap: usize) -> usize {
    let text = raw_text(&STATE.lock().unwrap());
    copy_out(&text, ptr, cap)
}

#[no_mangle]
pub extern "C" fn kk_incomplete() -> i32 {
    let state = STATE.lock().unwrap();
    state
        .composer
        .as_ref()
        .map(|composer| if composer.has_incomplete_tail() { 1 } else { 0 })
        .unwrap_or(0)
}

/// Number of bytes needed for [`kk_candidates`]; candidates are joined with `\n`.
#[no_mangle]
pub extern "C" fn kk_candidates_len() -> usize {
    let mut state = STATE.lock().unwrap();
    ensure_choices(&mut state);
    let joined = state
        .choices
        .iter()
        .map(choice_text)
        .collect::<Vec<_>>()
        .join("\n");
    joined.len()
}

#[no_mangle]
pub extern "C" fn kk_candidates(ptr: *mut u8, cap: usize) -> usize {
    let mut state = STATE.lock().unwrap();
    ensure_choices(&mut state);
    let joined = state
        .choices
        .iter()
        .map(choice_text)
        .collect::<Vec<_>>()
        .join("\n");
    copy_out(&joined, ptr, cap)
}

/// Candidate annotations, joined with `\n`. Empty entries are kept so the host can zip them with
/// [`kk_candidates`]. A Cantonese candidate carries its Jyutping only while
/// [`kk_set_pronunciation`] is on.
#[no_mangle]
pub extern "C" fn kk_candidate_annotations_len() -> usize {
    let mut state = STATE.lock().unwrap();
    let joined = annotations(&mut state).join("\n");
    joined.len()
}

#[no_mangle]
pub extern "C" fn kk_candidate_annotations(ptr: *mut u8, cap: usize) -> usize {
    let mut state = STATE.lock().unwrap();
    let joined = annotations(&mut state).join("\n");
    copy_out(&joined, ptr, cap)
}

fn annotation(state: &State, choice: &Choice) -> String {
    match choice {
        Choice::Cantonese(cantonese) if state.pronunciation => {
            let Some(engine) = state.engine.as_ref() else {
                return String::new();
            };
            engine.candidate_jyutping(cantonese)
        }
        Choice::Cantonese(_) => String::new(),
        // 混 mode labels a Cantonese candidate with its typed code (`nei · 粵`). With the
        // pronunciation on, the reading replaces the code and the source label stays.
        Choice::Direct { text, annotation } if state.pronunciation && annotation.ends_with('粵') => {
            let Some(engine) = state.engine.as_ref() else {
                return annotation.clone();
            };
            let jyutping = engine.text_jyutping(text);
            match (jyutping.is_empty(), annotation.split_once(" · ")) {
                (false, Some((_, source))) => format!("{jyutping} · {source}"),
                _ => annotation.clone(),
            }
        }
        Choice::Direct { annotation, .. } => annotation.clone(),
    }
}

fn annotations(state: &mut State) -> Vec<String> {
    ensure_choices(state);
    state.choices.iter().map(|choice| annotation(state, choice)).collect()
}

/// Number of bytes of pending commit text.
#[no_mangle]
pub extern "C" fn kk_commit_len() -> usize {
    STATE.lock().unwrap().pending_commit.len()
}

#[no_mangle]
pub extern "C" fn kk_commit(ptr: *mut u8, cap: usize) -> usize {
    let state = STATE.lock().unwrap();
    copy_out(&state.pending_commit, ptr, cap)
}

#[no_mangle]
pub extern "C" fn kk_commit_clear() {
    STATE.lock().unwrap().pending_commit.clear();
}

/// Formats the readings of the text the host just committed, in the scheme id's spelling, and
/// stores the hint for [`kk_reading_hint_len`] / [`kk_reading_hint_copy`]. `text` is UTF-8.
/// Returns 0 on success, negative when no engine is loaded.
#[no_mangle]
pub extern "C" fn kk_reading_hint(ptr: *const u8, len: usize, scheme: u32) -> i32 {
    let mut state = STATE.lock().unwrap();
    if ptr.is_null() || len == 0 {
        state.reading_hint.clear();
        return 0;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    let Ok(text) = std::str::from_utf8(bytes) else {
        state.reading_hint.clear();
        return 0;
    };
    let hint = {
        let Some(engine) = state.engine.as_ref() else {
            return ERR_NO_ENGINE;
        };
        engine.reading_hint(text, scheme_from_id(scheme))
    };
    state.reading_hint = hint;
    0
}

/// Byte length of the last [`kk_reading_hint`] result.
#[no_mangle]
pub extern "C" fn kk_reading_hint_len() -> usize {
    STATE.lock().unwrap().reading_hint.len()
}

#[no_mangle]
pub extern "C" fn kk_reading_hint_copy(ptr: *mut u8, cap: usize) -> usize {
    let state = STATE.lock().unwrap();
    copy_out(&state.reading_hint, ptr, cap)
}

/// JSON metadata: lexicon counts plus the live mode, English switch and Cangjie availability.
fn info_json(state: &State) -> String {
    let Some(engine) = state.engine.as_ref() else {
        return String::new();
    };
    format!(
        "{{\"version\":\"{}\",\"unigram_count\":{},\"bigram_count\":{},\"mode\":\"{}\",\"english\":{},\"cangjie\":{}}}",
        crate::api::json_escape(engine.version()),
        engine.unigram_count(),
        engine.bigram_count(),
        if state.mode == Mode::Blended { "blended" } else { "smart" },
        state.english,
        engine.has_cangjie_tables()
    )
}

#[no_mangle]
pub extern "C" fn kk_info_len() -> usize {
    let state = STATE.lock().unwrap();
    info_json(&state).len()
}

#[no_mangle]
pub extern "C" fn kk_info(ptr: *mut u8, cap: usize) -> usize {
    let state = STATE.lock().unwrap();
    let text = info_json(&state);
    copy_out(&text, ptr, cap)
}

/// Copies the last error message. Returns its total byte length.
#[no_mangle]
pub extern "C" fn kk_error(ptr: *mut u8, cap: usize) -> usize {
    let state = STATE.lock().unwrap();
    copy_out(&state.last_error, ptr, cap)
}

#[no_mangle]
pub extern "C" fn kk_error_len() -> usize {
    STATE.lock().unwrap().last_error.len()
}
