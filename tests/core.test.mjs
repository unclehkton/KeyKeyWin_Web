import test from 'node:test';
import assert from 'node:assert/strict';
import { parseCin, MAX_CANDIDATES_PER_KEY, MAX_CIN_LINES, MAX_CIN_LINE_LENGTH } from '../public/cin.js';
import { createIndex, hasPrefix, lowerBound, pageDirectionForKey, queryCandidates, step } from '../public/core.js';
import { createSessionLearning } from '../public/session.js';
import {
  interpretCodeInput, createTapGuard, settleDeferredInput,
  compositionStart, compositionConsume, compositionEnd, compositionSettle, IDLE_COMPOSITION,
} from '../public/code-input.js';
import { emptyMessages } from '../public/messages.js';
import { decodeCin, loadCinFile } from '../public/import.js';
import { readFile, readdir, stat } from 'node:fs/promises';
import { join } from 'node:path';

test('CIN boundaries, comments, blank lines, multicharacter keys and order', () => {
  const table = parseCin(`# heading
# comment
%keyname begin
a A
# ＃
% ％
%keyname end
%chardef begin

ab 甲
ab 乙
abc 詞語
za 　
AB 丙
%chardef end
ab 不應該出現`);
  assert.deepEqual(table.ab, ['甲', '乙', '丙']);
  assert.deepEqual(table.abc, ['詞語']);
  assert.deepEqual(table.za, ['　']);
  assert.equal(Object.keys(table).length, 3);
  assert.throws(() => parseCin('%chardef begin\nbroken\n%chardef end'), /無效|invalid/i);
  for (const key of [';', '%', 'a1', 'a-b'])
    assert.throws(() => parseCin(`%chardef begin\n${key} 甲\n%chardef end`), /key.*[a-z]|字母/i);
  // A line whose first non-blank character is '#' is a comment, even inside %chardef.
  assert.deepEqual(parseCin('%chardef begin\na 甲\n# X\n  # indented\na 乙\n#a 丙\n%chardef end').a, ['甲', '乙']);
});

test('binary search prefix matches brute force and exact keys come first', () => {
  const keys = { a: ['甲', '乙'], ab: ['丙'], abc: ['丁'], ac: ['戊'], b: ['己'] };
  const index = createIndex(keys);
  for (const prefix of ['', 'a', 'ab', 'abc', 'ac', 'b', 'z']) {
    const sorted = Object.keys(keys).sort();
    const found = [];
    for (let i = lowerBound(sorted, prefix); i < sorted.length && sorted[i].startsWith(prefix); i++) found.push(sorted[i]);
    assert.deepEqual(found, sorted.filter(key => key.startsWith(prefix)));
    if (prefix) {
      const expected = [prefix, ...sorted.filter(key => key !== prefix && key.startsWith(prefix))]
        .flatMap(key => (keys[key] ?? []).map(value => ({ key, value })));
      assert.deepEqual(queryCandidates(index, prefix), expected);
    }
  }
  assert.deepEqual(queryCandidates(index, 'a').slice(0, 3), [
    { key: 'a', value: '甲' }, { key: 'a', value: '乙' }, { key: 'ab', value: '丙' },
  ]);
  assert.deepEqual(queryCandidates(index, 'ab'), [{ key: 'ab', value: '丙' }, { key: 'abc', value: '丁' }]);
  assert.deepEqual(queryCandidates(index, 'constructor'), [], 'inherited Object properties are not keys');
});

test('hasPrefix keeps only keys the table can still continue', () => {
  const index = createIndex({ cheuk: ['桌'], cheung: ['長'], ngo: ['我'] });
  assert.equal(hasPrefix(index, 'che'), true);
  assert.equal(hasPrefix(index, 'cheun'), true);
  assert.equal(hasPrefix(index, 'cheunz'), false);
  assert.equal(hasPrefix(index, 'ngo'), true);
  assert.equal(hasPrefix(index, 'ngoh'), false);
  assert.equal(hasPrefix(index, ''), false);
  assert.equal(hasPrefix(null, 'a'), false);
});

