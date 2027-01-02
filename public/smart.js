// Main-thread client for the SmartCantonese Web Worker.
//
// The worker owns the engine state; this module only serialises operations and reports the state
// snapshots it gets back, so the caller can render. A failed load is reported once and the caller
// falls back to the table-driven modes.
//
// Every operation is tagged with an epoch and a per-operation sequence number, and the worker
// echoes both on the snapshot it sends back. The epoch drops snapshots from before a scheme
// change or a clear: that state belongs to a composition the user abandoned, and letting it
// through would show another scheme's candidates or replay a commit the clear meant to cancel.
// The sequence drops a snapshot that was overtaken by a newer operation, so a slow reply cannot
// roll the composition back under a key the user already typed (and leave the candidate indexes
// pointing at the Worker's older list). A stale snapshot's commit is still delivered, because it
// is a delta in operation order, not state to render.

// The whole load, from creating the worker through downloading, compiling and decompressing, must
// finish inside this window. A slow network, a stuck compile or a decompression that never
// returns otherwise leaves the mode loading forever; the client terminates the worker instead and
// reports a retryable failure, while the table modes stay usable.
export const SMART_INIT_TIMEOUT_MS = 45_000;

export const SMART_SCHEMES = [
  ['newyale', '新耶魯'],
  ['yale', '耶魯'],
  ['sidneylau', '劉錫祥'],
  ['eduhk', '教院'],
  ['jyutping', '粵拼'],
];

const DEFAULT_SCHEME = 'newyale';

