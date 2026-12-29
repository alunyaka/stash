//! One pass over the original text. Inserted values are never parsed as
//! placeholders, interpreted as regex replacement syntax or sent to a shell.
use regex::Regex;
use std::{collections::HashMap, sync::LazyLock};

static SLOT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{\{[ \t]*([\p{L}_][\p{L}\p{N}_.-]*)[ \t]*\}\}").unwrap());

const MAX_OUTPUT: usize = 16 * 1024 * 1024;
const TOO_BIG: &str = "Результат подстановки больше 16 МиБ";

fn builtin(name: &str) -> bool {
    ["date", "time", "uuid"]
        .iter()
        .any(|key| name.eq_ignore_ascii_case(key))
}

pub(super) fn fields(source: &str) -> Result<Vec<(String, String)>, &'static str> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for slot in SLOT.captures_iter(source) {
        let name = &slot[1];
        if builtin(name) || fields.iter().any(|(known, _)| known == name) {
            continue;
        }
        if fields.len() == 64 {
            return Err("В шаблоне больше 64 разных полей");
        }
        fields.push((name.to_owned(), String::new()));
    }
    Ok(fields)
}

fn uuid() -> Result<String, &'static str> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| "Не удалось создать UUID")?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

pub(super) fn fill(source: &str, fields: &[(String, String)]) -> Result<String, &'static str> {
    let values: HashMap<_, _> = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let now = chrono::Local::now();
    let date = now.format("%Y-%m-%d").to_string();
    let time = now.format("%H:%M:%S").to_string();
    let mut unique = None;
    let mut out = String::new();
    let mut offset = 0;
    for slot in SLOT.captures_iter(source) {
        let token = slot.get(0).unwrap();
        let name = &slot[1];
        let value = if name.eq_ignore_ascii_case("date") {
            &date
        } else if name.eq_ignore_ascii_case("time") {
            &time
        } else if name.eq_ignore_ascii_case("uuid") {
            if unique.is_none() {
                unique = Some(uuid()?);
            }
            unique.as_deref().unwrap()
        } else {
            values
                .get(name)
                .copied()
                .filter(|v| !v.is_empty())
                .ok_or("Заполните все поля")?
        };
        let literal = &source[offset..token.start()];
        if out.len() + literal.len() + value.len() > MAX_OUTPUT {
            return Err(TOO_BIG);
        }
        out.push_str(literal);
        out.push_str(value);
        offset = token.end();
    }
    if out.len() + source.len() - offset > MAX_OUTPUT {
        return Err(TOO_BIG);
    }
    out.push_str(&source[offset..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_substitution_preserves_whitespace_repetitions_and_invalid_slots() {
        let code = "  {{host}} {{ узел_2 }}\r\n{{ host }} {{}} {{not a name}} {{broken\n";
        let mut f = fields(code).unwrap();
        assert_eq!(f.len(), 2);
        assert!(fill(code, &f).is_err());
        f[0].1 = "$0{{date}}".into();
        f[1].1 = "сервер".into();
        assert_eq!(
            fill(code, &f).unwrap(),
            "  $0{{date}} сервер\r\n$0{{date}} {{}} {{not a name}} {{broken\n"
        );
    }

    #[test]
    fn builtins_are_shared_within_one_invocation_only() {
        let code = "{{date}} {{time}} {{uuid}} {{UUID}}";
        assert!(fields(code).unwrap().is_empty());
        let first = fill(code, &[]).unwrap();
        let values = first.split(' ').collect::<Vec<_>>();
        assert_eq!(values[2], values[3]);
        assert!(chrono::NaiveDateTime::parse_from_str(&first[..19], "%Y-%m-%d %H:%M:%S").is_ok());
        assert!(Regex::new(
            "^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$"
        )
        .unwrap()
        .is_match(values[2]));
        assert_ne!(first, fill(code, &[]).unwrap());
    }

    #[test]
    fn repeated_values_cannot_expand_without_a_bound() {
        let fields = [("a".into(), "x".repeat(1024 * 1024))];
        assert_eq!(fill(&"{{a}}".repeat(17), &fields).unwrap_err(), TOO_BIG);
    }
}
