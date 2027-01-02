import test from 'node:test';
import assert from 'node:assert/strict';
import { readdir, readFile, stat } from 'node:fs/promises';

const publicFile = name => new URL(`../public/${name}`, import.meta.url);

test('site publishes usable attribution, 404, CSP and local favicon', async () => {
  const index = await readFile(publicFile('index.html'), 'utf8');
  const attribution = await readFile(publicFile('attribution.html'), 'utf8');
  const missing = await readFile(publicFile('404.html'), 'utf8');
  const headers = await readFile(publicFile('_headers'), 'utf8');
  assert.match(index, /href="\.\/attribution\.html"/);
  assert.match(attribution, /href="\.\/style\.css"/);
  assert.match(attribution, /020a0bf86e7e1f770b4e64e5db16fd90fd9b660cd27fa8a6ec09bb53c3a2b151/);
  assert.match(attribution, /38fa2386252ac5c8f7501f6ac015c7fa41f93baff7d115ba54f2935025bfc17b/);
  assert.match(attribution, /Copyright \(c\) 2026 Keith Li and KeyKeyWin Contributors/);
  assert.match(attribution, /NewYale 編製聲明/);
  // Each corpus the published lexicon and Cangjie tables carry is named with its repository,
  // pinned commit, file, licence and licence link, as the upstream THIRD_PARTY_NOTICES.md gives them.
  const CC_BY = 'href="https://creativecommons.org/licenses/by/4.0/"';
  const CC0 = 'href="https://creativecommons.org/publicdomain/zero/1.0/"';
  const MIT_LINK = 'href="https://opensource.org/license/mit"';
  for (const [repository, commit, files, licence] of [
    ['https://github.com/openvanilla/OpenVanilla', '4a5ccb74df46db6872353456acd6dae8de73651b', ['DataTables/cj.cin', 'DataTables/cj-ext.cin'], MIT_LINK],
    ['https://github.com/Jackchows/Cangjie5', 'c9b64e77951cba48bdfa5de8eaedd1a908666b9b', ['Cangjie5_HK.txt'], MIT_LINK],
    ['https://github.com/rime/rime-cantonese', '259f0e48bba840c3a2e0d117539e96937f3d89bc', ['jyut6ping3.chars.dict.yaml', 'jyut6ping3.words.dict.yaml'], CC_BY],
    ['https://github.com/yuetyam/jyutping', 'd9bcc17fa49ae3398b68cae81e2188d568f7c614', ['jyutping.txt'], CC0],
    ['https://github.com/fcbond/hkcancor', '39aeadf920e0b5ca93d0ad7792c59e740e7bdd65', ['data/hkcancor-utf8.zip'], CC_BY],
    ['https://github.com/raptorkwok/cantonese-traditional-chinese-parallel-corpus', '3d729c01e53f6056cb1c6c527953837e9a106147', ['src/pycantonese/data/ctcpc/sents.json'], CC0],
    ['https://github.com/CanCLID/expressions', '16a80e6c14b9f00c767dff4910b04579f8ee136c', ['constructions/list3.txt', 'constructions/list4.txt', 'constructions/negation.txt'], CC0],
    // The English table (@E:) adds OpenCC (HKVariants for Unihan; STCharacters, STPhrases and
    // HKPhrases for Wordnet) and Unihan. The Unihan "commit" is the Unihan.zip archive SHA-256
    // digest, which the page shows as <code> like a commit.
    ['https://github.com/BYVoid/OpenCC', '4a864b33bb70ebd3254a05e332e8a8c64d3895b5', ['data/dictionary/HKVariants.txt', 'data/dictionary/STCharacters.txt', 'data/dictionary/STPhrases.txt', 'data/dictionary/HKPhrases.txt'], 'href="https://www.apache.org/licenses/LICENSE-2.0"'],
    ['https://www.unicode.org/Public/16.0.0/ucd/Unihan.zip', 'b8f000df69de7828d21326a2ffea462b04bc7560022989f7cc704f10521ef3e0', ['Unihan_Readings.txt'], 'href="https://www.unicode.org/license.txt"'],
    // v1.2.0 adds two more English-table sources: the CLDR annotations and Open Multilingual Wordnet.
    ['https://github.com/unicode-org/cldr', '1b98531561a28455c66522b7fdff24718433472a', ['common/annotations/en.xml', 'common/annotations/yue.xml', 'common/annotations/zh_Hant_HK.xml'], 'href="https://www.unicode.org/license.txt"'],
    ['https://github.com/omwn/omw-data', '406bf83b3c507a3d1f26e88252d5d66893fd36bf', ['wns/eng/wn-data-eng.tab', 'wns/cwn/wn-data-qcn.tab', 'wns/cow/wn-data-cmn.tab'], 'href="https://wordnet.princeton.edu/license-and-commercial-use"'],
  ]) {
    // Every value must sit in the same list item or paragraph as its repository link. The Rime
    // repository is linked twice (NewYale and the lexicon list), so every link is tried.
    const link = `href="${repository}"`;
    const entries = [];
    for (let start = attribution.indexOf(link); start >= 0; start = attribution.indexOf(link, start + link.length))
      entries.push(attribution.slice(start, start + attribution.slice(start).search(/<\/(li|p)>/)));
    const entry = entries.find(text => files.every(file => text.includes(`<code>${file}</code>`)));
    assert.ok(entry, `attribution does not link ${repository} with its commit`);
    assert.ok(entry.includes(`<code>${commit}</code>`), `attribution does not pin the ${repository} commit`);
    // Every source names its licence with a link in its own entry.
    assert.ok(entry.includes(licence), `attribution does not link the ${repository} licence`);
  }
  for (const [credit, anchor] of [
    ['Kang Kwong Luke、Wong May Lai-yin、Francis Bond 同 HKCanCor contributors；不表示他們認可本專案', 'href="https://github.com/fcbond/hkcancor"'],
    ['Workgroup (CanCLID) 同 Rime Cantonese contributors；不表示他們認可本專案', '<code>259f0e48bba840c3a2e0d117539e96937f3d89bc</code>：'],
  ]) {
    const start = attribution.lastIndexOf(anchor);
    assert.ok(start >= 0 && attribution.slice(start, start + 600).includes(credit), `attribution is missing the credit for ${anchor.slice(0, 40)}`);
  }
  // Both MIT notices are reproduced verbatim, each with its own copyright line.
  const MIT = holder => [
    '<pre>MIT License', '', `Copyright (c) ${holder}`, '',
    'Permission is hereby granted, free of charge, to any person obtaining a copy',
    'of this software and associated documentation files (the "Software"), to deal',
    'in the Software without restriction, including without limitation the rights',
    'to use, copy, modify, merge, publish, distribute, sublicense, and/or sell',
    'copies of the Software, and to permit persons to whom the Software is',
    'furnished to do so, subject to the following conditions:', '',
    'The above copyright notice and this permission notice shall be included in all',
    'copies or substantial portions of the Software.', '',
    'THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR',
    'IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,',
    'FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE',
    'AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER',
    'LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,',
    'OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE',
    'SOFTWARE.</pre>',
  ].join('\n');
  const notices = attribution.split('<pre>').slice(1).map(block => `<pre>${block.slice(0, block.indexOf('</pre>') + 6)}`)
    .filter(block => block.startsWith('<pre>MIT License\n'));
  assert.deepEqual(notices, [
    MIT('2004-2026 The OpenVanilla Project'),
    MIT('2025 朱邦復（發明）/倉頡之友·馬來西亞（修訂）/倉頡五代補完計劃（修訂）'),
  ]);
  // The Apache-2.0 and Unicode v3 notices for the English table are reproduced verbatim.
  const preBlocks = marker => attribution.split('<pre>').slice(1)
    .map(block => `<pre>${block.slice(0, block.indexOf('</pre>') + 6)}`)
    .filter(block => block.startsWith(marker));
  const APACHE = [
    "<pre>Apache License",
    "Version 2.0, January 2004",
    "http://www.apache.org/licenses/",
    "",
    "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
    "",
    "1. Definitions.",
    "",
    "\"License\" shall mean the terms and conditions for use, reproduction, and distribution as defined by Sections 1 through 9 of this document.",
    "",
    "\"Licensor\" shall mean the copyright owner or entity authorized by the copyright owner that is granting the License.",
    "",
    "\"Legal Entity\" shall mean the union of the acting entity and all other entities that control, are controlled by, or are under common control with that entity. For the purposes of this definition, \"control\" means (i) the power, direct or indirect, to cause the direction or management of such entity, whether by contract or otherwise, or (ii) ownership of fifty percent (50%) or more of the outstanding shares, or (iii) beneficial ownership of such entity.",
    "",
    "\"You\" (or \"Your\") shall mean an individual or Legal Entity exercising permissions granted by this License.",
    "",
    "\"Source\" form shall mean the preferred form for making modifications, including but not limited to software source code, documentation source, and configuration files.",
    "",
    "\"Object\" form shall mean any form resulting from mechanical transformation or translation of a Source form, including but not limited to compiled object code, generated documentation, and conversions to other media types.",
    "",
    "\"Work\" shall mean the work of authorship, whether in Source or Object form, made available under the License, as indicated by a copyright notice that is included in or attached to the work (an example is provided in the Appendix below).",
    "",
    "\"Derivative Works\" shall mean any work, whether in Source or Object form, that is based on (or derived from) the Work and for which the editorial revisions, annotations, elaborations, or other modifications represent, as a whole, an original work of authorship. For the purposes of this License, Derivative Works shall not include works that remain separable from, or merely link (or bind by name) to the interfaces of, the Work and Derivative Works thereof.",
    "",
    "\"Contribution\" shall mean any work of authorship, including the original version of the Work and any modifications or additions to that Work or Derivative Works thereof, that is intentionally submitted to Licensor for inclusion in the Work by the copyright owner or by an individual or Legal Entity authorized to submit on behalf of the copyright owner. For the purposes of this definition, \"submitted\" means any form of electronic, verbal, or written communication sent to the Licensor or its representatives, including but not limited to communication on electronic mailing lists, source code control systems, and issue tracking systems that are managed by, or on behalf of, the Licensor for the purpose of discussing and improving the Work, but excluding communication that is conspicuously marked or otherwise designated in writing by the copyright owner as \"Not a Contribution.\"",
    "",
    "\"Contributor\" shall mean Licensor and any individual or Legal Entity on behalf of whom a Contribution has been received by Licensor and subsequently incorporated within the Work.",
    "",
    "2. Grant of Copyright License. Subject to the terms and conditions of this License, each Contributor hereby grants to You a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable copyright license to reproduce, prepare Derivative Works of, publicly display, publicly perform, sublicense, and distribute the Work and such Derivative Works in Source or Object form.",
    "",
    "3. Grant of Patent License. Subject to the terms and conditions of this License, each Contributor hereby grants to You a perpetual, worldwide, non-exclusive, no-charge, royalty-free, irrevocable (except as stated in this section) patent license to make, have made, use, offer to sell, sell, import, and otherwise transfer the Work, where such license applies only to those patent claims licensable by such Contributor that are necessarily infringed by their Contribution(s) alone or by combination of their Contribution(s) with the Work to which such Contribution(s) was submitted. If You institute patent litigation against any entity (including a cross-claim or counterclaim in a lawsuit) alleging that the Work or a Contribution incorporated within the Work constitutes direct or contributory patent infringement, then any patent licenses granted to You under this License for that Work shall terminate as of the date such litigation is filed.",
    "",
    "4. Redistribution. You may reproduce and distribute copies of the Work or Derivative Works thereof in any medium, with or without modifications, and in Source or Object form, provided that You meet the following conditions:",
    "",
    "   1. You must give any other recipients of the Work or Derivative Works a copy of this License; and",
    "",
    "   2. You must cause any modified files to carry prominent notices stating that You changed the files; and",
    "",
    "   3. You must retain, in the Source form of any Derivative Works that You distribute, all copyright, patent, trademark, and attribution notices from the Source form of the Work, excluding those notices that do not pertain to any part of the Derivative Works; and",
    "",
    "   4. If the Work includes a \"NOTICE\" text file as part of its distribution, then any Derivative Works that You distribute must include a readable copy of the attribution notices contained within such NOTICE file, excluding those notices that do not pertain to any part of the Derivative Works, in at least one of the following places: within a NOTICE text file distributed as part of the Derivative Works; within the Source form or documentation, if provided along with the Derivative Works; or, within a display generated by the Derivative Works, if and wherever such third-party notices normally appear. The contents of the NOTICE file are for informational purposes only and do not modify the License. You may add Your own attribution notices within Derivative Works that You distribute, alongside or as an addendum to the NOTICE text from the Work, provided that such additional attribution notices cannot be construed as modifying the License.",
    "",
    "You may add Your own copyright statement to Your modifications and may provide additional or different license terms and conditions for use, reproduction, or distribution of Your modifications, or for any such Derivative Works as a whole, provided Your use, reproduction, and distribution of the Work otherwise complies with the conditions stated in this License.",
    "",
    "5. Submission of Contributions. Unless You explicitly state otherwise, any Contribution intentionally submitted for inclusion in the Work by You to the Licensor shall be under the terms and conditions of this License, without any additional terms or conditions. Notwithstanding the above, nothing herein shall supersede or modify the terms of any separate license agreement you may have executed with Licensor regarding such Contributions.",
    "",
    "6. Trademarks. This License does not grant permission to use the trade names, trademarks, service marks, or product names of the Licensor, except as required for reasonable and customary use in describing the origin of the Work and reproducing the content of the NOTICE file.",
    "",
    "7. Disclaimer of Warranty. Unless required by applicable law or agreed to in writing, Licensor provides the Work (and each Contributor provides its Contributions) on an \"AS IS\" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied, including, without limitation, any warranties or conditions of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A PARTICULAR PURPOSE. You are solely responsible for determining the appropriateness of using or redistributing the Work and assume any risks associated with Your exercise of permissions under this License.",
    "",
    "8. Limitation of Liability. In no event and under no legal theory, whether in tort (including negligence), contract, or otherwise, unless required by applicable law (such as deliberate and grossly negligent acts) or agreed to in writing, shall any Contributor be liable to You for damages, including any direct, indirect, special, incidental, or consequential damages of any character arising as a result of this License or out of the use or inability to use the Work (including but not limited to damages for loss of goodwill, work stoppage, computer failure or malfunction, or any and all other commercial damages or losses), even if such Contributor has been advised of the possibility of such damages.",
    "",
    "9. Accepting Warranty or Additional Liability. While redistributing the Work or Derivative Works thereof, You may choose to offer, and charge a fee for, acceptance of support, warranty, indemnity, or other liability obligations and/or rights consistent with this License. However, in accepting such obligations, You may act only on Your own behalf and on Your sole responsibility, not on behalf of any other Contributor, and only if You agree to indemnify, defend, and hold each Contributor harmless for any liability incurred by, or claims asserted against, such Contributor by reason of your accepting any such warranty or additional liability.",
    "",
    "END OF TERMS AND CONDITIONS</pre>",
  ].join('\n');
  const UNICODE = [
    "<pre>UNICODE LICENSE V3",
    "",
    "COPYRIGHT AND PERMISSION NOTICE",
    "",
    "Copyright © 1991-2024 Unicode, Inc.",
    "",
    "NOTICE TO USER: Carefully read the following legal agreement. BY",
    "DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR",
    "SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE",
    "TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT",
    "DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.",
    "",
    "Permission is hereby granted, free of charge, to any person obtaining a",
    "copy of data files and any associated documentation (the \"Data Files\") or",
    "software and any associated documentation (the \"Software\") to deal in the",
    "Data Files or Software without restriction, including without limitation",
    "the rights to use, copy, modify, merge, publish, distribute, and/or sell",
    "copies of the Data Files or Software, and to permit persons to whom the",
    "Data Files or Software are furnished to do so, provided that either (a)",
    "this copyright and permission notice appear with all copies of the Data",
    "Files or Software, or (b) this copyright and permission notice appear in",
    "associated Documentation.",
    "",
    "THE DATA FILES AND SOFTWARE ARE PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY",
    "KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF",
    "MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF",
    "THIRD PARTY RIGHTS.",
    "",
    "IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE",
    "BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,",
    "OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,",
    "WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,",
    "ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA",
    "FILES OR SOFTWARE.",
    "",
    "Except as contained in this notice, the name of a copyright holder shall",
    "not be used in advertising or otherwise to promote the sale, use or other",
    "dealings in these Data Files or Software without prior written",
    "authorization of the copyright holder.</pre>",
  ].join('\n');
  assert.deepEqual(preBlocks('<pre>Apache License\n'), [APACHE]);
  assert.deepEqual(preBlocks('<pre>UNICODE LICENSE V3\n'), [UNICODE]);
  // The counts stay bound to the part of the table they describe, and the parts add up to the
  // whole English table.
  for (const part of ['18,281 個 key／48,727 項', '3,176 項來自上游自家整理嘅 MIT 表', '559 項（log-prob -2.55 同 -2.68）', '43,813 項（log-prob -2.95 至 -3.90）', '1,179 項（log-prob -4.35 至 -5.98）'])
    assert.ok(attribution.includes(part), `attribution is missing the English table part ${part}`);
  assert.equal(3176 + 559 + 43813 + 1179, 48727);
  // The restored abbreviation groups and the v1.2.0 records add up to the shipped lexicon.
  assert.match(attribution, /423,900 個單字項/);
  assert.match(attribution, /20,972 個 <code>@CI:<\/code> 組（27,970 個單字項）/);
  assert.match(attribution, /451,870 個單字項/);
  assert.equal(423900 + 27970, 451870);
  // The WordNet license requires its notice on every copy: the page reproduces all three verbatim.
  const wordnet = preBlocks('<pre>WordNet Release 3.0\n');
  assert.equal(wordnet.length, 1);
  for (const line of ['WordNet 3.0 Copyright 2006 by Princeton University. All rights reserved.',
    'Chinese WordNet Copyright 2007-2010 by the CWN group, Academia Sinica.', 'Chinese Open Wordnet Copyright 2013, 2014 by Francis Bond and Shan Wang.'])
    assert.ok(wordnet[0].includes(line), `the WordNet notice is missing: ${line}`);
  // Each English-table source states the change made to it, in its own paragraph.
  const paragraph = anchor => attribution.slice(attribution.indexOf(anchor), attribution.indexOf(anchor) + 1500);
  assert.match(paragraph('<code>Unihan_Readings.txt</code>'), /過濾字義[^。]*香港標準字形/);
  assert.match(paragraph('<code>kDefinition</code> 欄位'), /唔發佈普通話讀音欄位/);
  assert.match(paragraph('<code>data/dictionary/HKVariants.txt</code>'), /三個手寫覆蓋|三個手寫覆寫/);
  assert.match(paragraph('<code>data/dictionary/HKVariants.txt</code>'), /Carbo Kuo \(BYVoid\) 同 OpenCC contributors/);
  assert.match(paragraph('<code>data/dictionary/HKVariants.txt</code>'), /繁簡轉換表唔隨網站發佈/);
  // The vendored hkscs.rs embeds the WHATWG HKSCS table: the page carries the upstream digest, the
  // table size and the licence link in one paragraph, and NOTICE.md names the source beside the file.
  const hkscs = paragraph('<code>index-big5.txt</code></a>');
  assert.match(hkscs, /08e24270c8e95d998c994c03f907e972480dc01f58743e078654cc466203c8ff/);
  assert.match(hkscs, /4,795/);
  assert.ok(hkscs.includes(CC0), 'the HKSCS paragraph does not link the CC0 licence');
  const notice = await readFile(new URL('../engine/upstream/NOTICE.md', import.meta.url), 'utf8');
  assert.match(notice, /`hkscs\.rs` embeds[^\n]*`index-big5\.txt`[^\n]*`08e24270c8e95d998c994c03f907e972480dc01f58743e078654cc466203c8ff`/);
  // The NewYale entry carries the size of the pinned table.
  assert.match(paragraph('原始 NewYale.cin</a>'), /2,488 個 key[^。]*27,050[^。]*179,651/);
  // Every list item that names a CC BY 4.0 source links the licence text in that item.
  for (const item of attribution.split('<li>').slice(1).map(text => text.slice(0, text.indexOf('</li>')))) {
    if (item.includes('CC BY 4.0')) assert.ok(item.includes(CC_BY), 'an attributed CC BY 4.0 source has no licence link');
  }
  assert.match(attribution, /改動（Changes Made）/);
  // Parts of the upstream lexicon this site does not ship are not presented as sources.
  assert.match(attribution, /網站冇發佈嘅部分/);
  for (const unused of ['TSCharacters', 'TSPhrases', 'TWVariantsRevPhrases', 'kMandarin', 'kTGHZ2013', 'kHanyuPinyin', 'McBopomofo', 'ChiaKey', 'OpenFormosa', 'simplex', 'stroke', 'bpmf', 'punctuations']) {
    const count = (attribution.match(new RegExp(unused, 'g')) ?? []).length;
    assert.equal(count, 0, `attribution names ${unused}, which the site does not ship`);
  }
  // The 404 page is served for any path, so its stylesheet must be absolute.
  assert.match(missing, /href="\/style\.css"/);
  assert.doesNotMatch(missing, /href="\.\/style\.css"/);
  for (const html of [index, attribution, missing]) assert.match(html, /rel="icon" href="data:image\/svg\+xml,/);
  for (const rule of ["default-src 'self'", "script-src 'self'", "connect-src 'self'", "object-src 'none'", "frame-ancestors 'none'", 'X-Content-Type-Options: nosniff', 'Referrer-Policy: no-referrer'])
    assert.ok(headers.includes(rule), `missing header: ${rule}`);
  await assert.rejects(stat(publicFile('data/ATTRIBUTION.md')), { code: 'ENOENT' });
});

test('code input and touch paging have safe defaults', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const app = await readFile(publicFile('app.js'), 'utf8');
  // Both typing fields opt out of autocorrect and autocapitalisation: a browser must not rewrite
  // Cantonese text or replace a romanisation the user typed.
  for (const id of ['editor', 'code'])
    assert.match(html, new RegExp(`id="${id}"[^>]*autocomplete="off"[^>]*autocorrect="off"[^>]*autocapitalize="off"[^>]*spellcheck="false"[^>]*data-1p-ignore[^>]*data-lpignore="true"[^>]*data-form-type="other"`),
      `#${id} disables autofill, autocorrect, autocapitalisation and spellcheck`);
  assert.match(html, /id="previous-page"/);
  assert.match(html, /id="next-page"/);
  // Candidate page and empty results are announced through a polite live region.
  assert.match(html, /id="candidate-status"[^>]*role="status"[^>]*aria-live="polite"/);
  assert.match(app, /ime\.composing/);
  assert.match(app, /code\.value !== state\.composition/);
  assert.match(app, /interpretCodeInput/);
  assert.match(app, /file\.arrayBuffer|loadCinFile\(file\)/);
  // ArrowUp/ArrowDown share the candidate pager through one helper in both modes; a key that
  // returns false from the handler leaves the browser's own caret movement in place.
  assert.match(app, /import \{ createIndex, hasPrefix, pageDirectionForKey, queryCandidates, step \} from '\.\/core\.js'/);
  assert.match(app, /const pagerKey = pageDirectionForKey\(event\.key\) !== 0;/);
  assert.equal((app.match(/const pageDirection = pageDirectionForKey\(event\.key\);/g) ?? []).length, 2);
  assert.match(app, /if \(handleSmartKeys\(event, inCode\)\) event\.preventDefault\(\);/);
  assert.match(app, /if \(command && dispatch\(command\)\) event\.preventDefault\(\);/);
});

