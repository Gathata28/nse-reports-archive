# NORP {{TAG}}

This release was built from commit [`{{COMMIT}}`](https://github.com/Gathata28/NSE-Report-Analysis-NORP/commit/{{COMMIT}}).

## What is included

The release contains the Rust `norp` CLI for Linux x86-64, Python compatibility source distribution and wheel, the versioned SQLite archive snapshot, the CSV-index ZIP, the release manifest, and SHA-256 checksums.

## Install the Rust CLI

Download the `norp-linux-x86_64` asset, make it executable, and run `./norp-linux-x86_64 --help`. Build from source with `cargo build --release --locked` for other platforms.

The large SQLite archive is distributed separately as a release asset. Download it when using the CLI outside a cloned repository, then pass its path with `--database`:

```bash
./norp-linux-x86_64 download \
  --database ./nse_reports_archive_{{VERSION}}.sqlite \
  --output-dir ./downloads/example \
  --ticker KPLC \
  --year-from 2020 \
  --year-to 2025
```

The Python compatibility tools remain installable with `python -m pip install norp-nse-report-analysis=={{VERSION}}`.

## Verify the assets

Use `SHA256SUMS_{{VERSION}}.txt` to verify downloaded release files before analysis or redistribution. The JSON release manifest records each stable asset URL, byte size, checksum, release label, and applicable license metadata.

## Licensing

NORP code, schemas, and documentation are released under the MIT License. Licensed NSE market-data content retains its CC BY 4.0 attribution requirements. Report PDFs remain subject to the source issuer’s terms and are not automatically relicensed by NORP.

## Reproducibility

The database and index assets were generated from the repository state identified above. The release workflow stages large artifacts outside the Git working tree so they do not inflate repository history.
