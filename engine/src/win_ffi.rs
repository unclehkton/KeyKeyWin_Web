//! Web substitute for upstream `win_ffi` (Windows `winsqlite3.dll` + Win32 `CreateFileMappingW`).
//!
//! This module exists **only so the unmodified `klm.rs` / `cin.rs` compile off Windows and on
//! `wasm32-unknown-unknown`**. The web engine never calls any of it:
//!
//! * The lexicon is passed in as an owned byte slice and loaded with
//!   `LexiconStore::from_owned_bytes`, so the memory-mapped (`ReadOnlyMmap`) path is never taken.
//! * The `KeyKey.db` SQLite fallback is Windows-only, so `SqliteDb` is an unimplemented stub that
//!   returns an error if anyone tries to open it.
//! * `decode_cp950_strict` (Big5/CP950 `.cin` decode) is only reached through the SQLite fallback,
//!   which the web build never enters.
#![allow(dead_code)]

use std::path::Path;

/// Mirrors the upstream `StepResult` used by the SQLite statement wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepResult {
    Row,
    Done,
}

/// Unimplemented stand-in for the Windows SQLite handle. Never constructed on the web path.
pub struct SqliteDb {
    _private: (),
}

/// Unimplemented stand-in for a prepared statement. Never constructed on the web path.
pub struct SqliteStmt {
    _private: (),
}

impl SqliteDb {
    pub fn open_readonly(_path: &str) -> Result<Self, String> {
        Err("winsqlite3 is unavailable in the web build; load the lexicon from bytes".to_string())
    }

    pub fn has_table(&self, _name: &str) -> Result<bool, String> {
        Err("winsqlite3 is unavailable in the web build".to_string())
    }

    pub fn prepare(&self, _sql: &str) -> Result<SqliteStmt, String> {
        Err("winsqlite3 is unavailable in the web build".to_string())
    }
}

impl SqliteStmt {
    pub fn step(&mut self) -> Result<StepResult, String> {
        Err("winsqlite3 is unavailable in the web build".to_string())
    }

    pub fn col_text(&self, _index: usize) -> String {
        String::new()
    }

    pub fn col_i64(&self, _index: usize) -> i64 {
        0
    }

    pub fn col_f64(&self, _index: usize) -> f64 {
        0.0
    }
}

/// Unimplemented stand-in for the Win32 read-only memory map. Never constructed on the web path.
pub struct ReadOnlyMmap {
    _private: (),
}

impl ReadOnlyMmap {
    pub fn open(_path: &Path) -> Result<Self, String> {
        Err("memory-mapped lexicons are Windows-only; load the lexicon from bytes".to_string())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &[]
    }

    pub fn file_identity(&self) -> Option<(u32, u64, u64, u64, u64)> {
        None
    }
}

/// No Win32 file identity off Windows, so the shared-mmap cache is always bypassed.
pub fn klm_file_cache_identity(_path: &Path) -> Option<(u32, u64, u64, u64, u64)> {
    None
}

/// CP950 decoding belongs to the Windows SQLite fallback, which the web build never enters.
pub fn decode_cp950_strict(_bytes: &[u8]) -> Option<String> {
    None
}

/// Approximates upstream `is_cp950_encodable` for the HKSCS filter: ASCII, common Han and Big5's
/// Ext-A planes are treated as encodable. `hkscs.rs` adds the HKSCS supplement on top, and rare
/// Ext-B/C/D glyphs (the ones the BIG5-HKSCS candidate filter exists to hide) are rejected.
pub fn is_cp950_encodable(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    if ch.is_ascii() {
        return true;
    }
    let cp = ch as u32;
    (0x3400..=0x4DBF).contains(&cp)
        || (0x4E00..=0x9FFF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
}
