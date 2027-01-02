#!/usr/bin/env node
// Builds the Phase 2 SmartCantonese web artifacts into `public/data/`.
//
// Inputs (none committed):
//   data-src/KeyKeyLexicon.klm             the upstream lexicon, extracted from the portable release
//   data-src/KeyKeyLexicon-1.0.38.klm       the earlier release, for the abbreviation groups that
//                                           v1.2.0 trimmed (see `--restore-ci-from` in weblex.rs)
//   engine/                                the Rust crate (upstream engine + the web seams)
//
// Outputs (committed, and counted by scripts/check-size.mjs):
//   public/data/smartcantonese.lex           Brotli-compressed KKLM2026 web lexicon
//   public/data/blended-cangjie.lex          lazily loaded Cangjie 3/5 tables for the 混 mode
//   public/data/english.json                 lazy @E: map for the table modes' 英譯 switch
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

// The pinned upstream lexicon: the portable release `v1.2.0` build artifact. v1.2.1 ships a
// lexicon with the same Cantonese and English records and a different version string.
const SOURCE = join(root, 'data-src', 'KeyKeyLexicon.klm');
const SOURCE_BYTES = 45_260_080;
const SOURCE_SHA256 = '72bd3453418a76918767e8fdca5e1e35124e764f10904a07bee995b1cf0c1b8d';
// The portable release `v1.0.38` artifact. Upstream v1.2.0 trims the low-frequency tail of the
// `@CI:` abbreviation index; the web lexicon puts those groups back with this file's exact bytes.
const RESTORED_SOURCE = join(root, 'data-src', 'KeyKeyLexicon-1.0.38.klm');
const RESTORED_BYTES = 47_537_328;
const RESTORED_SHA256 = 'bfa68b2fd5392af780c60e82c3dddc71a4b6a5f06a6d4d1090cedfc663e8d318';

// Stamped into the web lexicon; it also records where the data came from.
const LEXICON_VERSION = '1.2.0-win11-2026-keykeyweb';

const DATA_DIR = join(root, 'public', 'data');
const LEXICON_OUT = join(DATA_DIR, 'smartcantonese.lex');
const CANGJIE_OUT = join(DATA_DIR, 'blended-cangjie.lex');
const ENGLISH_OUT = join(DATA_DIR, 'english.json');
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

async function checkRestoredSource() {
  const restored = await readFile(RESTORED_SOURCE).catch(() => null);
  if (!restored) {
    throw new Error(
      `缺少 ${RESTORED_SOURCE}。由上游 release v1.0.38 抽取（見 README），再重試。`,
    );
  }
  if (restored.length !== RESTORED_BYTES)
    throw new Error(`${RESTORED_SOURCE}: ${restored.length} bytes，預期 ${RESTORED_BYTES}`);
  const digest = createHash('sha256').update(restored).digest('hex');
  if (digest !== RESTORED_SHA256)
    throw new Error(`${RESTORED_SOURCE}: SHA-256 ${digest} 與固定版本不符；停止建置`);
}

