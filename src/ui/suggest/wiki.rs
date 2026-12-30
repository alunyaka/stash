//! Complete bracketed links at the caret without copying the library into a
//! second list. Only keep indices into one snapshot until the next keystroke.
use super::*;
use stash::store::links::Links;

pub(super) struct Fragment<'a> {
    pub span: Range<usize>,
    query: &'a str,
    alias: &'a str,
}

pub(super) fn active(text: &str, cursor: usize, source: Source) -> Option<Fragment<'_>> {
    if matches!(source, Source::Manual | Source::TaskTags) || !text.contains("[[") {
        return None;
    }
    let byte = text.byte_index_from_char_index(cursor);
    let (left, right) = text.split_at(byte);
    let last = left.rfind(['[', ']', '|', '\n', '\r'])?;
    let start = last.checked_sub(1)?;
    if !left[..=last].ends_with("[[") {
        return None;
    }
    let before = &text[..start];
    if before.ends_with(['!', '\\', '[']) {
        return None;
    }
    if matches!(source, Source::Code | Source::InlineSnippet) {
        // Array selection in Python, R, etc. must not capture Enter or Tab.
        if before.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | ')' | ']')) {
            return None;
        }
    } else if stash::tags::protected_at(text, start) {
        return None;
    }

    // An edit inside an existing link replaces its title and closing brackets.
    // Never eat the rest of the line, a following link or a display alias.
    let mut alias = "";
    let mut suffix = "";
    if let Some(end) = right.find(['[', ']', '\n', '\r']) {
        if right[end..].starts_with("]]") {
            suffix = &right[..end + 2];
            if let Some(pipe) = right[..end].find('|') {
                alias = &right[pipe..end];
            }
        }
    }
    Some(Fragment {
        span: cursor - left[start..].chars().count()..cursor + suffix.chars().count(),
        query: left[last + 1..].trim(),
        alias,
    })
}

pub(super) struct Matches {
    catalog: Arc<Links>,
    indices: Vec<usize>,
    alias: String,
    headings: Vec<String>,
}

impl Matches {
    pub fn new(ctx: &Context, part: &Fragment<'_>) -> Option<Self> {
        let catalog = links::catalog(ctx);
        let items = catalog.items();
        let mut headings = Vec::new();
        if let Some((prefix, section)) = part.query.rsplit_once('#') {
            if let Some(item) = catalog.resolve(prefix) {
                let needle = section.trim().to_lowercase();
                let mut unique = std::collections::HashSet::new();
                headings = catalog
                    .headings(item.target)
                    .iter()
                    .filter(|h| {
                        let name = h.trim().to_lowercase();
                        name.contains(&needle) && unique.insert(name)
                    })
                    .cloned()
                    .collect();
                if !headings.is_empty() {
                    let index = items.iter().position(|i| i.target == item.target)?;
                    return Some(Self {
                        indices: vec![index; headings.len()],
                        headings,
                        catalog,
                        alias: part.alias.to_owned(),
                    });
                }
            }
        }
        let indices: Vec<_> = if part.query.is_empty() {
            // Show one example of each available type immediately, even
            // when the first few hundred records are all notes.
            let mut first = Vec::new();
            for (i, item) in items.iter().enumerate() {
                if !first.iter().any(|&j: &usize| {
                    std::mem::discriminant(&items[j].target) == std::mem::discriminant(&item.target)
                }) {
                    first.push(i);
                    if first.len() == 4 {
                        break;
                    }
                }
            }
            first
                .iter()
                .copied()
                .chain((0..items.len()).filter(|i| !first.contains(i)))
                .collect()
        } else {
            // Prefer a title prefix over a hit in the middle or the parent.
            // Retain catalog order among equally good matches.
            let query = part.query.to_lowercase();
            let mut matches = Vec::new();
            for (i, item) in items.iter().enumerate() {
                let label = item.label.to_lowercase();
                let rank = if label == query {
                    0
                } else if label.starts_with(&query) {
                    1
                } else if label.contains(&query) {
                    2
                } else if item.context.to_lowercase().contains(&query) {
                    3
                } else {
                    continue;
                };
                matches.push((rank, i));
            }
            matches.sort_unstable();
            matches.into_iter().map(|(_, i)| i).collect()
        };
        if indices.is_empty() {
            return None;
        }
        Some(Self {
            catalog,
            indices,
            alias: part.alias.to_owned(),
            headings,
        })
    }

    pub fn len(&self) -> usize {
        self.indices.len()
    }

    pub fn replacement(&self, index: usize) -> String {
        let item = &self.catalog.items()[self.indices[index]];
        let suffix = self
            .headings
            .get(index)
            .map(|s| format!("#{}", s.trim()))
            .unwrap_or_default();
        format!("[[{}{}{}]]", item.label, suffix, self.alias)
    }

