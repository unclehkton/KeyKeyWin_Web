import test from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtemp, mkdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const checker = fileURLToPath(new URL('../scripts/check-size.mjs', import.meta.url));

async function fixture(t) {
  const dir = await mkdtemp(join(tmpdir(), 'keykey-size-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

function check(dir, budget = 10) {
  return spawnSync(process.execPath, [checker, '--dir', dir, '--budget', String(budget)], { encoding: 'utf8' });
}

test('size check passes at the budget and lists the largest nested files', async t => {
  const dir = await fixture(t);
  await mkdir(join(dir, 'nested'));
  await writeFile(join(dir, 'nested', 'large.txt'), '123456');
  await writeFile(join(dir, 'small.txt'), '1234');
  const result = check(dir);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /nested\/large\.txt: 6 bytes/);
  assert.match(result.stdout, /small\.txt: 4 bytes/);
  assert.ok(result.stdout.indexOf('nested/large.txt') < result.stdout.indexOf('small.txt'));
  assert.match(result.stdout, /Total: 10 bytes/);
  assert.match(result.stdout, /Budget usage: 100\.00%/);
});

test('size check rejects an over-budget total of individually valid files', async t => {
  const dir = await fixture(t);
  await writeFile(join(dir, 'one.txt'), '123456');
  await writeFile(join(dir, 'two.txt'), '12345');
  const result = check(dir);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Total.*exceeds.*1 byte/);
  assert.doesNotMatch(result.stderr, /one\.txt.*exceeds|two\.txt.*exceeds/);
});

test('size check rejects an oversized individual file', async t => {
  const dir = await fixture(t);
  await writeFile(join(dir, 'oversized.txt'), '12345678901');
  const result = check(dir);
  assert.equal(result.status, 1);
  assert.match(result.stderr, /oversized\.txt.*exceeds.*1 byte/);
});

test('size check reports only the ten largest files', async t => {
  const dir = await fixture(t);
  for (let size = 1; size <= 11; size++)
    await writeFile(join(dir, `file-${size}.txt`), 'x'.repeat(size));
  const result = check(dir, 66);
  assert.equal(result.status, 0, result.stderr);
  assert.equal([...result.stdout.matchAll(/  file-\d+\.txt:/g)].length, 10);
  assert.doesNotMatch(result.stdout, /file-1\.txt/);
  assert.ok(result.stdout.indexOf('file-11.txt') < result.stdout.indexOf('file-10.txt'));
});
