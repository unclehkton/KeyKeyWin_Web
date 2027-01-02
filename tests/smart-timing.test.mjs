// Behaviour tests for the SmartCantonese event races. They import the real public/app.js into a
// tiny DOM and drive it the way the page is driven: typing into the code field, pressing keys in
// the editor, and feeding Worker replies. The assertions are the field text, the editor text, and
// the commands the Worker actually received, not a scan of the source.

import test from 'node:test';
import assert from 'node:assert/strict';

import { createHarness } from './support/fake-dom.mjs';

const modeButton = (harness, mode) =>
  harness.elements.modes.querySelectorAll('[data-mode]').find(button => button.dataset.mode === mode);

async function start() {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  return harness;
}

test('a stale snapshot cannot roll the composition back under a newer keystroke', async () => {
  const harness = await start();
  const { code, editor } = harness.elements;
  code.focus();

  // n -> ne through the code field (the mobile path).
  harness.typeCode('n');
  const keyN = harness.lastPost('key');
  assert.equal(keyN.cp, 'n'.codePointAt(0));
  harness.typeCode('ne');
  const keyE = harness.lastPost('key');
  assert.equal(keyE.cp, 'e'.codePointAt(0));

  // The n snapshot arrives late, after the client has already fed e. It must not overwrite the
  // field back to "n"; the old code did, and the next keystroke then made the field "ni" while
  // the Worker held "nei".
  harness.reply(keyN, { raw: 'n', text: '你', candidates: ['你'] });
  assert.equal(harness.codeText(), 'ne', 'a stale snapshot must not overwrite the newer field text');
  assert.equal(harness.workerRaw(), 'ne');

  harness.typeCode('nei');
  assert.equal(harness.codeText(), 'nei', 'the code field keeps the newest romanisation');
  assert.equal(harness.workerRaw(), 'nei', 'the Worker received n, e, i in that order');
  const keyI = harness.lastPost('key');
  assert.equal(keyI.cp, 'i'.codePointAt(0));

  // The newest snapshot restores the aligned state: the candidates and the digit that selects
  // them refer to the Worker's "nei" list, not the stale "n" list.
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.codeText(), 'nei');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), ['1你', '2呢']);

  editor.focus();
  harness.press(editor, '1');
  const select = harness.lastPost('select');
  assert.equal(select.index, 0, 'the first visible candidate is the Worker position 0');
  harness.reply(select, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '你', 'selecting the aligned candidate commits its text');
});

test('punctuation queued behind an asynchronous commit lands after it, in press order', async () => {
  const harness = await start();
  const { editor } = harness.elements;

  harness.typeCode('nei');
  const keyI = harness.lastPost('key');
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你'] });
  editor.focus();

  // "!" commits the composition; "?" must wait behind that commit.
  harness.press(editor, '!');
  const commit = harness.lastPost('commit');
  assert.ok(commit, 'the punctuation requested a commit');
  assert.equal(harness.editorText(), '', 'nothing is inserted before the commit reply');
  harness.press(editor, '?');
  assert.equal(harness.editorText(), '', 'the second punctuation does not race ahead of the commit');
  assert.equal(harness.lastPost('commit'), commit, 'the second punctuation does not commit again');

  harness.reply(commit, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '你!?', 'commit first, then the queued punctuation in order');

  // Once the queue is spent, an ordinary key is ordinary again.
  harness.press(editor, '!');
  assert.equal(harness.editorText(), '你!?!', 'a key after the settled commit inserts at once');
});

test('punctuation waits for the commit it actually followed, not the first one to reply', async () => {
  const harness = await start();
  const { editor } = harness.elements;

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你'] });
  editor.focus();

  // "!" commits "nei" and queues behind that commit.
  harness.press(editor, '!');
  const firstCommit = harness.lastPost('commit');
  // A new composition starts; "?" commits it and queues behind the second commit.
  harness.press(editor, 'a');
  const newKey = harness.lastPost('key');
  assert.equal(newKey.cp, 'a'.codePointAt(0));
  harness.press(editor, '?');
  const commits = harness.commands().filter(command => command.type === 'commit');
  assert.equal(commits.length, 2);
  const secondCommit = commits[1];

  // The first reply lands while the second commit is still crossing the wire: only its own
  // punctuation goes with it.
  harness.reply(firstCommit, { raw: 'a', commit: '你' });
  assert.equal(harness.editorText(), '你!', 'the "?" waits for the second commit');
  harness.reply(secondCommit, { raw: '', commit: 'a' });
  assert.equal(harness.editorText(), '你!a?', 'each punctuation follows the commit it was typed after');
});

