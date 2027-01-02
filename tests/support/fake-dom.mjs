// A minimal DOM for importing public/app.js in Node. It implements only the node and event
// surface the page touches: elements, text nodes, focus, keydown/input/composition events,
// bubbling, candidates, and the few geometry hooks. The timing tests use it to drive the real
// app module through field input, key presses and Worker messages, so their assertions are about
// the code field, the editor text and the commands the Worker received, not the source text.

class FakeNode {
  constructor(ownerDocument) {
    this.ownerDocument = ownerDocument;
    this.parentNode = null;
  }
}

export class FakeText extends FakeNode {
  constructor(text, ownerDocument) {
    super(ownerDocument);
    this.nodeType = 3;
    this._text = String(text);
  }
  get textContent() { return this._text; }
  set textContent(value) { this._text = String(value); }
}

export class FakeElement extends FakeNode {
  constructor(tagName, ownerDocument) {
    super(ownerDocument);
    this.nodeType = 1;
    this.tagName = String(tagName).toUpperCase();
    this.children = [];
    this.attributes = new Map();
    this.dataset = {};
    this.listeners = new Map();
    this.style = { setProperty() {} };
    this.hidden = false;
    this.disabled = false;
    this.selectionStart = 0;
    this.selectionEnd = 0;
    this._value = '';
    this._text = null;
    this.offsetHeight = 0;
  }
  get textContent() {
    if (this._text !== null) return this._text;
    return this.children.map(child => child.textContent).join('');
  }
  set textContent(value) {
    this._text = String(value);
    for (const child of this.children) child.parentNode = null;
    this.children = [];
  }
  get value() { return this._value; }
  set value(value) {
    this._value = String(value);
    if (this.selectionStart > this._value.length) this.selectionStart = this._value.length;
    if (this.selectionEnd > this._value.length) this.selectionEnd = this._value.length;
  }
  get className() { return this.attributes.get('class') ?? ''; }
  set className(value) { this.attributes.set('class', String(value)); }
  setAttribute(name, value) {
    this.attributes.set(name, String(value));
    if (name === 'hidden') this.hidden = true;
  }
  getAttribute(name) { return this.attributes.get(name) ?? null; }
  append(...nodes) {
    this._text = null;
    for (const node of nodes) {
      const child = node instanceof FakeNode ? node : new FakeText(node, this.ownerDocument);
      child.parentNode = this;
      this.children.push(child);
    }
  }
  appendChild(node) {
    this.append(node);
    return node;
  }
  replaceChildren(...nodes) {
    for (const child of this.children) child.parentNode = null;
    this.children = [];
    this._text = null;
    this.append(...nodes);
  }
  addEventListener(type, handler) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(handler);
  }
  removeEventListener(type, handler) {
    const handlers = this.listeners.get(type);
    if (!handlers) return;
    const index = handlers.indexOf(handler);
    if (index >= 0) handlers.splice(index, 1);
  }
  contains(node) {
    for (let current = node; current; current = current.parentNode)
      if (current === this) return true;
    return false;
  }
  querySelectorAll(selector) {
    const found = [];
    const visit = element => {
      for (const child of element.children) {
        if (!(child instanceof FakeElement)) continue;
        if (selector === '[data-mode]' && child.dataset.mode !== undefined) found.push(child);
        visit(child);
      }
    };
    visit(this);
    return found;
  }
  closest(selector) {
    for (let node = this; node; node = node.parentNode) {
      if (node instanceof FakeElement && selector === '[data-mode]' && node.dataset.mode !== undefined)
        return node;
    }
    return null;
  }
  focus() {
    if (this.ownerDocument) this.ownerDocument.activeElement = this;
    fire(this, 'focus');
  }
  blur() {
    if (this.ownerDocument && this.ownerDocument.activeElement === this)
      this.ownerDocument.activeElement = this.ownerDocument.body;
    fire(this, 'blur');
  }
  select() { this.setSelectionRange(0, this.value.length); }
  setSelectionRange(start, end) {
    this.selectionStart = Math.max(0, Math.min(start, this.value.length));
    this.selectionEnd = Math.max(this.selectionStart, Math.min(end, this.value.length));
  }
  setRangeText(text, start, end) {
    const before = this.value.slice(0, start);
    const after = this.value.slice(end);
    this._value = before + text + after;
    this.selectionStart = this.selectionEnd = start + text.length;
  }
  scrollIntoView() {}
  getBoundingClientRect() { return { top: 0, bottom: 0, left: 0, right: 0, width: 0, height: 0 }; }
}

