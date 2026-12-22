import { readFile, mkdir, writeFile } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';
import { createHash } from 'node:crypto';
import { resolve } from 'node:path';
import { parseCin } from '../public/cin.js';

const root = resolve(import.meta.dirname, '..');
const tables = [
  ['NewYale.cin', 'newyale', '96490cf63fdc0b373b754fbd6c2f7742d8b5972221b3bed51484ffe2b99e2b1a'],
  ['Relaxhk.cin', 'relaxhk', 'c3f33bed0fd11e1f0ffae16903d45d938cf288deef783f474dd066e3dbeaacfb'],
];
const BUDGET = 500_000; // Each lazy-loaded JSON must transfer in a few hundred KB with gzip.
const patterns = [
  /NewYale\.cin[\s\S]*?Keith Li[\s\S]*?MIT License[\s\S]*?CC-BY-4\.0/,
  /Author:\s*Keith Li/,
];

// Check all inputs before writing any output.
const outputs = [];
for (const [position, [filename, id, digest]] of tables.entries()) {
  const sourceBytes = await readFile(resolve(root, 'data-src', filename));
  if (createHash('sha256').update(sourceBytes).digest('hex') !== digest)
    throw new Error(`${filename}: SHA-256 與固定版本不符；停止建置`);
  const text = sourceBytes.toString('utf8');
  if (!patterns[position].test(text.slice(0, 5000)))
    throw new Error(`${filename}: 授權／來源 header 與預期不符，未輸出碼表`);
  const parsed = parseCin(text);
  for (const key of Object.keys(parsed)) {
    if (/^[a-z]+$/.test(key)) continue;
    throw new Error(`${filename}: key ${JSON.stringify(key)} 唔係英文字母 a–z；停止建置`);
  }
  const compact = Object.fromEntries(Object.entries(parsed).map(([key, candidates]) =>
    [key, candidates.every(value => Array.from(value).length === 1) ? candidates.join('') : candidates]));
  const json = JSON.stringify({ keys: compact });
  const bytes = Buffer.byteLength(json);
  const gzip = gzipSync(json, { level: 9 }).byteLength;
  const entries = Object.values(parsed).reduce((total, candidates) => total + candidates.length, 0);
  console.log(`${id}: ${bytes} JSON bytes, ${gzip} gzip bytes, ${Object.keys(parsed).length} keys, ${entries} 對照`);
  if (gzip > BUDGET) throw new Error(`${filename}: gzip 超出 ${BUDGET} bytes 體積預算，需分拆碼表；停止建置`);
  if (bytes > 25 * 1024 * 1024) throw new Error(`${filename}: 超出 Cloudflare Pages 25 MiB 單檔上限`);
  outputs.push([id, json]);
}
await mkdir(resolve(root, 'public/data'), { recursive: true });
for (const [id, json] of outputs) await writeFile(resolve(root, 'public/data', `${id}.json`), json);
