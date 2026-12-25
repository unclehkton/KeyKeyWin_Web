// The single source for the upstream release this site is built against. When the vendored engine,
// tables and lexicon move to a newer KeyKeyWin release, update this object and the pages render the
// new version, date and commit.
export const UPSTREAM = Object.freeze({
  name: 'KeyKeyWin',
  version: 'v1.0.34',
  released: '2026-12-24',
  commit: '03a52e7',
  fullCommit: '03a52e702c970469fb8f66800edde9b62de610df',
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
