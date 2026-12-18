# Script functions

Function names are case-insensitive. Arguments in square brackets are optional.
A function missing from this chapter is not supported: `check_script` reports it.

## Aggregation

Usable in a LOAD with `GROUP BY` (or without, to aggregate the whole source into one row). `DISTINCT` before the
argument counts each value only once: `Count(DISTINCT Customer)`. NULLs are ignored.

| Function | Result |
| --- | --- |
| `Sum(x)` | Sum. |
| `Avg(x)` | Average. |
| `Min(x [, rank])`, `Max(x [, rank])` | Smallest / largest numeric value, or the n-th. |
| `Count(x)` | Number of values. `Count(*)` counts the rows. |
| `Only(x)` | The value if it is unique in the group, otherwise NULL. |
| `Mode(x)` | Most frequent value (NULL if tied). |
| `FirstValue(x)`, `LastValue(x)` | First / last value in load order. |
| `FirstSortedValue(x, sort [, rank])` | Value of `x` on the row where `sort` is smallest (`-sort`: largest). |
| `Concat(x [, separator [, sort]])` | Values joined end to end, sorted by `sort` if given. |
| `MinString(x)`, `MaxString(x)` | First / last text in alphabetical order. |
| `NumericCount(x)`, `TextCount(x)`, `NullCount(x)`, `MissingCount(x)` | Number of numeric, text, null, non-numeric values. |
| `Stdev(x)`, `Sterr(x)` | Sample standard deviation, standard error. |
| `Skew(x)`, `Kurtosis(x)` | Skewness, kurtosis. |
| `Median(x)` | Median. |
| `Fractile(x, p)`, `FractileExc(x, p)` | Quantile `p` (0 to 1), inclusive or exclusive. |
| `Correl(y, x)` | Correlation coefficient. |
| `LINEST_M(y, x)`, `LINEST_B(y, x)`, `LINEST_R2(y, x)` | Slope, intercept and R² of the linear regression. |
| `NPV(rate, cash_flow)`, `IRR(cash_flow)` | Net present value, internal rate of return (periodic cash flows). |
| `XNPV(rate, cash_flow, date)`, `XIRR(cash_flow, date)` | Same calculations with dates. |

```qlik
Facts:
LOAD * INLINE [
Region, Month, Amount
North, 1, 100
North, 2, 140
South, 1, 80
South, 1, 80
];

Stats:
LOAD Region,
     Sum(Amount) AS Total,
     Count(DISTINCT Month) AS MonthCount,
     FirstSortedValue(Month, -Amount) AS BestMonth,
     Concat(DISTINCT Amount, ', ', Amount) AS Values,
     Median(Amount) AS MedianAmount
RESIDENT Facts
GROUP BY Region;
```

## Control and conditions

| Function | Result |
| --- | --- |
| `If(condition, then [, else])` | Without `else`, NULL when the condition is false. |
| `Alt(v1, v2, …)` | First **numeric** value; otherwise the last one. |
| `Coalesce(v1, v2, …)` | First non-null value. |
| `Pick(n, v1, v2, …)` | The n-th value. |
| `Match(x, v1, v2, …)` | Position of `x` in the list (case-sensitive), otherwise 0. |
| `MixMatch(x, v1, …)` | Same, case-insensitive. |
| `WildMatch(x, pattern1, …)` | Same with the `*` and `?` wildcards, case-insensitive. |
| `Class(x, width [, label [, offset]])` | Interval containing `x`, e.g. `0 <= x < 10`. |
| `IsNull(x)`, `IsNum(x)`, `IsText(x)` | True (-1) or false (0). |
| `EmptyIsNull(x)` | NULL if `x` is an empty string. |
| `Null()`, `True()`, `False()` | NULL, -1, 0. |

## Rows and records

| Function | Result |
| --- | --- |
| `RecNo()` | Number of the row read from the source (starting at 1). |
| `RowNo()` | Number of the row in the resulting table (rows dropped by `WHERE` are not counted). |
| `IterNo()` | Current pass of a `WHILE` clause (starting at 1). |
| `Previous(expr)` | Value of `expr` on the previous row read (NULL on the first one). |
| `Peek(field [, row [, table]])` | Value of a field already loaded. `row`: 0 = first, -1 = last (default), -2 = last but one. Without a table: the table being loaded. |
| `Exists(field [, value])` | True if the value (or the current value of the field) has already been loaded into this field, in any table. |
| `Lookup(result_field, search_field, value [, table])` | First row of the table where `search_field = value`. |
| `FieldValue(field, n)` | n-th distinct value of the field, in order of appearance. |
| `FieldIndex(field, value)` | Position of the value among the distinct values (0 if missing). |
| `FieldValueCount(field)` | Number of distinct values. |
| `AutoNumber(expr [, context])` | Integer 1, 2, 3… assigned to each distinct value. |
| `AutoNumberHash128(a, b, …)`, `AutoNumberHash256(a, b, …)` | Same for a combination of values. |
| `ApplyMap('Mapping', expr [, default])` | Value associated in a MAPPING table; `default` (or `expr` itself) if missing. |
| `MapSubString('Mapping', text)` | Replaces each mapping key found in the text with its value. |