export function createSmartClient(options = {}) {
  const onStatus = typeof options.onStatus === 'function' ? options.onStatus : () => {};
  const onReady = typeof options.onReady === 'function' ? options.onReady : () => {};
  const onState = typeof options.onState === 'function' ? options.onState : () => {};
  const onError = typeof options.onError === 'function' ? options.onError : () => {};
  const onModeReady = typeof options.onModeReady === 'function' ? options.onModeReady : () => {};
  const asError = cause => (cause instanceof Error ? cause : new Error(String(cause)));
  const initTimeoutMs = Number.isFinite(options.initTimeoutMs)
    ? options.initTimeoutMs
    : SMART_INIT_TIMEOUT_MS;

  let worker;
  try {
    worker = new Worker(new URL('./smartcantonese.worker.js', import.meta.url));
  } catch (cause) {
    // No worker at all: an old browser, or a policy that blocks it. The client is permanently
    // failed, every operation is a no-op, and the cause is reported once asynchronously so the
    // caller's handlers are already wired when it runs. `error` exposes the same cause
    // synchronously, so a retry can paint the failure instead of a loading state that can never
    // finish.
    const error = asError(cause);
    queueMicrotask(() => onError(error));
    return {
      supported: false,
      failed: true,
      ready: false,
      error,
      scheme: DEFAULT_SCHEME,
      abbreviations: true,
      mode: 'smart',
      english: false,
      modeReady: true,
      pronunciation: false,
      setScheme() {}, setAbbreviations() {}, setMode() {}, setEnglish() {}, setPronunciation() {},
      feed() {}, backspace() {},
      clear() {}, forget() {}, select() {}, commit() {}, dispose() {}, fail() {},
    };
  }

  let ready = false;
  let failed = false;
  let disposed = false;
  let scheme = DEFAULT_SCHEME;
  let requested = DEFAULT_SCHEME;
  // Which composer the Worker should hold: `smart` or `blended` (混). The 混 sidecar is lazy, so
  // `modeReady` stays false until the Worker confirms it has the Cangjie tables.
  let mode = 'smart';
  let requestedMode = 'smart';
  let modeReady = true;
  let cangjieReady = false;
  let english = false;
  // Initial abbreviations (`@CI:`, e.g. `mgs`) together with mixed abbreviations (`dunglc`). The
  // page has one 簡拼 switch for both, and they start on, which is the upstream v1.2.1 default.
  // Toggling only re-decodes, so it must not restart the epoch.
  let abbreviations = true;
  // Lazy-sound tolerance (`n`/`l`, `ng`/null initial), on by default like upstream v1.2.1.
  let fuzzy = true;
  // Jyutping with tone digits under each Cantonese candidate, off by default like upstream.
  // Session-only: it is a view setting, so it holds nothing of the user's input.
  let pronunciation = false;
  let epoch = 0;
  // The sequence of the last operation posted. A snapshot at an older sequence is state the
  // caller has already moved past.
  let sequence = 0;
  // One timer covers every init phase, because only the client knows when the load as a whole has
  // taken too long. The worker's own fetch deadline is a subset of this one.
  let initTimer;
  const clearInitTimer = () => {
    if (initTimer === undefined) return;
    clearTimeout(initTimer);
    initTimer = undefined;
  };

  // Drop the worker and its handlers, so no event already queued on it can do anything after a
  // failure or a dispose.
  const silence = () => {
    worker.onmessage = null;
    worker.onerror = null;
    worker.terminate();
  };

  const fail = cause => {
    if (failed || disposed) return;
    failed = true;
    ready = false;
    clearInitTimer();
    silence();
    onError(asError(cause));
  };

  const post = message => {
    if (!ready || failed || disposed) return null;
    sequence += 1;
    worker.postMessage({ ...message, epoch, seq: sequence });
    return sequence;
  };

  worker.onmessage = event => {
    // A message already queued when the client failed or was disposed still reaches a handler that
    // was captured before the teardown; it must not revive a dead client or report state again.
    if (failed || disposed) return;
    const message = event.data;
    if (message.type === 'status') onStatus(message.phase);
    else if (message.type === 'ready') {
      // Reset the worker onto the scheme and mode the user asked for before announcing readiness,
      // so a keystroke that lands right after `onReady` meets a fresh composition.
      clearInitTimer();
      ready = true;
      scheme = requested;
      mode = requestedMode;
      modeReady = mode === 'smart';
      epoch += 1;
      post({ type: 'reset', mode, scheme, abbreviations, fuzzy, english, pronunciation });
      if (mode === 'blended' && !modeReady) onStatus('cangjie');
      onReady(message);
    } else if (message.type === 'mode-ready') {
      if (message.epoch !== epoch) return;
      cangjieReady = true;
      modeReady = mode === 'smart' || cangjieReady;
      onModeReady({ mode: message.mode });
    } else if (message.type === 'state') {
      // An abandoned epoch is dropped whole, commits included: the clear or scheme change that
      // bumped the epoch cancelled them. Within the live epoch, state older than the latest
      // operation is not rendered, but a commit it carries is still in operation order, so the
      // caller receives that message marked stale.
      if (message.epoch !== epoch) return;
      const stale = message.seq !== sequence;
      if (!stale || message.commit) onState({ ...message, stale });
    } else if (message.type === 'error') fail(new Error(message.message));
  };
  worker.onerror = event => fail(new Error(event.message || '智慧粵語 worker 載入失敗'));

  initTimer = setTimeout(() => {
    const budget = initTimeoutMs % 1000 === 0
      ? `${initTimeoutMs / 1000} 秒`
      : `${initTimeoutMs} 毫秒`;
    fail(new Error(`載入逾時（${budget}）。`));
  }, initTimeoutMs);
  // A browser returns a number; Node returns a timer object. Do not let an idle test client hold
  // the process open, while a real page keeps its pending deadline alive as usual.
  if (typeof initTimer?.unref === 'function') initTimer.unref();

  return {
    supported: true,
    get ready() { return ready; },
    get failed() { return failed; },
    get scheme() { return scheme; },
    get abbreviations() { return abbreviations; },
    get mode() { return mode; },
    get modeReady() { return ready && modeReady; },
    get english() { return english; },
    get pronunciation() { return pronunciation; },
    setScheme(next) {
      if (!SMART_SCHEMES.some(([id]) => id === next)) return;
      requested = next;
      if (!ready) return; // The reset on `ready` picks the request up.
      scheme = next;
      epoch += 1; // Snapshots for the old scheme are stale now.
      post({ type: 'reset', mode, scheme: next, abbreviations, fuzzy, english, pronunciation });
    },
    // Switching to 混 may need the lazily fetched Cangjie sidecar. `modeReady` gates typing until
    // the Worker sends its `mode-ready`, so a key cannot land on a half-built composer.
    setMode(next) {
      if (next !== 'smart' && next !== 'blended') return;
      requestedMode = next;
      if (!ready) return;
      mode = next;
      modeReady = mode === 'smart' || cangjieReady;
      epoch += 1;
      if (!modeReady) onStatus('cangjie');
      post({ type: 'reset', mode, scheme, abbreviations, fuzzy, english, pronunciation });
    },
    setEnglish(next) {
      english = Boolean(next);
      if (!ready) return;
      post({ type: 'english', enabled: english });
    },
    // No epoch change: the worker re-decodes the live composition, so in-flight snapshots still
    // belong to it. Before `ready`, the reset that follows readiness carries the setting.
    setAbbreviations(next) {
      abbreviations = Boolean(next);
      if (!ready) return;
      post({ type: 'abbreviations', enabled: abbreviations });
    },
    // The annotation is recomputed from the candidate list on the next read, so the worker sends
    // a fresh snapshot and the page repaints the live composition.
    setPronunciation(next) {
      pronunciation = Boolean(next);
      if (!ready) return;
      post({ type: 'pronunciation', enabled: pronunciation });
    },
    feed(char) {
      if (!modeReady || typeof char !== 'string' || char.length === 0) return null;
      return post({ type: 'key', cp: char.codePointAt(0) });
    },
    backspace() { post({ type: 'backspace' }); },
    // A key the page did not consume (space, arrows) was inserted by the browser or moved the
    // caret. It ends the adjacency for the 混 bigram boost; the composition itself is kept.
    passthrough() {
      if (!modeReady) return;
      post({ type: 'passthrough' });
    },
    clear() {
      epoch += 1; // Anything still in flight belongs to the composition being dropped.
      post({ type: 'clear' });
    },
    // pagehide drops the whole session, not just the composition: the Worker stays alive for a
    // back/forward-cache restore, so its in-memory learning cache must not keep the user's choices.
    forget() {
      epoch += 1; // Anything still in flight belongs to the page that was forgotten.
      post({ type: 'forget' });
    },
    // `version` is the snapshot sequence the displayed candidate list came from, and `value` is
    // the character the button showed. The worker uses `value` when its table has moved on, so a
    // click can never read an old position against a new list.
    select(index, version, value) {
      if (!modeReady) return null;
      const message = { type: 'select', index };
      if (version !== undefined) message.version = version;
      if (typeof value === 'string') message.value = value;
      return post(message);
    },
    commit(raw = false) { return modeReady ? post({ type: 'commit', raw }) : null; },
    dispose() {
      if (disposed) return;
      disposed = true;
      ready = false;
      clearInitTimer();
      silence();
    },
    fail,
  };
}
