// The site names the upstream release it was built from. Version, date and commit live in one
// constant so a later KeyKeyWin update does not have to chase several pages, and the README keeps
// the same values visible to anyone arriving from GitHub.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

import { UPSTREAM, upstreamReference, renderUpstream } from '../public/upstream.js';

const read = name => readFile(new URL(`../public/${name}`, import.meta.url), 'utf8');

test('the upstream release is pinned in one constant', () => {
  assert.deepEqual({ ...UPSTREAM }, {
    name: 'KeyKeyWin',
    version: 'v1.2.1',
    released: '2027-01-01',
    commit: 'ed8f796',
    fullCommit: 'ed8f796936f5c8e056307372b11a5f37896f2f06',
    url: 'https://github.com/keithligh/KeyKeyWin',
    license: 'MIT',
    author: 'Keith Li',
  });
  const reference = upstreamReference();
  assert.equal(reference, 'KeyKeyWin v1.2.1（2027-01-01 release，commit ed8f796）');
  for (const part of [UPSTREAM.version, UPSTREAM.released, UPSTREAM.commit])
    assert.ok(reference.includes(part), `reference is missing ${part}`);
});

test('the footer and attribution slots render the reference and repository link', () => {
  const slot = () => ({ textContent: '', attributes: {}, setAttribute(name, value) { this.attributes[name] = value; } });
  const nodes = {
    '[data-upstream-reference]': [slot()],
    '[data-upstream-version]': [slot()],
    '[data-upstream-date]': [slot()],
    '[data-upstream-commit]': [slot()],
    '[data-upstream-link]': [slot()],
  };
  renderUpstream({ querySelectorAll: selector => nodes[selector] ?? [] });

  assert.equal(nodes['[data-upstream-reference]'][0].textContent, upstreamReference());
  assert.equal(nodes['[data-upstream-version]'][0].textContent, UPSTREAM.version);
  assert.equal(nodes['[data-upstream-date]'][0].textContent, UPSTREAM.released);
  assert.equal(nodes['[data-upstream-commit]'][0].textContent, UPSTREAM.commit);
  assert.equal(nodes['[data-upstream-link]'][0].attributes.href, UPSTREAM.url);
});

test('the pages and README publish the pinned upstream release', async () => {
  const index = await read('index.html');
  const attribution = await read('attribution.html');
  for (const html of [index, attribution]) {
    assert.match(html, /<script type="module" src="\.\/upstream\.js"><\/script>/);
    assert.match(html, /data-upstream-reference/);
    assert.match(html, /data-upstream-link/);
    assert.match(html, /href="https:\/\/github\.com\/keithligh\/KeyKeyWin"/);
    // The date has no second copy in the markup; the constant supplies it at render time.
    assert.doesNotMatch(html, /2026-12-24|2026-12-26|2026-12-30|2027-01-01/);
  }
  assert.match(index, /本網站參照 <span data-upstream-reference>/);
  assert.match(attribution, /本專案參照 <a [^>]*data-upstream-link>KeyKeyWin<\/a> <span data-upstream-reference>/);

  const readme = await readFile(new URL('../README.md', import.meta.url), 'utf8');
  for (const value of [UPSTREAM.url, UPSTREAM.version, UPSTREAM.released, UPSTREAM.commit, UPSTREAM.license, UPSTREAM.author])
    assert.ok(readme.includes(value), `README is missing ${value}`);
  for (const claim of ['免安裝', '全本地', '零儲存'])
    assert.ok(readme.includes(claim), `README is missing the web/desktop distinction: ${claim}`);
  assert.match(readme, /網頁版/);
  assert.match(readme, /桌面版/);
});
