import test from 'node:test';
import assert from 'node:assert/strict';
import { readdir, readFile, stat } from 'node:fs/promises';

const publicFile = name => new URL(`../public/${name}`, import.meta.url);

test('site publishes usable attribution, 404, CSP and local favicon', async () => {
  const index = await readFile(publicFile('index.html'), 'utf8');
  const attribution = await readFile(publicFile('attribution.html'), 'utf8');
  const missing = await readFile(publicFile('404.html'), 'utf8');
  const headers = await readFile(publicFile('_headers'), 'utf8');
  assert.match(index, /href="\.\/attribution\.html"/);
  assert.match(attribution, /href="\.\/style\.css"/);
  assert.match(attribution, /020a0bf86e7e1f770b4e64e5db16fd90fd9b660cd27fa8a6ec09bb53c3a2b151/);
  assert.match(attribution, /38fa2386252ac5c8f7501f6ac015c7fa41f93baff7d115ba54f2935025bfc17b/);
  assert.match(attribution, /Copyright \(c\) 2026 Keith Li and KeyKeyWin Contributors/);
  assert.match(attribution, /NewYale 編製聲明/);
  // The 404 page is served for any path, so its stylesheet must be absolute.
  assert.match(missing, /href="\/style\.css"/);
  assert.doesNotMatch(missing, /href="\.\/style\.css"/);
  for (const html of [index, attribution, missing]) assert.match(html, /rel="icon" href="data:image\/svg\+xml,/);
  for (const rule of ["default-src 'self'", "script-src 'self'", "connect-src 'self'", "object-src 'none'", "frame-ancestors 'none'", 'X-Content-Type-Options: nosniff', 'Referrer-Policy: no-referrer'])
    assert.ok(headers.includes(rule), `missing header: ${rule}`);
  await assert.rejects(stat(publicFile('data/ATTRIBUTION.md')), { code: 'ENOENT' });
});

test('code input and touch paging have safe defaults', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const app = await readFile(publicFile('app.js'), 'utf8');
  // Both typing fields opt out of autocorrect and autocapitalisation: a browser must not rewrite
  // Cantonese text or replace a romanisation the user typed.
  for (const id of ['editor', 'code'])
    assert.match(html, new RegExp(`id="${id}"[^>]*autocomplete="off"[^>]*autocorrect="off"[^>]*autocapitalize="off"[^>]*spellcheck="false"[^>]*data-1p-ignore[^>]*data-lpignore="true"[^>]*data-form-type="other"`),
      `#${id} disables autofill, autocorrect, autocapitalisation and spellcheck`);
  assert.match(html, /id="previous-page"/);
  assert.match(html, /id="next-page"/);
  // Candidate page and empty results are announced through a polite live region.
  assert.match(html, /id="candidate-status"[^>]*role="status"[^>]*aria-live="polite"/);
  assert.match(app, /ime\.composing/);
  assert.match(app, /code\.value !== state\.composition/);
  assert.match(app, /interpretCodeInput/);
  assert.match(app, /file\.arrayBuffer|loadCinFile\(file\)/);
  // ArrowUp/ArrowDown share the candidate pager through one helper in both modes; a key that
  // returns false from the handler leaves the browser's own caret movement in place.
  assert.match(app, /import \{ createIndex, hasPrefix, pageDirectionForKey, queryCandidates, step \} from '\.\/core\.js'/);
  assert.match(app, /const pagerKey = pageDirectionForKey\(event\.key\) !== 0;/);
  assert.equal((app.match(/const pageDirection = pageDirectionForKey\(event\.key\);/g) ?? []).length, 2);
  assert.match(app, /if \(handleSmartKeys\(event, inCode\)\) event\.preventDefault\(\);/);
  assert.match(app, /if \(command && dispatch\(command\)\) event\.preventDefault\(\);/);
});

