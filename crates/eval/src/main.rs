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
        "Verwendung:\n  tekmeris-eval generate\n  tekmeris-eval run --base-url <url> --model <name> [--api-key <k>] [--fast-model <name>] [--data-dir <dir>] [--mode research] [--min-pass 8] [--json <pfad>] [--no-local-models]"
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

struct RunArgs {
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    fast_model: Option<String>,
    data_dir: Option<PathBuf>,
    mode: String,
    min_pass: usize,
    json: Option<PathBuf>,
    no_local_models: bool,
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
        no_local_models: false,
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
            "--no-local-models" => parsed.no_local_models = true,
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
        no_local_models: parsed.no_local_models,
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
