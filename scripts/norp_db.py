"""SQLite helpers shared by NORP scripts."""
from __future__ import annotations

import sqlite3
from pathlib import Path
from typing import Any


def connect(database: str | Path) -> sqlite3.Connection:
    """Open a NORP database with integrity enforcement enabled."""
    connection = sqlite3.connect(database)
    connection.execute("PRAGMA foreign_keys = ON")
    return connection


def integrity_errors(connection: sqlite3.Connection) -> list[tuple[Any, ...]]:
    """Return SQLite foreign-key violations for an open connection."""
    return connection.execute("PRAGMA foreign_key_check").fetchall()


def populate_market_clean(connection: sqlite3.Connection) -> None:
    """Select one reproducible market observation for each ticker and date."""
    connection.execute("DELETE FROM market_clean")
    connection.execute("""
        WITH ranked_observations AS (
            SELECT o.ticker, o.trading_date, o.observation_id, o.dataset_id,
                   ROW_NUMBER() OVER (
                       PARTITION BY o.ticker, o.trading_date
                       ORDER BY
                           CASE d.release_period
                               WHEN '2026' THEN 7
                               WHEN '2025' THEN 6
                               WHEN '2023-2024' THEN 5
                               WHEN '2022' THEN 4
                               WHEN '2021' THEN 3
                               WHEN '2013-2020' THEN 2
                               WHEN '2007-2012' THEN 1
                               ELSE 0
                           END DESC,
                           (o.volume IS NOT NULL) DESC,
                           o.observation_id
                   ) AS row_rank
            FROM market_observation AS o
            JOIN market_dataset AS d ON d.dataset_id=o.dataset_id
            WHERE o.trading_date IS NOT NULL
              AND o.ticker IS NOT NULL
              AND trim(o.ticker)<>''
        )
        INSERT INTO market_clean(
            ticker, trading_date, observation_id, dataset_id, selection_reason
        )
        SELECT ticker, trading_date, observation_id, dataset_id,
               'latest_release_non_null_volume_lowest_observation_id'
        FROM ranked_observations
        WHERE row_rank=1
    """)
