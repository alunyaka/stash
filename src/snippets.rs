//! Snippets are ordinary searchable paths with a reserved root. The second
//! segment selects the language; deeper segments are user-defined folders.
pub const ROOT: &str = "snippets";
pub const SYNTAXES: &[(&str, &str)] = &[
    ("text", "Обычный текст"),
    ("auto", "Код · авто"),
    ("bash", "Bash"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("go", "Go"),
    ("java", "Java"),
    ("js", "JavaScript"),
    ("json", "JSON"),
    ("powershell", "PowerShell"),
    ("python", "Python"),
    ("rust", "Rust"),
    ("sql", "SQL"),
    ("ts", "TypeScript"),
    ("yara", "YARA"),
];

pub fn path(key: &str) -> String {
    if key == "auto" {
        ROOT.to_owned()
    } else {
        format!("{ROOT}/{key}")
    }
}

pub fn is_snippet(tag: &str) -> bool {
    tag.trim_start_matches('#')
        .split('/')
        .next()
        .is_some_and(|s| s.eq_ignore_ascii_case(ROOT))
}

fn known(key: &str) -> Option<&'static str> {
    SYNTAXES
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|&(key, _)| key)
}

pub fn builtin(tag: &str) -> bool {
    let name = tag.trim_start_matches('#');
    name.eq_ignore_ascii_case(ROOT)
        || name
            .split_once('/')
            .is_some_and(|(root, key)| root.eq_ignore_ascii_case(ROOT) && known(key).is_some())
}

fn key(tag: &str) -> &'static str {
    let Some(segment) = tag.split('/').nth(1).filter(|s| !s.is_empty()) else {
        return "auto";
    };
    if let Some(lang) = known(segment) {
        return lang;
    }
    match segment.to_ascii_lowercase().as_str() {
        "yar" => "yara",
        "py" | "python3" => "python",
        "javascript" | "jsx" => "js",
        "typescript" | "tsx" => "ts",
        "rs" => "rust",
        "cs" | "c#" => "csharp",
        "c++" => "cpp",
        "sh" | "zsh" | "shell" => "bash",
        "ps1" | "pwsh" => "powershell",
        "golang" => "go",
        // User-defined languages are literal, even if the source happens
        // to look like another language. Only #snippets requests detection.
        _ => "text",
    }
}

/// Only an explicit snippet label in the tag field or a Markdown hashtag
/// can turn a note into a snippet. Never scan already labelled source code.
pub(crate) fn inline(body: &str) -> Vec<String> {
    if !body.contains('#')
        || !body
            .as_bytes()
            .windows(ROOT.len() + 1)
            .any(|s| s.eq_ignore_ascii_case(b"#snippets"))
    {
        return Vec::new();
    }
    crate::tags::inline(body)
        .into_iter()
        .filter(|tag| is_snippet(tag))
        .collect()
}

pub(crate) fn manual(tags: &[String]) -> Option<&'static str> {
    // Prefer an explicit child over its ancestor, including in old libraries.
    let mut found = None;
    for label in tags.iter().filter(|t| is_snippet(t)) {
        let language = key(label);
        if language != "auto" || found.is_none() {
            found = Some(language);
        }
    }
    found
}

pub fn language(body: &str, tags: &[String]) -> Option<&'static str> {
    manual(tags).or_else(|| manual(&inline(body)))
}

/// Choosing or dropping a new language replaces the previous built-in label.
/// Keep unrelated tags and custom subdivisions intact.
pub fn assign(tags: &mut Vec<String>, target: &str) {
    let target = target.trim_start_matches('#');
    if target.is_empty() {
        tags.retain(|t| !is_snippet(t));
    } else if is_snippet(target) {
        tags.retain(|t| !crate::tags::builtin(t) && !t.eq_ignore_ascii_case(target));
        tags.push(target.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_reserved_first_segment_selects_code() {
        for path in ["#snippets-other/python", "example/snippets", "snippets_old"] {
            assert_eq!(language("", &[path.into()]), None);
        }
        for (tag, expected) in [
            ("#Snippets", "auto"),
            ("snippets/PYTHON/demo", "python"),
            ("snippets/yar", "yara"),
            ("snippets/text", "text"),
            ("snippets/misc", "text"),
            ("snippets/конфиги/test", "text"),
        ] {
            assert_eq!(language("", &[tag.into()]), Some(expected));
        }
        assert_eq!(language("see `#snippets/python`", &[]), None);
        assert_eq!(language("example\n#snippets/YARA", &[]), Some("yara"));
        assert_eq!(
            language("#snippets/yara", &["snippets/python".into()]),
            Some("python")
        );
        for (lang, _) in SYNTAXES {
            assert!(builtin(&path(lang)));
            assert_eq!(language("", &[path(lang)]), Some(*lang));
        }
    }

    #[test]
    fn selecting_a_new_language_retains_other_labels() {
        let mut tags = vec![
            "work".into(),
            "#Snippets/JS".into(),
            "snippets/python/tools".into(),
        ];
        assign(&mut tags, "snippets/yara");
        assert_eq!(tags, ["work", "snippets/python/tools", "snippets/yara"]);
        assert_eq!(language("", &tags), Some("yara"));
        assign(&mut tags, "");
        assert_eq!(tags, ["work"]);
    }
}
