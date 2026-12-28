use chrono::{NaiveDate, ParseError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const REPORT_FIELDS: [&str; 12] = [
    "record_id",
    "issuer",
    "ticker",
    "report_frequency",
    "document_subtype",
    "report_year_label",
    "webpage_title",
    "source_page_url",
    "download_url",
    "http_status",
    "content_type",
    "source_tier",
];

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReportRecord {
    #[serde(default)]
    pub record_id: String,
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub ticker: String,
    #[serde(default)]
    pub report_frequency: String,
    #[serde(default)]
    pub document_subtype: String,
    #[serde(default)]
    pub report_year_label: String,
    #[serde(default)]
    pub webpage_title: String,
    #[serde(default)]
    pub source_page_url: String,
    #[serde(default)]
    pub download_url: String,
    #[serde(default)]
    pub http_status: String,
    #[serde(default)]
    pub content_type: String,
    #[serde(default)]
    pub source_tier: String,
}

pub fn parse_date(value: &str) -> Option<NaiveDate> {
    let value = value.trim();
    if let Some((prefix, suffix)) = value.rsplit_once('-') {
        if suffix.len() == 2 && suffix.bytes().all(|byte| byte.is_ascii_digit()) {
            let short_year = suffix.parse::<i32>().ok()?;
            let year = if short_year <= 68 {
                2000 + short_year
            } else {
                1900 + short_year
            };
            if let Ok(date) = NaiveDate::parse_from_str(&format!("{prefix}-{year:04}"), "%d-%b-%Y")
            {
                return Some(date);
            }
        }
    }
    [
        "%Y-%m-%d", "%d/%m/%Y", "%m/%d/%Y", "%d-%m-%Y", "%Y/%m/%d", "%d %b %Y", "%d-%b-%Y",
    ]
    .iter()
    .find_map(|format| NaiveDate::parse_from_str(value, format).ok())
}

pub fn parse_number(value: &str) -> Option<f64> {
    let text = value.trim().replace([',', '%'], "");
    if text.is_empty() || ["-", "—", "NA", "N/A", "null", "None"].contains(&text.as_str()) {
        return None;
    }
    text.parse().ok()
}

pub fn classify_frequency(title: &str, url: &str) -> &'static str {
    let text = format!("{title} {url}").to_lowercase();
    if [
        "q1",
        "q2",
        "q3",
        "q4",
        "quarter",
        "quarterly",
        "three months",
        "9 months",
    ]
    .iter()
    .any(|token| contains_word(&text, token))
    {
        return "Quarterly";
    }
    if [
        "h1",
        "h2",
        "half-year",
        "half year",
        "semi-annual",
        "interim",
        "six months",
        "six-month",
    ]
    .iter()
    .any(|token| text.contains(token))
    {
        return "Semi-annual / half-year";
    }
    if [
        "annual",
        "full-year",
        "integrated-report",
        "year ended",
        "financial-statements",
    ]
    .iter()
    .any(|token| text.contains(token))
    {
        return "Annual / full-year";
    }
    "Periodic results material"
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack.match_indices(needle).any(|(index, _)| {
        let before = haystack[..index].chars().next_back();
        let after = haystack[index + needle.len()..].chars().next();
        before.is_none_or(|character| !character.is_alphanumeric())
            && after.is_none_or(|character| !character.is_alphanumeric())
    })
}

pub fn infer_year(title: &str, url: &str) -> String {
    let text = format!("{title} {url}");
    text.as_bytes()
        .windows(4)
        .find_map(|bytes| {
            let year = std::str::from_utf8(bytes).ok()?;
            (year.starts_with("20") && year.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| year.to_owned())
        })
        .unwrap_or_default()
}

pub fn deduplicate(records: impl IntoIterator<Item = ReportRecord>) -> Vec<ReportRecord> {
    let mut seen = HashSet::new();
    records
        .into_iter()
        .filter(|record| {
            !record.download_url.trim().is_empty()
                && seen.insert((
                    record.issuer.trim().to_lowercase(),
                    record.download_url.trim().to_owned(),
                ))
        })
        .collect()
}

pub fn validate_http_url(value: &str) -> anyhow::Result<reqwest::Url> {
    let url = reqwest::Url::parse(value)?;
    anyhow::ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        "only absolute HTTP(S) URLs are supported"
    );
    Ok(url)
}

pub fn parse_supported_date(value: &str) -> Result<Option<NaiveDate>, ParseError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    parse_date(value)
        .map(Some)
        .ok_or_else(|| NaiveDate::parse_from_str(value, "%Y-%m-%d").unwrap_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_numbers_are_conservative() {
        assert_eq!(parse_date("2-Jan-25").unwrap().to_string(), "2025-01-02");
        assert_eq!(parse_date("-"), None);
        assert_eq!(parse_number("7,800"), Some(7800.0));
        assert_eq!(parse_number("1.95%"), Some(1.95));
        assert_eq!(parse_number("not-a-number"), None);
    }

    #[test]
    fn classifies_report_periods_conservatively() {
        assert_eq!(
            classify_frequency("Integrated-Report-2024", ""),
            "Annual / full-year"
        );
        assert_eq!(classify_frequency("Q3 Results 2025", ""), "Quarterly");
        assert_eq!(
            classify_frequency("Investor Update", ""),
            "Periodic results material"
        );
        assert_eq!(infer_year("Q3 Results 2025", ""), "2025");
    }

    #[test]
    fn deduplicates_by_issuer_and_link_without_losing_order() {
        let rows = vec![
            ReportRecord {
                issuer: "Example".into(),
                download_url: "https://x/a.pdf".into(),
                webpage_title: "first".into(),
                ..Default::default()
            },
            ReportRecord {
                issuer: "example".into(),
                download_url: "https://x/a.pdf".into(),
                webpage_title: "duplicate".into(),
                ..Default::default()
            },
            ReportRecord {
                issuer: "Example".into(),
                download_url: "https://x/b.pdf".into(),
                ..Default::default()
            },
        ];
        let result = deduplicate(rows);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].webpage_title, "first");
    }
}
