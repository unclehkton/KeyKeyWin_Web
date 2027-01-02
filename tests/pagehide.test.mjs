// The page must forget what the user typed when it is hidden, including when the browser keeps
// it in the back/forward cache. `pagehide` fires for an unload (`persisted` false) and for an
// entry into bfcache (`persisted` true); the stored page is what a later restore shows, so both
// paths must end blank. These tests drive the real app module through the fake DOM.

import test from 'node:test';
import assert from 'node:assert/strict';

import { createHarness } from './support/fake-dom.mjs';

async function start() {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  return harness;
}

const modeButtons = harness => harness.elements.modes.querySelectorAll('[data-mode]');
const modeButton = (harness, mode) =>
  modeButtons(harness).find(button => button.dataset.mode === mode);

test('pagehide clears typed text, the code, composition and candidates in both cases', async () => {
  for (const persisted of [false, true]) {
    const harness = await start();
    const { editor, code, composed, count, candidates, status } = harness.elements;

    // Text in the editor, plus a live SmartCantonese composition with candidates.
    editor.value = '你';
    harness.dispatch(editor, 'input');
    code.focus();
    harness.typeCode('nei');
    harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });

    assert.equal(harness.codeText(), 'nei');
    assert.equal(harness.candidateButtons().length, 2);
    assert.equal(composed.hidden, false);
    assert.equal(composed.textContent, '組字預覽：你');
    assert.equal(count.textContent, '1 字');
    assert.equal(status.textContent, '共 2 個候選字，第 1 / 1 頁。');
    const before = harness.lastPost('reset').epoch;

    harness.window.dispatchEvent('pagehide', { persisted });

    assert.equal(harness.editorText(), '', `persisted=${persisted}: editor text is gone`);
    assert.equal(harness.codeText(), '', `persisted=${persisted}: code field is empty`);
    assert.equal(harness.candidateButtons().length, 0, `persisted=${persisted}: candidates are gone`);
    // Not just the buttons: no empty-state hint or other candidate markup may stay in the stored page.
    assert.equal(candidates.children.length, 0, `persisted=${persisted}: the candidate area is empty`);
    // The ARIA live region is DOM text too, not just the announcement variable.
    assert.equal(status.textContent, '', `persisted=${persisted}: the live region is blank`);
    assert.equal(composed.hidden, true, `persisted=${persisted}: the sentence preview is hidden`);
    assert.equal(composed.textContent, '', `persisted=${persisted}: the sentence preview is empty`);
    assert.equal(count.textContent, '0 字', `persisted=${persisted}: the character count is reset`);
    assert.equal(harness.elements.loading.textContent, '', `persisted=${persisted}: the loading line is blank`);
    const forget = harness.lastPost('forget');
    assert.ok(forget, `persisted=${persisted}: the worker session and its learned choices are forgotten`);
    assert.ok(forget.epoch > before, `persisted=${persisted}: the forget cancels the old composition`);
  }
});

test('pagehide ends the focused composition before it clears, so a blur-driven commit cannot revive it', async () => {
  const harness = await start();
  const { code, candidates, status } = harness.elements;
  code.focus();
  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.candidateButtons().length, 2);

  // Emulate a mobile browser that commits the IME composition into the focused field when blur()
  // runs. If the app blurs after clearing, this input reposts the code in the new epoch and the
  // Worker's reply brings the old composition and candidates back.
  const prototypeBlur = Object.getPrototypeOf(code).blur;
  let seen = null;
  code.blur = function () {
    seen = { code: code.value, candidates: harness.candidateButtons().length };
    this.value = 'nei ';
    harness.dispatch(this, 'input');
    prototypeBlur.call(this);
  };

  const before = harness.worker.posted.length;
  harness.window.dispatchEvent('pagehide', { persisted: true });

  // The blur ran first, against the live composition, not against an already cleared page.
  assert.deepEqual(seen, { code: 'nei', candidates: 2 }, 'the field is blurred before the forget');
  // Everything the blur caused was posted before the forget; nothing may follow it.
  const posted = harness.worker.posted.slice(before);
  assert.equal(posted.at(-1).type, 'forget', 'the forget is the last operation the page sends');
  const forgetIndex = posted.findIndex(message => message.type === 'forget');
  assert.deepEqual(posted.slice(forgetIndex + 1).filter(message => message.type === 'key' || message.type === 'commit'),
    [], 'no code or commit is posted after the forget');

  // The commit the blur caused belongs to the abandoned epoch, so its reply is dropped.
  const commit = harness.lastPost('commit');
  assert.ok(commit, 'the emulated blur commit reached the client');
  harness.reply(commit, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.codeText(), '', 'the reply does not refill the code field');
  assert.equal(harness.candidateButtons().length, 0, 'the reply does not repaint candidates');
  assert.equal(harness.editorText(), '', 'the reply does not insert its commit');
  assert.equal(status.textContent, '');
  assert.equal(candidates.children.length, 0);
});

