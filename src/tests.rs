//! Tests of the engine. All data is original; expected results follow the documented behaviour of Qlik Sense.
use crate::export::{self, Dialect, DualMode, IfExists, Ty};
use crate::interp::{check, Config, Interp};
use crate::paths::Resolver;
use std::path::Path;

const US: &str = "SET DateFormat='MM/DD/YYYY'; SET TimestampFormat='M/D/YYYY h:mm:ss[.fff] TT'; SET TimeFormat='h:mm:ss TT'; SET DecimalSep='.'; SET ThousandSep=',';
SET MonthNames='Jan;Feb;Mar;Apr;May;Jun;Jul;Aug;Sep;Oct;Nov;Dec'; SET DayNames='Mon;Tue;Wed;Thu;Fri;Sat;Sun'; SET FirstWeekDay=0; SET BrokenWeeks=0; SET ReferenceDay=4;\n";

fn interp(dir: &Path) -> Interp {
    Interp::new(Config {
        resolver: Resolver { base: dir.into(), dir: dir.into(), libs: vec![("Data".into(), dir.into())], maps: vec![("C:\\Data".into(), dir.into())], root: None },
        connections: vec![("*".into(), format!("sqlite:{}", dir.join("src.db").display()))],
        vars: vec![],
        allow_execute: false,
        log: std::sync::Arc::new(|_, _| {}),
        cancel: Default::default(),
        script_path: dir.join("t.qvs"),
    })
}
fn run_in(dir: &Path, s: &str) -> Interp {
    let mut i = interp(dir);
    if let Err(e) = i.run(&format!("{US}{s}")) {
        panic!("{}", e.msg);
    }
    i
}
fn run(s: &str) -> Interp {
    run_in(Path::new("."), s)
}
fn fails(s: &str) -> String {
    interp(Path::new(".")).run(&format!("{US}{s}")).err().expect("an error was expected").msg
}
/// “a|b|c” rows; `-` for NULL.
fn rows(i: &Interp, t: &str, cols: &str) -> Vec<String> {
    let t = i.st.table(t).unwrap_or_else(|| panic!("table {t} missing: {:?}", i.st.tables.iter().map(|t| &t.name).collect::<Vec<_>>()));
    let ix: Vec<usize> = cols.split(',').map(|c| t.col(c).unwrap_or_else(|| panic!("field {c} missing: {:?}", t.fields))).collect();
    t.rows
        .iter()
        .map(|r| ix.iter().map(|i| if r[*i].is_null() { "-".into() } else { r[*i].text() }).collect::<Vec<_>>().join("|"))
        .collect()
}
fn sorted(i: &Interp, t: &str, cols: &str) -> Vec<String> {
    let mut v = rows(i, t, cols);
    v.sort();
    v
}
fn names(i: &Interp) -> Vec<&str> {
    i.st.tables.iter().map(|t| t.name.as_str()).collect()
}
fn var(i: &Interp, n: &str) -> String {
    i.st.var(n).map_or("<missing>".into(), |v| if v.is_null() { "-".into() } else { v.text() })
}
/// Each line: `expression => expected text`
fn table(prelude: &str, cases: &str) {
    let i = run(prelude);
    let mut bad = vec![];
    for l in cases.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (e, want) = l.rsplit_once(" => ").unwrap_or_else(|| panic!("malformed case: {l}"));
        let got = match crate::eval::eval_text(&i.st, e) {
            Ok(v) if v.is_null() => "NULL".into(),
            Ok(v) => v.text(),
            Err(e) => format!("ERROR {}", e.msg),
        };
        if got != want.trim_matches('`') {
            bad.push(format!("{e}\n    expected {want}\n    got      {got}"));
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

#[test]
fn operators() {
    table("", "
        bitnot 25 => -26
        25 bitand 12 => 8
        25 bitor 12 => 29
        25 bitxor 12 => 21
        40 >> 3 => 5
        5 << 3 => 40
        1+2*3 => 7
        -2*3 => -6
        7/2 => 3.5
        1/0 => NULL
        'a'&1+1 => a2
        'stone' like 's*' => -1
        'stone' like '?t' => 0
        'stone' follows 'stand' => -1
        not 0 => -1
        1 and 0 or 1 => -1
        1 xor 1 => 0
        null() & 'x' => x
        null() + 1 => NULL
        'ABC'='abc' => 0
        '10'=10 => -1
        0.1+0.2 => 0.3
    ");
}

#[test]
fn dates() {
    table("", "
        addmonths('12/30/2018',4) => 04/30/2019
        addmonths('12/30/2018',4,0) => 04/30/2019
        addmonths('12/30/2018',4,1) => 04/29/2019
        addmonths('12/30/2018',2,0) => 02/28/2019
        addmonths('12/30/2018',2,1) => 02/27/2019
        addmonths('11/30/2018',1,0) => 12/30/2018
        addmonths('11/30/2018',1,1) => 12/31/2018
        addyears('02/29/2020',-3) => 02/28/2017
        age('03/14/2019','08/02/2015') => 3
        age('08/02/2019','08/02/2015') => 4
        monthend('02/07/2020') => 02/29/2020
        monthstart('01/23/2018',-1) => 12/01/2017
        quarterend('08/11/2017') => 09/30/2017
        quarterend('08/11/2017',-1) => 06/30/2017
        quarterend('08/11/2017',0,3) => 08/31/2017
        quartername('08/11/2017') => Jul-Sep 2017
        quartername('08/11/2017',0,3) => Jun-Aug 2017
        yearname('05/06/2018') => 2018
        yearname('05/06/2018',0,4) => 2018-2019
        yearstart('02/06/2018',0,4) => 04/01/2017
        monthname('05/06/2018') => May 2018
        weekstart('01/03/2019') => 12/31/2018
        weekstart('01/03/2019',-1) => 12/24/2018
        weekstart('01/03/2019',0,1) => 01/01/2019
        weekend('07/19/2018') => 07/22/2018
        makedate(2019) => 01/01/2019
        makedate(2019,3,14) => 03/14/2019
        makedate(2019,4,31) => NULL
        makeweekdate(2019,10,6) => 03/10/2019
        makeweekdate(2019,10) => 03/04/2019
        maketime(19,5,42) => 7:05:42 PM
        num(date#('3/9/98','M/D/YYYY')) => 35863
        date(39046,'YYYY-MM-DD') => 2006-11-25
        date(date#('Jun 2019','MMM YYYY'),'MM.YYYY') => 06.2019
        week('01/01/2016') => 53
        week('12/31/2018') => 1
        weekday('07/20/1983') => Wed
        num(weekday('07/20/1983')) => 2
        num(month('09/17/2016')) => 9
        month('09/17/2016') => Sep
        day('09/17/2016') => 17
        year('09/17/2016') => 2016
        firstworkdate('06/24/2019',12) => 06/07/2019
        lastworkdate('06/07/2019',12) => 06/24/2019
        networkdays('04/26/2018','05/15/2018') => 14
        networkdays('04/26/2018','05/15/2018','05/01/2018','05/10/2018') => 12
        interval('08/22/2017'-'08/14/2017','D hh:mm') => 8 00:00
        interval(2.25,'hh:mm') => 54:00
        timestamp(timestamp#('2008-02-19T17:46:05')) => 2/19/2008 5:46:05 PM
        timestamp(timestamp#('1987-04-21T08:05:00+0300')) => 4/21/1987 5:05:00 AM
        timestamp(timestamp#('1205-06-07T09:20')) => 6/7/1205 9:20:00 AM
        hour('05:47:08 PM') => 17
        minute('05:47:08 PM') => 47
        second('05:47:08 PM') => 8
        inmonth('06/17/2018','06/02/2018',0) => -1
        inmonth('06/17/2018','09/02/2018',0) => 0
        inyear('06/17/2018','03/05/2017',1) => -1
        yeartodate('08/20/2018',0,1,'08/20/2019') => 0
        yeartodate('03/04/2019',0,1,'08/20/2019') => -1
        yeartodate('08/21/2019',0,1,'08/20/2019') => 0
        yeartodate('08/21/2019',0,1,'12/31/2019') => -1
        yeartodate('08/20/2018',-1,1,'08/20/2019') => -1
        yeartodate('08/20/2019',-1,1,'08/20/2019') => 0
        yeartodate('03/31/2019',0,4,'08/20/2019') => 0
        yeartodate('04/01/2019',0,4,'08/20/2019') => -1
    ");
    // Broken weeks, starting on Tuesday
    table("SET BrokenWeeks=1; SET FirstWeekDay=1; SET ReferenceDay=0;", "
        week('12/28/2020') => 52
        week('12/29/2020') => 53
        week('12/31/2020') => 53
        week('01/01/2021') => 1
        week('01/04/2021') => 1
        week('01/05/2021') => 2
        week('01/12/2021') => 3
    ");
}

#[test]
fn strings() {
    table("", "
        findoneof('quiet river stones','r%v') => 7
        findoneof('quiet river stones','r%v',3) => 11
        index('banjo tune','jo') => 4
        index('lemonlemon','m',2) => 8
        index('lemonlemon','m',-2) => 3
        left('garden',3) => gar
        right('garden',2) => en
        mid('garden',3) => rden
        mid('garden',3,2) => rd
        textbetween('{red}','{','}') => red
        textbetween('{red}{blue}','{','}',2) => blue
        subfield('red;green;blue',';',2) => green
        subfield('red;green;blue',';',-1) => blue
        subfield('a b',' ',5) => NULL
        keepchar('k4m7p9','479') => 479
        purgechar('k4m7p9','479') => kmp
        replace('kettle','tt','rnn') => kernnle
        repeat(' + ',4) => ` +  +  +  + `
        capitalize('river bank') => River Bank
        upper('éa') => ÉA
        len('Harbor') => 6
        trim(' oak ') => oak
        ltrim(' oak ') => `oak `
        substringcount('tomato to','to') => 3
        ord('Boat') => 66
        chr(66) => B
        levenshteindist('Saturday','Sunday') => 3
        class(47,20) => 40 <= x < 60
        class(47,20,'v',5) => 45 <= v < 65
        evaluate(6*7) => 42
    ");
}

#[test]
fn numbers() {
    table("", "
        num(48213.476,'0.0','.') => 48213.5
        num(48213.476,'0,00',',') => 48213,48
        num(48213.476,'#,##0.0','.',',') => 48,213.5
        num(48213.476,'# ##0',',',' ') => 48 213
        num(3407,'#,##0') => 3,407
        num(67805.39,'# ###,00',',',' ') => 67 805,39
        num(-84.27,'#,###.00','.',',') => -84.27
        num(67805.39,'$#,###.00') => $67,805.39
        num(0.333333,'#,##0%') => 33%
        num(0.1,'0.0%') => 10.0%
        num(5,'000') => 005
        num(10,'(bin)') => 1010
        num(255,'(HEX)') => FF
        num#('1,234.5')+1 => 1235.5
        num#('abc') => abc
        money(1234.5,'#,##0.00 CHF') => 1,234.50 CHF
        round(5.7) => 6
        round(7.1,3) => 6
        round(6.5) => 7
        round(5,10) => 10
        round(1.2345,0.01) => 1.23
        ceil(4.3) => 5
        ceil(6.72,0.1) => 6.8
        floor(4.3) => 4
        floor(-1.2) => -2
        frac(8.27) => 0.27
        div(7,2) => 3
        mod(7,2) => 1
        mod(-7,3) => 2
        fmod(-7,2) => -1
        sign(-3) => -1
        fabs(-3.5) => 3.5
        sqrt(4) => 2
        pow(2,10) => 1024
        fact(5) => 120
        combin(12,3) => 220
        even(3) => 0
        odd(3) => -1
        bitcount(11) => 3
        rangesum(1,2,'x',4) => 7
        rangemax(1,9,3) => 9
        rangeavg(2,4) => 3
        rangecount(1,'a',null()) => 2
        rangeminstring('b','a') => a
        alt('x','y',3) => 3
        coalesce(null(),'z') => z
        pick(2,'A','B') => B
        pick(9,'A','B') => NULL
        match('T','R','S','T') => 3
        match('t','R','S','T') => 0
        mixmatch('t','R','S','T') => 3
        wildmatch('abc','x*','a?c') => 2
        if(1>2,'a') => NULL
        isnum('12') => -1
        isnum('Abc') => 0
        istext('Abc') => -1
        isnull(null()) => -1
        dual('three',3)+1 => 4
        text(dual('three',3)) => three
        emptyisnull('') => NULL
    ");
}

#[test]
fn peek_previous() {
    let i = run("
T: LOAD *, Previous(Sales) as Prev, Peek(Cum) as P, RangeSum(Sales, Peek('Cum')) as Cum;
LOAD * INLINE [Month, Sales
1, 10
2, 20
3, 30];
LET v=Peek('Sales',0,'T'); LET w=Peek('Sales',-1,'T'); LET x=Peek('Sales'); LET n=NoOfRows('T');");
    assert_eq!(rows(&i, "T", "Month,Prev,P,Cum"), ["1|-|-|10", "2|10|10|30", "3|20|30|60"]);
    assert_eq!([var(&i, "v"), var(&i, "w"), var(&i, "x"), var(&i, "n")], ["10", "30", "30", "3"]);
}

#[test]
fn automatic_concatenation_and_rowno() {
    let s = "Near: LOAD * INLINE [No, Tree\n7, oak\n8,elm\n9,ash]; Far: LOAD * INLINE [Ref, Kind\n15, fir\n14,yew\n16,box];
Trees: LOAD *, RecNo() as rec, RowNo() as row RESIDENT Near WHERE No<>8;
LOAD Ref as No, Kind as Tree, RecNo() as rec, RowNo() as row RESIDENT Far WHERE Ref<>15;
DROP TABLES Near, Far;";
    let i = run(s);
    assert_eq!(names(&i), ["Trees"]);
    // Kept rows are numbered continuously from one table to the next
    assert_eq!(rows(&i, "Trees", "No,Tree,rec,row"), ["7|oak|1|1", "9|ash|3|2", "14|yew|2|3", "16|box|3|4"]);
}

#[test]
fn noconcatenate_and_names() {
    let i = run("A: LOAD 1 as x AUTOGENERATE 1; NOCONCATENATE LOAD 2 as x RESIDENT A; NOCONCATENATE A: LOAD 3 as x AUTOGENERATE 1;
CONCATENATE (A) LOAD 5 as y AUTOGENERATE 1;");
    assert_eq!(names(&i), ["A", "A-1", "A-2"]);
    assert_eq!(rows(&i, "A", "x,y"), ["1|-", "-|5"]);
}

#[test]
fn rowno_preceding() {
    let i = run("T: LOAD a, b, RowNo() as c; LOAD RecNo() as a, RowNo() as b AUTOGENERATE 2;");
    assert_eq!(rows(&i, "T", "a,b,c"), ["1|0|1", "2|0|2"]);
}

#[test]
fn group_by() {
    let t = "Served: LOAD * inline [
Cafe|Drink|Day|Cups
Harbor|Mocha|03/02/2020|150
Station|Chai|03/03/2020|210
Harbor|Latte|03/04/2020|300
Harbor|Mocha|03/05/2020|150
Station|Espresso|03/06/2020|170
Harbor|Cocoa|03/09/2020|100
Station|Matcha|03/10/2020|120
Harbor|Filter|03/11/2020|150
Station|Tonic|03/12/2020|260
] (delimiter is '|');
C: LOAD Cafe, Concat(Drink) as c1, Concat(distinct Drink,'-') as c2, Concat(distinct Drink,'-',Cups) as c3,
 Sum(Cups) as s, Count(Drink) as n, Count(DISTINCT Drink) as d, Max(Day) as m, Avg(Cups) as a, FirstSortedValue(Drink,-Cups) as f,
 Only(Cafe) as o, MinString(Drink) as ms, Sum(Cups)/Count(Drink) as r
Resident Served Group By Cafe;";
    let i = run(t);
    assert_eq!(rows(&i, "C", "Cafe,c1,c2"), [
        "Harbor|CocoaFilterLatteMochaMocha|Cocoa-Filter-Latte-Mocha",
        "Station|ChaiEspressoMatchaTonic|Chai-Espresso-Matcha-Tonic"
    ]);
    // Same weight (150): alphabetical order
    assert_eq!(rows(&i, "C", "c3"), ["Cocoa-Filter-Mocha-Latte", "Matcha-Espresso-Chai-Tonic"]);
    assert_eq!(rows(&i, "C", "s,n,d,a,f,o,ms,r"), ["850|5|4|170|Latte|Harbor|Cocoa|170", "760|4|4|190|Tonic|Station|Chai|190"]);
}

#[test]
fn group_by_missing_field() {
    let m = fails("A: LOAD 1 as x, 2 as y AUTOGENERATE 1; B: LOAD x, y, Sum(y) as s RESIDENT A GROUP BY x;");
    assert!(m.contains('y'), "{m}");
}

#[test]
fn crosstable() {
    let i = run("Wide: Crosstable (Period, Crates) Load * inline [
Fruit, Mar 2019, Apr 2019
pear, 41, 37
plum, 152, 166];
Long: Load Fruit, Crates, Date(Date#(Period,'MMM YYYY'),'MMM YYYY') as Month Resident Wide; Drop Table Wide;");
    assert_eq!(rows(&i, "Long", "Fruit,Month,Crates"), ["pear|Mar 2019|41", "pear|Apr 2019|37", "plum|Mar 2019|152", "plum|Apr 2019|166"]);
}

#[test]
fn generic_and_joins() {
    let i = run("Shelf: Generic Load * inline [
Ref, Feature, Detail
31, Finish, Matte
9, Wood, Oak
31, Wood, Oak
52, Width, 90-120
8, Finish, Gloss
31, Width, 60-80
52, Wood, Pine
67, Wood, Oak
8, Wood, Pine
67, Width, 90-120
66, Wood, Oak
];
RENAME TABLE Shelf.Wood TO Shelf;
OUTER JOIN (Shelf) LOAD * RESIDENT Shelf.Width;
OUTER JOIN (Shelf) LOAD * RESIDENT Shelf.Finish;
DROP TABLES Shelf.Width,Shelf.Finish;");
    assert_eq!(names(&i), ["Shelf"]);
    assert_eq!(sorted(&i, "Shelf", "Ref,Finish,Wood,Width"), [
        "31|Matte|Oak|60-80", "52|-|Pine|90-120", "66|-|Oak|-", "67|-|Oak|90-120", "8|Gloss|Pine|-", "9|-|Oak|-"
    ]);
}

#[test]
fn join_types() {
    let base = "T: LOAD * INLINE [k, a\n1, x\n2, y\n3, z]; ";
    let r = " LOAD * INLINE [k, b\n2, B\n3, C\n4, D];";
    for (p, want) in [
        ("JOIN (T)", vec!["1|x|-", "2|y|B", "3|z|C", "4|-|D"]),
        ("INNER JOIN (T)", vec!["2|y|B", "3|z|C"]),
        ("LEFT JOIN", vec!["1|x|-", "2|y|B", "3|z|C"]),
        ("RIGHT JOIN (T)", vec!["2|y|B", "3|z|C", "4|-|D"]),
    ] {
        assert_eq!(sorted(&run(&format!("{base}{p}{r}")), "T", "k,a,b"), want, "{p}");
    }
    let i = run(&format!("{base} U: INNER KEEP (T){r}"));
    assert_eq!((rows(&i, "T", "k"), rows(&i, "U", "k")), (vec!["2".to_string(), "3".into()], vec!["2".into(), "3".into()]));
    let i = run(&format!("{base} U: LEFT KEEP (T){r}"));
    assert_eq!((rows(&i, "T", "k").len(), rows(&i, "U", "k").len()), (3, 2));
}

#[test]
fn hierarchy() {
    let src = "Id, Up, Label\n40, 20, Owl\n60, 20, Heron\n20, 10, Birds\n30, 10, Mammals\n10, , Zoo\n];";
    let i = run(&format!("H: Hierarchy(Id, Up, Label, UpLabel, Label, Path, '\\', Level) LOAD * inline [\n{src}"));
    assert_eq!(sorted(&i, "H", "Id,Up,Label,Label1,Label2,Label3,UpLabel,Path,Level"), [
        "10||Zoo|Zoo|-|-|-|Zoo|1",
        "20|10|Birds|Zoo|Birds|-|Zoo|Zoo\\Birds|2",
        "30|10|Mammals|Zoo|Mammals|-|Zoo|Zoo\\Mammals|2",
        "40|20|Owl|Zoo|Birds|Owl|Birds|Zoo\\Birds\\Owl|3",
        "60|20|Heron|Zoo|Birds|Heron|Birds|Zoo\\Birds\\Heron|3",
    ]);
    let i = run(&format!("H: HierarchyBelongsTo (Id, Above, Label, Above, AboveLabel, Gap) LOAD * inline [\n{}", src.replace("Up", "Above")));
    assert_eq!(sorted(&i, "H", "Id,Above,Label,AboveLabel,Gap"), [
        "10|10|Zoo|Zoo|0", "20|10|Birds|Zoo|1", "20|20|Birds|Birds|0", "30|10|Mammals|Zoo|1", "30|30|Mammals|Mammals|0",
        "40|10|Owl|Zoo|2", "40|20|Owl|Birds|1", "40|40|Owl|Owl|0", "60|10|Heron|Zoo|2", "60|20|Heron|Birds|1", "60|60|Heron|Heron|0",
    ]);
}

#[test]
fn intervalmatch() {
    let i = run("SET TimeFormat='hh:mm'; Calls: LOAD * Inline [
At, Caller
06:10, 501
09:05, 502
09:40, 503
12:00, 504
15:30, 505
18:45, 506
];
Shifts: LOAD * INLINE [
Opens, Closes, Agent
09:00, 12:00, Ana
09:30, 16:00, Ben
15:30, 18:00, Cleo
18:45, 20:00, Dev
];
Inner Join IntervalMatch ( At ) LOAD Opens, Closes Resident Shifts;");
    // Both bounds are included; the 06:10 call matches no shift
    assert_eq!(sorted(&i, "Shifts", "At,Opens,Closes,Agent"), [
        "09:05|09:00|12:00|Ana", "09:40|09:00|12:00|Ana", "09:40|09:30|16:00|Ben", "12:00|09:00|12:00|Ana",
        "12:00|09:30|16:00|Ben", "15:30|09:30|16:00|Ben", "15:30|15:30|18:00|Cleo", "18:45|18:45|20:00|Dev",
    ]);
}

#[test]
fn merge() {
    let i = run("Set DateFormat='D/M/YYYY';
Stock: load * inline [
Item, Qty
Rope, 12
Lamp, 4
Tent, 7
];
Merge (SeenOn, LastSeen) on Item Concatenate(Stock)
LOAD * inline [
Operation, SeenOn, Item, Qty
Delete, 5/3/2022, Tent,
Insert, 5/3/2022, Stove, 9
Update, 8/3/2022, Rope, 10
];");
    assert_eq!(sorted(&i, "Stock", "SeenOn,Item,Qty"), ["-|Lamp|4", "5/3/2022|Stove|9", "8/3/2022|Rope|10"]);
    assert_eq!(var(&i, "LastSeen"), "8/3/2022");
}

#[test]
fn exists_while_mapping() {
    let i = run("Members: LOAD * inline [
Person|Code|Fee
Nora|014|35
Idris|027|50
Pia|031|20
] (delimiter is '|');
Guests: Load * inline [
Person|Town
Nora|Lyon
Hugo|Oslo
Pia|Turin
Vera|Porto
Vera|Ghent
Idris|Riga
] (delimiter is '|') where not Exists (Person);
M: MAPPING LOAD * INLINE [a, b\nOslo, NO\nPorto, PT];
G: LOAD Person as P2, ApplyMap('M', Town, '??') as Country RESIDENT Guests;
Marks: LOAD Pupil, pick(IterNo( ), 'Music', 'History') as Topic, mid(Digits,IterNo( ),1) as Mark INLINE [Pupil,Digits\nAda,64\nLeo,35]
while IsNum(mid(Digits,IterNo(),1));");
    // Values loaded into the same table count too: the second Vera is dropped.
    assert_eq!(rows(&i, "Guests", "Person,Town"), ["Hugo|Oslo", "Vera|Porto"]);
    assert_eq!(rows(&i, "G", "P2,Country"), ["Hugo|NO", "Vera|PT"]);
    assert_eq!(rows(&i, "Marks", "Pupil,Mark,Topic"), ["Ada|6|Music", "Ada|4|History", "Leo|3|Music", "Leo|5|History"]);
    assert_eq!(rows(&i, "Members", "Code"), ["014", "027", "031"]);
}

#[test]
fn control_flow() {
    let i = run("Sub Adjust (K,Q,R)
K=K*2
Q=Q-3
LET vQ = Q; LET vNull = If(IsNull(R), 'null', 'no');
R=R+1
End Sub
K=4
X=2
R=1
Call Adjust (K, (X+3)*2)
LET s = '';
FOR i = 1 TO 10 STEP 3
  IF i = 4 THEN
    LET s = s & 'q';
  ELSEIF i = 7 THEN
    LET s = s & 's';
  ELSE
    LET s = s & i & ',';
  END IF
NEXT i
FOR EACH f IN 'a', 'b', 'c'
  EXIT FOR WHEN f = 'c'
  SWITCH f
  CASE 'a', 'z'
    LET s = s & 'A';
  DEFAULT
    LET s = s & '?';
  END SWITCH
NEXT
SET n = 0;
DO WHILE n < 3
  LET n = n + 1;
LOOP
DO
  LET n = n + 10;
LOOP UNTIL n > 30
EXIT SCRIPT UNLESS 1 = 0;
LET s = 'never';");
    assert_eq!([var(&i, "K"), var(&i, "R"), var(&i, "X"), var(&i, "vQ"), var(&i, "vNull")], ["8", "1", "2", "7", "null"]);
    assert_eq!([var(&i, "s"), var(&i, "n")], ["1,qs10,A?", "33"]);
}

#[test]
fn expansion() {
    let i = run("SET x = 'l''été'; SET q = a b; SET add = $1+$2; LET z = $(add(3,4))*2; LET t = '$(=1+1)-$(q)'; LET e = '[$(unknown)]';
SET name = T; $(name): LOAD '$(q)' as f AUTOGENERATE $(=1+1);");
    assert_eq!([var(&i, "x"), var(&i, "z"), var(&i, "t"), var(&i, "e")], ["l'été", "11", "2-a b", "[]"]);
    assert_eq!(rows(&i, "T", "f"), ["a b", "a b"]);
}

#[test]
fn renames_and_drops() {
    let i = run("T: LOAD 1 as a, 2 as b, 3 as c AUTOGENERATE 1; RENAME FIELD a TO b, b TO a; DROP FIELD c; RENAME TABLE T TO U; COMMENT TABLE U WITH 'note';
QUALIFY *; UNQUALIFY k; V: LOAD 1 as k, 2 as x AUTOGENERATE 1;");
    assert_eq!(rows(&i, "U", "a,b"), ["2|1"]);
    assert_eq!(i.st.table("V").unwrap().fields, ["k", "V.x"]);
}

#[test]
fn errors() {
    assert!(fails("T: LOAD a FROM absent.csv (txt);").contains("not found"));
    assert!(fails("\n\nT: LOAD a b FROM x;").contains("Line 5"), "{}", fails("\n\nT: LOAD a b FROM x;"));
    assert!(fails("T: LOAD unknown RESIDENT U;").contains('U'));
    assert!(fails("A: LOAD 1 as x AUTOGENERATE 1; B: LOAD nope RESIDENT A;").contains("nope"));
    assert!(fails("EXECUTE rm -rf x;").contains("--allow-execute"));
    assert!(fails("IF 1 THEN").contains("IF"));
    run("TRACE Sales : 3 rows; REM a : b;");
    let i = run("SET ErrorMode=0; T: LOAD a FROM absent.csv (txt); LET n = ScriptErrorCount; LET ok = 1;");
    assert_eq!([var(&i, "n"), var(&i, "ok")], ["1", "1"]);
    assert_eq!(check("LET a = Foo(1); T: LOAD Bar(x) as y, Sum(z) as s FROM f.csv (txt) GROUP BY y;").unwrap().len(), 2);
}

#[test]
fn files() {
    let d = tempfile::tempdir().unwrap();
    let w = |n: &str, b: &[u8]| std::fs::write(d.path().join(n), b).unwrap();
    w("v_2023.csv", b"\xef\xbb\xbfId;Name;Amount\r\n1;\"Dupont; Jean\";10.5\r\n2;\"a \"\"b\"\"\";\r\n");
    w("v_2024.csv", b"Id;Name;Amount\n3;Zo\xc3\xa9;7\n");
    w("latin.txt", b"title\nname\ttown\nJos\xe9\tGen\xe8ve\n");
    w("fix.txt", b"0001Alice 12\n0002Bob   34\n");
    w("inc.qvs", b"SET fromInc = 'yes';\nInc: LOAD 1 as i AUTOGENERATE 2;\n");
    let i = run_in(d.path(), "
Sales: LOAD *, FileBaseName() as src FROM [lib://Data/v_*.csv] (txt, utf8, embedded labels, delimiter is ';', msq);
L: LOAD name, town FROM [C:\\Data\\latin.txt] (ansi, txt, delimiter is '\\t', embedded labels, header is 1 lines);
N: LOAD @1 as a, @2 as b FROM v_2024.csv (txt, utf8, no labels, delimiter is ';') WHERE RecNo() > 1;
F: LOAD @1:4 as code, @5:10 as name, @11:n as age FROM fix.txt (fix);
$(Must_Include=inc.qvs);
$(Include=absent.qvs);
STORE Sales INTO v.qvd (qvd); STORE Id, Name as Customer FROM Sales INTO v.csv (txt);
D: NOCONCATENATE LOAD * FROM v.qvd (qvd);
D2: LOAD Id as id2, Customer FROM v.csv (txt, utf8, embedded labels, delimiter is ',', msq);
FOR EACH f IN FileList('$(=1)*.zzz'), FileList('v_*.csv')
 LET fl = fl & SubField(f,'/',-1) & ';';
NEXT");
    assert_eq!(rows(&i, "Sales", "Id,Name,Amount,src"), ["1|Dupont; Jean|10.5|v_2023", "2|a \"b\"||v_2023", "3|Zoé|7|v_2024"]);
    assert_eq!(rows(&i, "L", "name,town"), ["José|Genève"]);
    assert_eq!(rows(&i, "N", "a,b"), ["3|Zoé"]);
    assert_eq!(rows(&i, "F", "code,name,age"), ["0001|Alice|12", "0002|Bob|34"]);
    assert_eq!(rows(&i, "Inc", "i").len(), 2);
    assert_eq!(var(&i, "fromInc"), "yes");
    assert_eq!(rows(&i, "D", "Id,Name,Amount,src"), rows(&i, "Sales", "Id,Name,Amount,src"));
    assert_eq!(rows(&i, "D2", "id2,Customer"), ["1|Dupont; Jean", "2|a \"b\"", "3|Zoé"]);
    assert_eq!(var(&i, "fl"), "v_2023.csv;v_2024.csv;");
}

#[test]
fn qvd_round_trip() {
    let d = tempfile::tempdir().unwrap();
    let i = run_in(d.path(), "T: LOAD RecNo() as n, If(Mod(RecNo(),7)=0, Null(), RecNo()/4) as f, Date(40000+RecNo()) as d, 'é'&Mod(RecNo(),300) as t,
 If(RecNo()=3,Null(),'x') as one, Null() as nothing, Dual('m'&Mod(RecNo(),12), Mod(RecNo(),12)) as du, RecNo()*10000000000 as big AUTOGENERATE 1000;
STORE T INTO t.qvd (qvd); U: NOCONCATENATE LOAD * FROM t.qvd (qvd); LET r = QvdNoOfRecords('t.qvd'); LET f = QvdNoOfFields('t.qvd'); V: LOAD Num(d) as dn, Num(du) as dd FROM t.qvd (qvd);");
    let c = "n,f,d,t,one,nothing,du,big";
    assert_eq!(rows(&i, "T", c), rows(&i, "U", c));
    assert_eq!(rows(&i, "V", "dn,dd")[13], "40014|2");
    assert_eq!([var(&i, "r"), var(&i, "f")], ["1000", "8"]);
    // The date is still a date when exported
    let t = i.st.table("U").unwrap();
    assert_eq!(export::infer(&t.rows, t.col("d").unwrap(), DualMode::Auto), Ty::Date);
}

#[test]
fn select_sql() {
    let d = tempfile::tempdir().unwrap();
    let c = rusqlite::Connection::open(d.path().join("src.db")).unwrap();
    c.execute_batch("CREATE TABLE customers(id INTEGER, name TEXT, d DATE); INSERT INTO customers VALUES (1,'A','2024-01-31'),(2,NULL,NULL);").unwrap();
    let i = run_in(d.path(), "LIB CONNECT TO 'Base'; LOAD id, If(IsNull(name),'?',name) as name, Date(d) as d; SQL SELECT id, name, d FROM customers ORDER BY id;");
    assert_eq!(rows(&i, "customers", "id,name,d"), ["1|A|01/31/2024", "2|?|-"]);
}

#[test]
fn sql_types_and_sqlite() {
    let d = tempfile::tempdir().unwrap();
    let i = run("T: LOAD * INLINE [
id, code, amount, day, stamp, txt, Txt, empty, mixed
1, 007, 1.5, 01/31/2024, 1/31/2024 1:02:03 PM, l'été \\ 'x', b, , 1
2, 010, 2, , , , b, , a
];
D: LOAD Month(MakeDate(2024,RecNo())) as mth, Money(RecNo()*1.5) as price, Num(RecNo()/3,'0%') as pct, Time(0.5) as h AUTOGENERATE 2;");
    let t = i.st.table("T").unwrap();
    let ty: Vec<Ty> = (0..t.fields.len()).map(|k| export::infer(&t.rows, k, DualMode::Auto)).collect();
    assert_eq!(ty, [Ty::Int, Ty::Text(3), Ty::Double, Ty::Date, Ty::DateTime { ms: false }, Ty::Text(11), Ty::Text(1), Ty::Text(0), Ty::Text(1)]);
    let p = export::plan(&i.st.tables, "q_", DualMode::Both);
    assert_eq!(p[0].name, "q_T");
    assert_eq!(p[0].cols[7].name, "Txt_2");
    assert_eq!(p[1].cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["mth", "mth__num", "price", "pct", "h"]);
    let f = d.path().join("o.db");
    export::to_sqlite(&f, &p, IfExists::Fail, &Default::default()).unwrap();
    assert!(export::to_sqlite(&f, &p, IfExists::Fail, &Default::default()).unwrap_err().msg.contains("already exists"));
    export::to_sqlite(&f, &p, IfExists::Append, &Default::default()).unwrap();
    let c = rusqlite::Connection::open(&f).unwrap();
    let q = |s: &str| c.query_row(s, [], |r| r.get::<_, String>(0)).unwrap();
    assert_eq!(q("SELECT count(*)||'/'||max(stamp)||'/'||max(day)||'/'||max(code) FROM q_T"), "4/2024-01-31 13:02:03/2024-01-31/010");
    assert_eq!(q("SELECT txt FROM q_T WHERE id=1"), "l'été \\ 'x'");
    assert_eq!(q("SELECT mth||mth__num||h FROM q_D LIMIT 1"), "Jan1.012:00:00");
    export::to_sqlite(&f, &p, IfExists::Replace, &Default::default()).unwrap();
    assert_eq!(q("SELECT ''||count(*) FROM q_T"), "2");
    // The SQLite .sql file recreates the same database
    let s = d.path().join("o.sql");
    export::write_sql(&s, &p, Dialect::Sqlite, IfExists::Fail, &Default::default()).unwrap();
    let c2 = rusqlite::Connection::open_in_memory().unwrap();
    c2.execute_batch(&std::fs::read_to_string(&s).unwrap()).unwrap();
    assert_eq!(c2.query_row("SELECT txt FROM q_T WHERE id=1", [], |r| r.get::<_, String>(0)).unwrap(), "l'été \\ 'x'");
    export::write_sql(&s, &p, Dialect::Mysql, IfExists::Replace, &Default::default()).unwrap();
    let m = std::fs::read_to_string(&s).unwrap();
    assert!(m.contains("DROP TABLE IF EXISTS `q_T`") && m.contains("'l''été \\\\ ''x'''"), "{m}");
}

#[test]
fn cancellation() {
    let i = run("T: LOAD RecNo() as a AUTOGENERATE 3;");
    let d = tempfile::tempdir().unwrap();
    let p = export::plan(&i.st.tables, "", DualMode::Auto);
    let stop = std::sync::atomic::AtomicBool::new(true);
    let f = d.path().join("o.sql");
    std::fs::write(&f, "old").unwrap();
    assert!(export::write_sql(&f, &p, Dialect::Sqlite, IfExists::Fail, &stop).is_err());
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "old");
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    let mut i = interp(Path::new("."));
    i.st.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    // ErrorMode=0 must not absorb the stop
    assert!(i.run("SET ErrorMode=0; LET a = 1;").unwrap_err().msg.contains("interrupted"));
}

#[test]
fn csv_per_table() {
    let i = run("SET DateFormat='DD.MM.YYYY'; T: LOAD * INLINE [\na, b, d\n1, \"x;y\", 01.02.2024\n2, , 03.04.2024\n]; \"U/V\": LOAD 'é\"' as c AUTOGENERATE 1;");
    let d = tempfile::tempdir().unwrap();
    let p = export::plan(&i.st.tables, "", DualMode::Auto);
    let no = std::sync::atomic::AtomicBool::new(false);
    let files = export::to_csv(&csv(d.path(), false), &p, IfExists::Fail, &no).unwrap();
    assert_eq!(files.len(), 2);
    let t = std::fs::read_to_string(d.path().join("T.csv")).unwrap();
    assert_eq!(t, "\u{feff}a;b;d\r\n1;\"x;y\";2024-02-01\r\n2;;2024-04-03\r\n");
    assert_eq!(std::fs::read_to_string(d.path().join("U_V.csv")).unwrap(), "\u{feff}c\r\n\"é\"\"\"\r\n");
    // Refused without touching anything, then rows appended without a new header
    assert!(export::to_csv(&csv(d.path(), false), &p, IfExists::Fail, &no).unwrap_err().msg.contains("already exists"));
    export::to_csv(&csv(d.path(), false), &p, IfExists::Append, &no).unwrap();
    let t2 = std::fs::read_to_string(d.path().join("T.csv")).unwrap();
    assert_eq!(t2.matches("a;b;d").count(), 1);
    assert_eq!(t2.lines().count(), 5);
    // Different columns: refused, and no temporary file left behind
    let j = run("T: LOAD 1 as z AUTOGENERATE 1;");
    let q = export::plan(&j.st.tables, "", DualMode::Auto);
    assert!(export::to_csv(&csv(d.path(), false), &q, IfExists::Append, &no).is_err());
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2);
    // Stop requested: nothing is replaced
    let stop = std::sync::atomic::AtomicBool::new(true);
    assert!(export::to_csv(&csv(d.path(), false), &p, IfExists::Replace, &stop).is_err());
    assert_eq!(std::fs::read_to_string(d.path().join("T.csv")).unwrap(), t2);
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2);
}

fn csv(dir: &Path, gzip: bool) -> export::Csv {
    export::Csv { dir: dir.to_path_buf(), separator: ';', gzip }
}

#[test]
fn compressed_csv() {
    use std::io::Read;
    let i = run("T: LOAD RecNo() as n, 'é' as t AUTOGENERATE 3;");
    let d = tempfile::tempdir().unwrap();
    let p = export::plan(&i.st.tables, "", DualMode::Auto);
    let no = std::sync::atomic::AtomicBool::new(false);
    let files = export::to_csv(&csv(d.path(), true), &p, IfExists::Fail, &no).unwrap();
    assert!(files[0].ends_with("T.csv.gz"));
    let read = || {
        let mut s = String::new();
        flate2::read::MultiGzDecoder::new(std::fs::File::open(d.path().join("T.csv.gz")).unwrap()).read_to_string(&mut s).unwrap();
        s
    };
    assert_eq!(read(), "\u{feff}n;t\r\n1;é\r\n2;é\r\n3;é\r\n");
    // Appending creates a second gzip block, read right after the first
    export::to_csv(&csv(d.path(), true), &p, IfExists::Append, &no).unwrap();
    assert_eq!(read().lines().count(), 7);
    let j = run("T: LOAD 1 as z AUTOGENERATE 1;");
    let q = export::plan(&j.st.tables, "", DualMode::Auto);
    assert!(export::to_csv(&csv(d.path(), true), &q, IfExists::Append, &no).unwrap_err().msg.contains("columns"));
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
}

#[test]
fn allowed_folder() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("root");
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(d.path().join("secret.csv"), "a\n1\n").unwrap();
    std::fs::write(root.join("data/ok.csv"), "a\n1\n").unwrap();
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    // On Windows, needs the developer mode or administrator rights
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    symlink(d.path().join("secret.csv"), root.join("link.csv")).unwrap();
    let go = |script: &str| {
        let mut o = crate::job::Options::new(script.into(), root.join("s.qvs"));
        o.root = Some(root.clone());
        crate::job::run(&o, std::sync::Arc::new(|_: crate::job::Level, _: &str| {}), Default::default()).map(|r| r.rows())
    };
    assert_eq!(go("T: LOAD * FROM data/ok.csv (txt, embedded labels);").unwrap(), 1);
    for s in [
        "T: LOAD * FROM ../secret.csv (txt, embedded labels);",
        "T: LOAD * FROM link.csv (txt, embedded labels);",
        "DIRECTORY ..; T: LOAD * FROM secret.csv (txt, embedded labels);",
        "$(Include=../secret.csv);",
        "T: LOAD 1 as a AUTOGENERATE 1; STORE T INTO ../output.qvd (qvd);",
        "FOR EACH f IN FileList('../*.csv') TRACE $(f); NEXT f",
    ] {
        let e = go(s).map_err(|e| e.msg).expect_err(s);
        assert!(e.contains("Access denied"), "{s}: {e}");
    }
    assert!(!d.path().join("output.qvd").exists());
    let mut o = crate::job::Options::new("T: LOAD 1 as a AUTOGENERATE 1;".into(), root.join("s.qvs"));
    o.root = Some(root.clone());
    o.sqlite = Some(d.path().join("outside.db"));
    assert!(crate::job::run(&o, std::sync::Arc::new(|_: crate::job::Level, _: &str| {}), Default::default()).unwrap_err().msg.contains("Access denied"));
}