function fire(target, type, init = {}) {
  return dispatch(target, type, init);
}

// Dispatch on `target` and bubble to its ancestors (the document is the root). A capture listener
// is invoked in the same pass; app.js uses capture only for document-level pointer endings, where
// the order relative to the button does not matter for these tests.
export function dispatch(target, type, init = {}) {
  const event = {
    type,
    target,
    currentTarget: target,
    defaultPrevented: false,
    propagationStopped: false,
    preventDefault() { this.defaultPrevented = true; },
    stopPropagation() { this.propagationStopped = true; },
    ...init,
  };
  const path = [];
  for (let node = target; node; node = node.parentNode) {
    path.push(node);
    if (node.ownerDocument === node) break;
  }
  for (const node of path) {
    const handlers = node.listeners?.get(type);
    if (!handlers) continue;
    for (const handler of handlers) {
      event.currentTarget = node;
      handler.call(node, event);
      if (event.propagationStopped) break;
    }
    if (event.propagationStopped) break;
  }
  return event;
}

class FakeDocument extends FakeElement {
  constructor() {
    super('#document', null);
    this.ownerDocument = this;
    this.byId = new Map();
    this.activeElement = null;
    this.documentElement = this.createElement('html');
    this.documentElement.parentNode = this;
    this.body = this.createElement('body');
    this.documentElement.append(this.body);
    this.activeElement = this.body;
  }
  createElement(tagName) {
    return new FakeElement(tagName, this);
  }
  createTextNode(text) {
    return new FakeText(text, this);
  }
  getElementById(id) {
    return this.byId.get(id) ?? null;
  }
}

// One harness per app import. `load()` imports a fresh copy of public/app.js (the query string
// defeats the ESM cache), which is required because the module keeps page state at module scope.
let appGeneration = 0;

