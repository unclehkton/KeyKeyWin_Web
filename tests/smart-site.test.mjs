// Phase 2 site tests: the page wires the SmartCantonese mode, the worker fetches the lexicon once
// as a single atomic file (never per keystroke), the content policy admits wasm compilation and
// nothing else new, and the empty states tell the truth while the engine is still loading.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

import { smartMessages, smartFailureStatus, emptyMessages } from '../public/messages.js';

const publicFile = name => new URL(`../public/${name}`, import.meta.url);
const read = name => readFile(publicFile(name), 'utf8');

test('the page offers SmartCantonese first, with its own scheme picker and preview', async () => {
  const html = await read('index.html');
  const app = await read('app.js');
  const smart = await read('smart.js');

  // SmartCantonese is the default mode; 混 sits beside the two table modes.
  assert.deepEqual([...html.matchAll(/data-mode="([^"]+)"/g)].map(match => match[1]),
    ['smart', 'blended', 'newyale', 'relaxhk']);
  assert.match(html, /data-mode="smart" aria-pressed="true"/);
  assert.match(app, /const modes = \[\n  \['smart', '智慧粵語'\], \['blended', '混'\], \['newyale', '新耶魯'\], \['relaxhk', '鬆馳耶魯'\],\n\];/);

  // A five-scheme picker, hidden until the smart mode is chosen.
  assert.match(html, /id="scheme-label"[^>]*hidden/);
  assert.match(html, /<select id="scheme"><\/select>/);
  assert.match(smart, /export const SMART_SCHEMES = \[[\s\S]*'jyutping', '粵拼'[\s\S]*\];/);
  assert.match(app, /schemeSelect\.replaceChildren\(\.\.\.SMART_SCHEMES\.map/);
  assert.match(app, /schemeSelect\.addEventListener\('change', event => \{[\s\S]*?smart\.setScheme\(event\.target\.value\);[\s\S]*?consumeCodeField\(\);/);
  assert.match(app, /\$\('scheme-label'\)\.hidden = !\(engine && smart\.supported\)/);

  // The live sentence preview belongs to the same sticky block as the code field.
  assert.match(html, /id="composed" class="composed" hidden/);
  assert.match(app, /composed\.textContent = composed\.hidden \? '' : `組字預覽：\$\{smartState\.text\}`/);

  // The experimental initial abbreviations have their own switch, on by default.
  assert.match(html, /id="abbrev-label"[^>]*hidden/);
  assert.match(html, /<input id="abbrev" type="checkbox" checked[ >]/);
  assert.match(app, /\$\('abbrev-label'\)\.hidden = !\(engine && smart\.supported\)/);
  assert.match(app, /abbrevToggle\.checked = smart\.abbreviations/);
  assert.match(app, /abbrevToggle\.addEventListener\('change', \(\) => \{\s*smart\.setAbbreviations\(abbrevToggle\.checked\);/);

  // Every engine operation the UI needs is reachable.
  for (const call of ['smart.feed(', 'smart.backspace(', 'smart.clear(', 'smart.select(', 'smart.commit(', 'smart.setScheme(', 'smart.setAbbreviations(', 'smart.setMode(', 'smart.setEnglish('])
    assert.ok(app.includes(call), `app.js never calls ${call}`);

  // The import is what keeps the worker and the client in step.
  assert.match(app, /import \{ createSmartClient, SMART_SCHEMES \} from '\.\/smart\.js';/);
  // The worker URL is resolved against the module, not the document, so the client keeps working
  // however the page is served.
  assert.match(smart, /new Worker\(new URL\('\.\/smartcantonese\.worker\.js', import\.meta\.url\)\)/);
});

test('the worker downloads the lexicon once, atomically, and never per keystroke', async () => {
  const worker = await read('smartcantonese.worker.js');
  assert.match(worker, /const WASM_URL = '\.\/data\/smartcantonese\.wasm';/);
  // An opaque extension: see the note in public/_headers. A `.br` name would let the host declare
  // `Content-Encoding: br`, and the browser would then hand the worker already-decompressed bytes.
  assert.match(worker, /const LEXICON_URL = '\.\/data\/smartcantonese\.lex';/);

  // The loader's one request helper fetches exactly the two artifacts; no keystroke path fetches.
  assert.equal((worker.match(/fetch\(/g) ?? []).length, 1, 'every artifact goes through one fetch helper');
  const loader = worker.slice(0, worker.indexOf('self.onmessage'));
  assert.equal((worker.slice(worker.indexOf('self.onmessage')).match(/fetch\(/g) ?? []).length, 0,
    'no keystroke path may issue a network request');
  // One shared abort signal covers both requests: a failed response rejects at once and the catch
  // aborts the sibling, so a hanging request cannot hold the page past the other's failure.
  assert.match(loader, /Promise\.all\(\[\s*request\(WASM_URL, 'wasm '\),\s*request\(LEXICON_URL, '詞庫'\),\s*\]\)/);
  assert.match(loader, /const response = await fetch\(url, \{ signal \}\)/);
  assert.match(loader, /if \(!response\.ok\) throw new Error/);
  assert.match(loader, /new AbortController\(\)/);
  assert.match(worker, /const LOAD_TIMEOUT_MS = 30_000;/);
  assert.match(worker, /setTimeout\(\(\) => controller\.abort\(\), LOAD_TIMEOUT_MS\)/);
  assert.match(loader, /catch \(error\) \{\s*controller\.abort\(\);/);
  assert.doesNotMatch(worker, /https?:\/\//, 'no absolute URLs');
  assert.doesNotMatch(worker, /importScripts|localStorage|indexedDB|sessionStorage/i);

  // An 8-byte empty module is compiled before anything is downloaded, so a host that forbids wasm
  // compilation fails instantly instead of after a multi-megabyte transfer.
  assert.match(worker, /const EMPTY_WASM = new Uint8Array\(\[0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00\]\)/);
  const loadBody = loader.slice(loader.indexOf('async function load()'));
  assert.ok(loadBody.indexOf('WebAssembly.compile(EMPTY_WASM)') < loadBody.indexOf('fetchArtifacts()'),
    'the empty-module probe must run before the download');

  // The decompression happens inside the wasm module, not through a server content-encoding.
  assert.match(worker, /wasm\.kk_load_brotli\(ptr, compressedBytes\)/);
  assert.match(worker, /await WebAssembly\.instantiate\(artifacts\.wasmBytes, \{\}\)/);
  // The payload is dropped from the JS heap before the decompression that needs the room.
  assert.ok(worker.indexOf('compressed = null') < worker.indexOf('kk_load_brotli'));

  // The keystroke gate is the load flag, not the bare module, so a trapped engine is not driven.
  assert.match(worker.slice(worker.indexOf('self.onmessage')), /if \(!loaded\) return;/);
  assert.match(worker, /loaded = false;/);
  // Every snapshot carries the request's epoch and sequence straight back to the client.
  assert.match(worker, /const epoch = message\.epoch;/);
  assert.match(worker, /const seq = message\.seq;/);
  assert.match(worker, /send\(snapshot\(takeCommit\(\), epoch, seq\)\)/);
});

test('the content policy admits wasm compilation and nothing else new', async () => {
  const headers = await read('_headers');
  assert.match(headers, /script-src 'self' 'wasm-unsafe-eval'/);
  // The engine runs in a same-origin worker, so the worker source is pinned as well.
  assert.match(headers, /worker-src 'self'/);
  assert.match(headers, /default-src 'self'/);
  assert.match(headers, /connect-src 'self'/);
  assert.doesNotMatch(headers, /'unsafe-eval'|'unsafe-inline'/);
  assert.match(headers, /It does not permit eval\(\) or/);
  // Zero storage of user data is stated apart from the browser's HTTP cache of static files.
  assert.match(headers, /HTTP cache/);
});

test('the smart empty states stay honest about loading, failure and no match', () => {
  const loading = smartMessages({ composition: '', ready: false, failed: false });
  assert.match(loading.visual, /載入中/);
  assert.match(loading.visual, /新耶魯/);
  assert.match(loading.announcement, /載入中/);

  const failed = smartMessages({ composition: '', ready: false, failed: true });
  assert.match(failed.visual, /載入失敗/);
  assert.match(failed.visual, /新耶魯/);

  assert.match(smartMessages({ composition: '', ready: true, failed: false }).visual, /打字母/);
  assert.match(smartMessages({ composition: 'nei', ready: true, failed: false }).visual, /冇候選字/);

  // The table-mode states are untouched by the new mode.
  assert.match(emptyMessages({ composition: '', hasIndex: true, failed: false }).visual, /打字母/);
  assert.match(emptyMessages({ composition: 'nei', hasIndex: false, failed: true }).visual, /載入失敗/);
});

test('the smart failure line never doubles the reason\'s own full stop', () => {
  // The client's timeout message is a complete sentence already.
  const timedOut = smartFailureStatus('載入逾時（45 秒）。');
  assert.equal(timedOut, '智慧粵語／混載入失敗：載入逾時（45 秒）。可㩒「重試」再試，或改用新耶魯／鬆馳耶魯。');
  assert.doesNotMatch(timedOut, /。。/);
  // A reason without its own stop gets one before the advice.
  assert.match(smartFailureStatus('詞庫載入失敗'), /失敗：詞庫載入失敗。可㩒/);
  // An empty reason still reads as a sentence instead of leaving a colon hanging.
  assert.match(smartFailureStatus(''), /失敗：未知錯誤。可㩒/);
});

test('the shipped smart artifacts are present, single-file and inside the budget', async () => {
  const manifest = JSON.parse(await read('data/smartcantonese-manifest.json'));
  const lexicon = await readFile(publicFile('data/smartcantonese.lex'));
  const wasm = await readFile(publicFile('data/smartcantonese.wasm'));
  // One lexicon file plus one module is the whole first download; both are far under a single
  // Cloudflare Pages file limit, and the lexicon is a single atomic file by design.
  assert.equal(lexicon.length, manifest.lexicon.compressed_bytes);
  assert.equal(wasm.length, manifest.wasm.bytes);
  for (const [name, size] of [['lexicon', lexicon.length], ['wasm', wasm.length]])
    assert.ok(size < 25 * 1024 * 1024, `${name} exceeds the 25 MiB per-file limit`);
  assert.ok(lexicon.length < 6 * 1024 * 1024, 'the lexicon download must stay in the low single-digit MB');
  assert.equal(manifest.source.sha256, '72bd3453418a76918767e8fdca5e1e35124e764f10904a07bee995b1cf0c1b8d');
  assert.equal(manifest.version, '1.2.0-win11-2026-keykeyweb');
  assert.equal(manifest.unigram_entries, 451870);
  assert.equal(manifest.bigram_entries, 31166);
  // The restored `@CI:` groups come from the v1.0.38 artifact and are counted in the totals above.
  assert.equal(manifest.restored_ci.sha256, 'bfa68b2fd5392af780c60e82c3dddc71a4b6a5f06a6d4d1090cedfc663e8d318');
  assert.equal(manifest.restored_ci.groups, 20972);
  assert.equal(manifest.english.words, 18281);
  assert.deepEqual(manifest.cangjie.tables.map(table => table.id), ['Generic-cj-cin', 'Generic-cj5-hk-cin']);
});
