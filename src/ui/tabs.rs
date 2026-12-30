//! Dedicated tabs keep library entries at hand while the list selection
//! and filters change. A pinned tab persists independently of ranking pins.
use super::*;
use stash::store::links::Target;

#[derive(Clone, Copy)]
struct Tab {
    entry: i64,
    pinned: bool,
}

#[derive(Default)]
pub(crate) struct Tabs {
    items: Vec<Tab>,
    reveal: Option<i64>,
}

fn entry(t: Target) -> Option<i64> {
    match t {
        Target::Note(id) | Target::Snippet(id) | Target::Task(id, _) => Some(id),
        _ => None,
    }
}

// A standalone task owns its tab. A checkbox in a larger note always
// resolves to the parent so moving it cannot silently change an open tab.
fn tab_target(links: &stash::store::links::Links, tasks: &TaskView, id: i64) -> Option<Target> {
    [Target::Note(id), Target::Snippet(id)]
        .into_iter()
        .find(|t| links.get(*t).is_some())
        .or_else(|| {
            tasks
                .first_for_entry(id)
                .map(|t| Target::Task(id, t.marker))
                .filter(|t| links.get(*t).is_some())
        })
}

impl App {
    fn tab_target(&self, id: i64) -> Option<Target> {
        tab_target(&self.links, &self.tasks, id)
    }
    pub(crate) fn sync_tabs(&mut self) {
        self.tabs
            .items
            .retain(|tab| tab_target(&self.links, &self.tasks, tab.entry).is_some());
        let pinned = self.db.lock().unwrap().pinned_tabs();
        match pinned {
            Ok(rows) => {
                for id in rows {
                    if self.tab_target(id).is_some()
                        && !self.tabs.items.iter().any(|t| t.entry == id)
                    {
                        self.tabs.items.push(Tab {
                            entry: id,
                            pinned: true,
                        });
                    }
                }
            }
            Err(err) => self.error(err),
        }
        self.tabs.items.sort_by_key(|t| !t.pinned);
    }
    pub(crate) fn open_tab(&mut self, id: i64) {
        if self.editing() || self.moving() || self.edit_tags {
            return;
        }
        let Some(t) = self.tab_target(id) else {
            return;
        };
        if !self.tabs.items.iter().any(|tab| tab.entry == id) {
            self.tabs.items.push(Tab {
                entry: id,
                pinned: false,
            });
        }
        self.tabs.reveal = Some(id);
        if self.current_target() != Some(t) {
            self.open_target(t);
        } else {
            self.visit(t);
        }
    }
    fn active_tab(&self) -> Option<usize> {
        let id = self
            .edit
            .as_ref()
            .map(|e| e.original.id)
            .or_else(|| self.current_target().and_then(entry))?;
        self.tabs.items.iter().position(|tab| tab.entry == id)
    }
    fn pin_tab(&mut self, i: usize) -> bool {
        let tab = self.tabs.items[i];
        let result = self.db.lock().unwrap().pin_tab(tab.entry, !tab.pinned);
        if let Err(e) = result {
            self.error(e);
            return false;
        }
        self.tabs.items[i].pinned = !tab.pinned;
        self.tabs.items.sort_by_key(|t| !t.pinned);
        self.tabs.reveal = Some(tab.entry);
        true
    }
    fn close_tab(&mut self, i: usize) {
        let tab = self.tabs.items[i];
        let active = self.active_tab() == Some(i);
        if tab.pinned && !self.pin_tab(i) {
            return;
        }
        self.tabs.items.retain(|t| t.entry != tab.entry);
        if active {
            if let Some(next) = self.tabs.items.get(i).or_else(|| self.tabs.items.last()) {
                self.open_tab(next.entry);
            }
        }
    }
    pub(crate) fn tab_keys(&mut self, ctx: &Context) -> bool {
        if self.edit_tags || self.page == Page::Compose || self.moving() {
            return false;
        }
        let n = self.tabs.items.len();
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, key));
        if let Some(id) = self.current_target().and_then(entry) {
            if pressed(Key::T) {
                self.open_tab(id);
                return true;
            }
        }
        if n > 0 {
            let back =
                ctx.input_mut(|i| i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab));
            if back || pressed(Key::Tab) {
                let i = self
                    .active_tab()
                    .map(|idx| {
                        if back {
                            (idx + n - 1) % n
                        } else {
                            (idx + 1) % n
                        }
                    })
                    .unwrap_or(0);
                self.open_tab(self.tabs.items[i].entry);
                return true;
            }
            if let Some(i) = self.active_tab() {
                if pressed(Key::W) {
                    self.close_tab(i);
                    return true;
                }
            }
        }
        false
    }
}

