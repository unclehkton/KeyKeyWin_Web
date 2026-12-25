// Tests for the main-thread SmartCantonese client (public/smart.js): the epoch and per-operation
// sequence that keep a stale snapshot from landing after a scheme change, a clear, or a newer
// keystroke, the one-shot failure lifecycle, and the shape of the no-worker fallback. A fake
// Worker stands in for the real one, so the whole message protocol is exercised without a browser.

import test from 'node:test';
import assert from 'node:assert/strict';

import { createSmartClient, SMART_INIT_TIMEOUT_MS } from '../public/smart.js';

class FakeWorker {
  constructor(url) {
    this.url = url;
    this.posted = [];
    this.onmessage = null;
    this.onerror = null;
    this.terminated = false;
    FakeWorker.last = this;
  }
  postMessage(message) { this.posted.push(message); }
  terminate() { this.terminated = true; }
}

// A worker message from the loader: the client answers with the initial reset.
const announceReady = worker => worker.onmessage({ data: { type: 'ready', info: {}, timings: {} } });

const snapshot = overrides => ({
  type: 'state', epoch: undefined, seq: undefined, raw: '', text: '', preedit: '',
  incomplete: false, candidates: [], commit: '', ...overrides,
});

test('the client resolves the worker against its own module URL', () => {
  globalThis.Worker = FakeWorker;
  createSmartClient();
  const worker = FakeWorker.last;
  assert.ok(worker.url instanceof URL, 'the worker is constructed from a URL');
  assert.ok(worker.url.pathname.endsWith('/public/smartcantonese.worker.js'),
    `unexpected worker URL: ${worker.url}`);
});

test('a snapshot from an abandoned epoch never reaches the caller', () => {
  globalThis.Worker = FakeWorker;
  const seen = [];
  const client = createSmartClient({ onState: message => seen.push(message) });
  const worker = FakeWorker.last;
  announceReady(worker);

  // Readiness posts the initial reset before anything else, on the first epoch and sequence.
  const reset = worker.posted.at(-1);
  assert.equal(reset.type, 'reset');
  assert.equal(reset.scheme, 'newyale');
  assert.equal(reset.abbreviations, true, 'the page defaults initial abbreviations on');
  assert.equal(typeof reset.epoch, 'number');
  assert.equal(reset.seq, 1);

  client.feed('n');
  const key = worker.posted.at(-1);
  assert.equal(key.type, 'key');
  assert.equal(key.cp, 'n'.codePointAt(0));
  assert.equal(key.epoch, reset.epoch);
  assert.equal(key.seq, reset.seq + 1);

  client.feed('e');
  const newest = worker.posted.at(-1);
  assert.equal(newest.seq, key.seq + 1);

  // The n snapshot was overtaken by e before it arrived: its state must not roll the composition
  // back under the newer key (the candidate indexes would then belong to the Worker's newer list).
  worker.onmessage({ data: snapshot({ epoch: key.epoch, seq: key.seq, text: 'n' }) });
  assert.equal(seen.length, 0, 'state older than the latest operation is dropped');

  // Its commit, however, is a delta in operation order, not state to render, so it still lands.
  worker.onmessage({ data: snapshot({ epoch: key.epoch, seq: key.seq, commit: '甲' }) });
  assert.equal(seen.length, 1);
  assert.equal(seen[0].stale, true, 'the caller can tell it is a commit-only stale reply');
  assert.equal(seen[0].commit, '甲');

  // A snapshot for the latest operation is delivered and adopts its state; one with no epoch at
  // all is not, even if its sequence matches.
  worker.onmessage({ data: snapshot({ epoch: newest.epoch, seq: newest.seq, text: '你' }) });
  assert.equal(seen.length, 2);
  assert.equal(seen.at(-1).stale, false);
  assert.equal(seen.at(-1).text, '你');
  worker.onmessage({ data: snapshot({ seq: newest.seq, text: '無 epoch' }) });
  assert.equal(seen.length, 2, 'a snapshot without the client epoch is dropped');

  // Switching scheme advances the epoch and the sequence...
  client.setScheme('jyutping');
  const second = worker.posted.at(-1);
  assert.equal(second.type, 'reset');
  assert.equal(second.scheme, 'jyutping');
  assert.ok(second.epoch > key.epoch, 'setScheme advances the epoch');
  assert.ok(second.seq > newest.seq, 'setScheme advances the sequence');

  // ...so the snapshot still crossing the wire is dropped, ghost commit and all.
  worker.onmessage({ data: snapshot({ epoch: key.epoch, seq: key.seq, text: '舊 scheme', commit: '幽靈' }) });
  assert.equal(seen.length, 2, 'a stale-epoch snapshot is dropped');
  worker.onmessage({ data: snapshot({ epoch: second.epoch, seq: second.seq, text: '你好' }) });
  assert.equal(seen.length, 3);
  assert.equal(seen.at(-1).text, '你好');
});