test('counts sort within a key, not ahead of an exact key', () => {
  const index = createIndex({ a: ['甲', '乙'], ab: ['丙'] });
  assert.deepEqual(queryCandidates(index, 'a', { a: { 乙: 3 }, ab: { 丙: 50 } }), [
    { key: 'a', value: '乙' }, { key: 'a', value: '甲' }, { key: 'ab', value: '丙' },
  ]);
  const packed = createIndex({ a: '甲𠀀乙' });
  assert.deepEqual(queryCandidates(packed, 'a', { a: { 𠀀: 2 } }), [
    { key: 'a', value: '𠀀' }, { key: 'a', value: '甲' }, { key: 'a', value: '乙' },
  ]);
  const malicious = JSON.parse('{"a":{"toString":99,"甲":"oops","乙":-3,"丙":2}}');
  assert.deepEqual(queryCandidates(createIndex({ a: ['甲', '乙', '丙'] }), 'a', malicious)[0],
    { key: 'a', value: '丙' });
});

test('session learning ranks a selected candidate first within its owning key', () => {
  const learning = createSessionLearning();
  const index = createIndex({ aan: ['晏'], aang: ['硬', '罌'] });
  const selected = step({ composition: 'aan', page: 0 }, { type: 'digit', value: '3' },
    prefix => queryCandidates(index, prefix, learning.counts('newyale'))).action;
  assert.deepEqual(selected, { type: 'insert', key: 'aang', value: '罌' });
  learning.record('newyale', selected.key, selected.value);
  assert.deepEqual(queryCandidates(index, 'aang', learning.counts('newyale'))[0], { key: 'aang', value: '罌' });
  // The order shifts only within the key: the exact key still comes first either way.
  assert.deepEqual(queryCandidates(index, 'aan', learning.counts('newyale')).map(candidate => candidate.value),
    ['晏', '罌', '硬']);
  assert.deepEqual(queryCandidates(index, 'aan', Object.create(null)).map(candidate => candidate.value),
    ['晏', '硬', '罌']);
});

test('session learning forgets everything on a new instance (reload semantics)', () => {
  const first = createSessionLearning();
  first.record('newyale', 'a', '甲');
  first.record('newyale', 'a', '甲');
  assert.equal(first.counts('newyale').a.甲, 2);
  const reloaded = createSessionLearning();
  assert.deepEqual(reloaded.counts('newyale'), Object.create(null), 'a fresh page view starts with no counts');
});

test('session learning can be cleared when the page is hidden', () => {
  const learning = createSessionLearning();
  learning.record('newyale', 'a', '甲');
  learning.record('relaxhk', 'b', '乙');
  learning.clear();
  assert.deepEqual(learning.counts('newyale'), Object.create(null), 'no built-in table keeps a count');
  assert.deepEqual(learning.counts('relaxhk'), Object.create(null), 'every built-in table is cleared');
  learning.record('newyale', 'a', '甲');
  assert.equal(learning.counts('newyale').a.甲, 1, 'the page still learns after the clear');
});

test('session learning never counts a custom table', () => {
  const learning = createSessionLearning();
  learning.record('custom-2', 'a', '私');
  assert.deepEqual(learning.counts('custom-2'), Object.create(null));
  learning.record('newyale', 'a', '甲');
  assert.equal(learning.counts('newyale').a.甲, 1, 'built-in tables still learn');
});

test('session learning counts stay prototype-safe', () => {
  const learning = createSessionLearning();
  learning.record('newyale', 'constructor', 'toString');
  assert.equal(Object.getPrototypeOf(learning.counts('newyale')), null);
  assert.equal(learning.counts('newyale').constructor.toString, 1);
  const unlearned = learning.counts('relaxhk');
  assert.equal(Object.getPrototypeOf(unlearned), null);
  assert.equal(unlearned.someone, undefined, 'an unlearned table reads as empty');
  assert.equal({}.polluted, undefined);
});

