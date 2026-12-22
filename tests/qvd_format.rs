//! Number formats declared in the header of QVD files, and texts read back from them.
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

const FRENCH: &str = "SET DateFormat='DD.MM.YYYY'; SET TimestampFormat='DD.MM.YYYY hh:mm:ss'; SET TimeFormat='hh:mm:ss';
SET DecimalSep='.'; SET ThousandSep=' '; SET MoneyDecimalSep='.'; SET MoneyThousandSep=' '; SET MoneyFormat='# ##0.00 CHF';
SET MonthNames='janv.;févr.;mars;avr.;mai;juin;juil.;août;sept.;oct.;nov.;déc.';
SET DayNames='lun.;mar.;mer.;jeu.;ven.;sam.;dim.';\n";

fn run(dir: &Path, script: &str) {
    let p = dir.join("script.qvs");
    std::fs::write(&p, script).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_loadcraft")).arg("run").arg(&p).output().unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

/// Field -> `Type|Fmt|Dec|Thou`
fn formats(p: &Path) -> HashMap<String, String> {
    let b = std::fs::read(p).unwrap();
    let end = b"</QvdTableHeader>";
    let e = b.windows(end.len()).position(|w| w == end).unwrap() + end.len();
    let xml = std::str::from_utf8(&b[..e]).unwrap();
    let doc = roxmltree::Document::parse(xml).unwrap();
    let get = |n: roxmltree::Node, t: &str| n.descendants().find(|c| c.has_tag_name(t)).and_then(|c| c.text()).unwrap_or("").to_string();
    doc.descendants()
        .filter(|n| n.has_tag_name("QvdFieldHeader"))
        .map(|f| (get(f, "FieldName"), ["Type", "Fmt", "Dec", "Thou"].map(|t| get(f, t)).join("|")))
        .collect()
}

/// Statement writing the text and the number of each field to a CSV file.
fn dump(table: &str, fields: &[&str], file: &str) -> String {
    let cols: Vec<String> = fields.iter().map(|f| format!("Text({f}) as {f}_t, Num({f}) as {f}_n, IsNull({f}) as {f}_null")).collect();
    format!("Dump: NOCONCATENATE LOAD {} RESIDENT {table}; STORE Dump INTO {file} (txt); DROP TABLE Dump;\n", cols.join(", "))
}
fn text(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap().trim_start_matches('\u{feff}').replace("\r\n", "\n")
}

const FIELDS: [&str; 13] =
    ["Id", "Mois", "Periode", "Jour", "Instant", "Nom", "Option", "JourSemaine", "Montant", "Heure", "Duree", "Prix", "Mixte"];

/// Creates T and stores it in t.qvd.
fn source() -> String {
    format!(
        "{FRENCH}T: LOAD RecNo() as Id, Month(d) as Mois, Date(d, 'MM/YYYY') as Periode, Date(d) as Jour, Timestamp(d + 0.75) as Instant,
 'Nom ' & RecNo() as Nom, If(RecNo() = 2, Null(), Date(d)) as Option, WeekDay(d) as JourSemaine, Num(RecNo() * 1000, '# ##0.00') as Montant,
 Time(RecNo() / 8) as Heure, Interval(RecNo() * 1.5) as Duree, Money(RecNo() * 1234.5) as Prix,
 If(RecNo() = 1, Date(d), Date(d, 'MM/YYYY')) as Mixte;
LOAD MakeDate(2024, RecNo(), 15) as d AUTOGENERATE 4;
STORE T INTO t.qvd (qvd);\n"
    )
}

#[test]
fn header_formats() {
    let d = tempfile::tempdir().unwrap();
    run(d.path(), &source());
    let f = formats(&d.path().join("t.qvd"));
    for (name, want) in [
        // Same header as QlikView 12 for Year(), Month(), Date(x, 'MM/YYYY') and Date(x)
        ("Id", "INTEGER|###0|.|"),
        ("Mois", "UNKNOWN|||"),
        ("Periode", "DATE|MM/YYYY||"),
        ("Jour", "DATE|DD.MM.YYYY||"),
        ("Instant", "TIMESTAMP|DD.MM.YYYY hh:mm:ss||"),
        ("Nom", "UNKNOWN|||"),
        ("Option", "DATE|DD.MM.YYYY||"),
        ("JourSemaine", "UNKNOWN|||"),
        ("Montant", "UNKNOWN|||"),
        ("Heure", "TIME|hh:mm:ss||"),
        ("Duree", "INTERVAL|hh:mm:ss||"),
        ("Prix", "MONEY|# ##0.00 CHF|.| "),
        ("Mixte", "UNKNOWN|||"),
    ] {
        assert_eq!(f[name], want, "{name}");
    }
}

#[test]
fn values_survive_a_round_trip() {
    let d = tempfile::tempdir().unwrap();
    // Read back by another script, whose default formats differ
    run(d.path(), &(source() + &dump("T", &FIELDS, "before.csv")));
    run(d.path(), &format!("U: LOAD * FROM t.qvd (qvd); STORE U INTO u.qvd (qvd);\n{}", dump("U", &FIELDS, "after.csv")));
    let before = text(d.path(), "before.csv");
    assert_eq!(before, text(d.path(), "after.csv"));
    for x in ["janv.,1,", "02/2024,45337,", "15.03.2024,45366,", "15.04.2024 18:00:00,45397.75,", "lun.,0,", "36:00:00,1.5,", "1 234.50 CHF,1234.5,"] {
        assert!(before.contains(x), "{x} missing:\n{before}");
    }
    // Month names belong to the script; every other header is stored again unchanged
    assert_eq!(formats(&d.path().join("t.qvd")), formats(&d.path().join("u.qvd")));
}

#[test]
fn a_text_that_differs_from_the_format_is_unknown() {
    let d = tempfile::tempdir().unwrap();
    run(d.path(), &format!("{FRENCH}T: LOAD * INLINE [Exact, Short, Code, Whole, Gap\n01.02.2024, 1.2.2024, 007, 12, 5\n03.04.2024, 03.04.2024, 8, -3,\n];
STORE T INTO t.qvd (qvd);"));
    let f = formats(&d.path().join("t.qvd"));
    assert_eq!(f["Exact"], "DATE|DD.MM.YYYY||");
    assert_eq!(f["Short"], "UNKNOWN|||");
    assert_eq!(f["Code"], "UNKNOWN|||");
    assert_eq!(f["Whole"], "INTEGER|###0|.|");
}

/// File laid out like those of QlikView: `(name, type, format, symbols)`, one symbol per row.
fn qlik_file(p: &Path, fields: &[(&str, &str, &str, [Vec<u8>; 2])]) {
    let (mut head, mut body) = (String::new(), vec![]);
    for (i, (name, ty, fmt, syms)) in fields.iter().enumerate() {
        let s = syms.concat();
        head += &format!(
            "<QvdFieldHeader><FieldName>{name}</FieldName><BitOffset>{i}</BitOffset><BitWidth>1</BitWidth><Bias>0</Bias><NumberFormat><Type>{ty}</Type><nDec>0</nDec><UseThou>0</UseThou><Fmt>{fmt}</Fmt><Dec></Dec><Thou></Thou></NumberFormat><NoOfSymbols>2</NoOfSymbols><Offset>{}</Offset><Length>{}</Length></QvdFieldHeader>",
            body.len(), s.len()
        );
        body.extend(s);
    }
    let mut b = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<QvdTableHeader><QvBuildNo>50624</QvBuildNo><CreatorDoc>Test.qvw</CreatorDoc><TableName>T</TableName><Fields>{head}</Fields><RecordByteSize>1</RecordByteSize><NoOfRecords>2</NoOfRecords><Offset>{}</Offset><Length>2</Length></QvdTableHeader>\r\n\0",
        body.len()
    )
    .into_bytes();
    b.extend(body);
    b.extend([0, (1u8 << fields.len()) - 1]);
    std::fs::write(p, b).unwrap();
}
/// Integer symbol, with or without text.
fn sym(n: i32, text: Option<&str>) -> Vec<u8> {
    let mut b = vec![if text.is_some() { 5 } else { 1 }];
    b.extend(n.to_le_bytes());
    if let Some(t) = text {
        b.extend(t.bytes().chain([0]));
    }
    b
}

#[test]
fn qlik_files_use_the_stored_text_then_the_header_format() {
    let d = tempfile::tempdir().unwrap();
    qlik_file(&d.path().join("q.qvd"), &[
        ("Jour", "DATE", "DD.MM.YYYY", [sym(45337, Some("15.02.2024")), sym(45366, None)]),
        ("Periode", "DATE", "MM/YYYY", [sym(45337, Some("02/2024")), sym(45366, None)]),
        ("SansFormat", "DATE", "", [sym(45337, Some("le 15")), sym(45366, None)]),
        ("Mois", "UNKNOWN", "", [sym(2, Some("févr.")), sym(3, Some("mars"))]),
        // Written by loadcraft up to 0.2.0
        ("Ancien", "INTEGER", "", [sym(2, Some("févr.")), sym(3, None)]),
    ]);
    run(d.path(), "SET DateFormat='YYYY-MM-DD'; T: LOAD * FROM q.qvd (qvd); STORE T INTO out.csv (txt); STORE T INTO again.qvd (qvd);");
    assert_eq!(
        text(d.path(), "out.csv"),
        "Jour,Periode,SansFormat,Mois,Ancien\n15.02.2024,02/2024,le 15,févr.,févr.\n15.03.2024,03/2024,2024-03-15,mars,3\n"
    );
    let f = formats(&d.path().join("again.qvd"));
    assert_eq!(["Jour", "Periode", "SansFormat", "Mois", "Ancien"].map(|n| f[n].as_str()), [
        "DATE|DD.MM.YYYY||", "DATE|MM/YYYY||", "UNKNOWN|||", "UNKNOWN|||", "UNKNOWN|||"
    ]);
}
