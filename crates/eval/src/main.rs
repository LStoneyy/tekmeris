//! CLI for the evidence eval: `generate` renders the sample corpus to
//! PDFs, `run` sends the ten questions through the real chat pipeline
//! and reports how many answers cite the right passage.

use std::path::PathBuf;

use tekmeris_eval::runner::EvalConfig;

/// Directory this crate's manifest lives in, used to find `eval/` next
/// to the workspace root regardless of the caller's working directory.
fn workspace_eval_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("eval")
}

fn print_usage() {
    eprintln!(
        "Verwendung:\n  tekmeris-eval generate\n  tekmeris-eval run --base-url <url> --model <name> [--api-key <k>] [--fast-model <name>] [--data-dir <dir>] [--mode research] [--min-pass 8] [--json <pfad>] [--embedding-model <name>] [--embedding-url <url>] [--no-local-models]"
    );
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let mut args = std::env::args().skip(1);
    let command = match args.next() {
        Some(c) => c,
        None => {
            print_usage();
            std::process::exit(2);
        }
    };

    let exit_code = match command.as_str() {
        "generate" => run_generate(),
        "run" => run_run(args.collect()),
        _ => {
            print_usage();
            2
        }
    };
    std::process::exit(exit_code);
}

fn run_generate() -> i32 {
    let eval_dir = workspace_eval_dir();
    let corpus_dir = eval_dir.join("corpus");
    let pdfs_dir = eval_dir.join("pdfs");
    match tekmeris_eval::pdf::generate_all(&corpus_dir, &pdfs_dir) {
        Ok(paths) => {
            for path in &paths {
                println!("geschrieben: {}", path.display());
            }
            0
        }
        Err(err) => {
            eprintln!("Fehler: {err}");
            1
        }
    }
}

#[derive(Debug)]
struct RunArgs {
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    fast_model: Option<String>,
    data_dir: Option<PathBuf>,
    mode: String,
    min_pass: usize,
    json: Option<PathBuf>,
    embedding_model: Option<String>,
    embedding_url: Option<String>,
}

fn parse_run_args(args: Vec<String>) -> Result<RunArgs, String> {
    let mut parsed = RunArgs {
        base_url: None,
        model: None,
        api_key: None,
        fast_model: None,
        data_dir: None,
        mode: "research".to_string(),
        min_pass: 8,
        json: None,
        embedding_model: None,
        embedding_url: None,
    };

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| {
            iter.next()
                .ok_or_else(|| format!("{name} erwartet einen Wert"))
        };
        match arg.as_str() {
            "--base-url" => parsed.base_url = Some(value("--base-url")?),
            "--model" => parsed.model = Some(value("--model")?),
            "--api-key" => parsed.api_key = Some(value("--api-key")?),
            "--fast-model" => parsed.fast_model = Some(value("--fast-model")?),
            "--data-dir" => parsed.data_dir = Some(PathBuf::from(value("--data-dir")?)),
            "--mode" => parsed.mode = value("--mode")?,
            "--min-pass" => {
                let raw = value("--min-pass")?;
                parsed.min_pass = raw
                    .parse()
                    .map_err(|_| format!("--min-pass braucht eine Zahl, bekam {raw:?}"))?;
            }
            "--json" => parsed.json = Some(PathBuf::from(value("--json")?)),
            "--embedding-model" => parsed.embedding_model = Some(value("--embedding-model")?),
            "--embedding-url" => parsed.embedding_url = Some(value("--embedding-url")?),
            // Accepted for backwards compatibility with existing
            // invocations; the eval tool never uses the bundled ONNX
            // models anymore, so there is nothing left for this to do.
            "--no-local-models" => {}
            other => return Err(format!("unbekannte Option: {other}")),
        }
    }

    if parsed.base_url.is_none() {
        return Err("--base-url ist erforderlich".to_string());
    }
    if parsed.model.is_none() {
        return Err("--model ist erforderlich".to_string());
    }
    Ok(parsed)
}

