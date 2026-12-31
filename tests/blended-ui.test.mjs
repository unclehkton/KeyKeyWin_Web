// The page must let 混 be chosen, show the Cangjie/English annotations, keep English off until the
// user opts in, route the switch to the Worker for the engine modes and to the published map for
// the table modes, and drop the switch again on pagehide.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

import { createHarness } from './support/fake-dom.mjs';

const tick = () => new Promise(resolve => setTimeout(resolve, 0));
const modeButton = (harness, mode) =>
  harness.elements.modes.querySelectorAll('[data-mode]').find(button => button.dataset.mode === mode);

// A table-mode 英譯 switch waits for the published map. Holding the response open lets a test
// interleave pagehide or a second toggle, which must both win over the late reply.
const deferredEnglishFetch = () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../public/data/english.json', import.meta.url), 'utf8'));
  let release;
  const gate = new Promise(resolve => { release = resolve; });
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) {
      await gate;
      return { ok: true, json: async () => en };
    }
    throw new Error(`unexpected fetch: ${url}`);
  };
  return { release, restore: () => { globalThis.fetch = realFetch; } };
};

// The same hold, but the map download fails when it is released.
const failingDeferredEnglishFetch = () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  let fail;
  const gate = new Promise((_, reject) => { fail = reject; });
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) {
      await gate;
      throw new Error('map down');
    }
    throw new Error(`unexpected fetch: ${url}`);
  };
  return { fail: () => fail(new Error('map down')), restore: () => { globalThis.fetch = realFetch; } };
};

const openNewyale = async harness => {
  harness.dispatch(harness.elements.modes, 'click', { target: modeButton(harness, 'newyale') });
  await tick();
  assert.equal(harness.elements.englishLabel.hidden, false, 'the table mode offers 英譯');
};

test('choosing 混 asks the Worker for blended mode and shows the annotations', async () => {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { modes, schemeLabel, abbrevLabel, englishLabel, editor } = harness.elements;

  assert.equal(schemeLabel.hidden, false, 'the engine modes keep the scheme picker');
  assert.equal(abbrevLabel.hidden, false);
  assert.equal(englishLabel.hidden, false);

  harness.dispatch(modes, 'click', { target: modeButton(harness, 'blended') });
  const reset = harness.lastPost('reset');
  assert.equal(reset.mode, 'blended');
  assert.equal(schemeLabel.hidden, false);
  assert.equal(abbrevLabel.hidden, false);
  assert.equal(englishLabel.hidden, false);

  // The Worker loads the Cangjie sidecar lazily and only then says the composer is ready.
  harness.worker.onmessage({ data: { type: 'mode-ready', mode: 'blended', epoch: reset.epoch, seq: reset.seq } });
  harness.reply(reset, {
    raw: 'tlw',
    candidates: ['苗', '銅鑼灣', '展覽會'],
    annotations: ['tlw · 倉', 'tlw · 粵', 'tlw · 粵'],
    mode: 'blended',
  });

  const buttons = harness.candidateButtons();
  assert.equal(buttons.length, 3);
  assert.equal(buttons[0].textContent, '1苗tlw · 倉');
  assert.equal(buttons[1].textContent, '2銅鑼灣tlw · 粵');
  assert.match(buttons[1].getAttribute('aria-label'), /銅鑼灣（tlw · 粵）/);

  // The first select key still picks the visible Cangjie-first slot.
  editor.focus();
  harness.press(editor, '2');
  assert.equal(harness.lastPost('select').index, 1);
  assert.equal(harness.lastPost('select').version, reset.seq);
});

test('a passed-through key ends the 混 bigram adjacency without touching the composition', async () => {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { editor } = harness.elements;
  editor.focus();

  harness.press(editor, 'ArrowLeft');
  const passthrough = harness.lastPost('passthrough');
  assert.equal(passthrough.type, 'passthrough');
  assert.ok(Number.isSafeInteger(passthrough.seq), 'the Worker receives an ordered message');
  assert.equal(harness.candidateButtons().length, 0, 'the page stays usable after a passed-through key');
});

test('the 英譯 switch reaches the Worker and pagehide turns it off again', async () => {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { english, englishLabel } = harness.elements;

  assert.equal(english.checked, false, 'English is opt-in and starts off');
  assert.equal(englishLabel.hidden, false);

  english.checked = true;
  harness.dispatch(english, 'change');
  const on = harness.lastPost('english');
  assert.equal(on.enabled, true, 'the engine modes forward the switch to the Worker');

  harness.window.dispatchEvent('pagehide', { persisted: true });
  assert.equal(english.checked, false, 'pagehide returns the switch to its default');
  assert.equal(harness.lastPost('english').enabled, false, 'the Worker is told to forget it too');
});