test('arrow keys page candidates only while composing', () => {
  assert.equal(pageDirectionForKey('ArrowUp'), -1);
  assert.equal(pageDirectionForKey('ArrowDown'), 1);
  assert.equal(pageDirectionForKey(','), -1);
  assert.equal(pageDirectionForKey('PageUp'), -1);
  assert.equal(pageDirectionForKey('.'), 1);
  assert.equal(pageDirectionForKey('PageDown'), 1);
  assert.equal(pageDirectionForKey('/'), 1);
  for (const key of ['ArrowLeft', 'ArrowRight', 'a', 'Enter', 'Home'])
    assert.equal(pageDirectionForKey(key), 0, `${key} is not a paging key`);

  const lookup = value => value === 'a' ? Array.from({ length: 12 }, (_, n) => ({ key: 'a', value: `字${n}` })) : [];
  // With no composition the page step is not handled, so the caller keeps the native caret move.
  assert.equal(step({ composition: '', page: 0 }, { type: 'page', direction: 1 }, lookup).handled, false);
  assert.equal(step({ composition: '', page: 0 }, { type: 'page', direction: -1 }, lookup).handled, false);
  // While composing, ArrowDown and ArrowUp move one page and clamp at both ends.
  assert.equal(step({ composition: 'a', page: 0 }, { type: 'page', direction: pageDirectionForKey('ArrowDown') }, lookup).state.page, 1);
  assert.equal(step({ composition: 'a', page: 1 }, { type: 'page', direction: pageDirectionForKey('ArrowUp') }, lookup).state.page, 0);
  assert.equal(step({ composition: 'a', page: 0 }, { type: 'page', direction: pageDirectionForKey('ArrowUp') }, lookup).state.page, 0);
});

test('IME state transitions cover composition, selection, page and editing', () => {
  const lookup = value => value === 'a' ? Array.from({ length: 12 }, (_, n) => ({ key: 'a', value: `字${n}` })) : [];
  let state = { composition: '', page: 0 };
  let result = step(state, { type: 'letter', value: 'a' }, lookup);
  state = result.state;
  assert.equal(state.composition, 'a');
  result = step(state, { type: 'page', direction: 1 }, lookup);
  state = result.state;
  assert.equal(state.page, 1);
  result = step(state, { type: 'digit', value: '1' }, lookup);
  assert.deepEqual(result.action, { type: 'insert', value: '字10', key: 'a' });
  assert.equal(result.state.composition, '');
  state = step({ composition: 'a', page: 0 }, { type: 'backspace' }, lookup).state;
  assert.equal(state.composition, '');
  assert.equal(step(state, { type: 'backspace' }, lookup).handled, false);
  assert.equal(step({ composition: 'a', page: 1 }, { type: 'space' }, lookup).action.value, '字10');
  assert.equal(step({ composition: 'a', page: 1 }, { type: 'enter' }, lookup).action.value, '字10');
  assert.equal(step({ composition: 'a', page: 0 }, { type: 'enter' }, lookup).action.value, '字0');
  assert.equal(step({ composition: 'z', page: 0 }, { type: 'space' }, lookup).handled, true);
  assert.equal(step({ composition: 'z', page: 0 }, { type: 'space' }, lookup).state.composition, 'z');
  assert.equal(step({ composition: 'a', page: 0 }, { type: 'escape' }, lookup).state.composition, '');
  assert.equal(step({ composition: '', page: 0 }, { type: 'enter' }, lookup).handled, false);
  assert.equal(step({ composition: 'a', page: 0 }, { type: 'page', direction: -1 }, lookup).state.page, 0);
  assert.equal(step({ composition: 'a', page: 1 }, { type: 'page', direction: 1 }, lookup).state.page, 1);
  assert.equal(step({ composition: 'a', page: 0 }, { type: 'digit', value: '0' }, lookup).action.value, '字9');
});

test('custom CIN decoder handles UTF-16 and Big5 failures without replacement text', () => {
  const utf16 = Uint8Array.from([0xff, 0xfe, ...Array.from('%chardef begin\nx X\n%chardef end', c => [c.charCodeAt(0), 0]).flat()]);
  assert.match(decodeCin(utf16), /x X/);
  const big5 = Uint8Array.from([...new TextEncoder().encode('%chardef begin\nx '), 0xa4, 0x40, ...new TextEncoder().encode('\n%chardef end')]);
  assert.equal(parseCin(decodeCin(big5)).x[0], '一');
  assert.throws(() => decodeCin(Uint8Array.from([0xff])), /編碼|decode/i);
  assert.throws(() => decodeCin(Uint8Array.from([0, 0, 0, 0])), /編碼|decode/i);
});

test('import size cap rejects before touching bytes', async () => {
  let read = false;
  await assert.rejects(loadCinFile({ size: 25 * 1024 * 1024 + 1, arrayBuffer: async () => { read = true; } }), /25 MiB/);
  assert.equal(read, false);
  const content = new TextEncoder().encode('%chardef begin\nABC 甲\n%chardef end');
  assert.deepEqual((await loadCinFile({ size: content.length, arrayBuffer: async () => content.buffer })).abc, ['甲']);
});