```qlik
Movements:
LOAD Day, Amount,
     RangeSum(Amount, Peek('RunningTotal')) AS RunningTotal,
     If(RowNo() = 1, 0, Amount - Previous(Amount)) AS Change,
     AutoNumber(Day) AS DayId
INLINE [
Day, Amount
1, 10
2, 15
3, 12
];

New:
LOAD * INLINE [
Day
3
4
] WHERE NOT Exists(Day);
```

## Text

| Function | Result |
| --- | --- |
| `Len(s)` | Number of characters. |
| `Left(s, n)`, `Right(s, n)` | First / last n characters. |
| `Mid(s, start [, n])` | Substring (first character = 1). |
| `Index(s, pattern [, n])` | Position of the n-th occurrence (negative n: from the end), otherwise 0. |
| `SubField(s, separator [, n])` | n-th piece (negative n: from the end). **Without n, in a LOAD: one row per piece.** |
| `TextBetween(s, before, after [, n])` | Text between two delimiters. |
| `Upper(s)`, `Lower(s)`, `Capitalize(s)` | Upper case, lower case, capitalised initials. |
| `Trim(s)`, `LTrim(s)`, `RTrim(s)` | Spaces removed. |
| `Repeat(s, n)` | Repeats. |
| `Replace(s, from, to)` | Replaces all occurrences. |
| `PurgeChar(s, characters)`, `KeepChar(s, characters)` | Removes / keeps only these characters. |
| `SubStringCount(s, pattern)` | Number of occurrences. |
| `FindOneOf(s, characters [, n])` | Position of the n-th occurrence of any of the characters. |
| `Chr(n)`, `Ord(s)` | Character of a Unicode code point, and the reverse. |
| `LevenshteinDist(a, b)` | Edit distance. |
| `Hash128(…)`, `Hash160(…)`, `Hash256(…)` | Hash of the arguments (see “errors”: different from Qlik). |
| `Evaluate(s)` | Evaluates the text as an expression. |

```qlik
Words:
LOAD Id, SubField(List, ';') AS Word INLINE [
Id, List
1, a;b;c
2, d
];

Texts:
LOAD Capitalize(Trim(Name)) AS Name,
     SubField(Email, '@', 2) AS Domain,
     TextBetween(Code, '<', '>') AS Inner,
     KeepChar(Phone, '0123456789') AS Digits,
     Index(Email, '.', -1) AS LastDot
INLINE [
Name, Email, Code, Phone
'  jean dupont ', jean@example.ch, X<42>Y, +41 (0)22 555 00 00
];
```

## Numbers and mathematics

| Function | Result |
| --- | --- |
| `Round(x [, step [, offset]])` | Rounds to the nearest multiple of `step` (1 by default). |
| `Ceil(x [, step [, offset]])`, `Floor(x [, step [, offset]])` | Rounds up / down. |
| `Frac(x)`, `Fabs(x)`, `Sign(x)` | Fractional part, absolute value, sign. |
| `Div(a, b)`, `Mod(a, b)`, `Fmod(a, b)` | Integer division, positive remainder, remainder with the sign of `a`. |
| `Even(n)`, `Odd(n)` | Even, odd. |
| `Fact(n)`, `Combin(n, k)`, `Permut(n, k)` | Factorial, combinations, permutations. |
| `BitCount(n)` | Number of bits set to 1. |
| `Exp`, `Log`, `Log10`, `Sqr`, `Sqrt`, `Pow(x, y)` | Exponential, logarithms, square, square root, power. |
| `Sin`, `Cos`, `Tan`, `ASin`, `ACos`, `ATan`, `ATan2(y, x)`, `SinH`, `CosH`, `TanH` | Trigonometry (radians). |
| `Pi()`, `E()` | Constants. |
| `Rand()` | Random number between 0 and 1. |
| `RGB(r, g, b)`, `ARGB(a, r, g, b)` | Colour as an integer. |

### Range functions (on a list of arguments)

