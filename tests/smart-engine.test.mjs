// Phase 2 engine tests: the shipped wasm module and the shipped lexicon, driven in Node exactly as
// the browser worker drives them, must reproduce the desktop reference captured from the
// unmodified upstream decoder on the full original `KeyKeyLexicon.klm`.
//
// The fixture is regenerated with `node scripts/make-smart-fixture.mjs` (it needs the upstream
// `.klm`, which is not committed).

import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';

import { loadEngine, SCHEMES } from '../scripts/smart-wasm.mjs';

const WASM = new URL('../public/data/smartcantonese.wasm', import.meta.url);
const LEXICON = new URL('../public/data/smartcantonese.lex', import.meta.url);
const ENGLISH = new URL('../public/data/english.json', import.meta.url);
const CANGJIE = new URL('../public/data/blended-cangjie.lex', import.meta.url);
const MANIFEST = new URL('../public/data/smartcantonese-manifest.json', import.meta.url);
const REFERENCE = new URL('./fixtures/smart-reference.jsonl', import.meta.url);

const manifest = JSON.parse(await readFile(MANIFEST, 'utf8'));
const reference = (await readFile(REFERENCE, 'utf8'))
  .split('\n')
  .filter(line => line.trim())
  .map(line => JSON.parse(line));

const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');
const type = text => [...text].map(ch => ch.codePointAt(0));

test('the shipped artifacts match the manifest and load the whole Cantonese core', async () => {
  const lexiconBytes = await readFile(LEXICON);
  const wasmBytes = await readFile(WASM);
  const englishBytes = await readFile(ENGLISH);
  const cangjieBytes = await readFile(CANGJIE);
  assert.equal(sha256(lexiconBytes), manifest.lexicon.compressed_sha256);
  assert.equal(sha256(wasmBytes), manifest.wasm.sha256);
  assert.equal(sha256(englishBytes), manifest.english.sha256);
  assert.equal(sha256(cangjieBytes), manifest.cangjie.compressed_sha256);
  assert.equal(lexiconBytes.length, manifest.lexicon.compressed_bytes);
  assert.equal(wasmBytes.length, manifest.wasm.bytes);
  assert.equal(englishBytes.length, manifest.english.bytes);
  assert.equal(cangjieBytes.length, manifest.cangjie.compressed_bytes);

  const { info, loadMicros } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  // The full Cantonese core: no pruning and no quantisation.
  assert.equal(info.unigram_count, 466533);
  assert.equal(info.bigram_count, 11106);
  assert.equal(info.unigram_count, manifest.unigram_entries);
  assert.equal(info.bigram_count, manifest.bigram_entries);
  assert.match(info.version, /^1\.0\.38-win11-2026/);
  assert.ok(loadMicros > 0);

  // The first load is one lexicon plus one module, and stays far under the 25 MiB site budget.
  // The Cangjie sidecar is not part of it: 混 fetches that file only when it is chosen.
  const transport = lexiconBytes.length + wasmBytes.length;
  assert.ok(transport < 7 * 1024 * 1024, `${transport} bytes is over the 7 MiB first-load target`);
});

test('the shipped wasm reproduces the desktop reference on every fixture query', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  // The reference is the desktop default session, where initial abbreviations are off. Keep the
  // baseline explicit even though the module starts in that state.
  engine.setAbbreviations(false);
  const mismatches = [];
  let checked = 0;
  for (const record of reference) {
    const schemeId = SCHEMES.indexOf(record.s);
    assert.notEqual(schemeId, -1, `unknown scheme ${record.s}`);
    engine.reset(schemeId);
    for (const cp of type(record.q)) engine.key(cp);
    const actual = {
      text: engine.text(),
      preedit: engine.preedit(),
      incomplete: engine.incomplete(),
      candidates: engine.candidates().slice(0, record.candidates.length),
    };
    engine.takeCommit();
    checked += 1;
    if (actual.text !== record.text || actual.preedit !== record.preedit
      || actual.incomplete !== record.incomplete
      || JSON.stringify(actual.candidates) !== JSON.stringify(record.candidates)) {
      mismatches.push({ scheme: record.s, query: record.q, expected: record, actual });
    }
  }
  assert.ok(checked >= 700, `only ${checked} fixture records`);
  assert.equal(mismatches.length, 0,
    `${mismatches.length} of ${checked} queries differ from the desktop reference; first: `
    + JSON.stringify(mismatches[0]));
});

