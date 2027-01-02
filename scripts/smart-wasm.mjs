#!/usr/bin/env node
// Node-side driver for the wasm SmartCantonese engine.
//
// It loads the shipped wasm module, hands it the Brotli-compressed lexicon through the module's own
// `kk_load_brotli` (the same path the browser worker uses), and drives the composer with the same
// desktop-default configuration as the native harness. `tests/smart-engine.test.mjs` uses it to
// check the shipped artifacts against the desktop reference, and `scripts/bench-smart.mjs` uses it
// for the Node-side latency numbers.
//
// Usage as a CLI:
//   node scripts/smart-wasm.mjs --wasm <f.wasm> --lexicon <f.lex> --queries <f.txt>
//        [--scheme newyale|yale|sidneylau|eduhk|jyutping] [--candidate-limit N] [--out <jsonl>]
//        [--timing]

import { readFileSync } from 'node:fs';

/** Scheme ids match `scheme_from_id` in engine/src/wasm.rs. */
export const SCHEMES = ['newyale', 'yale', 'sidneylau', 'eduhk', 'jyutping'];

export class SmartEngine {
  constructor(exports) {
    this.exports = exports;
    this.memory = exports.memory;
  }

  #view() {
    return new Uint8Array(this.memory.buffer);
  }

  #copyIn(data) {
    const e = this.exports;
    if (data.length === 0) return [0, 0];
    const ptr = e.kk_alloc(data.length);
    this.#view().set(data, ptr);
    return [ptr, data.length];
  }

  #readText(lenFn, copyFn) {
    const e = this.exports;
    const len = lenFn();
    if (len === 0) return '';
    const ptr = e.kk_alloc(len);
    const got = copyFn(ptr, len);
    const text = Buffer.from(this.#view().slice(ptr, ptr + got)).toString('utf8');
    e.kk_dealloc(ptr, len);
    return text;
  }

  error() {
    return this.#readText(this.exports.kk_error_len, this.exports.kk_error);
  }

  /** Loads a Brotli-compressed lexicon; the module decompresses it in its own memory. */
  loadBrotli(bytes) {
    const [ptr, len] = this.#copyIn(bytes);
    const rc = this.exports.kk_load_brotli(ptr, len);
    if (len > 0) this.exports.kk_dealloc(ptr, len);
    if (rc !== 0) throw new Error(`kk_load_brotli failed (${rc}): ${this.error()}`);
    return this.info();
  }

  info() {
    return JSON.parse(this.#readText(this.exports.kk_info_len, this.exports.kk_info));
  }

  /** Loads the lazily fetched Cangjie 3/5 sidecar into the already loaded engine. */
  loadCangjieBrotli(bytes) {
    const [ptr, len] = this.#copyIn(bytes);
    const rc = this.exports.kk_load_cin_brotli(ptr, len);
    if (len > 0) this.exports.kk_dealloc(ptr, len);
    if (rc !== 0) throw new Error(`kk_load_cin_brotli failed (${rc}): ${this.error()}`);
    return this.info();
  }

  /** 0 = SmartCantonese, 1 = 混 (BlendedMixed). */
  setMode(mode) {
    const rc = this.exports.kk_set_mode(mode === 'blended' ? 1 : 0);
    if (rc !== 0) throw new Error(`kk_set_mode failed (${rc})`);
  }

  /** Opt-in `@E:` English translation layer. */
  setEnglish(enable) {
    const rc = this.exports.kk_set_english(enable ? 1 : 0);
    if (rc !== 0) throw new Error(`kk_set_english failed (${rc})`);
  }

  reset(schemeId) {
    const rc = this.exports.kk_reset(schemeId);
    if (rc !== 0) throw new Error(`kk_reset failed (${rc})`);
  }

  /**
   * Switches the upstream `@CI:` initial abbreviations (`mgs`) on or off. The module starts with
   * every romanisation helper off, the v1.1.3 baseline the reference fixture was captured with.
   */
  setAbbreviations(enable) {
    const rc = this.exports.kk_set_abbreviations(enable ? 1 : 0);
    if (rc !== 0) throw new Error(`kk_set_abbreviations failed (${rc})`);
  }

  /** Switches the upstream mixed abbreviations (`dunglc`) on or off. */
  setMixedAbbreviations(enable) {
    const rc = this.exports.kk_set_mixed_abbreviations(enable ? 1 : 0);
    if (rc !== 0) throw new Error(`kk_set_mixed_abbreviations failed (${rc})`);
  }

  /** Switches lazy-sound tolerance on or off. */
  setFuzzy(enable) {
    const rc = this.exports.kk_set_fuzzy(enable ? 1 : 0);
    if (rc !== 0) throw new Error(`kk_set_fuzzy failed (${rc})`);
  }

  /** Switches the Jyutping annotation on Cantonese candidates on or off. */
  setPronunciation(enable) {
    const rc = this.exports.kk_set_pronunciation(enable ? 1 : 0);
    if (rc !== 0) throw new Error(`kk_set_pronunciation failed (${rc})`);
  }

  /** The upstream v1.2.1 defaults: lazy sounds, initial abbreviations and mixed abbreviations on. */
  setDefaults() {
    this.setAbbreviations(true);
    this.setMixedAbbreviations(true);
    this.setFuzzy(true);
  }

  clear() {
    this.exports.kk_clear();
  }

  /** Drops the composition and every learned choice, leaving the loaded lexicon in place. */
  forget() {
    this.exports.kk_forget();
  }

  key(cp) {
    return this.exports.kk_key(cp);
  }

  backspace() {
    return this.exports.kk_backspace();
  }

  select(index) {
    return this.exports.kk_select(index);
  }

  commitComposed() {
    return this.exports.kk_commit_composed();
  }

  commitRaw() {
    return this.exports.kk_commit_raw();
  }

  text() {
    return this.#readText(this.exports.kk_text_len, this.exports.kk_text);
  }

  preedit() {
    return this.#readText(this.exports.kk_preedit_len, this.exports.kk_preedit);
  }

  /** The raw romanisation currently held by the composer. */
  raw() {
    return this.#readText(this.exports.kk_raw_len, this.exports.kk_raw);
  }

  incomplete() {
    return this.exports.kk_incomplete() === 1;
  }

  candidates() {
    const joined = this.#readText(this.exports.kk_candidates_len, this.exports.kk_candidates);
    return joined.length === 0 ? [] : joined.split('\n');
  }

  annotations() {
    const joined = this.#readText(
      this.exports.kk_candidate_annotations_len,
      this.exports.kk_candidate_annotations,
    );
    return joined.length === 0 ? [] : joined.split('\n');
  }

  /** Reads and clears the pending commit text. */
  takeCommit() {
    const text = this.#readText(this.exports.kk_commit_len, this.exports.kk_commit);
    this.exports.kk_commit_clear();
    return text;
  }

  /** Formats committed text's `@CR:` readings in `schemeId` (a [`SCHEMES`] index). */
  readingHint(text, schemeId = SCHEMES.indexOf('newyale')) {
    const encoded = Buffer.from(text, 'utf8');
    const ptr = this.exports.kk_alloc(encoded.length);
    this.#view().set(encoded, ptr);
    const rc = this.exports.kk_reading_hint(ptr, encoded.length, schemeId);
    this.exports.kk_dealloc(ptr, encoded.length);
    if (rc !== 0) throw new Error(`kk_reading_hint failed (${rc}): ${this.error()}`);
    return this.#readText(this.exports.kk_reading_hint_len, this.exports.kk_reading_hint_copy);
  }
}