export function createHarness() {
  const document = new FakeDocument();
  const element = (id, tag = 'div', parent = document.body) => {
    const node = document.createElement(tag);
    node.id = id;
    parent.append(node);
    document.byId.set(id, node);
    return node;
  };

  const modes = element('modes');
  for (const [mode, label] of [['smart', '智慧粵語'], ['blended', '混'], ['newyale', '新耶魯'], ['relaxhk', '鬆馳耶魯']]) {
    const button = document.createElement('button');
    button.dataset.mode = mode;
    button.textContent = label;
    button.setAttribute('aria-pressed', mode === 'smart' ? 'true' : 'false');
    modes.append(button);
  }
  const schemeLabel = element('scheme-label', 'label');
  schemeLabel.hidden = true;
  const scheme = element('scheme', 'select');
  const abbrevLabel = element('abbrev-label', 'label');
  abbrevLabel.hidden = true;
  const abbrev = element('abbrev', 'input');
  abbrev.checked = true;
  const englishLabel = element('english-label', 'label');
  const english = element('english', 'input');
  english.checked = false;
  const pronunciationLabel = element('pronunciation-label', 'label');
  pronunciationLabel.hidden = true;
  const pronunciation = element('pronunciation', 'input');
  pronunciation.checked = false;
  const loading = element('loading', 'span');
  const smartRetry = element('smart-retry', 'button');
  smartRetry.hidden = true;
  const editor = element('editor', 'textarea');
  const count = element('count', 'span');
  const candidates = element('candidates');
  const reading = element('reading', 'p');
  reading.hidden = true;
  const composed = element('composed', 'p');
  const page = element('page', 'span');
  const previous = element('previous-page', 'button');
  const next = element('next-page', 'button');
  const status = element('candidate-status', 'p');
  const code = element('code', 'input');
  const composition = element('composition');
  const copy = element('copy', 'button');
  const clear = element('clear', 'button');
  const feedback = element('feedback', 'span');
  const importCin = element('import-cin', 'input');
  const importStatus = element('import-status', 'p');

  const windowListeners = new Map();
  const window = {
    addEventListener(type, handler) {
      if (!windowListeners.has(type)) windowListeners.set(type, []);
      windowListeners.get(type).push(handler);
    },
    removeEventListener(type, handler) {
      const handlers = windowListeners.get(type);
      if (!handlers) return;
      const index = handlers.indexOf(handler);
      if (index >= 0) handlers.splice(index, 1);
    },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    confirm: () => true,
    innerHeight: 900,
    visualViewport: undefined,
    scrollBy() {},
  };
  window.dispatchEvent = (type, init = {}) => {
    const event = { type, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, ...init };
    for (const handler of windowListeners.get(type) ?? []) handler(event);
    return event;
  };
  document.defaultView = window;

  class FakeWorker {
    constructor(url) {
      this.url = url;
      this.posted = [];
      this.onmessage = null;
      this.onerror = null;
      this.terminated = false;
      FakeWorker.last = this;
    }
    postMessage(message) { this.posted.push({ ...message }); }
    terminate() { this.terminated = true; }
  }
  FakeWorker.last = null;

  const harness = {
    document,
    window,
    elements: { editor, code, candidates, reading, modes, scheme, schemeLabel, abbrev, abbrevLabel, english, englishLabel, pronunciation, pronunciationLabel, loading, smartRetry, composed, page, previous, next, status, codeComposition: composition, copy, clear, feedback, importCin, importStatus, count },
    worker: null,
    async load() {
      globalThis.document = document;
      globalThis.window = window;
      // Node exposes a read-only global navigator; the page only reads clipboard from the copy
      // button, which these tests do not press, so leave the real one in place.
      globalThis.Worker = FakeWorker;
      const url = new URL('../../public/app.js', import.meta.url);
      url.searchParams.set('case', String(++appGeneration));
      await import(url.href);
      harness.worker = FakeWorker.last;
      if (!harness.worker) throw new Error('app.js did not create a Worker');
      return harness.worker;
    },
    ready() {
      harness.worker.onmessage({ data: { type: 'ready', info: {}, timings: {} } });
      return harness.worker.posted.at(-1);
    },
    // The app can replace a failed client with a fresh one; this reads the newest Worker.
    latestWorker() { return FakeWorker.last; },
    lastPost(type) {
      return harness.worker.posted.filter(message => message.type === type).at(-1) ?? null;
    },
    // Reply to a specific posted operation, keeping its epoch and sequence.
    reply(operation, overrides = {}) {
      harness.worker.onmessage({
        data: {
          type: 'state',
          epoch: operation.epoch,
          seq: operation.seq,
          raw: '',
          text: '',
          preedit: '',
          incomplete: false,
          candidates: [],
          annotations: [],
          mode: 'smart',
          english: false,
          commit: '',
          ...overrides,
        },
      });
    },
    error(message) {
      harness.worker.onmessage({ data: { type: 'error', message } });
    },
    dispatch(target, type, init = {}) {
      return dispatch(target, type, init);
    },
    // Type into the code field as a mobile IME does: set the value, then fire input.
    typeCode(value) {
      code.value = value;
      code.selectionStart = code.selectionEnd = value.length;
      return dispatch(code, 'input');
    },
    // A real key press: the app may preventDefault, and only then does the harness insert the
    // character and fire input, as the browser would for a key it did not handle.
    press(target, key, init = {}) {
      const event = dispatch(target, 'keydown', { key, ...init });
      if (!event.defaultPrevented && key.length === 1) {
        const start = target.selectionStart ?? target.value.length;
        const end = target.selectionEnd ?? start;
        target.setRangeText(key, start, end, 'end');
        dispatch(target, 'input', {});
      }
      return event;
    },
    // Commands the Worker actually received, in order.
    commands() { return harness.worker.posted.slice(); },
    workerRaw() {
      let raw = '';
      for (const command of harness.worker.posted) {
        if (command.type === 'reset' || command.type === 'clear' || command.type === 'forget') raw = '';
        else if (command.type === 'key') raw += String.fromCodePoint(command.cp);
        else if (command.type === 'backspace') raw = raw.slice(0, -1);
      }
      return raw;
    },
    candidateButtons() {
      return candidates.children.filter(child => child instanceof FakeElement && child.tagName === 'BUTTON');
    },
    codeText() { return code.value; },
    editorText() { return editor.value; },
  };
  return harness;
}
