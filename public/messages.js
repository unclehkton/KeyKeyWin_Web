// Strings for the candidate area's empty state, kept pure so the visible text and the
// screen-reader announcement cannot drift apart. A failed table load in particular must
// read the same in both places.
export function emptyMessages({ composition, hasIndex, failed }) {
  if (!composition) return { visual: '打字母後會顯示候選字', announcement: '打字母後會顯示候選字。' };
  if (hasIndex) return { visual: '冇候選字', announcement: '冇候選字，可用 Backspace 修改。' };
  if (failed) {
    const message = '碼表載入失敗，請重新揀輸入法或喺上面直接打字';
    return { visual: message, announcement: message };
  }
  return { visual: '等待碼表載入…', announcement: '等待碼表載入…' };
}

// A failure reason followed by the page's advice. The reason can already end in a full stop (the
// client's timeout does), so the separator is added only when the reason has none of its own.
// An empty reason still explains itself instead of leaving a colon hanging.
const SENTENCE_END = /[。！？!?…]$/;
export function smartFailureStatus(reason) {
  const text = String(reason ?? '').trim() || '未知錯誤';
  const stop = SENTENCE_END.test(text) ? '' : '。';
  return `智慧粵語／混載入失敗：${text}${stop}可㩒「重試」再試，或改用新耶魯／鬆馳耶魯。`;
}

// The same three states for the SmartCantonese mode, where the engine loads in the background and
// the user can keep typing (or switch mode) meanwhile.
export function smartMessages({ composition, ready, failed, blended = false }) {
  const name = blended ? '混' : '智慧粵語';
  if (!ready) {
    return failed
      ? { visual: `${name}載入失敗，可㩒「重試」或者切去新耶魯或鬆馳耶魯`, announcement: `${name}載入失敗，可以㩒「重試」，或者切去新耶魯或鬆馳耶魯。` }
      : { visual: `${name}載入中…（可切去新耶魯或鬆馳耶魯即打）`, announcement: `${name}載入中，可以切去新耶魯或鬆馳耶魯即打。` };
  }
  if (!composition) return { visual: '打字母後會顯示候選字', announcement: '打字母後會顯示候選字。' };
  return { visual: '冇候選字', announcement: '冇候選字，可用 Backspace 修改。' };
}

