// 簡拼 can be switched off while the 混 sidecar is still downloading. The reset that lands with
// the sidecar must keep that choice; otherwise the engine re-enables abbreviations under a switch
// the page shows as off, and typing `mgs` silently changes behaviour.
//
// A separate file because the Worker is a classic script: importing it twice in one process
// returns the CommonJS cache entry instead of a fresh worker.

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

test('簡拼 switched off during the sidecar download stays off when the sidecar lands', async () => {
  const messages = [];
  let releaseCangjie;
  const cangjieGate = new Promise(resolve => { releaseCangjie = resolve; });
  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = async (url, options = {}) => {
    if (options.signal?.aborted) throw new DOMException('aborted', 'AbortError');
    const name = Object.keys(files).find(file => url.endsWith(file));
    if (!name) throw new Error(`unexpected fetch: ${url}`);
    if (name === 'blended-cangjie.lex') await cangjieGate;
    return { ok: true, status: 200, arrayBuffer: () => arrayBufferOf(files[name]) };
  };

  await import(workerUrl.href);
  await waitFor(messages, message => message.type === 'ready');

  globalThis.self.onmessage({
    data: { type: 'reset', mode: 'blended', scheme: 'newyale', abbreviations: true, english: false, epoch: 1, seq: 1 },
  });
  await waitFor(messages, message => message.type === 'status' && message.phase === 'cangjie');

  globalThis.self.onmessage({
    data: { type: 'abbreviations', enabled: false, epoch: 1, seq: 1 },
  });
  releaseCangjie();
  await waitFor(messages, message => message.type === 'mode-ready' && message.epoch === 1);

  for (const char of 'mgs')
    globalThis.self.onmessage({ data: { type: 'key', cp: char.codePointAt(0), epoch: 1, seq: 1 } });
  const typed = messages.filter(message => message.type === 'state' && message.epoch === 1).at(-1);
  assert.ok(typed, 'the keys produced a snapshot');
  assert.ok(!typed.candidates.includes('唔該晒'),
    'the pending reset kept 簡拼 off instead of restoring the old setting');
});
