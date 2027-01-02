// SmartCantonese Web Worker: loads the wasm engine and the Brotli-compressed lexicon, and runs
// every keystroke off the main thread. The main thread only moves DOM nodes.
//
// Nothing here touches any on-device storage of the user's input: no cookies, no local database,
// no cache of what was typed. The lexicon is fetched once as a single atomic file, decompressed
// inside the wasm module, and decoded entirely in memory for the lifetime of the page; a reload
// forgets everything. (The browser's own HTTP cache of these two static files is a different
// thing: it holds published bytes, never keystrokes.)
//
// Message protocol (main -> worker):
//   { type: 'reset', scheme, abbreviations?, fuzzy?, pronunciation?, epoch, seq }
//                                         start a fresh composer with the named scheme and the
//                                         romanisation helpers; a flag left out keeps its value
//   { type: 'key', cp, epoch, seq }        feed one Unicode code point
//   { type: 'backspace', epoch, seq }      delete one character before the cursor
//   { type: 'select', index, value, version, epoch, seq }
//                                         apply the candidate at index; version identifies the
//                                         snapshot the button was drawn from, and value is the
//                                         character it showed
//   { type: 'commit', raw, epoch, seq }    commit the composition (raw = the typed romanisation)
//   { type: 'abbreviations', enabled, epoch, seq }
//                                         switch the initial and mixed abbreviations together;
//                                         the current composition is re-decoded at once
//   { type: 'pronunciation', enabled, epoch, seq }
//                                         show or hide the Jyutping annotation on Cantonese
//                                         candidates
//   { type: 'clear', epoch, seq }          drop the composition
//   { type: 'passthrough', epoch, seq }    a key reached the document; drop the adjacent bigram
//                                          context but keep the composition
//   { type: 'forget', epoch, seq }         drop the composition and every learned choice; the
//                                          page is leaving, so the kept Worker must hold no trace
//
// A snapshot that carries a commit also carries `commitReading`: the committed characters'
// canonical readings in the live scheme, for the page's post-commit hint.
//
// Worker -> main:
//   { type: 'status', phase }         fetch | download | compile | decompress
//   { type: 'ready', info, timings }  lexicon loaded, decoding is available
//   { type: 'state', epoch, seq, ... } composer snapshot, tagged with the request's tags
//   { type: 'error', message }        the load or the engine failed
//
// The epoch and sequence are echoed unchanged. The client compares them against the operation it
// is on and drops a snapshot that comes back stale, so a reply from an abandoned composition
// cannot overwrite a newer keystroke, show another scheme's candidates, or replay a cancelled
// commit.

'use strict';

const WASM_URL = './data/smartcantonese.wasm';
// One atomic Brotli payload with an opaque extension: the host must not add a Content-Encoding,
// because the decompression happens inside the wasm module, not in the network layer.
const LEXICON_URL = './data/smartcantonese.lex';
// Lazily fetched only when 混 is chosen; a Brotli KLM sidecar with Cangjie 3/5 tables.
const CANGJIE_URL = './data/blended-cangjie.lex';

// The smallest valid wasm module (magic number, then version 1). Compiling it proves the host
// permits WebAssembly before the page pays for the multi-megabyte lexicon: a locked-down policy
// and Safari 15 refuse right here, and the failure costs nothing.
const EMPTY_WASM = new Uint8Array([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]);
// The whole transfer, headers through bodies for both files, must finish inside this window.
const LOAD_TIMEOUT_MS = 30_000;

// Scheme ids match `scheme_from_id` in engine/src/wasm.rs.
const SCHEME_IDS = { newyale: 0, yale: 1, sidneylau: 2, eduhk: 3, jyutping: 4 };

let wasm = null;
let memory = null;
// True only between a completed load and the first trap: before that the module is absent, and
// after that the engine state cannot be trusted.
let loaded = false;
let scheme = SCHEME_IDS.newyale;
let mode = 'smart';
let english = false;
let pronunciation = false;
// The romanisation helpers the live composer was built with. Both start at the upstream v1.2.1
// default, which the page's first reset confirms: initial and mixed abbreviations on, and
// lazy-sound tolerance on.
let abbreviations = true;
let fuzzy = true;
// 'idle' | 'loading' | 'ready'. The sidecar is fetched once per Worker, and only for 混.
let cangjieState = 'idle';
let pendingReset = null;
// The sequence of the last snapshot sent. A candidate click carries the sequence of the list it
// was drawn from; when the two differ, the engine's candidate table has moved on since that
// render, so the position must not be trusted.
let lastStateSeq;