export async function loadEngine({ wasm, lexicon }) {
  const wasmBytes = readFileSync(wasm);
  const { instance } = await WebAssembly.instantiate(wasmBytes, {});
  const engine = new SmartEngine(instance.exports);
  const started = process.hrtime.bigint();
  const info = engine.loadBrotli(readFileSync(lexicon));
  const loadMicros = Number(process.hrtime.bigint() - started) / 1000;
  return { engine, info, wasmBytes: wasmBytes.length, loadMicros };
}

function percentile(sorted, p) {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.max(0, Math.ceil((p / 100) * sorted.length) - 1));
  return sorted[idx];
}

function parseArgs(argv) {
  const out = { scheme: 'newyale', candidateLimit: 5, timing: false };
  for (let i = 0; i < argv.length; i++) {
    const key = argv[i].replace(/^--/, '');
    if (key === 'timing') out.timing = true;
    else if (['wasm', 'lexicon', 'queries', 'scheme', 'out'].includes(key)) out[key] = argv[++i];
    else if (key === 'candidate-limit') out.candidateLimit = Number(argv[++i]);
    else throw new Error(`unknown argument ${argv[i]}`);
  }
  return out;
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  for (const required of ['wasm', 'lexicon', 'queries'])
    if (!args[required]) throw new Error(`--${required} is required`);
  if (!SCHEMES.includes(args.scheme)) throw new Error(`unknown scheme ${args.scheme}`);

  const { engine, info, wasmBytes, loadMicros } = await loadEngine({
    wasm: args.wasm,
    lexicon: args.lexicon,
  });
  const schemeId = SCHEMES.indexOf(args.scheme);
  const queries = readFileSync(args.queries, 'utf8')
    .split('\n')
    .map(line => line.trim())
    .filter(line => line.length > 0 && !line.startsWith('#'));

  const keyMicros = [];
  const lines = [];
  for (const query of queries) {
    engine.reset(schemeId);
    for (const ch of query) {
      const t0 = process.hrtime.bigint();
      engine.key(ch.codePointAt(0));
      keyMicros.push(Number(process.hrtime.bigint() - t0) / 1000);
    }
    const candidates = engine.candidates();
    lines.push(JSON.stringify({
      s: args.scheme,
      q: query,
      text: engine.text(),
      preedit: engine.preedit(),
      incomplete: engine.incomplete(),
      candidates: candidates.slice(0, args.candidateLimit),
    }));
    engine.takeCommit();
  }

  const payload = `${lines.join('\n')}\n`;
  if (args.out) {
    const { writeFileSync } = await import('node:fs');
    writeFileSync(args.out, payload);
  } else process.stdout.write(payload);

  const sorted = [...keyMicros].sort((a, b) => a - b);
  console.error(JSON.stringify({
    info,
    wasm_bytes: wasmBytes,
    lexicon_bytes: readFileSync(args.lexicon).length,
    load_us: Math.round(loadMicros),
    queries: queries.length,
    keystrokes: keyMicros.length,
    key_us_p50: +percentile(sorted, 50).toFixed(1),
    key_us_p95: +percentile(sorted, 95).toFixed(1),
    key_us_max: +Math.max(...keyMicros).toFixed(1),
  }, null, 2));
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().catch(error => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
