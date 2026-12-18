# Script syntax

A script is a series of statements ending with `;`. Keywords are case-insensitive; names of fields, tables and
variables are case-sensitive. Code blocks marked `qlik` in this documentation are run as they are by loadcraft's
tests; those marked `qlik-excerpt` read files and are only checked.

## Comments and names

- Comments: `// to the end of the line`, `/* over several lines */`, and the `REM … ;` statement.
- A name containing spaces or special characters is written in square brackets `[Sale date]`, in double quotes
  `"Sale date"` or in backticks `` `Sale date` ``.
- String literals are written in single quotes: `'text'`. A single quote is doubled: `'it''s'`.
- A table is named with a label before the statement: `Sales: LOAD …`.

## LOAD

```qlik
Sales:
LOAD * INLINE [
Product, Quantity, Price
Coffee, 3, 2.5
Tea, 5, 1.8
];

Totals:
LOAD Product, Quantity * Price AS Amount
RESIDENT Sales
WHERE Quantity > 2
ORDER BY Product DESC;
```

Possible sources of a LOAD:

| Source | Form |
| --- | --- |
| File | `LOAD … FROM [path] (format…);` |
| Text in the script | `LOAD … INLINE [ … ];` (first line: field names, comma separator) |
| Table already loaded | `LOAD … RESIDENT Table;` |
| Generated rows | `LOAD … AUTOGENERATE n;` (with `RecNo()`, `IterNo()`, `WHILE`) |
| Split field | `LOAD … FROM_FIELD (Table, Field) (format…);` |
| Database | `SQL SELECT …;` or `SELECT …;` after a `CONNECT` |
| Next LOAD | A `LOAD` without a source reads the result of the statement that follows it (preceding load). |

Clauses:

- `LOAD DISTINCT …` removes duplicate rows from the result.
- `*` takes all the fields; it can be combined with other expressions: `LOAD *, Price * 2 AS Double`.
- `expression AS Name`; without `AS`, the name is the text of the expression.
- `WHERE condition`, `WHILE condition` (repeats each row as long as the condition is true, with `IterNo()`).
- `GROUP BY field, …` with aggregation functions in the expressions. The items of `GROUP BY` must be **fields**
  of the source, not expressions: compute those in a preceding LOAD.
- `ORDER BY field [ASC|DESC], …`: only with `RESIDENT`, as in Qlik.

### Preceding load

```qlik
Sales:
LOAD *, Year & '-' & Num(Month, '00') AS Period;
LOAD *, Year(Day) AS Year, Month(Day) AS Month;
LOAD Date(MakeDate(2024, 1, 1) + RecNo() * 40) AS Day AUTOGENERATE 5;
```

### Aggregation

```qlik
Facts:
LOAD * INLINE [
Customer, Amount
A, 10
A, 15
B, 7
];

ByCustomer:
LOAD Customer, Sum(Amount) AS Total, Count(Amount) AS Number, Concat(Amount, '+') AS Detail
RESIDENT Facts
GROUP BY Customer;
```

### WHILE and IterNo()

```qlik
Days:
LOAD Date(Start + IterNo() - 1) AS Day
WHILE Start + IterNo() - 1 <= End;
LOAD MakeDate(2024, 1, 1) AS Start, MakeDate(2024, 1, 10) AS End AUTOGENERATE 1;
```

## Automatic concatenation

A LOAD whose fields have exactly the same names as those of an existing table is **appended to that table**, even
with a different label. To prevent this: `NOCONCATENATE`. To concatenate tables with different fields:
`CONCATENATE (Table)`; missing fields are NULL.

```qlik
T: LOAD 1 AS a AUTOGENERATE 2;
U: LOAD 2 AS a AUTOGENERATE 1;          // appended to T: 3 rows, no table U
V: NOCONCATENATE LOAD 3 AS a AUTOGENERATE 1;
CONCATENATE (T) LOAD 4 AS a, 'x' AS b AUTOGENERATE 1;
```

Two tables that share fields stay separate (no synthetic key): each table is exported as it is.

## Prefixes

### JOIN and KEEP

`[INNER | LEFT | RIGHT | OUTER] JOIN [(Table)] LOAD …` joins the result to the named table (or to the last table
loaded) on **all fields with the same name**. With no word in front, `JOIN` is an `OUTER JOIN`.
`KEEP` filters both tables as the join would, without merging them.