test('a Worker reply that lands after pagehide cannot revive the page', async () => {
  const harness = await start();
  const { editor, code, candidates, status, composed } = harness.elements;

  editor.value = '你';
  harness.dispatch(editor, 'input');
  code.focus();
  harness.typeCode('nei');
  const key = harness.lastPost('key');
  harness.reply(key, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  // Enter commits the composition and posts an operation whose reply is still in flight.
  harness.press(editor, 'Enter');
  const commit = harness.lastPost('commit');
  assert.ok(commit, 'a commit was posted before the page was hidden');

  harness.window.dispatchEvent('pagehide', { persisted: true });
  const forget = harness.lastPost('forget');
  assert.ok(forget);

  // Replies to operations from before the forget carry the abandoned epoch and are dropped whole.
  harness.reply(key, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  harness.reply(commit, { raw: '', commit: '你' });
  // A reply in the live epoch (the forget's own sequence) is still state for a hidden page, so the
  // app must not render it or insert its commit either.
  harness.reply(forget, { raw: 'nei', text: '你', candidates: ['你', '呢'], commit: '你' });

  assert.equal(harness.codeText(), '');
  assert.equal(harness.candidateButtons().length, 0);
  assert.equal(candidates.children.length, 0);
  assert.equal(status.textContent, '');
  assert.equal(composed.hidden, true);
  assert.equal(composed.textContent, '');
  assert.equal(harness.editorText(), '', 'no commit is inserted into the forgotten editor');

  // A late IME input while the page is hidden is dropped instead of refilling either field.
  code.value = 'nei';
  harness.dispatch(code, 'input');
  assert.equal(code.value, '');
  editor.value = '你';
  harness.dispatch(editor, 'input');
  assert.equal(editor.value, '');
});

test('pageshow restores the page so a back/forward-cache restore can type again', async () => {
  const harness = await start();
  const { code } = harness.elements;
  code.focus();
  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });

  harness.window.dispatchEvent('pagehide', { persisted: true });
  assert.equal(harness.candidateButtons().length, 0);

  harness.window.dispatchEvent('pageshow', { persisted: true });
  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.codeText(), 'nei');
  assert.equal(harness.candidateButtons().length, 2, 'the restored page answers again');
});

test('a composition that arrives after pagehide cannot revive, and the restore keeps its first key', async () => {
  const harness = await start();
  const { code, editor } = harness.elements;
  code.focus();
  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  // A candidate selection spends the composition and arms the IME latch, as a phone tap does.
  editor.focus();
  harness.press(editor, '1');
  assert.ok(harness.lastPost('select'), 'the selection was posted before the page was hidden');

  harness.window.dispatchEvent('pagehide', { persisted: true });

  // The IME can still deliver the composition events it owed while the page is hidden. None of
  // them may refill the stored field or reach the Worker, and none may leave a latch behind.
  for (const type of ['compositionstart', 'compositionupdate', 'compositionend']) {
    code.value = 'nei';
    harness.dispatch(code, type, { data: 'nei' });
    assert.equal(code.value, '', `${type} leaves the hidden code field empty`);
  }
  code.value = 'nei';
  harness.dispatch(code, 'input');
  assert.equal(code.value, '', 'a late input leaves the hidden code field empty');
  assert.equal(harness.workerRaw(), '', 'no hidden composition event reaches the Worker');

  harness.window.dispatchEvent('pageshow', { persisted: true });
  code.focus();
  harness.typeCode('nei');
  assert.equal(harness.workerRaw(), 'nei', 'the first keystroke after the restore is not eaten');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你'] });
  assert.equal(harness.candidateButtons().length, 1, 'the restored page composes again');
});

