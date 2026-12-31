// Upstream v1.1.1/v1.1.3 behaviour that the web build has to keep: live `.cin` prefix
// continuity, dead-key rejection without losing the valid prefix, the post-exact 混 Cangjie tail,
// and the post-commit reading hint (shown after a commit, dropped on pagehide).

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

import { createHarness } from './support/fake-dom.mjs';
import { loadEngine, SCHEMES } from '../scripts/smart-wasm.mjs';

const tick = () => new Promise(resolve => setTimeout(resolve, 0));
const modeButton = (harness, mode) =>
  harness.elements.modes.querySelectorAll('[data-mode]').find(button => button.dataset.mode === mode);

const relaxhk = JSON.parse(readFileSync(new URL('../public/data/relaxhk.json', import.meta.url), 'utf8'));
const realFetch = globalThis.fetch;
const useTableFetch = () => {
  globalThis.fetch = async url => {
    if (String(url).endsWith('relaxhk.json')) return { ok: true, json: async () => relaxhk };
    throw new Error(`unexpected fetch: ${url}`);
  };
};

const openRelaxhk = async () => {
  useTableFetch();
  const harness = createHarness();
  await harness.load();
  harness.ready();
  harness.dispatch(harness.elements.modes, 'click', { target: modeButton(harness, 'relaxhk') });
  await tick();
  harness.elements.editor.focus();
  return harness;
};

test('a live 鬆馳耶魯 prefix keeps its completions across a zero-exact gap', async () => {
  const harness = await openRelaxhk();
  // `cheu` and `cheun` have no exact entry in RelaxHK; only the longer `cheung` (長) does. Every
  // intermediate prefix must still show the completion instead of closing the list.
  for (const letter of 'cheun') {
    harness.press(harness.elements.editor, letter);
    const live = harness.candidateButtons().map(button => button.textContent);
    assert.ok(live.length > 0, `${harness.codeText()} must keep a live candidate list`);
    if (harness.codeText() === 'cheun') {
      assert.ok(live.some(value => value.includes('長')),
        `cheun has no exact entry but must keep the cheung completion, got ${live.slice(0, 3)}`);
    }
  }

  assert.equal(harness.codeText(), 'cheun');
  const values = harness.candidateButtons().map(button => button.textContent);
  assert.ok(values.some(value => value.includes('長')), `cheun must surface cheung -> 長, got ${values.slice(0, 3)}`);

  // A key that no longer continues any entry is rejected in place: the valid prefix, its code and
  // its candidates all stay on screen instead of becoming a silent dead buffer.
  harness.press(harness.elements.editor, 'z');
  assert.equal(harness.codeText(), 'cheun', 'the dead extension is not appended');
  assert.equal(harness.candidateButtons().length, values.length, 'the candidates stay visible');

  harness.press(harness.elements.editor, '1');
  assert.equal(harness.editorText(), '長');
  assert.equal(harness.elements.reading.hidden, false);
  assert.equal(harness.elements.reading.textContent, '讀音：長 cheung（鬆馳耶魯）',
    'the hint shows the full table key, not just the letters typed so far');
});

test('a dead extension after an exact code keeps that code and its candidates', async () => {
  const harness = await openRelaxhk();
  for (const letter of 'ngo') harness.press(harness.elements.editor, letter);
  assert.equal(harness.codeText(), 'ngo');
  const before = harness.candidateButtons().map(button => button.textContent);
  assert.ok(before.length > 0, 'ngo has candidates');

  harness.press(harness.elements.editor, 'q');
  assert.equal(harness.codeText(), 'ngo', 'ngoq is not a prefix of any entry');
  assert.deepEqual(harness.candidateButtons().map(button => button.textContent), before,
    'the open candidate panel is preserved');
  assert.equal(harness.editorText(), '', 'nothing is committed by the rejected key');
});

test('a dead first letter is consumed without starting a composition', async () => {
  const harness = await openRelaxhk();
  harness.press(harness.elements.editor, 'i');

  assert.equal(harness.codeText(), '', 'relaxhk has no entry starting with i');
  assert.equal(harness.candidateButtons().length, 0, 'no dead buffer is shown');
  assert.equal(harness.editorText(), '', 'the letter never reaches the editor');
});