```qlik
Orders:
LOAD * INLINE [
Num, Customer
1, A
2, B
3, Z
];
LEFT JOIN (Orders)
LOAD * INLINE [
Customer, Name
A, Alpha
B, Beta
];
```

### MAPPING and ApplyMap

A `MAPPING` table has two columns (key, value); it is used by `ApplyMap` and `MAP … USING`, then disappears at the
end of the script.

```qlik
Countries:
MAPPING LOAD * INLINE [
Code, Name
CH, Switzerland
FR, France
];

Customers:
LOAD Customer, ApplyMap('Countries', Code, 'Unknown') AS Country INLINE [
Customer, Code
A, CH
B, IT
];
```

`MAP Field USING MappingTable;` applies the mapping to each value of `Field` loaded afterwards;
`UNMAP Field;` or `UNMAP *;` stops it.

### CROSSTABLE

`CROSSTABLE (Attribute, Value [, n])` turns a cross table into rows: the first `n` fields (1 by default) are kept,
and each other column becomes a row with its name in `Attribute`.

```qlik
Budget:
CROSSTABLE (Month, Amount, 1)
LOAD * INLINE [
Department, Jan, Feb, Mar
Sales, 10, 12, 9
Purchasing, 4, 5, 6
];
```

### GENERIC

`GENERIC LOAD Object, Attribute, Value …` creates one table per attribute (`<label>.<attribute>`), each with the key
and a column named after the attribute.

### HIERARCHY and HIERARCHYBELONGSTO

```qlik
OrganisationChart:
HIERARCHY (Id, Parent, Name, ParentName, Name, Path, '/', Depth)
LOAD * INLINE [
Id, Parent, Name
1, , Management
2, 1, Finance
3, 2, Accounting
];
```

Arguments of `HIERARCHY`: node field, parent field, node name, then optionally: name of the parent field to create,
base name of the levels (`Name1`, `Name2`…), path field, path separator, depth field.
`HIERARCHYBELONGSTO (Id, Parent, Name, Ancestor, AncestorName [, Distance])` produces one row per node-ancestor
pair, the node itself included.

### INTERVALMATCH

`INTERVALMATCH (Field) LOAD Start, End RESIDENT Intervals;` links each value of `Field` (already loaded) to the
intervals containing it, bounds included. Extended form with keys:
`INTERVALMATCH (Field, Key1, …) LOAD Start, End, Key1, … RESIDENT …;`

```qlik
Events:
LOAD * INLINE [
Time
2
7
15
];
Shifts:
LOAD * INLINE [
Start, End, Shift
0, 8, Night
8, 16, Day
];
Link:
INTERVALMATCH (Time) LOAD Start, End RESIDENT Shifts;
```

### Other prefixes

| Prefix | Effect |
| --- | --- |
| `FIRST n` | Reads only the first `n` rows of the source. |
| `SAMPLE p` | Keeps each row with probability `p` (0 to 1). |
| `MERGE [ONLY] [(Seq, Var)] ON key, … CONCATENATE (Table)` | Applies operations (`Insert`, `Update`, `Delete`) to a table: “change data capture” loading. |
| `BUFFER`, `ADD`, `REPLACE` | Accepted and without effect (full reload). |
| `ONLY` | The LOAD is ignored, as in a full reload. |

## Files: format specification

`LOAD … FROM [path] (item, item, …);`

| Item | Meaning |
| --- | --- |
| `txt` or `csv` | Delimited text (default when the extension is neither .qvd nor Excel). |
| `fix` | Fixed width: `@start:end` fields in the LOAD. |
| `qvd` | QVD file (default for .qvd). |
| `ooxml`, `biff` | Excel .xlsx/.xlsm/.xlsb/.ods and .xls (default depending on the extension). |
| `embedded labels` | The first line contains the names (default). |
| `explicit labels` | Accepted, treated like `embedded labels`. |
| `no labels` | No header: the fields are called `@1`, `@2`… |
| `delimiter is ';'` | Separator: one character, `'\t'`, `'\x09'`, `spaces`. Default: comma. |
| `msq` | Modern quotes (a quoted value may contain the separator and line breaks). |
| `no quotes` | Quotes are ordinary characters. |
| `utf8`, `unicode`, `ansi`, `oem`, `mac`, `codepage is 1252` | Encoding. If not given: UTF-8 if the file is valid, otherwise Windows-1252; the BOM is recognised. |
| `header is n lines` | Lines to skip before the header. |
| `record is n lines` | A logical row spans `n` lines. |
| `comment is '#'` | Lines starting with this text are ignored. |
| `table is [Sheet]` | Excel sheet (name, `Sheet$`, or `@2` for the second one). First sheet by default. |

