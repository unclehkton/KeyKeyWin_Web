//! Single Source of Truth (SSOT) for atomic file persistence across `EngineRust`.
//!
//! Every durable file written by KeyKeyWin's Rust engine (`*.plist`, `KeyKeyLexicon.klm`,
//! exported phrase backups, etc.) routes through [`write_bytes_atomic_ext`]:
//! 1. Validates non-empty payload when `require_non_empty` is `true`.
//! 2. Creates parent directories if needed and writes to an extension-preserving sibling temp
//!    path in the same directory (inheriting parent NTFS DACLs, including AppContainer RX).
//! 3. Flushes and closes the temp handle before retry-bounded atomic replacement.
//! 4. Cleans up the sibling temp path automatically via RAII [`Drop`] on any error or unwind.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempFileCleanupGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileCleanupGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn build_extension_preserving_sibling_temp(target_path: &Path) -> PathBuf {
    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let parent = target_path.parent().unwrap_or_else(|| Path::new(""));
    let file_name = target_path.file_name();
    let stem = target_path.file_stem();
    let ext = target_path.extension();

    let mut tmp_name = OsString::new();
    match (stem, ext) {
        (Some(s), Some(e)) => {
            tmp_name.push(s);
            tmp_name.push(format!(".tmp.{pid}.{seq}."));
            tmp_name.push(e);
        }
        _ => {
            if let Some(name) = file_name {
                tmp_name.push(name);
            } else {
                tmp_name.push("keykey");
            }
            tmp_name.push(format!(".{pid}.{seq}.tmp"));
        }
    }

    if parent.as_os_str().is_empty() {
        PathBuf::from(tmp_name)
    } else {
        parent.join(tmp_name)
    }
}

/// Atomically persists `bytes` to `target_path` using an extension-preserving sibling temp file,
/// optional non-empty guard, `sync_data`, retry-bounded atomic replace, and RAII temp cleanup.
pub fn write_bytes_atomic_ext(
    target_path: &Path,
    bytes: &[u8],
    require_non_empty: bool,
) -> Result<(), String> {
    write_bytes_atomic_with_retry(target_path, bytes, require_non_empty, 12, 10)
}

/// Same as [`write_bytes_atomic_ext`] with explicit retry count and delay (milliseconds).
pub fn write_bytes_atomic_with_retry(
    target_path: &Path,
    bytes: &[u8],
    require_non_empty: bool,
    retries: u32,
    delay_ms: u32,
) -> Result<(), String> {
    if target_path.as_os_str().is_empty() || target_path.is_dir() {
        return Err("invalid atomic write target path".to_string());
    }
    if require_non_empty && bytes.is_empty() {
        return Err("refusing to atomically persist empty payload".to_string());
    }
    if let Some(parent) = target_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("create parent dir failed: {e}"))?;
        }
    }

    let tmp_path = build_extension_preserving_sibling_temp(target_path);
    let mut guard = TempFileCleanupGuard::new(tmp_path.clone());

    {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)
            .map_err(|e| format!("create atomic temp file failed: {e}"))?;
        f.write_all(bytes)
            .map_err(|e| format!("write atomic temp file failed: {e}"))?;
        f.flush()
            .map_err(|e| format!("flush atomic temp file failed: {e}"))?;
        f.sync_data()
            .map_err(|e| format!("sync atomic temp file failed: {e}"))?;
    }

    #[cfg(windows)]
    {
        crate::win_ffi::move_file_replace_with_retry(&tmp_path, target_path, retries, delay_ms)
            .map_err(|err| format!("atomic replace failed (Win32 {err})"))?;
    }
    #[cfg(not(windows))]
    {
        let _ = (retries, delay_ms);
        fs::rename(&tmp_path, target_path)
            .map_err(|e| format!("atomic rename failed: {e}"))?;
        let sync_dir = target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let dir_file = fs::File::open(sync_dir)
            .map_err(|e| format!("open parent dir for sync failed: {e}"))?;
        dir_file
            .sync_all()
            .map_err(|e| format!("sync parent dir failed: {e}"))?;
    }

    guard.disarm();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_v111_atomic_io_roundtrip_extension_and_cleanup() {
        let dir = std::env::temp_dir().join(format!("kk_atomic_io_v111_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("sample.txt");

        let tmp_preview = build_extension_preserving_sibling_temp(&target);
        assert_eq!(tmp_preview.parent(), Some(dir.as_path()));
        assert_eq!(
            tmp_preview.extension().and_then(|e| e.to_str()),
            Some("txt"),
            "sibling temp path must preserve target extension"
        );

        assert!(
            write_bytes_atomic_ext(&target, b"", true).is_err(),
            "require_non_empty=true must reject empty payload"
        );
        assert!(!target.exists());

        write_bytes_atomic_ext(&target, b"first-version", true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first-version");

        write_bytes_atomic_ext(&target, b"second-version", true).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second-version");

        // Zero leftover sibling temp files in parent dir.
        let leftover: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "sample.txt")
            .collect();
        assert!(leftover.is_empty(), "leftover temp files found: {leftover:?}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_v111_no_direct_fs_write_in_production_rust_sources() {
        let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for rel in ["plist.rs", "user_db.rs", "klm.rs", "atomic_io.rs"] {
            let full = src_dir.join(rel);
            let text = fs::read_to_string(&full)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
            let prod_slice = text.split("#[cfg(test)]").next().unwrap_or(&text);
            let mut bad_lines = Vec::new();
            for (idx, line) in prod_slice.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("//") {
                    continue;
                }
                if trimmed.contains("fs::write(") {
                    bad_lines.push(format!("{rel}:{}: {trimmed}", idx + 1));
                }
            }
            assert!(
                bad_lines.is_empty(),
                "Non-atomic production fs::write found (must use atomic_io::write_bytes_atomic_ext): {bad_lines:?}"
            );
        }
    }
}