test('the tap guard, paging window and hover fallback are wired', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const app = await readFile(publicFile('app.js'), 'utf8');
  const css = await readFile(publicFile('style.css'), 'utf8');

  // A candidate tap records intent on pointerdown, keyed to one primary pointer, and both the
  // trailing-space commit and a code change yield to it.
  assert.match(app, /createTapGuard\(\{ onAbandon: applyDeferredInput \}\)/);
  assert.match(app, /addEventListener\('pointerdown', event => gesture\.press\(event\)\)/);
  assert.match(app, /gesture\.release\(\)/);
  assert.match(app, /gesture\.releaseAfterTap\(event\.pointerId\)/);
  assert.match(app, /gesture\.cancel\(event\.pointerId\)/);
  assert.match(app, /addEventListener\('blur', \(\) => gesture\.reset\(\)\)/);
  assert.match(app, /const pending = !settling && gesture\.pending;/);
  assert.match(app, /interpretCodeInput\(state, code\.value, ime\.composing, pending\)/);
  // A deferred input is remembered and settled when the tap is abandoned.
  assert.match(app, /deferredInput = code\.value/);
  assert.match(app, /const applyDeferredInput = \(\) => \{/);
  assert.match(app, /code\.value = settleDeferredInput\(state, stale\)/);
  assert.match(app, /updateCode\(\); \/\/ Adopt the newest code/);
  assert.match(app, /changed = state\.composition !== before;/);
  assert.match(app, /flushSmartRender\(\);/);
  assert.match(app, /import \{\n  interpretCodeInput, createTapGuard, settleDeferredInput,\n  compositionStart, compositionConsume, compositionEnd, compositionSettle, IDLE_COMPOSITION,\n\} from '\.\/code-input\.js'/);
  assert.equal((app.match(/addEventListener\('pointerdown', event => gesture\.press\(event\)\)/g) ?? []).length, 3,
    'both candidates and both pager buttons record pointerdown intent');
  // A pager click keeps the guard's window open so a late IME commit defers instead of taking the
  // current page; it settles a deferred input first and skips the step when the code has moved on.
  assert.match(app, /const pagerClick = direction => \{/);
  assert.match(app, /if \(applyDeferredInput\(\)\) return;/);
  assert.doesNotMatch(app, /addEventListener\('click', \(\) => \{ gesture\.release\(\);/,
    'the pager click no longer releases the guard at once');
  assert.equal((app.match(/addEventListener\('click', \(\) => pagerClick\(/g) ?? []).length, 2,
    'both pager buttons go through pagerClick');
  // choose/switchMode/clear consume the field while the IME may still be composing, and the late
  // events are swallowed by a latch that outlives compositionend (Chromium fires the commit's
  // input after it), so they cannot revive the code.
  assert.match(app, /function consumeCodeField\(\) \{/);
  assert.match(app, /ime = compositionConsume\(ime\);/);
  const startHandler = app.slice(
    app.indexOf("code.addEventListener('compositionstart'"),
    app.indexOf("code.addEventListener('compositionupdate'"),
  );
  assert.match(startHandler, /if \(pageHidden\) \{[\s\S]*?return;[\s\S]*?\}/,
    'a composition opened after pagehide paints nothing');
  assert.ok(startHandler.indexOf('clearLatchTimer()') < startHandler.indexOf('ime = compositionStart()'),
    'a fresh composition drops the latch before it starts');
  assert.match(startHandler, /clearLatchTimer\(\);\n  ime = compositionStart\(\);/);
  assert.doesNotMatch(app, /code\.addEventListener\('compositionstart', \(\) => \{ ime = compositionStart\(\); \}\)/);
  assert.match(app, /code\.addEventListener\('compositionupdate', \(\) => \{[\s\S]*?if \(pageHidden\) code\.value = '';/,
    'a late composition update leaves the hidden field empty');
  // compositionend keeps an armed latch, holds the code, and arms the grace timer instead of
  // spending the latch the late input still needs to be swallowed by.
  const endHandler = app.slice(app.indexOf("code.addEventListener('compositionend'"), app.indexOf('function updateCode()'));
  assert.match(endHandler, /if \(ime\.stale\) \{/);
  assert.match(endHandler, /ime = compositionEnd\(ime\);/);
  assert.match(endHandler, /code\.value = state\.composition;/);
  assert.match(endHandler, /armLatchTimer\(\);/);
  assert.doesNotMatch(endHandler, /compositionSettle/,
    'compositionend must not spend the latch; the late input or the grace timer does');
  // The late input spends the latch, so normal typing resumes; the grace timer in app.js spends
  // it when that input never comes.
  const inputHandler = app.slice(app.indexOf('function updateCode()'), app.indexOf("code.addEventListener('input', updateCode)"));
  assert.ok(inputHandler.indexOf('if (pageHidden)') < inputHandler.indexOf('if (ime.stale)'),
    'a hidden page clears the field before the stale latch can write to it');
  assert.match(inputHandler, /if \(ime\.stale\) \{/);
  assert.match(inputHandler, /clearLatchTimer\(\);\n    ime = compositionSettle\(\);/);
  assert.match(inputHandler, /code\.value = state\.composition;/);
  assert.match(app, /const LATCH_GRACE_MS = 150;/);
  assert.match(app, /const armLatchTimer = \(\) => \{/);
  assert.match(app, /latchTimer = setTimeout\(\(\) => \{/);
  assert.match(app, /if \(!ime\.stale\) return; \/\/ The late input already spent the latch\./);
  for (const [name, pattern] of [
    ['choose', /function choose\(candidate\) \{[\s\S]*?consumeCodeField\(\);/],
    ['switchMode', /async function switchMode\(id\) \{[\s\S]*?consumeCodeField\(\);/],
    ['clear', /\$\('clear'\)\.addEventListener\('click'[\s\S]*?consumeCodeField\(\);/],
  ]) assert.match(app, pattern, `${name} consumes the code field when it runs`);

  // Focus on a candidate survives a list rebuild, and the clipboard fallback selects explicitly.
  assert.match(app, /candidatesElement\.contains\(document\.activeElement\)/);
  assert.match(app, /dataset\.candidateId/);
  assert.match(app, /setSelectionRange\(0, editor\.value\.length\)/);

  // insert() no longer renders on its own; the caller renders once after updating state.
  const insertBody = app.slice(app.indexOf('function insert(value)'), app.indexOf('function choose(candidate)'));
  assert.doesNotMatch(insertBody, /render\(\)/);

  // .primary:hover keeps one inverting CanvasText-on-Canvas pair; no color-mix() refinement follows.
  const hoverIndex = css.indexOf('.primary:hover');
  assert.ok(hoverIndex >= 0);
  const hoverBody = css.slice(hoverIndex, css.indexOf('}', hoverIndex));
  assert.match(hoverBody, /background: var\(--text\)/);
  assert.match(hoverBody, /color: var\(--surface\)/);
  assert.doesNotMatch(hoverBody, /color-mix/);
  assert.equal(css.indexOf('@supports', hoverIndex), -1, 'no @supports refinement follows the hover rule');
});

test('pagehide and pageshow drop the IME latch, its timer and the spent field together', async () => {
  const app = await readFile(publicFile('app.js'), 'utf8');
  // One reset owns the three pieces of bookkeeping that must not cross a pagehide or a
  // back/forward-cache thaw: an armed latch would eat the restored page's first keystroke, its
  // timer could settle the code after the thaw, and a spent field text would swallow a code the
  // user types again. Both page events use it, so neither path can restore half a state.
  const reset = app.slice(app.indexOf('const resetImeState = () => {'), app.indexOf('let lastAnnouncement'));
  assert.match(reset, /clearLatchTimer\(\);\n  clearSpentField\(\);\n  ime = IDLE_COMPOSITION;/);
  const hide = app.slice(app.indexOf('function forgetPageState()'), app.indexOf("window.addEventListener('pagehide'"));
  assert.match(hide, /resetImeState\(\);/);
  const show = app.slice(app.indexOf("window.addEventListener('pageshow'"), app.indexOf('// A client that could not even create its worker'));
  assert.match(show, /resetImeState\(\);/);
});

test('the header credits upstream and links to the project on GitHub', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const header = html.slice(html.indexOf('<header>'), html.indexOf('</header>'));
  // The upstream credit follows the local-processing line and links to the desktop project.
  assert.match(header,
    /全部喺你部機處理：唔會上傳，亦唔會儲存你打過嘅字。\s*<\/p>\s*<p class="subtle attribution">碼表、詞庫同整句引擎源自<a href="https:\/\/github\.com\/keithligh\/KeyKeyWin">桌上版 KeyKeyWin<\/a>（MIT，Keith Li）。<\/p>/);
  // The repository link is an inline SVG with an accessible name and no external asset.
  const repoLink = /<a\b[^>]*href="https:\/\/github\.com\/unclehkton\/KeyKeyWin_Web"[^>]*>/.exec(header);
  assert.ok(repoLink, 'the header links to KeyKeyWin_Web on GitHub');
  assert.match(repoLink[0], /aria-label="[^"]+"/);
  assert.match(header, /<svg[^>]*aria-hidden="true"[\s\S]*?<\/svg>/, 'the icon is an inline SVG');
  assert.doesNotMatch(header, /<img\b|https:\/\/[^"']+\.(png|jpe?g|gif|svg|css|js)/i);
});

test('the published site keeps nothing in local storage', async () => {
  const html = await readFile(publicFile('index.html'), 'utf8');
  const headers = await readFile(publicFile('_headers'), 'utf8');
  // Only tracked files: docs/ and AGENTS.md are untracked and absent in a fresh clone.
  const readme = await readFile(new URL('../README.md', import.meta.url), 'utf8');

  // No shipped file may reach for a storage API, so the page forgets everything on reload.
  const shipped = (await readdir(new URL('../public/', import.meta.url), { recursive: true }))
    .filter(name => /\.(js|html|css)$/.test(name));
  assert.ok(shipped.includes('app.js') && shipped.includes('session.js'));
  // The Phase 2 files are inside the same guard, not beside it.
  assert.ok(shipped.includes('smart.js') && shipped.includes('smartcantonese.worker.js'));
  for (const name of shipped) {
    const text = await readFile(new URL(`../public/${name}`, import.meta.url), 'utf8');
    assert.doesNotMatch(text, /localStorage|sessionStorage|indexedDB|navigator\.locks/i,
      `${name} must not touch local storage`);
  }
  // The opt-in toggle, clear button and status region are gone from the page.
  assert.doesNotMatch(html, /id="remember"|id="clear-learning"|id="learning-status"|Web Locks/);
  // The README and the served headers state the close-page-and-forget behaviour.
  assert.match(readme, /唔會儲存你打過嘅字/);
  assert.match(readme, /關頁即忘/);
  assert.match(readme, /只留喺瀏覽器記憶體/);
  assert.doesNotMatch(readme, /session-only minor learning/);
  assert.match(headers, /no localStorage, IndexedDB/);
});
