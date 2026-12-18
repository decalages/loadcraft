#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Graphical interface for loadcraft, built with GPUI Kit.
mod about;
mod app;
mod engine_fr;
mod examples;
mod i18n;
mod results;
mod settings;
mod syntax;

use app::*;
use gpui_kit::*;
use i18n::tr;

/// Shortcut using the system's main modifier key: Cmd on macOS, Ctrl elsewhere.
macro_rules! keys {
    ($k:literal) => {
        if cfg!(target_os = "macos") { concat!("cmd-", $k) } else { concat!("ctrl-", $k) }
    };
}

/// Icon of the window on X11; macOS and Windows take it from the application.
#[cfg(target_os = "linux")]
fn window_icon() -> Option<std::sync::Arc<image::RgbaImage>> {
    let icon = image::load_from_memory(include_bytes!("../icon/loadcraft.png")).ok()?;
    Some(std::sync::Arc::new(icon.thumbnail(128, 128).into_rgba8()))
}

fn main() {
    i18n::init();
    let open = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    application().with_assets(assets::Assets).run(move |cx| {
        init(cx);
        component::set_locale(if i18n::french() { "fr" } else { "en" });
        cx.bind_keys([
            KeyBinding::new(keys!("n"), NewScript, None),
            KeyBinding::new(keys!("o"), OpenScript, None),
            KeyBinding::new(keys!("s"), SaveScript, None),
            KeyBinding::new(keys!("shift-s"), SaveScriptAs, None),
            KeyBinding::new(keys!("r"), RunScript, None),
            KeyBinding::new(keys!("."), StopScript, None),
            KeyBinding::new(keys!("shift-k"), CheckScript, None),
            KeyBinding::new(keys!("q"), Quit, None),
        ]);
        use component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
        cx.set_menus(vec![
            Menu::new("Loadcraft").items([
                MenuItem::action(tr("About Loadcraft"), About),
                MenuItem::separator(),
                MenuItem::action(tr("Quit Loadcraft"), Quit),
            ]),
            Menu::new(tr("File")).items([
                MenuItem::action(tr("New Script"), NewScript),
                MenuItem::action(tr("Open…"), OpenScript),
                MenuItem::separator(),
                MenuItem::action(tr("Save"), SaveScript),
                MenuItem::action(tr("Save As…"), SaveScriptAs),
            ]),
            Menu::new(tr("Edit")).items([
                MenuItem::os_action(tr("Undo"), Undo, OsAction::Undo),
                MenuItem::os_action(tr("Redo"), Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action(tr("Cut"), Cut, OsAction::Cut),
                MenuItem::os_action(tr("Copy"), Copy, OsAction::Copy),
                MenuItem::os_action(tr("Paste"), Paste, OsAction::Paste),
                MenuItem::os_action(tr("Select All"), SelectAll, OsAction::SelectAll),
            ]),
            Menu::new(tr("Examples")).items(examples::find().into_iter().map(|e| MenuItem::action(e.title, OpenExample { path: e.path }))),
            Menu::new(tr("Script")).items([
                MenuItem::action(tr("Check"), CheckScript),
                MenuItem::action(tr("Run"), RunScript),
                MenuItem::action(tr("Stop"), StopScript),
            ]),
        ]);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1240.), px(820.)), cx)),
            window_min_size: Some(size(px(820.), px(520.))),
            // Same name as the .desktop file, which gives the icon on Wayland
            #[cfg(target_os = "linux")]
            app_id: Some("loadcraft".into()),
            #[cfg(target_os = "linux")]
            icon: window_icon(),
            ..Default::default()
        };
        open_window(options, cx, move |window, cx| cx.new(|cx| Main::new(open, window, cx))).detach_and_log_err(cx);
        cx.activate(true);
    });
}