test('the phone code field rejects a dead extension too', async () => {
  const harness = await openRelaxhk();
  const { code } = harness.elements;
  code.focus();

  harness.typeCode('cheun');
  assert.equal(harness.codeText(), 'cheun');
  assert.ok(harness.candidateButtons().some(button => button.textContent.includes('長')));

  harness.typeCode('cheunz');
  assert.equal(harness.codeText(), 'cheun', 'the field returns to the last valid prefix');
  assert.ok(harness.candidateButtons().some(button => button.textContent.includes('長')),
    'the candidates for the valid prefix stay visible');
});

test('an engine candidate click puts focus back where the user was typing', async () => {
  globalThis.fetch = realFetch;
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { editor, reading } = harness.elements;
  editor.focus();

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你'] });
  harness.dispatch(harness.candidateButtons()[0], 'click');
  harness.reply(harness.lastPost('select'), {
    raw: '', text: '', candidates: [], commit: '你', commitReading: '你 neih5',
  });

  assert.equal(harness.document.activeElement, editor, 'the next word can be typed without another click');
  assert.equal(reading.textContent, '讀音：你 neih5');
});

test('a committed smart candidate shows its reading, and pagehide clears it', async () => {
  globalThis.fetch = realFetch;
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { editor, reading } = harness.elements;
  editor.focus();

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你', '呢'] });
  harness.press(editor, '1');
  harness.reply(harness.lastPost('select'), {
    raw: '', text: '', candidates: [], commit: '你', commitReading: '你 neih5',
  });

  assert.equal(harness.editorText(), '你');
  assert.equal(reading.hidden, false);
  assert.equal(reading.textContent, '讀音：你 neih5');

  harness.window.dispatchEvent('pagehide', { persisted: true });
  assert.equal(reading.hidden, true, 'pagehide hides the hint');
  assert.equal(reading.textContent, '', 'pagehide leaves no reading text in the stored page');
});

test('a new composition drops the previous commit reading', async () => {
  globalThis.fetch = realFetch;
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { editor, reading } = harness.elements;
  editor.focus();

  harness.typeCode('nei');
  harness.reply(harness.lastPost('key'), { raw: 'nei', text: '你', candidates: ['你'] });
  harness.press(editor, '1');
  harness.reply(harness.lastPost('select'), { raw: '', text: '', candidates: [], commit: '你', commitReading: '你 neih5' });
  assert.equal(reading.hidden, false);

  harness.press(editor, 'h');
  harness.reply(harness.lastPost('key'), { raw: 'h', text: '', candidates: ['哈'] });
  assert.equal(reading.hidden, true, 'the hint belongs to the last commit, not the live code');
});

test('the 混 post-exact Cangjie tail sits after Cantonese and before the trailing EN', async () => {
  const { engine } = await loadEngine({
    wasm: new URL('../public/data/smartcantonese.wasm', import.meta.url),
    lexicon: new URL('../public/data/smartcantonese.lex', import.meta.url),
  });
  engine.loadCangjieBrotli(readFileSync(new URL('../public/data/blended-cangjie.lex', import.meta.url)));
  engine.setMode('blended');
  engine.setAbbreviations(true);
  engine.reset(SCHEMES.indexOf('newyale'));

  for (const char of 'rrr') engine.key(char.codePointAt(0));
  const rrr = engine.candidates();
  const annotations = engine.annotations();
  assert.equal(rrr[0], '品', 'the exact Cangjie match stays locked at #1');
  for (const expected of ['喿', '𠻝', '嘽', '碞', '㗊', '㗁', '喦', '嵒'])
    assert.ok(rrr.includes(expected), `rrr must surface the BIG5-HKSCS completion ${expected}`);
  assert.equal(rrr.at(-1), 'rrr', 'the raw ASCII EN candidate stays last');
  assert.ok(annotations.includes('rrrd (+木) · 倉'), 'the remaining-radical hint is shown');
  engine.clear();

  for (const char of 'tlw') engine.key(char.codePointAt(0));
  const tlw = engine.candidates();
  assert.equal(tlw[0], '苖');
  assert.equal(tlw[1], '銅鑼灣', 'Cantonese stays ahead of the post-exact tail');
  const wong = tlw.indexOf('黄');
  assert.ok(wong > 1, 'the Cangjie completion 黄 is behind 銅鑼灣');
  assert.equal(tlw.at(-1), 'tlw');
});
