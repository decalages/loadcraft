# SQL and CSV export

At the end of the script, each remaining table (except MAPPING tables and those in SECTION ACCESS) is saved to
the chosen destination. Empty tables are saved with their columns.

## Destinations

`destination` of `run_script`:

| type | Fields | Result |
| --- | --- | --- |
| `none` | | Preview only (default). |
| `sqlite` | `path` (.db file) | SQLite database, created if missing. |
| `sql` | `path` (.sql file), `dialect` (`mysql`, `postgres`, `sqlite`) | SQL script: `CREATE TABLE` then batched `INSERT`s. |
| `csv` | `path` (folder), `separator` (`;` by default, `tab`), `gzip` | One `<table>.csv` (or `.csv.gz`) file per table. |
| `mysql` | `connection` (name declared when the server started) | Tables created directly in the MySQL/MariaDB database. |

Paths are relative to the server's root folder. Missing folders are created.

If saving fails, `run_script` returns an error (`isError: true`) giving the cause, followed by the tables
produced by the script.

```json
{
  "path": "sales.qvs",
  "destination": { "type": "csv", "path": "output/sales", "separator": ";", "gzip": true },
  "if_exists": "replace"
}
```

## All or nothing

- If the script fails, **nothing** is saved.
- SQLite database: all tables are written in **one transaction**, committed only at the end. An error or a
  cancellation leaves the database as it was.
- MySQL: tables are first filled under a temporary name, then swapped in all together with a single
  `RENAME TABLE`, which is atomic. The old tables stay readable until the switch; on error, the temporary tables
  are dropped and the database stays as it was.
- .sql file and CSV: written to temporary files (`.part`), renamed only once everything has succeeded.

## Existing tables: if_exists

| Value | Effect |
| --- | --- |
| `fail` (default) | If **a single** table (or CSV file) already exists, nothing is written and the error names the table. |
| `replace` | Tables with the same name are dropped and recreated. The other tables in the database are not touched. |
| `append` | Rows are appended. The columns must match; a CSV with different columns is refused. In CSV, no header is repeated. |

For a .sql file, `replace` adds `DROP TABLE IF EXISTS` before each `CREATE TABLE`, and `append` writes
`CREATE TABLE IF NOT EXISTS`.

`table_prefix` (e.g. `qlik_`) is added to the name of each saved table, to separate loadcraft's tables from the
others in a shared database.

## Names

- Table and column names are kept as they are (accents, spaces) and quoted with `` ` `` or `"`.
- Two columns (or tables) whose names differ only by case receive a suffix (`Name`, `name_2`), because SQL is
  not case-sensitive. An empty name becomes `field`.
- Names are cut to 60 characters (MySQL limit: 64).
- CSV files: characters not allowed in a file name (`/ \ : * ? " < > |`) become `_`.

## Types

Each column receives the most precise type that suits **all** of its non-null values:

| Values | MySQL | PostgreSQL | SQLite |
| --- | --- | --- | --- |
| Integers | `BIGINT` | `BIGINT` | `INTEGER` |
| Decimal numbers | `DOUBLE` | `DOUBLE PRECISION` | `REAL` |
| Dates (`Date()`, `Date#()`, dates read) | `DATE` | `DATE` | `DATE` (ISO text) |
| Timestamps | `DATETIME` (`DATETIME(3)` with milliseconds) | `TIMESTAMP` | `DATETIME` |
| Times | `TIME` | `TIME` | `TIME` |
| Texts, or mixed types | `VARCHAR(50)`, `VARCHAR(255)`, `TEXT`, `LONGTEXT` depending on length | `TEXT` | `TEXT` |

- Dates and times are written in ISO format (`2024-12-31`, `2024-12-31 08:30:00`).
- A date outside the years 1000 to 9999 is exported as a number.
- A column that is entirely null becomes text.
- MySQL limits a row to 65,535 bytes: beyond that, texts become `TEXT`.
- The `run_script` preview gives the expected type of each column: `integer`, `number`, `date`,
  `date and time`, `time` or `text`.

## Dual values: dual

A dual value (number and text) must settle on a single form in a SQL column.

| `dual` | Effect |
| --- | --- |
| `auto` (default) | Dates, times, amounts and durations: the number (with the SQL date type if it is a date). Other duals: the number if the displayed text is a plainly written number (`12`, `3.5`), otherwise the text (`Jan`, and also `007`, whose zeros would be lost). |
| `text` | Always the displayed text. |
| `num` | Always the number. |
| `both` | Like `auto`, plus a `<field>__num` column with the number when the text was kept. |

Example: `Month(Day)` is 1 and `Jan`. With `auto`, the column contains `Jan`; with `both`, there is also a
`Month__num` column with 1; with `num`, 1.

## CSV files

- UTF-8 with BOM (recognised by Excel), CRLF line endings, first line: the column names.
- A value is quoted if it contains the separator, a quote, a line break, or leading or trailing spaces; quotes
  are doubled.
- NULL gives an empty field. Values are the same as in the SQL export (ISO dates, `dual` choice).
- `gzip: true` compresses each file (`.csv.gz`), usually 3 to 10 times smaller. With `append`, a new gzip block
  is added at the end of the file: `gunzip`, Python, R and DuckDB read it all, but some older tools stop at the
  first block.

## STORE in the script

Independently of the destination, `STORE` writes files during the run:
`STORE Table INTO file.qvd (qvd);` or `STORE Table INTO file.csv (txt, delimiter is ';');`.
These files are not subject to `if_exists`: they are replaced, as in Qlik. The folder must exist.
