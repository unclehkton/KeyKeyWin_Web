// Behaviour tests for the upstream v1.2.x keys and switches of 智慧粵語 and 混: Space turns to
// the next candidate page instead of committing, the Jyutping annotation follows its own switch,
// and the first reset carries the upstream defaults for lazy sounds and abbreviations. They
// import the real public/app.js into the fake DOM and drive it through key presses, the switches
// and Worker replies.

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

// Types a code and answers the Worker with a list of `count` candidates.
// The label a candidate button shows: digits 1–9, then 0 for the tenth of a page.
const shown = (list, offset = 0) =>
  list.map((value, index) => `${String((offset + index) % 10 + 1).replace('10', '0')}${value}`);

function compose(harness, count) {
  harness.typeCode('nei');
  const list = Array.from({ length: count }, (_, index) => `字${index}`);
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你好', candidates: list });
  harness.elements.editor.focus();
  return list;
}

test('Space turns the candidate pages of 智慧粵語 and never commits', async () => {
  const harness = await start();
  const list = compose(harness, 23);

  // Three pages: the first ten candidates, then the next ten, then the last three.
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list.slice(0, 10)));
  const posts = () => harness.worker.posted.filter(message => ['commit', 'select'].includes(message.type));

  harness.press(harness.elements.editor, ' ');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list.slice(10, 20), 10));
  assert.equal(harness.lastPost('commit'), null, 'Space posted no commit');
  assert.equal(harness.lastPost('select'), null, 'Space selected nothing');

  harness.press(harness.elements.editor, ' ');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list.slice(20), 20));

  // The last page wraps to the first, as upstream does.
  harness.press(harness.elements.editor, ' ');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list.slice(0, 10)));
  assert.equal(posts().length, 0, 'paging posted no commit or select');

  // A digit on a later page selects from the list that page shows.
  harness.press(harness.elements.editor, ' ');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list.slice(10, 20), 10));
  harness.press(harness.elements.editor, '1');
  assert.equal(harness.lastPost('select').index, 10, 'digit 1 on the second page selects list position 10');
  harness.reply(harness.lastPost('select'), { raw: '', commit: '字10' });
  assert.equal(harness.editorText(), '字10');
});

test('Space on a single page keeps a 智慧粵語 composition for Enter or a digit', async () => {
  const harness = await start();
  compose(harness, 2);

  harness.press(harness.elements.editor, ' ');
  assert.equal(harness.lastPost('commit'), null, 'Space did not commit a single-page list');
  assert.equal(harness.codeText(), 'nei', 'the composition stays in the field');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), ['1字0', '2字1']);

  // Enter still commits the composed text.
  harness.press(harness.elements.editor, 'Enter');
  const commit = harness.lastPost('commit');
  assert.equal(commit.raw, false);
  harness.reply(commit, { raw: '', commit: '你好' });
  assert.equal(harness.editorText(), '你好');

  // With no composition, Space is ordinary text: it commits and selects nothing.
  const posts = () => harness.worker.posted.filter(message => ['commit', 'select', 'key'].includes(message.type));
  const before = posts().length;
  harness.press(harness.elements.editor, ' ');
  assert.equal(posts().length, before, 'an idle Space is left to the editor');
  assert.equal(harness.editorText(), '你好 ');
});

