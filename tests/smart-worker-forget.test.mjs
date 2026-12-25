// The page keeps its Worker across pagehide so a back/forward-cache restore can type again. That
// means the worker must be told to forget the user's session too, not just the DOM: `clear` drops
// the composition but keeps the candidate override the user's choice wrote into the engine's
// in-memory learning cache. `forget` is the pagehide operation that drops both.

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

test('forget drops the composition and every learned choice; clear keeps the learning', async () => {
  const messages = [];
  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = async (url, options = {}) => {
    if (options.signal?.aborted) throw new DOMException('aborted', 'AbortError');
    return {
      ok: true,
      status: 200,
      arrayBuffer: () => arrayBufferOf(url.endsWith('.wasm') ? wasmFile : lexiconFile),
    };
  };

  await import(workerUrl.href);

  for (let i = 0; i < 800 && !messages.some(message => message.type === 'ready'); i++)
    await new Promise(resolve => setTimeout(resolve, 25));
  assert.ok(messages.some(message => message.type === 'ready'), 'the engine loaded');

  const post = data => globalThis.self.onmessage({ data });
  const lastState = () => messages.filter(message => message.type === 'state').at(-1);
  const type = (text, epoch, seq) => {
    for (const char of text) post({ type: 'key', cp: char.codePointAt(0), epoch, seq });
  };

  post({ type: 'reset', scheme: 'newyale', epoch: 1, seq: 1 });
  type('ne', 1, 2);
  const drawn = lastState();
  assert.equal(drawn.text, '呢');
  assert.deepEqual(drawn.candidates.slice(0, 2), ['呢', '咧']);

  // Choosing the second candidate writes a session override: the user's choice belongs to this
  // page's memory only.
  post({ type: 'select', index: 1, version: drawn.seq, value: '咧', epoch: 1, seq: 3 });
  assert.equal(lastState().commit, '咧');

  // The same code now composes the learned choice.
  post({ type: 'reset', scheme: 'newyale', epoch: 2, seq: 4 });
  type('ne', 2, 5);
  assert.equal(lastState().text, '咧', 'the choice is remembered for this page');

  // `clear` only drops the composition. The learned choice deliberately survives it, because the
  // user is still working in this page.
  post({ type: 'clear', epoch: 3, seq: 6 });
  post({ type: 'reset', scheme: 'newyale', epoch: 4, seq: 7 });
  type('ne', 4, 8);
  assert.equal(lastState().text, '咧', 'clear keeps the learned choice');

  // A live composition plus a pending commit is user text in the Worker too.
  post({ type: 'reset', scheme: 'newyale', epoch: 5, seq: 9 });
  type('nei', 5, 10);
  assert.equal(lastState().raw, 'nei');

  // `forget` is the pagehide operation: it drops the composition, the pending commit, the cached
  // candidates and the learning cache, so the kept Worker holds no user text or preference.
  post({ type: 'forget', epoch: 6, seq: 11 });
  const forgotten = lastState();
  assert.equal(forgotten.raw, '');
  assert.equal(forgotten.text, '');
  assert.equal(forgotten.commit, '');
  assert.deepEqual(forgotten.candidates, []);

  // No reset follows: production sends `forget` on pagehide and pageshow only resets the page's
  // own bookkeeping, so the restored page types straight into the kept Worker. The engine still
  // composes with the scheme it had, but the learned choice is gone.
  type('ne', 7, 12);
  assert.equal(lastState().raw, 'ne', 'the first key after forget starts a fresh composition');
  assert.equal(lastState().text, '呢', 'forget drops the learned choice');
  assert.deepEqual(lastState().candidates.slice(0, 2), ['呢', '咧']);
});