test('the table modes read the published English map only while the switch is on', async () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../public/data/english.json', import.meta.url), 'utf8'));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) return { ok: true, json: async () => en };
    throw new Error(`unexpected fetch: ${url}`);
  };
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    const { modes, english, code } = harness.elements;

    harness.dispatch(modes, 'click', { target: modeButton(harness, 'newyale') });
    await tick();
    assert.equal(harness.elements.schemeLabel.hidden, true, 'the table mode hides the scheme picker');
    assert.equal(harness.elements.englishLabel.hidden, false, 'the table mode offers 英譯');

    harness.typeCode('but');
    const before = harness.candidateButtons().map(button => button.textContent);
    assert.ok(before.length > 0, 'the table candidates are still offered');
    assert.ok(!before.some(value => value.includes('英譯')), 'no translation before the switch');

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    await tick();
    assert.equal(harness.lastPost('english'), null, 'the table mode does not drive the Worker switch');
    harness.typeCode('forget');
    const values = harness.candidateButtons().map(button => button.textContent);
    assert.ok(values.includes('1唔記得forget · 英譯'), values.join(','));
    assert.ok(values.includes('2忘記forget · 英譯'), values.join(','));

    // `but` is also a valid table code, so the index has candidates before the translation. The
    // exact English hit must still come first, or the user would page past dozens of rare
    // characters to find 但係.
    harness.typeCode('but');
    const but = harness.candidateButtons().map(button => button.textContent);
    assert.equal(but[0], '1但係but · 英譯', but.join(','));
    assert.ok(but.some(value => /^\d不$/.test(value)), 'the table candidates follow');

    // The map is static, but the switch itself is session-only; pagehide clears it.
    harness.window.dispatchEvent('pagehide', { persisted: true });
    assert.equal(english.checked, false);
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('turning 英譯 off during the map download wins over the late reply', async () => {
  const { release, restore } = deferredEnglishFetch();
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    english.checked = false;
    harness.dispatch(english, 'change');
    release();
    await tick();
    await tick();

    harness.typeCode('but');
    const values = harness.candidateButtons().map(button => button.textContent);
    assert.ok(!values.some(value => value.includes('英譯')), values.join(','));
  } finally {
    restore();
  }
});

test('pagehide during the map download cannot turn 英譯 back on after restore', async () => {
  const { release, restore } = deferredEnglishFetch();
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    harness.window.dispatchEvent('pagehide', { persisted: true });
    assert.equal(english.checked, false, 'pagehide clears the switch while the map is in flight');

    release();
    await tick();
    await tick();
    harness.window.dispatchEvent('pageshow', { persisted: true });
    await tick();
    assert.equal(english.checked, false, 'the late map reply does not re-check the switch');

    harness.typeCode('but');
    const values = harness.candidateButtons().map(button => button.textContent);
    assert.ok(!values.some(value => value.includes('英譯')), values.join(','));
  } finally {
    restore();
  }
});

test('switching into an engine mode carries the live 英譯 switch', async () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../public/data/english.json', import.meta.url), 'utf8'));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) return { ok: true, json: async () => en };
    throw new Error(`unexpected fetch: ${url}`);
  };
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    const { modes, english } = harness.elements;

    // On in SmartCantonese, off in the table mode: the Worker must hear the off when we return.
    english.checked = true;
    harness.dispatch(english, 'change');
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'newyale') });
    await tick();
    english.checked = false;
    harness.dispatch(english, 'change');
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'smart') });
    const off = harness.lastPost('reset');
    assert.equal(off.mode, 'smart');
    assert.equal(off.english, false, 'the Worker stops translating with the switch off');

    // Off in SmartCantonese, on in the table mode: the Worker must hear the on.
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'newyale') });
    await tick();
    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    await tick();
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'blended') });
    const on = harness.lastPost('reset');
    assert.equal(on.mode, 'blended');
    assert.equal(on.english, true, 'the Worker translates with the switch on');
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('pageshow re-arms 混 when readiness raced the sidecar download', async () => {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { modes, editor } = harness.elements;

  harness.dispatch(modes, 'click', { target: modeButton(harness, 'blended') });
  const loading = harness.lastPost('reset');
  assert.equal(loading.mode, 'blended');

  // pagehide lands while the sidecar is still loading; its mode-ready would carry the old epoch.
  harness.window.dispatchEvent('pagehide', { persisted: true });
  harness.window.dispatchEvent('pageshow', { persisted: true });

  const rearm = harness.lastPost('reset');
  assert.equal(rearm.mode, 'blended', 'the restored page asks for the mode again');
  assert.notEqual(rearm.epoch, loading.epoch, 'the request carries a new epoch');

  harness.worker.onmessage({ data: { type: 'mode-ready', mode: 'blended', epoch: rearm.epoch, seq: rearm.seq } });
  harness.reply(rearm, { raw: '', candidates: [], annotations: [], mode: 'blended' });
  editor.focus();
  harness.press(editor, 't');
  const key = harness.lastPost('key');
  assert.equal(key?.cp, 't'.codePointAt(0), 'typing is no longer gated behind the dropped readiness');
});

