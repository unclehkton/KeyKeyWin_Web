// A host that forbids WebAssembly compilation (a locked-down policy, Safari 15) must fail before
// the worker downloads the multi-megabyte lexicon. This lives in its own file because it has to
// stub WebAssembly.compile before the worker module is evaluated, and the worker file loads once
// per process.

import test from 'node:test';
import assert from 'node:assert/strict';

const workerUrl = new URL('../public/smartcantonese.worker.js', import.meta.url);

test('a host that refuses wasm compilation fails before any download', async () => {
  const messages = [];
  const fetches = [];
  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = async url => {
    fetches.push(url);
    throw new Error('fetch must not run');
  };
  WebAssembly.compile = () => { throw new TypeError('wasm compilation blocked'); };

  await import(workerUrl.href);
  for (let i = 0; i < 200 && !messages.some(message => message.type === 'error'); i++)
    await new Promise(resolve => setTimeout(resolve, 10));

  const error = messages.find(message => message.type === 'error');
  assert.ok(error, 'the failure is reported');
  assert.equal(error.message, 'wasm compilation blocked');
  assert.deepEqual(fetches, [], 'nothing is downloaded when compilation is refused');
  assert.equal(messages[0].phase, 'fetch', 'the fetch phase is announced first');
});
