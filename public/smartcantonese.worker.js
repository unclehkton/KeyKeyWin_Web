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
//   { type: 'reset', scheme, abbreviations, epoch, seq }
//                                         start a fresh composer with the named scheme; when
//                                         `abbreviations` is present it also sets the initial
//                                         abbreviation switch
//   { type: 'key', cp, epoch, seq }        feed one Unicode code point
//   { type: 'backspace', epoch, seq }      delete one character before the cursor
//   { type: 'select', index, value, version, epoch, seq }
//                                         apply the candidate at index; version identifies the
//                                         snapshot the button was drawn from, and value is the
//                                         character it showed
//   { type: 'commit', raw, epoch, seq }    commit the composition (raw = the typed romanisation)
//   { type: 'abbreviations', enabled, epoch, seq }
//                                         switch the experimental initial abbreviations; the
//                                         current composition is re-decoded at once
//   { type: 'clear', epoch, seq }          drop the composition
//   { type: 'forget', epoch, seq }         drop the composition and every learned choice; the
//                                          page is leaving, so the kept Worker must hold no trace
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
// The sequence of the last snapshot sent. A candidate click carries the sequence of the list it
// was drawn from; when the two differ, the engine's candidate table has moved on since that
// render, so the position must not be trusted.
let lastStateSeq;

const decoder = new TextDecoder();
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

// The pending commit text is drained on every read, so the host inserts each piece exactly once.
function takeCommit() {
  const text = readString(wasm.kk_commit_len, wasm.kk_commit);
  wasm.kk_commit_clear();
  return text;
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
    commit: commit ?? '',
  };
}

// Both files travel together under one deadline. A failed response is rejected as soon as its
// headers arrive, so the catch aborts the sibling even when that request is still hanging; a page
// that has already given up never keeps pulling megabytes it can no longer use. The bodies are
// read in parallel for the same reason: a lexicon that fails mid-body rejects at once instead of
// waiting for a hanging wasm body, and the catch aborts that sibling too.
async function fetchArtifacts() {
  const controller = new AbortController();
  const deadline = setTimeout(() => controller.abort(), LOAD_TIMEOUT_MS);
  const request = async (url, label) => {
    const response = await fetch(url, { signal: controller.signal });
    if (!response.ok) throw new Error(`${label}下載失敗：HTTP ${response.status}`);
    return response;
  };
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
  // The page's default is initial abbreviations on, while the engine's desktop default is off.
  wasm.kk_set_abbreviations(1);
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
      case 'reset':
        scheme = Object.hasOwn(SCHEME_IDS, message.scheme) ? SCHEME_IDS[message.scheme] : SCHEME_IDS.newyale;
        // Set the switch before the reset so the fresh composer starts with it.
        if (typeof message.abbreviations === 'boolean')
          wasm.kk_set_abbreviations(message.abbreviations ? 1 : 0);
        wasm.kk_reset(scheme);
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
        wasm.kk_set_abbreviations(message.enabled ? 1 : 0);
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
