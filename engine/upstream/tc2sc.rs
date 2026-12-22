//! OpenCC-grade two-stage Traditional -> Simplified Chinese converter (`t2s`).
//!
//! Stage 0: Regional Traditional variant phrase exceptions (`TWVariantsRevPhrases.txt`).
//! Stage 1: Traditional -> Simplified phrases & characters (`TSPhrases.txt` + `TSCharacters.txt`).
//! Greedy longest-match lookup runs directly over a sorted slice or memory-mapped KLM section.

use std::collections::BTreeMap;

/// Parses an OpenCC dictionary file (`key\tval1 val2 ...`), inserting the primary target.
pub fn parse_opencc_dict_into(content: &str, out: &mut BTreeMap<String, String>) {
    for raw_line in content.lines() {
        let line = raw_line.trim_start_matches('\u{FEFF}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((src, rest)) = line.split_once('\t') else {
            continue;
        };
        let src = src.trim();
        let Some(dst) = rest.split_whitespace().next() else {
            continue;
        };
        // Preserve multi-character identity mappings (e.g. OpenCC `乾卦 -> 乾卦`) so greedy
        // longest-match shields phrase exceptions from single-character rules (`乾 -> 干`).
        if !src.is_empty() && !dst.is_empty() && (src != dst || src.chars().count() > 1) {
            out.entry(src.to_string()).or_insert_with(|| dst.to_string());
        }
    }
}

/// Minimal built-in fallback map used only when `--from-source-only` runs without OpenCC files.
pub fn seed_builtin_fallback_tc2sc(stage1: &mut BTreeMap<String, String>) {
    const PAIRS: &[(&str, &str)] = &[
        ("一目瞭然", "一目了然"),
        ("灣", "湾"), ("國", "国"), ("語", "语"), ("輸", "输"), ("臺", "台"),
        ("體", "体"), ("繁", "繁"), ("簡", "简"), ("設", "设"), ("詞", "词"),
        ("彙", "汇"), ("鍵", "键"), ("盤", "盘"), ("視", "视"), ("窗", "窗"),
        ("測", "测"), ("試", "试"), ("謝", "谢"), ("們", "们"), ("麼", "么"),
        ("沒", "没"), ("現", "现"), ("時", "时"), ("間", "间"), ("問", "问"),
        ("題", "题"), ("系", "系"), ("統", "统"), ("倉", "仓"), ("頡", "颉"),
        ("電", "电"), ("腦", "脑"), ("軟", "软"), ("硬", "硬"), ("記", "记"),
        ("憶", "忆"), ("學", "学"), ("習", "习"), ("漢", "汉"), ("開", "开"),
        ("關", "关"), ("閉", "闭"), ("啟", "启"), ("動", "动"), ("換", "换"),
        ("選", "选"), ("擇", "择"), ("候", "候"), ("標", "标"), ("點", "点"),
        ("符", "符"), ("號", "号"), ("圖", "图"), ("書", "书"), ("館", "馆"),
        ("資", "资"), ("料", "料"), ("庫", "库"), ("網", "网"), ("絡", "络"),
        ("頁", "页"), ("檔", "档"), ("案", "案"), ("夾", "夹"), ("進", "进"),
        ("階", "阶"), ("處", "处"), ("理", "理"), ("器", "器"), ("發", "发"),
        ("展", "展"), ("經", "经"), ("濟", "济"), ("會", "会"), ("議", "议"),
        ("機", "机"), ("構", "构"), ("業", "业"), ("務", "务"), ("產", "产"),
        ("品", "品"), ("質", "质"), ("量", "量"), ("數", "数"), ("據", "据"),
        ("顯", "显"), ("示", "示"), ("畫", "画"), ("面", "面"), ("顏", "颜"),
        ("色", "色"), ("預", "预"), ("覽", "览"), ("編", "编"), ("輯", "辑"),
        ("儲", "储"), ("存", "存"), ("刪", "删"), ("除", "除"), ("復", "复"),
        ("製", "制"), ("貼", "贴"), ("剪", "剪"), ("切", "切"), ("搜", "搜"),
        ("尋", "寻"), ("與", "与"), ("為", "为"), ("這", "这"), ("個", "个"),
        ("來", "来"), ("說", "说"), ("對", "对"), ("過", "过"), ("還", "还"),
        ("樣", "样"), ("當", "当"), ("點", "点"), ("從", "从"), ("後", "后"),
        ("實", "实"), ("際", "际"), ("應", "应"), ("該", "该"), ("讓", "让"),
        ("給", "给"), ("變", "变"), ("無", "无"), ("萬", "万"), ("億", "亿"),
        ("聽", "听"), ("見", "见"), ("觀", "观"), ("覺", "觉"), ("認", "认"),
        ("識", "识"), ("講", "讲"), ("話", "话"), ("讀", "读"), ("寫", "写"),
        ("買", "买"), ("賣", "卖"), ("錢", "钱"), ("車", "车"), ("馬", "马"),
        ("鳥", "鸟"), ("魚", "鱼"), ("龍", "龙"), ("風", "风"), ("雲", "云"),
        ("氣", "气"), ("飛", "飞"), ("門", "门"), ("東", "东"), ("長", "长"),
        ("廣", "广"), ("華", "华"), ("興", "兴"), ("舉", "举"), ("愛", "爱"),
        ("樂", "乐"), ("歡", "欢"), ("迎", "迎"), ("運", "运"), ("遠", "远"),
        ("連", "连"), ("通", "通"), ("過", "过"), ("達", "达"), ("違", "违"),
        ("適", "适"), ("遲", "迟"), ("遷", "迁"), ("遺", "遗"), ("選", "选"),
        ("邊", "边"), ("邏", "逻"), ("鄰", "邻"), ("鄭", "郑"), ("醫", "医"),
        ("釋", "释"), ("鐘", "钟"), ("鐵", "铁"), ("銀", "银"), ("銅", "铜"),
        ("鋼", "钢"), ("錄", "录"), ("錯", "错"), ("鎮", "镇"), ("鏡", "镜"),
        ("鏈", "链"), ("鑰", "钥"), ("鑽", "钻"), ("陽", "阳"), ("陰", "阴"),
        ("階", "阶"), ("際", "际"), ("隨", "随"), ("隱", "隐"), ("雙", "双"),
        ("雜", "杂"), ("雞", "鸡"), ("離", "离"), ("難", "难"), ("電", "电"),
        ("靈", "灵"), ("靜", "静"), ("響", "响"), ("頁", "页"), ("頂", "顶"),
        ("項", "项"), ("順", "顺"), ("須", "须"), ("頭", "头"), ("頻", "频"),
        ("顆", "颗"), ("題", "题"), ("額", "额"), ("顏", "颜"), ("願", "愿"),
        ("類", "类"), ("顧", "顾"), ("顯", "显"), ("飯", "饭"), ("飲", "饮"),
        ("飾", "饰"), ("餅", "饼"), ("養", "养"), ("餐", "餐"), ("館", "馆"),
        ("驗", "验"), ("驚", "惊"), ("體", "体"), ("鮮", "鲜"), ("點", "点"),
        ("黨", "党"), ("齊", "齐"), ("齒", "齿"), ("齡", "龄"), ("龜", "龟"),
        ("瞭", "了"), ("裡", "里"), ("裏", "里"), ("臺", "台"), ("颱", "台"),
    ];
    for &(k, v) in PAIRS {
        stage1.entry(k.to_string()).or_insert_with(|| v.to_string());
    }
}

