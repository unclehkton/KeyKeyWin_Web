import { loadCinFile } from './import.js';
import { createIndex, hasPrefix, pageDirectionForKey, queryCandidates, step } from './core.js';
import { createSessionLearning } from './session.js';
import { createSmartClient, SMART_SCHEMES } from './smart.js';
import {
  interpretCodeInput, createTapGuard, settleDeferredInput,
  compositionStart, compositionConsume, compositionEnd, compositionSettle, IDLE_COMPOSITION,
} from './code-input.js';
import { emptyMessages, smartFailureStatus, smartMessages } from './messages.js';

const modes = [
  ['smart', '智慧粵語'], ['blended', '混'], ['newyale', '新耶魯'], ['relaxhk', '鬆馳耶魯'],
];
// SmartCantonese and 混 run in the same Worker; the two table modes decode in this thread.
const engineMode = id => id === 'smart' || id === 'blended';
const $ = id => document.getElementById(id);
const editor = $('editor');
const code = $('code');
const candidatesElement = $('candidates');
const readingElement = $('reading');
// Session-only minor learning: counts live in this page's memory and reset on reload.
// Nothing is stored on the device, so a shared computer keeps no trace.
const learning = createSessionLearning();
const cache = new Map();
let mode = 'smart';
let index = null;
let state = { composition: '', page: 0 };
let request = 0;
// Bumped when the page is hidden, so an import still reading its file cannot add a custom table
// back to a page that has already forgotten one.
let pageGeneration = 0;
// True between pagehide and pageshow. A hidden page must not paint again, so a late Worker reply,
// table fetch or IME event cannot restore what pagehide cleared.
let pageHidden = false;
let feedbackTimer;
let lastInput = editor;
// The opt-in English translation switch is session-only and starts off, matching upstream's
// default. `englishMap` is the static `@E:` map the table modes reuse; it holds published words,
// never the user's input. Blended mode and SmartCantonese ask the Worker instead.
let englishOn = false;
let englishMap = null;
let englishLoading = null;
// Identifies the latest switch request, so a slow `english.json` fetch cannot apply a setting the
// user already turned off (or that pagehide cleared).
let englishRequest = 0;
// The Jyutping annotation on 智慧粵語 candidates. Off by default like upstream, for this page
// only, and never stored: it shows published readings, never what the user typed.
let pronunciationOn = false;

// The table modes' 英譯 layer. Loaded only when the switch is on; the payload is the published
// `@E:` map, so it is safe to keep for the page's lifetime and never contains user input.
function loadEnglishMap() {
  if (englishMap) return Promise.resolve(englishMap);
  if (!englishLoading) {
    englishLoading = (async () => {
      const response = await fetch('./data/english.json');
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const data = await response.json();
      if (!data?.map || typeof data.map !== 'object') throw new Error('英譯對照格式無效');
      englishMap = data.map;
      return englishMap;
    })().finally(() => { englishLoading = null; });
  }
  return englishLoading;
}
function englishTableCandidates(code, primary) {
  // Exact words are the switch's purpose, including one-letter ones (`i` → 我), so the exact
  // lookup runs for any code. Only the prefix expansion needs a length floor and an empty table:
  // a one- or two-letter prefix would otherwise flood the list with every word that starts so.
  if (!englishOn || !englishMap || !/^[a-z]+$/.test(code)) return { exact: [], prefix: [] };
  const primaryEmpty = primary.length === 0;
  const seen = new Set(primary.map(candidate => candidate.value));
  const exact = [];
  const prefix = [];
  const push = (list, value, annotation, key) => {
    if (seen.has(value)) return;
    seen.add(value);
    list.push({ key, value, annotation, english: true });
  };
  // `englishMap` is a plain JSON object, so `englishMap[code]` also answers inherited names such
  // as `constructor` with a function; iterating that would throw while the table mode renders.
  const exactValues = Object.hasOwn(englishMap, code) ? englishMap[code] : [];
  for (const value of exactValues) push(exact, value, `${code} · 英譯`, `@E:${code}`);
  if (primaryEmpty && code.length >= 2) {
    for (const key of Object.keys(englishMap)) {
      if (prefix.length >= 24) break;
      if (key === code || !key.startsWith(code)) continue;
      for (const value of englishMap[key]) {
        push(prefix, value, `${key} · 英譯`, `@E:${key}`);
        if (prefix.length >= 24) break;
      }
    }
    push(prefix, code, 'EN', `@EN:${code}`);
  }
  return { exact, prefix };
}

// SmartCantonese runs in a Web Worker: the wasm module decompresses the lexicon in its own memory
// and decodes every keystroke there, so the main thread only moves DOM nodes. `smartState` mirrors
// the last snapshot the worker sent and `state.composition` mirrors the romanisation being
// composed, so a delta typed into the code field can be applied exactly once.
const SMART_STATUS = {
  fetch: '下載智慧粵語引擎…',
  download: '下載智慧粵語詞庫…',
  compile: '編譯智慧粵語引擎…',
  decompress: '解壓智慧粵語詞庫…',
  cangjie: '下載混模式碼表…',
};
let smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
// The readings of the text the user just committed, in the live scheme. Derived from the commit,
// never stored: a new composition, a mode switch, a clear or pagehide drops it.
let readingHint = '';
// The candidate list as it is actually painted: the snapshot sequence it came from and the full
// list. A Worker reply can land while a finger holds a button, updating smartState without a
// render; a click or digit must then refer to what the user can see, not to the newer unseen list.
let rendered = { version: null, candidates: [] };
let smartFailed = null;
// Printable keys pressed while a SmartCantonese commit is in flight, in the order they were
// pressed. Each entry waits for the sequence of the commit it must follow, so the commit's text
// lands first and its punctuation follows it, even when a second commit is already in flight:
// "!" then "?" after a composition reads "你!?" rather than the punctuation racing ahead.
let afterCommit = [];
// The sequence of the latest key posted but not yet answered. In 混 a digit typed while that reply
// is still in flight belongs to the token being typed (an email or a number), not to a candidate
// list that has not caught up; a digit pressed after the list lands still selects from it.
let lastKeySeq = null;
// The sequence of the latest commit posted but not yet answered. Text pressed while it is in
// flight queues behind that commit instead of inserting into the editor ahead of it.
let pendingCommit = null;
// The sequence of a select posted but not yet answered. A select spends the composition at once,
// so a second digit inside this window is not a new selection and must be dropped.
let pendingSelect = null;
// The code field text a candidate tap or digit selection already spent. A mobile IME can restore
// that text (often with a trailing space) after the click; without this latch the restored text
// would be diffed against the empty composition and fed back into the engine.
let spentField = null;
let spentFieldTimer;
// A Worker snapshot arrived while a finger was holding a candidate button. The snapshot is
// already applied to the state, but rebuilding the list now would replace the button under the
// finger before its click lands, so the render waits for the tap to finish.
let smartRenderPending = false;
const smartHandlers = {
  onStatus(phase) {
    // A hidden page stays as pagehide left it; pageshow repaints from the live state.
    if (!pageHidden && engineMode(mode)) $('loading').textContent = SMART_STATUS[phase] ?? '載入智慧粵語／混…';
  },
  onReady() {
    smartFailed = null;
    if (pageHidden) return;
    $('smart-retry').hidden = true;
    if (engineMode(mode)) {
      if (mode === 'blended' && !smart.modeReady) showLoading();
      else $('loading').textContent = '';
      renderSmart();
    }
  },
  onModeReady() {
    if (pageHidden || !engineMode(mode)) return;
    $('loading').textContent = '';
    // A code typed into the field while the sidecar downloaded is still there; feed it before
    // the repaint diffs the field against the engine's empty composition and clears it.
    updateSmartCode();
    renderSmart();
  },
  onState: applySmartState,
  onError(error) {
    reportSmartFailure(error?.message);
  },
};
// A trapped or unloadable engine cannot be trusted, so drop the composition and candidates it left
// behind: keeping them would show stale text and let a click select from a dead list. The reason
// reaches both the status line and the candidate area. A worker can report an empty message, so an
// empty reason becomes a readable one instead of leaving a colon hanging.
function reportSmartFailure(reason) {
  smartFailed = String(reason ?? '').trim() || '未知錯誤';
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  // Remember the failure, but paint nothing into a page that is already hidden: pageshow shows it
  // from the same state.
  if (pageHidden) return;
  if (engineMode(mode)) {
    state = { composition: '', page: 0 };
    readingHint = '';
    afterCommit = [];
    pendingCommit = null;
    pendingSelect = null;
    clearSpentField();
    consumeCodeField();
    $('loading').textContent = smartFailureStatus(smartFailed);
    $('smart-retry').hidden = false;
    render();
  }
}
let smart = createSmartClient(smartHandlers);

