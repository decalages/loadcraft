# Loadcraft

Runs a Qlik load script (Sense or QlikView) and saves the resulting tables to SQL:
directly to MySQL/MariaDB, to a SQLite file, or to a `.sql` file (MySQL, PostgreSQL, SQLite).

Independent project, neither affiliated with nor endorsed by QlikTech International AB. Qlik, Qlik Sense and
QlikView are trademarks of their owner; they are mentioned only to describe compatibility.

**[Download the latest version](https://github.com/decalages/loadcraft/releases/latest)** for macOS, Windows or Linux.

![The graphical interface: the script, the destination and the resulting tables](https://raw.githubusercontent.com/decalages/loadcraft/main/docs/images/gui.png)

## Installation

Ready-to-use binaries (command line and graphical interface) are on the
[releases page](https://github.com/decalages/loadcraft/releases/latest): macOS (Apple Silicon and Intel), Windows and Linux (x86-64).

- macOS: open the `.dmg` and drag Loadcraft onto Applications. For the command line, also copy `loadcraft` to a folder of
  your `PATH`, such as `/usr/local/bin`.
- Windows: extract the `.zip`, then open `loadcraft-gui.exe`, or run `loadcraft.exe` in a terminal.
- Linux: extract the `.tar.gz`, then run `./loadcraft-gui` or `./loadcraft`. For an entry in the applications menu, copy
  `loadcraft-gui` to a folder of your `PATH`, `loadcraft.desktop` to `~/.local/share/applications` and `loadcraft.png` to
  `~/.local/share/icons`.

They are not signed by a registered developer, so the system may block the first launch:

- macOS: System Settings → Privacy & Security → “Open Anyway”, or
  `xattr -dr com.apple.quarantine /Applications/Loadcraft.app`.
- Windows: “More info” → “Run anyway”.

Or from the sources:

```bash
cargo install --path .
```

## Usage

```bash
# See the result without saving anything
loadcraft run examples/sales.qvs --preview 10

# SQLite file and .sql file
loadcraft run examples/sales.qvs --sqlite sales.db --sql sales.sql --dialect mysql

# One CSV file per table in a folder (created if missing)
loadcraft run examples/sales.qvs --csv output-csv

# Directly to MySQL/MariaDB (the database must exist)
export LOADCRAFT_MYSQL='mysql://user:password@127.0.0.1:3306/my_database'
loadcraft run examples/sales.qvs --if-exists replace

# Check the syntax without running
loadcraft check examples/sales.qvs
```

The environment variable keeps the password out of the process list (a special character in the password is written
`%XX`). The MySQL connection is **not encrypted** (no TLS): only use it on a local machine, a trusted network or
through an SSH tunnel.

| Option | Purpose |
|---|---|
| `--csv FOLDER` | One `<table>.csv` file per table, in UTF-8 with BOM (readable by Excel) |
| `--csv-separator ;` | CSV separator: one character, or `tab` (default `;`) |
| `--csv-gzip` | Compress the CSV files with gzip (`<table>.csv.gz`) |
| `--if-exists fail\|replace\|append` | Table already present: refuse (default), replace, append the rows |
| `--dual auto\|text\|num\|both` | Dual values: see below |
| `--tables T1,T2` / `--table-prefix p_` | Choose / prefix the exported tables |
| `--lib NAME=FOLDER` | Folder matching `lib://NAME/` |
| `--path 'C:\Data=./data'` | Replace the start of a Windows path |
| `--connect NAME=URL` | Source of the `SELECT`s after `LIB CONNECT TO 'NAME'`: `mysql://…` or `sqlite:file` (`*` = all) |
| `-v NAME=VALUE` | Set a variable before the run |
| `--workdir FOLDER` | Base of relative paths (default: the script's folder) |
| `--allow-execute` | Allow `EXECUTE` (disabled by default) |

## Examples

The `examples/` folder contains ready-to-run scripts, for example `loadcraft run examples/calendar.qvs --preview 10`:

| Script | What it shows |
| --- | --- |
| `sales.qvs` | CSV files with a wildcard, mapping, join, aggregation, `SUB`/`CALL`, `FOR EACH` |
| `calendar.qvs` | Generated calendar (`AUTOGENERATE … WHILE`), preceding load, running total with `Peek` |
| `budget.qvs` | Cross table normalised with `CROSSTABLE`, attributes as columns with `GENERIC` |
| `hierarchy.qvs` | Organisation chart with `HIERARCHY` and `HIERARCHYBELONGSTO` |
| `intervals.qvs` | Measurements linked to time ranges with `INTERVALMATCH` |
| `incremental.qvs` | Incremental load with a QVD, `Exists`, `STORE` (writes `examples/orders.qvd`) |
| `cleaning.qvs` | Text, date and number functions for hand-typed data |

`common.qvs` contains the regional settings, included by the other scripts with `$(Include=common.qvs)`.

## Graphical interface

```bash
cargo run --release -p loadcraft-gui
```

The first build takes several minutes. A script can be given as an argument
(`cargo run --release -p loadcraft-gui -- examples/sales.qvs`), opened with “Open…”, dropped onto the window, or chosen
from the “Examples” menu.

- On the left, the script, which can be edited; the text shown is what runs, even if it is not saved.
- On the right, the destination: preview only (default), MySQL/MariaDB, SQLite database, `.sql` file or CSV files.
  “Advanced options” matches the `--lib`, `--path`, `--connect`, `--var`, `--workdir` and `--allow-execute` options.
- At the bottom, the first 1000 rows of each table and the log. After an error, “Go to line N” moves the cursor there.

Shortcuts (Ctrl outside macOS): ⌘R run, ⌘. stop, ⇧⌘K check, ⌘O open, ⌘S save.

The light or dark theme follows the system, even if it changes while the application is open.

Settings, including the password, are not kept when the application closes.

### Language

The interface is available in English and French. It follows the system language (English if it is neither);
`LOADCRAFT_LANG` forces one or the other:

```bash
LOADCRAFT_LANG=fr cargo run --release -p loadcraft-gui
```

The command line, the MCP server and the documentation are in English only. French texts are in
[gui/src/i18n.rs](gui/src/i18n.rs) (interface) and [gui/src/engine_fr.rs](gui/src/engine_fr.rs) (engine messages shown in
the log); the tests report any missing interface text and any engine message that has changed.

### Automated control

The interface is built on [GPUI Kit](https://gpui-kit.com). To control it automatically (tests, screenshots):

```bash
printf 'click label:Run\nwait 1000\nscreenshot capture.png\n' | LOADCRAFT_LANG=en GPUI_KIT_DRIVER=stdin cargo run -p loadcraft-gui --features driver -- examples/sales.qvs
```

## MCP server for agents

`loadcraft mcp` is an [MCP](https://modelcontextprotocol.io) server: an agent (Claude Code, Claude Desktop,
Cursor…) can explore files, check, run, fix and save Qlik scripts, and export their tables. Complete documentation of
the language is built into the server; the agent looks it up by itself.

First build the optimised version:

```bash
cargo build --release
```

Then declare the server, for example in Claude Code, from the project folder:

```bash
claude mcp add loadcraft -- "$(pwd)/target/release/loadcraft" mcp --root ~/Documents/Qlik
```

In Claude Desktop or Cursor, the same thing in the MCP configuration file:

```json
{
  "mcpServers": {
    "loadcraft": {
      "command": "/path/to/loadcraft/target/release/loadcraft",
      "args": ["mcp", "--root", "/Users/me/Documents/Qlik", "--lib", "DataFiles=data"]
    }
  }
}
```

| Option | Purpose |
| --- | --- |
| `--root FOLDER` | The only folder the agent can read and write (default: the current folder). `..` and links leading out of it are refused, including in scripts. |
| `--mysql NAME=URL` | MySQL destination the agent can choose by name, without seeing the URL or the password (repeatable). |
| `--connect NAME=URL` | Database read by the scripts' `SQL SELECT`s (repeatable). |
| `--lib NAME=FOLDER`, `--path FROM=TO` | As for `run`, with folders relative to the root. |
| `--max-rows N` | Maximum preview rows per table (200). |

What the agent can do:

| Tool | Purpose |
| --- | --- |
| `list_files`, `inspect_file` | List files; describe a CSV (encoding, separator), an Excel file (sheets) or a QVD (fields, rows). |
| `check_script` | Check the syntax without running. |
| `run_script` | Run a script (file or text): table preview and log; with a destination, save to SQLite, .sql, CSV or MySQL. Can be cancelled. |
| `save_script` | Write a `.qvs` script (without replacing an existing file, unless explicitly asked). |
| `get_documentation`, `get_example` | Documentation (5 chapters, word search) and example scripts. |

The documentation is also offered as MCP resources (`loadcraft://docs/…`), with two prompts: `migrate_script` and
`explain_script`. Its texts are in [docs/mcp](docs/mcp); the tests run each of their examples and check that every engine
function is described there.

Security: `EXECUTE` is always refused, SELECTs can only read, and a run that fails saves nothing. However, the agent can
replace tables (`if_exists: replace`) or `.qvs` files if you ask it to: choose the root and the MySQL destinations
accordingly.

## Saving to SQL and CSV

- Types inferred from the values: `BIGINT`, `DOUBLE`, `DATE`, `DATETIME`, `TIME`, text. A mixed column becomes text.
- Codes such as `007` stay text. An interval (`Interval`) is saved in days.
- `--dual auto`: the number if the displayed form is a number (`1'234.50`, `33%`), otherwise the displayed text (`Jan`).
  `both` adds a `<field>__num` column.
- SQLite: a single transaction. MySQL: loaded into temporary tables, swapped in at the end; a failure leaves the database
  in its initial state. No primary key or index is created.
- Two fields differing only by case: the second one receives the `_2` suffix.
- CSV: same values as for SQL (`YYYY-MM-DD` dates, decimal point, missing value = empty field), lines ending with CRLF.
  Files are written separately then put in place together: an error or a stop leaves no half-written file.
  `append` adds the rows without a new header, and refuses if the columns of the existing file differ.
  With `--csv-gzip`, `append` adds a second gzip block at the end of the file: `gunzip`, Python, R and DuckDB read it
  all, but some older tools stop at the first block.

## Supported

- **Loading**: `LOAD` (file, `INLINE`, `RESIDENT`, `AUTOGENERATE`, `FROM_FIELD`, preceding load), `SELECT`, `WHERE`,
  `WHILE`, `GROUP BY`, `ORDER BY`, `DISTINCT`, automatic concatenation, wildcards in file names.
- **Files**: CSV/text, fixed width, Excel, QVD (read and write).
- **Prefixes**: `JOIN`, `KEEP`, `CONCATENATE`, `NOCONCATENATE`, `MAPPING`, `CROSSTABLE`, `GENERIC`, `HIERARCHY`,
  `HIERARCHYBELONGSTO`, `INTERVALMATCH`, `MERGE`, `FIRST`, `SAMPLE`.
- **Control**: `IF`, `FOR`, `FOR EACH`, `DO`, `SWITCH`, `SUB`/`CALL`, `EXIT`, `$(variable)`, `$(=expression)`, `$(Include=…)`, `ErrorMode`.
- **Statements**: `SET`, `LET`, `STORE`, `DROP`, `RENAME`, `ALIAS`, `QUALIFY`, `MAP … USING`, `NULLASVALUE`, `AUTONUMBER`, `COMMENT`, `DIRECTORY`, `TRACE`…
- **Functions**: dates, strings, numbers, aggregations, `Peek`, `Previous`, `Exists`, `ApplyMap`, `Lookup`…

## Not supported

These cases cause an explicit error:
`BINARY`, `DIRECT QUERY`, set analysis, geographic functions, JSON, windowing (`Window`), statistical distributions and
tests, extensions (SSE), web files, HTML, XML, QVX, Parquet, JSON.

Known differences from Qlik:

- `Hash128/160/256` give values of the same length as Qlik's, but **different** ones.
- `SECTION ACCESS`: access rights tables are not exported, and no filtering is applied.
- `TAG`, `SEARCH`, `LOOSEN`, `STAR`, `DERIVE`… are ignored with a warning.
- All data is held in memory (about 2.5 GB for two tables of 2 million rows and 6 fields).

## Tests

```bash
cargo test --workspace
```

The test data is original; the expected results follow the documented behaviour of Qlik Sense.

## License

[MIT](LICENSE). The libraries it depends on keep their own licenses.
