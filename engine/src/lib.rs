//! KeyKeyWeb Phase 2: the SmartCantonese (智慧粵語) engine for the browser.
//!
//! The decoding modules (`cantonese`, `viterbi`, `klm`, `mandarin`, `cin`, `tc2sc`) are the
//! **unmodified** upstream files from `keithligh/KeyKeyWin` @ 396e756, pulled in by `#[path]`. Only
//! the two Windows-bound seams are replaced, plus the new driver and the wasm ABI:
//!
//! * [`win_ffi`] — a substitute for the `winsqlite3` + Win32 memory-mapping layer. The web build
//!   never touches it: the lexicon is handed in as an owned byte buffer
//!   (`LexiconStore::from_owned_bytes`), which upstream already supports for its SQLite fallback.
//! * [`user_db`] — the SQLite-backed persistent user store is replaced by a session-only,
//!   in-memory cache. Nothing is written to disk, so a shared computer keeps no trace.
//! * [`brotli`] — the lexicon is shipped Brotli-compressed and unpacked in memory.
//! * [`api`] — the desktop-equivalent session driver.
//! * [`wasm`] — the `wasm32-unknown-unknown` C ABI.

pub mod win_ffi;

pub mod user_db;

#[path = "../upstream/klm.rs"]
pub mod klm;

#[path = "../upstream/cin.rs"]
pub mod cin;

#[path = "../upstream/tc2sc.rs"]
pub mod tc2sc;

#[path = "../upstream/mandarin.rs"]
pub mod mandarin;

#[path = "../upstream/cantonese.rs"]
pub mod cantonese;

#[path = "../upstream/viterbi.rs"]
pub mod viterbi;

pub mod brotli;

pub mod api;

pub mod wasm;