test('built tables keep source order, codepoint candidates, and no reserved key', async () => {
  for (const id of ['newyale', 'relaxhk']) {
    const data = JSON.parse(await readFile(new URL(`../public/data/${id}.json`, import.meta.url), 'utf8'));
    assert.ok(Object.keys(data.keys).length);
    assert.equal(Object.keys(data.keys).some(key => !/^[a-z]+$/.test(key)), false);
  }
  const newyale = JSON.parse(await readFile(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  assert.deepEqual(queryCandidates(createIndex(newyale.keys), 'a').slice(0, 3).map(candidate => candidate.value), ['啊', '阿', '呀']);
});

test('the site exposes SmartCantonese, blended, NewYale and RelaxHK only', async () => {
  const app = await readFile(new URL('../public/app.js', import.meta.url), 'utf8');
  const html = await readFile(new URL('../public/index.html', import.meta.url), 'utf8');
  const builder = await readFile(new URL('../scripts/build-tables.mjs', import.meta.url), 'utf8');
  assert.deepEqual([...app.matchAll(/\['(smart|blended|newyale|relaxhk|quick|cangjie)',\s*'[^']+'\]/g)].map(match => match[1]),
    ['smart', 'blended', 'newyale', 'relaxhk']);
  assert.deepEqual([...html.matchAll(/data-mode="([^"]+)"/g)].map(match => match[1]),
    ['smart', 'blended', 'newyale', 'relaxhk']);
  assert.deepEqual([...builder.matchAll(/\['[^']+\.cin', '(newyale|relaxhk|cangjie)',/g)].map(match => match[1]),
    ['newyale', 'relaxhk']);
  await assert.rejects(readFile(new URL('../public/data/cangjie.json', import.meta.url)), { code: 'ENOENT' });
  await assert.rejects(readFile(new URL('../public/data/quick.json', import.meta.url)), { code: 'ENOENT' });
});

test('public site stays below the total and per-file 25 MiB limits', async () => {
  const entries = await readdir(new URL('../public/', import.meta.url), { recursive: true, withFileTypes: true });
  let total = 0;
  for (const entry of entries) {
    if (!entry.isFile()) continue;
    const size = (await stat(join(entry.parentPath, entry.name))).size;
    assert.ok(size <= 25 * 1024 * 1024, `${entry.name} exceeds 25 MiB`);
    total += size;
  }
  assert.ok(total <= 25 * 1024 * 1024, `public/ totals ${total} bytes, exceeds 25 MiB`);
});

test('candidate lookup does not overflow the call stack on a huge key', () => {
  const candidates = Array.from({ length: 200000 }, () => '甲');
  const found = queryCandidates(createIndex({ a: candidates }), 'a');
  assert.equal(found.length, 200000);
  assert.deepEqual(found[0], { key: 'a', value: '甲' });
});

test('import bounds a single key and the total candidate count', async () => {
  assert.equal(MAX_CANDIDATES_PER_KEY, 2000);
  assert.throws(() => parseCin('%chardef begin\na 甲\na 乙\n%chardef end', { maxPerKey: 1 }), /每鍵|上限/);
  assert.throws(() => parseCin('%chardef begin\na 甲\nb 乙\n%chardef end', { maxTotal: 1 }), /總數|上限/);
  const body = Array.from({ length: MAX_CANDIDATES_PER_KEY + 1 }, () => 'a 甲').join('\n');
  const bytes = new TextEncoder().encode(`%chardef begin\n${body}\n%chardef end`);
  await assert.rejects(loadCinFile({ size: bytes.length, arrayBuffer: async () => bytes.buffer }), /每鍵|上限/);
});

test('.cin line limits reject an oversized file before parsing it', () => {
  assert.equal(MAX_CIN_LINES, 400000);
  assert.equal(MAX_CIN_LINE_LENGTH, 8192);
  // A single line can be longer than the whole largest shipped table's longest line (108 chars),
  // but it still has a finite bound: an upload cannot make the parser walk an unbounded line.
  const longLine = `a 甲${' '.repeat(MAX_CIN_LINE_LENGTH)}`;
  assert.ok(longLine.length > MAX_CIN_LINE_LENGTH);
  assert.throws(() => parseCin(`%chardef begin\n${longLine}\n%chardef end`), /行長度.*上限/);
  assert.throws(() => parseCin('%chardef begin\na 甲\nb 乙\n%chardef end', { maxLines: 2 }), /行數.*上限/);
  assert.throws(() => parseCin('%chardef begin\na 甲\nb 乙\n%chardef end', { maxLineLength: 2 }), /行長度.*上限/);
});

test('a malicious run of spaces in a candidate parses in linear time', () => {
  // The old trailing-space regex backtracked over every space at every start position: n spaces
  // cost O(n²), so a handful of ordinary-looking lines could freeze the page on import. This
  // candidate has spaces in the middle, where the old regex did its worst, and ends in a
  // character that must survive.
  const spaced = `甲${' '.repeat(3000)}乙`;
  const body = Array.from({ length: 200 }, () => `a ${spaced}`).join('\n');
  const started = performance.now();
  const table = parseCin(`%chardef begin\n${body}\n%chardef end`);
  const elapsed = performance.now() - started;
  assert.equal(table.a.length, 200);
  assert.equal(table.a[0], spaced, 'spaces inside a candidate are kept');
  assert.ok(elapsed < 1_000, `200 lines of 3,000 spaces took ${Math.round(elapsed)}ms`);
});

test('code field rules keep mobile composition and candidate taps safe', () => {
  const state = { composition: 'aa' };
  assert.deepEqual(interpretCodeInput({ composition: '' }, 'AA', false), { kind: 'update', composition: 'aa' });
  // Composition mirrors a valid letter code for the candidate list without touching the field.
  assert.deepEqual(interpretCodeInput({ composition: '' }, 'ab', true), { kind: 'compose', composition: 'ab' });
  assert.equal(interpretCodeInput(state, 'a1', true).kind, 'ignore');
  assert.equal(interpretCodeInput(state, 'aa', true).kind, 'ignore');
  // Equal value is a no-op so a tapping finger is not lost to a re-render.
  assert.equal(interpretCodeInput(state, 'aa', false).kind, 'idempotent');
  // A trailing IME space takes the current page's first candidate.
  assert.equal(interpretCodeInput(state, 'aa ', false).kind, 'space');
  // Anything else non-letter restores the field to the code.
  assert.equal(interpretCodeInput(state, 'aa!', false).kind, 'reset');
  assert.equal(interpretCodeInput({ composition: '' }, 'zz', false).kind, 'update');
});

test('a candidate tap wins over the IME trailing-space commit (Chromium sequence)', () => {
  const guard = createTapGuard();
  const state = { composition: 'aa' };
  // 1. The finger lands on a candidate button.
  guard.press({ isPrimary: true, button: 0, pointerId: 7 });
  assert.equal(guard.pending, true);
  // 2. Blurring the code field commits "aa " through the IME; the tap must win, so the
  //    first candidate is not taken and the button the user pressed is not rebuilt away.
  assert.deepEqual(interpretCodeInput(state, 'aa ', false, guard.pending), { kind: 'defer' });
  // 3. The tap completes; a later trailing space keeps its usual meaning.
  guard.release();
  assert.equal(guard.pending, false);
  assert.equal(interpretCodeInput(state, 'aa ', false, guard.pending).kind, 'space');
  // Without a pending tap the trailing space still takes the current page's first candidate.
  assert.equal(interpretCodeInput(state, 'aa ', false, false).kind, 'space');
  assert.equal(interpretCodeInput(state, 'aa', false, false).kind, 'idempotent');
});

test('a lagging IME commit 35ms after pointerup still yields to the tap', async () => {
  const guard = createTapGuard(); // default 300ms hold window
  const state = { composition: 'aa' };
  guard.press({ isPrimary: true, button: 0, pointerId: 3 }); // pointerdown on the candidate or pager button
  guard.releaseAfterTap(3); // pointerup: the completing click has not fired yet
  assert.equal(guard.pending, true, 'intent survives pointerup until its click');
  // The IME lags: compositionend / blur commits "aa " 35ms after pointerup, before the click.
  // The window must still be open so the commit defers instead of taking the first candidate.
  await new Promise(resolve => setTimeout(resolve, 35));
  assert.equal(guard.pending, true, 'the hold window outlasts a 35ms IME delay');
  assert.equal(interpretCodeInput(state, 'aa ', false, guard.pending).kind, 'defer');
  guard.release(); // the click completed on the button
  assert.equal(guard.pending, false);
  assert.equal(interpretCodeInput(state, 'aa ', false, guard.pending).kind, 'space');
  // A cancelled pointer abandons immediately, not on a timer.
  guard.press({ isPrimary: true, button: 0, pointerId: 3 });
  guard.cancel(3);
  assert.equal(guard.pending, false);
});

test('an abandoned tap settles on its timeout, and a new press cancels that timeout', async () => {
  const abandoned = [];
  const guard = createTapGuard({ onAbandon: () => abandoned.push('abandoned'), holdMs: 20 });
  guard.press({ isPrimary: true, button: 0, pointerId: 3 });
  guard.releaseAfterTap(3); // pointerup with no click
  assert.equal(guard.pending, true, 'the intent is held until the window elapses');
  await new Promise(resolve => setTimeout(resolve, 40));
  assert.equal(guard.pending, false, 'no click within the window abandons the tap');
  assert.deepEqual(abandoned, ['abandoned'], 'abandonment is reported so the deferred input settles');
  // A fresh press before the window elapses cancels the deferred abandon and keeps the intent.
  guard.press({ isPrimary: true, button: 0, pointerId: 3 });
  guard.releaseAfterTap(3);
  guard.press({ isPrimary: true, button: 0, pointerId: 3 });
  await new Promise(resolve => setTimeout(resolve, 40));
  assert.equal(guard.pending, true, 'a new press cancels the pending release');
  assert.deepEqual(abandoned, ['abandoned'], 'the cancelled release never abandons');
  guard.release();
  assert.equal(guard.pending, false);
});

test('the tap guard holds one primary pointer and reports an abandoned tap (Neon C3)', async () => {
  const abandoned = [];
  const guard = createTapGuard({ onAbandon: () => abandoned.push('abandoned'), holdMs: 20 });
  // A right click or a secondary finger never begins a gesture.
  guard.press({ isPrimary: true, button: 2, pointerId: 1 });
  assert.equal(guard.pending, false, 'a non-left button is ignored');
  guard.press({ isPrimary: false, button: 0, pointerId: 2 });
  assert.equal(guard.pending, false, 'a secondary pointer is ignored');
  // Another pointer cannot spend the intent the tracked pointer holds.
  guard.press({ isPrimary: true, button: 0, pointerId: 1 });
  assert.equal(guard.pending, true);
  guard.releaseAfterTap(2);
  await new Promise(resolve => setTimeout(resolve, 40));
  assert.equal(guard.pending, true, 'another pointer does not release the gesture');
  assert.deepEqual(abandoned, []);
  // A pointerup with no click abandons the tap and reports it, so the deferred input can settle.
  guard.releaseAfterTap(1);
  await new Promise(resolve => setTimeout(resolve, 40));
  assert.equal(guard.pending, false);
  assert.deepEqual(abandoned, ['abandoned']);
  // A completing click releases without abandonment.
  guard.press({ isPrimary: true, button: 0, pointerId: 1 });
  guard.release();
  assert.deepEqual(abandoned, ['abandoned'], 'a completing click is not an abandonment');
  // A pointercancel for another pointer is ignored; a window blur abandons outright.
  guard.press({ isPrimary: true, button: 0, pointerId: 5 });
  guard.cancel(9);
  assert.equal(guard.pending, true);
  guard.reset();
  assert.equal(guard.pending, false);
  assert.deepEqual(abandoned, ['abandoned', 'abandoned']);
});

test('a code change during a tap is deferred, keeping the pressed button', () => {
  const state = { composition: 'a' };
  // Without a tap the change is adopted at once.
  assert.deepEqual(interpretCodeInput(state, 'aa', false, false), { kind: 'update', composition: 'aa' });
  // With a tap in flight it is held: a -> aa must not rebuild the list under the finger.
  assert.deepEqual(interpretCodeInput(state, 'aa', false, true), { kind: 'defer' });
  // The trailing space and a composition update are held the same way.
  assert.equal(interpretCodeInput(state, 'a ', false, true).kind, 'defer');
  assert.equal(interpretCodeInput(state, 'ab', true, true).kind, 'defer');
  // An unchanged code stays a no-op even mid-tap, so the button is never rebuilt needlessly.
  assert.equal(interpretCodeInput(state, 'a', false, true).kind, 'idempotent');
  // A pager tap records the same intent, so its button also survives a code change.
  const guard = createTapGuard();
  guard.press({ isPrimary: true, button: 0, pointerId: 9 });
  assert.equal(guard.pending, true, 'the pager button records intent like a candidate');
  assert.equal(interpretCodeInput(state, 'aa', false, guard.pending).kind, 'defer');
  guard.release(); // an explicit release (a candidate tap, a clear) spends the intent
  assert.equal(interpretCodeInput(state, 'aa', false, guard.pending).kind, 'update');
});

test('an abandoned tap settles cleanly: a new code is applied, a trailing space is dropped', async () => {
  const guard = createTapGuard({ holdMs: 20 });
  const state = { composition: 'a' };
  // Mid-tap the code changed (a -> aa); with the tap in flight the change is deferred.
  guard.press({ isPrimary: true, button: 0, pointerId: 8 });
  assert.equal(interpretCodeInput(state, 'aa', false, guard.pending).kind, 'defer');
  guard.releaseAfterTap(8); // pointerup with no click
  await new Promise(resolve => setTimeout(resolve, 40));
  assert.equal(guard.pending, false, 'no click within the window abandons the tap');
  // Settling keeps the newest code, then adopts it with no tap pending.
  const field = settleDeferredInput(state, 'aa');
  assert.equal(field, 'aa');
  assert.deepEqual(interpretCodeInput(state, field, false, guard.pending), { kind: 'update', composition: 'aa' });
  // A deferred trailing space is dropped instead, so it cannot commit the first candidate.
  assert.equal(settleDeferredInput({ composition: 'aa' }, 'aa '), 'aa');
  assert.equal(interpretCodeInput({ composition: 'aa' }, 'aa', false, false).kind, 'idempotent');
});

test('a pager tap keeps its window open so a late IME commit cannot take a candidate', async () => {
  // The pager click no longer releases the guard (see pagerClick in app.js): the window armed by
  // pointerup stays open, so a trailing space that lands after the click defers, and the guard
  // settles it as a dropped space rather than a "first candidate" commit.
  const guard = createTapGuard({ holdMs: 30 });
  const state = { composition: 'aa' };
  guard.press({ isPrimary: true, button: 0, pointerId: 2 });
  guard.releaseAfterTap(2); // pointerup armed the window; the click must not release it at once
  assert.equal(guard.pending, true, 'the pager click keeps the window open');
  await new Promise(resolve => setTimeout(resolve, 15));
  assert.equal(interpretCodeInput(state, 'aa ', false, guard.pending).kind, 'defer',
    'the late commit defers instead of committing the current page');
  await new Promise(resolve => setTimeout(resolve, 30)); // the window elapses
  assert.equal(guard.pending, false);
  assert.equal(settleDeferredInput(state, 'AA '), 'aa', 'settling drops the deferred trailing space');
});

test('settleDeferredInput folds letter case, so "A " is the trailing space for "a"', () => {
  assert.equal(settleDeferredInput({ composition: 'a' }, 'A '), 'a');
  assert.equal(settleDeferredInput({ composition: 'AA' }, 'aA '), 'AA', 'the code keeps its own case');
  // A real code change is kept as the newest code, not folded away.
  assert.equal(settleDeferredInput({ composition: 'a' }, 'AB'), 'AB');
  assert.equal(settleDeferredInput({ composition: 'a' }, 'a'), 'a');
});

// A miniature of the code field's input handler (updateCode in public/app.js), so the late-event
// orders below read as what the page does: while the latch is armed the field holds the current
// code and the event is swallowed, and that swallow spends the latch; otherwise the field text is
// interpreted as usual.
function feedCodeInput(ime, state, value) {
  if (ime.stale) return { ime: compositionSettle(), state, swallowed: true };
  const action = interpretCodeInput(state, value, ime.composing);
  if (action.kind === 'compose' || action.kind === 'update')
    return { ime, state: { composition: action.composition, page: 0 }, swallowed: false };
  return { ime, state, swallowed: false };
}

test('the IME latch arms on consume and only a spend clears it', () => {
  const open = compositionStart();
  assert.deepEqual(open, { composing: true, stale: false });
  const consumed = compositionConsume(open);
  assert.deepEqual(consumed, { composing: false, stale: true },
    'the latch is armed and composing is dropped, so the field holds the new code');
  assert.equal(compositionConsume(consumed).stale, true, 'consuming again keeps the latch armed');
  assert.deepEqual(compositionConsume(IDLE_COMPOSITION), IDLE_COMPOSITION,
    'consuming while nothing is composing does not arm the latch');
  assert.deepEqual(compositionSettle(), IDLE_COMPOSITION);
});

test('a consumed latch outlives compositionend, so the final input cannot revive the code', () => {
  // The user taps a candidate while the IME still composes "aa": choose() consumes the field.
  let ime = compositionConsume(compositionStart());
  const state = { composition: '' };
  // Chromium fires compositionend first, and the commit's input follows it. Spending the latch at
  // compositionend is what let that input revive the code.
  ime = compositionEnd(ime);
  assert.deepEqual(ime, { composing: false, stale: true }, 'the latch survives compositionend');
  // The final input "aa" then arrives: the field holds the code, the event is swallowed, and the
  // latch is spent in the same step.
  const late = feedCodeInput(ime, state, 'aa');
  assert.equal(late.swallowed, true, 'the final input is swallowed, not adopted');
  assert.equal(late.state.composition, '', 'the spent code stays spent');
  assert.equal(late.ime.stale, false, 'that input spends the latch');
  // The next keystroke is a normal one again.
  assert.deepEqual(feedCodeInput(late.ime, late.state, 'b').state, { composition: 'b', page: 0 });
});

test('a commit that lands before compositionend is swallowed and spends the latch at once', () => {
  // The other event order: the IME fires the commit's input before it ends the composition.
  const consumed = compositionConsume(compositionStart());
  const late = feedCodeInput(consumed, { composition: '' }, 'aa');
  assert.equal(late.swallowed, true, 'the late commit never reaches the field');
  assert.equal(late.ime.stale, false, 'it spends the latch like the after-compositionend order');
  // compositionend then arrives with the latch already spent: a plain end, and typing is normal.
  const ended = compositionEnd(late.ime);
  assert.deepEqual(ended, { composing: false, stale: false });
  assert.equal(feedCodeInput(ended, late.state, 'b').state.composition, 'b');
});

test('a latch whose late input never arrives is spent by the grace timer', () => {
  // The IME keeps the latch through compositionend (armLatchTimer) but never fires the input it
  // owes, so the timer spends the latch with compositionSettle. Until then the field is held.
  let ime = compositionEnd(compositionConsume(compositionStart()));
  assert.equal(ime.stale, true);
  assert.equal(feedCodeInput(ime, { composition: '' }, 'b').swallowed, true,
    'nothing is adopted while the latch holds the field');
  ime = compositionSettle(); // what armLatchTimer does when LATCH_GRACE_MS elapses
  assert.equal(ime.stale, false);
  const next = feedCodeInput(ime, { composition: '' }, 'b');
  assert.equal(next.swallowed, false, 'typing counts again once the latch is spent');
  assert.deepEqual(next.state, { composition: 'b', page: 0 });
});

test('a fresh composition clears the latch, so its own input is mirrored and not swallowed', () => {
  const latched = compositionConsume(compositionStart());
  assert.equal(latched.stale, true);
  // A new compositionstart arrives before the stale compositionEnd (the user starts the next
  // code, or the IME opens a second session): the latch must be gone by then.
  const fresh = compositionStart();
  assert.deepEqual(fresh, { composing: true, stale: false },
    'compositionstart drops a latch left armed by a consumed composition');
  assert.deepEqual(feedCodeInput(fresh, { composition: '' }, 'ab').state,
    { composition: 'ab', page: 0 }, 'the new composition is mirrored as usual');
});

test('empty candidate messages agree between the list and the live region', () => {
  assert.equal(emptyMessages({ composition: '', hasIndex: false, failed: false }).visual, '打字母後會顯示候選字');
  const failed = emptyMessages({ composition: 'aa', hasIndex: false, failed: true });
  assert.equal(failed.visual, failed.announcement, 'the load failure reads the same to sight and screen readers');
  assert.match(failed.visual, /載入失敗/);
  const loading = emptyMessages({ composition: 'aa', hasIndex: false, failed: false });
  assert.notEqual(loading.announcement, failed.announcement, 'loading and failure are not conflated');
  assert.equal(emptyMessages({ composition: 'aa', hasIndex: true, failed: false }).visual, '冇候選字');
});