test('a mode reset clears the punctuation queue, and the cancelled commit cannot land', async () => {
  const harness = await start();
  const { editor } = harness.elements;

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你'] });
  editor.focus();
  harness.press(editor, '!');
  const commit = harness.lastPost('commit');
  assert.equal(harness.editorText(), '');

  // Re-selecting the smart mode is a mode reset: it consumes the code and clears what was queued
  // for the composition being left.
  const smart = modeButton(harness, 'smart');
  harness.dispatch(harness.elements.modes, 'click', { target: smart });
  assert.equal(harness.codeText(), '');
  assert.equal(harness.editorText(), '');
  const clear = harness.lastPost('clear');
  harness.reply(clear, { raw: '' });
  assert.equal(harness.editorText(), '', 'the reset snapshot must not release punctuation left from the old mode');

  // The old commit belongs to the abandoned epoch and is dropped, queued punctuation and all.
  harness.reply(commit, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '', 'the mode switch cancelled the old commit');
});

test('a scheme change clears the old composition and candidates at once', async () => {
  const harness = await start();

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.candidateButtons().length, 2);
  assert.equal(harness.codeText(), 'nei');

  // Queue punctuation behind a commit, then change scheme. The old candidates must disappear
  // immediately, and the queued punctuation with them.
  harness.elements.editor.focus();
  harness.press(harness.elements.editor, '!');
  const commit = harness.lastPost('commit');
  const scheme = harness.elements.scheme;
  scheme.value = 'jyutping';
  harness.dispatch(scheme, 'change', { target: scheme });

  assert.equal(harness.codeText(), '', 'the old romanisation is cleared at once');
  assert.equal(harness.candidateButtons().length, 0, 'the old candidates are cleared at once');
  const reset = harness.lastPost('reset');
  assert.equal(reset.scheme, 'jyutping');
  harness.reply(reset, { raw: '' });
  assert.equal(harness.editorText(), '', 'the new scheme reset must not release old queued punctuation');

  harness.reply(commit, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '', 'the old scheme commit and its punctuation are dropped');
});

test('a consumed IME composition stays consumed in smart mode', async () => {
  const harness = await start();
  const { code, modes } = harness.elements;
  code.focus();

  // The IME opens a composition in the code field...
  harness.dispatch(code, 'compositionstart');
  const keysBefore = harness.commands().filter(command => command.type === 'key').length;

  // ...a mode reset consumes the field and arms the stale latch...
  harness.dispatch(modes, 'click', { target: modeButton(harness, 'smart') });
  assert.equal(harness.codeText(), '');

  // ...then the IME ends the composition and restores the text it still owed.
  harness.dispatch(code, 'compositionend');
  harness.typeCode('nei');

  assert.equal(harness.commands().filter(command => command.type === 'key').length, keysBefore,
    'the late input must not feed the cancelled composition to the engine');
  assert.equal(harness.codeText(), '', 'the spent code stays spent');
  assert.equal(harness.workerRaw(), '', 'the Worker has no revived romanisation');
  assert.equal(harness.candidateButtons().length, 0);
});

test('a Worker snapshot does not remove the candidate button under a finger', async () => {
  const harness = await start();
  const { candidates } = harness.elements;

  harness.typeCode('nei');
  const keyI = harness.lastPost('key');
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  const buttons = harness.candidateButtons();
  assert.equal(buttons.length, 2);
  const pressed = buttons[0];

  harness.dispatch(pressed, 'pointerdown', { isPrimary: true, button: 0, pointerId: 5 });
  // A Worker snapshot arrives while the finger is down. It updates the state, but the list must
  // not be rebuilt before the click.
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你'] });
  assert.equal(harness.candidateButtons().length, 2, 'the pressed list is not rebuilt mid-tap');
  assert.ok(candidates.contains(pressed), 'the pressed button is still there');

  // The tap is cancelled: the held snapshot renders then.
  harness.dispatch(harness.document, 'pointercancel', { pointerId: 5 });
  assert.equal(harness.candidateButtons().length, 1, 'the deferred snapshot renders after the tap');
  assert.equal(candidates.contains(pressed), false);
});

test('a click on an outrun candidate submits the character the button showed', async () => {
  const harness = await start();

  // The list the user sees is drawn from "ne": the first button shows 呢.
  harness.typeCode('ne');
  const keyE = harness.lastPost('key');
  harness.reply(keyE, { raw: 'ne', text: '呢', candidates: ['呢', '咧'] });
  const buttons = harness.candidateButtons();
  assert.equal(buttons.length, 2);
  assert.equal(buttons[0].textContent, '1呢');
  const pressed = buttons[0];

  // A newer "nei" code is fed, and the finger goes down on the old button before its reply. The
  // reply then arrives while the finger is still down: its first candidate is 你, but the render
  // is held back so the pressed button still shows 呢.
  harness.typeCode('nei');
  const keyI = harness.lastPost('key');
  harness.dispatch(pressed, 'pointerdown', { isPrimary: true, button: 0, pointerId: 7 });
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.candidateButtons()[0].textContent, '1呢', 'the held list still shows 呢');

  // The click must name both the list it was drawn from and the character it showed; sending
  // position 0 alone would make the Worker commit 你 from the newer table.
  harness.dispatch(pressed, 'click');
  const select = harness.lastPost('select');
  assert.equal(select.index, 0);
  assert.equal(select.value, '呢', 'the click carries the character the button showed');
  assert.equal(select.version, keyE.seq, 'the click carries the version of the drawn list');

  harness.reply(select, { raw: '', commit: '呢' });
  assert.equal(harness.editorText(), '呢', 'the shown character is committed, not the new first one');
});

