//! `harness` — native reference runner for the SmartCantonese engine.
//!
//! It compiles the same upstream decoder modules as the wasm build and can load either the full
//! original `KeyKeyLexicon.klm` or the trimmed web lexicon. Because the decoder source is
//! unmodified, this is the closest available stand-in for the desktop binary on macOS; the Windows
//! TSF host path (session orchestration, punctuation and commit rules in `engine.rs`) is not
//! exercised.
//!
//! Usage:
//!   harness --klm <klm> --queries <file> [--scheme newyale|yale|sidneylau|eduhk|jyutping]
//!           [--candidate-limit N] [--repeat N] [--info]
//!           [--fuzzy] [--abbreviations] [--mixed]
//
// Without the three helper flags the composer runs with every romanisation helper off, which is
// the v1.1.3 baseline the reference fixture was first captured with.

use std::env;
use std::fs;
use std::process;

use keykey_smartcantonese_web::api::Engine;
use keykey_smartcantonese_web::cantonese::CantoneseScheme;

fn scheme_from_name(name: &str) -> CantoneseScheme {
    match name.to_ascii_lowercase().as_str() {
        "yale" => CantoneseScheme::Yale,
        "sidneylau" | "sidney-lau" | "sidney" | "lau" => CantoneseScheme::SidneyLau,
        "eduhk" | "ile" => CantoneseScheme::EduHK,
        "jyutping" | "lshk" | "jp" => CantoneseScheme::Jyutping,
        _ => CantoneseScheme::NewYale,
    }
}

fn main() {
    let mut klm_path = None;
    let mut queries_path = None;
    let mut scheme = CantoneseScheme::NewYale;
    let mut candidate_limit = 8usize;
    let mut repeat = 1usize;
    let mut info_only = false;
    let mut fuzzy = false;
    let mut abbreviations = false;
    let mut mixed = false;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--klm" => klm_path = args.next(),
            "--queries" => queries_path = args.next(),
            "--fuzzy" => fuzzy = true,
            "--abbreviations" => abbreviations = true,
            "--mixed" => mixed = true,
            "--scheme" => {
                scheme = scheme_from_name(&args.next().unwrap_or_else(|| {
                    eprintln!("--scheme needs a value");
                    process::exit(2);
                }))
            }
            "--candidate-limit" => {
                candidate_limit = args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
                    eprintln!("--candidate-limit needs a number");
                    process::exit(2);
                })
            }
            "--repeat" => {
                repeat = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| *n >= 1)
                    .unwrap_or_else(|| {
                        eprintln!("--repeat needs a positive number");
                        process::exit(2);
                    })
            }
            "--info" => info_only = true,
            other => {
                eprintln!("unknown argument: {other}");
                process::exit(2);
            }
        }
    }

    let Some(klm_path) = klm_path else {
        eprintln!("usage: harness --klm <klm> [--queries <file>] [--scheme <name>] [--info]");
        process::exit(2);
    };
    let bytes = fs::read(&klm_path).unwrap_or_else(|e| {
        eprintln!("cannot read {klm_path}: {e}");
        process::exit(1);
    });
    let engine = Engine::load(bytes).unwrap_or_else(|e| {
        eprintln!("cannot load lexicon: {e}");
        process::exit(1);
    });

    eprintln!(
        "loaded {} ({} bytes): version={} unigrams={} bigrams={}",
        klm_path,
        fs::metadata(&klm_path).map(|m| m.len()).unwrap_or(0),
        engine.version(),
        engine.unigram_count(),
        engine.bigram_count()
    );

    if info_only {
        println!(
            "{{\"version\":\"{}\",\"unigram_count\":{},\"bigram_count\":{}}}",
            engine.version(),
            engine.unigram_count(),
            engine.bigram_count()
        );
        return;
    }

    let Some(queries_path) = queries_path else {
        eprintln!("--queries is required unless --info is given");
        process::exit(2);
    };
    let text = fs::read_to_string(&queries_path).unwrap_or_else(|e| {
        eprintln!("cannot read {queries_path}: {e}");
        process::exit(1);
    });

    let mut nondeterministic = 0usize;
    for line in text.lines() {
        let query = line.trim();
        if query.is_empty() || query.starts_with('#') {
            continue;
        }
        let run = || engine.run_query_with(scheme, query, fuzzy, abbreviations, mixed);
        let first = run();
        if repeat > 1 {
            for _ in 1..repeat {
                let again = run();
                if again.text != first.text || again.candidates != first.candidates {
                    nondeterministic += 1;
                    eprintln!("NONDETERMINISTIC: {query}");
                    break;
                }
            }
        }
        println!("{}", first.to_json(query, candidate_limit));
    }
    if repeat > 1 {
        eprintln!("nondeterministic queries: {nondeterministic}");
    }
}
