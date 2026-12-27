// The 混 (BlendedMixed) layer runs on the shipped wasm and the lazy Cangjie sidecar. These tests
// drive the same public methods the Worker uses, so they cover the real upstream rules on the real
// tables: Cangjie locks first, Cantonese acronyms follow, English translation is opt-in, and an
// ASCII token keeps its digits and punctuation instead of turning into Chinese.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

import { loadEngine } from '../scripts/smart-wasm.mjs';

const WASM = new URL('../public/data/smartcantonese.wasm', import.meta.url);
const LEXICON = new URL('../public/data/smartcantonese.lex', import.meta.url);
const CANGJIE = new URL('../public/data/blended-cangjie.lex', import.meta.url);

const type = (engine, text) => {
  for (const char of text) engine.key(char.codePointAt(0));
};
const start = async ({ english = false, abbreviations = true } = {}) => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  engine.loadCangjieBrotli(readFileSync(CANGJIE));
  engine.setMode('blended');
  engine.setAbbreviations(abbreviations);
  engine.setEnglish(english);
  engine.reset(0);
  return engine;
};
const indexOf = (engine, text) => engine.candidates().indexOf(text);

test('the Cangjie sidecar loads and reports itself in the engine info', async () => {
  const { engine, info } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  assert.equal(info.cangjie, false);
  assert.equal(info.mode, 'smart');
  const loaded = engine.loadCangjieBrotli(readFileSync(CANGJIE));
  assert.equal(loaded.cangjie, true);
  engine.setMode('blended');
  engine.setEnglish(true);
  assert.equal(engine.info().mode, 'blended');
  assert.equal(engine.info().english, true);
});

test('tlw locks Cangjie first and still offers 銅鑼灣 from the Cantonese layer', async () => {
  const engine = await start();
  type(engine, 'tlw');
  const candidates = engine.candidates();
  const annotations = engine.annotations();

  // Upstream's rule is Cangjie-first: the exact Cangjie code is #1 and is labelled 倉.
  assert.equal(annotations[0], 'tlw · 倉');
  const wan = indexOf(engine, '銅鑼灣');
  assert.ok(wan > 0, '銅鑼灣 is a blended candidate');
  assert.equal(annotations[wan], 'tlw · 粵');

  engine.select(wan);
  assert.equal(engine.takeCommit(), '銅鑼灣');
  assert.equal(engine.candidates().length, 0);
});

test('but reaches 但係 only when the English switch is on', async () => {
  const off = await start({ english: false });
  type(off, 'but');
  assert.equal(indexOf(off, '但係'), -1, 'the opt-in default must not translate English');
  assert.ok(!off.annotations().some(annotation => annotation.includes('英譯')));

  const on = await start({ english: true });
  type(on, 'but');
  const index = indexOf(on, '但係');
  assert.equal(index, 0, 'an exact English word is the first candidate when English is on');
  assert.match(on.annotations()[index], /but · 英譯/);
  on.select(index);
  assert.equal(on.takeCommit(), '但係');
});

test('punctuation commits the first candidate the switch is actually showing', async () => {
  const off = await start({ english: false });
  type(off, 'but');
  const first = off.candidates()[0];
  assert.notEqual(first, '但係', 'the English layer must stay off at the boundary too');
  off.key(','.codePointAt(0));
  assert.equal(off.takeCommit(), `${first}，`);

  const on = await start({ english: true });
  type(on, 'but');
  on.key(','.codePointAt(0));
  assert.equal(on.takeCommit(), '但係，');
});

test('an exact Cangjie code keeps its first slot, and English never displaces it', async () => {
  const engine = await start({ english: true });
  type(engine, 'a');
  assert.equal(engine.candidates()[0], '日');
  assert.equal(engine.annotations()[0], 'a · 倉');
  engine.select(0);
  assert.equal(engine.takeCommit(), '日');
});

test('email, URL and numbered tokens keep every ASCII character and commit as one token', async () => {
  const engine = await start();
  type(engine, 'tklau315@gmail.com');
  assert.equal(engine.raw(), 'tklau315@gmail.com');
  assert.deepEqual(engine.candidates(), ['tklau315@gmail.com']);
  assert.deepEqual(engine.annotations(), ['EN']);
  engine.key(','.codePointAt(0));
  assert.equal(engine.takeCommit(), 'tklau315@gmail.com，');

  for (const token of ['iphone17', 'keykey_mac', 'www.gov.hk', 'gpt4', 'https://keithli.com/KeyKeyWin?v=1']) {
    engine.reset(0);
    type(engine, token);
    assert.deepEqual(engine.candidates(), [token], `${token} stays one literal token`);
    assert.deepEqual(engine.annotations(), ['EN']);
    engine.commitRaw();
    assert.equal(engine.takeCommit(), token);
  }
});

test('a plain z code stays with Cantonese, while zx asks Cangjie only', async () => {
  const engine = await start();
  type(engine, 'za');
  assert.ok(engine.candidates().length > 0);
  assert.ok(!engine.candidates().includes('あ'), 'the non-zx z prefix must not reach Cangjie kana');
  assert.ok(!engine.annotations().some(annotation => annotation.endsWith(' · 倉')),
    'a non-zx z code must not ask the Cangjie tables');

  engine.reset(0);
  type(engine, 'zx');
  assert.deepEqual(engine.candidates(), ['zx'], 'the real tables carry no zx punctuation for zx alone');
  assert.deepEqual(engine.annotations(), ['EN']);
});

test('a wildcard after a code searches Cangjie instead of committing punctuation', async () => {
  for (const wildcard of ['?', '*']) {
    const engine = await start();
    type(engine, `ab${wildcard}`);
    assert.equal(engine.raw(), `ab${wildcard}`, `${wildcard} stays in the composition`);
    assert.equal(engine.takeCommit(), '', `${wildcard} does not commit the candidate and a punctuation mark`);
    assert.ok(engine.candidates().length > 0, `ab${wildcard} runs the wildcard lookup`);
  }
});

test('English on also annotates the SmartCantonese candidate list, and off leaves it alone', async () => {
  const off = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  off.engine.setMode('smart');
  off.engine.setEnglish(false);
  off.engine.reset(0);
  type(off.engine, 'forget');
  assert.equal(indexOf(off.engine, '忘記'), -1);

  const on = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  on.engine.setMode('smart');
  on.engine.setEnglish(true);
  on.engine.reset(0);
  type(on.engine, 'forget');
  const index = indexOf(on.engine, '忘記');
  assert.ok(index >= 0, 'SmartCantonese gets the @E: candidate when English is on');
  assert.match(on.engine.annotations()[index], /forget · 英譯/);
});
