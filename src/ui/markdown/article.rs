//! A marker can refer only to an image belonging to the current entry.
//! Never interpret a Markdown destination as a URL or a filesystem path.
use super::*;
use crate::store::{article_image_token, is_image, Attachment};
use std::collections::{HashMap, HashSet};

pub(super) struct Images<'a> {
    indices: HashMap<&'a str, usize>,
    pub used: HashSet<usize>,
    draw: &'a mut dyn FnMut(&mut Ui, usize),
}

impl<'a> Images<'a> {
    pub fn new(
        files: &[Attachment],
        bindings: &'a [(usize, String)],
        draw: &'a mut dyn FnMut(&mut Ui, usize),
    ) -> Self {
        let indices = bindings
            .iter()
            .filter(|(i, _)| files.get(*i).is_some_and(|file| is_image(&file.name)))
            .map(|(i, token)| (token.as_str(), *i))
            .collect();
        Self {
            indices,
            used: HashSet::new(),
            draw,
        }
    }

    pub fn resolve(&mut self, token: &str) -> Option<usize> {
        let i = *self.indices.get(token)?;
        // A collapsed section owns its illustrations too. They must not
        // reappear below the last paragraph while the section is closed.
        self.used.insert(i);
        Some(i)
    }

    pub fn show(&mut self, ui: &mut Ui, index: Option<usize>, caption: &str, c: &Palette) {
        if let Some(i) = index {
            (self.draw)(ui, i);
        }
        let caption = match (index, caption.trim()) {
            (Some(_), "") => return,
            (None, "") => "Изображение недоступно",
            (_, text) => text,
        };
        ui.add_space(4.);
        ui.add(
            Label::new(super::super::small(caption).color(c.muted))
                .wrap()
                .selectable(true),
        );
    }
}

/// Require an inline Markdown image on a line of its own. Code blocks,
/// reference-style images, inline words and links keep their usual meaning.
pub(super) fn token<'a>(body: &'a str, event: &Event<'_>, span: &Range<usize>) -> Option<&'a str> {
    let Event::Start(Tag::Image {
        link_type: pulldown_cmark::LinkType::Inline,
        dest_url,
        ..
    }) = event
    else {
        return None;
    };
    let raw = &body[span.clone()];
    let token = article_image_token(raw, dest_url)?;
    let before = body[..span.start].trim_end_matches([' ', '\t']);
    let after = body[span.end..].trim_start_matches([' ', '\t', '\r']);
    ((before.is_empty() || before.ends_with('\n')) && (after.is_empty() || after.starts_with('\n')))
        .then_some(token)
}

// Use the original parser's decoded text for escaped brackets and entities.
// Even if an edited caption contains link syntax, the caption stays inert.
pub(super) fn caption<'a>(events: &mut impl Iterator<Item = (Event<'a>, Range<usize>)>) -> String {
    let mut caption = String::new();
    let mut depth = 1;
    for (event, _) in events {
        match event {
            Event::Start(Tag::Image { .. }) => depth += 1,
            Event::End(TagEnd::Image) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Event::Text(s) | Event::Code(s) | Event::InlineHtml(s) => caption.push_str(&s),
            _ => {}
        }
    }
    caption
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Draft, Entry, Incoming, Store};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn note(body: String) -> Entry {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store
            .insert(&Draft {
                body,
                files: vec![Incoming::Png(vec![0])],
                ..Draft::default()
            })
            .unwrap();
        store.search("", false, 1).unwrap().remove(0)
    }

    fn draw(
        entry: &Entry,
        locked: bool,
        folded: bool,
        position: usize,
    ) -> (Vec<String>, HashSet<usize>) {
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        if folded {
            ctx.data_mut(|d| {
                d.insert_temp(
                    Id::new(("markdown-section", entry.id, 0usize, "Раздел")),
                    true,
                )
            });
        }
        let mut shown = HashSet::new();
        let output = ctx.run(Default::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let (_, used) = render_entry(
                    ui,
                    entry,
                    &[],
                    locked,
                    &[(position, TOKEN.to_owned())],
                    |ui, i| {
                        ui.label(format!("Рисунок {i}"));
                    },
                );
                shown = used;
            });
        });
        assert!(output.platform_output.commands.is_empty());
        let labels = output
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                Shape::Text(label) => Some(label.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        (labels, shown)
    }

    #[test]
    fn local_illustrations_keep_their_position_and_caption_in_the_archive_too() {
        let entry = note(format!(
            "Начало\r\n![Схема \\[1\\] &amp; [текст](https://example.org/)](stash-image:{TOKEN})\r\nКонец"
        ));
        for locked in [false, true] {
            let (labels, used) = draw(&entry, locked, false, 0);
            assert_eq!(
                labels,
                ["Начало", "Рисунок 0", "Схема [1] & текст", "Конец"]
            );
            assert_eq!(used, HashSet::from([0]));
        }
        let (labels, used) = draw(&entry, false, false, 1);
        assert_eq!(labels, ["Начало", "Схема [1] & текст", "Конец"]);
        assert!(used.is_empty());
    }

    #[test]
    fn folding_hides_the_illustration_without_moving_it_to_the_attachment_list() {
        let entry = note(format!(
            "# Раздел\n\n![](stash-image:{TOKEN})\n\n# Итог\n\nДалее"
        ));
        let (labels, used) = draw(&entry, false, true, 0);
        assert!(labels.iter().any(|label| label == "Далее"));
        assert!(!labels.iter().any(|label| label == "Рисунок 0"));
        assert_eq!(used, HashSet::from([0]));
    }

    #[test]
    fn editing_the_marker_cannot_fetch_a_url_or_hide_an_unrelated_attachment() {
        let marker = format!("![Пример](stash-image:{TOKEN})");
        let mut entry = note(String::from("Статья"));
        for body in [
            "![Сеть](https://example.org/image.png)".into(),
            "![Диск](file:///C:/image.png)".into(),
            "![Некорректный](stash-image:123)".into(),
            format!("![Другой](stash-image:{})", "a".repeat(32)),
            format!("Пример в тексте {marker}"),
            format!("**Жирный\n{marker}\nтекст**"),
            format!("~~~\n{marker}\n~~~"),
            format!("\\{marker}"),
        ] {
            entry.body = body;
            let (labels, used) = draw(&entry, false, false, 0);
            assert!(used.is_empty(), "{}", entry.body);
            assert!(!labels.iter().any(|label| label == "Рисунок 0"));
        }
    }
}
