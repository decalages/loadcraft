//! Preview grid of a loaded table.
use crate::i18n::tr;
use gpui_kit::component::table::{Column, TableDelegate, TableState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _};
use gpui_kit::*;
use loadcraft::job::Preview;

#[derive(Default)]
pub struct Results {
    pub tables: Vec<Preview>,
    pub shown: usize,
}

impl Results {
    pub fn current(&self) -> Option<&Preview> {
        self.tables.get(self.shown)
    }
}

impl TableDelegate for Results {
    fn columns_count(&self, _: &App) -> usize {
        self.current().map_or(0, |t| t.columns.len())
    }
    fn rows_count(&self, _: &App) -> usize {
        self.current().map_or(0, |t| t.rows.len())
    }
    fn column(&self, i: usize, _: &App) -> Column {
        let t = self.current().unwrap();
        let c = &t.columns[i];
        // Width based on the header and the first values
        let chars = t.rows.iter().take(50).filter_map(|r| r[i].as_ref()).map(|s| s.chars().count()).max().unwrap_or(0);
        let head = c.name.chars().count() + tr(c.ty).chars().count() + 2;
        let w = (chars.max(head) as f32 * 8.0 + 24.0).clamp(72.0, 320.0);
        let col = Column::new(format!("c{i}"), c.name.clone()).width(w);
        if c.numeric { col.text_right() } else { col }
    }
    fn render_th(&mut self, i: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        let Some(c) = self.current().and_then(|t| t.columns.get(i)) else { return div() };
        let d = div().h_flex().gap_2().min_w_0();
        let d = if c.numeric { d.justify_end() } else { d };
        d.child(div().truncate().child(c.name.clone())).child(div().text_xs().text_color(cx.theme().muted_foreground).child(tr(c.ty)))
    }
    fn render_td(&mut self, r: usize, c: usize, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        match self.current().and_then(|t| t.rows.get(r)).and_then(|r| r.get(c)) {
            Some(Some(s)) => div().truncate().child(s.chars().take(300).collect::<String>().replace(['\n', '\r', '\t'], " ")),
            _ => div().text_color(cx.theme().muted_foreground).child("NULL"),
        }
    }
    fn cell_label(&self, r: usize, c: usize, _: &App) -> Option<SharedString> {
        Some(self.current()?.rows.get(r)?.get(c)?.clone().unwrap_or("NULL".into()).into())
    }
    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<TableState<Self>>) -> impl IntoElement {
        div().size_full().flex().items_center().justify_center().text_color(cx.theme().muted_foreground).child(tr("No rows in this table"))
    }
}
