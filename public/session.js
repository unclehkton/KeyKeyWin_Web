// Session-only minor learning: how many times a candidate was chosen in this page view
// shapes the order of that key's candidates. The counts live in memory, so a reload or a
// closed tab forgets them and a shared computer keeps no trace. Nothing here touches any
// on-device storage.
//
// Only the built-in tables take part: custom imports ("custom-N") are ignored, so an
// imported table never learns and never reads a learned order.
export function createSessionLearning() {
  const counts = Object.create(null);
  const isCustom = id => id.startsWith('custom-');
  return {
    // The counts for one table, always a null-prototype object so a candidate literally
    // named "constructor" or "__proto__" cannot reach Object.prototype.
    counts(id) {
      return !isCustom(id) && Object.hasOwn(counts, id) ? counts[id] : Object.create(null);
    },
    record(id, key, candidate) {
      if (isCustom(id)) return;
      const byKey = (counts[id] ??= Object.create(null));
      const byCandidate = (byKey[key] ??= Object.create(null));
      byCandidate[candidate] = Math.min(Number.MAX_SAFE_INTEGER, (byCandidate[candidate] ?? 0) + 1);
    },
    // A page that leaves must not carry its selection history into a restored page.
    clear() {
      for (const id of Object.keys(counts)) delete counts[id];
    },
  };
}
