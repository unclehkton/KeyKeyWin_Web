//! `weblex` — builds the KeyKeyWeb SmartCantonese lexicon from the upstream `KeyKeyLexicon.klm`.
//!
//! It reads the original KLM directly (no intermediate format, no Python), keeps **every** record in
//! the Cantonese namespaces (`@C:` `@CT:` `@CR:` `@CP:` `@CI:`) plus the Cantonese bigrams, and
//! writes a new `KKLM2026` file with the **upstream** KLM writer (`klm::build_klm_bytes`). No
//! pruning and no quantisation of the source: the `f32` scores keep their exact bit pattern.
//!
//! `--restore-ci-from <earlier.klm>` puts back the `@CI:` abbreviation groups that the earlier
//! upstream lexicon held and the newer one has trimmed, with the earlier file's exact bytes. The
//! site does not accept an abbreviation that stopped decoding, so the trim is undone here.
//!
//! `--verify` re-reads the original and the rebuilt file and proves the rebuild is a loss-free
//! subset: the same groups in the same order, the same entries with the same score bits, and the
//! same bigrams. The build exits non-zero if that proof fails.
//!
//! Usage:
//!   weblex --klm <KeyKeyLexicon.klm> --out <smartcantonese.klm> [--version <string>]
//!          [--with-newyale-cin] [--restore-ci-from <earlier.klm>] [--verify]

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::process;

use keykey_smartcantonese_web::klm::{build_klm_bytes, KlmBuildInput, LexiconStore};

const MAGIC: &[u8; 8] = b"KKLM2026";
const HEADER_SIZE: usize = 64;
const SECTION_COUNT: usize = 11;
const DIR_ENTRY_SIZE: usize = 16;
const DIR_END: usize = HEADER_SIZE + SECTION_COUNT * DIR_ENTRY_SIZE;

/// Namespaces the web build reads. `@C:` is the core word/unigram namespace; the other four are
/// the tone, reverse-lookup, phrase-tone and onset-anchor indexes. `@E:` is the upstream
/// English-to-Cantonese translation namespace used by the opt-in 英譯 layer.
const WEB_PREFIXES: [&str; 6] = ["@C:", "@CT:", "@CR:", "@CP:", "@CI:", "@E:"];

/// Cangjie tables the 混 (BlendedMixed) mode needs. The desktop release carries them inside the
/// KLM aux blob; the web build ships them as a lazily loaded sidecar so plain SmartCantonese does
/// not pay for them on first load.
const CANGJIE_CIN_IDS: [&str; 2] = ["Generic-cj-cin", "Generic-cj5-hk-cin"];

const SEC_STRING_ARENA: usize = 0;
const SEC_UNIGRAM_GROUPS: usize = 1;
const SEC_UNIGRAM_ENTRIES: usize = 2;
const SEC_BIGRAM_ENTRIES: usize = 3;

const EXPECTED_ELEM: [usize; SECTION_COUNT] = [1, 16, 16, 24, 12, 8, 12, 8, 12, 16, 1];

fn is_web(qstring: &str) -> bool {
    WEB_PREFIXES
        .iter()
        .any(|prefix| qstring.starts_with(prefix))
}

#[derive(Debug, Clone, Copy)]
struct Section {
    offset: usize,
    bytes: usize,
    records: usize,
}

/// A parsed KKLM2026 file. Only the sections this tool needs are kept.
struct Klm<'a> {
    data: &'a [u8],
    version: String,
    unigram_total: usize,
    sections: [Section; SECTION_COUNT],
}

fn u16_at(data: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(data[off..off + 2].try_into().expect("u16 in range"))
}

fn u32_at(data: &[u8], off: usize) -> u32 {
    u32::from_le_bytes(data[off..off + 4].try_into().expect("u32 in range"))
}

