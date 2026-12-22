// The single source for the upstream release this site is built against. When the vendored engine,
// tables and lexicon move to a newer KeyKeyWin release, update this object and the pages render the
// new version, date and commit.
export const UPSTREAM = Object.freeze({
  name: 'KeyKeyWin',
  version: 'v1.0.25',
  released: '2026-12-22',
  commit: '1730277',
  fullCommit: '173027760a8b74ce9faa15d76505c5f7abc90266',
  url: 'https://github.com/keithligh/KeyKeyWin',
  license: 'MIT',
  author: 'Keith Li',
});

export const upstreamReference = () =>
  `${UPSTREAM.name} ${UPSTREAM.version}（${UPSTREAM.released} release，commit ${UPSTREAM.commit}）`;

export function renderUpstream(root) {
  const reference = upstreamReference();
  for (const node of root.querySelectorAll('[data-upstream-reference]')) node.textContent = reference;
  for (const node of root.querySelectorAll('[data-upstream-version]')) node.textContent = UPSTREAM.version;
  for (const node of root.querySelectorAll('[data-upstream-date]')) node.textContent = UPSTREAM.released;
  for (const node of root.querySelectorAll('[data-upstream-commit]')) node.textContent = UPSTREAM.commit;
  for (const node of root.querySelectorAll('[data-upstream-link]')) node.setAttribute('href', UPSTREAM.url);
}

if (typeof document !== 'undefined') {
  const apply = () => renderUpstream(document);
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', apply, { once: true });
  else apply();
}
