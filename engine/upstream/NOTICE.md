# Vendored upstream sources (MIT)

These files are **byte-identical copies** of `EngineRust/src/*.rs` from
[`keithligh/KeyKeyWin`](https://github.com/keithligh/KeyKeyWin) (MIT License, © Keith Li).

The Cantonese decoder files come from commit `03a52e702c970469fb8f66800edde9b62de610df` (release
`v1.0.34`). `viterbi.rs` and `mandarin.rs` are byte-identical copies from commit
`173027760a8b74ce9faa15d76505c5f7abc90266` (release `v1.0.25`).

Upstream changed both files in v1.0.34, but only for paths this build does not ship: the
Shift-toggle raw-ASCII rescue (`raw_ascii`, `shift_toggle_raw_text`, `raw_keys`) and Hanyu Pinyin
key-prefix recognition in `mandarin::is_single_syllable_key`. Syncing `mandarin.rs` would also
require the new `pinyin.rs` module and the `@P:` / `@PT:` / `@PR:` tables, which are excluded from
the web lexicon. The web build calls only the Cantonese path; `viterbi.rs` uses
`mandarin::is_single_syllable_key` for Cantonese qstrings, where v1.0.25 and v1.0.34 behave the
same. It does not enable the Smart Mandarin, Bopomofo or Hanyu Pinyin engines. The v1.0.25 pin is
therefore deliberate.

| file | upstream release | SHA-256 |
| --- | --- | --- |
| `cantonese.rs` | v1.0.34 | `519608722559da2321cd725c3e0326bb457985bf61efb06bac5eab8f6e832071` |
| `klm.rs` | v1.0.34 | `cb6004a576d067f8c249f687b1c3586e2d570b91e3a0215a034ae664125a82c7` |
| `cin.rs` | v1.0.34 | `8bc816d8fa01b40c5089308eeceba25f3652a53e0d46a017eca6e889de647c18` |
| `tc2sc.rs` | v1.0.34 | `88670396cf58fd4b24a27231f9ff06d273da8d6b807aa2eec8b6893987741ac8` |
| `viterbi.rs` | v1.0.25 | `26552dab5fce4ccc8e3c5718762f280450e175ae473a301c99ac42563fa2ba89` |
| `mandarin.rs` | v1.0.25 | `dc6a952971ff716d6b6725f892af475e2e0e7e25d789340c34ab07aeb28b4c18` |

For reference, the upstream v1.0.34 files that this build does not vendor hash to
`9602b0105b44cd9fcdc2201f0537ed887b4632530d6a5a3193c6c16e58757602` (`viterbi.rs`) and
`e1043578a6c45f5e21d92045bd804ad8f604e496c64585101bfdcc7ed11b4972` (`mandarin.rs`). They differ
from the pinned files only in the raw-key/Shift-toggle and pinyin-prefix code described above.

`cin.rs` and `tc2sc.rs` are unchanged between the two releases. The files are included unchanged so
the browser build provably runs the upstream Cantonese decoder, not a rewrite. `src/lib.rs` pulls
them in with `#[path = "../upstream/*.rs"]`. The only substitutions are the two Windows-bound seams,
plus the driver, the Brotli seam and the wasm ABI, all under `src/`:

* `src/win_ffi.rs` replaces the `winsqlite3.dll` + Win32 memory-mapping layer with stubs.
* `src/user_db.rs` replaces the SQLite learning store with a page-lifetime in-memory cache.
* `src/brotli.rs`, `src/api.rs`, `src/wasm.rs`, `src/bin/*` are new.

`LICENSE.txt` is the upstream MIT licence.

The lexicon used to build the web dictionary (`KeyKeyLexicon.klm`, 47,414,792 bytes, SHA-256
`b4212bce89c4ff8588870175554b82fba9c73136aeffdf6a9eeabd6772e4ca99`) is a build artifact and is
**not** committed. Release v1.0.34 adds Hanyu Pinyin tables (`@P:` / `@PT:` / `@PR:`); the web
extractor keeps only the Cantonese namespaces and Cantonese bigrams, so those tables are excluded.
See `../../README.md` for the build steps and `../../public/attribution.html` for the user-facing
licensing notes.
