// A Worker that is left while the 混 sidecar is still downloading keeps those tables after the
// download finishes. This client never saw a `mode-ready` for them, so the next switch to 混 must
// announce readiness again; otherwise the page stays gated and every key is dropped.
//
// This lives in its own file because the Worker is a classic script: importing it twice in one
// process returns the CommonJS cache entry instead of a fresh worker, and the module state would
// be shared with another test.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const workerUrl = new URL('../public/smartcantonese.worker.js', import.meta.url);
const files = {
  'smartcantonese.wasm': new URL('../public/data/smartcantonese.wasm', import.meta.url),
  'smartcantonese.lex': new URL('../public/data/smartcantonese.lex', import.meta.url),
  'blended-cangjie.lex': new URL('../public/data/blended-cangjie.lex', import.meta.url),
};
const arrayBufferOf = async url => {
  const bytes = await readFile(url);
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
};
const waitFor = async (messages, predicate) => {
  for (let i = 0; i < 800 && !messages.some(predicate); i++)
    await new Promise(resolve => setTimeout(resolve, 25));
  const found = messages.find(predicate);
  assert.ok(found, `timed out: ${JSON.stringify(messages).slice(0, 400)}`);
  return found;
};

test('a return to 混 after leaving mid-download still announces mode-ready', async () => {
  const messages = [];
  const fetches = [];
  let releaseCangjie;
  const cangjieGate = new Promise(resolve => { releaseCangjie = resolve; });
  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = async (url, options = {}) => {
    fetches.push(url);
    if (options.signal?.aborted) throw new DOMException('aborted', 'AbortError');
    const name = Object.keys(files).find(file => url.endsWith(file));
    if (!name) throw new Error(`unexpected fetch: ${url}`);
    if (name === 'blended-cangjie.lex') await cangjieGate;
    return {
      ok: true,
      status: 200,
      arrayBuffer: () => arrayBufferOf(files[name]),
    };
  };

  await import(workerUrl.href);
  await waitFor(messages, message => message.type === 'ready');

  const reset = (mode, epoch) => globalThis.self.onmessage({
    data: { type: 'reset', mode, scheme: 'newyale', abbreviations: true, english: false, epoch, seq: 1 },
  });

  reset('blended', 1);
  assert.ok(messages.some(message => message.type === 'status' && message.phase === 'cangjie'));

  // Leaving 混 while the sidecar is in flight applies the SmartCantonese reset at once and drops
  // the waiting blended reset.
  reset('smart', 2);
  const smart = messages.filter(message => message.type === 'state').at(-1);
  assert.equal(smart.mode, 'smart');
  assert.equal(smart.epoch, 2);

  releaseCangjie();
  await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(fetches.filter(url => url.endsWith('blended-cangjie.lex')).length, 1,
    'the finished download is kept for the next switch');

  // The sidecar is now resident, but this client never saw a mode-ready for it. Asking for 混
  // again must still announce readiness, or the page would block typing forever.
  reset('blended', 3);
  const modeReady = await waitFor(
    messages,
    message => message.type === 'mode-ready' && message.epoch === 3,
  );
  assert.equal(modeReady.mode, 'blended');
  const blended = messages.filter(message => message.type === 'state' && message.epoch === 3).at(-1);
  assert.equal(blended.mode, 'blended');

  for (const char of 'tlw')
    globalThis.self.onmessage({ data: { type: 'key', cp: char.codePointAt(0), epoch: 3, seq: 1 } });
  const typed = messages.filter(message => message.type === 'state').at(-1);
  assert.ok(typed.candidates.includes('銅鑼灣'), 'typing works after the second switch');
});
