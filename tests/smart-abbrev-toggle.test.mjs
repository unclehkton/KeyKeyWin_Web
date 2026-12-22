// Behaviour test for the page's 簡拼 switch: it starts on, a change made before the engine is
// ready is carried by the readiness reset, a live change is forwarded without clearing what the
// user is typing, and the switch is part of the SmartCantonese toolbar only.

import test from 'node:test';
import assert from 'node:assert/strict';

import { createHarness } from './support/fake-dom.mjs';

const modeButton = (harness, mode) =>
  harness.elements.modes.querySelectorAll('[data-mode]').find(button => button.dataset.mode === mode);

test('the 簡拼 toggle defaults on and reaches the worker before and after readiness', async () => {
  const harness = createHarness();
  await harness.load();
  const { abbrev, abbrevLabel, code, editor } = harness.elements;

  // SmartCantonese is the initial mode, so the switch is offered and checked.
  assert.equal(abbrev.checked, true, 'the page defaults 簡拼 on');
  assert.equal(abbrevLabel.hidden, false, 'the switch is visible in the smart mode');
  assert.equal(harness.lastPost('abbreviations'), null, 'nothing is sent before the engine is ready');

  // A change before readiness waits for the reset that follows the ready message.
  abbrev.checked = false;
  harness.dispatch(abbrev, 'change');
  assert.equal(harness.lastPost('abbreviations'), null);
  harness.ready();
  assert.equal(harness.lastPost('reset').abbreviations, false,
    'the readiness reset carries the switch the user already chose');

  // Turning it back on is a live message, not a reset, so the composition in progress stays.
  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  assert.equal(harness.codeText(), 'nei');
  abbrev.checked = true;
  harness.dispatch(abbrev, 'change');
  const live = harness.lastPost('abbreviations');
  assert.equal(live.enabled, true);
  assert.equal(harness.codeText(), 'nei', 'toggling must not clear the composition');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), ['1你', '2呢']);

  // The worker's re-decoded snapshot for the toggle lands normally.
  harness.reply(live, { raw: 'nei', text: '你', candidates: ['你', '呢', '膩'] });
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), ['1你', '2呢', '3膩']);
  editor.focus();
  harness.press(editor, '3');
  assert.equal(harness.lastPost('select').index, 2);
});

test('the 簡拼 switch is hidden outside the smart mode', async () => {
  const harness = createHarness();
  await harness.load();
  const { abbrevLabel, modes } = harness.elements;
  const realFetch = globalThis.fetch;
  globalThis.fetch = async () => { throw new Error('offline test'); };
  try {
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'newyale') });
    assert.equal(abbrevLabel.hidden, true, 'the table modes do not use the smart switch');
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'smart') });
    assert.equal(abbrevLabel.hidden, false, 'returning to the smart mode offers it again');
  } finally {
    globalThis.fetch = realFetch;
  }
});