fn run_run(args: Vec<String>) -> i32 {
    let parsed = match parse_run_args(args) {
        Ok(p) => p,
        Err(message) => {
            eprintln!("Fehler: {message}");
            print_usage();
            return 2;
        }
    };

    let eval_dir = workspace_eval_dir();
    let config = EvalConfig {
        base_url: parsed.base_url.unwrap(),
        model: parsed.model.unwrap(),
        api_key: parsed.api_key,
        fast_model: parsed.fast_model,
        data_dir: parsed.data_dir,
        mode: parsed.mode,
        min_pass: parsed.min_pass,
        json_report: parsed.json.clone(),
        embedding_model: parsed.embedding_model,
        embedding_url: parsed.embedding_url,
        corpus_pdfs_dir: eval_dir.join("pdfs"),
        questions_path: eval_dir.join("questions.json"),
    };
    let min_pass = config.min_pass;
    let json_report = parsed.json;

    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("Fehler: konnte keine Laufzeit starten: {err}");
            return 1;
        }
    };

    let report = match runtime.block_on(tekmeris_eval::runner::run(config)) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("Fehler: {err}");
            return 1;
        }
    };

    print_report(&report);

    if let Some(path) = json_report {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => {
                if let Err(err) = std::fs::write(&path, text) {
                    eprintln!("Fehler: konnte Bericht nicht schreiben: {err}");
                }
            }
            Err(err) => eprintln!("Fehler: konnte Bericht nicht serialisieren: {err}"),
        }
    }

    if report.passed >= min_pass {
        0
    } else {
        1
    }
}

fn print_report(report: &tekmeris_eval::scoring::Report) {
    println!(
        "{:<5} {:<6} {:<12} {:<18} {:<10} {:<20} {:>8}",
        "id", "pass", "citation_ok", "citation_in_range", "answer_ok", "zitierte Seiten", "sek."
    );
    for result in &report.results {
        let pages: Vec<String> = result
            .cited_pages
            .iter()
            .map(|p| match (p.page_from, p.page_to) {
                (Some(from), Some(to)) if from != to => {
                    format!("{}:{from}-{to}", p.source_title)
                }
                (Some(from), _) => format!("{}:{from}", p.source_title),
                _ => p.source_title.clone(),
            })
            .collect();
        println!(
            "{:<5} {:<6} {:<12} {:<18} {:<10} {:<20} {:>8.1}",
            result.id,
            if result.pass { "ok" } else { "fehlt" },
            result.citation_ok,
            result.citation_page_in_range,
            result.answer_ok,
            pages.join(", "),
            result.duration_ms as f64 / 1000.0,
        );
        if let Some(error) = &result.error {
            println!("      Fehler: {error}");
        }
    }
    println!("{} von {} bestanden", report.passed, report.total);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn requires_base_url_and_model() {
        let err = parse_run_args(args(&["--model", "m"])).unwrap_err();
        assert!(err.contains("--base-url"));

        let err = parse_run_args(args(&["--base-url", "http://x"])).unwrap_err();
        assert!(err.contains("--model"));
    }

    #[test]
    fn embedding_model_and_url_are_optional_and_independent() {
        let parsed = parse_run_args(args(&["--base-url", "http://x", "--model", "m"])).unwrap();
        assert_eq!(parsed.embedding_model, None);
        assert_eq!(parsed.embedding_url, None);

        let parsed = parse_run_args(args(&[
            "--base-url",
            "http://x",
            "--model",
            "m",
            "--embedding-model",
            "bge-m3",
            "--embedding-url",
            "http://embed.invalid/v1",
        ]))
        .unwrap();
        assert_eq!(parsed.embedding_model.as_deref(), Some("bge-m3"));
        assert_eq!(
            parsed.embedding_url.as_deref(),
            Some("http://embed.invalid/v1")
        );
    }

    #[test]
    fn no_local_models_is_accepted_as_a_no_op_alias() {
        let parsed = parse_run_args(args(&[
            "--base-url",
            "http://x",
            "--model",
            "m",
            "--no-local-models",
        ]))
        .unwrap();
        assert_eq!(parsed.embedding_model, None);
    }

    #[test]
    fn unknown_option_is_rejected() {
        let err = parse_run_args(args(&["--base-url", "http://x", "--model", "m", "--bogus"]))
            .unwrap_err();
        assert!(err.contains("--bogus"));
    }
}
