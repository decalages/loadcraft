# Agent guide

loadcraft runs Qlik load scripts (QlikView, Qlik Sense) without Qlik. It reads the sources (CSV and text files,
Excel, QVD, SQLite or MySQL databases), applies the script statement by statement, then saves the resulting
tables to SQL or CSV. There is no associative model, no charts and no set analysis: only the **load script**
matters.

## Recommended workflow

1. **Discover the files**: `list_files` (with `pattern`, e.g. `*.qvs` or `*.qvd`, and `recursive`).
2. **Understand the sources**: `inspect_file` on each file the script reads. For a QVD: table name, fields and
   row count. For an Excel file: sheets and first rows. For a text file: encoding, likely separator and
   suggested LOAD.
3. **Check**: `check_script` finds syntax errors, badly closed blocks and unknown functions without running
   anything, with their line numbers.
4. **Run as a preview**: `run_script` **without** `destination`. The response gives each table (columns,
   expected SQL type, row count, first rows) and the log (TRACE, warnings).
5. **Save**: `run_script` with `destination`. Tell the user what will be written and where before doing it,
   especially with `if_exists: "replace"`.

To write or fix a script: `get_documentation` with `query` (e.g. “applymap”, “crosstable”, “date format”) and
`get_example` for complete commented scripts.

## Tools

### check_script

Arguments: `script` (text) or `path` (.qvs file relative to the root).
Returns `ok` and the `problems` list, each message starting with “Line N:”. Statements containing `$(…)` are
only parsed at run time, because their text depends on variables.

### run_script

Main arguments:

| Argument | Purpose |
| --- | --- |
| `script` or `path` | The script. With both, `path` only gives the base folder of relative paths. |
| `preview_rows` | Preview rows per table (20 by default, capped by the server). |
| `tables` | Keep only these tables, for both the preview and the save. |
| `variables` | Variables set before the script, like `SET`. E.g. `{"vYear": "2024"}`. |
| `libs` | `lib://NAME/...` connections → folder relative to the root. |
| `path_map` | Windows prefixes → relative folder, e.g. `{"C:\\Qlik\\Data": "data"}`. |
| `destination` | `{type: "none"}` (default), `sqlite`, `sql`, `csv` or `mysql`; see the “export” chapter. |
| `if_exists` | `fail` (default), `replace` or `append`. |
| `dual` | Handling of dual values: `auto` (default), `text`, `num`, `both`. |
| `table_prefix` | Prefix added to the names of the saved tables. |

Result: readable text and a structured object `{tables: [{name, rows, columns: [{name, type}], preview}],
ignored_errors, saved: {ok, done | error}, log: [{level, message}]}`.

If the script fails, the response is an error (`isError: true`) containing the message, the script line at
fault, the faulty statement and the log. **Nothing is saved** to the destination when the script fails. Files
written by `STORE` before the error stay in place.

A long run can be cancelled with the MCP notification `notifications/cancelled`: the engine stops at the next
checkpoint and saves nothing.

### save_script

Writes a script to a `.qvs` file in the root folder (`path`, `script`). An existing file is only replaced with
`overwrite: true`: ask for the user's consent first. Only `.qvs` files can be written; the script is not run.

### get_documentation

Without arguments: the table of contents. `topic`: a whole chapter (`guide`, `syntax`, `functions`, `export`,
`errors`). `query`: the sections containing all the requested words, ignoring case and accents. The chapters
are also MCP resources: `loadcraft://docs/<chapter>`.

### get_example

Without arguments: the list of example scripts. With `name`: the text of the script. Also available as
`loadcraft://examples/<name>` resources.

### list_files and inspect_file

Read-only exploration of the root folder. Hidden files and links pointing outside the root are omitted.

## Paths and root folder

The server is started on a **root folder**. All paths given to the tools are relative to this folder, and no
file outside it can be read or written: neither by the tools nor by the script itself (`FROM`,
`$(Include=…)`, `STORE`, `DIRECTORY`, `FileList`, destinations). `..` and symbolic links that leave the root
are refused with the message “Access denied: … is outside the allowed folder”.

In a script, a relative path starts from the script's folder (or from the root when the script is passed as
text without `path`), then from the folder set by `DIRECTORY`.

Qlik scripts often contain Windows paths or `lib://` connections:

- `lib://Data/sales.qvd`: if `libs` contains `Data`, the path starts from that folder; otherwise from a `Data`
  subfolder of the base folder if it exists; otherwise from the base folder itself. The Qlik Cloud form
  `lib://Space:Connection/...` is understood.
- `C:\Qlik\Data\sales.qvd`: an absolute Windows path must be mapped to a folder with `path_map`, otherwise the
  error says what to do. `\` is accepted everywhere.
- The case of file names is ignored when the exact file does not exist, because the scripts come from Windows.

## SQL connections in the script

The `SQL SELECT` statements of a script read a database named by `LIB CONNECT TO 'Name'` or
`ODBC CONNECT TO Name`. These connections are **declared when the server starts** by the administrator
(`--connect Name=URL`); an agent can neither create them nor see their passwords. An undeclared connection
produces a warning, and the SELECT that follows fails. Only read queries (`SELECT`, `WITH`, `SHOW`, `DESCRIBE`,
`VALUES`) are executed.

Likewise, a MySQL destination is chosen by name among those declared at startup (`--mysql Name=URL`); the list
is in the enumeration of `destination.connection` in `run_script`.

## Limits to know about

- `EXECUTE` (system command) is always refused by the MCP server.
- All data is held in memory: about 2.5 GB for two tables of 2 million rows and 6 fields.
- The server handles requests one at a time, except `run_script`, which runs separately so that it can be
  cancelled.
- The “errors” chapter lists what is not supported and the known differences from Qlik.

## Good practice

- Always start with a preview without a destination; only write with the user's consent.
- With `preview_rows` set to 0, only the columns and the row count are returned: useful for a large script.
- To isolate a problem, run an excerpt of the script with `script` (and `path` to keep the same base folder)
  rather than changing the file.
- `TRACE` is the simplest way to see the value of a variable during the run.
- Warnings in the log (ignored statement, undefined variable, connection not configured) often explain an
  unexpected result: read them.