test('clear advances the epoch, so an in-flight commit cannot land after it', () => {
  globalThis.Worker = FakeWorker;
  const seen = [];
  const client = createSmartClient({ onState: message => seen.push(message) });
  const worker = FakeWorker.last;
  announceReady(worker);

  client.commit();
  const commit = worker.posted.at(-1);
  assert.equal(commit.type, 'commit');

  client.clear();
  const cleared = worker.posted.at(-1);
  assert.equal(cleared.type, 'clear');
  assert.ok(cleared.epoch > commit.epoch, 'clear advances the epoch');
  assert.ok(cleared.seq > commit.seq, 'clear advances the sequence');

  // The commit's reply arrives stale: it must not reach the caller.
  worker.onmessage({ data: snapshot({ epoch: commit.epoch, seq: commit.seq, text: '鬼', commit: '鬼' }) });
  assert.equal(seen.length, 0, 'the cancelled commit is dropped');
  worker.onmessage({ data: snapshot({ epoch: cleared.epoch, seq: cleared.seq }) });
  assert.equal(seen.length, 1, 'the clear snapshot is delivered');
});

test('forget advances the epoch like clear and asks the worker to drop its session', () => {
  globalThis.Worker = FakeWorker;
  const seen = [];
  const client = createSmartClient({ onState: message => seen.push(message) });
  const worker = FakeWorker.last;
  announceReady(worker);

  client.feed('n');
  const key = worker.posted.at(-1);
  client.forget();
  const forgotten = worker.posted.at(-1);
  assert.equal(forgotten.type, 'forget');
  assert.ok(forgotten.epoch > key.epoch, 'forget advances the epoch');
  assert.ok(forgotten.seq > key.seq, 'forget advances the sequence');

  // Anything still crossing the wire belongs to the page that was forgotten.
  worker.onmessage({ data: snapshot({ epoch: key.epoch, seq: key.seq, text: '你', commit: '你' }) });
  assert.equal(seen.length, 0, 'the abandoned keystroke is dropped');
  worker.onmessage({ data: snapshot({ epoch: forgotten.epoch, seq: forgotten.seq }) });
  assert.equal(seen.length, 1, 'the forget snapshot is delivered');
});

test('an empty feed is ignored', () => {
  globalThis.Worker = FakeWorker;
  const client = createSmartClient();
  const worker = FakeWorker.last;
  announceReady(worker);
  const posted = worker.posted.length;
  client.feed('');
  assert.equal(worker.posted.length, posted, 'feed("") posts nothing');
});

