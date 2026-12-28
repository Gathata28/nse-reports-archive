use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use norp::{
    bundle, database,
    downloader::{self, Filters},
    extraction, importer,
};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "norp",
    version,
    about = "Source-verifiable NSE report archive tools"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Normalize source CSV rows into the canonical NORP report index.
    Import {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        dry_run: bool,
    },
    /// Select catalog reports and download public PDFs with checksums.
    Download(DownloadArgs),
    /// Extract PDF text, using OCR only when the text layer is insufficient.
    ExtractPdfs {
        #[arg(long)]
        input_dir: PathBuf,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long, default_value_t = 80)]
        minimum_chars: usize,
    },
    /// Summarize download and extraction manifests as Markdown.
    BundleReport {
        #[arg(long)]
        download_manifest: PathBuf,
        #[arg(long)]
        extraction_manifest: Option<PathBuf>,
        #[arg(long)]
        output: PathBuf,
        #[arg(long, default_value = "NORP Bundle Status")]
        title: String,
    },
    /// Check SQLite integrity, foreign keys, core counts, and expected views.
    DbCheck {
        #[arg(long, default_value = "data/indexes/nse_reports_archive.sqlite")]
        database: PathBuf,
    },
    /// Validate the shape and required provenance fields of a canonical CSV.
    ValidateIndex {
        #[arg(long)]
        input: PathBuf,
    },
}

#[derive(Debug, Args)]
struct DownloadArgs {
    #[arg(long, default_value = "data/indexes/nse_reports_archive.sqlite")]
    database: PathBuf,
    #[arg(long)]
    output_dir: PathBuf,
    #[arg(long)]
    manifest: Option<PathBuf>,
    #[arg(long)]
    csv_manifest: Option<PathBuf>,
    #[arg(long)]
    zip: Option<PathBuf>,
    #[arg(long = "sector")]
    sectors: Vec<String>,
    #[arg(long = "ticker")]
    tickers: Vec<String>,
    #[arg(long = "company")]
    companies: Vec<String>,
    #[arg(long)]
    year_from: Option<i32>,
    #[arg(long)]
    year_to: Option<i32>,
    #[arg(long = "frequency")]
    frequencies: Vec<String>,
    #[arg(long = "subtype")]
    subtypes: Vec<String>,
    #[arg(long)]
    limit: Option<usize>,
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    force: bool,
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Import { config, dry_run } => {
            let count = importer::run_config(&config, dry_run)?;
            println!(
                "{}",
                serde_json::json!({
                    "rows": count,
                    "config": config,
                    "dry_run": dry_run,
                })
            );
        }
        Command::Download(args) => run_download(args)?,
        Command::ExtractPdfs {
            input_dir,
            manifest,
            minimum_chars,
        } => {
            let (results, manifest) =
                extraction::extract_directory(&input_dir, manifest.as_deref(), minimum_chars)?;
            let failures = results
                .iter()
                .filter(|row| row.extraction_status != "extracted")
                .count();
            println!(
                "{}",
                serde_json::json!({
                    "selected": results.len(),
                    "failed": failures,
                    "manifest": manifest,
                })
            );
            if failures > 0 {
                bail!("{failures} PDF extraction(s) failed; see manifest");
            }
        }
        Command::BundleReport {
            download_manifest,
            extraction_manifest,
            output,
            title,
        } => {
            let (downloads, extractions) = bundle::write_report(
                &download_manifest,
                extraction_manifest.as_deref(),
                &output,
                &title,
            )?;
            println!(
                "{}",
                serde_json::json!({
                    "download_rows": downloads,
                    "extraction_rows": extractions,
                    "output": output,
                })
            );
        }
        Command::DbCheck { database: path } => {
            let report = database::inspect(&path)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if report.integrity != "ok"
                || report.foreign_key_violations > 0
                || !report.required_views_missing.is_empty()
            {
                bail!("database integrity or schema checks failed");
            }
        }
        Command::ValidateIndex { input } => {
            let rows = importer::read_index(&input)?;
            let invalid = rows
                .iter()
                .enumerate()
                .filter_map(|(index, row)| {
                    let mut missing = Vec::new();
                    if row.issuer.trim().is_empty() {
                        missing.push("issuer");
                    }
                    if row.ticker.trim().is_empty() {
                        missing.push("ticker");
                    }
                    if row.source_page_url.trim().is_empty() {
                        missing.push("source_page_url");
                    }
                    if row.download_url.trim().is_empty() {
                        missing.push("download_url");
                    }
                    let mut issues = Vec::new();
                    if !missing.is_empty() {
                        issues.push(format!("missing {}", missing.join(", ")));
                    }
                    for (field, value) in [
                        ("source_page_url", row.source_page_url.as_str()),
                        ("download_url", row.download_url.as_str()),
                    ] {
                        if !value.trim().is_empty()
                            && norp::engine::validate_http_url(value).is_err()
                        {
                            issues.push(format!("{field} is not an absolute HTTP(S) URL"));
                        }
                    }
                    (!issues.is_empty()).then(|| format!("row {} {}", index + 2, issues.join("; ")))
                })
                .collect::<Vec<_>>();
            println!(
                "{}",
                serde_json::json!({
                    "rows": rows.len(),
                    "invalid_rows": invalid,
                })
            );
            if !invalid.is_empty() {
                bail!("{} index row(s) missing required fields", invalid.len());
            }
        }
    }
    Ok(())
}

fn run_download(args: DownloadArgs) -> Result<()> {
    if args
        .year_from
        .zip(args.year_to)
        .is_some_and(|(from, to)| from > to)
    {
        bail!("--year-from cannot be greater than --year-to");
    }
    let filters = Filters {
        sectors: args.sectors,
        tickers: args.tickers,
        companies: args.companies,
        year_from: args.year_from,
        year_to: args.year_to,
        frequencies: args.frequencies,
        subtypes: args.subtypes,
        limit: args.limit,
    };
    let rows = downloader::select_reports(&args.database, &filters)
        .with_context(|| format!("selecting catalog rows from {}", args.database.display()))?;
    if args.dry_run {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    let results = downloader::run_downloads(&rows, &args.output_dir, args.force)?;
    let manifest = args
        .manifest
        .unwrap_or_else(|| args.output_dir.join("download_manifest.jsonl"));
    downloader::write_manifest(&manifest, &results)?;
    if let Some(path) = args.csv_manifest.as_deref() {
        downloader::write_csv(path, &results)?;
    }
    if let Some(path) = args.zip.as_deref() {
        downloader::make_zip(&args.output_dir, path)?;
    }
    let mut counts = std::collections::BTreeMap::new();
    for row in &results {
        *counts.entry(row.status.as_str()).or_insert(0_usize) += 1;
    }
    println!(
        "{}",
        serde_json::json!({
            "selected": rows.len(),
            "results": counts,
            "manifest": manifest,
            "output_dir": args.output_dir,
        })
    );
    Ok(())
}