// The worker is discarded on any failure, including the init deadline, so a retry must build a
// new client. Keep the scheme and abbreviation choices the page is showing across the retry.
function retrySmart() {
  if (!smart.failed) return;
  smart.dispose();
  smartFailed = null;
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  state = { composition: '', page: 0 };
  readingHint = '';
  afterCommit = [];
  pendingCommit = null;
  pendingSelect = null;
  clearSpentField();
  consumeCodeField();
  // Replace the dead client before anything renders: the loading line and the candidate area must
  // come from the replacement, never from the client that just failed.
  const next = createSmartClient(smartHandlers);
  smart = next;
  next.setScheme(schemeSelect.value);
  next.setAbbreviations(abbrevToggle.checked);
  next.setMode(mode);
  next.setEnglish(englishOn);
  next.setPronunciation(pronunciationOn);
  if (!next.supported) {
    // No Worker can be built, so there is nothing that could finish loading. Paint the failure and
    // its retry now; the client repeats the same report on a microtask.
    reportSmartFailure(next.error?.message);
    return;
  }
  $('smart-retry').hidden = true;
  if (engineMode(mode)) {
    showLoading();
    render();
  }
}
$('smart-retry').addEventListener('click', retrySmart);

// The code field's IME bookkeeping (see code-input.js): `composing` is true while the IME owns
// the field, and `stale` is the latch that swallows the late events of a composition that a
// candidate tap, a mode switch or a clear already consumed.
let ime = IDLE_COMPOSITION;
// The latch outlives compositionend, because the commit's input can arrive after it, so a short
// timer spends the latch when that input never comes. The window only has to cover the gap
// between compositionend and the input it owes, which is normally the same task.
const LATCH_GRACE_MS = 150;
let latchTimer;
const clearLatchTimer = () => {
  if (latchTimer === undefined) return;
  clearTimeout(latchTimer);
  latchTimer = undefined;
};
const armLatchTimer = () => {
  clearLatchTimer();
  latchTimer = setTimeout(() => {
    latchTimer = undefined;
    if (!ime.stale) return; // The late input already spent the latch.
    ime = compositionSettle();
    code.value = state.composition;
  }, LATCH_GRACE_MS);
};
// The window for the IME to restore the field text a tap spent. It covers the same lag as the
// tap guard: the input can trail the click that consumed the code.
const SPENT_FIELD_MS = 300;
const clearSpentField = () => {
  if (spentFieldTimer !== undefined) {
    clearTimeout(spentFieldTimer);
    spentFieldTimer = undefined;
  }
  spentField = null;
};
const armSpentField = value => {
  clearSpentField();
  const text = String(value ?? '').toLowerCase().replace(/ +$/, '');
  if (!text) return;
  spentField = text;
  spentFieldTimer = setTimeout(() => {
    spentFieldTimer = undefined;
    spentField = null;
  }, SPENT_FIELD_MS);
};
// The IME bookkeeping that must not cross a pagehide or a back/forward-cache thaw. The latch
// would swallow the restored page's first keystroke, its grace timer could settle the code after
// the page is visible again, and a spent field text would swallow a code the user types a second
// time. bfcache can freeze these timers rather than discard them, so both page events drop the
// whole set instead of trusting a single clear path.
const resetImeState = () => {
  clearLatchTimer();
  clearSpentField();
  ime = IDLE_COMPOSITION;
};
let lastAnnouncement = '';
// The field text a candidate or pager tap is holding back. While the tap is pending the code
// field's changes are deferred, so the pressed button is not rebuilt away before its click.
let deferredInput = null;
// While settling a deferred input the tap guard must not defer it again: the click that held it
// back has already landed.
let settling = false;
// Settle the input a tap held back: drop a deferred trailing space, keep any other code, and
// adopt the newest field text. Returns true when the settlement moved the composition on, which
// means a page step queued for the old code is out of date.
const applyDeferredInput = () => {
  const stale = deferredInput;
  deferredInput = null;
  let changed = false;
  if (stale !== null) {
    // A deferred trailing space is dropped so it cannot later read as a real Space commit.
    if (code.value === stale) code.value = settleDeferredInput(state, stale);
    const before = state.composition;
    settling = true;
    try {
      updateCode(); // Adopt the newest code the field holds now that no tap is pending.
    } finally {
      settling = false;
    }
    changed = state.composition !== before;
  }
  // A Worker snapshot may have been held back while the finger was on the button; the tap is
  // over now, so show it.
  flushSmartRender();
  return changed;
};
// Tracks a candidate tap so an IME trailing space and a code change yield to it, and settles
// the deferred input when the tap never becomes a click.
const gesture = createTapGuard({ onAbandon: applyDeferredInput });
// Consume the code field: a candidate tap, a mode switch or a clear takes the code, so drop the
// pending tap and the deferred input, and close an IME composition still in flight. The late
// events the IME owes for that composition are swallowed by the latch, which outlives the
// compositionend until the commit's input arrives (see the compositionend handler, updateCode,
// and armLatchTimer), so they cannot revive the code just spent.
function consumeCodeField() {
  deferredInput = null;
  gesture.release();
  ime = compositionConsume(ime);
  code.value = state.composition;
}

// The loading line for the mode that is active now. Kept in one place so a mode switch, a retry,
// pagehide and pageshow cannot disagree about what the page is waiting for.
function showLoading() {
  // A hidden page has no status line to show; pageshow sets it again from live state.
  if (pageHidden) return;
  if (engineMode(mode)) {
    if (!smart.ready) {
      $('loading').textContent = smartFailed
        ? smartFailureStatus(smartFailed)
        : '載入智慧粵語／混中…（可切去新耶魯或鬆馳耶魯即打）';
      return;
    }
    $('loading').textContent = smart.modeReady ? '' : '下載混模式碼表…';
    return;
  }
  $('loading').textContent = index ? '' : '載入碼表中…';
}