async function main() {
  const source = await readFile(SOURCE).catch(() => {
    throw new Error(
      `缺少 ${SOURCE}。由上游 release v1.2.0 抽取（見 README），再重試。`,
    );
  });
  if (source.length !== SOURCE_BYTES)
    throw new Error(`${SOURCE}: ${source.length} bytes，預期 ${SOURCE_BYTES}`);
  const digest = createHash('sha256').update(source).digest('hex');
  if (digest !== SOURCE_SHA256)
    throw new Error(`${SOURCE}: SHA-256 ${digest} 與固定版本不符；停止建置`);
  await checkRestoredSource();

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
    '--restore-ci-from', RESTORED_SOURCE,
    '--english-json', ENGLISH_OUT,
    '--verify',
  ]);
  process.stderr.write(built.stderr);

  const verified = /BIT-EXACT SUBSET: (.*)/.exec(built.stderr)?.[1] ?? '';
  const groups = /groups=(\d+)/.exec(verified);
  const entries = /entries=(\d+)/.exec(verified);
  const bigrams = /bigrams=(\d+)/.exec(verified);
  const restored = /restored_ci_groups=(\d+)/.exec(verified);
  const english = /wrote .*: (\d+) English words/.exec(built.stderr);
  if (!verified || !restored)
    throw new Error('weblex did not confirm a bit-exact subset with the restored abbreviations; refusing to publish');

  // The 混 mode's Cangjie tables travel as a separate sidecar, fetched only when that mode is
  // selected. SmartCantonese alone keeps its low first-load weight.
  const rawCangjie = join(root, 'engine', 'target', 'blended-cangjie.klm');
  const builtCangjie = run(weblex, [
    '--klm', SOURCE,
    '--out', rawCangjie,
    '--version', LEXICON_VERSION,
    '--with-cangjie-cins',
    '--cins-only',
    '--verify',
  ]);
  process.stderr.write(builtCangjie.stderr);
  if (!/CANGJIE SIDECAR intact/.test(builtCangjie.stderr))
    throw new Error('weblex did not confirm the Cangjie sidecar; refusing to publish');
  const cangjieCounts = [...builtCangjie.stderr.matchAll(/keeping (\S+): (\d+) keys, (\d+) entries/g)]
    .map(match => ({ id: match[1], keys: Number(match[2]), entries: Number(match[3]) }));

  const raw = await readFile(rawLexicon);
  const compressed = brotliCompressSync(raw, {
    params: {
      [zlibConstants.BROTLI_PARAM_QUALITY]: 11,
      [zlibConstants.BROTLI_PARAM_LGWIN]: 24,
      [zlibConstants.BROTLI_PARAM_SIZE_HINT]: raw.length,
    },
  });
  const rawCj = await readFile(rawCangjie);
  const cangjieCompressed = brotliCompressSync(rawCj, {
    params: {
      [zlibConstants.BROTLI_PARAM_QUALITY]: 11,
      [zlibConstants.BROTLI_PARAM_LGWIN]: 24,
      [zlibConstants.BROTLI_PARAM_SIZE_HINT]: rawCj.length,
    },
  });
  const wasm = await readFile(
    join(root, 'engine', 'target', 'wasm32-unknown-unknown', 'release', 'keykey_smartcantonese_web.wasm'),
  );
  const englishBytes = await readFile(ENGLISH_OUT);

  await mkdir(DATA_DIR, { recursive: true });
  await writeFile(LEXICON_OUT, compressed);
  await writeFile(CANGJIE_OUT, cangjieCompressed);
  await writeFile(WASM_OUT, wasm);
  await writeFile(MANIFEST_OUT, `${JSON.stringify({
    version: LEXICON_VERSION,
    source: { file: 'KeyKeyLexicon.klm', bytes: source.length, sha256: digest },
    restored_ci: { file: 'KeyKeyLexicon-1.0.38.klm', bytes: RESTORED_BYTES, sha256: RESTORED_SHA256, groups: Number(restored[1]) },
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
    english: {
      file: 'english.json',
      words: english ? Number(english[1]) : null,
      bytes: englishBytes.length,
      sha256: createHash('sha256').update(englishBytes).digest('hex'),
    },
    cangjie: {
      file: 'blended-cangjie.lex',
      codec: 'brotli',
      uncompressed_bytes: rawCj.length,
      compressed_bytes: cangjieCompressed.length,
      compressed_sha256: createHash('sha256').update(cangjieCompressed).digest('hex'),
      tables: cangjieCounts,
    },
    wasm: {
      bytes: wasm.length,
      sha256: createHash('sha256').update(wasm).digest('hex'),
    },
  }, null, 2)}\n`);

  console.log(`\n${LEXICON_OUT}: ${compressed.length} bytes (uncompressed ${raw.length})`);
  console.log(`${ENGLISH_OUT}: ${englishBytes.length} bytes`);
  console.log(`${CANGJIE_OUT}: ${cangjieCompressed.length} bytes (uncompressed ${rawCj.length})`);
  console.log(`${WASM_OUT}: ${wasm.length} bytes`);
  console.log(`${MANIFEST_OUT}: written`);
}

await main();