test('a spent field and its latch do not cross into the restored page', async () => {
  const harness = await start();
  const { code, editor } = harness.elements;
  code.focus();
  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  // A digit selection spends the field text and arms the IME latch, as a phone tap does.
  editor.focus();
  harness.press(editor, '1');
  const select = harness.lastPost('select');
  assert.ok(select, 'the selection was posted');
  harness.reply(select, { raw: '', commit: '你' });

  harness.window.dispatchEvent('pagehide', { persisted: true });
  harness.window.dispatchEvent('pageshow', { persisted: true });

  // The restored IME gives back the text the forgotten tap spent. The restored page treats it as
  // new input: the spent field text and the latch stayed with the page that was hidden, so the
  // code is neither swallowed nor eaten by a thawed grace timer.
  harness.typeCode('nei ');
  assert.equal(harness.workerRaw(), 'nei', 'the restored code reaches the Worker');
  assert.ok(harness.lastPost('commit'), 'the trailing space commits the restored code');
});

test('pagehide forgets an imported .cin table and falls back to SmartCantonese', async () => {
  const harness = await start();
  const { importCin, importStatus, editor, code } = harness.elements;
  const bytes = new TextEncoder().encode('%chardef begin\na 甲\n%chardef end\n');
  importCin.files = [{
    name: 'demo.cin',
    size: bytes.length,
    async arrayBuffer() { return bytes; },
  }];
  harness.dispatch(importCin, 'change');
  // The change handler awaits the file read and then switches to the imported mode.
  await new Promise(resolve => setTimeout(resolve, 0));

  assert.deepEqual(modeButtons(harness).map(button => button.dataset.mode),
    ['smart', 'blended', 'newyale', 'relaxhk', 'custom-4']);
  const custom = modeButtons(harness).find(button => button.dataset.mode === 'custom-4');
  assert.equal(custom.getAttribute('aria-pressed'), 'true');
  assert.equal(importStatus.textContent, 'demo 已載入（只喺今次開頁有效）。');

  // Give the page some typed state in the imported mode.
  editor.value = '甲';
  harness.dispatch(editor, 'input');
  code.focus();
  harness.typeCode('a');
  assert.equal(harness.candidateButtons().length, 1);

  harness.window.dispatchEvent('pagehide', { persisted: true });

  assert.deepEqual(modeButtons(harness).map(button => button.dataset.mode),
    ['smart', 'blended', 'newyale', 'relaxhk'], 'the imported mode button is gone');
  const smart = modeButtons(harness).find(button => button.dataset.mode === 'smart');
  assert.equal(smart.getAttribute('aria-pressed'), 'true', 'the page falls back to SmartCantonese');
  assert.equal(importStatus.textContent, '', 'the import notice is gone');
  assert.equal(importCin.value, '', 'the remembered file selection is gone');
  assert.equal(harness.editorText(), '');
  assert.equal(harness.codeText(), '');
  assert.equal(harness.candidateButtons().length, 0);
});

const tick = () => new Promise(resolve => setTimeout(resolve, 0));