// The candidate list and the "how to read this" strings both depend on the mode, so they are
// derived once here instead of being guessed at each call site.
function modeMessages() {
  if (engineMode(mode))
    return smartMessages({
      composition: state.composition,
      ready: smart.ready && smart.modeReady,
      failed: Boolean(smartFailed),
      blended: mode === 'blended',
    });
  return emptyMessages({
    composition: state.composition,
    hasIndex: Boolean(index),
    failed: $('loading').textContent.startsWith('碼表載入失敗'),
  });
}
function tableCandidates(value) {
  const base = index ? queryCandidates(index, value, learning.counts(mode)) : [];
  // The switch belongs to the two built-in table modes. An imported table keeps its own order.
  if (mode !== 'newyale' && mode !== 'relaxhk') return base;
  const { exact, prefix } = englishTableCandidates(value, base);
  // An exact English word is what the switch is for, so show it before the table candidates.
  // Prefix matches stay behind them: they are guesses, not a translation of what was typed.
  return [...exact, ...base, ...prefix];
}

// A table composition may only grow into an entry the table still has. With the opt-in 英譯
// layer on, any lowercase spelling can still commit as English (the list ends with the raw token),
// so nothing is dead then. Rejecting otherwise keeps the valid prefix and its candidates on screen
// instead of letting one typo bury them behind a dead code.
function tableAccepts(prefix) {
  if (hasPrefix(index, prefix)) return true;
  // Only the two built-in table modes carry the published English layer.
  if (!englishOn || (mode !== 'newyale' && mode !== 'relaxhk')) return false;
  return /^[a-z]+$/.test(prefix);
}