test('the tap guard, paging window and hover fallback are wired', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const app = await readFile(publicFile('app.js'), 'utf8');
  const css = await readFile(publicFile('style.css'), 'utf8');

  // A candidate tap records intent on pointerdown, keyed to one primary pointer, and both the
  // trailing-space commit and a code change yield to it.
  assert.match(app, /createTapGuard\(\{ onAbandon: applyDeferredInput \}\)/);
  assert.match(app, /addEventListener\('pointerdown', event => gesture\.press\(event\)\)/);
  assert.match(app, /gesture\.release\(\)/);
  assert.match(app, /gesture\.releaseAfterTap\(event\.pointerId\)/);
  assert.match(app, /gesture\.cancel\(event\.pointerId\)/);
  assert.match(app, /addEventListener\('blur', \(\) => gesture\.reset\(\)\)/);
  assert.match(app, /const pending = !settling && gesture\.pending;/);
  assert.match(app, /interpretCodeInput\(state, code\.value, ime\.composing, pending\)/);
  // A deferred input is remembered and settled when the tap is abandoned.
  assert.match(app, /deferredInput = code\.value/);
  assert.match(app, /const applyDeferredInput = \(\) => \{/);
  assert.match(app, /code\.value = settleDeferredInput\(state, stale\)/);
  assert.match(app, /updateCode\(\); \/\/ Adopt the newest code/);
  assert.match(app, /changed = state\.composition !== before;/);
  assert.match(app, /flushSmartRender\(\);/);
  assert.match(app, /import \{\n  interpretCodeInput, createTapGuard, settleDeferredInput,\n  compositionStart, compositionConsume, compositionEnd, compositionSettle, IDLE_COMPOSITION,\n\} from '\.\/code-input\.js'/);
  assert.equal((app.match(/addEventListener\('pointerdown', event => gesture\.press\(event\)\)/g) ?? []).length, 3,
    'both candidates and both pager buttons record pointerdown intent');
  // A pager click keeps the guard's window open so a late IME commit defers instead of taking the
  // current page; it settles a deferred input first and skips the step when the code has moved on.
  assert.match(app, /const pagerClick = direction => \{/);
  assert.match(app, /if \(applyDeferredInput\(\)\) return;/);
  assert.doesNotMatch(app, /addEventListener\('click', \(\) => \{ gesture\.release\(\);/,
    'the pager click no longer releases the guard at once');
  assert.equal((app.match(/addEventListener\('click', \(\) => pagerClick\(/g) ?? []).length, 2,
    'both pager buttons go through pagerClick');
  // choose/switchMode/clear consume the field while the IME may still be composing, and the late
  // events are swallowed by a latch that outlives compositionend (Chromium fires the commit's
  // input after it), so they cannot revive the code.
  assert.match(app, /function consumeCodeField\(\) \{/);
  assert.match(app, /ime = compositionConsume\(ime\);/);
  const startHandler = app.slice(
    app.indexOf("code.addEventListener('compositionstart'"),
    app.indexOf("code.addEventListener('compositionupdate'"),
  );
  assert.match(startHandler, /if \(pageHidden\) \{[\s\S]*?return;[\s\S]*?\}/,
    'a composition opened after pagehide paints nothing');
  assert.ok(startHandler.indexOf('clearLatchTimer()') < startHandler.indexOf('ime = compositionStart()'),
    'a fresh composition drops the latch before it starts');
  assert.match(startHandler, /clearLatchTimer\(\);\n  ime = compositionStart\(\);/);
  assert.doesNotMatch(app, /code\.addEventListener\('compositionstart', \(\) => \{ ime = compositionStart\(\); \}\)/);
  assert.match(app, /code\.addEventListener\('compositionupdate', \(\) => \{[\s\S]*?if \(pageHidden\) code\.value = '';/,
    'a late composition update leaves the hidden field empty');
  // compositionend keeps an armed latch, holds the code, and arms the grace timer instead of
  // spending the latch the late input still needs to be swallowed by.
  const endHandler = app.slice(app.indexOf("code.addEventListener('compositionend'"), app.indexOf('function updateCode()'));
  assert.match(endHandler, /if \(ime\.stale\) \{/);
  assert.match(endHandler, /ime = compositionEnd\(ime\);/);
  assert.match(endHandler, /code\.value = state\.composition;/);
  assert.match(endHandler, /armLatchTimer\(\);/);
  assert.doesNotMatch(endHandler, /compositionSettle/,
    'compositionend must not spend the latch; the late input or the grace timer does');
  // The late input spends the latch, so normal typing resumes; the grace timer in app.js spends
  // it when that input never comes.
  const inputHandler = app.slice(app.indexOf('function updateCode()'), app.indexOf("code.addEventListener('input', updateCode)"));
  assert.ok(inputHandler.indexOf('if (pageHidden)') < inputHandler.indexOf('if (ime.stale)'),
    'a hidden page clears the field before the stale latch can write to it');
  assert.match(inputHandler, /if \(ime\.stale\) \{/);
  assert.match(inputHandler, /clearLatchTimer\(\);\n    ime = compositionSettle\(\);/);
  assert.match(inputHandler, /code\.value = state\.composition;/);
  assert.match(app, /const LATCH_GRACE_MS = 150;/);
  assert.match(app, /const armLatchTimer = \(\) => \{/);
  assert.match(app, /latchTimer = setTimeout\(\(\) => \{/);
  assert.match(app, /if \(!ime\.stale\) return; \/\/ The late input already spent the latch\./);
  for (const [name, pattern] of [
    ['choose', /function choose\(candidate\) \{[\s\S]*?consumeCodeField\(\);/],
    ['switchMode', /async function switchMode\(id\) \{[\s\S]*?consumeCodeField\(\);/],
    ['clear', /\$\('clear'\)\.addEventListener\('click'[\s\S]*?consumeCodeField\(\);/],
  ]) assert.match(app, pattern, `${name} consumes the code field when it runs`);

  // Focus on a candidate survives a list rebuild, and the clipboard fallback selects explicitly.
  assert.match(app, /candidatesElement\.contains\(document\.activeElement\)/);
  assert.match(app, /dataset\.candidateId/);
  assert.match(app, /setSelectionRange\(0, editor\.value\.length\)/);

  // insert() no longer renders on its own; the caller renders once after updating state.
  const insertBody = app.slice(app.indexOf('function insert(value)'), app.indexOf('function choose(candidate)'));
  assert.doesNotMatch(insertBody, /render\(\)/);

  // .primary:hover keeps one inverting CanvasText-on-Canvas pair; no color-mix() refinement follows.
  const hoverIndex = css.indexOf('.primary:hover');
  assert.ok(hoverIndex >= 0);
  const hoverBody = css.slice(hoverIndex, css.indexOf('}', hoverIndex));
  assert.match(hoverBody, /background: var\(--text\)/);
  assert.match(hoverBody, /color: var\(--surface\)/);
  assert.doesNotMatch(hoverBody, /color-mix/);
  assert.equal(css.indexOf('@supports', hoverIndex), -1, 'no @supports refinement follows the hover rule');
});

test('pagehide and pageshow drop the IME latch, its timer and the spent field together', async () => {
  const app = await readFile(publicFile('app.js'), 'utf8');
  // One reset owns the three pieces of bookkeeping that must not cross a pagehide or a
  // back/forward-cache thaw: an armed latch would eat the restored page's first keystroke, its
  // timer could settle the code after the thaw, and a spent field text would swallow a code the
  // user types again. Both page events use it, so neither path can restore half a state.
  const reset = app.slice(app.indexOf('const resetImeState = () => {'), app.indexOf('let lastAnnouncement'));
  assert.match(reset, /clearLatchTimer\(\);\n  clearSpentField\(\);\n  ime = IDLE_COMPOSITION;/);
  const hide = app.slice(app.indexOf('function forgetPageState()'), app.indexOf("window.addEventListener('pagehide'"));
  assert.match(hide, /resetImeState\(\);/);
  const show = app.slice(app.indexOf("window.addEventListener('pageshow'"), app.indexOf('// A client that could not even create its worker'));
  assert.match(show, /resetImeState\(\);/);
});

test('the header credits upstream and links to the project on GitHub', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const header = html.slice(html.indexOf('<header>'), html.indexOf('</header>'));
  // The upstream credit follows the local-processing line and links to the desktop project.
  assert.match(header,
    /全部喺你部機處理：唔會上傳，亦唔會儲存你打過嘅字。\s*<\/p>\s*<p class="subtle attribution">碼表、詞庫同整句引擎源自<a href="https:\/\/github\.com\/keithligh\/KeyKeyWin">桌上版 KeyKeyWin<\/a>（MIT，Keith Li）。<\/p>/);
  // The repository link is an inline SVG with an accessible name and no external asset.
  const repoLink = /<a\b[^>]*href="https:\/\/github\.com\/unclehkton\/KeyKeyWin_Web"[^>]*>/.exec(header);
  assert.ok(repoLink, 'the header links to KeyKeyWin_Web on GitHub');
  assert.match(repoLink[0], /aria-label="[^"]+"/);
  assert.match(header, /<svg[^>]*aria-hidden="true"[\s\S]*?<\/svg>/, 'the icon is an inline SVG');
  assert.doesNotMatch(header, /<img\b|https:\/\/[^"']+\.(png|jpe?g|gif|svg|css|js)/i);
});

test('the published site keeps nothing in local storage', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const headers = await readFile(publicFile('_headers'), 'utf8');
  // Only tracked files: docs/ and AGENTS.md are untracked and absent in a fresh clone.
  const readme = await readFile(new URL('../README.md', import.meta.url), 'utf8');

  // No shipped file may reach for a storage API, so the page forgets everything on reload.
  const shipped = (await readdir(new URL('../public/', import.meta.url), { recursive: true }))
    .filter(name => /\.(js|html|css)$/.test(name));
  assert.ok(shipped.includes('app.js') && shipped.includes('session.js'));
  // The Phase 2 files are inside the same guard, not beside it.
  assert.ok(shipped.includes('smart.js') && shipped.includes('smartcantonese.worker.js'));
  for (const name of shipped) {
    const text = await readFile(new URL(`../public/${name}`, import.meta.url), 'utf8');
    assert.doesNotMatch(text, /localStorage|sessionStorage|indexedDB|navigator\.locks/i,
      `${name} must not touch local storage`);
  }
  // The opt-in toggle, clear button and status region are gone from the page.
  assert.doesNotMatch(html, /id="remember"|id="clear-learning"|id="learning-status"|Web Locks/);
  // The README and the served headers state the close-page-and-forget behaviour.
  assert.match(readme, /唔會儲存你打過嘅字/);
  assert.match(readme, /關頁即忘/);
  assert.match(readme, /只留喺瀏覽器記憶體/);
  assert.doesNotMatch(readme, /session-only minor learning/);
  assert.match(headers, /no localStorage, IndexedDB/);
});
