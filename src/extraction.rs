use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

#[derive(Debug, Serialize)]
pub struct ExtractionResult {
    pub pdf_path: String,
    pub text_path: String,
    pub extraction_method: String,
    pub extraction_status: String,
    pub page_count: Option<usize>,
    pub character_count: usize,
    pub error: Option<String>,
}

fn collect_pdfs(directory: &Path, results: &mut Vec<PathBuf>) -> Result<()> {
    for entry in
        fs::read_dir(directory).with_context(|| format!("reading {}", directory.display()))?
    {
        let path = entry?.path();
        if path.is_dir() {
            collect_pdfs(&path, results)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        {
            results.push(path);
        }
    }
    Ok(())
}

fn usable_text(text: &str, minimum_chars: usize) -> bool {
    let normalized = text.split_whitespace().collect::<String>();
    normalized.chars().count() >= minimum_chars
        && normalized
            .chars()
            .filter(|character| character.is_alphabetic())
            .count()
            >= (normalized.chars().count() / 20).max(20)
}

fn direct_text(pdf: &Path) -> Result<String> {
    let output = Command::new("pdftotext")
        .args(["-layout"])
        .arg(pdf)
        .arg("-")
        .output()
        .context("running pdftotext; install Poppler utilities (pdftotext)")?;
    if !output.status.success() {
        bail!(
            "pdftotext failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .replace('\0', "")
        .trim()
        .to_owned())
}

fn numeric_page(path: &Path) -> usize {
    path.file_stem()
        .and_then(|value| value.to_str())
        .and_then(|value| value.rsplit_once('-').map(|(_, suffix)| suffix))
        .and_then(|value| value.parse().ok())
        .unwrap_or(usize::MAX)
}

fn ocr_text(pdf: &Path) -> Result<(String, usize)> {
    let directory = tempdir().context("creating temporary OCR directory")?;
    let prefix = directory.path().join("page");
    let render = Command::new("pdftoppm")
        .args(["-jpeg", "-r", "150"])
        .arg(pdf)
        .arg(&prefix)
        .output()
        .context("running pdftoppm; install Poppler utilities (pdftoppm)")?;
    if !render.status.success() {
        bail!(
            "pdftoppm failed: {}",
            String::from_utf8_lossy(&render.stderr).trim()
        );
    }
    let mut pages = fs::read_dir(directory.path())?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("jpg"))
        })
        .collect::<Vec<_>>();
    pages.sort_by_key(|path| numeric_page(path));
    let mut text = Vec::new();
    for page in &pages {
        let output = Command::new("tesseract")
            .arg(page)
            .arg("stdout")
            .args(["-l", "eng"])
            .output()
            .context("running tesseract; install tesseract-ocr")?;
        if !output.status.success() {
            bail!(
                "tesseract failed for {}: {}",
                page.display(),
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        text.push(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    Ok((text.join("\u{000c}"), pages.len()))
}

fn extract_one(pdf: &Path, minimum_chars: usize) -> ExtractionResult {
    let text_path = pdf.with_extension("txt");
    let attempt = (|| -> Result<(String, String, Option<usize>)> {
        let direct = direct_text(pdf)?;
        if usable_text(&direct, minimum_chars) {
            return Ok((direct, "pdftotext".into(), None));
        }
        let (ocr, pages) = ocr_text(pdf)?;
        Ok((ocr, "tesseract-ocr".into(), Some(pages)))
    })();
    match attempt {
        Ok((text, method, page_count)) => {
            let character_count = text.chars().count();
            match fs::write(&text_path, format!("{text}\n")) {
                Ok(()) => ExtractionResult {
                    pdf_path: pdf.display().to_string(),
                    text_path: text_path.display().to_string(),
                    extraction_method: method,
                    extraction_status: "extracted".into(),
                    page_count,
                    character_count,
                    error: None,
                },
                Err(error) => ExtractionResult {
                    pdf_path: pdf.display().to_string(),
                    text_path: text_path.display().to_string(),
                    extraction_method: "none".into(),
                    extraction_status: "failed".into(),
                    page_count: None,
                    character_count: 0,
                    error: Some(format!("writing text sidecar: {error}")),
                },
            }
        }
        Err(error) => ExtractionResult {
            pdf_path: pdf.display().to_string(),
            text_path: text_path.display().to_string(),
            extraction_method: "none".into(),
            extraction_status: "failed".into(),
            page_count: None,
            character_count: 0,
            error: Some(error.to_string()),
        },
    }
}

pub fn extract_directory(
    input: &Path,
    manifest: Option<&Path>,
    minimum_chars: usize,
) -> Result<(Vec<ExtractionResult>, PathBuf)> {
    if minimum_chars == 0 {
        bail!("minimum character count must be positive");
    }
    if !input.is_dir() {
        bail!("input directory does not exist: {}", input.display());
    }
    let mut pdfs = Vec::new();
    collect_pdfs(input, &mut pdfs)?;
    pdfs.sort();
    let results = pdfs
        .iter()
        .map(|pdf| extract_one(pdf, minimum_chars))
        .collect::<Vec<_>>();
    let manifest = manifest
        .map(Path::to_path_buf)
        .unwrap_or_else(|| input.join("extraction_manifest.jsonl"));
    if let Some(parent) = manifest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut contents = String::new();
    for result in &results {
        contents.push_str(&serde_json::to_string(result)?);
        contents.push('\n');
    }
    fs::write(&manifest, contents).with_context(|| format!("writing {}", manifest.display()))?;
    Ok((results, manifest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_threshold_and_page_sorting_are_stable() {
        assert!(usable_text(&"Annual report ".repeat(20), 80));
        assert!(!usable_text("scan", 80));
        assert!(numeric_page(Path::new("page-2.jpg")) < numeric_page(Path::new("page-10.jpg")));
    }
}
