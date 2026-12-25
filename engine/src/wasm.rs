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
use crate::cantonese::{CantoneseCandidateChoice, CantoneseScheme, SmartCantoneseComposer};

struct State {
    engine: Option<Engine>,
    composer: Option<SmartCantoneseComposer>,
    /// Candidate list matching the last `kk_candidates` read; `kk_select` indexes into it.
    choices: Vec<CantoneseCandidateChoice>,
    /// Set whenever the composition moves, so the list is rebuilt on the next read.
    choices_stale: bool,
    /// Experimental `@CI:` initial abbreviations; off by default, like the desktop session.
    abbreviations: bool,
    /// Text to insert into the host document (buffer overflow, or an auto-commit).
    pending_commit: String,
    last_error: String,
}

static STATE: Mutex<State> = Mutex::new(State {
    engine: None,
    composer: None,
    choices: Vec::new(),
    choices_stale: true,
    abbreviations: false,
    pending_commit: String::new(),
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
            state.choices.clear();
            state.choices_stale = true;
            state.abbreviations = false;
            state.pending_commit.clear();
            state.last_error.clear();
            0
        }
        Err(err) => {
            STATE.lock().unwrap().last_error = err;
            ERR_NO_ENGINE
        }
    }
}

/// Starts a fresh composer with the desktop configuration for the given scheme, plus the current
/// initial-abbreviation switch. Clears the pending commit text.
#[no_mangle]
pub extern "C" fn kk_reset(scheme: u32) -> i32 {
    let fresh = {
        let state = STATE.lock().unwrap();
        state
            .engine
            .as_ref()
            .map(|e| e.composer(scheme_from_id(scheme), state.abbreviations))
    };
    match fresh {
        Some(composer) => {
            let mut state = STATE.lock().unwrap();
            state.composer = Some(composer);
            state.choices.clear();
            state.choices_stale = true;
            state.pending_commit.clear();
            0
        }
        None => ERR_NO_ENGINE,
    }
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
        choices,
        choices_stale,
        ..
    } = &mut *state;
    let Some(engine) = engine.as_ref() else {
        return ERR_NO_ENGINE;
    };
    if let Some(composer) = composer.as_mut() {
        engine.set_abbreviations(composer, enable);
        choices.clear();
        *choices_stale = true;
    }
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
            state.choices.clear();
            state.choices_stale = true;
            state.abbreviations = false;
            state.pending_commit.clear();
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
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    if let Some(composer) = composer.as_mut() {
        composer.clear();
    }
    choices.clear();
    *choices_stale = true;
    pending_commit.clear();
    0
}

/// Forgets the whole page session: the composition, the cached candidates, the pending commit
/// text and every learned choice the engine's in-memory cache holds. Unlike [`kk_clear`], which
/// only drops the composition so the user's session learning survives a mode switch, this is for
/// a host that is leaving the page and keeps the module alive.
#[no_mangle]
pub extern "C" fn kk_forget() -> i32 {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    if let Some(engine) = engine.as_mut() {
        engine.forget_learning();
    }
    if let Some(composer) = composer.as_mut() {
        composer.clear();
    }
    choices.clear();
    *choices_stale = true;
    pending_commit.clear();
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
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    match (engine.as_ref(), composer.as_mut()) {
        (Some(engine), Some(composer)) => {
            let overflow = engine.feed(composer, ch);
            if !overflow.is_empty() {
                pending_commit.push_str(&overflow);
            }
            choices.clear();
            *choices_stale = true;
            1
        }
        (None, _) => ERR_NO_ENGINE,
        (_, None) => ERR_NO_COMPOSER,
    }
}

/// Deletes one character before the cursor. Returns 1 when something was deleted, 0 when there is
/// nothing to delete, negative on error.
#[no_mangle]
pub extern "C" fn kk_backspace() -> i32 {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        ..
    } = &mut *state;
    match (engine.as_ref(), composer.as_mut()) {
        (Some(engine), Some(composer)) => {
            let removed = engine.backspace(composer);
            choices.clear();
            *choices_stale = true;
            if removed {
                1
            } else {
                0
            }
        }
        (None, _) => ERR_NO_ENGINE,
        (_, None) => ERR_NO_COMPOSER,
    }
}

