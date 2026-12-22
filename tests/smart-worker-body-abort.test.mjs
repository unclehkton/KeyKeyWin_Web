// A body that fails mid-download must abort its sibling body at once. Reading the two bodies
// one after the other let a hanging wasm body hide a failing lexicon body until the 30s load
// deadline. This test drives the shipped worker with both bodies read in parallel: the lexicon
// body rejects as soon as it is read, and the error must arrive by aborting the hanging wasm body.

import test from 'node:test';
import assert from 'node:assert/strict';

const workerUrl = new URL('../public/smartcantonese.worker.js', import.meta.url);

test('a failed lexicon body aborts a hanging sibling body immediately', async () => {
  const messages = [];
  let wasmBodyStarted = false;
  let siblingBodyAborted = false;

  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = (url, options = {}) => {
    if (String(url).endsWith('.wasm')) {
      return Promise.resolve({
        ok: true,
        status: 200,
        arrayBuffer: () => {
          wasmBodyStarted = true;
          return new Promise((resolve, reject) => {
            options.signal?.addEventListener('abort', () => {
              siblingBodyAborted = true;
              reject(new DOMException('aborted', 'AbortError'));
            });
          });
        },
      });
    }
    return Promise.resolve({
      ok: true,
      status: 200,
      arrayBuffer: async () => { throw new Error('詞庫 body 截斷'); },
    });
  };

  const started = Date.now();
  const fresh = new URL(workerUrl.href);
  fresh.searchParams.set('case', 'body-sibling');
  await import(fresh.href);

  for (let i = 0; i < 100 && !messages.some(message => message.type === 'error'); i++)
    await new Promise(resolve => setTimeout(resolve, 10));

  const error = messages.find(message => message.type === 'error');
  assert.ok(wasmBodyStarted, 'the wasm body read was started in parallel');
  assert.ok(error, `no error arrived: ${JSON.stringify(messages)}`);
  assert.match(error.message, /詞庫下載失敗：詞庫 body 截斷/);
  assert.equal(siblingBodyAborted, true, 'the hanging sibling body was aborted instead of awaited');
  assert.ok(Date.now() - started < 1_000, 'the failure did not wait for the load deadline');
});