fn u64_at(data: &[u8], off: usize) -> u64 {
    u64::from_le_bytes(data[off..off + 8].try_into().expect("u64 in range"))
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

impl<'a> Klm<'a> {
    fn parse(data: &'a [u8], label: &str) -> Result<Klm<'a>, String> {
        if data.len() < DIR_END {
            return Err(format!("{label}: shorter than the KLM header"));
        }
        if &data[0..8] != MAGIC {
            return Err(format!("{label}: not a KKLM2026 file"));
        }
        let section_count = u32_at(data, 12) as usize;
        if section_count != SECTION_COUNT {
            return Err(format!(
                "{label}: section count {section_count} != {SECTION_COUNT}"
            ));
        }
        let total_bytes = u64_at(data, 16) as usize;
        if total_bytes != data.len() {
            return Err(format!(
                "{label}: header size {total_bytes} != file size {}",
                data.len()
            ));
        }
        let stored_checksum = u64_at(data, 24);
        let actual_checksum = fnv1a64(&data[32..]);
        if actual_checksum != stored_checksum {
            return Err(format!("{label}: KLM checksum mismatch"));
        }
        let ver_off = u32_at(data, 32) as usize;
        let ver_len = u32_at(data, 36) as usize;
        let unigram_total = u32_at(data, 40) as usize;
        let bigram_total = u32_at(data, 44) as usize;

        let mut sections = [Section {
            offset: 0,
            bytes: 0,
            records: 0,
        }; SECTION_COUNT];
        for (index, elem) in EXPECTED_ELEM.iter().enumerate() {
            let dir = HEADER_SIZE + index * DIR_ENTRY_SIZE;
            let offset = u32_at(data, dir) as usize;
            let bytes = u32_at(data, dir + 4) as usize;
            let records = u32_at(data, dir + 8) as usize;
            let stride = u32_at(data, dir + 12) as usize;
            if stride != *elem {
                return Err(format!(
                    "{label}: section {index} stride {stride} != {elem}"
                ));
            }
            if records * elem != bytes {
                return Err(format!("{label}: section {index} records*elem != bytes"));
            }
            if offset < DIR_END || offset + bytes > data.len() {
                return Err(format!("{label}: section {index} out of range"));
            }
            sections[index] = Section {
                offset,
                bytes,
                records,
            };
        }
        let arena = sections[SEC_STRING_ARENA];
        if ver_off + ver_len > arena.bytes {
            return Err(format!("{label}: version string out of the arena"));
        }
        let version = String::from_utf8(
            data[arena.offset + ver_off..arena.offset + ver_off + ver_len].to_vec(),
        )
        .map_err(|_| format!("{label}: version is not UTF-8"))?;
        if unigram_total != sections[SEC_UNIGRAM_ENTRIES].records {
            return Err(format!("{label}: unigram total != entry records"));
        }
        if bigram_total != sections[SEC_BIGRAM_ENTRIES].records {
            return Err(format!("{label}: bigram total != entry records"));
        }
        Ok(Klm {
            data,
            version,
            unigram_total,
            sections,
        })
    }

    fn arena(&self) -> &'a [u8] {
        let s = self.sections[SEC_STRING_ARENA];
        &self.data[s.offset..s.offset + s.bytes]
    }

    fn str_at(&self, off: usize, len: usize) -> Result<String, String> {
        let arena = self.arena();
        if off + len > arena.len() {
            return Err("string reference out of the arena".to_string());
        }
        String::from_utf8(arena[off..off + len].to_vec())
            .map_err(|_| "string is not UTF-8".to_string())
    }

    /// Unigram groups whose qstring is in a web namespace, in file order.
    fn web_unigrams(&self) -> Result<Vec<(String, Vec<(String, u32, u32)>)>, String> {
        let groups = self.sections[SEC_UNIGRAM_GROUPS];
        let entries = self.sections[SEC_UNIGRAM_ENTRIES];
        let mut out = Vec::new();
        let mut expected = 0usize;
        for index in 0..groups.records {
            let row = groups.offset + index * 16;
            let q_off = u32_at(self.data, row) as usize;
            let q_len = u16_at(self.data, row + 4) as usize;
            let count = u16_at(self.data, row + 6) as usize;
            let first = u32_at(self.data, row + 8) as usize;
            if first != expected {
                return Err(format!(
                    "unigram groups out of entry order at group {index}"
                ));
            }
            expected += count;
            let qstring = self.str_at(q_off, q_len)?;
            if !is_web(&qstring) {
                continue;
            }
            let mut values = Vec::with_capacity(count);
            for j in 0..count {
                let entry = entries.offset + (first + j) * 16;
                let v_off = u32_at(self.data, entry) as usize;
                let v_len = u16_at(self.data, entry + 4) as usize;
                let prob = u32_at(self.data, entry + 8);
                let backoff = u32_at(self.data, entry + 12);
                values.push((self.str_at(v_off, v_len)?, prob, backoff));
            }
            out.push((qstring, values));
        }
        if expected != self.unigram_total {
            return Err(format!(
                "unigram groups cover {expected} entries, header says {}",
                self.unigram_total
            ));
        }
        Ok(out)
    }

    /// Bigrams whose current qstring is in a web namespace, in file order.
    fn web_bigrams(&self) -> Result<Vec<(String, String, String, u32)>, String> {
        let s = self.sections[SEC_BIGRAM_ENTRIES];
        let mut out = Vec::new();
        for index in 0..s.records {
            let row = s.offset + index * 24;
            let p_off = u32_at(self.data, row) as usize;
            let p_len = u16_at(self.data, row + 4) as usize;
            let q_len = u16_at(self.data, row + 6) as usize;
            let q_off = u32_at(self.data, row + 8) as usize;
            let c_off = u32_at(self.data, row + 12) as usize;
            let c_len = u16_at(self.data, row + 16) as usize;
            let prob = u32_at(self.data, row + 20);
            let curr_q = self.str_at(q_off, q_len)?;
            if !is_web(&curr_q) {
                continue;
            }
            out.push((
                self.str_at(p_off, p_len)?,
                curr_q,
                self.str_at(c_off, c_len)?,
                prob,
            ));
        }
        Ok(out)
    }
}

/// Pulls the `Generic-NewYale-cin` single-character table out of the original KLM's aux blob so the
/// NewYale scheme keeps its desktop candidate list.
fn system_cin(
    original: &[u8],
    id: &str,
) -> Result<keykey_smartcantonese_web::cin::CinTable, String> {
    let store = LexiconStore::from_owned_bytes(original.to_vec())?;
    let table = store
        .system_cin(id)
        .ok_or_else(|| format!("source has no {id} table"))?;
    Ok((*table).clone())
}

fn fail(message: &str) -> ! {
    eprintln!("weblex: {message}");
    process::exit(1);
}

fn main() {
    let mut klm_path = None;
    let mut out_path = None;
    let mut version = String::from("keykeyweb-phase2");
    let mut with_newyale_cin = false;
    let mut with_cangjie_cins = false;
    let mut cins_only = false;
    let mut english_json = None;
    // An earlier upstream lexicon whose `@CI:` abbreviation groups are put back when the newer
    // one has trimmed them (see `restore_trimmed_ci`).
    let mut restore_ci_from = None;
    let mut verify = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--klm" => klm_path = args.next(),
            "--out" => out_path = args.next(),
            "--version" => version = args.next().unwrap_or(version),
            "--with-newyale-cin" => with_newyale_cin = true,
            "--with-cangjie-cins" => with_cangjie_cins = true,
            "--cins-only" => cins_only = true,
            "--english-json" => english_json = args.next(),
            "--restore-ci-from" => restore_ci_from = args.next(),
            "--verify" => verify = true,
            other => fail(&format!("unknown argument: {other}")),
        }
    }
    let (Some(klm_path), Some(out_path)) = (klm_path, out_path) else {
        fail("usage: weblex --klm <in.klm> --out <out.klm> [--version <string>] [--with-newyale-cin] [--with-cangjie-cins] [--cins-only] [--english-json <path>] [--restore-ci-from <old.klm>] [--verify]");
    };

    let original =
        fs::read(&klm_path).unwrap_or_else(|e| fail(&format!("cannot read {klm_path}: {e}")));
    let parsed = Klm::parse(&original, &klm_path).unwrap_or_else(|e| fail(&e));

    let (unigrams, mut build_unigrams, unigram_entries, bigrams, build_bigrams) = if cins_only {
        (Vec::new(), BTreeMap::new(), 0usize, Vec::new(), Vec::new())
    } else {
        let unigrams = parsed
            .web_unigrams()
            .unwrap_or_else(|e| fail(&format!("{klm_path}: {e}")));
        let mut build_unigrams: BTreeMap<String, Vec<(String, f32, f32)>> = BTreeMap::new();
        let mut unigram_entries = 0usize;
        for (qstring, values) in &unigrams {
            unigram_entries += values.len();
            build_unigrams.insert(
                qstring.clone(),
                values
                    .iter()
                    .map(|(value, prob, backoff)| {
                        (
                            value.clone(),
                            f32::from_bits(*prob),
                            f32::from_bits(*backoff),
                        )
                    })
                    .collect(),
            );
        }
        let bigrams = parsed
            .web_bigrams()
            .unwrap_or_else(|e| fail(&format!("{klm_path}: {e}")));
        let build_bigrams: Vec<(String, String, String, f32)> = bigrams
            .iter()
            .map(|(prev, curr_q, curr_v, prob)| {
                (
                    prev.clone(),
                    curr_q.clone(),
                    curr_v.clone(),
                    f32::from_bits(*prob),
                )
            })
            .collect();
        (
            unigrams,
            build_unigrams,
            unigram_entries,
            bigrams,
            build_bigrams,
        )
    };

    let restored_ci = match (&restore_ci_from, cins_only) {
        (Some(path), false) => {
            let groups = restore_trimmed_ci(path, &build_unigrams)
                .unwrap_or_else(|e| fail(&format!("cannot restore @CI: groups: {e}")));
            for (qstring, values) in &groups {
                build_unigrams.insert(
                    qstring.clone(),
                    values
                        .iter()
                        .map(|(value, prob, backoff)| {
                            (value.clone(), f32::from_bits(*prob), f32::from_bits(*backoff))
                        })
                        .collect(),
                );
            }
            eprintln!(
                "restored {} trimmed @CI: groups from {path}",
                groups.len()
            );
            groups
        }
        _ => Vec::new(),
    };

    let mut system_cins = Vec::new();
    if with_newyale_cin {
        let table = system_cin(&original, "Generic-NewYale-cin")
            .unwrap_or_else(|e| fail(&format!("{klm_path}: {e}")));
        eprintln!(
            "keeping Generic-NewYale-cin: {} keys, {} entries",
            table.entries.len(),
            table.entries.values().map(|v| v.len()).sum::<usize>()
        );
        system_cins.push(table);
    }
    if with_cangjie_cins {
        for id in CANGJIE_CIN_IDS {
            let table =
                system_cin(&original, id).unwrap_or_else(|e| fail(&format!("{klm_path}: {e}")));
            eprintln!(
                "keeping {id}: {} keys, {} entries",
                table.entries.len(),
                table.entries.values().map(|v| v.len()).sum::<usize>()
            );
            system_cins.push(table);
        }
    }

    if let Some(path) = english_json {
        let unigrams = parsed
            .web_unigrams()
            .unwrap_or_else(|e| fail(&format!("{klm_path}: {e}")));
        let mut body = String::new();
        let mut words = 0usize;
        for (qstring, values) in &unigrams {
            let Some(word) = qstring.strip_prefix("@E:") else {
                continue;
            };
            if word.is_empty() || values.is_empty() {
                continue;
            }
            if words > 0 {
                body.push(',');
            }
            words += 1;
            body.push('"');
            body.push_str(&keykey_smartcantonese_web::api::json_escape(word));
            body.push_str("\":[");
            for (index, (value, _, _)) in values.iter().enumerate() {
                if index > 0 {
                    body.push(',');
                }
                body.push('"');
                body.push_str(&keykey_smartcantonese_web::api::json_escape(value));
                body.push('"');
            }
            body.push(']');
        }
        let json = format!("{{\"words\":{words},\"map\":{{{body}}}}}\n");
        fs::write(&path, json).unwrap_or_else(|e| fail(&format!("cannot write {path}: {e}")));
        eprintln!("wrote {path}: {words} English words");
    }

    let input = KlmBuildInput {
        version: version.clone(),
        unigrams: build_unigrams,
        bigrams: build_bigrams,
        bpmf_fwd: BTreeMap::new(),
        bpmf_rev: BTreeMap::new(),
        assoc: BTreeMap::new(),
        tc2sc_stage0: BTreeMap::new(),
        tc2sc_stage1: BTreeMap::new(),
        system_cins,
        canned_messages_xml: String::new(),
    };

    let bytes = build_klm_bytes(&input).unwrap_or_else(|e| fail(&format!("build failed: {e}")));
    fs::write(&out_path, &bytes).unwrap_or_else(|e| fail(&format!("cannot write {out_path}: {e}")));

    eprintln!(
        "source {}: version={} unigrams={} groups={} bigrams={}",
        klm_path,
        parsed.version,
        unigram_entries,
        unigrams.len(),
        bigrams.len()
    );
    println!("wrote {out_path}: {} bytes", bytes.len());

    if verify {
        let rebuilt = fs::read(&out_path).unwrap_or_else(|e| fail(&format!("cannot re-read: {e}")));
        let rebuilt = Klm::parse(&rebuilt, &out_path).unwrap_or_else(|e| fail(&e));
        if cins_only {
            let store = LexiconStore::from_owned_bytes(original.clone())
                .unwrap_or_else(|e| fail(&format!("cannot read source: {e}")));
            let rebuilt_store = LexiconStore::from_owned_bytes(rebuilt.data.to_vec())
                .unwrap_or_else(|e| fail(&format!("cannot read rebuilt: {e}")));
            for id in CANGJIE_CIN_IDS {
                let Some(alive) = store.system_cin(id) else {
                    fail(&format!("source lost {id}"));
                };
                let Some(copy) = rebuilt_store.system_cin(id) else {
                    fail(&format!("rebuilt lost {id}"));
                };
                if alive.entries != copy.entries || alive.keynames != copy.keynames {
                    fail(&format!("{id} changed during rebuild"));
                }
            }
            eprintln!("verify: CANGJIE SIDECAR intact");
        } else {
            match verify_subset(&parsed, &rebuilt, &restored_ci) {
                Ok(summary) => eprintln!("verify: {summary}"),
                Err(message) => fail(&format!("verify failed: {message}")),
            }
        }
    }
}

