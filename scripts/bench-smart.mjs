#!/usr/bin/env node
// Measures the SmartCantonese mode in a headless browser: first-load time, per-key latency, the
// non-blocking start-up and the phone layout.
//
// Playwright is deliberately not a project dependency (the site itself has none). Point the script
// at an installed copy:
//
//   npm install --prefix /tmp/kkbench playwright-core
//   node scripts/bench-smart.mjs \
//     --playwright /tmp/kkbench/node_modules/playwright-core/index.js \
//     --browser chromium \
//     --executable "$HOME/Library/Caches/ms-playwright/chromium-1234/chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing" \
//     --out /tmp/keykey-bench
//
// `--browser webkit` with `--executable .../webkit-2311/pw_run.sh` runs the same measurement on the
// Safari engine.
//
// The local server mirrors `public/_headers`, including the Content-Security-Policy, so the numbers
// are measured under the policy the site ships. It never sets Content-Encoding: the lexicon is an
// opaque Brotli payload that the wasm module decompresses itself.

import { createServer } from 'node:http';
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { extname, join, resolve } from 'node:path';

const argv = process.argv.slice(2);
const flag = (name, fallback) => {
  const index = argv.indexOf(`--${name}`);
  return index === -1 ? fallback : argv[index + 1];
};

const root = resolve(import.meta.dirname, '..');
const publicDir = join(root, 'public');
const outDir = resolve(flag('out', '/tmp/keykey-bench'));
const playwrightModule = flag('playwright', 'playwright-core');
const browserName = flag('browser', 'chromium');
const executablePath = flag('executable', '');
const lexiconDelayMs = Number(flag('lexicon-delay', '2000'));

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.wasm': 'application/wasm',
  '.lex': 'application/octet-stream',
  '.txt': 'text/plain; charset=utf-8',
  '.svg': 'image/svg+xml',
};
const sleep = ms => new Promise(done => setTimeout(done, ms));

// Set while the non-blocking start-up is measured; zero for every other request.
let lexiconDelay = 0;
const served = [];

async function shippedPolicy() {
  const headers = await readFile(join(publicDir, '_headers'), 'utf8');
  const csp = /Content-Security-Policy:\s*(.+)/.exec(headers);
  if (!csp) throw new Error('public/_headers has no Content-Security-Policy');
  return csp[1].trim();
}

function startServer(csp) {
  const server = createServer(async (request, response) => {
    const started = Date.now();
    const path = new URL(request.url, 'http://localhost').pathname;
    const relative = (path === '/' ? '/index.html' : path).replace(/^\/+/, '');
    const file = join(publicDir, relative);
    if (!file.startsWith(publicDir)) {
      response.writeHead(403).end();
      return;
    }
    let body;
    try {
      body = await readFile(file);
    } catch {
      served.push({ url: path, status: 404, bytes: 0 });
      response.writeHead(404, { 'Content-Type': 'text/plain' }).end('not found');
      return;
    }
    if (lexiconDelay > 0 && path.endsWith('.lex')) await sleep(lexiconDelay);
    const type = TYPES[extname(file)] ?? 'application/octet-stream';
    const etag = `"${createHash('sha1').update(body).digest('hex')}"`;
    // No Content-Encoding, ever: the payload is handed over exactly as stored. The cache headers
    // match what Cloudflare Pages does by default (revalidate, so a reload costs a 304 and no body).
    const headers = {
      'Content-Type': type,
      ETag: etag,
      'Cache-Control': 'public, max-age=0, must-revalidate',
      'Content-Security-Policy': csp,
      'X-Content-Type-Options': 'nosniff',
      'Referrer-Policy': 'no-referrer',
    };
    if (request.headers['if-none-match'] === etag) {
      served.push({ url: path, status: 304, bytes: 0, type, encoding: null, ms: Date.now() - started });
      response.writeHead(304, headers).end();
      return;
    }
    response.writeHead(200, { ...headers, 'Content-Length': body.length });
    response.end(body);
    served.push({ url: path, status: 200, bytes: body.length, type, encoding: null, ms: Date.now() - started });
  });
  return new Promise(done => server.listen(0, '127.0.0.1', () => done(server)));
}