test('Space pages a long 混 list and commits the first candidate of a single page', async () => {
  const harness = await start();
  const { editor } = harness.elements;
  harness.dispatch(harness.elements.modes, 'click', { target: modeButton(harness, 'blended') });
  const reset = harness.lastPost('reset');
  harness.worker.onmessage({ data: { type: 'mode-ready', mode: 'blended', epoch: reset.epoch, seq: reset.seq } });
  editor.focus();

  // Twelve candidates make two pages, so Space turns the page and commits nothing.
  harness.press(editor, 't');
  const long = Array.from({ length: 12 }, (_, index) => `字${index}`);
  harness.reply(harness.lastPost('key'), { raw: 't', candidates: long, mode: 'blended' });
  harness.press(editor, ' ');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(long.slice(10), 10));
  assert.equal(harness.lastPost('commit'), null, 'Space did not commit a paged 混 list');

  // One page: 混 commits its first candidate, as upstream does, with the composed reading.
  harness.press(editor, 'Escape');
  harness.press(editor, 'n');
  harness.reply(harness.lastPost('key'), { raw: 'n', candidates: ['你', '呢'], annotations: ['nei · 粵', 'nei · 粵'], mode: 'blended' });
  harness.press(editor, ' ');
  const commit = harness.lastPost('commit');
  assert.ok(commit, 'Space committed the single-page 混 list');
  assert.equal(commit.raw, false);
  harness.reply(commit, { raw: '', commit: '你', mode: 'blended' });
  assert.equal(harness.editorText(), '你');
});

test('the first reset carries the upstream v1.2.1 defaults', async () => {
  const harness = createHarness();
  await harness.load();
  const reset = harness.ready();
  const message = harness.lastPost('reset');
  assert.equal(message.abbreviations, true, 'initial abbreviations start on');
  assert.equal(message.fuzzy, true, 'lazy-sound tolerance starts on');
  assert.equal(message.pronunciation, false, 'the Jyutping annotation starts off, like upstream');
  assert.equal(harness.elements.abbrev.checked, true);
  assert.equal(harness.elements.pronunciation.checked, false);
  assert.equal(harness.elements.pronunciationLabel.hidden, false, 'the annotation switch shows in the smart mode');
  assert.equal(reset.pronunciation, false);
});

test('the 粵拼標註 switch reaches the Worker and annotates the live candidates', async () => {
  const harness = await start();
  const { pronunciation, pronunciationLabel } = harness.elements;
  const list = compose(harness, 2);
  assert.equal(pronunciationLabel.hidden, false);
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list));

  // The switch is live: it posts one message and does not clear what is being typed.
  pronunciation.checked = true;
  harness.dispatch(pronunciation, 'change');
  const live = harness.lastPost('pronunciation');
  assert.equal(live.enabled, true);
  assert.equal(harness.codeText(), 'nei', 'the switch keeps the composition');
  assert.equal(harness.lastPost('commit'), null);

  // The Worker answers with the same candidates and one reading each.
  harness.reply(live, { raw: 'nei', text: '你好', candidates: list, annotations: ['nei5', 'nei1'] });
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), ['1字0nei5', '2字1nei1']);
  assert.equal(harness.candidateButtons()[0].getAttribute('aria-label'), '按 1 選 字0（nei5）');

  // Switching it off removes the readings without touching the order.
  pronunciation.checked = false;
  harness.dispatch(pronunciation, 'change');
  const off = harness.lastPost('pronunciation');
  assert.equal(off.enabled, false);
  harness.reply(off, { raw: 'nei', text: '你好', candidates: list, annotations: ['', ''] });
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), shown(list));
});

test('the 粵拼標註 switch is offered in 智慧粵語 only and does not survive the page', async () => {
  const harness = await start();
  const { pronunciation, pronunciationLabel } = harness.elements;

  pronunciation.checked = true;
  harness.dispatch(pronunciation, 'change');
  assert.equal(harness.lastPost('pronunciation').enabled, true);

  harness.dispatch(harness.elements.modes, 'click', { target: modeButton(harness, 'newyale') });
  assert.equal(pronunciationLabel.hidden, true, 'the table modes do not offer the annotation');
  harness.dispatch(harness.elements.modes, 'click', { target: modeButton(harness, 'smart') });
  assert.equal(pronunciationLabel.hidden, false);
  assert.equal(harness.lastPost('reset').pronunciation, true, 'returning to the smart mode keeps the switch for this page');

  // pagehide forgets the setting with everything else the page held.
  harness.window.dispatchEvent('pagehide', { persisted: true });
  assert.equal(pronunciation.checked, false);
  harness.window.dispatchEvent('pageshow', { persisted: true });
  assert.equal(harness.lastPost('reset').pronunciation, false);
});
