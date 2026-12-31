# Vendored upstream sources (MIT)

These files are **byte-identical copies** of `EngineRust/src/*.rs` from
[`keithligh/KeyKeyWin`](https://github.com/keithligh/KeyKeyWin) (MIT License, © Keith Li).

The Cantonese decoder files come from commit `d83420cecfd311a9c37d25d1de03665013eae2b3` (release
`v1.1.3`, published 2026-12-30). The Rust sources in that release are identical to the engine
change in commit `2e30c18`; the release tag adds only CI, security and documentation files.
`viterbi.rs` and `mandarin.rs` are byte-identical copies from commit
`173027760a8b74ce9faa15d76505c5f7abc90266` (release `v1.0.25`).

Upstream changed both files after v1.0.25, but only for paths this build does not ship: the
Shift-toggle raw-ASCII rescue (`raw_ascii`, `shift_toggle_raw_text`, `raw_keys`) and Hanyu Pinyin
key-prefix recognition in `mandarin::is_single_syllable_key`. Syncing `mandarin.rs` would also
require the new `pinyin.rs` module and the `@P:` / `@PT:` / `@PR:` tables, which are excluded from
the web lexicon. The web build calls only the Cantonese path; `viterbi.rs` uses
`mandarin::is_single_syllable_key` for Cantonese qstrings, where v1.0.25 and v1.1.3 behave the
same. It does not enable the Smart Mandarin, Bopomofo or Hanyu Pinyin engines. The v1.0.25 pin is
therefore deliberate.

Among the vendored files, v1.1.3 changes only `klm.rs`: the version fallback string moves to
`1.1.3-win11`, and `write_klm_file` routes through the new upstream `atomic_io` module. The web
lexicon's own version string is still `1.0.38-win11-2026-keykeyweb` because the released lexicon
data was not recooked. The files are included unchanged so the browser build provably runs the
upstream Cantonese decoder and formatter, not a rewrite.

`atomic_io.rs` is new in v1.1.1 and unchanged in v1.1.3. It is the upstream build-time writer for
`*.plist`, `KeyKeyLexicon.klm` and exported backups. The wasm build compiles it only because the
vendored `klm.rs` names it; `weblex` and the page never call `write_klm_file`, and the page never
writes any file. Its Windows-only branch calls `win_ffi`, which is replaced by the web seam below.

The v1.1.1 and v1.1.3 **behavioural** fixes live in upstream `engine.rs`, which this build does not
vendor (the Windows-bound session driver). They are ported into the web drivers:

* `src/blended.rs` — 混 post-exact 3–4-key Cangjie prefix tail and the adjacent-commit bigram
  context (cleared on a punctuation or Esc passthrough).
* `public/core.js` — table-mode dead-key rejection. The table query already spans a zero-exact gap
  and returns the completions on either side; the new guard only refuses a letter that no entry
  (and, with 英譯 on, no English spelling) continues.
* `src/api.rs` — canonical per-character readings for the post-commit pinyin hint.

| file | upstream release | SHA-256 |
| --- | --- | --- |
| `cantonese.rs` | v1.1.3 | `66b8025e7d7ca0c5697fa4983725a7a3c06e9089e39dab2da982f8f7128dd3c4` |
| `klm.rs` | v1.1.3 | `970ca56b0f40cdebb30c824ead3e582d6e03b205f30f88ad0eb93e07bb04d054` |
| `cin.rs` | v1.1.3 | `8bc816d8fa01b40c5089308eeceba25f3652a53e0d46a017eca6e889de647c18` |
| `tc2sc.rs` | v1.1.3 | `88670396cf58fd4b24a27231f9ff06d273da8d6b807aa2eec8b6893987741ac8` |
| `hkscs.rs` | v1.1.3 | `2c4fced65a7ad133f3bd359b3e929777cede302b968de650dc692e94d51c8d49` |
| `atomic_io.rs` | v1.1.3 | `f2863d72f3de46fc431d934717f1d757fb14e05c7b3ff2285b504b8b48b451d3` |
| `viterbi.rs` | v1.0.25 | `26552dab5fce4ccc8e3c5718762f280450e175ae473a301c99ac42563fa2ba89` |
| `mandarin.rs` | v1.0.25 | `dc6a952971ff716d6b6725f892af475e2e0e7e25d789340c34ab07aeb28b4c18` |

For reference, the upstream v1.1.3 files that this build does not vendor hash to
`1092f52039c75bfa0a376a5d1b57ab760422016ed2225d1cc813b7fe1f6abf96` (`viterbi.rs`),
`e1043578a6c45f5e21d92045bd804ad8f604e496c64585101bfdcc7ed11b4972` (`mandarin.rs`) and
`4a0f83751e61cee40a6bcb04fc281222ec95fc7c0d8e87f841e43fc623300824` (`pinyin.rs`). They differ
from the pinned files only in the raw-key/Shift-toggle and pinyin-prefix code described above.

`src/lib.rs` pulls the vendored files in with `#[path = "../upstream/*.rs"]`. The only
substitutions are the Windows-bound seams, plus the driver, the 混 driver, the reading hint, the
Brotli seam and the wasm ABI, all under `src/`:

* `src/win_ffi.rs` replaces the `winsqlite3.dll` + Win32 memory-mapping layer with stubs.
* `src/user_db.rs` replaces the SQLite learning store with a page-lifetime in-memory cache.
* `src/brotli.rs`, `src/api.rs`, `src/blended.rs`, `src/wasm.rs`, `src/bin/*` are new.
* `src/blended.rs` drives the unmodified upstream `BlendedMixed` candidate rules for the web page.
* `src/api.rs` formats the committed text's `@CR:` readings in the live scheme for the pinyin hint.

`LICENSE.txt` is the upstream MIT licence.

Two vendored files carry data with a source of their own. `hkscs.rs` embeds codepoint tables built from the WHATWG Encoding Standard `index-big5.txt` (CC0-1.0, SHA-256 `08e24270c8e95d998c994c03f907e972480dc01f58743e078654cc466203c8ff`), merged with HKSCS-2004, the Windows CP950 ETen extensions and everyday Hong Kong Cantonese characters; its file header records the source and the digest. `tc2sc.rs` holds only a short hand-written fallback map: the OpenCC dictionaries are read from the lexicon at build time, and the `tc2sc_entries` section is empty in both shipped lexicons. The licence notes for both are on `../../public/attribution.html`.

The lexicon used to build the web dictionary (`KeyKeyLexicon.klm`, 47,537,328 bytes, SHA-256
`bfa68b2fd5392af780c60e82c3dddc71a4b6a5f06a6d4d1090cedfc663e8d318`) is a build artifact and is
**not** committed. It is still the v1.0.38 artifact: v1.1.1 and v1.1.3 change engine behaviour, not
the lexicon data, so the web build was not recooked. Release v1.0.38 recooks it with `@E:` English
entries as well as the Hanyu Pinyin tables (`@P:` / `@PT:` / `@PR:`). The web extractor keeps the
Cantonese namespaces, Cantonese bigrams and `@E:`, and drops the pinyin tables. The Cangjie tables
are not taken from this file: `scripts/build-lexicon.mjs` extracts the upstream `Generic-cj-cin`
and `Generic-cj5-hk-cin` system `.cin` tables into a separate `blended-cangjie.lex` sidecar that the
page fetches only when 混 is chosen. See `../../README.md` for the build steps and
`../../public/attribution.html` for the user-facing licensing notes.