test('a table fetch that resolves after pagehide paints nothing, and pageshow uses it', async () => {
  const harness = await start();
  const { modes, loading, code } = harness.elements;
  const originalFetch = globalThis.fetch;
  const pending = [];
  globalThis.fetch = async url => new Promise(resolve => {
    pending.push({
      url,
      resolve: () => resolve({ ok: true, json: async () => ({ keys: { nei: ['你'] } }) }),
    });
  });
  try {
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'newyale') });
    assert.equal(loading.textContent, '載入碼表中…');
    assert.equal(pending.length, 1);

    harness.window.dispatchEvent('pagehide', { persisted: true });
    assert.equal(loading.textContent, '', 'the hidden page carries no loading line');

    // The fetch was already in flight when pagehide ran. Its reply must not paint the forgotten
    // page, but the static table it carries is still safe to keep for the restored page.
    pending[0].resolve();
    await tick();
    assert.equal(loading.textContent, '', 'a late table reply does not write the loading line');
    assert.equal(harness.candidateButtons().length, 0, 'late table data does not paint candidates');

    harness.window.dispatchEvent('pageshow', { persisted: true });
    assert.equal(pending.length, 1, 'the table the abandoned fetch cached needs no second request');
    assert.equal(loading.textContent, '');
    code.focus();
    harness.typeCode('nei');
    assert.equal(harness.candidateButtons().length, 1, 'the restored page can use the table');
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('a table fetch that fails after pagehide paints no failure, and pageshow retries', async () => {
  const harness = await start();
  const { modes, loading, code } = harness.elements;
  const originalFetch = globalThis.fetch;
  const pending = [];
  globalThis.fetch = async url => new Promise((resolve, reject) => {
    pending.push({
      url,
      resolve: () => resolve({ ok: true, json: async () => ({ keys: { nei: ['你'] } }) }),
      reject,
    });
  });
  try {
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'newyale') });
    assert.equal(loading.textContent, '載入碼表中…');

    harness.window.dispatchEvent('pagehide', { persisted: true });
    assert.equal(loading.textContent, '', 'the hidden page carries no loading line');

    // A browser may abort the in-flight fetch when the page is hidden. The failure belongs to the
    // forgotten page, so it must not paint a message into the stored one.
    pending[0].reject(new Error('The operation was aborted.'));
    await tick();
    assert.equal(loading.textContent, '', 'the aborted fetch does not paint a failure');
    assert.equal(loading.textContent.startsWith('碼表載入失敗'), false);

    harness.window.dispatchEvent('pageshow', { persisted: true });
    assert.equal(pending.length, 2, 'the restored page starts the lost load again');
    assert.equal(loading.textContent, '載入碼表中…', 'the restored page waits on a live request');
    pending[1].resolve();
    await tick();
    assert.equal(loading.textContent, '', 'the retried load finishes');
    code.focus();
    harness.typeCode('nei');
    assert.equal(harness.candidateButtons().length, 1, 'the retried table is usable');
  } finally {
    globalThis.fetch = originalFetch;
  }
});

test('an import that finishes after pagehide adds no table and shows no filename', async () => {
  const harness = await start();
  const { importCin, importStatus } = harness.elements;
  const bytes = new TextEncoder().encode('%chardef begin\na 甲\n%chardef end\n');
  let finish;
  const read = new Promise(resolve => { finish = resolve; });
  importCin.files = [{
    name: 'secret.cin',
    size: bytes.length,
    async arrayBuffer() { await read; return bytes; },
  }];
  harness.dispatch(importCin, 'change');
  await tick(); // The handler reaches the file read and waits.

  harness.window.dispatchEvent('pagehide', { persisted: true });
  finish();
  await tick();

  assert.deepEqual(modeButtons(harness).map(button => button.dataset.mode),
    ['smart', 'blended', 'newyale', 'relaxhk'], 'the forgotten page has no imported mode');
  assert.equal(importStatus.textContent, '', 'the filename and notice stay gone');
  assert.equal(importCin.value, '', 'the file selection is still gone');
});

test('an import that fails after pagehide does not repaint the cleared status', async () => {
  const harness = await start();
  const { importCin, importStatus } = harness.elements;
  let fail;
  const read = new Promise((resolve, reject) => { fail = reject; });
  importCin.files = [{
    name: 'broken.cin',
    size: 16,
    async arrayBuffer() { await read; },
  }];
  harness.dispatch(importCin, 'change');
  await tick();

  harness.window.dispatchEvent('pagehide', { persisted: true });
  fail(new Error('檔案編碼無法解讀'));
  await tick();

  assert.deepEqual(modeButtons(harness).map(button => button.dataset.mode),
    ['smart', 'blended', 'newyale', 'relaxhk'], 'a failed import adds no mode');
  assert.equal(importStatus.textContent, '', 'the failure message does not return after pagehide');
  assert.equal(importCin.value, '');
});
