// The shipped Worker must fetch the Cangjie sidecar only when 混 is chosen, load it into the same
// wasm instance, wait for that load before resetting into blended mode, and carry the English
// switch through a later reset. This drives the real worker file with the real artifacts.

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

test('the worker lazy-loads the Cangjie sidecar for 混 and keeps it for a return to SmartCantonese', async () => {
  const messages = [];
  const fetches = [];
  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = async (url, options = {}) => {
    fetches.push(url);
    if (options.signal?.aborted) throw new DOMException('aborted', 'AbortError');
    const name = Object.keys(files).find(file => url.endsWith(file));
    if (!name) throw new Error(`unexpected fetch: ${url}`);
    return {
      ok: true,
      status: 200,
      arrayBuffer: () => arrayBufferOf(files[name]),
    };
  };

  await import(`${workerUrl.href}?blended-worker`);
  await waitFor(messages, message => message.type === 'ready');
  assert.deepEqual([...fetches].sort(), ['./data/smartcantonese.lex', './data/smartcantonese.wasm'],
    'the first load does not fetch the 混 sidecar');

  globalThis.self.onmessage({
    data: { type: 'reset', mode: 'blended', scheme: 'newyale', abbreviations: true, english: false, epoch: 1, seq: 1 },
  });
  assert.ok(messages.some(message => message.type === 'status' && message.phase === 'cangjie'));
  const modeReady = await waitFor(messages, message => message.type === 'mode-ready');
  assert.equal(modeReady.mode, 'blended');
  const firstState = await waitFor(messages, message => message.type === 'state' && message.seq === 1);
  assert.equal(firstState.mode, 'blended');
  assert.deepEqual(fetches.filter(url => url.endsWith('blended-cangjie.lex')), ['./data/blended-cangjie.lex']);

  for (const char of 'tlw')
    globalThis.self.onmessage({ data: { type: 'key', cp: char.codePointAt(0), epoch: 1, seq: 1 } });
  const tlw = messages.filter(message => message.type === 'state').at(-1);
  const wan = tlw.candidates.indexOf('銅鑼灣');
  assert.ok(wan > 0, 'the worker returns 銅鑼灣 as a blended candidate');
  assert.equal(tlw.annotations[0], 'tlw · 倉');
  assert.equal(tlw.annotations[wan], 'tlw · 粵');

  globalThis.self.onmessage({ data: { type: 'english', enabled: true, epoch: 1, seq: 2 } });
  const englishState = messages.filter(message => message.type === 'state').at(-1);
  assert.equal(englishState.english, true);
  globalThis.self.onmessage({ data: { type: 'reset', mode: 'blended', scheme: 'newyale', abbreviations: true, english: true, epoch: 2, seq: 1 } });
  for (const char of 'but')
    globalThis.self.onmessage({ data: { type: 'key', cp: char.codePointAt(0), epoch: 2, seq: 1 } });
  const but = messages.filter(message => message.type === 'state').at(-1);
  assert.ok(but.candidates.includes('但係'), 'the English switch survives the reset');

  globalThis.self.onmessage({ data: { type: 'reset', mode: 'smart', scheme: 'newyale', abbreviations: true, english: true, epoch: 3, seq: 1 } });
  const smart = messages.filter(message => message.type === 'state').at(-1);
  assert.equal(smart.mode, 'smart');
  assert.equal(fetches.filter(url => url.endsWith('blended-cangjie.lex')).length, 1,
    'a return to SmartCantonese does not fetch the sidecar again');
});