Formats refused with a message: `dif`, `html`, `xml`, `xmlsimple`, `kml`, `qvx`, `parquet`, `json`, `url is`,
`filters`, `compression`.

```qlik-excerpt
Customers:
LOAD CustomerID, Name, Country
FROM [data/customers.csv] (txt, utf8, embedded labels, delimiter is ';', msq);

Stock:
LOAD * FROM [data/stock.xlsx] (ooxml, embedded labels, table is [Inventory]);

History:
LOAD * FROM [lib://Data/history.qvd] (qvd)
WHERE Year(Day) >= 2023;

All:
LOAD *, FileBaseName() AS Source FROM [data/sales_*.csv] (txt, embedded labels, delimiter is ';');
```

The `*` and `?` wildcards are allowed in the file **name** (not in folders): each file found is read in turn, in
alphabetical order, and concatenated. `FileName()`, `FileBaseName()`, `FilePath()`… give the current file.

## SQL SELECT and connections

```qlik-excerpt
LIB CONNECT TO 'Warehouse';
Items:
LOAD Code, Upper(Label) AS Label;
SQL SELECT code AS Code, label AS Label FROM items WHERE active = 1;
DISCONNECT;
```

`ODBC CONNECT TO Name`, `OLEDB CONNECT TO Name` and `CONNECT TO Name` are equivalent; everything after the name
(`(XUserId is …)`) is ignored. The text of the SELECT is sent to the database as it is. SQLite columns declared as
DATE or TIMESTAMP become Qlik dates.

## Variables

- `SET v = text;` assigns the text as it is (without evaluating it). `SET v = ;` empties the variable.
- `LET v = expression;` evaluates the expression.
- `$(v)` is replaced by the value **before** the statement is parsed (textual expansion). An undefined variable
  gives an empty string and a warning.
- `$(=expression)` is replaced by the result of the expression.
- `$(#v)` is replaced by the numeric value of `v`, written with a decimal point (0 if it is not a number).
- `$(Function(arg1, arg2))` calls a variable with parameters: `$1`, `$2`… in its text are replaced.
- In an expression, a variable can also be used directly by name when no field has that name.

```qlik
SET vThreshold = 100;
LET vYear = Year(MakeDate(2024, 6, 1));
SET Double = ($1 * 2);
T: LOAD $(vYear) AS Year, $(Double(21)) AS Answer, $(=1+1) AS Two AUTOGENERATE 1;
TRACE Threshold: $(vThreshold), year $(vYear);
```

### System variables

| Variable | Purpose | Default value |
| --- | --- | --- |
| `ThousandSep`, `DecimalSep` | Separators of numbers read and displayed | `,` and `.` |
| `MoneyThousandSep`, `MoneyDecimalSep`, `MoneyFormat` | Money format | |
| `DateFormat`, `TimeFormat`, `TimestampFormat` | Formats for reading and displaying dates | `YYYY-MM-DD`, `hh:mm:ss`, `YYYY-MM-DD hh:mm:ss[.fff]` |
| `MonthNames`, `LongMonthNames`, `DayNames`, `LongDayNames` | Names used by the `MMM`, `MMMM`, `WWW`, `WWWW` formats | English |
| `FirstWeekDay` | First day of the week (0 = Monday … 6 = Sunday) | 0 |
| `BrokenWeeks`, `ReferenceDay` | Week calculation of `Week()` | ISO |
| `FirstMonthOfYear` | Start of the financial year for `YearStart`, `QuarterStart`… | 1 |
| `NullDisplay`, `NullInterpret`, `NullValue` | Null values displayed, read and replaced | |
| `Verbatim` | 1: keep the spaces around values read | 0 |
| `ErrorMode` | 1: stop on error; 0: error ignored and logged | 1 |
| `ScriptError`, `ScriptErrorCount`, `ScriptErrorList` | Last ignored error, number of errors and their list | |

Qlik scripts usually start with a block of regional `SET` statements (see the `common` example): keep it, as it
determines how dates and numbers are read.

### Including files

`$(Include=path);` inserts another script file (ignored with a warning if it is missing);
`$(Must_Include=path);` fails if it is missing.

## Control structures

