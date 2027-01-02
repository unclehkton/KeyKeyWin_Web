// The worker must apply the abbreviation switch the page sends. The page's one 簡拼 switch drives
// the upstream initial abbreviations (`@CI:`, e.g. `mgs`) and mixed abbreviations (`dunglc`)
// together. Off is the v1.1.3 baseline, and a live toggle re-decodes the composition that is
// already being typed without asking the user to retype it. A reset carries lazy-sound tolerance
// as its own flag, and the pronunciation switch adds the Jyutping reading to Cantonese candidates.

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

  // Lazy-sound tolerance also starts on, the page default, before any reset names it.
  post({ type: 'reset', scheme: 'jyutping', epoch: 90, seq: 1 });
  assert.ok(top(type('neisi', 2, 90)).includes('利是'), 'the worker starts with lazy-sound tolerance on');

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

  // The same switch drives the mixed abbreviations: a phrase tail typed with initials.
  post({ type: 'reset', scheme: 'newyale', abbreviations: false, epoch: 7, seq: 1 });
  const mixedOff = type('dunglc', 2, 7);
  assert.ok(!top(mixedOff).includes('凍檸茶'));
  post({ type: 'abbreviations', enabled: true, epoch: 7, seq: 3 });
  assert.ok(top(lastState()).includes('凍檸茶'));
  assert.equal(lastState().raw, 'dunglc');
  post({ type: 'abbreviations', enabled: false, epoch: 7, seq: 4 });
  assert.deepEqual(top(lastState()), top(mixedOff));

  // A reset carries lazy-sound tolerance on its own, and a reset that leaves it out keeps it.
  // The switch starts on, so turn it off before the reset that leaves the flag out.
  post({ type: 'reset', scheme: 'jyutping', abbreviations: false, fuzzy: false, epoch: 8, seq: 1 });
  assert.ok(!top(type('neisi', 2, 8)).includes('利是'), 'the disabled reset reaches the engine');
  post({ type: 'reset', scheme: 'jyutping', abbreviations: false, epoch: 9, seq: 1 });
  assert.ok(!top(type('neisi', 2, 9)).includes('利是'), 'the reset kept lazy-sound tolerance off');
  post({ type: 'reset', scheme: 'jyutping', abbreviations: false, fuzzy: true, epoch: 10, seq: 1 });
  assert.ok(top(type('neisi', 2, 10)).includes('利是'), 'the enabled reset re-enables it');

  // The pronunciation switch reaches the engine and leaves the candidates as they are.
  post({ type: 'reset', scheme: 'jyutping', abbreviations: false, fuzzy: false, epoch: 11, seq: 1 });
  const plain = type('neihou', 2, 11);
  assert.deepEqual(plain.annotations, plain.candidates.map(() => ''));
  post({ type: 'pronunciation', enabled: true, epoch: 11, seq: 10 });
  const reading = lastState();
  assert.deepEqual(reading.candidates, plain.candidates);
  assert.equal(reading.annotations[0], 'nei5 hou2');
  post({ type: 'pronunciation', enabled: false, epoch: 11, seq: 11 });
  assert.deepEqual(lastState().annotations, plain.annotations);

  // A reset that leaves the pronunciation flag out keeps the switch as it is.
  post({ type: 'pronunciation', enabled: true, epoch: 12, seq: 1 });
  post({ type: 'reset', scheme: 'jyutping', epoch: 13, seq: 1 });
  const kept = type('neihou', 2, 13);
  assert.equal(kept.annotations[0], 'nei5 hou2', 'the reset kept the pronunciation on');
  post({ type: 'pronunciation', enabled: false, epoch: 13, seq: 3 });
  post({ type: 'reset', scheme: 'newyale', pronunciation: true, epoch: 14, seq: 1 });
  assert.equal(type('neihou', 2, 14).annotations[0], 'nei5 hou2', 'the reset applies the flag it carries');
  post({ type: 'reset', scheme: 'newyale', pronunciation: false, epoch: 15, seq: 1 });
  const offAgain = type('neihou', 2, 15);
  assert.ok(offAgain.annotations.length > 0);
  assert.deepEqual(offAgain.annotations, offAgain.candidates.map(() => ''));
});
