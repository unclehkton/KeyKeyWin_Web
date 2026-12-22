# Vendored upstream sources (MIT)

These files are **byte-identical copies** of `EngineRust/src/*.rs` from
[`keithligh/KeyKeyWin`](https://github.com/keithligh/KeyKeyWin) at commit
`396e75635e871be6e123c6919c6ee4f672fcd0eb` (release `v1.0.21`, MIT License, © Keith Li).

| file | SHA-256 |
| --- | --- |
| `cantonese.rs` | `8b32c70bdc8f54d677ac50c4fba940c31a0d2b921c1de21d01b9470306653730` |
| `viterbi.rs` | `26552dab5fce4ccc8e3c5718762f280450e175ae473a301c99ac42563fa2ba89` |
| `klm.rs` | `4731d1f1cd6dd6b663724d281a9357653a7910100b68dc5109fe0b81b65b98ff` |
| `mandarin.rs` | `dc6a952971ff716d6b6725f892af475e2e0e7e25d789340c34ab07aeb28b4c18` |
| `cin.rs` | `5c9587b3562a2023054dbf992120ecc8706945fe2e9dd98aec626f211e76fb70` |
| `tc2sc.rs` | `88670396cf58fd4b24a27231f9ff06d273da8d6b807aa2eec8b6893987741ac8` |

They are included unchanged so the browser build provably runs the upstream Cantonese decoder, not a
rewrite. `src/lib.rs` pulls them in with `#[path = "../upstream/*.rs"]`. The only substitutions are
the two Windows-bound seams, plus the driver, the Brotli seam and the wasm ABI, all under `src/`:

* `src/win_ffi.rs` replaces the `winsqlite3.dll` + Win32 memory-mapping layer with stubs.
* `src/user_db.rs` replaces the SQLite learning store with a page-lifetime in-memory cache.
* `src/brotli.rs`, `src/api.rs`, `src/wasm.rs`, `src/bin/*` are new.

`LICENSE.txt` is the upstream MIT licence.

The lexicon used to build the web dictionary (`KeyKeyLexicon.klm`, 37,679,824 bytes, SHA-256
`a73a89ab9f360eef4e748f206bf67bf8c127efda513444bb4d41c50859594f85`) is a build artifact and is
**not** committed. See `../../README.md` for the build steps and `../../public/attribution.html` for
the user-facing licensing notes.
