use anyhow::{Context, Result};
use rusqlite::Connection;
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
pub struct DatabaseCheck {
    pub integrity: String,
    pub foreign_key_violations: usize,
    pub report_count: i64,
    pub issuer_count: i64,
    pub required_views_missing: Vec<String>,
}

pub fn inspect(path: &Path) -> Result<DatabaseCheck> {
    let connection =
        Connection::open(path).with_context(|| format!("opening database {}", path.display()))?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    let integrity: String = connection.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    let foreign_key_violations = connection
        .prepare("PRAGMA foreign_key_check")?
        .query_map([], |_| Ok(()))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .len();
    let report_count = count_if_present(&connection, "report")?;
    let issuer_count = count_if_present(&connection, "issuer")?;
    let required = [
        "vw_report_catalog",
        "vw_periodic_core_reports",
        "vw_fact_panel",
        "vw_data_quality_flags",
        "vw_market_price_panel",
        "vw_market_sector_panel",
        "vw_market_dataset_catalog",
        "vw_market_quality_flags",
    ];
    let mut missing = Vec::new();
    for name in required {
        let found: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='view' AND name=?1)",
            [name],
            |row| row.get(0),
        )?;
        if !found {
            missing.push(name.to_owned());
        }
    }
    Ok(DatabaseCheck {
        integrity,
        foreign_key_violations,
        report_count,
        issuer_count,
        required_views_missing: missing,
    })
}

fn count_if_present(connection: &Connection, table: &str) -> Result<i64> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?;
    if !exists {
        return Ok(0);
    }
    Ok(
        connection.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_integrity_and_missing_views() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("check.sqlite");
        let connection = Connection::open(&path).unwrap();
        connection
            .execute("CREATE TABLE issuer (issuer_id INTEGER PRIMARY KEY)", [])
            .unwrap();
        connection
            .execute("CREATE TABLE report (report_id TEXT PRIMARY KEY)", [])
            .unwrap();
        drop(connection);
        let check = inspect(&path).unwrap();
        assert_eq!(check.integrity, "ok");
        assert_eq!(check.foreign_key_violations, 0);
        assert_eq!(check.required_views_missing.len(), 8);
    }
}