/// The `@CI:` groups of an earlier upstream lexicon that the newer one no longer holds, in the
/// earlier file's order and with its exact score bits. Upstream v1.2.0 trims the low-frequency
/// tail of the abbreviation index to shrink its installer; this build keeps every abbreviation
/// that an earlier release could decode, because the site's rule is no accuracy pruning.
///
/// A trimmed key is left out when the newer lexicon holds another `@CI:` key that differs from it
/// only in letter case. A typist cannot tell the two apart (the page feeds lowercase letters), so
/// restoring the trimmed one would compete with the phrase upstream chose to keep.
fn restore_trimmed_ci(
    path: &str,
    kept: &BTreeMap<String, Vec<(String, f32, f32)>>,
) -> Result<Vec<(String, Vec<(String, u32, u32)>)>, String> {
    let bytes = fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let earlier = Klm::parse(&bytes, path)?;
    let kept_spelling: std::collections::HashSet<String> = kept
        .keys()
        .filter(|qstring| qstring.starts_with("@CI:"))
        .map(|qstring| qstring.to_ascii_lowercase())
        .collect();
    Ok(earlier
        .web_unigrams()?
        .into_iter()
        .filter(|(qstring, _)| {
            qstring.starts_with("@CI:")
                && !kept.contains_key(qstring)
                && !kept_spelling.contains(&qstring.to_ascii_lowercase())
        })
        .collect())
}

