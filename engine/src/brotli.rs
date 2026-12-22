//! Thin wrapper over the `brotli-decompressor` crate (BSD-3-Clause / MIT, pure Rust).
//!
//! The web lexicon is shipped as a single Brotli-compressed file and unpacked **inside** the wasm
//! module. This keeps the download at the smallest measured size and keeps the site independent of
//! any server-side `Content-Encoding` behaviour.

/// Decompresses a whole Brotli stream. The buffer grows to the full document size.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(input);
    brotli_decompressor::BrotliDecompress(&mut cursor, &mut out)
        .map_err(|err| format!("brotli decompress failed: {err}"))?;
    Ok(out)
}