    pub fn draw(&self, ui: &Ui, row: Rect, index: usize, selected: bool, colors: Palette) {
        let item = &self.catalog.items()[self.indices[index]];
        let (icon, kind) = links::kind(item.target);
        let p = ui.painter();
        let title = if selected { colors.accent } else { colors.ink };
        p.text(
            row.left_center() + vec2(17., 0.),
            Align2::CENTER_CENTER,
            icon,
            FontId::proportional(19.),
            if selected {
                colors.accent
            } else {
                colors.muted
            },
        );
        let mut line = row;
        line.min.x += 34.;
        line.max.x -= 8.;
        line.max.y = row.center().y + 3.;
        list::line(
            p,
            line,
            self.headings.get(index).unwrap_or(&item.title),
            FontId::proportional(14.5),
            title,
        );
        // Keep the disambiguator visible even for two identically named
        // attachments in the same note.
        let mut detail = item
            .label
            .strip_prefix(&item.title)
            .and_then(|s| s.strip_prefix(" · "))
            .unwrap_or(kind)
            .to_owned();
        if !self.headings.is_empty() {
            detail = format!("Заголовок · {}", item.label);
        } else if !item.context.is_empty() {
            detail.push_str(" · ");
            detail.push_str(&item.context);
        }
        line.min.y = row.center().y - 2.;
        line.max.y = row.bottom() - 3.;
        list::line(p, line, &detail, FontId::proportional(12.), colors.muted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Incoming, Store};

    fn context() -> Context {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("журнал.log");
        std::fs::write(&file, "INFO").unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for draft in [
            Draft {
                body: "# План проекта\n## **Итоги**\n## Риски".into(),
                ..Draft::default()
            },
            Draft {
                body: "- [ ] Подготовить доклад".into(),
                tags: vec!["tasks".into()],
                ..Draft::default()
            },
            Draft {
                body: "print(42)".into(),
                snippet_title: "Код проекта".into(),
                tags: vec!["snippets/python".into()],
                ..Draft::default()
            },
            Draft {
                files: vec![Incoming::File(file)],
                ..Draft::default()
            },
        ] {
            store.insert(&draft).unwrap();
        }
        let ctx = Context::default();
        links::install(&ctx, Arc::new(store.links().unwrap()));
        ctx
    }

    #[test]
    fn heading_completions_keep_alias() {
        let ctx = context();
        let text = "[[план проекта#ито|туда]]";
        let part = active(text, "[[план проекта#ито".chars().count(), Source::Body).unwrap();
        let choices = Matches::new(&ctx, &part).unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices.replacement(0), "[[План проекта#Итоги|туда]]");
    }

    #[test]
    fn completion_ignores_markup_and_array_access() {
        for (text, source) in [
            ("`[[¦`", Source::Body),
            ("~~~\n[[¦\n~~~", Source::Body),
            ("[[done]]¦", Source::Body),
            ("[[done|description¦]]", Source::Body),
            ("\\[[¦", Source::Body),
            ("![[¦", Source::Body),
            ("[[same\nline¦", Source::TaskTitle),
            ("array[[¦", Source::Code),
            ("[[¦", Source::Manual),
            ("[[¦", Source::TaskTags),
        ] {
            let cursor = text.split('¦').next().unwrap().chars().count();
            assert!(
                active(&text.replace('¦', ""), cursor, source).is_none(),
                "{text}"
            );
        }
    }