test('the composer API matches the desktop session rules', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  const newyale = SCHEMES.indexOf('newyale');
  const jyutping = SCHEMES.indexOf('jyutping');

  // NewYale spells tones with letters, so "neihou" is the two-syllable sentence 你好.
  engine.reset(newyale);
  for (const cp of type('neihou')) assert.equal(engine.key(cp), 1);
  assert.equal(engine.text(), '你好');
  assert.equal(engine.raw(), 'neihou');
  assert.equal(engine.incomplete(), false);
  assert.equal(engine.takeCommit(), '', 'typing inside the buffer must not commit');
  assert.equal(engine.candidates()[0], '你好');

  // Backspace breaks a syllable off the romanisation and re-decodes.
  assert.equal(engine.backspace(), 1);
  assert.equal(engine.raw(), 'neiho');
  const shorter = engine.text();
  assert.ok(shorter.length > 0);

  // Space / Enter commit the composed sentence and clear the composition.
  assert.ok(engine.commitComposed() > 0);
  assert.equal(engine.takeCommit(), shorter);
  assert.equal(engine.text(), '');

  // Shift + Enter ("commit raw") hands back the romanisation instead.
  for (const cp of type('neihou')) engine.key(cp);
  assert.ok(engine.commitRaw() > 0);
  assert.equal(engine.takeCommit(), 'neihou');
  assert.equal(engine.text(), '');

  // Selecting the whole-sentence candidate pins every slot, so the clause commits itself.
  engine.reset(jyutping);
  for (const cp of type('nei5hou2')) engine.key(cp);
  assert.equal(engine.candidates()[0], '你好');
  assert.equal(engine.select(0), 1);
  assert.equal(engine.takeCommit(), '你好');
  assert.equal(engine.text(), '');

  // An out-of-range candidate is refused, and Esc / clear drops the composition silently.
  for (const cp of type('nei5hou2')) engine.key(cp);
  assert.ok(engine.select(9999) < 0);
  engine.clear();
  assert.equal(engine.text(), '');
  assert.equal(engine.takeCommit(), '');
});

test('the v1.0.31 Jyutping pin boundary and j->z fixes hold', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  const jyutping = SCHEMES.indexOf('jyutping');
  const newyale = SCHEMES.indexOf('newyale');

  // Strict Jyutping `dukjamj` must not leak the Sidney Lau / Yale `j -> z` reading (`枝`).
  engine.reset(jyutping);
  for (const cp of type('dukjamj')) engine.key(cp);
  const before = engine.candidates();
  assert.ok(!before.some(candidate => candidate.includes('枝')),
    `strict Jyutping leaked 枝: ${before.join('、')}`);
  const phrase = before.indexOf('讀音');
  assert.ok(phrase >= 0, `讀音 missing from ${before.slice(0, 10).join('、')}`);

  // Pinning 讀音 (raw 0..6) must be a hard Viterbi boundary: the trailing `j` stays unpinned
  // instead of an unpinned 3..7 phrase covering it and pulling the composition back to 讀陰影.
  assert.equal(engine.select(phrase), 1);
  assert.equal(engine.takeCommit(), '');
  assert.equal(engine.text(), '讀音j');
  assert.equal(engine.incomplete(), true);
  const after = engine.candidates();
  assert.ok(!after.some(candidate => candidate.includes('枝')),
    `the trailing Jyutping j leaked 枝: ${after.join('、')}`);
  const jiu = after.indexOf('要');
  assert.ok(jiu >= 0, `the trailing j did not offer 要: ${after.slice(0, 10).join('、')}`);
  assert.equal(engine.select(jiu), 1);
  assert.equal(engine.takeCommit(), '讀音要');

  // The fix is scoped to strict Jyutping: the NewYale `j -> z` spelling still works there.
  engine.reset(newyale);
  engine.key('j'.codePointAt(0));
  assert.ok(engine.candidates().includes('咗'),
    `NewYale j lost the z reading: ${engine.candidates().slice(0, 10).join('、')}`);
});

