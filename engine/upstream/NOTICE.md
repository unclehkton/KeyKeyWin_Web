# Vendored upstream sources (MIT)

These files are **byte-identical copies** of `EngineRust/src/*.rs` from
[`keithligh/KeyKeyWin`](https://github.com/keithligh/KeyKeyWin) at commit
`173027760a8b74ce9faa15d76505c5f7abc90266` (release `v1.0.25`, MIT License, © Keith Li).

| file | SHA-256 |
| --- | --- |
| `cantonese.rs` | `f0891b28f75003ca67e5778c430495c0f104ae2496d9392ecd289226e73f8b79` |
| `viterbi.rs` | `26552dab5fce4ccc8e3c5718762f280450e175ae473a301c99ac42563fa2ba89` |
| `klm.rs` | `e61132490b835db8037d4cc1bf3afc7736e4a1455d9f5528143d0eebb46eabe4` |
| `mandarin.rs` | `dc6a952971ff716d6b6725f892af475e2e0e7e25d789340c34ab07aeb28b4c18` |
| `cin.rs` | `8bc816d8fa01b40c5089308eeceba25f3652a53e0d46a017eca6e889de647c18` |
| `tc2sc.rs` | `88670396cf58fd4b24a27231f9ff06d273da8d6b807aa2eec8b6893987741ac8` |

They are included unchanged so the browser build provably runs the upstream Cantonese decoder, not a
rewrite. `src/lib.rs` pulls them in with `#[path = "../upstream/*.rs"]`. The only substitutions are
the two Windows-bound seams, plus the driver, the Brotli seam and the wasm ABI, all under `src/`:

* `src/win_ffi.rs` replaces the `winsqlite3.dll` + Win32 memory-mapping layer with stubs.
* `src/user_db.rs` replaces the SQLite learning store with a page-lifetime in-memory cache.
* `src/brotli.rs`, `src/api.rs`, `src/wasm.rs`, `src/bin/*` are new.

`LICENSE.txt` is the upstream MIT licence.

The lexicon used to build the web dictionary (`KeyKeyLexicon.klm`, 40,783,744 bytes, SHA-256
`18846f0536592aec882639c8b449fbf7a2f63c2277b14daa1dcef496c22160ae`) is a build artifact and is
**not** committed. See `../../README.md` for the build steps and `../../public/attribution.html` for
the user-facing licensing notes.
