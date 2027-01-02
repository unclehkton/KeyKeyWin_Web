#!/usr/bin/env node
// Regenerates the desktop reference fixture used by `tests/smart-engine.test.mjs`.
//
// The reference comes from `harness`, which compiles the **unmodified** upstream decoder against the
// **full** original `KeyKeyLexicon.klm`. That is the closest available stand-in for the desktop
// binary. The reference is captured with every romanisation helper off (lazy sounds, initial and
// mixed abbreviations), which is also how the shipped module starts; `tests/smart-engine.test.mjs`
// adds a separate check for the v1.2.1 defaults. The test then replays the same queries through the
// shipped web artifacts (`public/data/smartcantonese.wasm` + `.lex`) and requires identical text,
// romanisation preedit, incomplete flag and candidate order.
//
// Needs `data-src/KeyKeyLexicon.klm` (gitignored) and a Rust toolchain. Not needed to run the
// tests: the generated fixture is committed.
//
//   node scripts/make-smart-fixture.mjs

import { spawnSync } from 'node:child_process';
import { readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const SOURCE = join(root, 'data-src', 'KeyKeyLexicon.klm');
const QUERIES = join(root, 'tests', 'fixtures', 'smart-queries.txt');
const REFERENCE = join(root, 'tests', 'fixtures', 'smart-reference.jsonl');
const SCHEMES = ['newyale', 'yale', 'sidneylau', 'eduhk', 'jyutping'];

try {
  await readFile(SOURCE);
} catch {
  throw new Error(`缺少 ${SOURCE}。由上游 release v1.2.0 抽取（見 README），再重試。`);
}

const cargo = spawnSync('cargo', ['build', '--release'], { cwd: join(root, 'engine'), stdio: 'inherit' });
if (cargo.status !== 0) throw new Error('cargo build --release failed');

const harness = join(root, 'engine', 'target', 'release', 'harness');
const records = [];
for (const scheme of SCHEMES) {
  const run = spawnSync(
    harness,
    ['--klm', SOURCE, '--queries', QUERIES, '--scheme', scheme, '--candidate-limit', '8', '--repeat', '3'],
    { encoding: 'utf8' },
  );
  if (run.status !== 0) throw new Error(`harness failed for ${scheme}: ${run.stderr}`);
  if (!/nondeterministic queries: 0/.test(run.stderr))
    throw new Error(`harness reported a nondeterministic query for ${scheme}`);
  for (const line of run.stdout.split('\n')) {
    if (!line.trim()) continue;
    const record = JSON.parse(line);
    records.push({
      s: scheme,
      q: record.q,
      text: record.text,
      preedit: record.preedit,
      incomplete: record.incomplete,
      candidates: record.candidates,
    });
  }
  process.stderr.write(`${scheme}: ${records.length} records so far\n`);
}

await writeFile(REFERENCE, `${records.map(record => JSON.stringify(record)).join('\n')}\n`);
console.log(`wrote ${REFERENCE}: ${records.length} records (${SCHEMES.length} schemes)`);