/// Applies greedy longest-match conversion using a lookup callback `lookup(substr) -> Option<&str>`.
pub fn greedy_convert<'a, F>(input: &str, max_key_chars: usize, lookup: F) -> String
where
    F: Fn(&str) -> Option<&'a str>,
{
    if input.is_empty() || max_key_chars == 0 {
        return input.to_string();
    }
    let char_offsets: Vec<usize> = input.char_indices().map(|(i, _)| i).collect();
    let n = char_offsets.len();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < n {
        let max_len = max_key_chars.min(n - i);
        let start_byte = char_offsets[i];
        let mut matched = false;
        for len in (1..=max_len).rev() {
            let end_byte = if i + len < n {
                char_offsets[i + len]
            } else {
                input.len()
            };
            if let Some(rep) = lookup(&input[start_byte..end_byte]) {
                out.push_str(rep);
                i += len;
                matched = true;
                break;
            }
        }
        if !matched {
            let end_byte = if i + 1 < n {
                char_offsets[i + 1]
            } else {
                input.len()
            };
            out.push_str(&input[start_byte..end_byte]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_greedy_opencc_t2s() {
        let mut map = BTreeMap::new();
        seed_builtin_fallback_tc2sc(&mut map);
        let converted = greedy_convert("台灣國語輸入法一目瞭然", 6, |k| {
            map.get(k).map(|s| s.as_str())
        });
        assert_eq!(converted, "台湾国语输入法一目了然");
    }

    #[test]
    fn test_opencc_identity_phrase_exception_preserved() {
        let mut map = BTreeMap::new();
        parse_opencc_dict_into("乾卦\t乾卦\n乾\t干\n與\t与\n", &mut map);
        let converted = greedy_convert("乾卦與乾坤", 4, |k| map.get(k).map(|s| s.as_str()));
        assert_eq!(converted, "乾卦与干坤");
    }
}