const decoder = new TextDecoder();
const encoder = new TextEncoder();
const send = message => self.postMessage(message);
const bytes = () => new Uint8Array(memory.buffer);

function readString(length, copy) {
  const size = length();
  if (size === 0) return '';
  const ptr = wasm.kk_alloc(size);
  const written = copy(ptr, size);
  const text = decoder.decode(bytes().subarray(ptr, ptr + written));
  wasm.kk_dealloc(ptr, size);
  return text;
}

function errorText() {
  return readString(wasm.kk_error_len, wasm.kk_error);
}

function candidateList() {
  const joined = readString(wasm.kk_candidates_len, wasm.kk_candidates);
  return joined.length === 0 ? [] : joined.split('\n');
}

function annotationList() {
  const joined = readString(wasm.kk_candidate_annotations_len, wasm.kk_candidate_annotations);
  return joined.length === 0 ? [] : joined.split('\n');
}

// The pending commit text is drained on every read, so the host inserts each piece exactly once.
function takeCommit() {
  const text = readString(wasm.kk_commit_len, wasm.kk_commit);
  wasm.kk_commit_clear();
  return text;
}

// The readings of the text just committed, in the scheme the composer is using. Derived from the
// commit only; the engine keeps no reading for the next one.
function commitReading(commit) {
  if (!commit) return '';
  const encoded = encoder.encode(commit);
  const ptr = wasm.kk_alloc(encoded.length);
  bytes().set(encoded, ptr);
  const rc = wasm.kk_reading_hint(ptr, encoded.length, scheme);
  wasm.kk_dealloc(ptr, encoded.length);
  if (rc !== 0) return '';
  return readString(wasm.kk_reading_hint_len, wasm.kk_reading_hint_copy);
}

function snapshot(commit, epoch, seq) {
  lastStateSeq = seq;
  return {
    type: 'state',
    epoch,
    seq,
    raw: readString(wasm.kk_raw_len, wasm.kk_raw),
    text: readString(wasm.kk_text_len, wasm.kk_text),
    preedit: readString(wasm.kk_preedit_len, wasm.kk_preedit),
    incomplete: wasm.kk_incomplete() === 1,
    candidates: candidateList(),
    annotations: annotationList(),
    mode,
    english,
    commit: commit ?? '',
    commitReading: commitReading(commit ?? ''),
  };
}

async function fetchResponse(url, label, signal) {
  const response = await fetch(url, { signal });
  if (!response.ok) throw new Error(`${label}下載失敗：HTTP ${response.status}`);
  return response;
}

// Both files travel together under one deadline. A failed response is rejected as soon as its
// headers arrive, so the catch aborts the sibling even when that request is still hanging; a page
// that has already given up never keeps pulling megabytes it can no longer use. The bodies are
// read in parallel for the same reason: a lexicon that fails mid-body rejects at once instead of
// waiting for a hanging wasm body, and the catch aborts that sibling too.
async function fetchArtifacts() {
  const controller = new AbortController();
  const deadline = setTimeout(() => controller.abort(), LOAD_TIMEOUT_MS);
  const request = (url, label) => fetchResponse(url, label, controller.signal);
  const body = async (response, label) => {
    try {
      return await response.arrayBuffer();
    } catch (error) {
      throw new Error(`${label}下載失敗：${error?.message ?? String(error)}`);
    }
  };
  try {
    const [wasmResponse, lexiconResponse] = await Promise.all([
      request(WASM_URL, 'wasm '),
      request(LEXICON_URL, '詞庫'),
    ]);
    send({ type: 'status', phase: 'download' });
    const [wasmBytes, lexiconBytes] = await Promise.all([
      body(wasmResponse, 'wasm '),
      body(lexiconResponse, '詞庫'),
    ]);
    return { wasmBytes, lexiconBytes };
  } catch (error) {
    controller.abort(); // The sibling request or body may still be in flight.
    throw error;
  } finally {
    clearTimeout(deadline);
  }
}

// The 混 sidecar travels on its own, under the same deadline and the same no-keystroke-fetch rule.
async function fetchCangjie() {
  const controller = new AbortController();
  const deadline = setTimeout(() => controller.abort(), LOAD_TIMEOUT_MS);
  try {
    const response = await fetchResponse(CANGJIE_URL, '混模式碼表', controller.signal);
    try {
      return new Uint8Array(await response.arrayBuffer());
    } catch (error) {
      throw new Error(`混模式碼表下載失敗：${error?.message ?? String(error)}`);
    }
  } finally {
    clearTimeout(deadline);
  }
}

