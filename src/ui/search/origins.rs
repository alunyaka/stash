//! An explicit, short-lived picker. Closing it releases both the suggestion
//! list and the background reader, including on library changes.
use super::*;
use global_search::SourceChoices;

pub(super) struct Picker {
    cancel: Arc<AtomicBool>,
    load: Load,
    tab: Option<Tab>,
    filter: String,
    focus: bool,
    matches: Vec<usize>,
    selected: usize,
    error: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Sites,
    Apps,
}

enum Load {
    Reading(Receiver<anyhow::Result<SourceChoices>>),
    Ready(SourceChoices),
    Failed(String),
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Picker {
    pub fn new(root: PathBuf, ctx: Context) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (sender, receiver) = mpsc::channel();
        let load = match std::thread::Builder::new()
            .name("stash-source-picker".into())
            .spawn(move || {
                let sources = global_search::source_choices(&root, &stop);
                if sender.send(sources).is_ok() {
                    ctx.request_repaint();
                }
            }) {
            Ok(_) => Load::Reading(receiver),
            Err(err) => Load::Failed(err.to_string()),
        };
        Self::with_load(cancel, load)
    }

    fn with_load(cancel: Arc<AtomicBool>, load: Load) -> Self {
        Self {
            cancel,
            load,
            tab: None,
            filter: String::new(),
            focus: true,
            matches: Vec::new(),
            selected: 0,
            error: None,
        }
    }

    fn select_tab(&mut self, tab: Tab) {
        if self.tab != Some(tab) {
            self.tab = Some(tab);
            self.filter.clear();
            self.focus = true;
        }
    }

    fn poll(&mut self) {
        if let Load::Reading(receiver) = &self.load {
            self.load = match receiver.try_recv() {
                Ok(Ok(choices)) => {
                    // The tabs are interactive while the worker is reading.
                    // Choose a default only if the user hasn't picked one.
                    self.tab.get_or_insert(
                        if choices.sites.is_empty() && !choices.apps.is_empty() {
                            Tab::Apps
                        } else {
                            Tab::Sites
                        },
                    );
                    Load::Ready(choices)
                }
                Ok(Err(err)) => Load::Failed(err.to_string()),
                Err(TryRecvError::Disconnected) => Load::Failed("Загрузка прервана".into()),
                Err(TryRecvError::Empty) => return,
            };
        }
    }

    pub fn show(&mut self, ui: &mut Ui, current: &str) -> Option<String> {
        let next = self.select(ui, current)?;
        if next.chars().count() > QUERY_LIMIT {
            self.error = Some("Сократите запрос перед добавлением фильтра.".into());
            return None;
        }
        Some(next)
    }

