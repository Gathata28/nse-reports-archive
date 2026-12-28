use crate::engine::{REPORT_FIELDS, ReportRecord, classify_frequency, deduplicate, infer_year};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
pub struct ImportConfig {
    pub issuer: String,
    pub ticker: String,
    pub source_page: String,
    pub input_csv: PathBuf,
    pub output_csv: PathBuf,
    #[serde(default = "default_tier")]
    pub source_tier: String,
}

fn default_tier() -> String {
    "Issuer website".into()
}

fn field<'a>(row: &'a HashMap<String, String>, names: &[&str]) -> &'a str {
    names
        .iter()
        .find_map(|name| row.get(*name).map(String::as_str))
        .unwrap_or("")
        .trim()
}

pub fn normalize(
    source: impl IntoIterator<Item = HashMap<String, String>>,
    issuer: &str,
    ticker: &str,
    source_page: &str,
    source_tier: &str,
) -> Vec<ReportRecord> {
    let rows = source.into_iter().map(|row| {
        let title = field(
            &row,
            &["title", "document_title", "webpage_title", "page_title"],
        );
        let url = field(&row, &["download_url", "direct_url", "url"]);
        let frequency = field(&row, &["report_frequency"]);
        let frequency = match frequency {
            "Annual / full-year"
            | "Semi-annual / half-year"
            | "Quarterly"
            | "Periodic results material" => frequency,
            _ => classify_frequency(title, url),
        };
        let subtype = field(&row, &["document_subtype"]);
        ReportRecord {
            issuer: issuer.into(),
            ticker: ticker.into(),
            report_frequency: frequency.into(),
            document_subtype: if subtype.is_empty() {
                if frequency == "Annual / full-year" {
                    "Annual report"
                } else {
                    "Financial results / statements"
                }
                .into()
            } else {
                subtype.into()
            },
            report_year_label: {
                let year = field(&row, &["report_year_label"]);
                if year.is_empty() {
                    infer_year(title, url)
                } else {
                    year.into()
                }
            },
            webpage_title: {
                let value = field(&row, &["webpage_title", "page_title"]);
                if value.is_empty() && title.is_empty() {
                    "NORP source page".into()
                } else if value.is_empty() {
                    title.into()
                } else {
                    value.into()
                }
            },
            source_page_url: {
                let page = field(&row, &["source_page", "source_page_url"]);
                if page.is_empty() {
                    source_page.into()
                } else {
                    page.into()
                }
            },
            download_url: url.into(),
            http_status: {
                let value = field(&row, &["http_status"]);
                if value.is_empty() {
                    "linked from source page".into()
                } else {
                    value.into()
                }
            },
            content_type: {
                let value = field(&row, &["content_type"]);
                if value.is_empty() {
                    "application/pdf (inferred from URL)".into()
                } else {
                    value.into()
                }
            },
            source_tier: source_tier.into(),
            ..Default::default()
        }
    });
    deduplicate(rows)
}

pub fn read_csv(path: &Path) -> Result<Vec<HashMap<String, String>>> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .from_path(path)
        .with_context(|| format!("opening CSV {}", path.display()))?;
    let headers = reader
        .headers()?
        .iter()
        .map(|header| header.trim_start_matches('\u{feff}').to_owned())
        .collect::<csv::StringRecord>();
    reader
        .records()
        .enumerate()
        .map(|(index, record)| {
            let record =
                record.with_context(|| format!("reading {} row {}", path.display(), index + 2))?;
            Ok(headers
                .iter()
                .zip(record.iter())
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect())
        })
        .collect()
}

pub fn read_index(path: &Path) -> Result<Vec<ReportRecord>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_path(path)?;
    reader
        .deserialize()
        .enumerate()
        .map(|(index, row)| {
            row.with_context(|| format!("invalid canonical index row {}", index + 2))
        })
        .collect()
}

pub fn write_index(path: &Path, rows: &[ReportRecord]) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut writer = csv::WriterBuilder::new()
        .has_headers(false)
        .from_path(path)?;
    writer.write_record(REPORT_FIELDS)?;
    for (index, row) in rows.iter().enumerate() {
        writer.write_record([
            format!("NSE-{:05}", index + 1),
            row.issuer.clone(),
            row.ticker.clone(),
            row.report_frequency.clone(),
            row.document_subtype.clone(),
            row.report_year_label.clone(),
            row.webpage_title.clone(),
            row.source_page_url.clone(),
            row.download_url.clone(),
            row.http_status.clone(),
            row.content_type.clone(),
            row.source_tier.clone(),
        ])?;
    }
    writer.flush()?;
    Ok(())
}

pub fn run_config(config_path: &Path, dry_run: bool) -> Result<usize> {
    let config: ImportConfig = serde_json::from_slice(
        &fs::read(config_path)
            .with_context(|| format!("reading config {}", config_path.display()))?,
    )
    .context("parsing importer config JSON")?;
    if config.issuer.trim().is_empty()
        || config.ticker.trim().is_empty()
        || config.source_page.trim().is_empty()
    {
        bail!("config must include non-empty issuer, ticker, and source_page fields");
    }
    let root = config_path.parent().unwrap_or_else(|| Path::new("."));
    let input = root.join(&config.input_csv);
    let output = root.join(&config.output_csv);
    let normalized = normalize(
        read_csv(&input)?,
        &config.issuer,
        &config.ticker,
        &config.source_page,
        &config.source_tier,
    );
    let existing = read_index(&output)?;
    let mut merged = existing;
    let mut seen: std::collections::HashSet<String> =
        merged.iter().map(|row| row.download_url.clone()).collect();
    merged.extend(
        normalized
            .into_iter()
            .filter(|row| seen.insert(row.download_url.clone())),
    );
    if !dry_run {
        write_index(&output, &merged)?;
    }
    Ok(merged.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_aliases_and_keeps_canonical_labels() {
        let row = HashMap::from([
            ("title".into(), "Q3 Results 2025".into()),
            ("direct_url".into(), "https://example.test/q3.pdf".into()),
            (
                "source_page_url".into(),
                "https://example.test/results".into(),
            ),
        ]);
        let records = normalize(
            [row],
            "Example PLC",
            "EXM",
            "https://fallback.test",
            "Issuer website",
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].report_frequency, "Quarterly");
        assert_eq!(records[0].report_year_label, "2025");
        assert_eq!(records[0].source_page_url, "https://example.test/results");
    }

    #[test]
    fn reads_source_csv_with_utf8_bom() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.csv");
        fs::write(
            &path,
            "\u{feff}title,direct_url\nQ3 Results 2025,https://example.test/q3.pdf\n",
        )
        .unwrap();
        let records = normalize(
            read_csv(&path).unwrap(),
            "Example PLC",
            "EXM",
            "https://example.test",
            "Issuer website",
        );
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].report_frequency, "Quarterly");
    }
}