function applyReset(message) {
  scheme = Object.hasOwn(SCHEME_IDS, message.scheme) ? SCHEME_IDS[message.scheme] : SCHEME_IDS.newyale;
  mode = message.mode === 'blended' ? 'blended' : 'smart';
  english = message.english === true;
  // A flag the message leaves out keeps its current value, which is the page default after load.
  if (typeof message.abbreviations === 'boolean') abbreviations = message.abbreviations;
  if (typeof message.fuzzy === 'boolean') fuzzy = message.fuzzy;
  if (typeof message.abbreviations === 'boolean' || typeof message.fuzzy === 'boolean')
    setHelpers(abbreviations, fuzzy);
  if (typeof message.pronunciation === 'boolean') pronunciation = message.pronunciation;
  wasm.kk_set_english(english ? 1 : 0);
  call('kk_set_pronunciation', pronunciation ? 1 : 0);
  wasm.kk_set_mode(mode === 'blended' ? 1 : 0);
  const rc = wasm.kk_reset(scheme);
  if (rc !== 0) throw new Error(errorText() || `引擎重置失敗（${rc}）`);
}

// The page's one 簡拼 switch drives both upstream abbreviation helpers, and lazy-sound tolerance
// is its own setting. A wasm module cached from before these exports existed ignores them, so an
// old module keeps its v1.1.3 behaviour instead of trapping.
function setHelpers(abbreviationsOn, fuzzyOn) {
  call('kk_set_mixed_abbreviations', abbreviationsOn ? 1 : 0);
  wasm.kk_set_abbreviations(abbreviationsOn ? 1 : 0);
  call('kk_set_fuzzy', fuzzyOn ? 1 : 0);
}

function call(name, ...args) {
  if (typeof wasm[name] === 'function') wasm[name](...args);
}

async function loadCangjie(pending) {
  cangjieState = 'loading';
  pendingReset = pending;
  send({ type: 'status', phase: 'cangjie' });
  try {
    const payload = await fetchCangjie();
    const ptr = wasm.kk_alloc(payload.length);
    bytes().set(payload, ptr);
    const rc = wasm.kk_load_cin_brotli(ptr, payload.length);
    wasm.kk_dealloc(ptr, payload.length);
    if (rc !== 0) throw new Error(errorText() || `混模式碼表載入失敗（${rc}）`);
    cangjieState = 'ready';
    const reset = pendingReset;
    pendingReset = null;
    if (reset && reset.message.mode === 'blended') {
      send({ type: 'mode-ready', mode: 'blended', epoch: reset.epoch, seq: reset.seq });
      applyReset(reset.message);
      send(snapshot('', reset.epoch, reset.seq));
    }
  } catch (error) {
    // A SmartCantonese reset clears the waiting blended reset. If that happened, the optional
    // sidecar failed for a mode the user has already left; the loaded engine is still good.
    const waiting = pendingReset !== null;
    cangjieState = 'idle';
    pendingReset = null;
    if (!waiting) return;
    loaded = false;
    send({ type: 'error', message: error?.message ?? String(error) });
  }
}

async function load() {
  send({ type: 'status', phase: 'fetch' });
  await WebAssembly.compile(EMPTY_WASM); // Fail fast when compilation is not permitted.
  const artifacts = await fetchArtifacts();

  send({ type: 'status', phase: 'compile' });
  const moduleBytes = artifacts.wasmBytes.byteLength;
  const { instance } = await WebAssembly.instantiate(artifacts.wasmBytes, {});
  wasm = instance.exports;
  memory = wasm.memory;
  artifacts.wasmBytes = null;

  send({ type: 'status', phase: 'decompress' });
  const started = performance.now();
  let compressed = new Uint8Array(artifacts.lexiconBytes);
  const compressedBytes = compressed.length;
  const ptr = wasm.kk_alloc(compressedBytes);
  bytes().set(compressed, ptr);
  // The payload lives in the wasm heap now, so drop the JS copies: none of them should stay alive
  // across the multi-megabyte decompression that follows.
  compressed = null;
  artifacts.lexiconBytes = null;
  const rc = wasm.kk_load_brotli(ptr, compressedBytes);
  wasm.kk_dealloc(ptr, compressedBytes);
  const loadMs = Math.round(performance.now() - started);
  if (rc !== 0) throw new Error(errorText() || `詞庫載入失敗（${rc}）`);
  // The page's default is the upstream v1.2.1 one: initial and mixed abbreviations on.
  setHelpers(abbreviations, fuzzy);
  const info = JSON.parse(readString(wasm.kk_info_len, wasm.kk_info));
  loaded = true;
  send({
    type: 'ready',
    info,
    timings: { loadMs },
    transportBytes: compressedBytes + moduleBytes,
  });
}

