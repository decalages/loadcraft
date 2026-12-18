//! “About Loadcraft” window: version, developer and links.
use crate::i18n::{fill, tr};
use gpui_kit::component::link::Link;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _};
use gpui_kit::*;
use std::sync::{Arc, LazyLock};

const DEVELOPER: &str = "Stéphane Broquet";
const WEBSITE: &str = "https://broquet.ch";

static ICON: LazyLock<Arc<Image>> = LazyLock::new(|| Arc::new(Image::from_bytes(ImageFormat::Png, include_bytes!("../icon/loadcraft.png").to_vec())));

pub fn open(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    window.open_dialog(cx, |dialog, _, cx| {
        let muted = cx.theme().muted_foreground;
        dialog.w(px(400.)).child(
            div()
                .v_flex()
                .items_center()
                .text_center()
                .gap_2()
                .p_2()
                .child(img(ICON.clone()).size(px(96.)))
                .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("Loadcraft"))
                .child(div().text_sm().text_color(muted).child(fill("Version {}", &[&env!("CARGO_PKG_VERSION")])))
                .child(div().text_sm().child(tr("Runs Qlik load scripts and saves their tables to SQL or CSV")))
                .child(
                    div()
                        .v_flex()
                        .items_center()
                        .py_2()
                        .child(fill("Developed by {}", &[&DEVELOPER]))
                        .child(Link::new("website").href(WEBSITE).child(WEBSITE.trim_start_matches("https://"))),
                )
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .text_sm()
                        .child(Link::new("source").href(env!("CARGO_PKG_REPOSITORY")).child(tr("Source code")))
                        .child(div().text_color(muted).child("·"))
                        .child(div().text_color(muted).child(tr("MIT License"))),
                )
                .child(div().text_xs().text_color(muted).child(tr("Not affiliated with or endorsed by QlikTech International AB."))),
        )
    });
}
