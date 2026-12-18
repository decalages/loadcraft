//! “Save to” panel: SQL destination and run options.
use crate::i18n::{fill, message, tr};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::collapsible::Collapsible;
use gpui_kit::component::form::{field, v_form, Field};
use gpui_kit::component::input::{Input, InputContentType, InputState, Textarea, TextareaState};
use gpui_kit::component::radio::RadioGroup;
use gpui_kit::component::select::{Select, SelectState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, IndexPath, Sizable as _, StyledExt as _};
use gpui_kit::*;
use loadcraft::export::{Csv, Dialect, DualMode, IfExists};
use loadcraft::job::{self, Options};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dest {
    Preview,
    Mysql,
    Sqlite,
    Sql,
    Csv,
}
const DESTS: [(Dest, &str); 5] =
    [(Dest::Preview, "Preview only"), (Dest::Mysql, "MySQL / MariaDB"), (Dest::Sqlite, "SQLite database"), (Dest::Sql, ".sql file"), (Dest::Csv, "CSV files, one per table")];
const SEPARATORS: [(char, &str); 3] = [(';', "Semicolon ( ; )"), (',', "Comma ( , )"), ('\t', "Tab")];
const DIALECTS: [(Dialect, &str); 3] = [(Dialect::Mysql, "MySQL / MariaDB"), (Dialect::Postgres, "PostgreSQL"), (Dialect::Sqlite, "SQLite")];
const EXISTS: [(IfExists, &str); 3] =
    [(IfExists::Fail, "Refuse, change nothing"), (IfExists::Replace, "Replace the table"), (IfExists::Append, "Append the rows")];
const DUALS: [(DualMode, &str); 4] = [
    (DualMode::Auto, "Automatic"),
    (DualMode::Text, "Displayed text"),
    (DualMode::Num, "Numeric value"),
    (DualMode::Both, "Both (__num column)"),
];

type Choice = Entity<SelectState<Vec<SharedString>>>;

