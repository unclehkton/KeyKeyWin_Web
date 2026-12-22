// A candidate click can outlive the table it was drawn from: a Worker snapshot lands while the
// finger is still on the button, leaving the old list on screen. The click then carries the drawn
// list's version and the character its button showed; the worker must resolve that character
// against the table it actually holds, not read the old position against the new table.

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

test('a select from an older candidate list commits the character the button showed', async () => {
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
  const type = (text, seq, epoch = 1) => {
    for (const char of text) post({ type: 'key', cp: char.codePointAt(0), epoch, seq });
  };

  post({ type: 'reset', scheme: 'newyale', epoch: 1, seq: 1 });
  type('ne', 2);
  const drawn = lastState();
  const shown = drawn.candidates[0];
  assert.equal(shown, '呢');
  assert.equal(drawn.candidates[1], '咧');

  // The worker moves on to the "nei" table while the drawn list is still on screen: position 0
  // now holds 你, so a plain index would commit the wrong character.
  type('i', 3);
  const moved = lastState();
  assert.equal(moved.candidates[0], '你');

  // The click carries the drawn version and the character its button showed. The worker resolves
  // that character in the table it actually holds, and commits 呢 rather than 你.
  post({ type: 'select', index: 0, version: drawn.seq, value: shown, epoch: 1, seq: 4 });
  const selected = lastState();
  assert.equal(selected.commit, '呢', 'the shown character is committed');
  assert.equal(selected.raw, '', 'the composition is spent');
  assert.deepEqual(selected.candidates, []);

  // A click on the current list still selects by position.
  post({ type: 'reset', scheme: 'newyale', epoch: 4, seq: 8 });
  type('nei', 9, 4);
  post({ type: 'select', index: 1, version: 9, value: '呢', epoch: 4, seq: 10 });
  assert.equal(lastState().commit, '呢');

  // If the shown character is no longer anywhere in the new table, it is still the character the
  // user chose, so it is committed directly instead of whatever now sits at the old position.
  post({ type: 'reset', scheme: 'newyale', epoch: 5, seq: 11 });
  type('nei', 12, 5);
  post({ type: 'select', index: 0, version: 5, value: '貓', epoch: 5, seq: 13 });
  const fallback = messages.filter(message => message.type === 'state').at(-1);
  assert.equal(fallback.commit, '貓');
  assert.equal(fallback.raw, '');
});
