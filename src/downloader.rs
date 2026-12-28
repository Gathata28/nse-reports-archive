use crate::engine::validate_http_url;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use reqwest::blocking::{Client, Response};
use rusqlite::{Connection, params_from_iter, types::Value};
use scraper::{Html, Selector};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::time::Duration;
use zip::write::SimpleFileOptions;

#[derive(Clone, Debug, Default)]
pub struct Filters {
    pub sectors: Vec<String>,
    pub tickers: Vec<String>,
    pub companies: Vec<String>,
    pub year_from: Option<i32>,
    pub year_to: Option<i32>,
    pub frequencies: Vec<String>,
    pub subtypes: Vec<String>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CatalogRow {
    pub report_id: String,
    pub issuer: String,
    pub ticker: String,
    pub sector: String,
    pub report_year: String,
    pub report_frequency: String,
    pub title: String,
    pub source_url: String,
    pub source_tier: String,
}

#[derive(Debug, Serialize)]
pub struct DownloadResult {
    pub report_id: String,
    pub issuer: String,
    pub ticker: String,
    pub sector: String,
    pub report_year: String,
    pub report_frequency: String,
    pub title: String,
    pub source_url: String,
    pub resolved_url: String,
    pub status: String,
    pub http_status: Option<u16>,
    pub local_path: String,
    pub byte_size: Option<u64>,
    pub sha256: Option<String>,
    pub error: Option<String>,
    pub retrieved_at: String,
}

fn placeholders(count: usize) -> String {
    std::iter::repeat_n("?", count)
        .collect::<Vec<_>>()
        .join(",")
}

pub fn select_reports(database: &Path, filters: &Filters) -> Result<Vec<CatalogRow>> {
    if filters.limit.is_some_and(|limit| limit > i64::MAX as usize) {
        bail!("limit is too large");
    }
    let connection = Connection::open(database)
        .with_context(|| format!("opening database {}", database.display()))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let mut clauses = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    for (column, values, lowercase) in [
        (
            "upper(coalesce(r.ticker, i.canonical_ticker, ''))",
            &filters.tickers,
            false,
        ),
        ("lower(i.canonical_name)", &filters.companies, true),
        ("r.report_frequency", &filters.frequencies, false),
        ("r.document_subtype", &filters.subtypes, false),
    ] {
        if !values.is_empty() {
            clauses.push(format!("{column} IN ({})", placeholders(values.len())));
            params.extend(values.iter().map(|value| {
                Value::Text(if column.starts_with("upper(") {
                    value.to_uppercase()
                } else if lowercase {
                    value.to_lowercase()
                } else {
                    value.clone()
                })
            }));
        }
    }
    let query = format!(
        "SELECT r.report_id, i.canonical_name, coalesce(r.ticker,i.canonical_ticker,''), \
         coalesce(nullif(i.sector,''),(SELECT i2.sector FROM issuer i2 \
         WHERE lower(i2.canonical_ticker)=lower(coalesce(r.ticker,i.canonical_ticker,'')) \
         AND i2.sector IS NOT NULL AND trim(i2.sector)<>'' ORDER BY i2.issuer_id LIMIT 1),''), \
         coalesce(r.report_year_label,''), coalesce(r.report_frequency,''), \
         coalesce(r.document_title,r.webpage_title,''), coalesce(s.download_url,''), coalesce(s.source_tier,'') \
         FROM report r JOIN issuer i ON i.issuer_id=r.issuer_id \
         LEFT JOIN report_source s ON s.source_id=(SELECT s2.source_id FROM report_source s2 \
         WHERE s2.report_id=r.report_id ORDER BY s2.is_preferred DESC,s2.source_id LIMIT 1) \
         {} ORDER BY i.canonical_name COLLATE NOCASE,r.report_year_label,r.report_id",
        if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        }
    );
    let mut statement = connection.prepare(&query)?;
    let raw = statement
        .query_map(params_from_iter(params.iter()), |row| {
            Ok(CatalogRow {
                report_id: row.get(0)?,
                issuer: row.get(1)?,
                ticker: row.get(2)?,
                sector: canonical_sector(&row.get::<_, String>(3)?),
                report_year: row.get(4)?,
                report_frequency: row.get(5)?,
                title: row.get(6)?,
                source_url: row.get(7)?,
                source_tier: row.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let sectors: Vec<String> = filters
        .sectors
        .iter()
        .map(|value| canonical_sector(value))
        .collect();
    let mut selected = raw
        .into_iter()
        .filter(|row| {
            if !sectors.is_empty() && !sectors.contains(&row.sector) {
                return false;
            }
            let year = parse_year(&row.report_year);
            if filters
                .year_from
                .is_some_and(|start| year.is_none_or(|year| year < start))
            {
                return false;
            }
            if filters
                .year_to
                .is_some_and(|end| year.is_none_or(|year| year > end))
            {
                return false;
            }
            true
        })
        .collect::<Vec<_>>();
    if let Some(limit) = filters.limit {
        selected.truncate(limit);
    }
    Ok(selected)
}

fn parse_year(value: &str) -> Option<i32> {
    value.as_bytes().windows(4).find_map(|bytes| {
        let text = std::str::from_utf8(bytes).ok()?;
        (text.starts_with("20") && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse().ok())
            .flatten()
    })
}

pub fn canonical_sector(value: &str) -> String {
    let value = value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    match value.as_str() {
        "AUTOMOBILES & ACCESSORIES" => "AUTOMOBILES AND ACCESSORIES".into(),
        "COMMERCIAL & SERVICES" => "COMMERCIAL AND SERVICES".into(),
        "CONSTRUCTION & ALLIED" => "CONSTRUCTION AND ALLIED".into(),
        "ENERGY & PETROLEUM" => "ENERGY AND PETROLEUM".into(),
        "MANUFACTURING & ALLIED" => "MANUFACTURING AND ALLIED".into(),
        _ => value,
    }
}

fn safe_name(value: &str) -> String {
    let clean: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '-') {
                character
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean
        .trim_matches(['.', '_'])
        .chars()
        .take(120)
        .collect::<String>();
    if clean.is_empty() {
        "unknown".into()
    } else {
        clean
    }
}

fn client() -> Result<Client> {
    Ok(Client::builder()
        .user_agent("NORP-public-archive/1.0")
        .timeout(Duration::from_secs(45))
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?)
}

fn fetch(url: &str, tier: &str, client: &Client) -> Result<Response> {
    let parsed = validate_http_url(url)?;
    let label = tier.to_lowercase();
    let (attempts, backoff) =
        if label.contains("nse") || label.contains("exchange") || label.contains("cma") {
            (4, 1_u64)
        } else if label.contains("secondary") || label.contains("aggregator") {
            (2, 2_u64)
        } else {
            (3, 1_u64)
        };
    let mut last_error = None;
    for attempt in 0..attempts {
        match client.get(parsed.clone()).send() {
            Ok(response)
                if !matches!(
                    response.status().as_u16(),
                    408 | 425 | 429 | 500 | 502 | 503 | 504
                ) =>
            {
                return Ok(response);
            }
            Ok(response) => {
                last_error = Some(anyhow::anyhow!(
                    "retryable HTTP status {}",
                    response.status()
                ))
            }
            Err(error) => last_error = Some(error.into()),
        }
        if attempt + 1 < attempts {
            std::thread::sleep(Duration::from_secs((backoff * (1 << attempt)).min(30)));
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("request failed without a response")))
}

fn pdf_link(html: &str, base_url: &str, expected: &str) -> Result<Option<String>> {
    let document = Html::parse_document(html);
    let selector = Selector::parse("a[href]").expect("static anchor selector");
    let base = reqwest::Url::parse(base_url)?;
    let expected = expected.to_lowercase();
    let mut candidates = Vec::new();
    for anchor in document.select(&selector) {
        let Some(href) = anchor.value().attr("href") else {
            continue;
        };
        if href.starts_with("javascript:") || href.starts_with("mailto:") || href.starts_with('#') {
            continue;
        }
        let Ok(url) = base.join(href) else { continue };
        let text = anchor.text().collect::<Vec<_>>().join(" ").to_lowercase();
        let evidence = format!("{text} {}", url.as_str().to_lowercase());
        if !evidence.contains(".pdf") {
            continue;
        }
        let score = expected
            .split_whitespace()
            .filter(|token| token.len() > 2 && evidence.contains(token))
            .count()
            * 2
            + usize::from(url.path().to_lowercase().contains(".pdf")) * 3;
        candidates.push((score, url.to_string()));
    }
    candidates.sort_by(|left, right| right.cmp(left));
    Ok(candidates.into_iter().next().map(|(_, url)| url))
}

fn is_pdf(bytes: &[u8]) -> bool {
    bytes
        .get(..bytes.len().min(1024))
        .is_some_and(|header| header.windows(5).any(|window| window == b"%PDF-"))
}

fn result_base(row: &CatalogRow, status: &str, source: &str, resolved: &str) -> DownloadResult {
    DownloadResult {
        report_id: row.report_id.clone(),
        issuer: row.issuer.clone(),
        ticker: row.ticker.clone(),
        sector: row.sector.clone(),
        report_year: row.report_year.clone(),
        report_frequency: row.report_frequency.clone(),
        title: if row.title.is_empty() {
            row.report_id.clone()
        } else {
            row.title.clone()
        },
        source_url: source.into(),
        resolved_url: resolved.into(),
        status: status.into(),
        http_status: None,
        local_path: String::new(),
        byte_size: None,
        sha256: None,
        error: None,
        retrieved_at: Utc::now().to_rfc3339(),
    }
}

pub fn download_one(
    row: &CatalogRow,
    output: &Path,
    force: bool,
    client: &Client,
) -> DownloadResult {
    let source = row.source_url.as_str();
    let mut result = result_base(row, "", source, source);
    let sector = safe_name(if row.sector.is_empty() {
        "UNCLASSIFIED"
    } else {
        &row.sector
    });
    let issuer = safe_name(if row.issuer.is_empty() {
        &row.ticker
    } else {
        &row.issuer
    });
    let year = if row.report_year.is_empty() {
        "undated"
    } else {
        &row.report_year
    };
    let filename = format!(
        "{}_{}_{}_{}.pdf",
        safe_name(if row.ticker.is_empty() {
            "NSE"
        } else {
            &row.ticker
        }),
        safe_name(year),
        safe_name(&row.report_frequency),
        safe_name(&row.report_id)
    );
    let destination = output.join(sector).join(issuer).join(filename);
    result.local_path = destination.display().to_string();
    if destination.is_file() && !force {
        if let Ok(bytes) = fs::read(&destination) {
            if !bytes.is_empty() {
                result.status = "skipped_existing".into();
                result.byte_size = Some(bytes.len() as u64);
                result.sha256 = Some(format!("{:x}", Sha256::digest(bytes)));
                return result;
            }
        }
    }
    if let Err(error) = validate_http_url(source) {
        result.status = "invalid_url".into();
        result.error = Some(error.to_string());
        result.local_path.clear();
        return result;
    }
    let response = match fetch(source, &row.source_tier, client) {
        Ok(response) => response,
        Err(error) => {
            result.status = "request_failed".into();
            result.error = Some(error.to_string());
            result.local_path.clear();
            return result;
        }
    };
    let mut resolved_url = response.url().to_string();
    let mut status = response.status().as_u16();
    let mut content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let body = match response.bytes() {
        Ok(body) => body.to_vec(),
        Err(error) => {
            result.status = "request_failed".into();
            result.error = Some(error.to_string());
            result.local_path.clear();
            return result;
        }
    };
    let mut payload = body;
    if !is_pdf(&payload) {
        if status != 200 || !content_type.contains("html") {
            result.status = "blocked_or_not_pdf".into();
            result.http_status = Some(status);
            result.error = Some(format!("HTTP {status}; content-type={content_type}"));
            result.local_path.clear();
            return result;
        }
        let expected = format!("{} {} {}", row.title, row.report_year, row.ticker);
        let candidate = match pdf_link(&String::from_utf8_lossy(&payload), &resolved_url, &expected)
        {
            Ok(Some(candidate)) => candidate,
            Ok(None) => {
                result.status = "landing_page_unresolved".into();
                result.http_status = Some(status);
                result.error = Some("no matching public PDF link found in landing page".into());
                result.local_path.clear();
                return result;
            }
            Err(error) => {
                result.status = "request_failed".into();
                result.error = Some(error.to_string());
                result.local_path.clear();
                return result;
            }
        };
        let pdf_response = match fetch(&candidate, &row.source_tier, client) {
            Ok(response) => response,
            Err(error) => {
                result.status = "request_failed".into();
                result.error = Some(error.to_string());
                result.resolved_url = candidate;
                result.local_path.clear();
                return result;
            }
        };
        resolved_url = pdf_response.url().to_string();
        status = pdf_response.status().as_u16();
        content_type = pdf_response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        payload = match pdf_response.bytes() {
            Ok(body) => body.to_vec(),
            Err(error) => {
                result.status = "request_failed".into();
                result.resolved_url = resolved_url;
                result.error = Some(error.to_string());
                result.local_path.clear();
                return result;
            }
        };
    }
    result.resolved_url = resolved_url;
    result.http_status = Some(status);
    if status != 200 || !is_pdf(&payload) {
        result.status = "not_pdf".into();
        result.error = Some(format!(
            "resolved response was HTTP {status}, content-type={content_type}"
        ));
        result.local_path.clear();
        return result;
    }
    if let Some(parent) = destination.parent() {
        if let Err(error) = fs::create_dir_all(parent) {
            result.status = "write_failed".into();
            result.error = Some(error.to_string());
            result.local_path.clear();
            return result;
        }
    }
    let temporary = destination.with_extension("pdf.part");
    if let Err(error) =
        fs::write(&temporary, &payload).and_then(|()| fs::rename(&temporary, &destination))
    {
        let _ = fs::remove_file(&temporary);
        result.status = "write_failed".into();
        result.error = Some(error.to_string());
        result.local_path.clear();
        return result;
    }
    result.byte_size = Some(payload.len() as u64);
    result.sha256 = Some(format!("{:x}", Sha256::digest(&payload)));
    result.status = "downloaded".into();
    result
}

pub fn write_manifest(path: &Path, results: &[DownloadResult]) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    for result in results {
        serde_json::to_writer(&mut file, result)?;
        file.write_all(b"\n")?;
    }
    Ok(())
}

pub fn write_csv(path: &Path, results: &[DownloadResult]) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut writer = csv::WriterBuilder::new()
        .has_headers(false)
        .from_path(path)?;
    writer.write_record([
        "report_id",
        "issuer",
        "ticker",
        "sector",
        "report_year",
        "report_frequency",
        "title",
        "source_url",
        "resolved_url",
        "status",
        "http_status",
        "local_path",
        "byte_size",
        "sha256",
        "error",
        "retrieved_at",
    ])?;
    for result in results {
        writer.serialize(result)?;
    }
    writer.flush()?;
    Ok(())
}

fn add_files_to_zip(root: &Path, current: &Path, archive: &mut zip::ZipWriter<File>) -> Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            add_files_to_zip(root, &path, archive)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        {
            let name = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            archive.start_file(name, SimpleFileOptions::default())?;
            let mut file = File::open(path)?;
            std::io::copy(&mut file, archive)?;
        }
    }
    Ok(())
}