    fn select(&mut self, ui: &mut Ui, current: &str) -> Option<String> {
        self.poll();
        let c = palette(ui.ctx());
        let mut next = None;
        ui.horizontal_wrapped(|ui| {
            if tab_button(ui, "Сайты", self.tab != Some(Tab::Apps)).clicked() {
                self.select_tab(Tab::Sites);
            }
            if tab_button(ui, "Приложения", self.tab == Some(Tab::Apps)).clicked() {
                self.select_tab(Tab::Apps);
            }
            if compact_button(ui, "С любым источником")
                .on_hover_text("has:source")
                .clicked()
            {
                next = Some(global_search::with_source_filter(current, "has", "source"));
            }
        });
        if let Some(message) = &self.error {
            ui.colored_label(c.red, message);
        }
        let choices = match &self.load {
            Load::Reading(_) => {
                ui.spinner();
                return next;
            }
            Load::Failed(err) => {
                ui.colored_label(c.red, format!("Не удалось получить источники. {err}"));
                return next;
            }
            Load::Ready(choices) => choices,
        };
        let apps = self.tab == Some(Tab::Apps);
        let (key, glyph, hint, items) = if apps {
            ("app", icon::APP_WINDOW, "Найти приложение", &choices.apps)
        } else {
            ("site", icon::GLOBE, "Найти сайт", &choices.sites)
        };
        if items.is_empty() {
            ui.label(
                small(if apps {
                    "В библиотеке пока нет записей с названием приложения."
                } else {
                    "В библиотеке пока нет записей с адресом страницы."
                })
                .color(c.muted),
            );
            ui.label(
                small("Выберите, что запоминать, в разделе «Настройки → Источники».")
                    .color(c.muted),
            );
            return next;
        }
        let id = Id::new("source-choice-text");
        let keys = Keys::read(ui, id);
        let field = Frame::new()
            .fill(c.pale)
            .corner_radius(8)
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::MAGNIFYING_GLASS).color(c.muted));
                    ui.add(
                        TextEdit::singleline(&mut self.filter)
                            .id(id)
                            .frame(false)
                            .margin(Margin::ZERO)
                            .desired_width(ui.available_width())
                            .char_limit(256)
                            .hint_text(hint),
                    )
                })
                .inner
            })
            .inner;
        let reset = std::mem::take(&mut self.focus);
        if reset {
            field.request_focus();
        }
        if reset || field.changed() {
            self.matches = ranked(items, &self.filter);
            self.selected = 0;
        }
        if self.matches.is_empty() {
            ui.label(small("Нет совпадений").color(c.muted));
            return next;
        }
        if keys.up {
            self.selected = self.selected.saturating_sub(1);
        } else if keys.down {
            self.selected = (self.selected + 1).min(self.matches.len() - 1);
        }
        if keys.enter {
            return Some(global_search::with_source_filter(
                current,
                key,
                &items[self.matches[self.selected]],
            ));
        }
        let height = 28.;
        let mut scroll = ScrollArea::vertical()
            .id_salt(("source-list", key))
            .auto_shrink([false, false]);
        if reset || field.changed() {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, height, self.matches.len(), |ui, range| {
            if keys.up || keys.down {
                let step = height + ui.spacing().item_spacing.y;
                let top = ui.next_widget_position()
                    + vec2(0., step * (self.selected as f32 - range.start as f32));
                ui.scroll_to_rect(Rect::from_min_size(top, vec2(1., height)), None);
            }
            for index in range {
                let name = &items[self.matches[index]];
                let label = format!("{glyph}   {name}");
                let active = index == self.selected && field.has_focus();
                if collections::choice_row(ui, &label, active) {
                    next = Some(global_search::with_source_filter(current, key, name));
                }
            }
        });
        next
    }
}

// Rebuild only on edits. Keep alphabetical order within each group.
fn ranked(items: &[String], filter: &str) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return (0..items.len()).collect();
    }
    let mut exact = Vec::new();
    let mut prefix = Vec::new();
    let mut other = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let value = item.to_lowercase();
        if value == filter {
            exact.push(index);
        } else if value.starts_with(&filter) {
            prefix.push(index);
        } else if value.contains(&filter) {
            other.push(index);
        }
    }
    exact.extend(prefix);
    exact.extend(other);
    exact
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loading_suggestions_respects_the_tab_chosen_while_waiting() {
        for (picked, has_site, expected) in [
            (Some(Tab::Apps), true, Tab::Apps),
            (Some(Tab::Sites), false, Tab::Sites),
            (None, false, Tab::Apps),
            (None, true, Tab::Sites),
        ] {
            let (send, receive) = mpsc::channel();
            let mut picker = Picker::with_load(Arc::default(), Load::Reading(receive));
            picker.poll();
            if let Some(tab) = picked {
                picker.select_tab(tab);
            }
            let mut choices = SourceChoices::default();
            choices.apps.push("Google Chrome".into());
            if has_site {
                choices.sites.push("docs.example.org".into());
            }
            send.send(Ok(choices)).unwrap();
            picker.poll();
            assert!(matches!(picker.load, Load::Ready(_)));
            assert_eq!(picker.tab, Some(expected));
        }
    }
}