/// Reads the current candidate list, rebuilding it if the composition has moved.
fn ensure_choices(state: &mut State) {
    if !state.choices_stale {
        return;
    }
    let choices = match (state.engine.as_ref(), state.composer.as_ref()) {
        (Some(engine), Some(composer)) => engine.candidates(composer),
        _ => Vec::new(),
    };
    state.choices = choices;
    state.choices_stale = false;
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
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    let (Some(engine), Some(composer)) = (engine.as_mut(), composer.as_mut()) else {
        return ERR_NO_ENGINE;
    };
    match engine.select_candidate(composer, index) {
        Ok(text) => {
            if !text.is_empty() {
                pending_commit.push_str(&text);
            }
            choices.clear();
            *choices_stale = true;
            1
        }
        Err(()) => ERR_BAD_INDEX,
    }
}

/// Commits the composed sentence (`Space` / `Enter`), appending it to the pending commit text.
/// Returns the number of bytes appended (0 when there was no composition).
#[no_mangle]
pub extern "C" fn kk_commit_composed() -> usize {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    let committed = match (engine.as_ref(), composer.as_mut()) {
        (Some(engine), Some(composer)) => engine.commit_composed(composer),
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

/// Commits the raw typed romanisation (`Shift` + `Enter`). Returns the appended byte count.
#[no_mangle]
pub extern "C" fn kk_commit_raw() -> usize {
    let mut state = STATE.lock().unwrap();
    let State {
        engine,
        composer,
        choices,
        choices_stale,
        pending_commit,
        ..
    } = &mut *state;
    let committed = match (engine.as_ref(), composer.as_mut()) {
        (Some(engine), Some(composer)) => engine.commit_raw(composer),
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

fn with_composer<F: FnOnce(&Engine, &SmartCantoneseComposer) -> R, R>(fallback: R, f: F) -> R {
    let state = STATE.lock().unwrap();
    match (state.engine.as_ref(), state.composer.as_ref()) {
        (Some(engine), Some(composer)) => f(engine, composer),
        _ => fallback,
    }
}

#[no_mangle]
pub extern "C" fn kk_text_len() -> usize {
    with_composer(0, |_, c| c.full_text().len())
}

#[no_mangle]
pub extern "C" fn kk_text(ptr: *mut u8, cap: usize) -> usize {
    with_composer(0, |_, c| copy_out(&c.full_text(), ptr, cap))
}

#[no_mangle]
pub extern "C" fn kk_preedit_len() -> usize {
    with_composer(0, |_, c| c.formatted_preedit().len())
}

#[no_mangle]
pub extern "C" fn kk_preedit(ptr: *mut u8, cap: usize) -> usize {
    with_composer(0, |_, c| copy_out(&c.formatted_preedit(), ptr, cap))
}

/// The raw romanisation the user has typed, so the host can mirror it in the composition field.
#[no_mangle]
pub extern "C" fn kk_raw_len() -> usize {
    with_composer(0, |_, c| c.raw_ascii_text().len())
}

#[no_mangle]
pub extern "C" fn kk_raw(ptr: *mut u8, cap: usize) -> usize {
    with_composer(0, |_, c| copy_out(&c.raw_ascii_text(), ptr, cap))
}

#[no_mangle]
pub extern "C" fn kk_incomplete() -> i32 {
    with_composer(0, |_, c| if c.has_incomplete_tail() { 1 } else { 0 })
}

/// Number of bytes needed for [`kk_candidates`]; candidates are joined with `\n`.
#[no_mangle]
pub extern "C" fn kk_candidates_len() -> usize {
    let mut state = STATE.lock().unwrap();
    ensure_choices(&mut state);
    let joined = state
        .choices
        .iter()
        .map(|c| c.text.as_str())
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
        .map(|c| c.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    copy_out(&joined, ptr, cap)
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

/// JSON metadata: `{"version":..,"unigram_count":..,"bigram_count":..}`.
fn info_json(engine: &Engine) -> String {
    format!(
        "{{\"version\":\"{}\",\"unigram_count\":{},\"bigram_count\":{}}}",
        crate::api::json_escape(engine.version()),
        engine.unigram_count(),
        engine.bigram_count()
    )
}

#[no_mangle]
pub extern "C" fn kk_info_len() -> usize {
    let state = STATE.lock().unwrap();
    state.engine.as_ref().map(|e| info_json(e).len()).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn kk_info(ptr: *mut u8, cap: usize) -> usize {
    let state = STATE.lock().unwrap();
    match state.engine.as_ref() {
        Some(engine) => copy_out(&info_json(engine), ptr, cap),
        None => 0,
    }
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