    #[test]
    fn four_kinds_of_link_preserve_alias_surroundings_and_code() {
        let ctx = context();
        for (source, input, expected) in [
            (
                Source::Body,
                "📎 [[пЛАН П¦. Ещё [[вывод]]",
                "📎 [[План проекта]]. Ещё [[вывод]]",
            ),
            (Source::TaskTitle, "См. [[КОД¦]]!", "См. [[Код проекта]]!"),
            (
                Source::InlineSnippet,
                "// [[докл¦",
                "// [[Подготовить доклад]]",
            ),
            (Source::Code, "# [[ЖУР¦старый|лог]]", "# [[журнал.log|лог]]"),
        ] {
            let cursor = input.split('¦').next().unwrap().chars().count();
            let mut text = input.replace('¦', "");
            let menu = Menu::new(&ctx, Id::new("editor"), &text, cursor, source, &[]).unwrap();
            menu.apply(&ctx, &mut text);
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn arrows_and_enter_insert_complete_link_then_resume_typing() {
        use super::super::tests::{frame, press};
        let ctx = context();
        let mut text = String::new();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        frame(&ctx, &mut text, true, vec![]);
        frame(&ctx, &mut text, true, vec![Event::Text("📍 [[".into())]);
        let all = current(&ctx).unwrap();
        assert_eq!(all.choices.len(), 4);
        frame(&ctx, &mut text, true, vec![Event::Text("проекта".into())]);
        let narrowed = current(&ctx).unwrap();
        assert_eq!(narrowed.choices.len(), 2);
        let expected = narrowed.choices.replacement(1);
        frame(&ctx, &mut text, true, vec![press(Key::ArrowDown)]);
        frame(&ctx, &mut text, true, vec![press(Key::Enter)]);
        frame(&ctx, &mut text, true, vec![Event::Text("!".into())]);
        assert_eq!(text, format!("📍 {expected}!"));
        assert!(current(&ctx).is_none());
    }

    #[test]
    fn scrolling_the_popup_and_picking_by_mouse_uses_the_visible_row() {
        use super::super::tests::frame;
        let ctx = context();
        ctx.memory_mut(|m| m.request_focus(Id::new("field")));
        let mut text = String::new();
        frame(&ctx, &mut text, true, vec![]);
        frame(&ctx, &mut text, true, vec![Event::Text("[[".into())]);
        frame(&ctx, &mut text, true, vec![]);
        let menu = current(&ctx).unwrap();
        let pos = menu.rect.left_top() + vec2(20., PAD + menu.row_height() * 1.5);
        frame(
            &ctx,
            &mut text,
            true,
            vec![
                Event::PointerMoved(pos),
                Event::MouseWheel {
                    unit: MouseWheelUnit::Line,
                    delta: vec2(0., -1.),
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        assert_eq!(current(&ctx).unwrap().first, 1);
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut text,
                true,
                vec![Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            );
        }
        assert_eq!(text, menu.choices.replacement(2));
        assert!(ctx.memory(|m| m.has_focus(Id::new("field"))));
    }

    #[test]
    fn duplicate_titles_insert_distinct_resolvable_labels() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        for tag in ["Дом", "Работа"] {
            store
                .insert(&Draft {
                    body: "Идеи".into(),
                    tags: vec![tag.into()],
                    ..Draft::default()
                })
                .unwrap();
        }
        let ctx = Context::default();
        let index = Arc::new(store.links().unwrap());
        links::install(&ctx, index.clone());
        let menu = Menu::new(&ctx, Id::new("editor"), "[[ид", 4, Source::Body, &[]).unwrap();
        assert_eq!(menu.choices.len(), 2);
        for (i, item) in index.items().iter().enumerate() {
            let text = menu.choices.replacement(i);
            let (_, label) = stash::store::links::spans(&text)[0].clone();
            assert_eq!(index.resolve(label).unwrap().target, item.target);
        }
    }

    #[test]
    fn task_dialog_enter_completes_before_submitting() {
        use super::super::tests::press;
        use eframe::App as _;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store
            .insert(&Draft {
                body: "Обзор".into(),
                ..Draft::default()
            })
            .unwrap();
        let ctx = Context::default();
        let mut app = App::new(
            &eframe::CreationContext::_new_kittest(ctx.clone()),
            store,
            stash::location::Location::new(dir.path()).unwrap(),
        );
        app.navigate(Page::Tasks);
        app.tasks.new_task(&ctx);
        let update = |app: &mut App, events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..RawInput::default()
                },
                |ctx| app.update(ctx, &mut eframe::Frame::_new_kittest()),
            );
        };
        update(&mut app, vec![]);
        update(&mut app, vec![Event::Text("Прочитать [[обз".into())]);
        assert!(current(&ctx).is_some());
        update(&mut app, vec![press(Key::Enter)]);
        assert!(app.tasks.editing());
        assert_eq!(app.tasks.open_count(), 0);
        update(&mut app, vec![press(Key::Enter)]);
        assert!(!app.tasks.editing());
        let t = app.db.lock().unwrap().tasks().unwrap();
        assert_eq!(t[0].title, "Прочитать [[Обзор]]");
    }

    #[test]
    fn quick_notes_and_tasks_complete_on_tab_and_save_on_ctrl_enter() {
        use super::super::tests::press;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store
            .insert(&Draft {
                body: "Обзор".into(),
                ..Draft::default()
            })
            .unwrap();
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        links::install(&ctx, Arc::new(store.links().unwrap()));
        let mut quick = Quick::default();
        for task in [false, true] {
            if task {
                quick.open_task();
            } else {
                quick.open();
            }
            let mut update = |events| {
                let _ = ctx.run(
                    RawInput {
                        events,
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 262.))),
                        ..RawInput::default()
                    },
                    |ctx| {
                        quick_window(&mut quick, &mut store, ctx, &[], None);
                    },
                );
            };
            update(vec![]);
            update(vec![Event::Text("Проверить [[обз".into())]);
            assert!(current(&ctx).is_some());
            update(vec![press(Key::Tab)]);
            assert!(current(&ctx).is_none());
            update(vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::CTRL,
            }]);
            assert!(!quick.has_draft());
            let saved = store.search("", false, 1).unwrap().remove(0);
            let prefix = if task { "- [ ] " } else { "" };
            assert_eq!(saved.body, format!("{prefix}Проверить [[Обзор]]"));
        }
    }
}
