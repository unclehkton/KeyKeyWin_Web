// The worker must apply the experimental initial-abbreviation switch the page sends: off is the
// desktop baseline, on exposes the `@CI:` phrases, and a live toggle re-decodes the composition
// that is already being typed without asking the user to retype it.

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

test('the worker honours the abbreviation switch and re-decodes on a live toggle', async () => {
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
  const type = (text, seq = 1, epoch = 1) => {
    for (const char of text) post({ type: 'key', cp: char.codePointAt(0), epoch, seq });
    return lastState();
  };
  const top = state => state.candidates.slice(0, 5);

  // The worker's own default is the page default: on.
  post({ type: 'reset', scheme: 'newyale', epoch: 1, seq: 1 });
  assert.ok(top(type('mgs', 2)).includes('唔該晒'), 'the worker starts with abbreviations on');

  // The desktop baseline is off, and the worker forwards that to the engine.
  post({ type: 'reset', scheme: 'newyale', abbreviations: false, epoch: 2, seq: 1 });
  const off = type('mgs', 2, 2);
  assert.ok(!top(off).includes('唔該晒'), 'abbreviations off must not produce the phrase');
  assert.deepEqual(top(off), ['唔', '五', '吳', '吾', '毋']);

  post({ type: 'reset', scheme: 'newyale', abbreviations: true, epoch: 3, seq: 1 });
  assert.ok(top(type('mgs', 2, 3)).includes('唔該晒'), 'the enabled reset reaches the engine');

  // A live toggle re-decodes the composition held by the engine; no key follows it.
  post({ type: 'reset', scheme: 'newyale', abbreviations: false, epoch: 4, seq: 1 });
  const liveOff = type('gdw', 2, 4);
  assert.ok(!top(liveOff).includes('廣東話'));
  post({ type: 'abbreviations', enabled: true, epoch: 4, seq: 3 });
  const liveOn = lastState();
  assert.ok(top(liveOn).includes('廣東話'), 'the toggle re-decoded the live composition');
  assert.equal(liveOn.raw, 'gdw');
  assert.equal(liveOn.text, '廣東話');
  assert.equal(liveOn.commit, '', 'switching the setting is not a commit');

  post({ type: 'abbreviations', enabled: false, epoch: 4, seq: 4 });
  assert.deepEqual(top(lastState()), top(liveOff), 'switching back restores the off list');

  // Full-spelling input is identical either way.
  post({ type: 'reset', scheme: 'newyale', abbreviations: false, epoch: 5, seq: 1 });
  const fullOff = type('neihou', 2, 5);
  post({ type: 'reset', scheme: 'newyale', abbreviations: true, epoch: 6, seq: 1 });
  const fullOn = type('neihou', 2, 6);
  assert.deepEqual(top(fullOn), top(fullOff));
  assert.equal(fullOn.text, '你好');
});
