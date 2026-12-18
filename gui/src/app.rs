//! Main window: editor, results and runs.
use crate::examples::{self, Example};
use crate::i18n::{fill, french, grouped, message, plural, seconds, tr};
use crate::results::Results;
use crate::settings::Settings;
use crate::syntax::QlikHighlighter;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position};
use gpui_kit::component::notification::NotificationType;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::table::{DataTable, TableState};
use gpui_kit::component::{ActiveTheme as _, Theme, Disableable as _, IconName, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _};
use gpui_kit::*;
use loadcraft::job::{self, Level, Preview, Report};
use loadcraft::QErr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Opens an example script (“Examples” menus).
#[derive(Action, Clone, PartialEq)]
#[action(namespace = loadcraft, no_json)]
pub struct OpenExample {
    pub path: PathBuf,
}

actions!(loadcraft, [NewScript, OpenScript, SaveScript, SaveScriptAs, RunScript, StopScript, CheckScript, About, Quit]);

const PREVIEW_ROWS: usize = 1000;
/// Log lines shown; “Copy” gives them all
const LOG_SHOWN: usize = 1000;

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Results,
    Log,
}

struct Running {
    since: Instant,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Shared {
    lines: Vec<(Level, String)>,
    result: Option<Result<Report, QErr>>,
}

pub struct Main {
    focus: FocusHandle,
    editor: Entity<EditorState>,
    settings: Entity<Settings>,
    table: Entity<TableState<Results>>,
    path: Option<PathBuf>,
    /// Content saved on disk, used to detect changes
    saved: SharedString,
    bom: bool,
    dirty: bool,
    pane: Pane,
    log: Vec<(Level, SharedString)>,
    log_scroll: ScrollHandle,
    running: Option<Running>,
    status: (Level, SharedString),
    /// Script line blamed by the last error
    error_line: Option<u32>,
    examples: Vec<Example>,
    _subscriptions: Vec<Subscription>,
}

/// “Line 12: …” → 12. Errors inside an included file keep the line of the include.
fn line_of(msg: &str) -> Option<u32> {
    msg.strip_prefix("Line ")?.split(':').next()?.parse().ok()
}

impl Main {
    pub fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx).line_number(true).soft_wrap(false).placeholder(tr("Open a script or type it here")));
        editor.update(cx, |e, cx| e.set_highlighter_factory(Rc::new(|_| Some(Box::new(QlikHighlighter::default()))), cx));
        let settings = cx.new(|cx| Settings::new(window, cx));
        let table = cx.new(|cx| TableState::new(Results::default(), window, cx).sortable(false).col_movable(false).row_header(false));
        let sub = cx.subscribe_in(&editor, window, |this, e, ev: &InputEvent, window, cx| {
            if matches!(ev, InputEvent::Change) {
                let dirty = e.read(cx).value() != this.saved;
                if dirty != this.dirty {
                    this.dirty = dirty;
                    this.title(window);
                }
                cx.notify();
            }
        });
        // Light or dark theme like the system, even when it changes while running.
        Theme::sync_system_appearance(Some(window), cx);
        let appearance = cx.observe_window_appearance(window, |_, window, cx| Theme::sync_system_appearance(Some(window), cx));
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| this.update(cx, |this, cx| this.may_close(window, cx)).unwrap_or(true));
        let mut this = Main {
            focus: cx.focus_handle(),
            editor,
            settings,
            table,
            path: None,
            saved: "".into(),
            bom: false,
            dirty: false,
            pane: Pane::Results,
            log: vec![],
            log_scroll: ScrollHandle::new(),
            running: None,
            status: (Level::Info, tr("Ready").into()),
            error_line: None,
            examples: examples::find(),
            _subscriptions: vec![sub, appearance],
        };
        match open {
            Some(p) => this.load(p, window, cx),
            None => this.title(window),
        }
        this.editor.update(cx, |e, cx| e.focus(window, cx));
        this
    }

    // ------------------------------------------------------------ File

    fn name(&self) -> String {
        self.path.as_ref().and_then(|p| p.file_name()).map_or(tr("Untitled").into(), |n| n.to_string_lossy().into_owned())
    }

    fn title(&self, window: &mut Window) {
        window.set_window_title(&format!("{}{} — Loadcraft", self.name(), if self.dirty { tr(" (modified)") } else { "" }));
    }

    fn replace(&mut self, path: Option<PathBuf>, text: String, bom: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
        self.saved = self.editor.read(cx).value();
        (self.path, self.bom, self.dirty, self.error_line) = (path.clone(), bom, false, None);
        self.settings.update(cx, |s, cx| s.set_script(path, window, cx));
        self.status = (Level::Info, tr("Ready").into());
        self.title(window);
        cx.notify();
    }

    fn load(&mut self, p: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Absolute path: the script's folder is the base of relative files.
        let p = std::path::absolute(&p).unwrap_or(p);
        match job::read_script(&p) {
            Ok((text, bom)) => self.replace(Some(p), text, bom, window, cx),
            Err(e) => window.push_notification((NotificationType::Error, SharedString::from(message(&e.msg))), cx),
        }
    }

    fn write(&mut self, p: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.editor.read(cx).value();
        if let Err(e) = job::write_script(&p, &text, self.bom) {
            window.push_notification((NotificationType::Error, SharedString::from(message(&e.msg))), cx);
            return false;
        }
        (self.saved, self.dirty, self.path) = (text, false, Some(p.clone()));
        self.settings.update(cx, |s, cx| s.set_script(Some(p), window, cx));
        self.title(window);
        cx.notify();
        true
    }

    fn on_save(&mut self, _: &SaveScript, window: &mut Window, cx: &mut Context<Self>) {
        match self.path.clone() {
            Some(p) => {
                self.write(p, window, cx);
            }
            None => self.on_save_as(&SaveScriptAs, window, cx),
        }
    }

    fn on_save_as(&mut self, _: &SaveScriptAs, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
        let dir = dir.or_else(|| std::env::var_os("HOME").map(PathBuf::from)).unwrap_or_default();
        let name = self.path.as_ref().map_or("script.qvs".into(), |_| self.name());
        let rx = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await {
                _ = this.update_in(cx, |this, window, cx| this.write(p, window, cx));
            }
        })
        .detach();
    }

    /// Runs `then` right away, or after confirmation if changes would be lost.
    fn unless_dirty(&mut self, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if !self.dirty {
            return then(self, window, cx);
        }
        let rx = window.prompt(
            PromptLevel::Warning,
            &fill("Discard the changes to “{}”?", &[&self.name()]),
            Some(tr("They have not been saved.")),
            &[tr("Cancel"), tr("Discard")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if rx.await == Ok(1) {
                _ = this.update_in(cx, |this, window, cx| then(this, window, cx));
            }
        })
        .detach();
    }

    fn on_new(&mut self, _: &NewScript, window: &mut Window, cx: &mut Context<Self>) {
        self.unless_dirty(window, cx, |this, window, cx| this.replace(None, String::new(), false, window, cx));
    }

    fn on_open(&mut self, _: &OpenScript, window: &mut Window, cx: &mut Context<Self>) {
        self.unless_dirty(window, cx, |_, window, cx| {
            let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(tr("Open").into()) });
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(p))) = rx.await {
                    if let Some(p) = p.into_iter().next() {
                        _ = this.update_in(cx, |this, window, cx| this.load(p, window, cx));
                    }
                }
            })
            .detach();
        });
    }

    fn on_example(&mut self, a: &OpenExample, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let p = a.path.clone();
        self.unless_dirty(window, cx, move |this, window, cx| this.load(p, window, cx));
    }

    fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.running.is_some() {
            // Quitting now would leave temporary tables in MySQL.
            window.push_notification((NotificationType::Warning, tr("Stop the current run first.")), cx);
            return false;
        }
        if self.dirty {
            self.unless_dirty(window, cx, |_, window, _| window.remove_window());
            return false;
        }
        true
    }

    fn on_quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        if self.may_close(window, cx) {
            window.remove_window();
        }
    }

    // ------------------------------------------------------------ Run

    fn on_check(&mut self, _: &CheckScript, _: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let problems = job::check(&self.editor.read(cx).value()).unwrap_or_else(|e| vec![e.msg]);
        self.error_line = problems.iter().find_map(|m| line_of(m));
        self.log = problems.iter().map(|m| (Level::Error, message(m).into())).collect();
        self.status = if problems.is_empty() {
            self.log.push((Level::Info, tr("No problems found. Statements containing $(…) are only checked at run time.").into()));
            (Level::Info, tr("No problems found").into())
        } else {
            (Level::Error, fill("{} in the script", &[&plural(problems.len(), "problem")]).into())
        };
        self.pane = Pane::Log;
        cx.notify();
    }

    fn on_run(&mut self, _: &RunScript, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        if self.running.is_some() || text.trim().is_empty() {
            return;
        }
        let mut o = match self.settings.read(cx).options(text.to_string(), cx) {
            Ok(o) => o,
            Err(e) => {
                self.status = (Level::Error, tr("Complete the save settings").into());
                self.settings.update(cx, |s, cx| s.fail(e, cx));
                cx.notify();
                return;
            }
        };
        o.preview = PREVIEW_ROWS;
        self.settings.update(cx, |s, cx| {
            (s.error, s.locked) = (None, true);
            cx.notify();
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        self.running = Some(Running { since: Instant::now(), cancel: cancel.clone() });
        self.log.clear();
        // Tables from a previous run must not be mistaken for the new ones.
        self.show(vec![], cx);
        self.error_line = None;
        self.status = (Level::Info, tr("Running…").into());
        self.pane = Pane::Log;

        let out = shared.clone();
        // Dedicated thread with a large stack: nested scripts are evaluated recursively.
        let spawned = std::thread::Builder::new().name("loadcraft".into()).stack_size(64 << 20).spawn(move || {
            let sink = out.clone();
            let log = Arc::new(move |l: Level, s: &str| sink.lock().unwrap().lines.push((l, s.trim().to_string())));
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job::run(&o, log, cancel)));
            let r = r.unwrap_or_else(|_| Err(QErr { code: 1, msg: "Internal Loadcraft error during the run".into() }));
            out.lock().unwrap().result = Some(r);
        });
        if let Err(e) = spawned {
            shared.lock().unwrap().result = Some(Err(QErr { code: 1, msg: format!("Could not start the run: {e}") }));
        }
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            let Shared { lines, result } = std::mem::take(&mut *shared.lock().unwrap());
            let end = result.is_some();
            let ok = this.update(cx, |this, cx| {
                if !lines.is_empty() {
                    this.log.extend(lines.into_iter().map(|(l, s)| (l, message(&s).into())));
                    this.log_scroll.scroll_to_bottom();
                }
                if let Some(r) = result {
                    this.finish(r, cx);
                }
                cx.notify();
            });
            if end || ok.is_err() {
                break;
            }
        })
        .detach();
        cx.notify();
    }

    fn on_stop(&mut self, _: &StopScript, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(r) = &self.running {
            r.cancel.store(true, Relaxed);
            self.status = (Level::Info, tr("Stopping…").into());
            cx.notify();
        }
    }

    fn finish(&mut self, r: Result<Report, QErr>, cx: &mut Context<Self>) {
        let Some(run) = self.running.take() else { return };
        let stopped = run.cancel.load(Relaxed);
        let time = seconds(run.since.elapsed().as_secs_f32());
        self.settings.update(cx, |s, cx| {
            s.locked = false;
            cx.notify();
        });
        let failed = |this: &mut Self, e: QErr, what: &str| {
            let level = if stopped { Level::Warn } else { Level::Error };
            this.error_line = line_of(&e.msg);
            this.log.push((level, message(&e.msg).into()));
            this.status = (level, if stopped { tr("Run interrupted").into() } else { what.to_string().into() });
            this.pane = Pane::Log;
            this.log_scroll.scroll_to_bottom();
        };
        match r {
            Err(e) => failed(self, e, tr("The script failed, nothing was saved")),
            Ok(r) => {
                let ignored = if r.errors > 0 { format!(", {}", plural(r.errors, "ignored error")) } else { String::new() };
                let sum = fill("{}, {} in {}", &[&plural(r.tables.len(), "table"), &plural(r.rows(), "row"), &time]) + &ignored;
                self.show(r.tables, cx);
                match r.saved {
                    Err(e) => failed(self, e, tr("Script run, but saving failed")),
                    Ok(done) => {
                        let done: Vec<String> = done.iter().map(|s| message(s)).collect();
                        self.log.push((Level::Info, fill("Finished: {}", &[&sum]).into()));
                        self.log.extend(done.iter().map(|s| (Level::Info, s.clone().into())));
                        self.log_scroll.scroll_to_bottom();
                        let done = if done.is_empty() { tr("preview, nothing was saved").into() } else { done.join(if french() { " ; " } else { "; " }) };
                        self.status = (if r.errors > 0 { Level::Warn } else { Level::Info }, format!("{sum} — {done}").into());
                        self.pane = Pane::Results;
                    }
                }
            }
        }
    }

    fn show(&mut self, tables: Vec<Preview>, cx: &mut Context<Self>) {
        self.table.update(cx, |t, cx| {
            *t.delegate_mut() = Results { tables, shown: 0 };
            t.clear_selection(cx);
            t.refresh(cx);
        });
    }

    fn go_to_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(l) = self.error_line {
            self.editor.update(cx, |e, cx| e.set_cursor_position(Position::new(l.saturating_sub(1), 0), window, cx));
        }
    }

    // ------------------------------------------------------------ Display

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.running.is_some();
        let empty = self.editor.read(cx).value().trim().is_empty();
        let act = |id: &'static str, label: &'static str, a: &dyn Action| {
            let a2 = a.boxed_clone();
            Button::new(id).small().label(label).tooltip_with_action(label, a, None).on_click(move |_, w, cx| w.dispatch_action(a2.boxed_clone(), cx))
        };
        let run = if busy {
            act("stop", tr("Stop"), &StopScript).danger().icon(IconName::Square)
        } else {
            act("run", tr("Run"), &RunScript).primary().icon(IconName::Play).disabled(empty)
        };
        div()
            .h_flex()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(act("open", tr("Open…"), &OpenScript).outline().icon(IconName::FolderOpen).disabled(busy))
            .children((!self.examples.is_empty()).then(|| {
                let list = self.examples.clone();
                Button::new("examples")
                    .small()
                    .outline()
                    .label(tr("Examples"))
                    .dropdown_caret(true)
                    .disabled(busy)
                    .dropdown_menu(move |menu, _, _| {
                        list.iter().fold(menu.accessibility_label(tr("Examples")), |m, e| m.menu(e.title.clone(), Box::new(OpenExample { path: e.path.clone() })))
                    })
            }))
            .child(act("save", tr("Save"), &SaveScript).outline().disabled(!self.dirty))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.path.as_ref().map_or(tr("Unsaved script").to_string(), |p| p.display().to_string())),
            )
            .child(act("check", tr("Check"), &CheckScript).outline().disabled(busy || empty))
            .child(run)
            // Only macOS shows the menu bar
            .children((!cfg!(target_os = "macos")).then(|| {
                Button::new("about")
                    .small()
                    .ghost()
                    .icon(IconName::Info)
                    .tooltip(tr("About Loadcraft"))
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(About), cx))
            }))
    }

    fn results(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let d = self.table.read(cx).delegate();
        let Some(cur) = d.current() else {
            let t = if d.tables.is_empty() && self.log.is_empty() { tr("Run the script to see the resulting tables") } else { tr("No tables to show") };
            return div().size_full().flex().items_center().justify_center().text_color(muted).child(t).into_any_element();
        };
        let note = if cur.total > cur.rows.len() {
            fill("First {} rows of {}, {}", &[&grouped(cur.rows.len()), &grouped(cur.total), &plural(cur.columns.len(), "column")])
        } else {
            format!("{}, {}", plural(cur.total, "row"), plural(cur.columns.len(), "column"))
        };
        let shown = d.shown;
        let list: Vec<_> = d.tables.iter().map(|t| (t.name.clone(), t.total)).collect();
        h_resizable("results")
            .child(
                resizable_panel().size(px(200.)).size_range(px(120.)..px(400.)).child(
                    div().id("tables").size_full().p_2().v_flex().gap_1().overflow_y_scrollbar().children(list.into_iter().enumerate().map(|(i, (n, total))| {
                        Button::new(("table", i))
                            .ghost()
                            .small()
                            .w_full()
                            .justify_start()
                            .selected(i == shown)
                            .accessibility_label(n.clone())
                            .child(
                                div()
                                    .h_flex()
                                    .w_full()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().min_w_0().truncate().child(n))
                                    .child(div().text_xs().text_color(muted).child(grouped(total))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.table.update(cx, |t, cx| {
                                    t.delegate_mut().shown = i;
                                    t.clear_selection(cx);
                                    t.refresh(cx);
                                    if t.delegate().current().is_some_and(|c| !c.rows.is_empty()) {
                                        t.scroll_to_row(0, cx);
                                    }
                                });
                                cx.notify();
                            }))
                    })),
                ),
            )
            .child(
                resizable_panel().child(
                    div()
                        .size_full()
                        .v_flex()
                        .child(div().flex_1().min_h_0().child(DataTable::new(&self.table).small().bordered(false)))
                        .child(div().px_3().py_1().text_xs().text_color(muted).border_t_1().border_color(cx.theme().border).child(note)),
                ),
            )
            .into_any_element()
    }

    fn log_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = self.log.len().saturating_sub(LOG_SHOWN);
        let color = |l: Level| match l {
            Level::Info => cx.theme().foreground,
            Level::Warn => cx.theme().warning,
            Level::Error => cx.theme().danger,
        };
        div()
            .id("log")
            .size_full()
            .p_3()
            .overflow_y_scroll()
            .track_scroll(&self.log_scroll)
            .font_family(cx.theme().mono_font_family.clone())
            .text_sm()
            .children((hidden > 0).then(|| div().text_color(cx.theme().muted_foreground).child(plural(hidden, "hidden line"))))
            .children(self.log[hidden..].iter().map(|(l, s)| {
                let prefix = if *l == Level::Warn { tr("Warning: ") } else { "" };
                div().text_color(color(*l)).child(format!("{prefix}{s}"))
            }))
    }

    fn bottom(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.table.read(cx).delegate().tables.len();
        let log = self.pane == Pane::Log;
        div()
            .size_full()
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .pr_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        TabBar::new("panes")
                            .underline()
                            .small()
                            .px_3()
                            .selected_index(self.pane as usize)
                            .child(Tab::new().label(if n > 0 { fill("Tables ({})", &[&n]) } else { tr("Tables").into() }))
                            .child(Tab::new().label(tr("Log")))
                            .on_click(cx.listener(|this, i: &usize, _, cx| {
                                this.pane = if *i == 0 { Pane::Results } else { Pane::Log };
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .h_flex()
                            .gap_2()
                            .children(self.error_line.map(|l| {
                                Button::new("goto")
                                    .xsmall()
                                    .outline()
                                    .label(fill("Go to line {}", &[&l]))
                                    .on_click(cx.listener(|this, _, window, cx| this.go_to_error(window, cx)))
                            }))
                            .children((log && !self.log.is_empty()).then(|| {
                                Button::new("copy").xsmall().ghost().icon(IconName::Copy).label(tr("Copy")).on_click(cx.listener(|this, _, _, cx| {
                                    let all: Vec<&str> = this.log.iter().map(|l| l.1.as_ref()).collect();
                                    cx.write_to_clipboard(ClipboardItem::new_string(all.join("\n")));
                                }))
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().child(match self.pane {
                Pane::Results => self.results(cx),
                Pane::Log => self.log_view(cx).into_any_element(),
            }))
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = match &self.running {
            Some(r) => format!("{} {} s", self.status.1, r.since.elapsed().as_secs()).into(),
            None => self.status.1.clone(),
        };
        let color = match self.status.0 {
            Level::Info => cx.theme().foreground,
            Level::Warn => cx.theme().warning,
            Level::Error => cx.theme().danger,
        };
        let pos = self.editor.read(cx).cursor_position();
        div()
            .size_full()
            .v_flex()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus)
            .key_context("Loadcraft")
            .on_action(cx.listener(Self::on_new))
            .on_action(cx.listener(Self::on_open))
            .on_action(cx.listener(Self::on_example))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_save_as))
            .on_action(cx.listener(Self::on_check))
            .on_action(cx.listener(Self::on_run))
            .on_action(cx.listener(Self::on_stop))
            .on_action(cx.listener(|_, _: &About, window, cx| crate::about::open(window, cx)))
            .on_action(cx.listener(Self::on_quit))
            .on_drop(cx.listener(|this, files: &ExternalPaths, window, cx| {
                if let (Some(p), None) = (files.paths().first().cloned(), &this.running) {
                    this.unless_dirty(window, cx, |this, window, cx| this.load(p, window, cx));
                }
            }))
            .child(self.toolbar(cx))
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("main")
                        .child(
                            resizable_panel().child(
                                v_resizable("work")
                                    .child(resizable_panel().size_range(px(120.)..Pixels::MAX).child(Editor::new(&self.editor).appearance(false).h(relative(1.)).aria_label(tr("Script"))))
                                    .child(resizable_panel().size(px(300.)).size_range(px(120.)..px(900.)).child(self.bottom(cx))),
                            ),
                        )
                        .child(
                            resizable_panel()
                                .size(px(320.))
                                .size_range(px(260.)..px(520.))
                                .fixed()
                                .child(div().id("settings").size_full().overflow_y_scrollbar().child(self.settings.clone())),
                        ),
                ),
            )
            .child(StatusBar::new().left(div().text_color(color).truncate().child(status)).right(fill("Line {}, column {}", &[&(pos.line + 1), &(pos.character + 1)])))
    }
}

#[cfg(test)]
mod tests {
    use super::line_of;

    #[test]
    fn error_lines() {
        assert_eq!(line_of("Line 12: Error"), Some(12));
        assert_eq!(line_of("File not found"), None);
    }
}
