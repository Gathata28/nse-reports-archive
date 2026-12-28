use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub fn read_jsonl(path: Option<&Path>) -> Result<Vec<Value>> {
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    if !path.is_file() {
        bail!(
            "manifest does not exist or is not a file: {}",
            path.display()
        );
    }
    fs::read_to_string(path)
        .with_context(|| format!("reading {}", path.display()))?
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty())
        .map(|(line_number, line)| {
            let value: Value = serde_json::from_str(line).with_context(|| {
                format!(
                    "invalid JSON in {} at line {}",
                    path.display(),
                    line_number + 1
                )
            })?;
            if !value.is_object() {
                bail!(
                    "manifest row {} in {} is not an object",
                    line_number + 1,
                    path.display()
                );
            }
            Ok(value)
        })
        .collect()
}

fn count_by(rows: &[Value], key: &str, fallback: &str) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for row in rows {
        let label = row
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or(fallback)
            .to_owned();
        *counts.entry(label).or_insert(0) += 1;
    }
    counts
}

pub fn markdown_report(downloads: &[Value], extractions: &[Value], title: &str) -> String {
    let statuses = count_by(downloads, "status", "unknown");
    let methods = count_by(extractions, "extraction_method", "unknown");
    let retrieved = downloads
        .iter()
        .filter(|row| {
            matches!(
                row.get("status").and_then(Value::as_str),
                Some("downloaded" | "skipped_existing")
            )
        })
        .count();
    let verified = downloads
        .iter()
        .filter(|row| {
            matches!(
                row.get("status").and_then(Value::as_str),
                Some("downloaded" | "skipped_existing")
            ) && row.get("sha256").is_some_and(|value| !value.is_null())
                && row
                    .get("byte_size")
                    .and_then(Value::as_u64)
                    .is_some_and(|size| size > 0)
        })
        .count();
    let pending: usize = statuses
        .iter()
        .filter(|(status, _)| !matches!(status.as_str(), "downloaded" | "skipped_existing"))
        .map(|(_, count)| count)
        .sum();
    let mut output = format!(
        "# {title}\n\n> Generated from NORP downloader and extraction manifests. Counts describe this bundle only; they do not claim that the full archive is complete.\n\n## Download status\n\n| Measure | Count |\n| --- | ---: |\n| Catalog rows selected | {} |\n| Retrieved or already present | {retrieved} |\n| Retrieved rows with checksum and size | {verified} |\n| Pending or unsuccessful rows | {pending} |\n\n### Status breakdown\n\n| Status | Count |\n| --- | ---: |\n",
        downloads.len()
    );
    for (label, count) in statuses {
        output.push_str(&format!("| `{label}` | {count} |\n"));
    }
    output.push_str("\n## Text extraction status\n\n| Method | Count |\n| --- | ---: |\n");
    for (label, count) in methods {
        output.push_str(&format!("| `{label}` | {count} |\n"));
    }
    if extractions.is_empty() {
        output.push_str("| Not run | 0 |\n\nText extraction has not been run for this bundle.\n");
    }
    let failed: Vec<_> = extractions
        .iter()
        .filter(|row| row.get("extraction_status").and_then(Value::as_str) != Some("extracted"))
        .collect();
    if !failed.is_empty() {
        output.push_str("\n## Extraction failures\n\n| PDF | Error |\n| --- | --- |\n");
        for row in failed {
            let pdf = row.get("pdf_path").and_then(Value::as_str).unwrap_or("");
            let error = row
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            output.push_str(&format!("| `{pdf}` | {error} |\n"));
        }
    }
    output.push_str("\n## Interpretation\n\nA downloaded PDF is not equivalent to a reviewed report. Extracted text is evidence for analysis; numeric facts remain subject to manual source-page verification.\n");
    output
}

pub fn write_report(
    download_manifest: &Path,
    extraction_manifest: Option<&Path>,
    output: &Path,
    title: &str,
) -> Result<(usize, usize)> {
    let downloads = read_jsonl(Some(download_manifest))?;
    let extractions = read_jsonl(extraction_manifest)?;
    if let Some(parent) = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(output, markdown_report(&downloads, &extractions, title))
        .with_context(|| format!("writing {}", output.display()))?;
    Ok((downloads.len(), extractions.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bundle_counts_unverified_and_failed_rows() {
        let markdown = markdown_report(
            &[
                json!({"status":"downloaded","sha256":"abc","byte_size":10}),
                json!({"status":"blocked_or_not_pdf"}),
            ],
            &[json!({"extraction_method":"pdftotext","extraction_status":"extracted"})],
            "Banking bundle",
        );
        assert!(markdown.contains("| Catalog rows selected | 2 |"));
        assert!(markdown.contains("| `blocked_or_not_pdf` | 1 |"));
        assert!(markdown.contains("| Retrieved rows with checksum and size | 1 |"));
    }
}
