#!/usr/bin/env node
// Builds the Phase 2 SmartCantonese web artifacts into `public/data/`.
//
// Inputs (none committed):
//   data-src/KeyKeyLexicon.klm   the upstream lexicon, extracted from the portable release
//   engine/                      the Rust crate (upstream engine + the web seams)
//
// Outputs (committed, and counted by scripts/check-size.mjs):
//   public/data/smartcantonese.lex           Brotli-compressed KKLM2026 web lexicon
//   public/data/smartcantonese.wasm          wasm32 module (decompresses the lexicon in wasm)
//   public/data/smartcantonese-manifest.json sizes, digests and counts for attribution/tests
//
// The lexicon keeps an opaque `.lex` extension on purpose. A `.klm.br` name invites the host to
// serve it with `Content-Encoding: br`, which would make the browser decompress it and hand the
// worker plain bytes. Decompression belongs to the wasm module, so nothing in the HTTP layer may
// claim the payload.
//
// The build is reproducible: the same `.klm` and the same toolchain give byte-identical outputs.
// Needs Node.js 22.7+ and a Rust toolchain with the `wasm32-unknown-unknown` target:
//
//   rustup target add wasm32-unknown-unknown
//   node scripts/build-lexicon.mjs

import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { brotliCompressSync, constants as zlibConstants } from 'node:zlib';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');

// The pinned upstream lexicon: the portable release `v1.0.21` build artifact.
const SOURCE = join(root, 'data-src', 'KeyKeyLexicon.klm');
const SOURCE_BYTES = 37_679_824;
const SOURCE_SHA256 = 'a73a89ab9f360eef4e748f206bf67bf8c127efda513444bb4d41c50859594f85';

// Stamped into the web lexicon; it also records where the data came from.
const LEXICON_VERSION = '1.0.21-win11-2026-keykeyweb';

const DATA_DIR = join(root, 'public', 'data');
const LEXICON_OUT = join(DATA_DIR, 'smartcantonese.lex');
const WASM_OUT = join(DATA_DIR, 'smartcantonese.wasm');
const MANIFEST_OUT = join(DATA_DIR, 'smartcantonese-manifest.json');

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { cwd: root, encoding: 'utf8', ...options });
  if (result.error) throw new Error(`${command}: ${result.error.message}`);
  if (result.status !== 0) {
    throw new Error(`${command} ${args.join(' ')} failed (${result.status})\n${result.stdout ?? ''}${result.stderr ?? ''}`);
  }
  return result;
}

async function main() {
  const source = await readFile(SOURCE).catch(() => {
    throw new Error(
      `缺少 ${SOURCE}。由上游 release v1.0.21 抽取（見 README），再重試。`,
    );
  });
  if (source.length !== SOURCE_BYTES)
    throw new Error(`${SOURCE}: ${source.length} bytes，預期 ${SOURCE_BYTES}`);
  const digest = createHash('sha256').update(source).digest('hex');
  if (digest !== SOURCE_SHA256)
    throw new Error(`${SOURCE}: SHA-256 ${digest} 與固定版本不符；停止建置`);

  console.log('building the Rust crate (native + wasm32)…');
  run('cargo', ['build', '--release'], { cwd: join(root, 'engine'), stdio: 'inherit' });
  run('cargo', ['build', '--release', '--lib', '--target', 'wasm32-unknown-unknown'], {
    cwd: join(root, 'engine'),
    stdio: 'inherit',
  });

  const weblex = join(root, 'engine', 'target', 'release', 'weblex');
  const rawLexicon = join(root, 'engine', 'target', 'smartcantonese.klm');
  const built = run(weblex, [
    '--klm', SOURCE,
    '--out', rawLexicon,
    '--version', LEXICON_VERSION,
    '--with-newyale-cin',
    '--verify',
  ]);
  process.stderr.write(built.stderr);

  const groups = /groups=(\d+)/.exec(built.stderr);
  const entries = /unigrams=(\d+)/.exec(built.stderr);
  const bigrams = /bigrams=(\d+)/.exec(built.stderr);
  if (!/BIT-EXACT SUBSET/.test(built.stderr))
    throw new Error('weblex did not confirm a bit-exact subset; refusing to publish');

  const raw = await readFile(rawLexicon);
  const compressed = brotliCompressSync(raw, {
    params: {
      [zlibConstants.BROTLI_PARAM_QUALITY]: 11,
      [zlibConstants.BROTLI_PARAM_LGWIN]: 24,
      [zlibConstants.BROTLI_PARAM_SIZE_HINT]: raw.length,
    },
  });
  const wasm = await readFile(
    join(root, 'engine', 'target', 'wasm32-unknown-unknown', 'release', 'keykey_smartcantonese_web.wasm'),
  );

  await mkdir(DATA_DIR, { recursive: true });
  await writeFile(LEXICON_OUT, compressed);
  await writeFile(WASM_OUT, wasm);
  await writeFile(MANIFEST_OUT, `${JSON.stringify({
    version: LEXICON_VERSION,
    source: { file: 'KeyKeyLexicon.klm', bytes: source.length, sha256: digest },
    unigram_entries: entries ? Number(entries[1]) : null,
    unigram_groups: groups ? Number(groups[1]) : null,
    bigram_entries: bigrams ? Number(bigrams[1]) : null,
    lexicon: {
      file: 'smartcantonese.lex',
      codec: 'brotli',
      uncompressed_bytes: raw.length,
      compressed_bytes: compressed.length,
      compressed_sha256: createHash('sha256').update(compressed).digest('hex'),
    },
    wasm: {
      bytes: wasm.length,
      sha256: createHash('sha256').update(wasm).digest('hex'),
    },
  }, null, 2)}\n`);

  console.log(`\n${LEXICON_OUT}: ${compressed.length} bytes (uncompressed ${raw.length})`);
  console.log(`${WASM_OUT}: ${wasm.length} bytes`);
  console.log(`${MANIFEST_OUT}: written`);
}

await main();
