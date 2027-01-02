// Tests for the shipped worker (public/smartcantonese.worker.js) driven in Node with the real
// artifacts and a stubbed self/fetch, exactly as the page drives it: the engine loads once, a
// message that arrives before the load is dropped, and every snapshot echoes the request's epoch
// and sequence (the client's stale-snapshot guard depends on both).

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const workerUrl = new URL('../public/smartcantonese.worker.js', import.meta.url);
const wasmFile = new URL('../public/data/smartcantonese.wasm', import.meta.url);
const lexiconFile = new URL('../public/data/smartcantonese.lex', import.meta.url);

const arrayBufferOf = async url => {
  const bytes = await readFile(url);
  return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
};

test('the worker accepts a scheme only from its own id table', async () => {
  // A plain `in` check also accepts inherited names such as `constructor` or `toString`, whose
  // lookup yields a function instead of a scheme id. Only own keys may pick a scheme.
  const worker = await readFile(workerUrl, 'utf8');
  assert.match(worker, /Object\.hasOwn\(SCHEME_IDS, message\.scheme\)/);
  assert.doesNotMatch(worker, /message\.scheme in SCHEME_IDS/);
});

test('the worker loads the two artifacts once and then echoes the request tags', async () => {
  const messages = [];
  const fetches = [];
  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = async (url, options = {}) => {
    fetches.push(url);
    if (options.signal?.aborted) throw new DOMException('aborted', 'AbortError');
    return {
      ok: true,
      status: 200,
      arrayBuffer: () => arrayBufferOf(url.endsWith('.wasm') ? wasmFile : lexiconFile),
    };
  };

  await import(workerUrl.href);

  // A keystroke posted before the load finishes is dropped, not queued into the composer.
  globalThis.self.onmessage({ data: { type: 'reset', scheme: 'yale', epoch: 1 } });
  assert.equal(messages.filter(message => message.type === 'state').length, 0, 'pre-ready message dropped');

  for (let i = 0; i < 800 && !messages.some(message => message.type === 'ready'); i++)
    await new Promise(resolve => setTimeout(resolve, 25));
  const ready = messages.find(message => message.type === 'ready');
  assert.ok(ready, `no ready message: ${JSON.stringify(messages).slice(0, 300)}`);
  assert.deepEqual([...fetches].sort(), ['./data/smartcantonese.lex', './data/smartcantonese.wasm']);
  assert.equal(fetches.length, 2, 'exactly one request per artifact');
  assert.equal(ready.info.unigram_count, 451870);

  // Every snapshot carries the request's epoch and sequence straight back, whatever the request
  // carried.
  globalThis.self.onmessage({ data: { type: 'reset', scheme: 'jyutping', epoch: 42, seq: 7 } });
  for (const char of 'nei5hou2')
    globalThis.self.onmessage({ data: { type: 'key', cp: char.codePointAt(0), epoch: 42, seq: 7 } });
  const last = messages.filter(message => message.type === 'state').at(-1);
  assert.equal(last.epoch, 42);
  assert.equal(last.seq, 7);
  assert.equal(last.text, '你好');

  // A commit snapshot carries the readings of what it committed, in the composer's live scheme.
  globalThis.self.onmessage({ data: { type: 'commit', raw: false, epoch: 42, seq: 8 } });
  const committed = messages.filter(message => message.type === 'state').at(-1);
  assert.equal(committed.commit, '你好');
  assert.equal(committed.commitReading, '你 nei5 · 好 hou2/hou3');
  assert.equal(committed.seq, 8);

  globalThis.self.onmessage({ data: { type: 'key', cp: 'x'.codePointAt(0) } });
  assert.equal(messages.filter(message => message.type === 'state').at(-1).epoch, undefined,
    'an epoch-less request echoes no epoch');
  assert.equal(messages.filter(message => message.type === 'state').at(-1).seq, undefined,
    'a sequence-less request echoes no sequence');
  assert.equal(fetches.length, 2, 'no keystroke path issues a network request');
});
