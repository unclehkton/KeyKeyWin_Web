# Vendored upstream sources (MIT)

These files are **byte-identical copies** of `EngineRust/src/*.rs` from
[`keithligh/KeyKeyWin`](https://github.com/keithligh/KeyKeyWin) (MIT License, © Keith Li).

The Cantonese decoder files come from commit `d3585e40360c02638fc542a67825baf3d4467f0b` (release
`v1.0.38`, published 2026-12-26). `viterbi.rs` and `mandarin.rs` are byte-identical copies from
commit `173027760a8b74ce9faa15d76505c5f7abc90266` (release `v1.0.25`).

Upstream changed both files after v1.0.25, but only for paths this build does not ship: the
Shift-toggle raw-ASCII rescue (`raw_ascii`, `shift_toggle_raw_text`, `raw_keys`) and Hanyu Pinyin
key-prefix recognition in `mandarin::is_single_syllable_key`. Syncing `mandarin.rs` would also
require the new `pinyin.rs` module and the `@P:` / `@PT:` / `@PR:` tables, which are excluded from
the web lexicon. The web build calls only the Cantonese path; `viterbi.rs` uses
`mandarin::is_single_syllable_key` for Cantonese qstrings, where v1.0.25 and v1.0.38 behave the
same. It does not enable the Smart Mandarin, Bopomofo or Hanyu Pinyin engines. The v1.0.25 pin is
therefore deliberate.

`hkscs.rs` is new in v1.0.38. It adds a pure-Rust BIG5-HKSCS filter used by the 混（BlendedMixed）
Cangjie layer. Its supplement table composes the WHATWG Encoding Standard `index-big5.txt`
HKSCS-2016 mapping (CC0-1.0), HKSCS-2004, the Windows CP950 ETen extensions, and everyday Hong Kong
Cantonese characters. It stays a byte-identical upstream copy.

| file | upstream release | SHA-256 |
| --- | --- | --- |
| `cantonese.rs` | v1.0.38 | `66b8025e7d7ca0c5697fa4983725a7a3c06e9089e39dab2da982f8f7128dd3c4` |
| `klm.rs` | v1.0.38 | `18a28d908feaa6cb8c224052a13a1928174bf76eb873c0c3d58ba80e829b8538` |
| `cin.rs` | v1.0.38 | `8bc816d8fa01b40c5089308eeceba25f3652a53e0d46a017eca6e889de647c18` |
| `tc2sc.rs` | v1.0.38 | `88670396cf58fd4b24a27231f9ff06d273da8d6b807aa2eec8b6893987741ac8` |
| `hkscs.rs` | v1.0.38 | `2c4fced65a7ad133f3bd359b3e929777cede302b968de650dc692e94d51c8d49` |
| `viterbi.rs` | v1.0.25 | `26552dab5fce4ccc8e3c5718762f280450e175ae473a301c99ac42563fa2ba89` |
| `mandarin.rs` | v1.0.25 | `dc6a952971ff716d6b6725f892af475e2e0e7e25d789340c34ab07aeb28b4c18` |

For reference, the upstream v1.0.38 files that this build does not vendor hash to
`1092f52039c75bfa0a376a5d1b57ab760422016ed2225d1cc813b7fe1f6abf96` (`viterbi.rs`),
`e1043578a6c45f5e21d92045bd804ad8f604e496c64585101bfdcc7ed11b4972` (`mandarin.rs`) and
`4a0f83751e61cee40a6bcb04fc281222ec95fc7c0d8e87f841e43fc623300824` (`pinyin.rs`). They differ
from the pinned files only in the raw-key/Shift-toggle and pinyin-prefix code described above.

`cin.rs` and `tc2sc.rs` are unchanged since v1.0.34. The files are included unchanged so the
browser build provably runs the upstream Cantonese decoder, not a rewrite. `src/lib.rs` pulls them
in with `#[path = "../upstream/*.rs"]`. The only substitutions are the Windows-bound seams, plus
the driver, the 混 driver, the Brotli seam and the wasm ABI, all under `src/`:

* `src/win_ffi.rs` replaces the `winsqlite3.dll` + Win32 memory-mapping layer with stubs.
* `src/user_db.rs` replaces the SQLite learning store with a page-lifetime in-memory cache.
* `src/brotli.rs`, `src/api.rs`, `src/blended.rs`, `src/wasm.rs`, `src/bin/*` are new.
* `src/blended.rs` drives the unmodified upstream `BlendedMixed` rules for the web page.

`LICENSE.txt` is the upstream MIT licence.

The lexicon used to build the web dictionary (`KeyKeyLexicon.klm`, 47,537,328 bytes, SHA-256
`bfa68b2fd5392af780c60e82c3dddc71a4b6a5f06a6d4d1090cedfc663e8d318`) is a build artifact and is
**not** committed. Release v1.0.38 recooks it with `@E:` English entries as well as the Hanyu
Pinyin tables (`@P:` / `@PT:` / `@PR:`). The web extractor keeps the Cantonese namespaces,
Cantonese bigrams and `@E:`, and drops the pinyin tables. The Cangjie tables are not taken from
this file: `scripts/build-lexicon.mjs` extracts the upstream `Generic-cj-cin` and
`Generic-cj5-hk-cin` system `.cin` tables into a separate `blended-cangjie.lex` sidecar that the
page fetches only when 混 is chosen. See `../../README.md` for the build steps and
`../../public/attribution.html` for the user-facing licensing notes.