/// Field to correct and message to show below it
pub type FormError = (&'static str, String);

pub struct Settings {
    pub dest: Dest,
    host: Entity<InputState>,
    port: Entity<InputState>,
    base: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    sqlite: Entity<InputState>,
    csv: Entity<InputState>,
    separator: Choice,
    gzip: bool,
    sql: Entity<InputState>,
    dialect: Choice,
    exists: Choice,
    dual: Choice,
    prefix: Entity<InputState>,
    advanced: bool,
    workdir: Entity<InputState>,
    libs: Entity<TextareaState>,
    paths: Entity<TextareaState>,
    connections: Entity<TextareaState>,
    vars: Entity<TextareaState>,
    allow_execute: bool,
    pub error: Option<FormError>,
    /// Result of the last connection test
    tested: Option<Result<String, String>>,
    testing: bool,
    /// Form locked during a run
    pub locked: bool,
    script: Option<PathBuf>,
}

fn choice<T>(l: &[(T, &'static str)], w: &mut Window, cx: &mut Context<Settings>) -> Choice {
    let items: Vec<SharedString> = l.iter().map(|x| SharedString::from(tr(x.1))).collect();
    cx.new(|cx| SelectState::new(items, Some(IndexPath::default()), w, cx))
}

fn home(p: &str) -> PathBuf {
    match (p.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(r), Some(h)) => Path::new(&h).join(r),
        _ => PathBuf::from(p),
    }
}

/// Suggested output name for a script
fn proposed(script: Option<&Path>, ext: &str) -> String {
    let stem = script.and_then(|p| p.file_stem()).map_or(tr("result").into(), |s| s.to_string_lossy().into_owned());
    format!("{stem}.{ext}")
}

/// Suggested CSV folder for a script
fn proposed_dir(script: Option<&Path>) -> String {
    let stem = script.and_then(|p| p.file_stem()).map_or(tr("result").into(), |s| s.to_string_lossy().into_owned());
    format!("{stem}-csv")
}

/// Encodes a URL component: everything but the always-safe characters.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

impl Settings {
    pub fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |v: &str, hint: &str, w: &mut Window, cx: &mut Context<Self>| {
            let (v, hint) = (v.to_string(), hint.to_string());
            cx.new(|cx| InputState::new(w, cx).placeholder(hint).default_value(v))
        };
        let area = |hint: &str, w: &mut Window, cx: &mut Context<Self>| {
            let hint = hint.to_string();
            cx.new(|cx| TextareaState::new(w, cx).auto_grow(2, 5).placeholder(hint))
        };
        Settings {
            dest: Dest::Preview,
            host: input("127.0.0.1", "", w, cx),
            port: input("3306", "", w, cx),
            base: input("", tr("Existing database"), w, cx),
            user: input("", "", w, cx),
            password: cx.new(|cx| InputState::new(w, cx).masked(true)),
            sqlite: input(&proposed(None, "db"), "", w, cx),
            csv: input(&proposed_dir(None), "", w, cx),
            separator: choice(&SEPARATORS, w, cx),
            gzip: false,
            sql: input(&proposed(None, "sql"), "", w, cx),
            dialect: choice(&DIALECTS, w, cx),
            exists: choice(&EXISTS, w, cx),
            dual: choice(&DUALS, w, cx),
            prefix: input("", tr("None"), w, cx),
            advanced: false,
            workdir: input("", tr("Script folder"), w, cx),
            libs: area(tr("Data=/path/to/folder"), w, cx),
            paths: area(tr("C:\\Data=/local/path"), w, cx),
            connections: area(tr("NAME=mysql://… or sqlite:file.db"), w, cx),
            vars: area(tr("vYear=2024"), w, cx),
            allow_execute: false,
            error: None,
            tested: None,
            testing: false,
            locked: false,
            script: None,
        }
    }

    pub fn set_script(&mut self, p: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.script, p);
        let names: [(&Entity<InputState>, &dyn Fn(Option<&Path>) -> String); 3] =
            [(&self.sqlite, &|p| proposed(p, "db")), (&self.sql, &|p| proposed(p, "sql")), (&self.csv, &proposed_dir)];
        for (state, name) in names {
            // A name chosen by the user is kept; only the suggested name follows the script.
            let cur = state.read(cx).value();
            if cur.is_empty() || cur == name(old.as_deref()) {
                let v = name(self.script.as_deref());
                state.update(cx, |s, cx| s.set_value(v, w, cx));
            }
        }
        cx.notify();
    }

    /// Base folder of relative paths: the script's folder, otherwise the home folder.
    fn dir(&self) -> PathBuf {
        self.script.as_ref().and_then(|p| p.parent()).map_or_else(|| home("~/"), |p| p.to_path_buf())
    }

    fn pick<T: Copy>(l: &[(T, &str)], s: &Choice, cx: &App) -> T {
        l[s.read(cx).selected_index(cx).map_or(0, |i| i.row)].0
    }

    fn mysql_url(&self, cx: &App) -> Result<String, FormError> {
        let v = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let (host, port, base, user) = (v(&self.host), v(&self.port), v(&self.base), v(&self.user));
        if host.is_empty() {
            return Err(("host", tr("Enter the server").into()));
        }
        if port.parse::<u16>().is_err() {
            return Err(("port", tr("Invalid port").into()));
        }
        if base.is_empty() {
            return Err(("base", tr("Enter the database").into()));
        }
        if user.is_empty() {
            return Err(("user", tr("Enter the user").into()));
        }
        let password = self.password.read(cx).value();
        Ok(format!("mysql://{}:{}@{host}:{port}/{}", encode(&user), encode(&password), encode(&base)))
    }

    pub fn options(&self, script: String, cx: &App) -> Result<Options, FormError> {
        let dir = self.dir();
        let path = self.script.clone().unwrap_or_else(|| dir.join("untitled.qvs"));
        let file = |s: &Entity<InputState>, id| {
            let v = s.read(cx).value();
            if v.trim().is_empty() { Err((id, tr("Choose a file").to_string())) } else { Ok(dir.join(home(v.trim()))) }
        };
        let lines = |s: &Entity<TextareaState>, id: &'static str| {
            let v = s.read(cx).value();
            job::pairs(v.lines().map(str::trim).filter(|l| !l.is_empty()), "A line").map_err(|e| (id, message(&e.msg)))
        };
        let mut o = Options::new(script, path);
        match self.dest {
            Dest::Preview => {}
            Dest::Mysql => o.mysql = Some(self.mysql_url(cx)?),
            Dest::Sqlite => o.sqlite = Some(file(&self.sqlite, "sqlite")?),
            Dest::Sql => o.sql = Some((file(&self.sql, "sql")?, Self::pick(&DIALECTS, &self.dialect, cx))),
            Dest::Csv => {
                o.csv = Some(Csv { dir: file(&self.csv, "csv")?, separator: Self::pick(&SEPARATORS, &self.separator, cx), gzip: self.gzip })
            }
        }
        o.if_exists = Self::pick(&EXISTS, &self.exists, cx);
        o.dual = Self::pick(&DUALS, &self.dual, cx);
        o.table_prefix = self.prefix.read(cx).value().trim().to_string();
        let w = self.workdir.read(cx).value();
        if !w.trim().is_empty() {
            o.workdir = Some(dir.join(home(w.trim())));
        }
        o.libs = lines(&self.libs, "libs")?;
        o.paths = lines(&self.paths, "paths")?;
        for (_, p) in o.libs.iter_mut().chain(&mut o.paths) {
            *p = dir.join(home(p)).display().to_string();
        }
        o.connections = lines(&self.connections, "connections")?;
        o.vars = lines(&self.vars, "vars")?;
        o.allow_execute = self.allow_execute;
        Ok(o)
    }

    pub fn fail(&mut self, e: FormError, cx: &mut Context<Self>) {
        if ["libs", "paths", "connections", "vars"].contains(&e.0) {
            self.advanced = true;
        }
        self.error = Some(e);
        cx.notify();
    }

    fn test(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.tested = None;
        match self.mysql_url(cx) {
            Err(e) => self.error = Some(e),
            Ok(url) => {
                self.testing = true;
                cx.spawn(async move |this, cx| {
                    let r = cx.background_spawn(async move { job::test_mysql(&url) }).await;
                    _ = this.update(cx, |this, cx| {
                        this.testing = false;
                        this.tested = Some(r.map(|v| fill("Connection successful (server {})", &[&v])).map_err(|e| message(&e.msg)));
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn browse(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.dest == Dest::Csv {
            let state = self.csv.clone();
            let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(tr("Choose").into()) });
            cx.spawn_in(w, async move |_, cx| {
                if let Ok(Ok(Some(p))) = rx.await {
                    if let Some(p) = p.into_iter().next() {
                        _ = state.update_in(cx, |s, w, cx| s.set_value(p.display().to_string(), w, cx));
                    }
                }
            })
            .detach();
            return;
        }
        let (state, ext) = match self.dest {
            Dest::Sqlite => (self.sqlite.clone(), "db"),
            _ => (self.sql.clone(), "sql"),
        };
        let cur = self.dir().join(home(state.read(cx).value().trim()));
        let dir = cur.parent().filter(|p| p.is_dir()).map(|p| p.to_path_buf()).unwrap_or_else(|| home("~/"));
        let name = cur.file_name().map_or_else(|| proposed(self.script.as_deref(), ext), |n| n.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(w, async move |_, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                _ = state.update_in(cx, |s, w, cx| s.set_value(p.display().to_string(), w, cx));
            }
        })
        .detach();
    }

    fn field(&self, id: &'static str, label: &'static str) -> Field {
        let f = field().label(label);
        match &self.error {
            Some((e, m)) if *e == id => f.error(m.clone()),
            _ => f,
        }
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = self.locked;
        let muted = cx.theme().muted_foreground;
        let input = |s: &Entity<InputState>, label: &'static str| Input::new(s).small().disabled(off).aria_label(label);
        let select = |s: &Choice, label: &'static str| Select::new(s).small().disabled(off).accessibility_label(label);
        let area = |s: &Entity<TextareaState>, label: &'static str| Textarea::new(s).small().disabled(off).aria_label(label);
        let file = |s: &Entity<InputState>, cx: &mut Context<Self>| {
            div().h_flex().gap_2().child(div().flex_1().min_w_0().child(input(s, tr("File")))).child(
                Button::new("browse").small().outline().label(tr("Choose…")).disabled(off).on_click(cx.listener(|t, _, w, cx| t.browse(w, cx))),
            )
        };

        let place: SharedString = if self.script.is_some() { tr("Without a full path: next to the script.") } else { tr("Without a full path: in your home folder.") }.into();
        let mut form = v_form().small();
        match self.dest {
            Dest::Preview => {}
            Dest::Mysql => {
                form = form
                    .child(self.field("host", tr("Server")).child(input(&self.host, tr("Server"))))
                    .child(self.field("port", tr("Port")).child(input(&self.port, tr("Port"))))
                    .child(self.field("base", tr("Database")).child(input(&self.base, tr("Database"))))
                    .child(self.field("user", tr("User")).child(input(&self.user, tr("User"))))
                    .child(
                        self.field("password", tr("Password"))
                            .description(tr("Unencrypted connection: only use it on a trusted network."))
                            .child(input(&self.password, tr("Password")).content_type(InputContentType::Password).mask_toggle()),
                    )
                    .child(
                        field().label_indent(false).child(
                            div()
                                .v_flex()
                                .gap_2()
                                .items_start()
                                .child(
                                    Button::new("test")
                                        .small()
                                        .outline()
                                        .label(tr("Test connection"))
                                        .loading(self.testing)
                                        .disabled(off || self.testing)
                                        .on_click(cx.listener(|t, _, _, cx| t.test(cx))),
                                )
                                .children(self.tested.as_ref().map(|r| {
                                    let (c, s) = match r {
                                        Ok(s) => (cx.theme().success, s),
                                        Err(s) => (cx.theme().danger, s),
                                    };
                                    div().text_sm().text_color(c).child(s.clone())
                                })),
                        ),
                    );
            }
            Dest::Csv => {
                form = form
                    .child(
                        self.field("csv", tr("Folder"))
                            .description(SharedString::from(fill("{} It is created if missing.", &[&place])))
                            .child(file(&self.csv, cx)),
                    )
                    .child(field().label(tr("Separator")).child(select(&self.separator, tr("Separator"))))
                    .child(
                        field().label_indent(false).description(tr(".csv.gz files, much smaller to transfer.")).child(
                            Checkbox::new("gzip").label(tr("Compress with gzip")).checked(self.gzip).disabled(off).on_change(cx.listener(|t, v, _, cx| {
                                t.gzip = *v;
                                cx.notify();
                            })),
                        ),
                    )
            }
            Dest::Sqlite => form = form.child(self.field("sqlite", tr("File")).description(place.clone()).child(file(&self.sqlite, cx))),
            Dest::Sql => {
                form = form
                    .child(self.field("sql", tr("File")).description(place).child(file(&self.sql, cx)))
                    .child(field().label(tr("Dialect")).child(select(&self.dialect, tr("Dialect"))))
            }
        }
        if self.dest != Dest::Preview {
            form = form
                .child(field().label(tr("If a table already exists")).child(select(&self.exists, tr("If a table already exists"))))
                .child(field().label(tr("Table prefix")).child(input(&self.prefix, tr("Table prefix"))));
        }
        form = form.child(
            field()
                .label(tr("Dual values"))
                .description(tr("Qlik keeps a number and a text, for example 1 and “Jan”."))
                .child(select(&self.dual, tr("Dual values"))),
        );

        let advanced = v_form()
            .small()
            .child(field().label(tr("Working directory")).child(input(&self.workdir, tr("Working directory"))))
            .child(self.field("libs", tr("lib:// folders")).child(area(&self.libs, tr("lib:// folders"))))
            .child(self.field("paths", tr("Paths to replace")).child(area(&self.paths, tr("Paths to replace"))))
            .child(self.field("connections", tr("SELECT connections")).child(area(&self.connections, tr("SELECT connections"))))
            .child(self.field("vars", tr("Variables")).child(area(&self.vars, tr("Variables"))))
            .child(
                field().label_indent(false).description(tr("Runs commands on this computer.")).child(
                    Checkbox::new("execute")
                        .label(tr("Allow EXECUTE"))
                        .checked(self.allow_execute)
                        .disabled(off)
                        .on_change(cx.listener(|t, v, _, cx| {
                            t.allow_execute = *v;
                            cx.notify();
                        })),
                ),
            );

        div()
            .v_flex()
            .gap_4()
            .p_4()
            .child(div().font_semibold().child(tr("Save to")))
            .child(
                RadioGroup::vertical("dest")
                    .children(DESTS.map(|d| tr(d.1)))
                    .selected_index(DESTS.iter().position(|d| d.0 == self.dest))
                    .disabled(off)
                    .on_change(cx.listener(|t, i: &usize, _, cx| {
                        t.dest = DESTS[*i].0;
                        t.error = None;
                        t.tested = None;
                        cx.notify();
                    })),
            )
            .child(form)
            .child(
                Collapsible::new()
                    .gap_4()
                    .open(self.advanced)
                    .child(
                        div().h_flex().child(Button::new("advanced")
                            .ghost()
                            .small()
                            .icon(if self.advanced { IconName::ChevronDown } else { IconName::ChevronRight })
                            .label(tr("Advanced options"))
                            .aria_expanded(self.advanced)
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.advanced = !t.advanced;
                                cx.notify();
                            }))),
                    )
                    .content(
                        div()
                            .v_flex()
                            .gap_4()
                            .child(div().text_sm().text_color(muted).child(tr("One NAME=VALUE entry per line.")))
                            .child(advanced),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn password_encoded() {
        assert_eq!(super::encode("a@b:/é %"), "a%40b%3A%2F%C3%A9%20%25");
    }
}