// Installed before any page script runs, so it can watch the worker the page itself creates and
// trip on any on-device storage the page might reach for.
const PAGE_HOOK = () => {
  const touched = [];
  window.__storageTouched = touched;
  const watch = (target, name) => {
    const descriptor = Object.getOwnPropertyDescriptor(target, name);
    if (!descriptor) return;
    Object.defineProperty(target, name, {
      configurable: true,
      get() { touched.push(`${name}=get`); return descriptor.get?.call(target); },
      set(value) { touched.push(`${name}=set`); return descriptor.set?.call(target, value); },
    });
  };
  watch(Window.prototype, 'localStorage');
  watch(Window.prototype, 'sessionStorage');
  watch(Window.prototype, 'indexedDB');
  watch(Window.prototype, 'caches');
  watch(Document.prototype, 'cookie');

  const Original = window.Worker;
  window.__smart = { ready: null, error: null, readyAt: null };
  window.Worker = class extends Original {
    constructor(...args) {
      super(...args);
      this.addEventListener('message', event => {
        const data = event.data;
        if (!data) return;
        if (data.type === 'ready') {
          window.__smart.ready = data;
          window.__smart.readyAt = performance.now();
        }
        if (data.type === 'error') window.__smart.error = data.message;
      });
    }
  };
};

// Feeds each key into the editor and times the wait for the candidate list to change.
function typeBurst(page, keys) {
  return page.evaluate(async keys => {
    const editor = document.getElementById('editor');
    const list = document.getElementById('candidates');
    editor.focus();
    const wait = () => new Promise(done => {
      const observer = new MutationObserver(() => { observer.disconnect(); done(); });
      observer.observe(list, { childList: true, subtree: true });
      setTimeout(() => { observer.disconnect(); done(); }, 2000);
    });
    const samples = [];
    for (const key of keys) {
      const settled = wait();
      const started = performance.now();
      editor.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
      await settled;
      samples.push(performance.now() - started);
    }
    return samples;
  }, keys);
}

const percentile = (sorted, fraction) => sorted[Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * fraction))];
const summarise = samples => {
  if (samples.length === 0) return { samples: 0 };
  const sorted = [...samples].sort((a, b) => a - b);
  return {
    samples: sorted.length,
    p50: Number(percentile(sorted, 0.5).toFixed(1)),
    p95: Number(percentile(sorted, 0.95).toFixed(1)),
    max: Number(sorted[sorted.length - 1].toFixed(1)),
    mean: Number((sorted.reduce((total, value) => total + value, 0) / sorted.length).toFixed(1)),
  };
};

