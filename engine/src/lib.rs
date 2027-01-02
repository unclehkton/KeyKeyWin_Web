//! KeyKeyWeb Phase 2: the SmartCantonese (智慧粵語) engine for the browser.
//!
//! The decoding modules (`cantonese`, `viterbi`, `klm`, `mandarin`, `cin`, `tc2sc`, `hkscs`) are the
//! **unmodified** upstream files from `keithligh/KeyKeyWin`, pulled in by `#[path]`. `cantonese`,
//! `klm`, `cin`, `tc2sc`, `hkscs` and `atomic_io` track release v1.2.1 (commit `ed8f796`); `viterbi`
//! and `mandarin` are pinned at release v1.0.25 (commit `1730277`). Upstream changed those two files
//! after v1.0.25 only for the Shift-toggle raw-ASCII rescue and Hanyu Pinyin key prefixes, paths
//! this build does not ship; syncing `mandarin` would also require the new `pinyin` module and the
//! `@P:` tables that the web lexicon excludes. Upstream has not changed either file since v1.1.3.
//! `atomic_io` is upstream's build-time writer, vendored unchanged so the `klm` copy compiles; the
//! wasm build never calls it. Only the
//! Windows-bound seams are replaced, plus the new driver, the 混 driver, the Brotli seam and the
//! wasm ABI:
//!
//! * [`win_ffi`] — a substitute for the `winsqlite3` + Win32 memory-mapping layer. The web build
//!   never touches it: the lexicon is handed in as an owned byte buffer
//!   (`LexiconStore::from_owned_bytes`), which upstream already supports for its SQLite fallback.
//! * [`user_db`] — the SQLite-backed persistent user store is replaced by a session-only,
//!   in-memory cache. Nothing is written to disk, so a shared computer keeps no trace.
//! * [`brotli`] — the lexicon is shipped Brotli-compressed and unpacked in memory.
//! * [`api`] — the desktop-equivalent session driver.
//! * [`blended`] — the 混 (BlendedMixed) driver: Cangjie, Cantonese and English in one composer.
//! * [`wasm`] — the `wasm32-unknown-unknown` C ABI.

pub mod win_ffi;

pub mod user_db;

#[path = "../upstream/atomic_io.rs"]
pub mod atomic_io;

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

#[path = "../upstream/hkscs.rs"]
pub mod hkscs;

pub mod brotli;

pub mod api;

pub mod blended;

pub mod wasm;
