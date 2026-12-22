// Import bounds. They sit above the largest built table (740 candidates for one key,
// 179,651 pairs total) but keep lookup work finite for an arbitrary uploaded file.
export const MAX_CANDIDATES_PER_KEY = 2000;
export const MAX_CANDIDATES_TOTAL = 500000;
// The largest shipped table has 179,724 lines, and its longest line is 108 characters. The
// bounds leave room for a bigger legitimate file while denying an upload that would make the
// parser walk millions of lines or one multi-megabyte line.
export const MAX_CIN_LINES = 400000;
export const MAX_CIN_LINE_LENGTH = 8192;

// Check the bounds on the raw text before `split` builds an array of every line. A newline ends a
// line; the last line counts even when it has no trailing newline.
function checkLineBounds(text, maxLines, maxLineLength) {
  let line = 1;
  let length = 0;
  for (let index = 0; index < text.length; index++) {
    if (text.charCodeAt(index) === 10) {
      line += 1;
      if (line > maxLines)
        throw new Error(`無效 .cin：行數超過上限 ${maxLines}（第 ${line} 行）`);
      length = 0;
      continue;
    }
    length += 1;
    if (length > maxLineLength)
      throw new Error(`無效 .cin：第 ${line} 行長度超過上限 ${maxLineLength}`);
  }
}

// Trim tabs and spaces from the end in one backward pass. A pattern such as `/[\t ]+$/`
// backtracks over every space at every start position, so a long run of spaces inside a
// candidate costs quadratic time and can stall the page on import.
function trimTrailingBlanks(value) {
  let end = value.length;
  while (end > 0) {
    const code = value.charCodeAt(end - 1);
    if (code !== 32 && code !== 9) break;
    end -= 1;
  }
  return end === value.length ? value : value.slice(0, end);
}

// Shared by the browser importer and the pinned-table build.
// Comment syntax: a line whose first non-blank character is '#' is a comment and is
// ignored anywhere, including inside %chardef. Entries always start with an a-z key,
// so '#' at the start of a line is never a valid entry.
export function parseCin(text, options = {}) {
  const maxPerKey = options.maxPerKey ?? MAX_CANDIDATES_PER_KEY;
  const maxTotal = options.maxTotal ?? MAX_CANDIDATES_TOTAL;
  const maxLines = options.maxLines ?? MAX_CIN_LINES;
  const maxLineLength = options.maxLineLength ?? MAX_CIN_LINE_LENGTH;
  // A UTF-8 BOM is the only prefix the parser strips; doing it by hand keeps the line numbers
  // below aligned with the raw text.
  const body = text.charCodeAt(0) === 0xFEFF ? text.slice(1) : text;
  checkLineBounds(body, maxLines, maxLineLength);
  const keys = Object.create(null);
  let inside = false;
  let inKeyNames = false;
  let found = false;
  let ended = false;
  let total = 0;
  for (const [index, line] of body.split(/\r?\n/).entries()) {
    const source = line.trimStart();
    if (/^%keyname\s+begin\s*$/i.test(source)) {
      inKeyNames = true;
      continue;
    }
    if (/^%keyname\s+end\s*$/i.test(source)) {
      inKeyNames = false;
      continue;
    }
    if (inKeyNames) continue;
    if (/^%chardef\s+begin\s*$/i.test(source)) {
      if (inside || found) throw new Error(`無效 .cin：重複 chardef（第 ${index + 1} 行）`);
      inside = true;
      found = true;
      continue;
    }
    if (/^%chardef\s+end\s*$/i.test(source)) {
      if (!inside) throw new Error(`無效 .cin：chardef end 冇 begin（第 ${index + 1} 行）`);
      inside = false;
      ended = true;
      continue;
    }
    if (!inside || !source.trim()) continue;
    if (source.startsWith('#')) continue; // Full-line comment.
    // U+3000 is a real candidate in OpenVanilla, not whitespace to trim away.
    const match = /^(\S+)[\t ]+([^\r\n]+)$/.exec(source);
    if (!match) throw new Error(`無效 .cin：第 ${index + 1} 行缺少 key 或候選字`);
    const [, rawKey, candidate] = match;
    const key = rawKey.toLowerCase();
    if (!/^[a-z]+$/.test(key))
      throw new Error(`無效 .cin：第 ${index + 1} 行 key ${JSON.stringify(rawKey)} 只可以用英文字母 a–z`);
    const value = trimTrailingBlanks(candidate);
    if (!value) throw new Error(`無效 .cin：第 ${index + 1} 行缺少候選字`);
    const list = (keys[key] ??= []);
    if (list.length >= maxPerKey)
      throw new Error(`無效 .cin：key ${JSON.stringify(key)} 嘅候選字超過每鍵上限 ${maxPerKey}（第 ${index + 1} 行）`);
    list.push(value);
    if (++total > maxTotal)
      throw new Error(`無效 .cin：候選對照總數超過上限 ${maxTotal}（第 ${index + 1} 行）`);
  }
  if (!found || !ended) throw new Error('無效 .cin：缺少 %chardef begin/end');
  if (!Object.keys(keys).length) throw new Error('無效 .cin：冇候選字');
  return keys;
}