self.onmessage = event => {
  const message = event.data;
  if (!loaded) return; // Nothing before a successful load, and nothing after a trap.
  const epoch = message.epoch;
  const seq = message.seq;
  try {
    switch (message.type) {
      case 'reset': {
        const wantsBlended = message.mode === 'blended';
        if (wantsBlended && cangjieState !== 'ready') {
          // A newer reset replaces whatever the sidecar fetch was preparing. Switching back to
          // SmartCantonese during the fetch applies at once and drops the waiting 混 reset.
          if (cangjieState === 'loading') {
            pendingReset = { message, epoch, seq };
            return;
          }
          loadCangjie({ message, epoch, seq });
          return;
        }
        pendingReset = null;
        applyReset(message);
        // The sidecar may already be resident from an earlier visit, while this client never saw
        // the mode-ready for it (it left mid-download). Announce readiness on every blended reset.
        if (message.mode === 'blended') send({ type: 'mode-ready', mode: 'blended', epoch, seq });
        send(snapshot('', epoch, seq));
        return;
      }
      case 'english':
        english = message.enabled === true;
        if (pendingReset) pendingReset.message.english = english;
        wasm.kk_set_english(english ? 1 : 0);
        send(snapshot('', epoch, seq));
        return;
      case 'key':
        wasm.kk_key(message.cp);
        send(snapshot(takeCommit(), epoch, seq));
        return;
      case 'backspace':
        wasm.kk_backspace();
        send(snapshot(takeCommit(), epoch, seq));
        return;
      case 'abbreviations':
        // The reset that lands with the 混 sidecar must not restore the setting this switch just
        // changed while the sidecar was in flight.
        if (pendingReset) pendingReset.message.abbreviations = message.enabled === true;
        abbreviations = message.enabled === true;
        setHelpers(abbreviations, fuzzy);
        send(snapshot('', epoch, seq));
        return;
      case 'pronunciation':
        pronunciation = message.enabled === true;
        if (pendingReset) pendingReset.message.pronunciation = pronunciation;
        call('kk_set_pronunciation', pronunciation ? 1 : 0);
        send(snapshot('', epoch, seq));
        return;
      case 'select': {
        const current = candidateList();
        let index = message.index;
        const shown = typeof message.value === 'string' ? message.value : null;
        // A button can outlive the list it was drawn from: a snapshot may have landed (and
        // changed the candidate table) while the finger still held the button. Resolve the
        // character the button showed against the table the engine actually holds; if it is
        // gone, commit that character directly rather than whatever now sits at the old
        // position.
        if (shown !== null && message.version !== undefined
            && (message.version !== lastStateSeq || current[index] !== shown)) {
          const found = current.indexOf(shown);
          if (found < 0) {
            wasm.kk_clear();
            send(snapshot(shown, epoch, seq));
            return;
          }
          index = found;
        }
        wasm.kk_select(index);
        send(snapshot(takeCommit(), epoch, seq));
        return;
      }
      case 'commit':
        if (message.raw) wasm.kk_commit_raw();
        else wasm.kk_commit_composed();
        send(snapshot(takeCommit(), epoch, seq));
        return;
      case 'passthrough':
        // The page passed a key through to the document. The composition stays, but the previous
        // commit is no longer adjacent, so 混 must not use its bigram context for the next word.
        if (typeof wasm.kk_forget_context === 'function') wasm.kk_forget_context();
        return;
      case 'clear':
        wasm.kk_clear();
        send(snapshot('', epoch, seq));
        return;
      case 'forget':
        // A wasm module cached from before `kk_forget` existed has no such export; trapping here
        // would kill the engine. Fall back to the old clear, which still drops the composition.
        if (typeof wasm.kk_forget === 'function') wasm.kk_forget();
        else wasm.kk_clear();
        send(snapshot('', epoch, seq));
        return;
      default:
        return;
    }
  } catch (error) {
    loaded = false; // A trap leaves the engine in an unknown state; stop driving it.
    send({ type: 'error', message: error?.message ?? String(error) });
  }
};

load().catch(error => send({ type: 'error', message: error?.message ?? String(error) }));
