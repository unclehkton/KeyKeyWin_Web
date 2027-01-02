<div align="center">

# KeyKey 網頁輸入法

**打好字，複製就得。**

免安裝嘅粵語輸入法。開網頁即打，智慧粵語整句、混（倉頡＋粵語＋英譯）、新耶魯、鬆馳耶魯同場切換；全部喺你部機完成，唔上傳、唔會儲存你打過嘅字。

### [立即試用 · keykeyweb.pages.dev →](https://keykeyweb.pages.dev/)

[![MIT](https://img.shields.io/badge/license-MIT-2ea44f?style=flat-square)](./LICENSE)
[![上游 v1.2.1](https://img.shields.io/badge/upstream-v1.2.1-4D6BFE?style=flat-square)](https://github.com/keithligh/KeyKeyWin/releases/tag/v1.2.1)
[![免安裝](https://img.shields.io/badge/install-none-brightgreen?style=flat-square)](https://keykeyweb.pages.dev/)
[![全本地](https://img.shields.io/badge/privacy-local--only-success?style=flat-square)](https://keykeyweb.pages.dev/)
[![零儲存](https://img.shields.io/badge/storage-zero-informational?style=flat-square)](https://keykeyweb.pages.dev/)
[![五種粵拼](https://img.shields.io/badge/schemes-5-blueviolet?style=flat-square)](https://keykeyweb.pages.dev/)

[文化傳承](#文化傳承守護粵語我手寫我口) · [介面預覽](#介面預覽) · [功能](#功能) · [四種模式](#四種模式) · [快捷鍵](#快捷鍵) · [私隱](#私隱) · [上游](#上游) · [作者與授權](#作者與授權) · [本地預覽](#本地預覽) · [更新紀錄](#更新紀錄)

</div>

---

## 開網頁，就打得

圖書館、網吧、公司後備機、朋友部電腦，想打幾隻粵語字，唔想裝輸入法、唔想登入、唔想留低個人紀錄。開個網址，打字母、揀字、㩒「複製」，就貼得去 WhatsApp、Word、電郵或者任何輸入框。

用完閂頁，部機唔會多咗個程式；網站亦唔會留低你打過嘅字。

KeyKey 網頁輸入法將桌面版 KeyKeyWin 嘅粵語引擎搬上瀏覽器。你可以喺同一個頁面用**智慧粵語**打完整句子、用**混**打倉頡兼即時英譯，或者用**新耶魯**、**鬆馳耶魯**逐字查表。所有輸入、候選同今次開頁嘅選字記憶，都只留喺瀏覽器記憶體。

粵語係講嘅語言，亦係寫嘅語言。KeyKey 想令「我手寫我口」喺任何一部電腦、任何一個瀏覽器都做得到，唔使為咗打幾隻字而裝一套輸入法。

### 三步就用得

1. **開 [keykeyweb.pages.dev](https://keykeyweb.pages.dev/)**：唔使下載、唔使裝 app、唔使開戶。
2. **打字母、揀字**：1–9、0 揀候選，Enter 出組好嘅字句。智慧粵語會直接出整句。
3. **㩒「複製文字」**：貼去任何地方。複製失敗時會自動全選，畀你手動複製。

> 第一次用智慧粵語要下載詞庫，載入期間可以即刻切去新耶魯或鬆馳耶魯打字。

## 文化傳承：守護粵語，我手寫我口

粵語唔止用嚟講，亦用嚟寫。香港人每日講「唔該晒」、「喺邊度」、「屋企」、「傾偈」，呢啲字句就係生活本身。但好多輸入法嘅預設詞庫以書面語為主；想寫返自己把口講嘅話，就要逐隻字搵、逐隻字改，寫寫吓就自然變成「謝謝」、「在哪裡」、「家裡」、「聊天」。

KeyKey 網頁版想守住「我手寫我口」：打開瀏覽器，打粵拼，智慧粵語會用整句 Viterbi 引擎揀返最似嘅字，`mgs` 直接出「唔該晒」；「喺邊度」、「屋企」、「傾偈」呢類日常講法，都可以照住把口寫，唔使先轉做書面語。

語言要有人寫，先會留得低。呢個網頁版承接上游 KeyKeyWin 嘅初心：以粵語輸入為先，唔要求用家先裝一套新嘅輸入法。開一條網址，無論喺圖書館、網吧、公司後備機定朋友部電腦，都可以用香港人慣用嘅講法寫低想法。每一次打出完整嘅粵語句子，都係將呢種書寫習慣傳落去。

## 為何選擇 KeyKey 網頁版

- **免安裝，免權限**：唔使裝 app、系統輸入法或瀏覽器擴充功能；唔使管理員權限，亦唔使登入。
- **公用電腦都安心**：唔會用 cookie、localStorage、sessionStorage、IndexedDB 或任何本機儲存去保存你打過嘅字；關頁或 reload 即忘，選字記憶都唔會留低。
- **你打嘅字唔會離開部機**：輸入、候選、解碼全部喺瀏覽器內完成，唔會上傳去任何伺服器，亦冇 analytics 或 telemetry。
- **一句一句咁打**：智慧粵語用 Viterbi 揀最似嘅整句，打 `neihou` 直接出「你好」，唔使逐個字揀。
- **中英混合都打得**：混模式以倉頡為先，同時認粵語簡拼同英文；開「英譯」打 `but` 就出「但係」，`tlw` 就出「銅鑼灣」。
- **五種粵拼，一個頁面**：新耶魯、耶魯、劉錫祥、教院、粵拼；另有新耶魯同鬆馳耶魯兩種查表模式。
- **手機都用得**：候選列釘喺軟鍵盤上方，5 欄 × 2 行，每粒掣至少 44px，單手都㩒得到。
- **自訂 `.cin`**：手上有慣用碼表？匯入即用，只喺今次開頁有效，檔案唔會上傳。

## 介面預覽

以下截圖直接擷取自本地執行嘅網頁版：桌面 1280px 闊、手機 390px 闊，示範智慧粵語嘅完整拼音同簡拼。

<p align="center">
  <img src="assets/preview/smart-neihou-desktop.png" alt="桌面版智慧粵語打 neihou：組字預覽顯示「你好」，候選第一項係「你好」" width="100%" />
</p>
<p align="center">
  <sub><strong>智慧粵語整句：</strong>打 <code>neihou</code>，組字預覽即時顯示「你好」，第一候選就係完整句子，唔使逐個字揀。</sub>
</p>

<p align="center">
  <img src="assets/preview/smart-mgs-desktop.png" alt="桌面版智慧粵語簡拼打 mgs：候選第一項係「唔該晒」" width="100%" />
</p>
<p align="center">
  <sub><strong>簡拼：</strong>打 <code>mgs</code> 就出「唔該晒」。簡拼預設開，打詞語每個音節嘅初聲字母就得。</sub>
</p>

<p align="center">
  <img src="assets/preview/smart-neihou-mobile.png" alt="手機版 390px 闊：輸入碼、組字預覽同候選列集中喺同一區，候選 5 欄 × 2 行" width="320" />
</p>
<p align="center">
  <sub><strong>手機版面：</strong>390px 闊嘅畫面，輸入碼、組字預覽同候選列集中喺同一區；候選 5 欄 × 2 行，每粒掣至少 44px，單手都㩒得到。</sub>
</p>

## 功能

### 智慧粵語：打一句，出整句

智慧粵語唔係逐個字查表。你連續打粵拼，引擎會用 Viterbi 揀最似嘅完整句子，所以 `neihou`（新耶魯）或者 `nei5hou2`（粵拼）會直接出「你好」，同時列出分段候選。

- **五套拼音方案**：新耶魯（預設）、耶魯、劉錫祥、教院、粵拼。
- **簡拼預設開**：打詞語每個音節嘅初聲字母就得（以下例子用新耶魯方案），例如 `mgs` →「唔該晒」、`jhy` →「張學友」、`gdw` →「廣東話」。亦可以打頭一個音節嘅拼音、其餘用初聲，例如 `dunglc` →「凍檸茶」。打完整拼音時，候選次序不變；唔鍾意可以喺上方閂咗佢。
- **懶音預設容納**：跟上游 v1.2.1 預設，`n`／`l` 等常見懶音互換都揀到字，例如粵拼打 `neisi` 會有「利是」。
- **整句優先**：組字期間，候選會即時更新，整句候選排第一，之後先係分段候選。
- **彈性修改**：Backspace 拆一個音節再重組，Esc 清走組字，Shift+Enter 出返原始輸入碼。
- **載入唔鎖介面**：詞庫喺背景載入；未載入完都可以先用新耶魯或鬆馳耶魯。

### 混：倉頡＋粵語＋英譯

混模式跟足上游 KeyKeyWin v1.2.1 嘅 BlendedMixed 規則：同一個輸入碼會先試倉頡，再試粵語拼音同簡拼，最後試英文。倉頡有字時鎖定倉頡候選，唔會俾拼音蓋過；`zx` 開頭嘅碼只查倉頡，其餘 `z` 開頭嘅碼留返俾粵拼。電郵、網址、數字可以連續打，唔會中途轉字。打咗 3–4 碼倉頡而已經有精準字時，候選會喺粵語同英譯之後、`EN` 之前補上更長碼嘅 BIG5-HKSCS 前綴候選，方便你睇埋同一個字根開頭嘅其他字。

想用英文串出粵語？開「英譯」開關（預設關，只喺今次開頁有效），`but` 會出「但係」、`forget` 會出「忘記」；英譯候選會標「英譯」，唔會混入選字學習。混模式嘅碼表（倉頡 3 代同 5 代）另外一個檔案，第一次切去混先下載。

### 打完即刻睇讀音

揀完字之後，候選區下面會顯示啱啱打咗嘅字嘅正確粵語拼音，跟住目前拼音方案（智慧粵語預設新耶魯；混模式跟上方方案）。新耶魯同鬆馳耶魯會顯示該碼表入面完整嘅輸入碼，咁你下次就知要打足邊幾個字母。讀音提示只係由今次嘅選字計出嚟，唔會儲存，關頁或 reload 即忘。

### 新耶魯：貼近香港日常嘅單字碼表

新耶魯係跨習慣嘅香港粵語單字碼表，融合耶魯、劉錫祥、傳統香港人名地名、教院同廣東拼音，並將粵拼排最後。想逐字精準揀字、或者慣用新耶魯，就揀呢個模式。

### 鬆馳耶魯：容許常見懶音拼法

鬆馳耶魯由 Keith Li 整理，接受多種常見廣東話懶音變體。打慣寬鬆拼法嘅話，唔使刻意矯正讀音。

兩個內建查表模式都會喺未有精準字時顯示更長碼嘅前綴候選（例如 `cheun` 已經見到 `cheung` 嘅「長」），打錯一個接唔到任何字嘅字母就會即時忽略，原本嘅輸入碼同候選唔會消失。

### 自訂 `.cin`：你嘅碼表，即匯即用

喺「私隱及自訂輸入法」入面揀 `.cin` 檔，就會新增一個自訂模式並自動切過去。支援 UTF-8、UTF-16 同 Big5，最多 25 MiB；匯入後即時生效，只喺今次開頁有效，唔會上傳，亦唔會寫入任何本機儲存。

### 手機版面：候選永遠喺手指附近

手機或者觸控裝置上，輸入碼欄、候選字同翻頁掣會組成橫額，釘喺可視區底部、軟鍵盤上方。候選排 5 欄 × 2 行，每粒掣至少 44px；聚焦輸入碼欄會自動捲到可見位置。建議用手機嘅英文鍵盤，喺「目前輸入碼」欄打字母。

### 複製、貼上，就係咁簡單

打完之後㩒「複製文字」，跟住去任何 app 貼上。Clipboard API 唔可用時，網站會全選文字，提示你按 Ctrl+C（Mac：⌘C）或者長按複製；複製空文字唔會覆寫你原本嘅剪貼簿。清除全文會先問你確認。

## 四種模式

| 模式 | 輸入方式 | 啱咩情況 | 拼音方案 | 簡拼 | 英譯 | 自訂 `.cin` |
| :--- | :--- | :--- | :--- | :---: | :---: | :--- |
| **智慧粵語**（預設） | Viterbi 整句 | 想快打完整句子 | 新耶魯／耶魯／劉錫祥／教院／粵拼 | 預設開 | 可開 | — |
| **混** | 倉頡 → 粵語 → 英文 | 中英夾雜、想用倉頡 | 新耶魯／耶魯／劉錫祥／教院／粵拼（簡拼） | 預設開 | 可開 | — |
| **新耶魯** | 單字查表 | 慣用新耶魯、想逐字揀 | 新耶魯 | 不適用 | 可開 | — |
| **鬆馳耶魯** | 單字查表 | 慣用寬鬆拼法、常見懶音 | 鬆馳耶魯 | 不適用 | 可開 | — |

自訂 `.cin` 唔係內建模式嘅功能。你匯入碼表之後，網站會另加一個獨立嘅查表模式，同上述四種模式並列；切去嗰個模式就用你嘅碼表，切返其餘模式就用返內建碼表。

按 `Ctrl + \` 或者打字區上方嘅模式掣切換。所有內建模式都有今次開頁限定嘅選字記憶：同一個輸入碼揀過嘅字，之後會排前啲；reload 或關頁即忘。自訂碼表唔參與學習，亦唔會讀到內建模式嘅選字次序。

## 快捷鍵

| 快捷鍵 | 作用 |
| :--- | :--- |
| `Ctrl + \` | 循環切換智慧粵語、混、新耶魯、鬆馳耶魯（有自訂碼表亦會輪到） |
| `A–Z` | 喺文字框打輸入碼；手機可以喺「目前輸入碼」欄打 |
| `1–9`、`0` | 組字時揀當頁第 1–10 個候選 |
| `Space` | 新耶魯／鬆馳耶魯：出當頁第一個候選。智慧粵語／混：候選多過一頁時翻到下一頁，最後一頁之後返第一頁；混模式得一頁時出第一個候選，智慧粵語得一頁時唔會出字 |
| `Enter` | 出組好嘅字句；查表模式出當頁第一個候選，混模式直接出你打嘅原文 |
| `Shift + Enter` | 智慧粵語／混：出返原始輸入碼，唔轉字 |
| `Backspace` | 查表模式刪一個字母；智慧粵語拆一個音節再重組 |
| `Esc` | 清走目前組字（唔會清除已打好嘅文字） |
| `↑`／`,`／`PageUp` | 上一頁候選 |
| `↓`／`.`／`/`／`PageDown` | 下一頁候選 |

查表模式冇候選字時，`Space`／`Enter` 會保留輸入碼，唔會靜默刪走；請用 `Backspace` 修改。快捷鍵只喺組字或對應模式有作用，平時打字唔會攔截你嘅標點同數字。方向鍵上下只喺組字期間翻頁；冇組字時會照常移動游標。

## 私隱

- **全本地處理**：輸入、組字、候選同整句解碼全部喺瀏覽器內完成，唔會將你打嘅字送去任何伺服器。
- **零儲存**：網站唔會用 cookie、localStorage、sessionStorage、IndexedDB 或任何本機儲存去保存你打過嘅字、候選或選字紀錄。
- **關頁即忘**：選字記憶同「英譯」、「粵拼標註」開關只係今次開頁嘅臨時紀錄，只留喺瀏覽器記憶體；reload 或關頁即刻重置，唔會跨分頁、跨裝置同步，公用電腦都冇痕跡。
- **冇追蹤**：冇 analytics、telemetry、廣告、外部字體或社交媒體追蹤碼。除咗下載網站自身嘅 HTML、CSS、JS、碼表同詞庫，冇其他網絡請求。
- **自訂碼表唔上傳**：匯入嘅 `.cin` 只喺今次開頁嘅記憶體使用，唔會上傳，亦唔會寫入本機儲存。
- **剪貼簿提示**：複製咗嘅文字仍然會留喺系統剪貼簿；喺公用電腦用完，記得清一清。

## 上游

KeyKey 網頁輸入法建基於 [keithligh/KeyKeyWin](https://github.com/keithligh/KeyKeyWin)（MIT，© Keith Li）。智慧粵語嘅 Viterbi 引擎、粵語詞庫、新耶魯同鬆馳耶魯碼表，以及粵語讀音語料都源自上游；網頁版加上瀏覽器介面、Worker 同 WebAssembly 包裝，冇另寫一個引擎。

| 項目 | 資料 |
| :--- | :--- |
| 參照版本 | KeyKeyWin `v1.2.1`（2027-01-01 release，commit [`ed8f796`](https://github.com/keithligh/KeyKeyWin/commit/ed8f796936f5c8e056307372b11a5f37896f2f06)）；詞庫資料來自上游 `v1.2.0` release |
| 桌面版 | [KeyKeyWin for Windows 11](https://github.com/keithligh/KeyKeyWin)（Windows 系統輸入法） |
| macOS 版 | [KeyKeyMac](https://github.com/keithligh/KeyKeyMac)（macOS 原生輸入法） |
| 授權 | 上游程式碼、碼表同詞庫採 MIT（© Keith Li）；新耶魯改編資料同部分語料另有 CC BY 4.0／CC0 鳴謝，倉頡碼表另附 OpenVanilla 同 Jackchows/Cangjie5 嘅 MIT 鳴謝，詞庫語料亦包括 HKCanCor（CC BY 4.0），英譯表另附 Unihan 同 Unicode CLDR（Unicode-3.0）、Open Multilingual Wordnet（WordNet Permissive License）同 OpenCC（Apache-2.0）鳴謝 |
| 本網頁版授權 | MIT（見 [LICENSE](./LICENSE)） |
| 完整鳴謝 | [授權與鳴謝](https://keykeyweb.pages.dev/attribution.html) |

> **非官方**：本專案係獨立嘅網頁版，唔係 KeyKeyWin、KeyKeyMac 或 NewYale 官方產品，亦同佢哋冇隸屬、認可或贊助關係。

想用桌面版？Windows 11 可以用 KeyKeyWin；macOS 可以用 KeyKeyMac。桌面版係系統輸入法，有跨程式共用嘅個人詞庫同更多輸入法選項；網頁版就主打免安裝、全本地同零儲存。

## 本地預覽

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory public
```

開 `http://127.0.0.1:8000/`。要用 HTTP 開頁；直接 `file://` 會令模組同碼表 fetch 失敗。

想跑測試（Node.js 22.7 或以上，冇 npm dependency，唔使 `npm install`）：

```sh
node --test
node scripts/check-size.mjs
```

`node --test` 會跑網站、碼表、智慧粵語引擎同零儲存檢查；`check-size.mjs` 檢查 `public/` 有冇超出 25 MiB 體積上限。

### 重建詞庫同 wasm

想由上游 release 重新建置 `public/data/` 嘅詞庫、混模式倉頡碼表、英譯對照同 wasm：

1. 由上游 `KeyKeyWin-Portable-1.2.0-win11.zip` 抽出 `KeyKeyLexicon.klm`（45,260,080 bytes），放去 `data-src/`。再由上游 `KeyKeyWin-Portable-1.0.38-win11.zip` 抽出同名嘅 `KeyKeyLexicon.klm`（47,537,328 bytes），改名做 `KeyKeyLexicon-1.0.38.klm`，放喺同一個目錄。建置時由 v1.0.38 檔補返上游 v1.2.0 刪走嘅 `@CI:` 簡拼組（20,972 組），令簡拼輸入嘅第一候選同舊版睇齊；兩個檔嘅 SHA-256 都會先校驗。
2. 裝好 Rust toolchain 同 `wasm32-unknown-unknown` target，再行：

```sh
rustup target add wasm32-unknown-unknown
node scripts/build-lexicon.mjs
```

腳本會先核對來源 SHA-256，再確認詞庫係上游嘅 bit-exact 子集、倉頡 sidecar 完整，先會寫出檔案同更新 manifest。`data-src/` 唔入庫，`public/data/` 嘅產物就要入庫。

## 支持

覺得好用，最實際嘅支持係分享俾身邊要打粵語嘅朋友。想支持上游，可以去 [KeyKeyWin](https://github.com/keithligh/KeyKeyWin) 或 [KeyKeyMac](https://github.com/keithligh/KeyKeyMac) 畀個 Star。

## 作者與授權

### 上游原文引述

以下文字係上游 KeyKeyWin README 嘅原文，引述以保留原作者署名：

> KeyKeyWin 由 **Keith Li** 創作，歡迎於 [LinkedIn](https://www.linkedin.com/in/keithlihk/) 或 [keithli.com](https://keithli.com) 追蹤我。
>
> *KeyKeyWin created by Keith Li, follow me on [LinkedIn](https://www.linkedin.com/in/keithlihk/) or [keithli.com](https://keithli.com).*

> KeyKeyWin 以 MIT 開源授權釋出，衷心期望它能陪伴用家與開發者走過未來二十年甚至更長的日子。誠摯歡迎各位開發者研究、改編或 Fork 本專案。若你以此為基礎建立分支或衍生作品，除了依 MIT 條款保留 [LICENSE.txt](https://github.com/keithligh/KeyKeyWin/blob/ed8f796936f5c8e056307372b11a5f37896f2f06/LICENSE.txt) 外，若能一併保留上述原作者署名，將非常感激。

### 本網頁版

本網頁版嘅 repo 叫 `KeyKeyWin_Web`，本身以 MIT 授權釋出；授權全文見 repo 根目錄嘅 [LICENSE](./LICENSE)。呢個 LICENSE 保留咗上游 Keith Li 嘅版權行，亦加咗本網頁版嘅版權行。

上游嘅授權條款：所有 KeyKeyWin 原始碼均以 MIT 授權釋出，所有編譯詞庫均嚴格採用相容的寬鬆授權純文字資料集（MIT、CC0-1.0、CC-BY-4.0、Apache-2.0、Unicode-3.0、WordNet Permissive License；零 BSD-3-Clause）；完整上游出處與 SHA-256 校驗紀錄請參閱上游 [THIRD_PARTY_NOTICES.md](https://github.com/keithligh/KeyKeyWin/blob/ed8f796936f5c8e056307372b11a5f37896f2f06/THIRD_PARTY_NOTICES.md)。

本網頁版嘅上游程式碼、碼表同詞庫採 MIT（© Keith Li）；新耶魯改編資料同部分語料另有 CC BY 4.0／CC0 鳴謝，倉頡碼表另附 OpenVanilla 同 Jackchows/Cangjie5 嘅 MIT 鳴謝，詞庫語料亦包括 HKCanCor（CC BY 4.0），英譯表另附 Unihan（Unicode-3.0）同 OpenCC HKVariants（Apache-2.0）鳴謝。完整版本、SHA-256 同授權全文見[授權與鳴謝](https://keykeyweb.pages.dev/attribution.html)。

本專案係獨立嘅網頁版，唔係 KeyKeyWin、KeyKeyMac 或 NewYale 官方產品，亦同佢哋冇隸屬、認可或贊助關係。

## 更新紀錄

只列用戶用到或者見到嘅變更，按日期倒序。日期係該批變更推出嘅日子。

### 2027-01-02

- 引擎同步到上游 KeyKeyWin `v1.2.1`，詞庫改用上游 `v1.2.0` 重煮嘅版本：新增約兩萬條口語香港粵語 bigram，英譯表由 2,004 個詞增至 18,281 個。上游 v1.2.0 刪走嘅低頻簡拼組已由 v1.0.38 詞庫補返，所以簡拼同完整拼音嘅第一候選同舊版睇齊。
- **Space 翻頁**：智慧粵語同混模式嘅 Space 改為翻到下一頁候選，跟上游 `v1.2.0` 預設；Enter 出組好嘅字句。新耶魯同鬆馳耶魯不變，Space 仍然出當頁第一個候選。
- **粵拼標註**：新增「粵拼標註」開關，開咗之後每個粵語候選後面顯示帶聲調嘅粵拼，例如「香港 hoeng1 gong2」。預設關，跟上游預設；只喺今次開頁有效。
- **懶音預設開**：智慧粵語預設容納常見懶音，跟上游 `v1.2.1` 預設。簡拼同時支援「拼音加初聲」嘅混拼，例如 `dunglc` →「凍檸茶」；上方嘅「簡拼」開關一齊閂兩種。
- [授權與鳴謝](https://keykeyweb.pages.dev/attribution) 頁新增英譯表嘅 Unicode CLDR 同 Open Multilingual Wordnet 來源同授權全文，並列出 OpenCC 繁轉港字形表嘅出處。

### 2026-12-31

- 引擎同步到上游 KeyKeyWin `v1.1.3`。混模式打咗 3–4 碼倉頡而已經有精準字時，會喺粵語同英譯之後補上更長碼嘅前綴候選。兩個查表模式未有精準字時會顯示更長碼嘅前綴候選；打錯一個接唔到任何字嘅字母會即時忽略，原本嘅輸入碼同候選唔會消失。
- 新增讀音提示。揀完字之後，候選區下面會顯示啱啱打咗嘅字嘅粵語拼音，跟住目前拼音方案。新耶魯同鬆馳耶魯顯示碼表入面完整嘅輸入碼。
- 㩒候選字之後，游標會自動返去輸入位置，下一個字唔使再㩒一次。
- 所有輸入欄關閉 autofill、自動改正同密碼管理員擷取，打粵拼唔會俾瀏覽器自動改字或者彈出建議。
- [授權與鳴謝](https://keykeyweb.pages.dev/attribution) 蠁補齊每個來源嘅 repository、commit、SHA-256 同授權全文：倉頡碼表（OpenVanilla、Cangjie5）、智慧粵語詞庫嘅語料（HKCanCor 等），同英譯表背後嘅 Unihan 同 OpenCC。

### 2026-12-27

- 新增**混**模式，跟上游 `v1.0.38`：同一個輸入碼先試倉頡，再試粵語拼音同簡拼，最後試英文。電郵、網址同數字可以連續打。
- 新增**英譯**開關。開咗之後，打英文就出對應嘅粵語，例如 `but` →「但係」、`forget` →「忘記」；四種內建模式都支援。
- 倉頡可以用 `?` 同 `*` 做萬用字元。
- 混模式嘅倉頡碼表喺第一次切去混時先下載。下載期間打咗嘅輸入碼，同簡拼、英譯開關嘅設定，都唔會被清走。
- 英譯開咗之後，一個字母嘅英文都出到字，例如 `i` →「我」。

### 2026-12-25

- 「鬆馳粵拼」跟上游改名做**鬆馳耶魯**。
- 粵語解碼器同步到上游 `v1.0.34`：用粵拼方案時，唔再混入耶魯或劉錫祥拼法嘅 `j` → `z` 候選。詞庫內容冇變。
- 修正瀏覽器「返回」返返頁面之後嘅輸入狀態：頁面唔會殘留舊輸入碼或者未完成嘅組字。

### 2026-12-22

- 引擎、碼表同詞庫同步到上游 `v1.0.25`。
- 組字期間可以用 `↑`、`↓` 翻候選頁；冇組字時方向鍵照常移動游標。
- 輸入欄關閉瀏覽器自動改正。
- 智慧粵語詞庫載入太耐或者失敗時，會顯示提示同重試。

### 2026-12-21

- **Phase 2：智慧粵語整句輸入。** 打完整拼音或者簡拼，Viterbi 引擎揀出最似嘅整句，例如 `neihou` →「你好」、`mgs` →「唔該晒」。五種拼音方案同場切換，另有「簡拼」開關。詞庫喺背景載入，期間可以先用查表模式。
- **手機版面。** 候選列釘喺軟鍵盤上方，5 欄 × 2 行，每粒掣至少 44px。
- **Phase 1：首個版本。** 開網頁即用新耶魯同鬆馳耶魯逐字查表；1–9、0 揀候選；可以匯入自訂 `.cin`；㩒「複製文字」貼去任何地方。全本地、零儲存，選字記憶只留喺今次開頁。
