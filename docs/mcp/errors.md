# Errors, limits and differences from Qlik

## Reading an error message

A run-time error looks like this:

```text
Line 42: Field not found: “Amount” in “Sales”
    > Totals: LOAD Customer, Sum(Amount) AS Total RESIDENT Sales GROUP BY Customer
```

- The line number is that of the script (includes counted, at the start of the statement).
- The `>` line shows the statement **after** replacement of the `$(variables)`: this is often where an empty or
  malformed variable shows up.
- The log (in the `run_script` response) shows what happened before: tables loaded, `TRACE`, warnings.

## Common errors and remedies

### Files

| Message | Cause and remedy |
| --- | --- |
| `File not found` / `Reading …` | Check with `list_files`. Paths start from the script's folder, then from `DIRECTORY`. |
| `Windows path “C:”: map it to a local folder` | Add `path_map`, e.g. `{"C:\\Qlik": "qlik"}`. |
| `lib://…` reads from the wrong place | Add `libs`, e.g. `{"DataFiles": "data"}`. |
| `Access denied: … is outside the allowed folder` | The path leaves the server's root folder: impossible through MCP. Ask the user to copy the file into the root. |
| `Unsupported web source` | URLs (`http://`, `ftp://`) are not read: the file must be downloaded into the root. |
| `Wildcard not supported in a folder name` | `*` is only allowed in the file name; use `FOR EACH d IN DirList(…)`. |
| `Sheet “X” not found … (sheets: …)` | Correct `table is` using the list given or `inspect_file`. |
| `Unsupported character set` | Use `utf8`, `ansi` or `codepage is 1252`, etc. |
| Garbled accents (`Ã©`) | Wrong encoding: `inspect_file` shows the encoding; specify `utf8` or `codepage is 1252`. |
| A single column instead of several | Wrong separator: add `delimiter is ';'` (see `inspect_file`). |
| `STORE: folder … does not exist` | The destination folder of a STORE must exist. |

### Fields and tables

| Message | Cause and remedy |
| --- | --- |
| `Field not found: “X” in “T”` | Check case and spelling (field names are case-sensitive), and any `QUALIFY`. |
| `Table not found` | The table may have been concatenated to another one (same field list): use `NOCONCATENATE`. |
| An expected table does not exist at the end | Automatic concatenation, `DROP TABLE`, or a `MAPPING` table (never exported). |
| Duplicate rows after a join | `JOIN` links on **all** fields with the same name; rename those that must not act as a key. |
| `GROUP BY` refused on an expression | Compute the expression in a preceding LOAD, then group by the field. |
| Unexpected NULL values | `ApplyMap` without a default, `If` without `else`, unrecognised date (see below). |

### Numbers and dates

| Symptom | Cause and remedy |
| --- | --- |
| Dates as text, `text` column in the preview | The format does not match `DateFormat`: use `Date#(field, 'DD/MM/YYYY')` or set `SET DateFormat`. |
| Numbers read as text (`1'234.50`) | Set `SET ThousandSep` and `SET DecimalSep` as in the original script, or use `Num#(field, '#,##0.00', '.', '''')`. |
| Months in English (`Jan`) | Set `SET MonthNames` (and `DayNames`) as in the regional block of the Qlik script. |
| `text` column that should be numeric | A single non-numeric value is enough; look for values such as `-`, `n/a`, or a repeated header. |

### Syntax

| Message | Cause and remedy |
| --- | --- |
| `Line N: … expected` | Forgotten semicolon, unclosed parenthesis or bracket, extra comma before `FROM`. |
| `Line N: IF without END IF / FOR without NEXT / DO without LOOP …` | Unclosed control block: the line is where it was opened. |
| `Unknown or unsupported function: f()` | Typo, chart function, or function missing from the “functions” chapter. |
| `Undefined variable: $(v)` (warning) | The variable is empty: the resulting statement is often wrong. Define it with `variables` or a `SET`. |

### Databases

| Message | Cause and remedy |
| --- | --- |
| `Connection “X” is not configured` (warning) | The connection was not declared when the server started: tell the user. |
| `Only read queries are executed` | The script attempts an `INSERT`, `UPDATE`, `DELETE`… through `SQL`: refused. |
| `Table “X” already exists: nothing was changed` | Destination already populated: choose `if_exists` `replace` or `append` with the user's consent. |
| `Unknown MySQL destination` | Use a name from the list given in the message. |

### ErrorMode

`SET ErrorMode = 0;` makes the errors that follow be ignored: each one is logged (“Error ignored”), counted in
`ScriptErrorCount` and `ignored_errors`, and the run continues. `SET ErrorMode = 1;` restores stopping on error.
A non-zero `ignored_errors` is worth reporting to the user.

## Not supported

These items cause an explicit error:

- Statements: `BINARY`, `DIRECT QUERY`, `SQLTABLES`, `SQLCOLUMNS`, `SQLTYPES`.
- `EXECUTE`: refused by the MCP server.
- File formats: DIF, HTML, XML, KML, QVX, Parquet, JSON; web files (`URL is`); `filters`, `compression` in the
  format specification.
- Functions: set analysis, chart functions (`Aggr`, `Above`, `RowNo(TOTAL)`…), geographic functions, JSON,
  windowing (`Window`), statistical distributions and tests (`NormDist`, `TTest`…), extensions (SSE).

Statements accepted but **without effect** (warning in the log): `TAG`, `UNTAG`, `SEARCH`, `LOOSEN TABLE`,
`STAR IS`, `DERIVE`, `DECLARE`, `FORCE`, `FLUSHLOG`, `COMMENT FIELD`, `COMMENT TABLE … USING`.
Prefixes without effect: `BUFFER`, `ADD`, `REPLACE`; `ONLY` causes the LOAD to be ignored.

## Known differences from Qlik

- **No associative model**: tables are exported as they are, without synthetic keys or link tables. Two tables
  sharing several fields remain two tables.
- **Hash128/160/256**: same length as in Qlik, but **different** values. Do not compare them with hashes
  computed by Qlik.
- **SECTION ACCESS**: access rights tables are not exported and no filtering is applied.
- **ORDER BY** is only applied to RESIDENT loads (as in Qlik); the row order of an exported table follows the
  load order.
- **Automatic concatenation and field order**: identical to Qlik; a concatenated table keeps the field order of
  the first one.
- **Memory**: all data is in memory (about 2.5 GB for two tables of 2 million rows and 6 fields). For a large
  volume, test first with the `FIRST 1000` prefix.
- **Text comparison**: `=` and `LIKE` ignore case, `Match` respects it, as in Qlik.
- **Displayed values**: the text of a dual value depends on the regional variables (`DateFormat`…) at load time,
  as in Qlik.
- `OSUser()`, `ComputerName()`, `GetFolderPath()` return information about the machine running loadcraft, not
  about a Qlik server.