test('fail() fires once, tears the worker down, and silences it', () => {
  globalThis.Worker = FakeWorker;
  const errors = [];
  const client = createSmartClient({ onError: error => errors.push(error) });
  const worker = FakeWorker.last;
  announceReady(worker);
  assert.equal(client.ready, true);

  const onerror = worker.onerror;
  onerror({ message: 'boom' });
  assert.equal(errors.length, 1);
  assert.equal(errors[0].message, 'boom');
  assert.equal(client.failed, true);
  assert.equal(client.ready, false);
  assert.equal(worker.terminated, true, 'the worker is terminated');
  assert.equal(worker.onmessage, null, 'the message handler is silenced');
  assert.equal(worker.onerror, null, 'the error handler is silenced');

  // Any later path into fail() is idempotent: no second report, no second teardown.
  onerror({ message: 'again' });
  client.fail(new Error('late'));
  assert.equal(errors.length, 1);

  // Nothing can be posted once the client has failed.
  const posted = worker.posted.length;
  client.feed('a');
  client.backspace();
  client.clear();
  client.commit();
  assert.equal(worker.posted.length, posted, 'a failed client posts nothing');
});

test('a message queued before a teardown cannot revive a failed or disposed client', () => {
  for (const teardown of ['fail', 'dispose']) {
    globalThis.Worker = FakeWorker;
    const statuses = [];
    const states = [];
    const client = createSmartClient({
      onStatus: phase => statuses.push(phase),
      onState: message => states.push(message),
    });
    const worker = FakeWorker.last;
    announceReady(worker);
    const reset = worker.posted.at(-1);
    // An event already queued keeps the handler it was queued against, even after the teardown.
    const handler = worker.onmessage;
    if (teardown === 'fail') client.fail(new Error('boom'));
    else client.dispose();

    handler({ data: { type: 'status', phase: 'download' } });
    handler({ data: snapshot({ epoch: reset.epoch, seq: reset.seq, text: '遲到' }) });
    handler({ data: { type: 'error', message: 'late' } });
    assert.deepEqual(statuses, [], `${teardown}: no status may arrive after the teardown`);
    assert.deepEqual(states, [], `${teardown}: no snapshot may arrive after the teardown`);
  }
});

test('an error message from the worker fails the client through the same path', () => {
  globalThis.Worker = FakeWorker;
  const errors = [];
  const client = createSmartClient({ onError: error => errors.push(error) });
  const worker = FakeWorker.last;
  announceReady(worker);
  worker.onmessage({ data: { type: 'error', message: '詞庫載入失敗' } });
  assert.equal(errors.length, 1);
  assert.equal(errors[0].message, '詞庫載入失敗');
  assert.equal(client.failed, true);
  assert.equal(client.ready, false);
  assert.equal(worker.terminated, true);
});

test('the whole load has a 45s deadline that terminates a hanging worker', async () => {
  globalThis.Worker = FakeWorker;
  assert.equal(SMART_INIT_TIMEOUT_MS, 45_000);
  const errors = [];
  const states = [];
  const client = createSmartClient({
    initTimeoutMs: 25,
    onError: error => errors.push(error),
    onState: message => states.push(message),
  });
  const worker = FakeWorker.last;
  assert.equal(client.failed, false, 'the client starts loading');

  await new Promise(resolve => setTimeout(resolve, 80));

  assert.equal(client.failed, true, 'a load that misses the deadline enters the failure state');
  assert.equal(client.ready, false);
  assert.equal(worker.terminated, true, 'the hanging worker is terminated');
  assert.equal(worker.onmessage, null, 'its handlers are silenced');
  assert.equal(worker.onerror, null);
  assert.equal(errors.length, 1, 'the timeout is reported exactly once');
  assert.match(errors[0].message, /逾時/);
  assert.equal(states.length, 0);

  // The dead client posts nothing, so the page can fall back to a table mode.
  const posted = worker.posted.length;
  client.feed('a');
  client.commit();
  assert.equal(worker.posted.length, posted);
});

test('a load that finishes inside the deadline is not failed later', async () => {
  globalThis.Worker = FakeWorker;
  const errors = [];
  const client = createSmartClient({ initTimeoutMs: 25, onError: error => errors.push(error) });
  const worker = FakeWorker.last;
  announceReady(worker);

  await new Promise(resolve => setTimeout(resolve, 80));

  assert.equal(client.failed, false, 'the deadline is cleared by readiness');
  assert.equal(client.ready, true);
  assert.equal(worker.terminated, false);
  assert.equal(errors.length, 0);
});