async function main() {
  const playwright = await import(playwrightModule);
  // playwright-core is CommonJS, so the browser classes arrive either directly or under `default`.
  const modules = playwright.default ?? playwright;
  const browserType = modules[browserName];
  if (!browserType) throw new Error(`${playwrightModule} exports no "${browserName}"; use --browser chromium|webkit`);
  const csp = await shippedPolicy();
  await mkdir(outDir, { recursive: true });
  const server = await startServer(csp);
  const origin = `http://127.0.0.1:${server.address().port}/`;
  const browser = await browserType.launch({
    executablePath: executablePath || undefined,
    args: browserName === 'chromium' ? ['--no-first-run', '--no-default-browser-check'] : [],
  });
  const report = {
    origin,
    browser: `${browserName} ${browser.version()}`,
    node: process.version,
    screenshots: [],
  };
  const shot = name => join(outDir, `${browserName}-${name}.png`);

  try {
    // --- Cold load: a fresh context, so the numbers include the whole first transfer. -----------
    const coldContext = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const cold = await coldContext.newPage();
    const requests = [];
    const dataResponses = [];
    cold.on('request', request => requests.push(request.url().replace(origin, '')));
    cold.on('response', response => {
      const url = response.url().replace(origin, '');
      if (/smartcantonese\.(lex|wasm)/.test(url)) {
        dataResponses.push({ url, status: response.status(), headers: response.headers() });
      }
    });
    await cold.addInitScript(PAGE_HOOK);
    const navigationStart = Date.now();
    await cold.goto(origin, { waitUntil: 'domcontentloaded' });
    report.domContentLoadedMs = Date.now() - navigationStart;
    await cold.waitForFunction(() => window.__smart && (window.__smart.ready || window.__smart.error),
      null, { timeout: 120000, polling: 25 });
    const workerError = await cold.evaluate(() => window.__smart.error);
    if (workerError) throw new Error(`the worker reported an error: ${workerError}`);
    const ready = await cold.evaluate(() => window.__smart.ready);
    const requestsAtReady = requests.length;
    report.cold = {
      workerReadyAtMs: Math.round((await cold.evaluate(() => window.__smart.readyAt))),
      wallClockReadyMs: Date.now() - navigationStart,
      lexiconLoadMs: ready.timings.loadMs,
      transportBytes: ready.transportBytes,
      info: ready.info,
      requests: requests.slice(),
    };
    report.transport = dataResponses;

    // Per-key latency inside the page, then a burst of real key presses end to end.
    report.latencyKeys = summarise(await typeBurst(cold, [...'neihouneihou']));
    await cold.keyboard.press('Escape');
    await cold.evaluate(() => { document.getElementById('editor').value = ''; });
    const burstStart = Date.now();
    for (const char of 'neihou') await cold.keyboard.type(char);
    // Wait for the composer to settle on the whole sentence, so the screenshots and the numbers
    // below describe a finished composition and not a half-arrived worker reply.
    await cold.waitForFunction(() => document.getElementById('composed').textContent.startsWith('組字預覽：你好'),
      null, { timeout: 5000, polling: 5 });
    const burstMs = Date.now() - burstStart;
    report.realKeyBurst = { keys: 6, totalMs: burstMs, perKeyMs: Number((burstMs / 6).toFixed(1)) };
    report.keystrokeRequests = requests.length - requestsAtReady;
    report.requestCounts = {
      atReady: requestsAtReady,
      smartDataFiles: requests.filter(url => /smartcantonese\.(lex|wasm)/.test(url)).length,
    };

    report.render = await cold.evaluate(() => ({
      composed: document.getElementById('composed').textContent,
      composedVisible: !document.getElementById('composed').hidden,
      candidates: document.getElementById('candidates').childElementCount,
      loading: document.getElementById('loading').textContent,
      scheme: document.getElementById('scheme').value,
      schemeOptions: [...document.getElementById('scheme').options].map(option => option.value),
      schemeVisible: !document.getElementById('scheme-label').hidden,
    }));
    await cold.screenshot({ path: shot('desktop-composing') });
    report.screenshots.push(`${browserName}-desktop-composing.png`);

    report.focusBeforeCommit = await cold.evaluate(() => document.activeElement.id || document.activeElement.tagName);
    await cold.focus('#editor');
    await cold.keyboard.press('Space');
    const committed = await cold.waitForFunction(() => document.getElementById('composed').hidden, null,
      { timeout: 5000, polling: 5 }).then(() => true, () => false);
    report.commit = await cold.evaluate(() => ({
      editor: document.getElementById('editor').value,
      composed: document.getElementById('composed').textContent,
    }));
    report.commit.settled = committed;
    await cold.screenshot({ path: shot('desktop-committed') });
    report.screenshots.push(`${browserName}-desktop-committed.png`);

    // Ctrl+\ must still cycle the modes, and nothing on the page may touch on-device storage.
    const modeBefore = await cold.evaluate(() => document.querySelector('[data-mode][aria-pressed="true"]').dataset.mode);
    await cold.keyboard.press('Control+\\');
    const cycled = await cold.waitForFunction(before => document.querySelector('[data-mode][aria-pressed="true"]').dataset.mode !== before,
      modeBefore, { timeout: 3000, polling: 10 }).then(() => true, () => false);
    report.ctrlBackslash = {
      before: modeBefore,
      after: await cold.evaluate(() => document.querySelector('[data-mode][aria-pressed="true"]').dataset.mode),
      cycled,
    };
    report.storageTouched = await cold.evaluate(() => window.__storageTouched);

    // --- Warm load: the same context, so the module and lexicon are revalidated (304, no body). --
    const warm = await coldContext.newPage();
    await warm.addInitScript(PAGE_HOOK);
    await warm.goto(origin, { waitUntil: 'domcontentloaded' });
    await warm.waitForFunction(() => window.__smart && window.__smart.ready, null, { timeout: 120000, polling: 10 });
    report.warm = {
      workerReadyAtMs: Math.round(await warm.evaluate(() => window.__smart.readyAt)),
      lexiconLoadMs: (await warm.evaluate(() => window.__smart.ready)).timings.loadMs,
    };
    await warm.close();
    await coldContext.close();

    // --- Non-blocking start-up: hold the lexicon, type in a table mode meanwhile. ---------------
    const slowContext = await browser.newContext({ viewport: { width: 1280, height: 900 } });
    const slow = await slowContext.newPage();
    await slow.addInitScript(PAGE_HOOK);
    lexiconDelay = lexiconDelayMs;
    const slowStart = Date.now();
    await slow.goto(origin, { waitUntil: 'domcontentloaded' });
    await slow.click('[data-mode="newyale"]');
    await slow.focus('#editor');
    await slow.keyboard.type('nei');
    // Wait for the table composition to settle on all three letters, not on the first candidate.
    const usableDuringLoad = await slow.waitForFunction(() => document.getElementById('code').value === 'nei',
      null, { timeout: 10000, polling: 5 }).then(() => true, () => false);
    const firstKeystrokeMs = Date.now() - slowStart;
    report.nonBlocking = {
      lexiconDelayMs,
      usableDuringLoad,
      firstUsableKeystrokeMs: firstKeystrokeMs,
      ...await slow.evaluate(() => ({
        mode: document.querySelector('[data-mode][aria-pressed="true"]').dataset.mode,
        code: document.getElementById('code').value,
        candidates: document.getElementById('candidates').childElementCount,
        smartReady: Boolean(window.__smart.ready),
      })),
    };
    await slow.waitForFunction(() => window.__smart.ready, null, { timeout: 120000, polling: 10 });
    report.nonBlocking.smartFetchesFinishedMs = Date.now() - slowStart;
    await slow.click('[data-mode="smart"]');
    await slow.waitForFunction(() => document.getElementById('loading').textContent === '', null,
      { timeout: 10000, polling: 20 });
    await slow.selectOption('#scheme', 'jyutping');
    report.nonBlocking.smartUsableMs = Date.now() - slowStart;
    report.nonBlocking.schemeAfterSwitch = await slow.inputValue('#scheme');
    await slow.close();
    await slowContext.close();
    lexiconDelay = 0;

    // --- Phone layout. -------------------------------------------------------------------------
    const phoneContext = await browser.newContext({
      viewport: { width: 390, height: 844 },
      deviceScaleFactor: 3,
      isMobile: true,
      hasTouch: true,
    });
    const phone = await phoneContext.newPage();
    await phone.addInitScript(PAGE_HOOK);
    await phone.goto(origin, { waitUntil: 'domcontentloaded' });
    await phone.waitForFunction(() => window.__smart && window.__smart.ready, null, { timeout: 120000, polling: 10 });
    await typeBurst(phone, [...'neihou']);
    await phone.screenshot({ path: shot('phone-composing') });
    report.screenshots.push(`${browserName}-phone-composing.png`);
    report.phone = await phone.evaluate(() => {
      const bar = document.getElementById('candidates').getBoundingClientRect();
      const composed = document.getElementById('composed').getBoundingClientRect();
      return {
        viewport: { width: innerWidth, height: innerHeight },
        candidates: document.getElementById('candidates').childElementCount,
        candidatesOnScreen: bar.height > 0 && bar.top >= 0 && bar.bottom <= innerHeight + 1,
        composedOnScreen: composed.height > 0 && composed.top >= 0 && composed.bottom <= innerHeight + 1,
        composed: document.getElementById('composed').textContent,
        horizontalOverflow: document.documentElement.scrollWidth > innerWidth + 1,
      };
    });
    report.phone.storageTouched = await phone.evaluate(() => window.__storageTouched);
    await phoneContext.close();
  } finally {
    await browser.close();
    server.close();
  }

  // What the local server actually handed over: this is the byte count the browser saw.
  report.served = [...new Map(served.filter(entry => entry.status === 200)
    .map(entry => [entry.url, { url: entry.url, bytes: entry.bytes, type: entry.type, encoding: entry.encoding }]))
    .values()].sort((a, b) => b.bytes - a.bytes);
  report.servedTotalBytes = report.served.reduce((total, entry) => total + entry.bytes, 0);
  // Every request for the two data files, in order: 200 means a body crossed the wire, 304 means the
  // browser reused the body it already had. This is what the second load actually cost.
  report.dataRequests = served.filter(entry => /smartcantonese\.(lex|wasm)$/.test(entry.url))
    .map(entry => `${entry.url} ${entry.status}`);
  await writeFile(join(outDir, 'bench.json'), `${JSON.stringify(report, null, 2)}\n`);
  console.log(JSON.stringify(report, null, 2));
}

await main();
