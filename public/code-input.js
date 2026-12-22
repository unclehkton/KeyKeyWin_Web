// Rules for the "目前輸入碼" (code) field, kept pure so they are testable without a DOM.
//
// state:     { composition: string }
// value:     the field's current raw value
// composing: an IME composition is in progress inside the field
//
// Returned kinds:
//   compose    - mirror a valid letter code into state (candidates update) but leave the field text alone
//   update     - a plain typing change; adopt it and reset the page
//   idempotent - the value already equals the code: do nothing (no re-render, no page reset)
//   space      - the value is the code plus a trailing space: take the current page's first candidate
//   defer      - a code change or trailing space while a candidate tap is in flight: yield to the tap
//   reset      - the value is not a letter code: restore the field to the current code
//   ignore     - nothing to do
//
// Candidate taps and IME commits can race: tapping a candidate (or a pager button) blurs the
// code field, the IME commits "code + space" or a new code, and the input handler would take
// the first candidate (or rebuild the button list) before the tap's click lands. Mark the
// intent on pointerdown (see createTapGuard) so the trailing space and the code change yield
// to the tap.
//
// The guard watches one primary contact at a time: a right click or a second finger must
// not shadow the intent, and only the pointer that pressed may release it. After pointerup
// the intent is held for a bounded window (default 300ms), not one tick, because a mobile
// IME can lag its trailing-space commit tens of milliseconds behind pointerup; the click
// still lands inside that window. A fresh press cancels the pending release. When the tap is
// abandoned (pointercancel, the window losing focus, or a pointerup no click follows within
// the window), options.onAbandon runs so the caller can drop the deferred trailing space and
// apply the newest code instead of leaving the field out of step with the composition.
export function createTapGuard(options = {}) {
  const onAbandon = typeof options.onAbandon === 'function' ? options.onAbandon : () => {};
  const holdMs = typeof options.holdMs === 'number' ? options.holdMs : 300;
  let pointerId = null; // The primary contact that began the gesture, or null when idle.
  let releaseTimer = null;
  const cancelTimer = () => {
    if (releaseTimer !== null) {
      clearTimeout(releaseTimer);
      releaseTimer = null;
    }
  };
  // The tap never became a click: forget the intent and let the caller repair what it deferred.
  const abandon = () => {
    cancelTimer();
    pointerId = null;
    onAbandon();
  };
  return {
    // Only a primary left contact begins a gesture; a right click or a secondary finger is
    // ignored, so it cannot take over the intent another pointer already holds.
    press(event) {
      if (!event || event.isPrimary !== true || event.button !== 0) return;
      cancelTimer(); // A fresh press replaces the pending release of an earlier contact.
      pointerId = event.pointerId ?? null;
    },
    // The click completed (or the caller is done): the intent is spent. An optional pointer
    // id limits the release to the contact that began the gesture.
    release(id) {
      if (id !== undefined && id !== pointerId) return;
      cancelTimer();
      pointerId = null;
    },
    // A pointer went up. The completing click fires just after pointerup, but a mobile IME can
    // lag its trailing-space commit behind pointerup, so hold the intent for a bounded window
    // (holdMs) instead of a single tick. A click inside the window releases it; a fresh press
    // cancels the timer and keeps the intent; otherwise the tap was abandoned and onAbandon runs.
    releaseAfterTap(id) {
      if (pointerId === null || (id !== undefined && id !== pointerId)) return;
      cancelTimer();
      const held = pointerId;
      releaseTimer = setTimeout(() => {
        releaseTimer = null;
        if (pointerId !== held) return; // A newer press replaced the timer this one armed.
        abandon();
      }, holdMs);
    },
    // The pointer was cancelled: abandon right away, but only for the tracked contact.
    cancel(id) {
      if (id !== undefined && id !== pointerId) return;
      abandon();
    },
    // The window lost focus: whatever was in flight is gone.
    reset() { abandon(); },
    get pending() { return pointerId !== null; },
  };
}

// The field text to use when a tap that deferred an input is settled: a deferred trailing space
// is dropped (restored to the code) so it cannot later read as a real Space commit, while any
// other deferred code is kept as the newest code. The comparison is case-folded because an IME
// can commit the code with different letter case ('A ' for 'a'). The caller then re-runs
// interpretCodeInput with no tap pending to adopt the result.
export function settleDeferredInput(state, value) {
  const composition = state.composition.toLowerCase();
  return value.toLowerCase() === `${composition} ` ? state.composition : value;
}

// The code field's IME bookkeeping, kept pure so the "consume, then a late commit" order is
// testable without a DOM.
//
// status: { composing, stale }
//   composing - the IME owns the field between compositionstart and compositionend.
//   stale     - a latch. choose(), switchMode() and clear() can consume the field while an IME
//               composition is still open. The events that composition still owes must not revive
//               the code that was already spent, so while the latch is set the field holds the
//               current code and those events are swallowed. The IME can order the events either
//               way, and Chromium fires compositionend BEFORE the input that carries the commit,
//               so the latch outlives compositionend: the late input the field swallowed spends
//               it (compositionSettle), and the caller's short grace timer spends it when that
//               input never comes. A fresh compositionstart drops it first, so a new composition
//               is never mistaken for the stale one.
export const IDLE_COMPOSITION = Object.freeze({ composing: false, stale: false });

export function compositionStart() {
  return { composing: true, stale: false };
}

// The caller has taken the field's code (a candidate tap, a mode switch, a clear): latch the open
// composition so its late events are swallowed. Consuming while already latched keeps it armed.
export function compositionConsume(status) {
  return { composing: false, stale: status.composing || status.stale };
}

// The IME ended the composition. An armed latch survives this event, because the input the IME
// still owes for the consumed composition can arrive after compositionend; spending the latch
// here is what let that input revive the spent code. With no latch armed this is a plain end.
export function compositionEnd(status = IDLE_COMPOSITION) {
  return { composing: false, stale: status.stale };
}

// The late input of a consumed composition arrived and was swallowed, or the caller's grace timer
// elapsed with no input: the latch is spent, so the next composition and the next keystroke both
// start clean.
export function compositionSettle() {
  return { composing: false, stale: false };
}

export function interpretCodeInput(state, value, composing = false, pendingCandidateTap = false) {
  const text = value.toLowerCase();
  if (composing) {
    // The IME owns the field text while composing. Mirror a valid letter code so the
    // candidate list follows the composition, but never rewrite the field. A composition
    // update under a pending tap is held so the pressed button is not rebuilt away.
    if (!/^[a-z]*$/.test(text) || text === state.composition) return { kind: 'ignore' };
    return pendingCandidateTap ? { kind: 'defer' } : { kind: 'compose', composition: text };
  }
  // Some mobile IMEs commit the word with a trailing space; treat it as "出當頁首字",
  // unless the user has a finger on a candidate and that selection must win.
  if (text === `${state.composition} `) return pendingCandidateTap ? { kind: 'defer' } : { kind: 'space' };
  if (!/^[a-z]*$/.test(text)) return { kind: 'reset' };
  // Idempotent: tapping a candidate blurs the field and re-runs this with an unchanged
  // value. Re-rendering here would replace the button before its click lands.
  if (text === state.composition) return { kind: 'idempotent' };
  // A new code under a pending tap (a -> aa) is deferred too: applying it now would rebuild
  // the list and pull the pressed button out from under the finger.
  return pendingCandidateTap ? { kind: 'defer' } : { kind: 'update', composition: text };
}