test('a digit on an outrun list selects the candidate the digit showed', async () => {
  const harness = await start();
  const { editor } = harness.elements;

  harness.typeCode('ne');
  const keyE = harness.lastPost('key');
  harness.reply(keyE, { raw: 'ne', text: '呢', candidates: ['呢', '咧'] });
  const pressed = harness.candidateButtons()[0];

  harness.typeCode('nei');
  const keyI = harness.lastPost('key');
  harness.dispatch(pressed, 'pointerdown', { isPrimary: true, button: 0, pointerId: 9 });
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.candidateButtons()[0].textContent, '1呢', 'the held list still shows 呢');

  editor.focus();
  harness.press(editor, '1');
  const select = harness.lastPost('select');
  assert.equal(select.index, 0);
  assert.equal(select.value, '呢', 'the digit refers to the visible candidate');
  assert.equal(select.version, keyE.seq);

  harness.reply(select, { raw: '', commit: '呢' });
  assert.equal(harness.editorText(), '呢', 'the digit commits the visible character');
});

test('a normal compositionend followed by a trailing space commits the composition', async () => {
  const harness = await start();
  const { code, editor } = harness.elements;
  code.focus();

  // The phone IME composes "nei" in the code field, then ends the composition.
  harness.dispatch(code, 'compositionstart');
  code.value = 'nei';
  harness.dispatch(code, 'compositionend');
  const keyI = harness.lastPost('key');
  assert.ok(keyI, 'compositionend fed the romanisation to the Worker');
  harness.reply(keyI, { raw: 'nei', text: '你', candidates: ['你'] });

  // The IME then commits the word with a trailing space. That space is Space: commit the
  // composition instead of sanitising it away and leaving the Worker untouched.
  harness.typeCode('nei ');
  const commit = harness.lastPost('commit');
  assert.ok(commit, 'the trailing space requested a commit');
  assert.equal(harness.codeText(), '', 'the committed code is spent');
  assert.equal(harness.commands().filter(command => command.type === 'key' && command.cp === 32).length, 0,
    'the space is not fed to the engine as a code character');

  harness.reply(commit, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '你', 'the composition lands in the editor');
});

test('a Worker trap clears the composition, candidates and queued punctuation', async () => {
  const harness = await start();
  const { editor } = harness.elements;

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.candidateButtons().length, 2);

  editor.focus();
  harness.press(editor, '!'); // queue punctuation behind a commit that will never arrive
  harness.error('wasm trap');

  assert.equal(harness.codeText(), '', 'the dead engine leaves no romanisation in the field');
  assert.equal(harness.candidateButtons().length, 0, 'the dead engine leaves no candidate buttons');
  assert.equal(harness.editorText(), '');
  assert.match(harness.elements.loading.textContent, /載入失敗/);
});

test('a failed load offers a retry that replaces the dead worker', async () => {
  const harness = await start();
  const { loading, smartRetry, candidates, status } = harness.elements;
  harness.error('載入逾時（45 秒）。');

  assert.equal(smartRetry.hidden, false, 'the retry is offered after a failure');
  assert.match(loading.textContent, /重試/);
  assert.match(loading.textContent, /新耶魯/);
  // The timeout message is already a sentence; the page must not add a second stop.
  assert.match(loading.textContent, /逾時（45 秒）。可㩒/);
  assert.doesNotMatch(loading.textContent, /。。/);
  assert.match(candidates.textContent, /載入失敗/);
  assert.match(status.textContent, /載入失敗/);

  const dead = harness.worker;
  harness.dispatch(smartRetry, 'click');
  const fresh = harness.latestWorker();
  assert.notEqual(fresh, dead, 'the retry starts a new worker');
  assert.equal(dead.terminated, true, 'the dead worker is torn down');
  assert.equal(smartRetry.hidden, true, 'the retry is withdrawn while loading');
  assert.match(loading.textContent, /載入中|載入智慧粵語/);
  // The replacement is what the page renders, so the dead client's failure text is gone from both
  // the candidate area and its announcement.
  assert.doesNotMatch(candidates.textContent, /載入失敗/);
  assert.doesNotMatch(status.textContent, /載入失敗/);

  // The fresh worker loads normally and the page types into it.
  harness.worker = fresh;
  harness.ready();
  assert.equal(loading.textContent, '');
  harness.typeCode('nei');
  assert.equal(fresh.posted.filter(message => message.type === 'key').length, 3,
    'keystrokes go to the replacement worker');
});

