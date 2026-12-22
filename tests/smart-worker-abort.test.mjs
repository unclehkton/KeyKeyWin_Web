// A failed response must abort its sibling at once. The old loader checked both responses only
// after Promise.all resolved, so a 404 on one file waited for a hanging request on the other
// before the page could fall back. This test drives the shipped worker with one stubbed 404 and
// one request that never settles; the error must arrive by aborting the hanging request.

import test from 'node:test';
import assert from 'node:assert/strict';

const workerUrl = new URL('../public/smartcantonese.worker.js', import.meta.url);

test('a 404 aborts a hanging sibling request immediately', async () => {
  const messages = [];
  let hangingRequestStarted = false;
  let siblingAborted = false;

  globalThis.self = { postMessage: message => messages.push(message) };
  globalThis.fetch = (url, options = {}) => {
    if (String(url).endsWith('.wasm')) {
      hangingRequestStarted = true;
      return new Promise((resolve, reject) => {
        options.signal?.addEventListener('abort', () => {
          siblingAborted = true;
          reject(new DOMException('aborted', 'AbortError'));
        });
      });
    }
    return Promise.resolve({ ok: false, status: 404, arrayBuffer: async () => new ArrayBuffer(0) });
  };

  const fresh = new URL(workerUrl.href);
  fresh.searchParams.set('case', '404-sibling');
  await import(fresh.href);

  for (let i = 0; i < 100 && !messages.some(message => message.type === 'error'); i++)
    await new Promise(resolve => setTimeout(resolve, 10));

  const error = messages.find(message => message.type === 'error');
  assert.ok(hangingRequestStarted, 'the hanging wasm request was started');
  assert.ok(error, `no error arrived: ${JSON.stringify(messages)}`);
  assert.match(error.message, /詞庫下載失敗：HTTP 404/);
  assert.equal(siblingAborted, true, 'the hanging sibling was aborted instead of awaited');
});
