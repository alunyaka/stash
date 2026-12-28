use super::*;
use stash::typography::{Choice, Smoothing, CODE, INTERFACE, NOTE};
use std::thread::JoinHandle;

#[derive(Default)]
pub struct Picker {
    job: Option<JoinHandle<Vec<font_catalog::Face>>>,
    installed: Option<Vec<font_catalog::Face>>,
    query: String,
}

impl Picker {
    fn poll(&mut self, ctx: &Context) {
        if self.installed.is_some() {
            return;
        }
        if self.job.as_ref().is_some_and(JoinHandle::is_finished) {
            self.installed = Some(self.job.take().unwrap().join().unwrap_or_default());
        } else if self.job.is_none() {
            let wake = ctx.clone();
            self.job = Some(std::thread::spawn(move || {
                let result = font_catalog::scan();
                wake.request_repaint();
                result
            }));
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(70));
        }
    }

    fn combo(&mut self, ui: &mut Ui, role: usize, current: &mut String, width: f32) {
        let id = ("font-family", role);
        let opened = ComboBox::is_open(ui.ctx(), ui.make_persistent_id(Id::new(id)));
        ComboBox::from_id_salt(id)
            .width(width)
            .height(245.)
            .truncate()
            .selected_text(current.as_str())
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                if !opened {
                    self.query.clear();
                }
                ui.set_width(width - 16.);
                let field = ui.add(
                    TextEdit::singleline(&mut self.query)
                        .desired_width(f32::INFINITY)
                        .hint_text("Поиск шрифта"),
                );
                if !opened {
                    field.request_focus();
                    field.scroll_to_me(Some(Align::TOP));
                }
                let query = self.query.trim().to_lowercase();
                let mut any = false;
                let mut option = |ui: &mut Ui, name: &str| {
                    if !query.is_empty() && !name.to_lowercase().contains(&query) {
                        return;
                    }
                    any = true;
                    if ui.selectable_label(*current == name, name).clicked() {
                        *current = name.to_owned();
                        ui.memory_mut(|m| m.close_popup());
                    }
                };
                for name in fonts::BUILT_INS {
                    option(ui, name);
                }
                if let Some(available) = &self.installed {
                    for mono in [role == 2, role != 2] {
                        let mut group = false;
                        for face in available.iter().filter(|f| {
                            f.mono == mono
                                && (role != 0 || f.ui_safe)
                                && !fonts::BUILT_INS.contains(&f.family.as_str())
                        }) {
                            if !group && query.is_empty() {
                                ui.separator();
                                ui.label(small(if mono {
                                    "Моноширинные"
                                } else {
                                    "Системные"
                                }));
                                group = true;
                            }
                            option(ui, &face.family);
                        }
                    }
                    if !any {
                        ui.label(small("Нет совпадений"));
                    }
                } else {
                    ui.spinner();
                }
            });
    }
}

fn row(ui: &mut Ui, picker: &mut Picker, role: usize, choice: &mut Choice, c: Palette) {
    let (name, range, example) = match role {
        0 => (
            "Интерфейс",
            INTERFACE,
            "Заметки     Важные     Без тегов     Задачи",
        ),
        1 => ("Заметки", NOTE, "В четверг встречаемся у главного входа."),
        _ => ("Код", CODE, "let сумма = orders.map(x => x.total);"),
    };
    ui.horizontal(|ui| {
        let (_, label) = ui.allocate_space(vec2(124., 30.));
        list::line(ui.painter(), label, name, bold_font(15.), c.ink);
        ui.spacing_mut().button_padding.x = 6.;
        let width = ui.available_width() - 148.;
        picker.combo(ui, role, &mut choice.family, width);
        if ui
            .add_enabled(
                choice.size > *range.start(),
                Button::new(icon::MINUS).min_size(vec2(26., 26.)),
            )
            .clicked()
        {
            choice.size -= 1;
        }
        ui.add_sized(
            [60., 26.],
            DragValue::new(&mut choice.size)
                .range(range.clone())
                .speed(0.2)
                .suffix(" пт"),
        );
        if ui
            .add_enabled(
                choice.size < *range.end(),
                Button::new(icon::PLUS).min_size(vec2(26., 26.)),
            )
            .clicked()
        {
            choice.size += 1;
        }
    });
    let font = match role {
        0 => FontId::proportional(15.),
        1 => fonts::note(ui.ctx(), 16., false),
        _ => fonts::code(ui.ctx(), 14.),
    };
    Frame::new()
        .inner_margin(Margin::symmetric(11, 4))
        .corner_radius(8)
        .fill(c.pale)
        .show(ui, |ui| {
            let (_, area) = ui.allocate_space(vec2(ui.available_width(), 36.));
            list::line(ui.painter(), area, example, font, c.ink);
        });
}

pub(super) fn show(ui: &mut Ui, s: &mut Settings, c: Palette) {
    s.faces.poll(ui.ctx());
    let before = s.fonts.clone();
    let reserved = if s.error.is_some() { 274. } else { 225. };
    ScrollArea::vertical()
        .id_salt("font-pane")
        .max_height((ui.ctx().screen_rect().height() - reserved).max(112.))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.);
            for (role, choice) in [&mut s.fonts.interface, &mut s.fonts.note, &mut s.fonts.code]
                .into_iter()
                .enumerate()
            {
                ui.push_id(role, |ui| row(ui, &mut s.faces, role, choice, c));
            }
            ui.separator();
            ui.label(bold("Сглаживание", 15.));
            ui.horizontal_wrapped(|ui| {
                // Move an entire option to the next line in compact windows.
                ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                for (mode, label) in [
                    #[cfg(windows)]
                    (Smoothing::ClearType, "ClearType"),
                    (Smoothing::Standard, "Стандартное"),
                    (Smoothing::Soft, "Мягкое"),
                    (Smoothing::Dense, "Плотное"),
                ] {
                    if tab_button(ui, label, s.fonts.smoothing == mode).clicked() {
                        s.fonts.smoothing = mode;
                    }
                }
            });
            #[cfg(windows)]
            {
                let hint = match s.fonts.smoothing {
                    Smoothing::ClearType if fonts::cleartype_active(ui.ctx()) => {
                        "ClearType использует настройки Windows."
                    }
                    Smoothing::ClearType => {
                        "ClearType недоступен. Сейчас действует мягкое сглаживание."
                    }
                    Smoothing::Standard => "Обычное сглаживание Stash в оттенках серого.",
                    Smoothing::Soft => "Края букв выглядят мягче.",
                    Smoothing::Dense => "Тонкие штрихи букв становятся заметнее.",
                };
                ui.label(small(hint));
            }
        });
    if s.fonts != before {
        if let Err(e) = fonts::apply(ui.ctx(), &s.fonts) {
            s.fonts = before;
            s.error = Some(e.to_string());
        } else {
            s.error = None;
        }
    }
}