```qlik
SET vMode = full;

IF '$(vMode)' = 'full' THEN
  TRACE Full mode;
ELSEIF '$(vMode)' = 'fast' THEN
  TRACE Fast mode;
ELSE
  TRACE Unknown mode;
END IF

FOR i = 1 TO 3 STEP 1
  TRACE Pass $(i);
NEXT i

FOR EACH vFruit IN 'Apple', 'Pear'
  TRACE $(vFruit);
NEXT vFruit

LET n = 0;
DO WHILE n < 3
  LET n = n + 1;
LOOP

SWITCH '$(vMode)'
CASE 'full'
  TRACE Full choice;
DEFAULT
  TRACE Other choice;
END SWITCH

SUB Log (vTable)
  TRACE $(vTable): nothing to report;
END SUB

CALL Log ('Sales');
```

- `FOR EACH x IN FileList('data/*.csv')`, `DirList('data/*')`, `FieldValueList('Field')` iterate over files,
  folders or the values of a field.
- `DO UNTIL …` / `LOOP WHILE …` / `LOOP UNTIL …` are accepted.
- `EXIT FOR`, `EXIT DO`, `EXIT SUB`, `EXIT SCRIPT`; each accepts `WHEN condition` or `UNLESS condition`.
- A statement can be preceded by `WHEN condition` or `UNLESS condition`.
- The parameters of a `SUB` are passed by value; a `SUB` can be defined after it is called.

## Statements on tables and fields

| Statement | Effect |
| --- | --- |
| `DROP TABLE[S] A, B;` | Drops tables. |
| `DROP FIELD[S] f1, f2 [FROM T1, T2];` | Drops fields, everywhere or in certain tables. |
| `RENAME TABLE A TO B;` / `RENAME FIELD a TO b;` | Renames; several pairs separated by commas. |
| `RENAME FIELDS USING Mapping;` / `RENAME TABLES USING Mapping;` | Renames according to a mapping table. |
| `ALIAS a AS b;` | Renames `a` to `b` in all following LOADs. |
| `QUALIFY *;` / `QUALIFY f;` / `UNQUALIFY f;` | Prefixes the loaded fields with `Table.`. |
| `NULLASVALUE f;` / `NULLASNULL f;` | Replaces the NULLs of these fields with `NullValue`. |
| `AUTONUMBER f1, f2 [USING Context];` | Replaces the values with integers 1, 2, 3… |
| `COMMENT TABLE T WITH 'text';` | Table comment, carried over as the `COMMENT` of the MySQL table (MySQL export or .sql in the mysql dialect). |
| `DIRECTORY folder;` | Base folder of the relative paths that follow; `DIRECTORY;` returns to the initial folder. |
| `TRACE text;` | Writes to the log. |
| `SLEEP ms;` | Waits `ms` milliseconds (one hour at most). |
| `STORE T INTO file.qvd (qvd);` | Writes a table as a QVD. |
| `STORE f1, f2 FROM T INTO file.csv (txt, delimiter is ';');` | Writes a table or certain fields as text (UTF-8 with BOM). |
| `SECTION ACCESS;` / `SECTION APPLICATION;` | Tables loaded in the access section are not exported. |

```qlik
T: LOAD RecNo() AS Id, 'Name ' & RecNo() AS Name AUTOGENERATE 3;
RENAME FIELD Name TO Label;
COMMENT TABLE T WITH 'Demonstration table';
U: NOCONCATENATE LOAD Id AS Key RESIDENT T;
DROP TABLE U;
DROP FIELD Label FROM T;
```

Statements ignored with a warning: `TAG`, `UNTAG`, `SEARCH`, `LOOSEN TABLE`, `STAR IS`, `DERIVE`, `DECLARE`,
`FORCE`, `FLUSHLOG`, `COMMENT FIELD`.

## Expressions

- Operators: `+ - * /`, `&` (concatenation), `= <> < <= > >=`, `AND OR NOT XOR`, `LIKE` (`*` and `?` wildcards),
  `PRECEDES`, `FOLLOWS`, bitwise operators `BITAND BITOR BITXOR BITNOT >> <<`.
- True is -1, false is 0. A non-zero value is true.
- Text comparisons with `=` are case-insensitive; so is `LIKE`.
- Arithmetic operations on NULL give NULL; `&` treats NULL as an empty string.
- Number literals are written with a decimal point whatever the value of `DecimalSep`.

## Dual values

A Qlik value can be both a number and a text: a date (45292 and `01.01.2024`), a month (1 and `Jan`),
`Dual('High', 3)`, or a number read with its zeros (`007`). loadcraft keeps both forms during the script; the export
then chooses according to `dual` (“export” chapter).