pub fn make_zip(output: &Path, zip_path: &Path) -> Result<()> {
    if let Some(parent) = zip_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let file = File::create(zip_path)?;
    let mut archive = zip::ZipWriter::new(file);
    add_files_to_zip(output, output, &mut archive)?;
    archive.finish()?;
    Ok(())
}

pub fn run_downloads(
    rows: &[CatalogRow],
    output: &Path,
    force: bool,
) -> Result<Vec<DownloadResult>> {
    fs::create_dir_all(output)?;
    let client = client()?;
    Ok(rows
        .iter()
        .map(|row| download_one(row, output, force, &client))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn serve(responses: Vec<String>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                let _ = stream.read(&mut request);
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        format!("http://{address}")
    }

    fn http_response(status: &str, content_type: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn canonicalizes_sector_aliases_and_safe_paths() {
        assert_eq!(
            canonical_sector("MANUFACTURING & ALLIED"),
            "MANUFACTURING AND ALLIED"
        );
        assert_eq!(safe_name("../../bank/ing"), "bank_ing");
    }

    #[test]
    fn ranks_expected_static_pdf_links() {
        let found = pdf_link(
            "<a href='/other.pdf'>Other</a><a href='/SCBK-annual-2024.pdf'>SCBK Annual Report 2024</a>",
            "https://example.test/reports/",
            "SCBK Annual Report 2024",
        ).unwrap().unwrap();
        assert!(found.ends_with("SCBK-annual-2024.pdf"));
    }

    #[test]
    fn filters_on_sector_and_year_in_sqlite_fixture() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fixture.sqlite");
        let connection = Connection::open(&path).unwrap();
        connection.execute_batch(
            "CREATE TABLE issuer(issuer_id INTEGER PRIMARY KEY,canonical_name TEXT,canonical_ticker TEXT,sector TEXT);
             CREATE TABLE report(report_id TEXT,issuer_id INTEGER,ticker TEXT,report_year_label TEXT,report_frequency TEXT,document_subtype TEXT,document_title TEXT,webpage_title TEXT);
             CREATE TABLE report_source(source_id INTEGER,report_id TEXT,download_url TEXT,source_tier TEXT,is_preferred INTEGER);
             INSERT INTO issuer VALUES(1,'Example PLC','EXM','BANKING');
             INSERT INTO report VALUES('R1',1,'EXM','2024','Annual / full-year','Annual report','2024 Annual Report','');
             INSERT INTO report_source VALUES(1,'R1','https://example.test/r.pdf','Issuer website',1);"
        ).unwrap();
        drop(connection);
        let filters = Filters {
            sectors: vec!["banking".into()],
            tickers: vec!["exm".into()],
            year_from: Some(2024),
            year_to: Some(2024),
            ..Default::default()
        };
        assert_eq!(select_reports(&path, &filters).unwrap().len(), 1);
    }

    #[test]
    fn downloads_only_pdf_payloads_and_records_checksums() {
        let root = serve(vec![http_response(
            "200 OK",
            "application/pdf",
            "%PDF-1.7 report",
        )]);
        let row = CatalogRow {
            report_id: "R-1".into(),
            issuer: "Example PLC".into(),
            ticker: "EXM".into(),
            sector: "BANKING".into(),
            report_year: "2024".into(),
            report_frequency: "Annual".into(),
            title: "Annual report".into(),
            source_url: format!("{root}/report.pdf"),
            source_tier: "Issuer website".into(),
        };
        let directory = tempfile::tempdir().unwrap();
        let result = download_one(&row, directory.path(), false, &client().unwrap());
        assert_eq!(result.status, "downloaded");
        assert_eq!(result.byte_size, Some(15));
        assert!(result.sha256.is_some());
        assert!(fs::read(&result.local_path).unwrap().starts_with(b"%PDF-"));
    }

    #[test]
    fn resolves_static_landing_pages_and_records_blocked_responses() {
        let html = "<a href='/annual-2024.pdf'>EXM annual report 2024</a>";
        let root = serve(vec![
            http_response("200 OK", "text/html", html),
            http_response("200 OK", "application/pdf", "%PDF-1.7 report"),
        ]);
        let row = CatalogRow {
            report_id: "R-2".into(),
            issuer: "Example PLC".into(),
            ticker: "EXM".into(),
            report_year: "2024".into(),
            title: "EXM annual report 2024".into(),
            source_url: format!("{root}/landing"),
            source_tier: "Issuer website".into(),
            ..Default::default()
        };
        let directory = tempfile::tempdir().unwrap();
        let result = download_one(&row, directory.path(), false, &client().unwrap());
        assert_eq!(result.status, "downloaded");
        assert!(result.resolved_url.ends_with("/annual-2024.pdf"));

        let blocked_root = serve(vec![http_response("403 Forbidden", "text/html", "blocked")]);
        let blocked_row = CatalogRow {
            report_id: "R-3".into(),
            source_url: format!("{blocked_root}/report.pdf"),
            ..row
        };
        let blocked = download_one(&blocked_row, directory.path(), false, &client().unwrap());
        assert_eq!(blocked.status, "blocked_or_not_pdf");
        assert_eq!(blocked.http_status, Some(403));
    }
}
