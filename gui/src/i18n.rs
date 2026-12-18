//! Interface languages: English in the source, French from the tables below.
//!
//! The engine only speaks English; its messages are recognised and translated here for display.
use crate::engine_fr::ENGINE;
use std::fmt::Display;
use std::sync::{LazyLock, OnceLock};

static FRENCH: OnceLock<bool> = OnceLock::new();

/// Picks the language: `LOADCRAFT_LANG` (`en` or `fr`) if set, otherwise the system language.
pub fn init() {
    let lang = std::env::var("LOADCRAFT_LANG").ok().filter(|l| !l.is_empty()).or_else(sys_locale::get_locale);
    _ = FRENCH.set(lang.is_some_and(|l| is_french(&l)));
}

fn is_french(locale: &str) -> bool {
    locale.split(['-', '_', '.']).next().is_some_and(|l| l.eq_ignore_ascii_case("fr"))
}

pub fn french() -> bool {
    FRENCH.get().copied().unwrap_or(false)
}

/// Interface text in the current language.
pub fn tr(en: &'static str) -> &'static str {
    if french() { ui_fr(en).unwrap_or(en) } else { en }
}

/// Like `tr`, for a text only known at run time (example titles).
pub fn tr_owned(en: &str) -> String {
    if french() { ui_fr(en).unwrap_or(en).to_string() } else { en.to_string() }
}

/// Translates `en`, then replaces each `{}` with the next argument.
pub fn fill(en: &'static str, args: &[&dyn Display]) -> String {
    fill_in(tr(en), args)
}

fn fill_in(template: &str, args: &[&dyn Display]) -> String {
    let mut args = args.iter();
    let mut parts = template.split("{}");
    let mut out = parts.next().unwrap_or("").to_string();
    for p in parts {
        if let Some(a) = args.next() {
            out += &a.to_string();
        }
        out += p;
    }
    out
}

pub fn grouped(n: usize) -> String {
    group(n, french())
}

fn group(n: usize, fr: bool) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(if fr { '\u{202f}' } else { ',' });
        }
        o.push(c);
    }
    o
}

/// “1 row”, “2 rows”; `one` is the English singular.
pub fn plural(n: usize, one: &'static str) -> String {
    count(n, one, french())
}

fn count(n: usize, one: &str, fr: bool) -> String {
    let words = match fr {
        // In French 0 is singular, and adjectives agree: “2 erreurs ignorées”
        true if n > 1 => ui_fr(one).unwrap_or(one).split(' ').map(|w| format!("{w}s")).collect::<Vec<_>>().join(" "),
        true => ui_fr(one).unwrap_or(one).to_string(),
        false if n == 1 => one.to_string(),
        false => format!("{one}s"),
    };
    format!("{} {words}", group(n, fr))
}

/// Duration in seconds, with one decimal.
pub fn seconds(s: f32) -> String {
    let t = format!("{s:.1} s");
    if french() { t.replace('.', ",") } else { t }
}

/// Message from the engine (log, error, save report) in the current language.
pub fn message(msg: &str) -> String {
    if french() { message_fr(msg) } else { msg.to_string() }
}

fn message_fr(msg: &str) -> String {
    // The text of a TRACE belongs to the script
    if msg.starts_with("TRACE ") {
        return msg.to_string();
    }
    /// Templates, most specific first
    static SORTED: LazyLock<Vec<(Vec<&str>, &str)>> = LazyLock::new(|| {
        let mut l: Vec<_> = ENGINE.iter().map(|(en, fr)| (en.split("{}").collect::<Vec<_>>(), *fr)).collect();
        l.sort_by_key(|(p, _)| std::cmp::Reverse(p.iter().map(|s| s.len()).sum::<usize>()));
        l
    });
    for (parts, fr) in SORTED.iter() {
        if let Some(found) = captures(parts, msg) {
            // “Reading a.csv: cause”: the cause is not part of the file name
            let open_end = parts.len() > 1 && parts.last() == Some(&"") && !parts.iter().any(|p| p.contains(": "));
            if open_end && found.last().is_some_and(|f| f.contains(": ")) {
                continue;
            }
            let found: Vec<String> = found.into_iter().map(message_fr).collect();
            let args: Vec<&dyn Display> = found.iter().map(|s| s as &dyn Display).collect();
            return fill_in(fr, &args);
        }
    }
    // “what: cause”; a system cause stays as it is
    if let Some((a, b)) = msg.split_once(": ") {
        let (ta, tb) = (message_fr(a), message_fr(b));
        if ta != a || tb != b {
            return format!("{ta} : {tb}");
        }
    }
    msg.to_string()
}