pub(super) fn bar(app: &mut App, ctx: &Context) {
    if app.tabs.items.is_empty() || (app.page == Page::Compose && !app.editing()) || app.moving() {
        return;
    }
    let c = palette(ctx);
    let mut next = None;
    let mut closed = None;
    let mut pin = None;
    let active = app.active_tab();
    let reveal = app.tabs.reveal.take();
    TopBottomPanel::top("note-tabs")
        .show_separator_line(false)
        .frame(
            Frame::new()
                .fill(c.panel)
                .inner_margin(Margin::symmetric(10, 4)),
        )
        .show(ctx, |ui| {
            ui.add_enabled_ui(!app.edit_tags, |ui| {
                ScrollArea::horizontal()
                    .id_salt("tabs")
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.;
                            for (i, tab) in app.tabs.items.iter().enumerate() {
                                let Some(item) =
                                    app.tab_target(tab.entry).and_then(|t| app.links.get(t))
                                else {
                                    continue;
                                };
                                let selected = active == Some(i);
                                let width = (item.label.chars().count() as f32 * 8. + 60.)
                                    .clamp(115., 214.);
                                let (area, _) =
                                    ui.allocate_exact_size(vec2(width, 30.), Sense::hover());
                                let mut title = area;
                                title.max.x -= 25.;
                                let resp = ui
                                    .interact(title, Id::new(("tab", tab.entry)), Sense::click())
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if reveal == Some(tab.entry) {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    next = Some(tab.entry);
                                }
                                if resp.middle_clicked() {
                                    closed = Some(i);
                                }
                                resp.context_menu(|ui| {
                                    if ui
                                        .button(if tab.pinned {
                                            "Открепить вкладку"
                                        } else {
                                            "Закрепить вкладку"
                                        })
                                        .clicked()
                                    {
                                        pin = Some(i);
                                        ui.close_menu();
                                    }
                                    if ui.button("Закрыть вкладку").clicked() {
                                        closed = Some(i);
                                        ui.close_menu();
                                    }
                                });
                                let tint = if selected { c.accent } else { c.muted };
                                ui.painter().rect_filled(
                                    area,
                                    7,
                                    if selected {
                                        c.tint
                                    } else if resp.hovered() {
                                        c.hover
                                    } else {
                                        c.pale
                                    },
                                );
                                let glyph = if tab.pinned {
                                    icon::PUSH_PIN
                                } else {
                                    links::kind(item.target).0
                                };
                                ui.painter().text(
                                    area.left_center() + vec2(15., 0.),
                                    Align2::CENTER_CENTER,
                                    glyph,
                                    FontId::proportional(14.),
                                    tint,
                                );
                                title.min.x += 29.;
                                list::line(
                                    ui.painter(),
                                    title,
                                    &item.label,
                                    FontId::proportional(13.),
                                    if selected { c.accent } else { c.ink },
                                );
                                resp.on_hover_text(&item.label);
                                let button = Rect::from_center_size(
                                    area.right_center() - vec2(12., 0.),
                                    Vec2::splat(21.),
                                );
                                let close = ui
                                    .interact(
                                        button,
                                        Id::new(("close-tab", tab.entry)),
                                        Sense::click(),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Закрыть вкладку · Ctrl+W");
                                ui.painter().text(
                                    button.center(),
                                    Align2::CENTER_CENTER,
                                    icon::X,
                                    FontId::proportional(13.),
                                    if close.hovered() { c.red } else { tint },
                                );
                                if close.clicked() {
                                    closed = Some(i);
                                }
                            }
                        });
                    });
            });
        });
    if let Some(i) = closed {
        app.close_tab(i);
    } else if let Some(i) = pin {
        app.pin_tab(i);
    } else if let Some(id) = next {
        app.open_tab(id);
    }
}
