use super::*;
use anyhow::ensure;
use similar::{ChangeTag, TextDiff};
use std::time::Duration;

#[derive(Debug)]
struct Row {
    tag: ChangeTag,
    old: Option<usize>,
    new: Option<usize>,
    text: String,
    no_newline: bool,
}

pub(super) struct Diff {
    rows: Vec<Row>,
    changed: Vec<usize>,
    added: usize,
    removed: usize,
}

pub(super) fn compare(left: &str, right: &str) -> anyhow::Result<Diff> {
    let old = preview::search::display_text(left);
    let new = preview::search::display_text(right);
    ensure!(
        old.lines().count() + new.lines().count() <= 120_000,
        "Для сравнения выберите два текста до 120 000 строк в сумме"
    );
    // The timeout lets Myers fall back to replacing a whole region in a
    // difficult diff rather than searching for a minimal edit indefinitely.
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(1700))
        .diff_lines(old.as_ref(), new.as_ref());
    let mut result = Diff {
        rows: Vec::new(),
        changed: Vec::new(),
        added: 0,
        removed: 0,
    };
    for line in diff.iter_all_changes() {
        let tag = line.tag();
        if tag != ChangeTag::Equal {
            result.changed.push(result.rows.len());
            if tag == ChangeTag::Insert {
                result.added += 1;
            } else {
                result.removed += 1;
            }
        }
        result.rows.push(Row {
            old: line.old_index().map(|n| n + 1),
            new: line.new_index().map(|n| n + 1),
            tag,
            text: line.value().trim_end_matches('\n').to_owned(),
            no_newline: line.missing_newline(),
        });
    }
    Ok(result)
}

fn green(c: Palette) -> Color32 {
    if c.dark {
        Color32::from_rgb(99, 208, 135)
    } else {
        Color32::from_rgb(26, 131, 75)
    }
}

impl Diff {
    pub fn show(&self, ui: &mut Ui, c: Palette, only_changes: &mut bool) {
        if self.changed.is_empty() {
            ui.label("Тексты совпадают. Различия в типе перевода строки не учитываются.");
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(bold(format!("−{}", self.removed), 14.).color(c.red));
            ui.label(bold(format!("+{}", self.added), 14.).color(green(c)));
            ui.checkbox(only_changes, "Только изменения");
        });
        let count = if *only_changes {
            self.changed.len()
        } else {
            self.rows.len()
        };
        let font = fonts::code(ui.ctx(), 14.);
        let height = ui.fonts(|f| f.row_height(&font)).max(21.);
        let number = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
        let width = ui.available_width();
        ui.spacing_mut().item_spacing.y = 1.;
        ScrollArea::both()
            .id_salt(("diff-rows", *only_changes))
            .auto_shrink([false, false])
            .show_rows(ui, height, count, |ui, range| {
                for n in range {
                    let row = &self.rows[if *only_changes { self.changed[n] } else { n }];
                    let (mark, color) = match row.tag {
                        ChangeTag::Insert => ("+", green(c)),
                        ChangeTag::Delete => ("−", c.red),
                        ChangeTag::Equal => (" ", c.muted),
                    };
                    if row.tag != ChangeTag::Equal {
                        let rect =
                            Rect::from_min_size(ui.next_widget_position(), vec2(width, height));
                        ui.painter().rect_filled(
                            Rect::from_x_y_ranges(ui.clip_rect().x_range(), rect.y_range()),
                            0,
                            theme::mix(c.panel, color, 14),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.set_height(height);
                        let prefix =
                            format!("{:>6} {:>6} {mark}", number(row.old), number(row.new));
                        ui.add(
                            Label::new(RichText::new(prefix).monospace().color(color))
                                .selectable(false),
                        );
                        ui.add(
                            Label::new(
                                RichText::new(clipped(&row.text))
                                    .font(font.clone())
                                    .color(c.ink),
                            )
                            .extend()
                            .selectable(true),
                        );
                        if row.no_newline && row.tag != ChangeTag::Equal {
                            ui.label(small("Без перевода строки").color(c.muted));
                        }
                    });
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aligns_changes_counts_and_preserves_end_of_file() {
        let output = compare("заголовок\r\nold\r\n3\r\n", "заголовок\nnew\n3\n4").unwrap();
        assert_eq!((output.removed, output.added), (1, 2));
        assert_eq!(output.changed, vec![1, 2, 4]);
        assert_eq!(output.rows[1].old, Some(2));
        assert_eq!(output.rows[1].new, None);
        assert_eq!(output.rows[2].new, Some(2));
        assert_eq!(output.rows[4].text, "4");
        assert!(output.rows[4].no_newline);
        assert!(compare("x\r\ny", "x\ny").unwrap().changed.is_empty());
        assert!(!compare("x", "x\n").unwrap().changed.is_empty());
        assert!(compare(&"x\n".repeat(120_001), "").is_err());
    }
}
