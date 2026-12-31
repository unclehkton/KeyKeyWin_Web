export function lowerBound(keys, value) {
  let lo = 0;
  let hi = keys.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (keys[mid] < value) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export function createIndex(keys) {
  return { keys, sorted: Object.keys(keys).sort() };
}

// Candidate paging keys shared by the table and SmartCantonese modes. ArrowUp/ArrowDown only page
// while a composition exists; callers leave the default caret movement alone otherwise.
export function pageDirectionForKey(key) {
  if (key === ',' || key === 'PageUp' || key === 'ArrowUp') return -1;
  if (key === '.' || key === '/' || key === 'PageDown' || key === 'ArrowDown') return 1;
  return 0;
}

// A live table composition may only grow by a letter that some entry still continues. Without
// this, one typo leaves a dead code that swallows every later keystroke and hides the candidates
// for the part the user typed correctly. Mirrors upstream v1.1.1's dead-key guard for
// `ComposeWhileTyping` `.cin` tables; the app caller separately allows an English spelling while
// the opt-in 英譯 layer is on.
export function hasPrefix(index, prefix) {
  if (!index || !prefix) return false;
  const at = lowerBound(index.sorted, prefix);
  const key = index.sorted[at];
  return key !== undefined && key.startsWith(prefix);
}

export function queryCandidates(index, prefix, counts = Object.create(null)) {
  if (!prefix) return [];
  const results = [];
  const rank = (key, candidates) => {
    const frequency = Object.hasOwn(counts, key) && counts[key] && typeof counts[key] === 'object'
      ? counts[key] : Object.create(null);
    const score = value => {
      const count = Object.hasOwn(frequency, value) ? frequency[value] : 0;
      return Number.isSafeInteger(count) && count >= 0 ? count : 0;
    };
    return candidates.map((value, position) => ({ value, position }))
      .sort((a, b) => score(b.value) - score(a.value) || a.position - b.position)
      .map(item => ({ key, value: item.value }));
  };
  // Append item by item: a spread (push(...ranked)) throws RangeError on a huge candidate
  // list, which a large imported table can produce.
  const emit = (key, candidates) => {
    const ranked = rank(key, typeof candidates === 'string' ? Array.from(candidates) : candidates);
    for (let i = 0; i < ranked.length; i++) results.push(ranked[i]);
  };
  const exact = Object.hasOwn(index.keys, prefix) ? index.keys[prefix] : null;
  if (exact) emit(prefix, exact);
  for (let i = lowerBound(index.sorted, prefix); i < index.sorted.length; i++) {
    const key = index.sorted[i];
    if (!key.startsWith(prefix)) break;
    if (key !== prefix) emit(key, index.keys[key]);
  }
  return results;
}

export function step(state, event, lookup) {
  const { composition, page } = state;
  const next = (value, newPage = 0) => ({ state: { composition: value, page: newPage }, handled: true });
  if (event.type === 'letter') return next(composition + event.value);
  if (event.type === 'escape' && composition) return next('');
  if (event.type === 'backspace' && composition) return next(composition.slice(0, -1));
  if (!composition) return { state, handled: false };
  const candidates = lookup(composition);
  if (event.type === 'page') {
    const last = Math.max(0, Math.ceil(candidates.length / 10) - 1);
    return next(composition, Math.max(0, Math.min(last, page + event.direction)));
  }
  if (event.type === 'digit') {
    const offset = event.value === '0' ? 9 : Number(event.value) - 1;
    const candidate = candidates[page * 10 + offset];
    return candidate === undefined ? { state, handled: true } : { ...next(''), action: { type: 'insert', ...candidate } };
  }
  if (event.type === 'space' || event.type === 'enter') {
    const candidate = candidates[page * 10];
    // An unknown code stays editable; otherwise Space would silently erase it.
    return candidate === undefined ? { state, handled: true } : { ...next(''), action: { type: 'insert', ...candidate } };
  }
  return { state, handled: false };
}