test('a retry that cannot build a Worker shows the failure and the retry at once', async () => {
  const harness = await start();
  const { loading, smartRetry } = harness.elements;
  harness.error('載入逾時（45 秒）。');

  const RealWorker = globalThis.Worker;
  globalThis.Worker = class { constructor() { throw new Error('Worker 唔支援'); } };
  try {
    harness.dispatch(smartRetry, 'click');
  } finally {
    globalThis.Worker = RealWorker;
  }

  // createSmartClient reports the missing Worker on a microtask, but the fallback is failed from
  // the start. The page must show that failure and its retry now, never a loading state.
  assert.match(loading.textContent, /載入失敗/);
  assert.match(loading.textContent, /Worker 唔支援/);
  assert.equal(smartRetry.hidden, false, 'the retry is offered again');
  assert.doesNotMatch(loading.textContent, /載入中/);

  await Promise.resolve();
  assert.match(loading.textContent, /Worker 唔支援/, 'the client\'s own report repeats the same reason');
  assert.doesNotMatch(loading.textContent, /。。/);
  assert.equal(smartRetry.hidden, false);
});

test('a second digit cannot select again before the first select replies', async () => {
  const harness = await start();
  const { editor } = harness.elements;

  harness.typeCode('neihou');
  harness.reply(harness.lastPost('key'), { raw: 'neihou', text: '你好', candidates: ['你好', '你'] });
  assert.equal(harness.candidateButtons().length, 2);

  // Two presses land before the Worker answers the first one. The composition is already spent
  // by the first select, so the second must be swallowed instead of posting a second select.
  editor.focus();
  harness.press(editor, '1');
  harness.press(editor, '1');
  assert.equal(harness.commands().filter(command => command.type === 'select').length, 1,
    'the second digit must not submit a second select');

  const select = harness.lastPost('select');
  harness.reply(select, { raw: '', commit: '你好' });
  assert.equal(harness.editorText(), '你好', 'the composition is committed once, not twice');

  // Once the reply lands, the guard is spent and a digit is ordinary text again.
  harness.press(editor, '1');
  assert.equal(harness.editorText(), '你好1');
});

test('Clear cancels a commit that is still in flight after Enter', async () => {
  const harness = await start();
  const { editor, clear } = harness.elements;

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });

  // Enter commits the composition, which empties the composition before the commit lands.
  editor.focus();
  harness.press(editor, 'Enter');
  const commit = harness.lastPost('commit');
  assert.ok(commit, 'Enter posted the commit');
  assert.equal(harness.codeText(), 'nei', 'the field holds the code until the reply');

  // Clear must still advance the epoch and cancel that commit, even though the composition is
  // already empty and the editor has no text yet.
  harness.dispatch(clear, 'click');
  const cleared = harness.lastPost('clear');
  assert.ok(cleared, 'Clear reached the Worker despite the empty composition');
  assert.ok(cleared.epoch > commit.epoch, 'Clear advanced the epoch to cancel the commit');

  harness.reply(commit, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '', 'the cancelled commit does not land after Clear');
  assert.equal(harness.codeText(), '', 'the spent code is not restored');
});

test('a late trailing-space input after a candidate tap does not replay the code', async () => {
  const harness = await start();
  const { code, candidates } = harness.elements;

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  const pressed = harness.candidateButtons()[0];

  // A tap on the candidate: down, up, then the click that consumes the code. There is no IME
  // composition open, so the stale-composition latch is not armed.
  code.focus();
  harness.dispatch(pressed, 'pointerdown', { isPrimary: true, button: 0, pointerId: 11 });
  harness.dispatch(harness.document, 'pointerup', { pointerId: 11 });
  harness.dispatch(pressed, 'click');
  const select = harness.lastPost('select');
  assert.ok(select, 'the tap selected a candidate');
  assert.equal(harness.codeText(), '');

  // The mobile IME then delivers the trailing-space input for the word it had composed. The
  // field text was already spent by the tap, so replaying it would feed the whole code again.
  const before = harness.commands().length;
  harness.typeCode('nei ');
  assert.deepEqual(harness.commands().slice(before), [], 'the late input posts no operation');
  assert.equal(harness.codeText(), '', 'the spent code stays out of the field');

  harness.reply(select, { raw: '', commit: '你' });
  assert.equal(harness.editorText(), '你', 'only the tapped candidate is committed');
  assert.equal(harness.candidateButtons().length, 0);
});