// The table modes already know the code that produced the chosen candidate: the full key, not
// just the letters typed so far. Show it with the mode's own scheme so the next spelling is exact.
function tableReading(candidate) {
  if (!candidate || candidate.english) return '';
  const value = String(candidate.value ?? '');
  const key = String(candidate.key ?? '');
  if (!value || !/^[a-z]+$/.test(key)) return '';
  const scheme = mode === 'newyale' ? '新耶魯' : mode === 'relaxhk' ? '鬆馳耶魯' : '';
  return `${value} ${key}${scheme ? `（${scheme}）` : ''}`;
}
function candidates() {
  if (engineMode(mode))
    return smartState.candidates.map((value, position) => ({
      key: String(position),
      value,
      position,
      version: smartState.seq,
      annotation: smartState.annotations?.[position] ?? '',
    }));
  return tableCandidates(state.composition);
}
// SmartCantonese state arrives from the worker; a commit lands in the editor and the rest is
// mirrored for the next render. `state.composition` tracks the romanisation the engine holds, so a
// code field edit can be turned into exact feed/backspace deltas.
function flushAfterCommit(upToSeq) {
  let text = '';
  while (afterCommit.length && afterCommit[0].afterSeq <= upToSeq)
    text += afterCommit.shift().text;
  if (text) insertCommitted(text);
}
function applySmartState(message) {
  // A reply that lands after pagehide belongs to the page that was forgotten. The client's epoch
  // drops replies to operations from before the clear, but a reply in the live epoch (the clear's
  // own snapshot, or an operation posted after it) must not repaint the cleared page either, and
  // its commit must not insert text into the emptied editor.
  if (pageHidden) return;
  // A commit is a delta in operation order. Insert it even when the snapshot's state is stale
  // (a newer operation already overtook it), then release only the text queued behind that
  // commit; anything waiting for a later commit stays queued.
  if (message.commit) insertCommitted(message.commit);
  if (message.commit) readingHint = message.commitReading ?? '';
  if (message.seq !== undefined && lastKeySeq !== null && message.seq >= lastKeySeq) lastKeySeq = null;
  if (message.seq !== undefined) {
    if (pendingCommit !== null && message.seq >= pendingCommit) {
      pendingCommit = null;
      pendingSelect = null;
    }
    flushAfterCommit(message.seq);
  }
  if (message.stale) return;
  smartState = {
    text: message.text,
    preedit: message.preedit,
    incomplete: message.incomplete,
    candidates: message.candidates,
    annotations: message.annotations ?? [],
    seq: message.seq,
  };
  if (!engineMode(mode)) return;
  state = { composition: message.raw, page: 0 };
  renderSmart();
}
// Commit text from the worker. When the editor is not focused (a phone commit from the composition
// field) the text appends at the end instead of at a stale caret.
function insertCommitted(value) {
  if (!value) return;
  if (document.activeElement === editor) { insert(value); return; }
  editor.setRangeText(value, editor.value.length, editor.value.length, 'end');
}
// The SmartCantonese operations, mirroring each one into `state.composition` synchronously so the
// next code field edit can diff against what the engine will actually hold.
function smartFeed(char) {
  state = { ...state, composition: state.composition + char };
  const seq = smart.feed(char);
  if (seq !== null) lastKeySeq = seq;
  return seq;
}
function smartBackspace() {
  state = { ...state, page: 0, composition: state.composition.slice(0, -1) };
  smart.backspace();
}
function smartClear() {
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  state = { composition: '', page: 0 };
  afterCommit = [];
  pendingCommit = null;
  pendingSelect = null;
  lastKeySeq = null;
  clearSpentField();
  smart.clear();
  render();
}
function smartCommit(raw) {
  state = { composition: '', page: 0 };
  pendingSelect = null;
  pendingCommit = smart.commit(raw) ?? null;
  return pendingCommit;
}
// Space follows the upstream v1.2.0 default for 智慧粵語 and 混: it turns to the next candidate
// page and does not commit. The last page wraps to the first, as upstream does. A single page has
// nowhere to go: 混 commits its first candidate (upstream does the same), while 智慧粵語 keeps the
// composition for Enter or a digit.
function smartSpace() {
  const pages = Math.ceil(smartState.candidates.length / 10);
  if (pages > 1) {
    state = { ...state, page: (state.page + 1) % pages };
    render();
    return true;
  }
  if (mode === 'blended') smartCommit(false);
  return true;
}
function render() {
  // A hidden page stays blank; pageshow renders it again once it is visible.
  if (pageHidden) return;
  smartRenderPending = false;
  // The hint belongs to the last commit. Once a new composition starts it is stale, so it goes
  // away without touching the candidate list or the field.
  if (state.composition) readingHint = '';
  // Record the list this paint shows. A later snapshot may update smartState without a render
  // (a finger still holds a button), and digits must still act on the visible list.
  rendered = engineMode(mode)
    ? { version: smartState.seq, candidates: smartState.candidates.slice() }
    : { version: null, candidates: [] };
  if (!ime.composing && code.value !== state.composition
      && !(mode === 'blended' && smart.ready && !smart.modeReady)) {
    // A 混 code typed while the sidecar downloads survives the loading repaints; onModeReady
    // feeds it to the engine before the next render compares the field with the composition.
    code.value = state.composition;
  }
  const all = candidates();
  const visible = all.slice(state.page * 10, (state.page + 1) * 10);
  // Keep keyboard focus on the same candidate when the list is rebuilt (for example after a
  // selection reorders it). Track the candidate's identity, not its index, so a reorder
  // moves focus with the candidate instead of onto whatever now sits at the old position.
  const focused = candidatesElement.contains(document.activeElement) ? document.activeElement : null;
  const focusedId = focused ? focused.dataset.candidateId : null;
  candidatesElement.replaceChildren();
  const buttons = [];
  const messages = modeMessages();
  if (!visible.length) {
    const empty = document.createElement('span');
    empty.className = 'empty';
    empty.textContent = messages.visual;
    candidatesElement.append(empty);
  }
  visible.forEach((candidate, i) => {
    const button = document.createElement('button');
    button.type = 'button';
    // A stable identity (not the position) that survives a list rebuild.
    button.dataset.candidateId = `${candidate.key}\u0000${candidate.value}`;
    const key = document.createElement('kbd');
    key.textContent = String((i + 1) % 10);
    const label = document.createElement('span');
    label.textContent = candidate.value;
    button.append(key, label);
    if (candidate.annotation) {
      const annotation = document.createElement('span');
      annotation.className = 'annotation';
      annotation.textContent = candidate.annotation;
      button.append(annotation);
    }
    button.setAttribute('aria-label',
      `按 ${key.textContent} 選 ${candidate.value}${candidate.annotation ? `（${candidate.annotation}）` : ''}`);
    button.addEventListener('pointerdown', event => gesture.press(event));
    button.addEventListener('click', () => choose(candidate));
    buttons.push(button);
    candidatesElement.append(button);
  });
  if (focusedId) buttons.find(button => button.dataset.candidateId === focusedId)?.focus();
  readingElement.hidden = !readingHint;
  readingElement.textContent = readingHint ? `讀音：${readingHint}` : '';
  // The SmartCantonese sentence preview: the composer's current decode, shown next to the
  // romanisation it came from.
  const composed = $('composed');
  composed.hidden = !(mode === 'smart' && Boolean(smartState.text));
  composed.textContent = composed.hidden ? '' : `組字預覽：${smartState.text}`;
  $('page').textContent = all.length ? `第 ${state.page + 1} / ${Math.ceil(all.length / 10)} 頁` : '';
  $('previous-page').disabled = state.page === 0;
  $('next-page').disabled = (state.page + 1) * 10 >= all.length;
  $('count').textContent = `${Array.from(editor.value).length} 字`;
  const pages = Math.max(1, Math.ceil(all.length / 10));
  const announcement = all.length
    ? `共 ${all.length} 個候選字，第 ${state.page + 1} / ${pages} 頁。`
    : messages.announcement;
  if (announcement !== lastAnnouncement) {
    lastAnnouncement = announcement;
    $('candidate-status').textContent = announcement;
  }
}
// A Worker reply is not a user action: while a candidate or pager tap is in flight, rebuilding the
// list would remove the button the finger is on before the click. Hold the render until the tap
// settles (see applyDeferredInput and consumeCodeField).
function renderSmart() {
  if (gesture.pending) {
    smartRenderPending = true;
    return;
  }
  render();
}
function flushSmartRender() {
  if (smartRenderPending && !gesture.pending) render();
}
function insert(value) {
  const start = editor.selectionStart;
  const end = editor.selectionEnd;
  // Callers render once after updating state; a render here would rebuild the candidate
  // list mid-selection.
  editor.setRangeText(value, start, end, 'end');
}
function choose(candidate) {
  // A candidate tap only exists while a code is composed, but consume the field on both paths so
  // a mid-composition tap can never leave the code field, the tap or the deferred input behind.
  if (engineMode(mode)) {
    if (!state.composition) { consumeCodeField(); return; }
    // The worker answers with the new snapshot (and any text the desktop rules would commit).
    // Pass the version and character the button showed: the Worker's table may have moved on
    // while the finger was down, so it resolves the shown character instead of this position.
    // A selection spends the field text at once, so a late IME input that restores it is
    // swallowed instead of rebuilding the composition that was just committed.
    const spent = !ime.composing && !ime.stale ? (code.value || state.composition) : null;
    state = { composition: '', page: 0 };
    pendingCommit = smart.select(candidate.position, candidate.version, candidate.value) ?? null;
    pendingSelect = pendingCommit;
    if (spent) armSpentField(spent);
    consumeCodeField();
    flushSmartRender();
    // A mouse click leaves the button focused; the button is about to be replaced by the reply.
    // Put the caret back where the user was typing so the next word needs no extra click.
    lastInput.focus();
    return;
  }
  if (!state.composition) { consumeCodeField(); return; }
  if (!candidate.english) learning.record(mode, candidate.key, candidate.value);
  insert(candidate.value);
  readingHint = tableReading(candidate);
  state = { composition: '', page: 0 };
  consumeCodeField(); // The click spends the composition; a late commit must not revive it.
  render();
  lastInput.focus();
}
function dispatch(event) {
  if (engineMode(mode)) return dispatchSmart(event);
  if (!index) return false; // Until loading succeeds, the editor is a normal textarea.
  // Letters only build a code the table can still resolve. A dead extension is consumed without
  // changing the composition, so the candidates for the valid prefix stay visible.
  if (event.type === 'letter' && !tableAccepts(state.composition + event.value)) return true;
  const result = step(state, event, tableCandidates);
  if (!result.handled) return false;
  state = result.state;
  if (result.action) {
    if (!result.action.english) learning.record(mode, result.action.key, result.action.value);
    insert(result.action.value);
    readingHint = tableReading(result.action);
  }
  render();
  return true;
}
// Key handling for SmartCantonese. The engine owns the composition; this maps the editing keys the
// desktop session uses (digits select, Enter commits, Space pages, Backspace breaks a syllable, Esc
// drops it) and leaves paging to the same , . / PageUp PageDown (plus ArrowUp/ArrowDown) set as
// the table modes.
function dispatchSmart(event) {
  const composing = Boolean(state.composition);
  if (event.type === 'letter') { smartFeed(event.value); return true; }
  if (!composing) return false;
  if (event.type === 'digit') {
    // The first select already spent the composition; a second digit while its reply is still in
    // flight is not another selection, so drop it instead of submitting the same choice twice.
    if (pendingSelect !== null) return true;
    // A digit that arrives before the reply for the previous key is part of the ASCII token the
    // user is typing (`tklau315`), not a pick from a list no one has seen yet.
    if (mode === 'blended' && lastKeySeq !== null) {
      smartFeed(event.value);
      return true;
    }
    const offset = event.value === '0' ? 9 : Number(event.value) - 1;
    const position = state.page * 10 + offset;
    // A digit refers to the list on screen. If a snapshot landed while a render was held back,
    // smartState is newer than that list, so take the character the digit actually showed.
    const shown = rendered.candidates[position];
    if (shown === undefined) {
      // In 混, a digit outside the visible selection range continues an ASCII token instead
      // (`gpt4`, `iphone17`). A real selection key still selects above.
      if (mode === 'blended') {
        smartFeed(event.value);
        return true;
      }
      return false;
    }
    const spent = !ime.composing && !ime.stale ? (code.value || state.composition) : null;
    state = { composition: '', page: 0 };
    const seq = smart.select(position, rendered.version, shown) ?? null;
    pendingCommit = seq;
    pendingSelect = seq;
    if (spent) armSpentField(spent);
    consumeCodeField();
    flushSmartRender();
    return true;
  }
  if (event.type === 'backspace') { smartBackspace(); return true; }
  if (event.type === 'escape') { smartClear(); return true; }
  if (event.type === 'space') return smartSpace();
  if (event.type === 'enter') { smartCommit(mode === 'blended'); return true; }
  if (event.type === 'text') { smartFeed(event.value); return true; }
  if (event.type === 'page') {
    const last = Math.max(0, Math.ceil(smartState.candidates.length / 10) - 1);
    state = { ...state, page: Math.max(0, Math.min(last, state.page + event.direction)) };
    render();
    return true;
  }
  return false;
}
// Maps a key to a SmartCantonese operation and returns true when the key was consumed (the caller
// then prevents the default text insertion). Letters are fed from the editor; in the code field
// they arrive through the `input` event instead, so the field's delta can be diffed exactly once.
function handleSmartKeys(event, inCode) {
  if (!smart.ready || !smart.modeReady) return false;
  const composing = Boolean(state.composition);
  // A commit is already in flight. Text keys queue behind it in press order, so they cannot
  // insert ahead of the asynchronous commit; letters, apostrophe and the pager keys keep their
  // usual meanings.
  const pagerKey = pageDirectionForKey(event.key) !== 0;
  // A select is already in flight: the composition is spent, so a second digit is neither a new
  // selection nor text to queue for it. Drop it until the reply.
  if (pendingSelect !== null && /^[0-9]$/.test(event.key)) return true;
  if (!composing && pendingCommit !== null && !pagerKey && event.key !== "'"
    && !/^[a-z]$/i.test(event.key)) {
    const text = event.key === 'Enter' ? '\n' : event.key === 'Spacebar' ? ' ' : event.key;
    if (event.key.length === 1 || event.key === 'Enter') {
      afterCommit.push({ text, afterSeq: pendingCommit });
      return true;
    }
  }
  if (/^[a-z]$/i.test(event.key)) {
    if (inCode) return false;
    smartFeed(mode === 'blended' ? event.key : event.key.toLowerCase());
    return true;
  }
  if (event.key === "'") {
    if (inCode) return false;
    smartFeed("'");
    return true;
  }
  if (/^[0-9]$/.test(event.key)) return composing && dispatchSmart({ type: 'digit', value: event.key });
  if (event.key === 'Backspace') {
    if (inCode || !composing) return false; // In the code field the input event owns the edit.
    smartBackspace();
    return true;
  }
  if (event.key === 'Escape') {
    if (!composing) return false;
    smartClear();
    return true;
  }
  if (event.key === ' ' || event.key === 'Spacebar') {
    if (!composing) return false;
    smartSpace();
    return true;
  }
  if (event.key === 'Enter') {
    if (!composing) return false;
    smartCommit(mode === 'blended' ? true : event.shiftKey);
    return true;
  }
  // 混 owns punctuation and symbols itself: `,` after an email token commits the token plus `，`,
  // while `.` continues `www.`/`http://` and `/` a URL path. That takes precedence over the
  // `, . /` pager aliases; PageUp, PageDown and the arrow keys still page in this mode.
  if (mode === 'blended' && event.key.length === 1) {
    if (inCode) return false;
    smartFeed(event.key);
    return true;
  }
  const pageDirection = pageDirectionForKey(event.key);
  if (pageDirection) return dispatchSmart({ type: 'page', direction: pageDirection });
  // Any other printable key commits the sentence first; the character queues behind that commit
  // so the two keep their order even though the commit is asynchronous.
  if (composing && event.key.length === 1) {
    const seq = smartCommit(false);
    if (seq !== null) afterCommit.push({ text: event.key, afterSeq: seq });
    return true;
  }
  return false;
}
// The table modes can use the 英譯 switch only after the published `@E:` map is in memory. The
// fetch is static data, so a mode switch or pagehide can simply drop a reply that arrived late.
function ensureEnglishMap(token = request, generation = pageGeneration) {
  if (!englishOn || englishMap) return;
  loadEnglishMap().then(() => {
    if (token === request && generation === pageGeneration && !pageHidden && !engineMode(mode)) render();
  }).catch(error => {
    if (token !== request || generation !== pageGeneration || pageHidden) return;
    englishOn = false;
    $('english').checked = false;
    $('import-status').textContent = `英譯載入失敗：${error.message}`;
    render();
  });
}
async function switchMode(id) {
  const token = ++request;
  const generation = pageGeneration;
  mode = id;
  state = { composition: '', page: 0 };
  readingHint = '';
  afterCommit = []; // A commit that belonged to the mode being left must not land in this one.
  pendingCommit = null;
  lastKeySeq = null;
  pendingSelect = null;
  clearSpentField();
  if (smart.supported) smart.clear(); // Any live composition belongs to the mode being left.
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  consumeCodeField(); // A mode switch drops the code field, its tap and any open composition.
  for (const button of $('modes').querySelectorAll('[data-mode]'))
    button.setAttribute('aria-pressed', String(button.dataset.mode === id));
  const engine = engineMode(id);
  $('scheme-label').hidden = !(engine && smart.supported);
  $('abbrev-label').hidden = !(engine && smart.supported);
  $('pronunciation-label').hidden = !(id === 'smart' && smart.supported);
  $('english-label').hidden = id.startsWith('custom-');
  $('smart-retry').hidden = !(engine && Boolean(smartFailed));
  if (engine) {
    // The worker loads in the background: the page stays usable, and the user can leave for a
    // table mode at any time (the buttons above are live from the first paint). Switching to 混
    // lazy-loads its Cangjie sidecar; `smart.modeReady` gates typing until it lands.
    index = null;
    if (smart.supported) {
      // The Worker keeps its own English flag, so carry the page's live switch into the mode.
      // A table-mode toggle never reaches the Worker, and 混 or 新耶魯 would keep the old one.
      smart.setEnglish(englishOn);
      smart.setMode(id);
    }
    showLoading();
    render();
    return;
  }
  index = cache.get(id) ?? null;
  showLoading();
  render();
  if (index) { ensureEnglishMap(token, generation); return; }
  try {
    const response = await fetch(`./data/${id}.json`);
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    const data = await response.json();
    if (!data.keys || typeof data.keys !== 'object') throw new Error('碼表格式無效');
    const loaded = createIndex(data.keys);
    cache.set(id, loaded);
    // A pagehide between the request and its reply forgot the page this fetch started for. The
    // static table is safe to keep for pageshow, but the reply must not paint the hidden page or
    // win against a newer switch. A newer request or page generation owns the paint now.
    if (token !== request || generation !== pageGeneration) return;
    index = loaded;
    $('loading').textContent = '';
    ensureEnglishMap(token, generation);
    render();
  } catch (error) {
    if (token === request && generation === pageGeneration) {
      $('loading').textContent = `碼表載入失敗：${error.message}。請重新揀輸入法。`;
      render();
    }
  }
}
function handleKeys(event) {
  if (event.isComposing || (ime.composing && event.target === code) || event.key === 'Process' || event.metaKey || event.altKey) return;
  if (event.ctrlKey) return;
  const inCode = event.target === code;
  if (engineMode(mode)) {
    if (handleSmartKeys(event, inCode)) event.preventDefault();
    else if (!inCode) smart.passthrough();
    return;
  }
  if (!index && event.target === editor) return;
  let command;
  if (/^[a-z]$/i.test(event.key)) {
    if (inCode) return; // Mobile virtual keyboards update via the input event.
    command = { type: 'letter', value: event.key.toLowerCase() };
  } else if (/^[0-9]$/.test(event.key)) command = { type: 'digit', value: event.key };
  else if (event.key === 'Backspace') {
    if (inCode) return;
    command = { type: 'backspace' };
  } else if (event.key === 'Escape') command = { type: 'escape' };
  else if (event.key === ' ' || event.key === 'Spacebar') command = { type: 'space' };
  else if (event.key === 'Enter') command = { type: 'enter' };
  else {
    const pageDirection = pageDirectionForKey(event.key);
    if (pageDirection) command = { type: 'page', direction: pageDirection };
  }
  if (command && dispatch(command)) event.preventDefault();
}
document.addEventListener('keydown', event => {
  if (event.ctrlKey && !event.metaKey && !event.altKey && !event.isComposing && !ime.composing && event.key === '\\') {
    event.preventDefault();
    const next = (modes.findIndex(([id]) => id === mode) + 1) % modes.length;
    switchMode(modes[next][0]);
  }
});
$('modes').addEventListener('click', event => {
  const button = event.target.closest('[data-mode]');
  if (button) switchMode(button.dataset.mode);
});
// The romanisation scheme belongs to SmartCantonese only; switching it restarts the composition.
// The list comes from smart.js so the picker and the engine cannot drift apart.
const schemeSelect = $('scheme');
schemeSelect.replaceChildren(...SMART_SCHEMES.map(([id, label]) => {
  const option = document.createElement('option');
  option.value = id;
  option.textContent = label;
  return option;
}));
schemeSelect.addEventListener('change', event => {
  // A scheme change restarts the composition. Clear the old one synchronously, so its candidates
  // and romanisation cannot linger until the reset snapshot arrives (or take a keystroke meant for
  // the new scheme), and drop the punctuation queued behind a commit from the old scheme.
  afterCommit = [];
  pendingCommit = null;
  pendingSelect = null;
  clearSpentField();
  state = { composition: '', page: 0 };
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  readingHint = '';
  smart.setScheme(event.target.value);
  consumeCodeField();
  render();
});
// The initial-abbreviation switch belongs to SmartCantonese too. It changes the engine setting
// only, so the live composition and the editor text stay as they are.
const abbrevToggle = $('abbrev');
abbrevToggle.checked = smart.abbreviations;
abbrevToggle.addEventListener('change', () => {
  smart.setAbbreviations(abbrevToggle.checked);
});
// Jyutping with tone digits under each 智慧粵語 candidate, off by default like upstream's
// `ShowCantonesePronunciation`. Session-only, like the English switch.
const pronunciationToggle = $('pronunciation');
pronunciationToggle.addEventListener('change', () => {
  pronunciationOn = pronunciationToggle.checked;
  smart.setPronunciation(pronunciationOn);
});
// Opt-in English translation, session-only and off by default. The Worker handles SmartCantonese
// and 混; the table modes use the published `@E:` map.
const englishToggle = $('english');
englishToggle.addEventListener('change', async () => {
  const wanted = englishToggle.checked;
  const requestId = ++englishRequest;
  const generation = pageGeneration;
  if (engineMode(mode)) {
    englishOn = wanted;
    smart.setEnglish(wanted);
    render();
    return;
  }
  if (!wanted) {
    englishOn = false;
    render();
    return;
  }
  // The switch is the user's intent from this moment, not from when the map lands: switching to
  // 混 or 新耶魯 during the download must carry it to the Worker, whose English list does not
  // depend on this file.
  englishOn = true;
  render();
  try {
    await loadEnglishMap();
    // pagehide, a mode switch or a user who turned the switch off while the map downloaded all
    // win over this reply; otherwise the cleared switch would come back on after a restore.
    if (requestId !== englishRequest || generation !== pageGeneration || pageHidden
        || !englishToggle.checked) return;
    render();
  } catch (error) {
    if (requestId !== englishRequest || generation !== pageGeneration || pageHidden
        || !englishToggle.checked) return;
    // english.json is only the table modes' layer. An engine mode translates from its own list,
    // so a table-map failure must not undo the switch there; the next table visit retries and
    // reports the failure.
    if (engineMode(mode)) return;
    englishOn = false;
    englishToggle.checked = false;
    $('import-status').textContent = `英譯載入失敗：${error.message}`;
    render();
  }
});
editor.addEventListener('keydown', handleKeys);
code.addEventListener('keydown', handleKeys);
editor.addEventListener('focus', () => { lastInput = editor; keepFieldClear(); });
code.addEventListener('focus', () => {
  lastInput = code;
  // The code field and the candidates share the pinned bar, so the field is already in view; this
  // only has to nudge a short viewport, and block:'nearest' leaves a field already in view alone.
  code.scrollIntoView({ block: 'nearest' });
});
code.addEventListener('compositionstart', () => {
  // A composition the IME opens after pagehide belongs to the page that was forgotten. Keep its
  // text out of the stored field and do not arm bookkeeping the restored page would inherit.
  if (pageHidden) {
    code.value = '';
    return;
  }
  // A fresh composition is never the stale one: drop the latch and its timer before it starts,
  // and forget a spent field text the IME did not restore.
  clearSpentField();
  clearLatchTimer();
  ime = compositionStart();
});
code.addEventListener('compositionupdate', () => {
  // Some IMEs report text through compositionupdate without an input event; the hidden field
  // stays empty either way.
  if (pageHidden) code.value = '';
});
code.addEventListener('compositionend', () => {
  // The end of a composition the hidden page never accepted must not hand its text to updateCode.
  if (pageHidden) {
    code.value = '';
    return;
  }
  if (ime.stale) {
    // A candidate tap, a mode switch or a clear already consumed this composition, and the input
    // it still owes can arrive after compositionend (Chromium fires the commit's input last), so
    // keep the latch armed and hold the code; that input spends the latch, and armLatchTimer
    // spends it if the input never comes.
    ime = compositionEnd(ime);
    code.value = state.composition;
    armLatchTimer();
    return;
  }
  ime = compositionEnd(ime);
  updateCode();
});
// A pointer release ends a candidate or pager gesture, but the click that completes an
// on-button tap fires just after pointerup and a mobile IME can lag its trailing-space commit
// behind it, so the guard keeps the intent for a bounded window (see createTapGuard). Only
// the pointer that began the gesture counts, a cancelled pointer abandons it at once, and
// losing the window abandons the tap so its deferred input can settle.
document.addEventListener('pointerup', event => gesture.releaseAfterTap(event.pointerId), true);
document.addEventListener('pointercancel', event => gesture.cancel(event.pointerId), true);
window.addEventListener('blur', () => gesture.reset());
// Turn a new field value into the exact feed/backspace delta against the romanisation the engine
// holds, rebuilding the composition only when the two share no prefix.
function applySmartCodeDelta(next, previous) {
  if (next.startsWith(previous)) {
    for (const char of next.slice(previous.length)) smartFeed(char);
    return;
  }
  if (previous.startsWith(next)) {
    for (let i = 0; i < previous.length - next.length; i++) smartBackspace();
    return;
  }
  smartClear();
  for (const char of next) smartFeed(char);
}
// The code field is the phone's way in: an English keyboard types romanisation there and the
// candidates follow. The field's edit is turned into the exact feed/backspace delta against the
// romanisation the engine holds, and anything that cannot be expressed as a delta (a paste, or an
// IME replacing the text) rebuilds the composition instead.
function updateSmartCode() {
  if (!smart.ready || !smart.modeReady || ime.composing) return; // While the IME owns the field its text is not ours.
  const previous = state.composition;
  const raw = mode === 'blended' ? code.value : code.value.toLowerCase();
  // A tap already spent this field text. If the IME restores it (usually with a trailing space)
  // after the click, swallow it instead of diffing it against the empty composition and feeding
  // the whole code back into the engine.
  if (spentField !== null) {
    if (raw.replace(/ +$/, '') === spentField) {
      code.value = '';
      clearSpentField();
      return;
    }
    clearSpentField(); // A different value is new input; let it through.
  }
  // A phone IME commits the word with a trailing space. That space is the Space key: it commits
  // the composition (the engine's chosen candidate) instead of being stripped by the sanitizer
  // and leaving the Worker with nothing to do.
  const codePattern = mode === 'blended' ? /^[\x21-\x7e]* +$/ : /^[a-z']* +$/;
  if (codePattern.test(raw)) {
    // A trailing space under a finger on a candidate yields to the tap, as in the table modes:
    // committing now would insert text before the click lands.
    if (!settling && gesture.pending) {
      deferredInput = code.value;
      return;
    }
    const typed = raw.replace(/ +$/, '');
    if (typed !== previous) applySmartCodeDelta(typed, previous);
    code.value = '';
    if (typed) smartCommit(false);
    return;
  }
  const sanitized = mode === 'blended'
    ? raw.replace(/[^\x21-\x7e]/g, '')
    : raw.replace(/[^a-z']/g, '');
  // A code change under a finger on a candidate or pager button waits for the tap, exactly like
  // the table modes: feeding it now would rebuild the list and remove the pressed button.
  if (!settling && gesture.pending && sanitized !== previous) {
    deferredInput = code.value;
    return;
  }
  if (sanitized !== code.value) code.value = sanitized;
  if (sanitized === previous) return;
  applySmartCodeDelta(sanitized, previous);
}
function updateCode() {
  // The guard runs first: a late IME commit (a blur-driven one included) must not feed the engine
  // or refill the code field of a page that pagehide already emptied. Settling a stale
  // composition here would write state back into the field the hidden page has to keep blank.
  if (pageHidden) {
    code.value = '';
    return;
  }
  // A composition this page already consumed is still finalising: the IME restores its text
  // after compositionend. Swallow that late commit in every mode, hold the current code, and
  // spend the latch so the next keystroke is a normal one. Smart mode must not run the field's
  // diff here, or the swallowed composition would be fed to the engine and come back to life.
  if (ime.stale) {
    clearLatchTimer();
    ime = compositionSettle();
    code.value = state.composition;
    clearSpentField();
    return;
  }
  if (engineMode(mode)) {
    updateSmartCode();
    return;
  }
  // A pending tap defers a change so the pressed button is not rebuilt away, except while this
  // very call is settling the input that tap held back.
  const pending = !settling && gesture.pending;
  const action = interpretCodeInput(state, code.value, ime.composing, pending);
  // The phone's field is the other way a code grows. Reject a dead extension there too, and put
  // the last valid prefix back in the field, so a typo cannot bury the candidates behind a code
  // the table cannot resolve.
  if ((action.kind === 'compose' || action.kind === 'update')
      && action.composition.length > state.composition.length
      && !tableAccepts(action.composition)) {
    code.value = state.composition;
    return;
  }
  if (action.kind === 'compose') {
    // Composition keeps the field's own text; only state and candidates follow it.
    state = { composition: action.composition, page: 0 };
    render();
    return;
  }
  if (action.kind === 'space') {
    // A trailing space means "出當頁首字", like the Space key. When there is no match,
    // dispatch leaves the code editable and render keeps it.
    if (!dispatch({ type: 'space' }) && code.value !== state.composition) code.value = state.composition;
    return;
  }
  if (action.kind === 'reset') {
    code.value = state.composition;
    return;
  }
  if (action.kind === 'update') {
    state = { composition: action.composition, page: 0 };
    render();
    return;
  }
  if (action.kind === 'defer') {
    // A code change or a trailing-space commit arrived while a finger is on a candidate or
    // pager button. Hold the field text so re-rendering does not replace the button before
    // its click lands; the guard settles it on abandon (see applyDeferredInput).
    deferredInput = code.value;
  }
  // 'idempotent' and 'ignore' leave the field alone, so a candidate tap keeps its click target.
}
code.addEventListener('input', updateCode);
editor.addEventListener('input', () => {
  // An IME can still commit into a focused editor after pagehide; the forgotten page keeps it empty.
  if (pageHidden) {
    editor.value = '';
    return;
  }
  render();
});
// A pager click does not release the tap guard: a mobile IME can lag its trailing-space commit
// past the click, and releasing now would let that commit take the current page's first
// candidate. Keeping the window open makes the late commit defer (see updateCode) and lets the
// guard settle it when the window elapses. A deferred input settles first; when it moves the code
// on, the page step queued for the old code is out of date, so skip it.
const pagerClick = direction => {
  if (applyDeferredInput()) return;
  dispatch({ type: 'page', direction });
};
$('previous-page').addEventListener('pointerdown', event => gesture.press(event));
$('next-page').addEventListener('pointerdown', event => gesture.press(event));
$('previous-page').addEventListener('click', () => pagerClick(-1));
$('next-page').addEventListener('click', () => pagerClick(1));
$('clear').addEventListener('click', () => {
  // A commit can be in flight while the composition is already empty (Space clears it at once),
  // so that pending work counts: skipping smart.clear() here would let the commit land after the
  // page was cleared.
  const pendingSmart = pendingCommit !== null || afterCommit.length > 0 || Boolean(smartState.text);
  if (!editor.value && !state.composition && !pendingSmart) return;
  if (!window.confirm('清除全部打好嘅文字同目前輸入碼？')) return;
  editor.value = '';
  state = { composition: '', page: 0 };
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  readingHint = '';
  afterCommit = [];
  pendingCommit = null;
  pendingSelect = null;
  if (smart.supported) smart.clear();
  consumeCodeField(); // A clear drops the code field, its tap and any open composition too.
  render();
  editor.focus();
});
$('copy').addEventListener('click', async () => {
  clearTimeout(feedbackTimer);
  $('copy').textContent = '複製文字';
  if (!editor.value) {
    $('feedback').textContent = '冇文字可複製。';
    return;
  }
  try {
    await navigator.clipboard.writeText(editor.value);
    $('feedback').textContent = '已複製！';
    $('copy').textContent = '已複製 ✓';
    feedbackTimer = setTimeout(() => {
      $('feedback').textContent = '';
      $('copy').textContent = '複製文字';
    }, 2200);
  } catch {
    editor.focus();
    editor.select();
    // Safari/iOS can ignore select(); setSelectionRange still selects the whole text.
    if (typeof editor.setSelectionRange === 'function') editor.setSelectionRange(0, editor.value.length);
    $('feedback').textContent = '無法自動複製，文字已全選。請按 Ctrl+C（Mac：⌘C）；手機長按文字揀「複製」。';
  }
});
$('import-cin').addEventListener('change', async event => {
  const file = event.target.files?.[0];
  if (!file) return;
  const generation = pageGeneration;
  try {
    const table = await loadCinFile(file);
    // The page may have been hidden while the file was read; a table it forgot must not return.
    if (generation !== pageGeneration) return;
    const id = `custom-${modes.length}`;
    const label = file.name.replace(/\.cin$/i, '') || '自訂碼表';
    cache.set(id, createIndex(table));
    modes.push([id, label]);
    const button = document.createElement('button');
    button.type = 'button';
    button.dataset.mode = id;
    button.textContent = label;
    button.setAttribute('aria-pressed', 'false');
    $('modes').append(button);
    switchMode(id);
    // The filename belongs to the page that chose it; a hidden page shows no import notice.
    if (generation === pageGeneration)
      $('import-status').textContent = `${label} 已載入（只喺今次開頁有效）。`;
  } catch (error) {
    // A read that fails after the page was hidden must not repaint the status it cleared.
    if (generation === pageGeneration)
      $('import-status').textContent = `匯入失敗：${error.message}`;
  } finally {
    event.target.value = '';
  }
});
// Mirror the visual viewport into two custom properties the phone layout reads. A browser that
// overlays the keyboard instead of resizing the page (iOS Safari, and Chrome's default
// resizes-visual) only shrinks the visual viewport, so the sticky composition bar is raised by
// that inset; --bar-h is the bar's own height, which the textarea's scroll-margin reserves against
// the bar. Presentation only: this reads no code, candidate or composition state, so the IME
// bookkeeping above is untouched.
const root = document.documentElement;
const compositionBar = $('composition');
const phoneLayout = window.matchMedia('(max-width: 640px), (pointer: coarse)');
// The phone layout pins the bar over the bottom of the visible area, so the editor can end up
// behind it (Chromium's own focus scroll does not know about the overlay). Nudge the page by
// exactly the overlap. The overlap check keeps this a no-op when the editor is already clear, so
// it is safe from a focus, a keyboard change and a bar resize alike. The code field needs no such
// help: it lives inside the bar, so it is always in view with the candidates.
const keepFieldClear = () => {
  if (!phoneLayout.matches || !compositionBar || document.activeElement !== editor) return;
  const overlap = editor.getBoundingClientRect().bottom - compositionBar.getBoundingClientRect().top;
  if (overlap > 0) window.scrollBy({ top: overlap + 8 });
};
const viewport = window.visualViewport;
const syncKeyboardInset = () => {
  // A pinch zoom shrinks the visual viewport too; the keyboard is the unzoomed, insetted case.
  const inset = viewport && viewport.scale <= 1.01
    ? Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop)
    : 0;
  root.style.setProperty('--kb', `${inset > 60 ? Math.round(inset) : 0}px`);
};
if (viewport) {
  // Only a geometry change (keyboard open/close, rotation) re-clears the field; a visual-viewport
  // scroll is the user scrolling the page, and must not be fought.
  viewport.addEventListener('resize', () => { syncKeyboardInset(); keepFieldClear(); });
  viewport.addEventListener('scroll', syncKeyboardInset);
  syncKeyboardInset();
}
// A layout-viewport change (the keyboard resizing the page, or a rotation) needs the same sync;
// it is idempotent, so the duplicate event costs nothing.
window.addEventListener('resize', () => { syncKeyboardInset(); keepFieldClear(); });
if (compositionBar && typeof ResizeObserver === 'function') {
  new ResizeObserver(() => {
    root.style.setProperty('--bar-h', `${Math.round(compositionBar.offsetHeight)}px`);
    keepFieldClear();
  }).observe(compositionBar);
}
// Imported tables are page-only memory. Leaving the page drops them from the cache, the mode
// list and the toolbar; if one was active, the page falls back to SmartCantonese so no mode
// button points at a table that no longer exists.
function forgetCustomTables() {
  if (!modes.some(([id]) => id.startsWith('custom-'))) return;
  for (let i = modes.length - 1; i >= 0; i--) {
    if (!modes[i][0].startsWith('custom-')) continue;
    cache.delete(modes[i][0]);
    modes.splice(i, 1);
  }
  if (mode.startsWith('custom-')) {
    mode = 'smart';
    index = null;
  }
  const buttons = modes.map(([id, label]) => {
    const button = document.createElement('button');
    button.type = 'button';
    button.dataset.mode = id;
    button.textContent = label;
    button.setAttribute('aria-pressed', String(id === mode));
    return button;
  });
  $('modes').replaceChildren(...buttons);
}
// Leaving the page must leave nothing behind, including when the browser keeps it in the
// back/forward cache. `pagehide` fires for both a real unload and an entry into bfcache
// (`persisted` true), and the page is stored as it is at that moment, so clear the typed text,
// code, composition, candidates, selection memory and imported tables in both cases. The Worker
// is kept, so a restored page can still type, but it forgets the composition and the learned
// choices this page wrote into its in-memory cache.
function forgetPageState() {
  // Blur first. A programmatic blur can make a mobile IME commit the composition it still owns
  // into the focused field, which fires `input`. If that ran after the clear below, its commit
  // would be posted to the Worker in the new epoch, so the epoch guard would keep the reply, and
  // the old code and candidates would come back. Ending the composition first keeps every event
  // it causes in the epoch that the clear then abandons.
  document.activeElement?.blur?.();
  pageGeneration += 1;
  clearTimeout(feedbackTimer);
  feedbackTimer = undefined;
  gesture.release();
  deferredInput = null;
  settling = false;
  // The composition is ended and the page is about to be hidden, so no latched composition has
  // to be swallowed: pageHidden stops any late event, and the stored page holds no latch, timer
  // or spent field text that a restore could inherit.
  resetImeState();
  editor.value = '';
  code.value = '';
  state = { composition: '', page: 0 };
  smartState = { text: '', preedit: '', incomplete: false, candidates: [], annotations: [], seq: null };
  readingHint = '';
  rendered = { version: null, candidates: [] };
  afterCommit = [];
  pendingCommit = null;
  pendingSelect = null;
  smartRenderPending = false;
  lastAnnouncement = '';
  lastInput = editor;
  learning.clear();
  lastKeySeq = null;
  englishOn = false;
  englishMap = null;
  englishLoading = null;
  englishToggle.checked = false;
  pronunciationOn = false;
  pronunciationToggle.checked = false;
  $('feedback').textContent = '';
  $('copy').textContent = '複製文字';
  $('import-cin').value = '';
  $('import-status').textContent = '';
  forgetCustomTables();
  // A plain clear drops the composition but keeps the learning cache. The page is leaving, so the
  // kept Worker must drop the learned choices, the 混 composition and the English switch too.
  smart.setEnglish(false);
  smart.setPronunciation(false);
  smart.forget();
  $('scheme-label').hidden = !(engineMode(mode) && smart.supported);
  $('abbrev-label').hidden = !(engineMode(mode) && smart.supported);
  $('pronunciation-label').hidden = !(mode === 'smart' && smart.supported);
  $('smart-retry').hidden = !(engineMode(mode) && Boolean(smartFailed));
  render();
  // The browser stores this page as it is at this moment, so it must hold no candidate markup and
  // no live text. `render()` paints the page's usual empty state (a visible hint and an
  // announcement) for a visible page, not for one that has just forgotten everything. The loading
  // line is blanked too: pageshow sets it again for whatever the restored page actually waits on.
  pageHidden = true;
  candidatesElement.replaceChildren();
  readingElement.hidden = true;
  readingElement.textContent = '';
  lastAnnouncement = '';
  $('candidate-status').textContent = '';
  $('loading').textContent = '';
}
window.addEventListener('pagehide', forgetPageState);
// A page hidden by pagehide becomes visible again through pageshow, including a restore from the
// back/forward cache. Re-enable painting and put the page's own empty state back on screen.
window.addEventListener('pageshow', () => {
  if (!pageHidden) return;
  pageHidden = false;
  // The stored page thaws with whatever IME bookkeeping it held when it was hidden. Drop it now,
  // so a frozen latch timer cannot settle the code after the page is visible again and a spent
  // field text cannot swallow the first code the user types after the restore.
  resetImeState();
  $('smart-retry').hidden = !(engineMode(mode) && Boolean(smartFailed));
  // A table fetch pagehide interrupted was abandoned (see switchMode). Start the mode again so the
  // restored page either reloads the table or uses the copy the abandoned fetch cached; otherwise
  // it would stand on "載入碼表中…" with no request in flight to finish it.
  if (!engineMode(mode) && !index) {
    switchMode(mode);
    return;
  }
  // The same for an engine mode: pagehide forgot the Worker session, and a mode-ready that raced
  // the 混 sidecar download was dropped with the old epoch. Ask for the mode again so the restored
  // page applies the reset now, or when the sidecar lands, instead of standing on
  // "下載混模式碼表…" with typing gated behind a readiness the page will never see.
  if (engineMode(mode) && smart.supported) {
    smart.setEnglish(englishOn);
    smart.setPronunciation(pronunciationOn);
    smart.setMode(mode);
  }
  showLoading();
  render();
});
// A client that could not even create its worker reports its own failure once, asynchronously, so
// the page names the reason and offers the two table modes instead of waiting for a load that
// will never finish. No call is needed here: `createSmartClient` queues that report.
switchMode(mode);