/// Proves the rebuilt lexicon is a loss-free subset of the original for the Cantonese namespaces,
/// plus the restored `@CI:` groups of the earlier lexicon, each with its exact score bits.
fn verify_subset(
    original: &Klm<'_>,
    rebuilt: &Klm<'_>,
    restored: &[(String, Vec<(String, u32, u32)>)],
) -> Result<String, String> {
    let orig_uni = original
        .web_unigrams()
        .map_err(|e| format!("original unigrams: {e}"))?;
    let mut expected: BTreeMap<&str, &[(String, u32, u32)]> = BTreeMap::new();
    for (qstring, values) in &orig_uni {
        expected.insert(qstring.as_str(), values.as_slice());
    }
    for (qstring, values) in restored {
        if expected.insert(qstring.as_str(), values.as_slice()).is_some() {
            return Err(format!("{qstring:?} is restored although the source still holds it"));
        }
    }
    let new_uni = rebuilt
        .web_unigrams()
        .map_err(|e| format!("rebuilt unigrams: {e}"))?;
    if expected.len() != new_uni.len() {
        return Err(format!(
            "group count {} -> {}",
            expected.len(),
            new_uni.len()
        ));
    }
    let mut entries = 0usize;
    for ((orig_q, orig_values), (new_q, new_values)) in expected.iter().zip(new_uni.iter()) {
        if *orig_q != new_q {
            return Err(format!("group order changed: {orig_q:?} -> {new_q:?}"));
        }
        if orig_values.len() != new_values.len() {
            return Err(format!("{orig_q:?}: entry count changed"));
        }
        for (index, ((ov, op, ob), (nv, np, nb))) in orig_values
            .iter()
            .zip(new_values.iter())
            .enumerate()
        {
            if ov != nv || op != np || ob != nb {
                return Err(format!(
                    "{orig_q:?}[{index}]: entry or score bit pattern changed"
                ));
            }
        }
        entries += orig_values.len();
    }

    let mut orig_bi = original
        .web_bigrams()
        .map_err(|e| format!("original bigrams: {e}"))?;
    let mut new_bi = rebuilt
        .web_bigrams()
        .map_err(|e| format!("rebuilt bigrams: {e}"))?;
    orig_bi.sort();
    new_bi.sort();
    if orig_bi != new_bi {
        let missing = orig_bi.iter().filter(|b| !new_bi.contains(b)).count();
        let added = new_bi.iter().filter(|b| !orig_bi.contains(b)).count();
        return Err(format!(
            "bigrams differ: original {} rebuilt {} (missing {missing}, added {added})",
            orig_bi.len(),
            new_bi.len()
        ));
    }

    Ok(format!(
        "BIT-EXACT SUBSET: groups={} entries={} bigrams={} restored_ci_groups={}",
        expected.len(),
        entries,
        orig_bi.len(),
        restored.len()
    ))
}