test('dispose() stops the client and clears readiness', () => {
  globalThis.Worker = FakeWorker;
  const client = createSmartClient();
  const worker = FakeWorker.last;
  announceReady(worker);
  assert.equal(client.ready, true);

  client.dispose();
  assert.equal(client.ready, false);
  assert.equal(worker.terminated, true);
  assert.equal(worker.onmessage, null);
  const posted = worker.posted.length;
  client.feed('a');
  assert.equal(worker.posted.length, posted, 'a disposed client posts nothing');
});

test('the abbreviation switch defaults on and reaches the worker without abandoning the composition', () => {
  globalThis.Worker = FakeWorker;
  const client = createSmartClient();
  const worker = FakeWorker.last;
  assert.equal(client.abbreviations, true);

  // A change made before the engine is ready is kept for the reset that follows readiness.
  client.setAbbreviations(false);
  assert.equal(client.abbreviations, false);
  assert.equal(worker.posted.length, 0, 'nothing is posted before the client is ready');
  announceReady(worker);
  const reset = worker.posted.at(-1);
  assert.equal(reset.type, 'reset');
  assert.equal(reset.abbreviations, false, 'the readiness reset carries the requested switch');

  // A live change posts the switch and keeps the epoch: the composition continues, it is only
  // re-decoded, so nothing in flight belongs to an abandoned state.
  client.setAbbreviations(true);
  const message = worker.posted.at(-1);
  assert.equal(message.type, 'abbreviations');
  assert.equal(message.enabled, true);
  assert.equal(message.epoch, reset.epoch, 'toggling must not advance the epoch');
  assert.equal(message.seq, reset.seq + 1);

  // A scheme change keeps the switch and still restarts the epoch.
  client.setAbbreviations(false);
  client.setScheme('jyutping');
  const next = worker.posted.at(-1);
  assert.equal(next.type, 'reset');
  assert.equal(next.scheme, 'jyutping');
  assert.equal(next.abbreviations, false);
  assert.ok(next.epoch > reset.epoch);

  // A failed client cannot post, but its local switch stays readable.
  client.fail(new Error('boom'));
  const posted = worker.posted.length;
  client.setAbbreviations(true);
  assert.equal(worker.posted.length, posted);
  assert.equal(client.abbreviations, true);
});

test('a missing Worker yields an already-failed fallback that reports once', async () => {
  globalThis.Worker = class { constructor() { throw new Error('Worker 唔支援'); } };
  const errors = [];
  const client = createSmartClient({ onError: error => errors.push(error) });

  assert.equal(client.supported, false);
  assert.equal(client.failed, true, 'the fallback is failed from the start');
  assert.equal(client.ready, false);
  assert.equal(client.scheme, 'newyale');
  assert.equal(client.abbreviations, true);
  for (const name of ['setScheme', 'setAbbreviations', 'feed', 'backspace', 'clear', 'forget', 'select', 'commit', 'dispose', 'fail'])
    assert.equal(typeof client[name], 'function', `the fallback needs ${name}()`);

  // Every operation is a harmless no-op, and the report is asynchronous.
  client.feed('a');
  client.setScheme('jyutping');
  client.setAbbreviations(false);
  client.clear();
  client.forget();
  client.dispose();
  client.fail();
  assert.equal(errors.length, 0, 'the cause is reported asynchronously, not during construction');

  await Promise.resolve();
  assert.equal(errors.length, 1);
  assert.equal(errors[0].message, 'Worker 唔支援');

  // Calling fail() again, directly, still reports only once.
  client.fail();
  await Promise.resolve();
  assert.equal(errors.length, 1, 'the fallback reports exactly once');
});