/// Texts found between `parts`, if `s` has that shape.
fn captures<'a>(parts: &[&str], s: &'a str) -> Option<Vec<&'a str>> {
    fn rest<'a>(parts: &[&str], s: &'a str, out: &mut Vec<&'a str>) -> bool {
        let Some((p, next)) = parts.split_first() else { return s.is_empty() };
        if next.is_empty() {
            return s.strip_suffix(p).map(|x| out.push(x)).is_some();
        }
        for (i, _) in s.match_indices(p) {
            out.push(&s[..i]);
            if rest(next, &s[i + p.len()..], out) {
                return true;
            }
            out.pop();
        }
        false
    }
    let mut out = vec![];
    let s = s.strip_prefix(parts[0])?;
    rest(&parts[1..], s, &mut out).then_some(out)
}

fn ui_fr(en: &str) -> Option<&'static str> {
    UI.iter().find(|x| x.0 == en).map(|x| x.1)
}

const UI: &[(&str, &str)] = &[
    // Menus and toolbar
    ("About Loadcraft", "À propos de Loadcraft"),
    ("Version {}", "Version {}"),
    ("Runs Qlik load scripts and saves their tables to SQL or CSV", "Exécute des scripts de chargement Qlik et enregistre leurs tables en SQL ou CSV"),
    ("Developed by {}", "Développé par {}"),
    ("Source code", "Code source"),
    ("MIT License", "Licence MIT"),
    ("Not affiliated with or endorsed by QlikTech International AB.", "Projet indépendant, sans lien avec QlikTech International AB."),
    ("Quit Loadcraft", "Quitter Loadcraft"),
    ("File", "Fichier"),
    ("New Script", "Nouveau script"),
    ("Open…", "Ouvrir…"),
    ("Save", "Enregistrer"),
    ("Save As…", "Enregistrer sous…"),
    ("Edit", "Édition"),
    ("Undo", "Annuler"),
    ("Redo", "Rétablir"),
    ("Cut", "Couper"),
    ("Copy", "Copier"),
    ("Paste", "Coller"),
    ("Select All", "Tout sélectionner"),
    ("Examples", "Exemples"),
    ("Script", "Script"),
    ("Check", "Vérifier"),
    ("Run", "Exécuter"),
    ("Stop", "Arrêter"),
    // Example titles (first line of each script)
    ("Budget", "Budget"),
    ("Calendar", "Calendrier"),
    ("Cleaning hand-typed data", "Nettoyage de données saisies à la main"),
    ("Incremental load with a QVD", "Chargement incrémental avec un QVD"),
    ("Organisation chart", "Organigramme"),
    ("Sales", "Ventes"),
    ("Shifts and schedules", "Équipes et horaires"),
    // Window, editor and files
    ("Open a script or type it here", "Ouvrez un script ou saisissez-le ici"),
    ("Ready", "Prêt"),
    ("Untitled", "Sans titre"),
    (" (modified)", " (modifié)"),
    ("Discard the changes to “{}”?", "Abandonner les modifications de « {} » ?"),
    ("They have not been saved.", "Elles n'ont pas été enregistrées."),
    ("Cancel", "Annuler"),
    ("Discard", "Abandonner"),
    ("Open", "Ouvrir"),
    ("Unsaved script", "Script non enregistré"),
    ("Line {}, column {}", "Ligne {}, colonne {}"),
    // Run
    ("Stop the current run first.", "Arrêtez d'abord l'exécution en cours."),
    (
        "No problems found. Statements containing $(…) are only checked at run time.",
        "Aucun problème détecté. Les instructions contenant $(…) ne sont vérifiées qu'à l'exécution.",
    ),
    ("No problems found", "Aucun problème détecté"),
    ("{} in the script", "{} dans le script"),
    ("Complete the save settings", "Complétez les réglages d'enregistrement"),
    ("Running…", "Exécution en cours…"),
    ("Stopping…", "Arrêt en cours…"),
    ("Run interrupted", "Exécution interrompue"),
    ("The script failed, nothing was saved", "Le script a échoué, rien n'a été enregistré"),
    ("Script run, but saving failed", "Script exécuté, mais l'enregistrement a échoué"),
    ("{}, {} in {}", "{}, {} en {}"),
    ("Finished: {}", "Terminé : {}"),
    ("preview, nothing was saved", "aperçu, rien n'a été enregistré"),
    ("problem", "problème"),
    ("ignored error", "erreur ignorée"),
    ("table", "table"),
    ("row", "ligne"),
    ("column", "colonne"),
    ("hidden line", "ligne masquée"),
    // Results and log
    ("Run the script to see the resulting tables", "Exécutez le script pour voir les tables obtenues"),
    ("No tables to show", "Aucune table à afficher"),
    ("First {} rows of {}, {}", "{} premières lignes sur {}, {}"),
    ("No rows in this table", "Aucune ligne dans cette table"),
    ("Warning: ", "Avertissement : "),
    ("Tables", "Tables"),
    ("Tables ({})", "Tables ({})"),
    ("Log", "Journal"),
    ("Go to line {}", "Aller à la ligne {}"),
    ("integer", "entier"),
    ("number", "nombre"),
    ("date", "date"),
    ("date and time", "date et heure"),
    ("time", "heure"),
    ("text", "texte"),
    // Save settings
    ("Save to", "Enregistrer dans"),
    ("Preview only", "Aperçu seulement"),
    ("MySQL / MariaDB", "MySQL / MariaDB"),
    ("SQLite database", "Base SQLite"),
    (".sql file", "Fichier .sql"),
    ("CSV files, one per table", "Fichiers CSV, un par table"),
    ("Semicolon ( ; )", "Point-virgule ( ; )"),
    ("Comma ( , )", "Virgule ( , )"),
    ("Tab", "Tabulation"),
    ("PostgreSQL", "PostgreSQL"),
    ("SQLite", "SQLite"),
    ("Refuse, change nothing", "Refuser, ne rien modifier"),
    ("Replace the table", "Remplacer la table"),
    ("Append the rows", "Ajouter les lignes"),
    ("Automatic", "Automatique"),
    ("Displayed text", "Texte affiché"),
    ("Numeric value", "Valeur numérique"),
    ("Both (__num column)", "Les deux (colonne __num)"),
    ("result", "resultat"),
    ("Existing database", "Base existante"),
    ("None", "Aucun"),
    ("Script folder", "Dossier du script"),
    ("Data=/path/to/folder", "Data=/chemin/du/dossier"),
    ("C:\\Data=/local/path", "C:\\Data=/chemin/local"),
    ("NAME=mysql://… or sqlite:file.db", "NOM=mysql://… ou sqlite:fichier.db"),
    ("vYear=2024", "vAnnee=2024"),
    ("Enter the server", "Indiquez le serveur"),
    ("Invalid port", "Port invalide"),
    ("Enter the database", "Indiquez la base de données"),
    ("Enter the user", "Indiquez l'utilisateur"),
    ("Choose a file", "Choisissez un fichier"),
    ("Connection successful (server {})", "Connexion réussie (serveur {})"),
    ("Choose", "Choisir"),
    ("Choose…", "Choisir…"),
    ("Without a full path: next to the script.", "Sans chemin complet : à côté du script."),
    ("Without a full path: in your home folder.", "Sans chemin complet : dans votre dossier personnel."),
    ("Server", "Serveur"),
    ("Port", "Port"),
    ("Database", "Base de données"),
    ("User", "Utilisateur"),
    ("Password", "Mot de passe"),
    ("Unencrypted connection: only use it on a trusted network.", "Connexion non chiffrée : à réserver à un réseau de confiance."),
    ("Test connection", "Tester la connexion"),
    ("Folder", "Dossier"),
    ("{} It is created if missing.", "{} Il est créé s'il manque."),
    ("Separator", "Séparateur"),
    (".csv.gz files, much smaller to transfer.", "Fichiers .csv.gz, bien plus petits à transférer."),
    ("Compress with gzip", "Compresser avec gzip"),
    ("Dialect", "Dialecte"),
    ("If a table already exists", "Si une table existe déjà"),
    ("Table prefix", "Préfixe des tables"),
    ("Dual values", "Valeurs à double forme"),
    ("Qlik keeps a number and a text, for example 1 and “Jan”.", "Qlik garde un nombre et un texte, par exemple 1 et « janv. »."),
    ("Working directory", "Répertoire de travail"),
    ("lib:// folders", "Dossiers lib://"),
    ("Paths to replace", "Chemins à remplacer"),
    ("SELECT connections", "Connexions des SELECT"),
    ("Variables", "Variables"),
    ("Runs commands on this computer.", "Lance des commandes sur cet ordinateur."),
    ("Allow EXECUTE", "Autoriser EXECUTE"),
    ("Advanced options", "Options avancées"),
    ("One NAME=VALUE entry per line.", "Une entrée NOM=VALEUR par ligne."),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages() {
        assert!(is_french("fr") && is_french("fr-CH") && is_french("fr_FR.UTF-8"));
        assert!(!is_french("en-US") && !is_french("fry") && !is_french(""));
    }

    #[test]
    fn numbers_and_plurals() {
        assert_eq!([group(1234567, true), group(1234567, false)], ["1\u{202f}234\u{202f}567", "1,234,567"]);
        assert_eq!([count(0, "row", false), count(1, "row", false), count(2, "row", false)], ["0 rows", "1 row", "2 rows"]);
        assert_eq!([count(0, "row", true), count(2, "ignored error", true)], ["0 ligne", "2 erreurs ignorées"]);
    }

    #[test]
    fn engine_messages() {
        for (en, fr) in [
            ("Field not found: “l'été” in “Sales”", "Champ introuvable : « l'été » dans « Sales »"),
            (
                "Line 5: Syntax error: end of statement expected, near “b FROM x”\n    > T: LOAD a b FROM x",
                "Ligne 5 : Erreur de syntaxe : fin d'instruction attendue, près de « b FROM x »\n    > T: LOAD a b FROM x",
            ),
            ("Table not found: “u” (names are case-sensitive: “U” exists)", "Table introuvable : « u » (la casse compte : « U » existe)"),
            ("Field not found: “x”. Available fields: none", "Champ introuvable : « x ». Champs disponibles : aucun"),
            ("Sales: 3 rows, 4 fields", "Sales : 3 lignes, 4 champs"),
            ("Reading /tmp/a.csv: No such file", "Lecture de /tmp/a.csv : No such file"),
            ("A line: NAME=VALUE expected (got “x”)", "Une ligne : NOM=VALEUR attendu (reçu « x »)"),
            // Texts written by the script's author are left alone
            ("TRACE Reading x: Run interrupted", "TRACE Reading x: Run interrupted"),
            ("note: hello", "note: hello"),
        ] {
            assert_eq!(message_fr(en), fr);
        }
    }

    /// Real engine errors are entirely recognised.
    #[test]
    fn real_errors() {
        for s in ["T: LOAD a b FROM x;", "IF 1 THEN", "LET a = Foo(1);", "T: LOAD a FROM absent.csv (txt);", "EXECUTE x;", "T: LOAD x RESIDENT U;"] {
            let o = loadcraft::job::Options::new(s.into(), "t.qvs".into());
            let e = loadcraft::job::run(&o, std::sync::Arc::new(|_: loadcraft::job::Level, _: &str| {}), Default::default()).err().unwrap().msg;
            let fr = message_fr(&e);
            assert!(fr.starts_with("Ligne 1 : "), "{e} => {fr}");
            for w in ["not found", "expected", "without", "Unknown", "disabled", "“"] {
                assert!(!fr.contains(w), "{e} => {fr}");
            }
        }
    }

    /// Every text passed to `tr`, `fill` or `plural` has a French version.
    #[test]
    fn interface_fully_translated() {
        let mut n = 0;
        for src in [include_str!("main.rs"), include_str!("about.rs"), include_str!("app.rs"), include_str!("settings.rs"), include_str!("results.rs")] {
            for call in ["tr(\"", "fill(\"", "label(\""] {
                for s in src.split(call).skip(1) {
                    let s = s.split("\")").next().unwrap().split("\",").next().unwrap().replace("\\\\", "\\");
                    assert!(ui_fr(&s).is_some(), "not translated: {s}");
                    n += 1;
                }
            }
        }
        assert!(n > 80, "{n}");
        for (en, fr) in UI.iter().chain(ENGINE) {
            assert_eq!(en.matches("{}").count(), fr.matches("{}").count(), "{en}");
        }
    }

    /// The engine messages translated here are still those of the engine.
    #[test]
    fn engine_table_up_to_date() {
        let src = [
            include_str!("../../src/agg.rs"),
            include_str!("../../src/db.rs"),
            include_str!("../../src/eval.rs"),
            include_str!("../../src/export.rs"),
            include_str!("../../src/expr.rs"),
            include_str!("../../src/files.rs"),
            include_str!("../../src/funcs.rs"),
            include_str!("../../src/interp.rs"),
            include_str!("../../src/job.rs"),
            include_str!("../../src/load.rs"),
            include_str!("../../src/paths.rs"),
            include_str!("../../src/qvd.rs"),
            include_str!("../../src/script.rs"),
            include_str!("../../src/state.rs"),
            include_str!("../../src/stmt.rs"),
            include_str!("app.rs"),
            include_str!("settings.rs"),
        ]
        .concat();
        // `{name}` → `{}`
        let mut plain = String::new();
        let mut parts = src.split('{');
        plain.push_str(parts.next().unwrap());
        for p in parts {
            plain.push('{');
            let name = p.chars().take_while(|c| c.is_ascii_lowercase() || *c == '_').count();
            plain.push_str(if p[name..].starts_with('}') { &p[name..] } else { p });
        }
        let plain = plain.replace("\\n", "\n").replace("\\\"", "\"");
        for (en, _) in ENGINE {
            let en = en.strip_suffix(": none").unwrap_or(en);
            assert!(plain.contains(en), "no longer in the engine: {en}");
        }
    }
}
