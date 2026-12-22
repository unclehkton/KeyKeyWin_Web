import { parseCin } from './cin.js';

export async function loadCinFile(file) {
  if (file.size > 25 * 1024 * 1024)
    throw new Error('檔案超過 25 MiB 上限；未讀取檔案。');
  return parseCin(decodeCin(await file.arrayBuffer()));
}

export function decodeCin(bytes) {
  const data = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let encoding = 'utf-8';
  if (data[0] === 0xff && data[1] === 0xfe) encoding = 'utf-16le';
  else if (data[0] === 0xfe && data[1] === 0xff) encoding = 'utf-16be';
  else if (data.length > 4 && data[1] === 0 && data[3] === 0) encoding = 'utf-16le';
  else if (data.length > 4 && data[0] === 0 && data[2] === 0) encoding = 'utf-16be';
  try {
    const text = new TextDecoder(encoding, { fatal: true }).decode(data);
    if (text.includes('\0')) throw new Error('NUL');
    return text;
  } catch {
    if (encoding === 'utf-8') {
      try {
        const text = new TextDecoder('big5', { fatal: true }).decode(data);
        if (!text.includes('\0') && /%chardef\s+begin/i.test(text)) return text;
      } catch { /* Invalid Big5 too. */ }
    }
    throw new Error('檔案編碼無法解讀；請轉成 UTF-8、UTF-16 或 Big5。');
  }
}