test('initial abbreviations are opt-in, immediate, and leave full spellings alone', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  const newyale = SCHEMES.indexOf('newyale');
  const query = text => {
    engine.reset(newyale);
    for (const cp of type(text)) engine.key(cp);
    return { text: engine.text(), candidates: engine.candidates() };
  };
  // The four experimental sequences named for this page, and the phrase each one should reach.
  const phrases = [
    ['cl', '出嚟'],
    ['mgs', '唔該晒'],
    ['jhy', '張學友'],
    ['gdw', '廣東話'],
  ];

  // The desktop default session has the feature off: none of the phrases may appear in the top
  // five, which is the same baseline the reference fixture pins.
  engine.setAbbreviations(false);
  const baseline = new Map(phrases.map(([input]) => [input, query(input)]));
  for (const [input, phrase] of phrases)
    assert.ok(!baseline.get(input).candidates.slice(0, 5).includes(phrase),
      `${input} produced ${phrase} with abbreviations off`);

  // Opting in puts each phrase in the top five under New Yale.
  engine.setAbbreviations(true);
  for (const [input, phrase] of phrases) {
    const candidates = query(input).candidates.slice(0, 5);
    assert.ok(candidates.includes(phrase), `${input} missing ${phrase} from ${candidates.join('、')}`);
  }

  // Switching back restores the exact desktop-default output, not merely "no phrase".
  engine.setAbbreviations(false);
  for (const [input] of phrases)
    assert.deepEqual(query(input), baseline.get(input), `${input} did not return to its off baseline`);

  // The switch also re-decodes the live composition: no further keystroke is needed.
  engine.setAbbreviations(false);
  engine.reset(newyale);
  for (const cp of type('mgs')) engine.key(cp);
  const composedOff = engine.candidates();
  assert.ok(!composedOff.slice(0, 5).includes('唔該晒'));
  engine.setAbbreviations(true);
  assert.ok(engine.candidates().slice(0, 5).includes('唔該晒'),
    'enabling abbreviations must re-decode the composition already being typed');
  assert.equal(engine.text(), '唔該晒');
  engine.setAbbreviations(false);
  assert.deepEqual(engine.candidates(), composedOff, 'disabling restores the same live list');

  // Normal full-spelling runs are untouched by the switch.
  const normal = ['neihou', 'chilinsin'];
  engine.setAbbreviations(false);
  const normalOff = new Map(normal.map(input => [input, query(input)]));
  engine.setAbbreviations(true);
  for (const input of normal)
    assert.deepEqual(query(input), normalOff.get(input), `${input} changed with abbreviations on`);
});

test('every scheme composes, and a long run overflows by committing instead of failing', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  for (const [id, scheme] of SCHEMES.entries()) {
    engine.reset(id);
    for (const cp of type('nei')) engine.key(cp);
    assert.equal(engine.text(), '你', `${scheme} did not compose "nei" to 你`);
    engine.takeCommit();
  }

  // The composer buffer holds 15 syllables; past that it commits the overflow instead of dropping
  // it, which is what keeps a long sentence intact.
  engine.reset(SCHEMES.indexOf('jyutping'));
  for (const cp of type('nei5hou2'.repeat(12))) assert.equal(engine.key(cp), 1);
  const overflow = engine.takeCommit();
  assert.ok(overflow.length > 0, 'the over-buffer text was committed');
  // Whatever is committed plus whatever is still composing is exactly the twelve sentences: the
  // overflow never drops text.
  assert.equal(overflow + engine.text(), '你好'.repeat(12));
});

test('a chosen candidate promotes itself, in this page only', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  const jyutping = SCHEMES.indexOf('jyutping');
  const order = () => {
    engine.reset(jyutping);
    for (const cp of type('si')) engine.key(cp);
    return engine.candidates().slice(0, 6);
  };
  const taught = order();
  engine.reset(jyutping);
  for (const cp of type('si')) engine.key(cp);
  assert.equal(engine.select(3), 1);
  assert.equal(engine.takeCommit(), taught[3]);
  // The dynamic frequency is the desktop session's own behaviour: the pick moves to the front.
  const after = order();
  assert.equal(after[0], taught[3]);
  assert.notDeepEqual(after, taught);

  // A second module over the same two artifacts starts untaught, because nothing was written
  // anywhere: the learning lives in this instance's memory and dies with the page.
  const { engine: fresh } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  fresh.reset(jyutping);
  for (const cp of type('si')) fresh.key(cp);
  assert.deepEqual(fresh.candidates().slice(0, 6), taught);
});

test('a corrupt download fails loudly instead of loading a half lexicon', async () => {
  const { engine } = await loadEngine({ wasm: WASM, lexicon: LEXICON });
  assert.ok(engine.info().unigram_count > 0);
  assert.throws(() => engine.loadBrotli(Buffer.from('this is not a brotli stream')), /brotli|kkl|失敗/i);
});