`RangeSum`, `RangeAvg`, `RangeMin`, `RangeMax`, `RangeCount`, `RangeOnly`, `RangeMode`, `RangeStdev`,
`RangeNullCount`, `RangeNumericCount`, `RangeTextCount`, `RangeMissingCount`, `RangeMinString`,
`RangeMaxString`, `RangeFractile(p, v1, …)`, `RangeCorrel(x1, y1, x2, y2, …)`, `RangeSkew`, `RangeKurtosis`,
`RangeNPV(rate, v1, …)`, `RangeIRR(v1, …)`.
They ignore non-numeric values; `RangeSum` treats NULL as 0 (useful with `Peek`).

### Finance

`FV(rate, periods, payment [, present_value [, type]])`, `PV(rate, periods, payment [, future_value
[, type]])`, `PMT(rate, periods, present_value [, future_value [, type]])`, `NPer(rate, payment,
present_value [, future_value [, type]])`, `Rate(periods, payment, present_value [, future_value
[, type]])`. `type`: 0 = payment at the end of the period (default), 1 = at the beginning.

## Formatting and interpretation

**Formatting** functions keep the number and change the displayed text (dual value); **interpretation** functions
(with `#`) read a text according to a format.

| Function | Result |
| --- | --- |
| `Num(x [, format [, decimal_sep [, thousand_sep]]])` | Number displayed according to the format, e.g. `'#,##0.00'`, `'000'`, `'0.0%'`. |
| `Money(x [, format …])` | According to `MoneyFormat`. |
| `Date(x [, format])`, `Time(x [, format])`, `Timestamp(x [, format])` | Date, time, timestamp displayed. |
| `Interval(x [, format])` | Duration, e.g. `'hh:mm'` or `'D hh:mm'`. |
| `Dual(text, number)` | Explicit dual value. |
| `Text(x)` | The text only (the numeric form is lost). |
| `Num#(s [, format [, decimal_sep [, thousand_sep]]])`, `Money#(s …)` | Reads a number. |
| `Date#(s [, format])`, `Time#(s [, format])`, `Timestamp#(s [, format])`, `Interval#(s [, format])` | Reads a date, a time… |

Date format codes: `YYYY` `YY` (year), `M` `MM` (month), `MMM` `MMMM` (short / long name according to `MonthNames` /
`LongMonthNames`), `D` `DD` (day), `WWW` `WWWW` (day name), `h` `hh` (hour), `mm` (minutes), `ss` (seconds), `fff`
(milliseconds), `TT` (AM/PM). Text in square brackets `[.fff]` is optional when reading.

Dates are numbers of days since 30 December 1899; the time is the fractional part.

```qlik
SET DateFormat = 'DD.MM.YYYY';
SET MonthNames = 'Jan;Feb;Mar;Apr;May;Jun;Jul;Aug;Sep;Oct;Nov;Dec';
Formats:
LOAD Date#(Text, 'DD/MM/YYYY') AS Day,
     Date(Date#(Text, 'DD/MM/YYYY'), 'D MMM YYYY') AS Displayed,
     Num(Amount, '#,##0.00', '.', '''') AS Amount,
     Num#('1''234,50', '#,##0.00', ',', '''') AS Parsed,
     Interval(0.75, 'hh:mm') AS Duration,
     Dual('High', 3) AS Level
INLINE [
Text, Amount
31/12/2024, 1234.5
];
```

## Dates and times

### Components and construction

| Function | Result |
| --- | --- |
| `Year(d)`, `Month(d)`, `Day(d)`, `Hour(d)`, `Minute(d)`, `Second(d)` | Components. `Month` returns a dual (1 and `Jan`). |
| `Week(d)`, `WeekYear(d)` | Week and year of the week (ISO by default). |
| `WeekDay(d)` | Day of the week, dual (0 = Monday depending on `FirstWeekDay`, and its name). |
| `DayNumberOfYear(d)`, `DayNumberOfQuarter(d)` | Position of the day in the year / quarter. |
| `MakeDate(y [, m [, d]])`, `MakeTime(h [, m [, s]])`, `MakeWeekDate(y [, week [, day]])` | Build a date or a time. |
| `AddMonths(d, n [, mode])`, `AddYears(d, n)` | Shift, end of month respected. |
| `Age(at_date, birth_date)` | Age in completed years. |
| `SetDateYear(d, y)`, `SetDateYearMonth(d, y, m)` | Changes the year (and the month). |
| `Today()`, `Now()`, `LocalTime()`, `UTC()`, `GMT()` | Today's date, local or universal timestamp. |
| `ReloadTime()` | Start of the script run. |
| `TimeZone()` | Time zone, e.g. `GMT+01:00`. |
| `ConvertToLocalTime(timestamp [, place])` | UTC timestamp converted to a time zone (`'Europe/Zurich'`, `'GMT+02:00'`…). |

### Start, end and name of a period

For each period, three functions: `…Start(d [, offset [, …]])` (first instant), `…End(…)` (last instant) and
`…Name(…)` (label). `offset`: -1 = previous period, 1 = next.

