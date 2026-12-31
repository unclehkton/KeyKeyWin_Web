// A `cargo fmt` run over the crate reflows the vendored upstream files, and the reflowed code
// still compiles into a working engine. NOTICE.md holds the only record of the exact bytes that
// the site promises to ship, so each file is compared with that table and not with a second list.

import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readdir, readFile } from 'node:fs/promises';

const UPSTREAM = new URL('../engine/upstream/', import.meta.url);
const NOTICE = new URL('NOTICE.md', UPSTREAM);
const VENDORED = ['cantonese.rs', 'klm.rs', 'cin.rs', 'tc2sc.rs', 'hkscs.rs', 'atomic_io.rs', 'viterbi.rs', 'mandarin.rs'];

const sha256 = bytes => createHash('sha256').update(bytes).digest('hex');

async function noticeTable() {
  const notice = await readFile(NOTICE, 'utf8');
  return [...notice.matchAll(/^\| `([\w-]+\.rs)` \| (v\d+\.\d+\.\d+) \| `([0-9a-f]{64})` \|$/gm)]
    .map(match => ({ file: match[1], release: match[2], sha256: match[3] }));
}

test('the vendored upstream files match the SHA-256 table in NOTICE.md', async () => {
  const table = await noticeTable();
  assert.deepEqual(table.map(row => row.file), VENDORED, 'NOTICE.md must list exactly the vendored files');

  const present = (await readdir(UPSTREAM)).filter(name => name.endsWith('.rs')).sort();
  assert.deepEqual(present, [...VENDORED].sort(), 'engine/upstream holds a file that NOTICE.md does not list, or is missing one');

  for (const { file, release, sha256: expected } of table) {
    const actual = sha256(await readFile(new URL(file, UPSTREAM)));
    assert.equal(actual, expected, `${file} is not byte-identical to the upstream ${release} copy recorded in NOTICE.md`);
  }
});
