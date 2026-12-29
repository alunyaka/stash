use super::*;
use anyhow::{ensure, Context as _};
use serde_json::value::RawValue;

const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_DEPTH: usize = 128;

pub(super) struct Json {
    text: String,
    lines: Vec<usize>,
}

// Validate before changing whitespace. Round-tripping a map of JSON values
// could reorder keys, discard duplicate fields, or round numbers.
pub(super) fn pretty(text: &str) -> anyhow::Result<Json> {
    let _: &RawValue = serde_json::from_str(text).map_err(|e| {
        anyhow::anyhow!(
            "Некорректный JSON. Строка {}, столбец {}. {e}",
            e.line(),
            e.column()
        )
    })?;
    let mut out = String::with_capacity(text.len());
    let mut lines = vec![0];
    let mut depth = 0usize;
    let (mut quote, mut escaped, mut opened) = (false, false, false);
    let newline = |out: &mut String, lines: &mut Vec<usize>, depth| {
        out.push('\n');
        lines.push(out.len());
        out.extend(std::iter::repeat_n(' ', 2 * depth));
    };
    for ch in text.chars() {
        ensure!(
            out.len() < MAX_OUTPUT,
            "Форматированный JSON превышает 8 МБ"
        );
        if quote {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quote = false;
            }
            continue;
        }
        if ch.is_ascii_whitespace() {
            continue;
        }
        if opened && !matches!(ch, ']' | '}') {
            newline(&mut out, &mut lines, depth);
        }
        match ch {
            '[' | '{' => {
                ensure!(
                    depth < MAX_DEPTH,
                    "В JSON больше {MAX_DEPTH} уровней вложенности"
                );
                depth += 1;
                out.push(ch);
            }
            ']' | '}' => {
                depth = depth.checked_sub(1).context("Неверная вложенность JSON")?;
                if !opened {
                    newline(&mut out, &mut lines, depth);
                }
                out.push(ch);
            }
            ',' => {
                out.push(',');
                newline(&mut out, &mut lines, depth);
            }
            ':' => out.push_str(": "),
            _ => {
                quote = ch == '"';
                out.push(ch);
            }
        }
        opened = matches!(ch, '[' | '{');
    }
    lines.push(out.len());
    Ok(Json { text: out, lines })
}

pub(in crate::ui) fn pretty_text(text: &str) -> anyhow::Result<String> {
    Ok(pretty(text)?.text)
}

impl Json {
    pub fn show(&self, ui: &mut Ui, c: Palette) {
        ui.horizontal(|ui| {
            if compact_button(ui, format!("{}  Скопировать JSON", icon::COPY)).clicked()
            {
                ui.ctx().copy_text(self.text.clone());
            }
            ui.add(Label::new(small("Оригинал сохранён без изменений").color(c.muted)).truncate());
        });
        let font = fonts::code(ui.ctx(), 14.);
        ScrollArea::both()
            .id_salt("json-rows")
            .auto_shrink([false, false])
            .show_rows(ui, 21., self.lines.len() - 1, |ui, range| {
                for n in range {
                    let line = self.text[self.lines[n]..self.lines[n + 1]].trim_end_matches('\n');
                    let text = clipped(line);
                    let job = markdown::syntax::highlight_file("json", &text, &c, font.clone());
                    ui.horizontal(|ui| {
                        ui.set_height(21.);
                        ui.add(
                            Label::new(
                                RichText::new(format!("{:>6}", n + 1))
                                    .monospace()
                                    .color(c.muted),
                            )
                            .selectable(false),
                        );
                        ui.add(Label::new(job).extend().selectable(true));
                    });
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retains_lexical_values_order_duplicate_keys_and_escapes() {
        let raw =
            r#"{"z": [1.0200e+12,{}, [ ]],"a":123456789012345678901234567890,"z":"x\", }\\\n"}"#;
        let json = pretty(raw).unwrap();
        assert_eq!(
            json.text,
            r#"{
  "z": [
    1.0200e+12,
    {},
    []
  ],
  "a": 123456789012345678901234567890,
  "z": "x\", }\\\n"
}"#
        );
        assert_eq!(json.lines.len(), json.text.lines().count() + 1);
        assert!(pretty("{\"key\":}").is_err());
        assert!(pretty(&("[".repeat(130) + &"]".repeat(130))).is_err());
    }
}