| Period | Functions | Extra arguments |
| --- | --- | --- |
| Year | `YearStart`, `YearEnd`, `YearName` | `[, first_month]` |
| Quarter | `QuarterStart`, `QuarterEnd`, `QuarterName` | `[, first_month]` |
| Month | `MonthStart`, `MonthEnd`, `MonthName` | |
| Group of n months | `MonthsStart(n, d …)`, `MonthsEnd(n, d …)`, `MonthsName(n, d …)` | `[, first_month]` |
| Week | `WeekStart`, `WeekEnd`, `WeekName` | `[, first_day]` |
| Lunar week (7 days from 1 January) | `LunarWeekStart`, `LunarWeekEnd`, `LunarWeekName` | `[, first_day]` |
| Day | `DayStart`, `DayEnd`, `DayName` | `[, day_start_fraction]` |

### Belonging to a period

`InYear(d, base, offset [, first_month])`, `InYearToDate(…)`, `InQuarter`, `InQuarterToDate`, `InMonth`,
`InMonthToDate`, `InMonths(n, d, base, offset [, first_month])`, `InMonthsToDate(…)`, `InWeek(d, base,
offset [, first_day])`, `InWeekToDate`, `InLunarWeek`, `InLunarWeekToDate`, `InDay(d, base, offset
[, day_start])`, `InDayToTime`, and `YearToDate(d [, offset [, first_month [, today]]])`.
True if `d` falls in the period containing `base` (shifted by `offset` periods); the `…ToDate` variants stop at the
same day as `base`.

### Working days

`NetWorkDays(start, end [, holiday1, holiday2, …])` counts the days from Monday to Friday, bounds included, minus
the holidays. `FirstWorkDate(end, day_count [, holidays…])` and `LastWorkDate(start, day_count
[, holidays…])` compute the date that leaves `day_count` working days.

```qlik
SET DateFormat = 'DD.MM.YYYY';
Calendar:
LOAD Day,
     Year(Day) AS Year,
     'Q' & Ceil(Month(Day) / 3) AS Quarter,
     Week(Day) AS Week,
     WeekDay(Day) AS WeekDay,
     MonthStart(Day) AS MonthStart,
     MonthEnd(Day) AS MonthEnd,
     QuarterName(Day) AS QuarterName,
     InYearToDate(Day, MakeDate(2024, 6, 30), 0) AS YearToDate,
     NetWorkDays(MonthStart(Day), Day) AS WorkingDays
;
LOAD Date(MakeDate(2024, 1, 1) + RecNo() - 1) AS Day AUTOGENERATE 366;
```

## Files and QVD

| Function | Result |
| --- | --- |
| `FileName([path])`, `FileBaseName([path])`, `FileExtension([path])`, `FileDir([path])`, `FilePath([path])` | Without an argument, in a LOAD: the file being read. |
| `FileSize(path)`, `FileTime(path)` | Size in bytes, modification date. |
| `QvdCreateTime(f)`, `QvdNoOfFields(f)`, `QvdNoOfRecords(f)`, `QvdFieldName(f, n)`, `QvdTableName(f)` | Read the header of a QVD without loading it. |
| `GetFolderPath(…)` | The user's home folder. |
| `ConnectString()` | Name of the current SQL connection. |

```qlik-excerpt
IF FileSize('data/history.qvd') > 0 THEN
  LET vRows = QvdNoOfRecords('data/history.qvd');
  TRACE History: $(vRows) rows;
END IF
```

## Tables and system

| Function | Result |
| --- | --- |
| `NoOfTables()` | Number of tables loaded. |
| `TableName(n)`, `TableNumber(name)` | Name of the n-th table (starting at 0), position of a table. |
| `NoOfRows(table)`, `NoOfFields(table)` | Rows and fields of a table (NULL if it does not exist). |
| `FieldName(n, table)`, `FieldNumber(field, table)` | Name of the n-th field (starting at 1), position of a field (0 if missing). |
| `OSUser()`, `ComputerName()` | User and machine. |
| `DocumentName()`, `DocumentTitle()`, `DocumentPath()` | Name and path of the script. |
| `EngineVersion()`, `ProductVersion()`, `QlikViewVersion()` | `loadcraft` and its version. |

```qlik
A: LOAD 1 AS x AUTOGENERATE 3;
B: LOAD 'b' AS y, 2 AS z AUTOGENERATE 1;
FOR t = NoOfTables() - 1 TO 0 STEP -1
  LET vName = TableName($(t));
  LET vRows = NoOfRows('$(vName)');
  TRACE $(vName): $(vRows) rows, first field $(=FieldName(1, '$(vName)'));
NEXT t
```
