# Contributing

Contributions are welcome when they improve source coverage, provenance, reproducibility, or data quality. Additions must include the issuer or ticker, report taxonomy and period as supported by the document, source page URL, direct download URL when available, source tier, and validation evidence. Do not infer report periods from upload dates or issuer status from absence from a current list.

## Workflow

Use a feature branch, preserve the original source artifact, add or update a reproducible parser or source CSV, run the Rust tests and canonical database rebuild/data-quality checks, and document unresolved ambiguity. New reusable behavior belongs in the Rust modules and `norp` CLI. Until the source-specific collectors and database rebuild have Rust equivalents, keep their compatibility scripts working and use the config-driven workflow in `scripts/norp_import.py` rather than adding another issuer-specific copy. Never overwrite a source PDF or replace a failed URL with an unverified search snippet.

Before rebuilding or running OCR, install the Python dependencies from `requirements.txt` and ensure `pdftotext`, `pdftoppm`, and `tesseract` are available on `PATH`. Missing binaries now produce explicit errors. Before opening a pull request, run the same repository checks as GitHub Actions:

```bash
cargo fmt --all -- --check
cargo test
cargo clippy --all-targets -- -D warnings
python -m compileall -q scripts tests
pytest -q
python scripts/test_nse_relational_db.py
python scripts/test_report_index_quality.py
python scripts/report_market_data_quality.py
```

GitHub Actions also builds/tests the Rust CLI and continues to validate the retained Python package.

## Review standard

Reviewers should check exact titles, issuer identity, fiscal-period discipline, duplicate handling, source tier, HTTP evidence, checksums where files are downloaded, and whether any numeric or qualitative extraction is clearly marked as validated or review-required.