test('enabling 英譯 while the table map downloads still reaches 混', async () => {
  const { release, restore } = deferredEnglishFetch();
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { modes, english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'blended') });
    const reset = harness.lastPost('reset');
    assert.equal(reset.mode, 'blended');
    assert.equal(reset.english, true, 'the Worker translates as soon as the switch is on');

    release();
    await tick();
    await tick();
    assert.equal(english.checked, true, 'the late table reply leaves the switch alone');
  } finally {
    restore();
  }
});

test('a table-map failure after switching to 混 leaves the switch on', async () => {
  const { fail, restore } = failingDeferredEnglishFetch();
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { modes, english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    harness.dispatch(modes, 'click', { target: modeButton(harness, 'blended') });
    assert.equal(harness.lastPost('reset').english, true);

    fail();
    await tick();
    await tick();
    assert.equal(english.checked, true, 'the engine keeps its own English list');
    assert.equal(harness.lastPost('english').enabled, true, 'the Worker was not told to stop');
  } finally {
    restore();
  }
});

test('an exact two-letter English word ranks before the table candidates', async () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../public/data/english.json', import.meta.url), 'utf8'));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) return { ok: true, json: async () => en };
    throw new Error(`unexpected fetch: ${url}`);
  };
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    await tick();
    harness.typeCode('to');
    const values = harness.candidateButtons().map(button => button.textContent);
    assert.equal(values[0], '1去to · 英譯', values.join(','));
    assert.ok(values.some(value => /^\d都$/.test(value)), 'the table candidates follow');
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('an exact one-letter English word ranks before the table candidates', async () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../public/data/english.json', import.meta.url), 'utf8'));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) return { ok: true, json: async () => en };
    throw new Error(`unexpected fetch: ${url}`);
  };
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    await tick();
    harness.typeCode('i');
    const values = harness.candidateButtons().map(button => button.textContent);
    assert.equal(values[0], '1我i · 英譯', values.join(','));
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('a code that names an Object property does not break the English layer', async () => {
  const ny = JSON.parse(readFileSync(new URL('../public/data/newyale.json', import.meta.url), 'utf8'));
  const en = JSON.parse(readFileSync(new URL('../public/data/english.json', import.meta.url), 'utf8'));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async url => {
    if (String(url).endsWith('newyale.json')) return { ok: true, json: async () => ny };
    if (String(url).endsWith('english.json')) return { ok: true, json: async () => en };
    throw new Error(`unexpected fetch: ${url}`);
  };
  try {
    const harness = createHarness();
    await harness.load();
    harness.ready();
    await openNewyale(harness);
    const { english } = harness.elements;

    english.checked = true;
    harness.dispatch(english, 'change');
    await tick();
    await tick();
    // `constructor` is inherited from Object.prototype; it must read as an unknown word, not a
    // function the layer tries to iterate.
    assert.doesNotThrow(() => harness.typeCode('constructor'));
    const values = harness.candidateButtons().map(button => button.textContent);
    assert.ok(values.includes('1constructorEN'), values.join(','));
  } finally {
    globalThis.fetch = realFetch;
  }
});

test('a digit and full-width punctuation typed before the last reply stay in the ASCII token', async () => {
  const harness = createHarness();
  await harness.load();
  harness.ready();
  const { modes, editor, code } = harness.elements;

  harness.dispatch(modes, 'click', { target: modeButton(harness, 'blended') });
  const reset = harness.lastPost('reset');
  harness.worker.onmessage({ data: { type: 'mode-ready', mode: 'blended', epoch: reset.epoch, seq: reset.seq } });
  harness.reply(reset, { raw: '', candidates: [], annotations: [], mode: 'blended' });

  // The visible list belongs to `tkla`; the user has already typed `tklau` and no reply for it has
  // landed. Pressing 3 must extend the token, not pick slot 3 from the stale list.
  harness.typeCode('tkla');
  harness.reply(harness.lastPost('key'), { raw: 'tkla', candidates: ['一', '二', '三', '四', '五'] });
  assert.equal(harness.candidateButtons().length, 5);
  harness.typeCode('tklau');
  editor.focus();
  harness.press(editor, '3');
  assert.equal(harness.lastPost('key').cp, '3'.codePointAt(0));
  assert.equal(harness.lastPost('select'), null, 'the digit did not select from the stale list');

  // `.` is a URL/email character in 混, not the "next page" alias the table modes use.
  harness.reply(harness.lastPost('key'), { raw: 'tklau3', candidates: ['tklau3'], annotations: ['EN'], mode: 'blended' });
  harness.press(editor, '.');
  assert.equal(harness.lastPost('key').cp, '.'.codePointAt(0));

  // Once the reply for the digit has landed, a digit still selects a visible candidate as usual.
  harness.reply(harness.lastPost('key'), { raw: 'tklau3.', candidates: [], annotations: [], mode: 'blended' });
  harness.typeCode('oi');
  harness.reply(harness.lastPost('key'), { raw: 'oi', candidates: ['愛', '哀', '唉'], annotations: ['oi · 粵', 'oi · 粵', 'oi · 粵'], mode: 'blended' });
  harness.press(editor, '2');
  assert.equal(harness.lastPost('select').index, 1);
  assert.equal(code.value, '');
});
