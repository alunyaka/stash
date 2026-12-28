//! Small, bounded lexer for Markdown code blocks and file previews. Offsets refer to
//! the original UTF-8 string so selection and clipboard data remain verbatim.
use super::{Color32, FontId, LayoutJob, Palette, TextFormat};
use crate::ui::theme::mix;
use eframe::egui::{cache, Context};
use std::sync::Arc;

mod log;
mod yara;

const MAX_BYTES: usize = 64 * 1024;
const MAX_SECTIONS: usize = 4096;
// A bounded file page may expand when decoded from a Windows code page.
const FILE_BYTES: usize = 192 * 1024;
const FILE_SECTIONS: usize = 16 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Language {
    Rust,
    Script,
    Python,
    Sql,
    Json,
    Shell,
    PowerShell,
    C,
    Cpp,
    CSharp,
    Java,
    Go,
    Yara,
    Log,
}

impl Language {
    fn parse(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        Some(match name.strip_prefix("language-").unwrap_or(&name) {
            "rust" | "rs" => Self::Rust,
            "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Self::Script,
            "py" | "python" | "python3" => Self::Python,
            "sql" | "postgresql" | "mysql" | "sqlite" | "tsql" => Self::Sql,
            "json" => Self::Json,
            "sh" | "bash" | "zsh" | "shell" => Self::Shell,
            "ps1" | "pwsh" | "powershell" | "psm1" => Self::PowerShell,
            "c" | "h" => Self::C,
            "c++" | "cpp" | "cxx" | "hpp" | "cc" => Self::Cpp,
            "csharp" | "c#" | "cs" => Self::CSharp,
            "java" => Self::Java,
            "go" | "golang" => Self::Go,
            "yar" | "yara" => Self::Yara,
            "log" => Self::Log,
            _ => return None,
        })
    }

    fn keyword(self, word: &str) -> bool {
        let words = match self {
            Self::Rust => {
                "as async await break const continue crate dyn else enum extern false fn \
                           for if impl in let loop match mod move mut pub ref return self Self \
                           static struct super trait true type unsafe use where while"
            }
            Self::Script => {
                "as async await break case catch class const continue default delete \
                             do else export extends false finally for from function if implements \
                             import in instanceof interface let new null of private public return \
                             static switch this throw true try type typeof undefined var void while"
            }
            Self::Python => {
                "and as assert async await break case class continue def del elif else \
                             except False finally for from global if import in is lambda match \
                             None nonlocal not or pass raise return True try while with yield"
            }
            Self::Sql => {
                "add all alter and as asc avg begin between by case cast commit count \
                          create cross database default delete desc distinct drop else end except \
                          exists false foreign from full group having in index inner insert into \
                          is join key left like limit max min not null offset on or order outer \
                          over partition primary references right returning rollback select set \
                          sum table then top true union update values view when where with"
            }
            Self::Json => "true false null",
            Self::Yara => yara::KEYWORDS,
            Self::Log => return false,
            Self::Shell => {
                "case do done echo elif else esac exit export fi for function if in \
                            local printf return set then until while"
            }
            Self::PowerShell => {
                "begin break catch class continue default do else elseif end enum exit filter \
                 finally for foreach from function if in param process return switch throw \
                 trap try until using while"
            }
            Self::C => {
                "alignas auto bool break case char const continue default do double else enum \
                 extern float for goto if inline int long register return short signed sizeof \
                 static struct switch typedef union unsigned void volatile while"
            }
            Self::Cpp => {
                if Self::C.keyword(word) {
                    return true;
                }
                "catch class constexpr delete explicit false friend namespace new noexcept nullptr \
                 operator private protected public template this throw true try typename using virtual"
            }
            Self::CSharp => {
                "abstract as async await base bool break byte case catch char class const continue \
                 decimal default delegate do double else enum event false finally float for foreach \
                 get if in int interface internal is long namespace new null object out override \
                 partial private protected public readonly record ref return sealed set static \
                 string struct switch this throw true try typeof using var virtual void while yield"
            }
            Self::Java => {
                "abstract boolean break byte case catch char class continue default do double else \
                 enum extends false final finally float for if implements import instanceof int \
                 interface long new null package private protected public record return short \
                 static super switch synchronized this throw throws true try var void while"
            }
            Self::Go => {
                "break case chan const continue default defer else fallthrough false for func go \
                 goto if import interface map nil package range return select struct switch true \
                 type var"
            }
        };
        words.split_ascii_whitespace().any(|kw| {
            if matches!(self, Self::Sql | Self::PowerShell) {
                kw.eq_ignore_ascii_case(word)
            } else {
                kw == word
            }
        })
    }
}

/// The display name retains compound extensions such as service.log.1.
pub(in crate::ui) fn file_language(name: &str, text: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let (stem, ext) = lower.rsplit_once('.').unwrap_or((&lower, ""));
    if lower == "syslog"
        || (stem.ends_with(".log") && ext.starts_with(|c: char| c.is_ascii_digit()))
    {
        return "Log";
    }
    let language = match ext {
        "pyw" | "pyi" => Some(Language::Python),
        "mjs" | "cjs" | "mts" | "cts" => Some(Language::Script),
        "jsonl" | "ndjson" | "jsonc" => Some(Language::Json),
        "psd1" => Some(Language::PowerShell),
        _ => Language::parse(ext),
    };
    match language {
        Some(Language::Python) => "Python",
        Some(Language::Rust) => "Rust",
        Some(Language::Script) if matches!(ext, "ts" | "tsx" | "mts" | "cts" | "typescript") => {
            "TypeScript"
        }
        Some(Language::Script) => "JavaScript",
        Some(Language::Sql) => "SQL",
        Some(Language::Json) => "JSON",
        Some(Language::Shell) => "Bash",
        Some(Language::PowerShell) => "PowerShell",
        Some(Language::C) => "C",
        Some(Language::Cpp) => "C++",
        Some(Language::CSharp) => "C#",
        Some(Language::Java) => "Java",
        Some(Language::Go) => "Go",
        Some(Language::Yara) => "YARA",
        Some(Language::Log) => "Log",
        None => match detect(text) {
            "Код" => "Текст",
            guess => guess,
        },
    }
}

// Explicit labels, even "text" or a language we do not know, always take
// precedence. Inspect only a small prefix of unlabeled code, never note prose.
pub(in crate::ui) fn label<'a>(name: &'a str, code: &str) -> &'a str {
    if !name.is_empty() {
        return name;
    }
    if code.len() > MAX_BYTES {
        return "Код";
    }
    detect(code)
}

fn detect(code: &str) -> &'static str {
    let prefix = code[..code.floor_char_boundary(2048)].trim_start();
    let mut lines = prefix
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    if let Some(header) = first.strip_prefix("#!") {
        for word in header.split_ascii_whitespace() {
            match word.rsplit('/').next().unwrap_or_default() {
                "python" | "python3" => return "Python",
                "pwsh" => return "PowerShell",
                "bash" | "sh" | "zsh" => return "Bash",
                "node" => return "JavaScript",
                _ => {}
            }
        }
    }
    if yara::detect(prefix) {
        return "YARA";
    }
    let object = prefix.strip_prefix('[').unwrap_or(prefix).trim_start();
    if let Some(key) = object
        .strip_prefix('{')
        .map(str::trim_start)
        .filter(|s| s.starts_with('"'))
    {
        let end = quoted(key, '"', Language::Json);
        if key[end..].trim_start().starts_with(':') {
            return "JSON";
        }
    }
    for line in std::iter::once(first).chain(lines).take(4) {
        if line.starts_with("//") || line.starts_with("# ") || line.starts_with("-- ") {
            continue;
        }
        let first_word = line.split_ascii_whitespace().next().unwrap_or_default();
        if first_word.eq_ignore_ascii_case("select")
            && (line.ends_with(';')
                || (first_word == "SELECT" || line.contains(['*', ',', '(']))
                    && prefix
                        .split_ascii_whitespace()
                        .any(|w| w.eq_ignore_ascii_case("from")))
        {
            return "SQL";
        }
        if line.starts_with("using System") || line.starts_with("Console.Write") {
            return "C#";
        }
        if line.starts_with("import java.")
            || line.starts_with("public static void main(")
            || line.starts_with("System.out.")
        {
            return "Java";
        }
        if line.starts_with("std::") || line.starts_with("using namespace std;") {
            return "C++";
        }
        if line.starts_with("#include <") || line.starts_with("int main(") {
            return if line.ends_with(".h>") || line.starts_with("int main(") {
                "C"
            } else {
                "C++"
            };
        }
        if line == "package main"
            || line.starts_with("func ") && line.contains('(') && line.ends_with('{')
        {
            return "Go";
        }
        if line.starts_with("use std::")
            || line.starts_with("println!(")
            || line.strip_prefix("pub ").unwrap_or(line).starts_with("fn ") && line.contains('(')
        {
            return "Rust";
        }
        if line.starts_with("def ") && line.contains('(') && line.ends_with(':')
            || line.starts_with("from ") && line.contains(" import ")
            || line.starts_with("print(") && line.ends_with(')')
        {
            return "Python";
        }
        let assignment = line
            .strip_prefix("const ")
            .or_else(|| line.strip_prefix("let "))
            .and_then(|s| s.split_once('='))
            .is_some_and(|(name, _)| {
                !name.trim().is_empty() && word_len(name) == name.trim().len()
            });
        if line.starts_with("console.") && line.contains('(')
            || assignment
            || line.starts_with("function ") && line.contains('(')
        {
            return "JavaScript";
        }
        let command = if line.starts_with('$') {
            line.split_once('=').map_or(line, |(_, s)| s.trim_start())
        } else {
            line
        };
        if line.starts_with("$env:")
            || line.starts_with("$PSVersionTable")
            || (command.starts_with(char::is_uppercase)
                || command.contains(" -")
                || command.contains('|'))
                && cmdlet(command).is_some()
        {
            return "PowerShell";
        }
        if !line.starts_with("public ") {
            break;
        }
    }
    "Код"
}

// Limit detection to common verbs to avoid treating ordinary hyphenated
// words, switches and subtraction as PowerShell commands.
fn cmdlet(text: &str) -> Option<usize> {
    let verb = &text[..word_len(text)];
    let noun = text[verb.len()..].strip_prefix('-')?;
    let len = word_len(noun);
    if len > 0
        && "Add Clear Connect Convert ConvertFrom ConvertTo Copy Export Find ForEach Format \
        Get Import Invoke Join Measure Move New Out Read Remove Rename Resolve Select Set Sort \
        Start Stop Test Where Write"
            .split_ascii_whitespace()
            .any(|v| verb.eq_ignore_ascii_case(v))
    {
        Some(verb.len() + 1 + len)
    } else {
        None
    }
}

fn quoted(text: &str, delimiter: char, lang: Language) -> usize {
    let triple =
        lang == Language::Python && (text.starts_with("'''") || text.starts_with("\"\"\""));
    let len = if triple { 3 } else { 1 };
    let doubled = matches!(lang, Language::Sql | Language::PowerShell);
    let escape = match (lang, delimiter) {
        (Language::PowerShell, '"') => Some('`'),
        (Language::PowerShell | Language::Sql, _) | (Language::Go, '`') => None,
        _ => Some('\\'),
    };
    let end = &text[..len];
    let mut remaining = &text[len..];
    while !remaining.is_empty() {
        if let Some(after) = remaining.strip_prefix(end) {
            if let Some(rest) = after.strip_prefix(end).filter(|_| doubled) {
                remaining = rest;
                continue;
            }
            return text.len() - after.len();
        }
        let ch = remaining.chars().next().unwrap();
        if ch == '\n' && len == 1 && delimiter != '`' {
            break;
        }
        remaining = &remaining[ch.len_utf8()..];
        if Some(ch) == escape {
            if let Some(escaped) = remaining.chars().next() {
                remaining = &remaining[escaped.len_utf8()..];
            }
        }
    }
    text.len() - remaining.len()
}

fn word_len(text: &str) -> usize {
    text.find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(text.len())
}

#[derive(Clone, Copy, Hash)]
struct CodeColors {
    ink: Color32,
    comment: Color32,
    keyword: Color32,
    number: Color32,
    callable: Color32,
    string: Color32,
    error: Color32,
}

impl CodeColors {
    fn new(p: &Palette) -> Self {
        let (callable, string) = if p.dark {
            (
                Color32::from_rgb(150, 190, 255),
                Color32::from_rgb(146, 213, 173),
            )
        } else {
            (
                Color32::from_rgb(52, 83, 169),
                Color32::from_rgb(18, 106, 76),
            )
        };
        Self {
            ink: p.ink,
            comment: mix(p.muted, p.ink, 18),
            keyword: mix(p.accent, p.ink, 25),
            number: mix(p.gold, p.ink, if p.dark { 12 } else { 40 }),
            callable,
            string,
            error: p.red,
        }
    }
}

fn token(text: &str, lang: Language, palette: &CodeColors) -> (usize, Color32) {
    use Language::*;
    let c = text.chars().next().unwrap();
    let slash = matches!(lang, Rust | Script | C | Cpp | CSharp | Java | Go | Yara);
    let comment = (slash && text.starts_with("//"))
        || (lang == Sql && text.starts_with("--"))
        || (matches!(lang, Python | Shell | PowerShell) && c == '#');
    if comment {
        return (text.find('\n').unwrap_or(text.len()), palette.comment);
    }
    if lang == PowerShell && text.starts_with("<#") {
        return (
            text[2..].find("#>").map_or(text.len(), |i| i + 4),
            palette.comment,
        );
    }
    if slash || lang == Sql {
        if let Some(rest) = text.strip_prefix("/*") {
            return (
                rest.find("*/").map_or(text.len(), |i| i + 4),
                palette.comment,
            );
        }
    }
    if matches!(lang, C | Cpp | CSharp) && c == '#' {
        return (1 + word_len(&text[1..]), palette.keyword);
    }
    if lang == PowerShell && c == '-' && text[1..].starts_with(char::is_alphabetic) {
        return (1 + word_len(&text[1..]), palette.keyword);
    }

    // Treat Rust lifetimes as identifiers, not unterminated character literals.
    if lang == Rust && c == '\'' {
        let end = 1 + word_len(&text[1..]);
        if end > 1 && !text[end..].starts_with('\'') {
            return (end, palette.ink);
        }
    }
    let string = c == '"'
        || (c == '\'' && lang != Json)
        || (c == '`' && matches!(lang, Script | Sql | Shell | Go));
    if string {
        let n = quoted(text, c, lang);
        if lang == Json && text[n..].trim_start().starts_with(':') {
            return (n, palette.keyword);
        }
        return (n, palette.string);
    }
    if c.is_ascii_digit() {
        let mut n = word_len(text);
        if text[n..]
            .strip_prefix('.')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        {
            n += 1 + word_len(&text[n + 1..]);
        }
        return (n, palette.number);
    }
    if matches!(lang, Shell | PowerShell) && c == '$' {
        let mut n = 1 + word_len(&text[1..]);
        if lang == PowerShell && text[n..].starts_with(':') {
            n += 1 + word_len(&text[n + 1..]);
        }
        return (n, palette.number);
    }
    if c.is_alphabetic() || c == '_' {
        if lang == PowerShell {
            if let Some(n) = cmdlet(text) {
                return (n, palette.callable);
            }
        }
        let n = word_len(text);
        if lang.keyword(&text[..n]) {
            return (n, palette.keyword);
        }
        if (slash || lang == Python) && text[n..].starts_with('(') {
            return (n, palette.callable);
        }
        if lang == Rust && text[n..].starts_with("!(") {
            return (n + 1, palette.callable);
        }
        return (n, palette.ink);
    }
    (c.len_utf8(), palette.ink)
}

pub(in crate::ui) fn highlight(
    ctx: Option<&Context>,
    name: &str,
    code: &str,
    colors: &Palette,
    font: FontId,
) -> LayoutJob {
    layout(Source::Note(ctx), name, code, colors, font)
}

pub(in crate::ui) fn highlight_file(
    language: &str,
    code: &str,
    colors: &Palette,
    font: FontId,
) -> LayoutJob {
    layout(Source::File, language, code, colors, font)
}

enum Source<'a> {
    Note(Option<&'a Context>),
    File,
}

// Keep only UTF-8 endpoints and colors, at most 32 KiB per block. The current
// font and wrap width still apply immediately. File pages cache their own jobs.
type Runs = Arc<[(u32, Color32)]>;
#[derive(Default)]
struct Lexer;

impl cache::ComputerMut<(Language, &str, CodeColors), Runs> for Lexer {
    fn compute(&mut self, (lang, code, colors): (Language, &str, CodeColors)) -> Runs {
        let mut runs = Vec::new();
        scan(lang, code, &colors, MAX_SECTIONS, |end, color| {
            runs.push((end as u32, color));
        });
        runs.into()
    }
}

fn layout(source: Source<'_>, name: &str, code: &str, colors: &Palette, font: FontId) -> LayoutJob {
    let (max_bytes, max_sections) = match source {
        Source::Note(_) => (MAX_BYTES, MAX_SECTIONS),
        Source::File => (FILE_BYTES, FILE_SECTIONS),
    };
    let mut job = LayoutJob::default();
    let mut start = 0;
    let mut append = |end: usize, color| {
        job.append(
            &code[start..end],
            0.,
            TextFormat {
                font_id: font.clone(),
                line_height: Some(font.size * 1.5),
                color,
                ..Default::default()
            },
        );
        start = end;
    };
    if let Some(lang) = Language::parse(name).filter(|_| code.len() <= max_bytes) {
        let palette = CodeColors::new(colors);
        match source {
            Source::Note(Some(ctx)) if code.len() >= 128 => {
                type Cache = cache::FrameCache<Runs, Lexer>;
                let runs = ctx.memory_mut(|m| m.caches.cache::<Cache>().get((lang, code, palette)));
                for &(end, color) in runs.iter() {
                    append(end as usize, color);
                }
            }
            _ => scan(lang, code, &palette, max_sections, append),
        }
    } else {
        append(code.len(), colors.ink);
    }
    job
}

fn scan(
    lang: Language,
    code: &str,
    palette: &CodeColors,
    max_sections: usize,
    mut append: impl FnMut(usize, Color32),
) {
    let mut sections = 0;
    let mut plain = 0;
    let mut i = 0;
    let mut yara = yara::State::default();
    while i < code.len() && sections + 2 < max_sections {
        let (len, color) = match lang {
            Language::Yara => yara.next(&code[i..], palette),
            Language::Log => log::token(&code[i..], palette),
            _ => token(&code[i..], lang, palette),
        };
        if color != palette.ink {
            if plain < i {
                append(i, palette.ink);
                sections += 1;
            }
            append(i + len, color);
            sections += 1;
            plain = i + len;
        }
        i += len;
    }
    if plain < code.len() || code.is_empty() {
        append(code.len(), palette.ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_takes_precedence_and_language_labels_round_trip() {
        for (file, language) in [
            ("модуль.PY", "Python"),
            ("api.pyi", "Python"),
            ("security.YAR", "YARA"),
            ("service.LOG", "Log"),
            ("service.log.1", "Log"),
            ("syslog", "Log"),
            ("app.jsonl", "JSON"),
            ("app.mjs", "JavaScript"),
            ("client.tsx", "TypeScript"),
            ("script.psm1", "PowerShell"),
            ("source.hpp", "C++"),
            ("source.cs", "C#"),
            ("db.sql", "SQL"),
            ("main.rs", "Rust"),
            ("runner.sh", "Bash"),
        ] {
            assert_eq!(file_language(file, "package main"), language);
            assert!(Language::parse(language).is_some(), "{language}");
        }
        assert_eq!(file_language("tool", "#!/usr/bin/env python3"), "Python");
        assert_eq!(file_language("notes.txt", "Просто текст"), "Текст");
    }

    #[test]
    fn decoded_file_pages_have_separate_highlighting_limits() {
        let c = crate::ui::by_id("dark").colors(None);
        let preview = |s: &str| highlight_file("Log", s, &c, FontId::monospace(14.));
        let page = format!("INFO {}", "я".repeat(MAX_BYTES));
        assert_eq!(preview(&page).sections.len(), 2);
        let dense = "WARN ".repeat(FILE_SECTIONS);
        let job = preview(&dense);
        assert!(job.sections.len() <= FILE_SECTIONS);
        assert_eq!(job.text, dense);
        let oversized = "ERROR ".repeat(FILE_BYTES / 6 + 1);
        let job = preview(&oversized);
        assert_eq!(job.sections.len(), 1);
        assert_eq!(job.text, oversized);
        assert_eq!(job.sections[0].format.color, c.ink);
    }

    #[test]
    fn cached_lexer_tracks_edits_language_and_colors_but_not_font_size() {
        let ctx = Context::default();
        let dark = crate::ui::by_id("dark").colors(None);
        let light = crate::ui::by_id("light").colors(None);
        let code = "def example(): return 'пример'\n".repeat(12);
        let changed = code.replace("пример", "правка");
        for (text, language, palette, size) in [
            (&code, "py", dark, 13.),
            (&code, "py", dark, 19.),
            (&changed, "py", dark, 19.),
            (&changed, "rs", dark, 19.),
            (&changed, "rs", light, 19.),
        ] {
            let font = FontId::monospace(size);
            let job = highlight(Some(&ctx), language, text, &palette, font.clone());
            assert_eq!(job, highlight(None, language, text, &palette, font));
        }
    }

    #[test]
    fn recognized_languages_preserve_the_entire_source() {
        let c = crate::ui::by_id("dark").colors(None);
        for (lang, text, marked) in [
            ("SQL", "SELECT 'it''s -- text';", "'it''s -- text'"),
            ("rs", "fn read<'a>(s: &'a str) { /* hi */ }", "/* hi */"),
            ("ts", "const s = `// in a string`", "`// in a string`"),
            ("javascript", "let x = 4; // hi", "// hi"),
            (
                "python",
                "def f():\n    s = '''# Два\nряда'''",
                "'''# Два\nряда'''",
            ),
            ("json", r##"{"note":"#тег", "done":false}"##, "false"),
            ("bash", "echo $HOME # путь", "$HOME"),
            ("ps1", "Get-ChildItem -Path $env:TEMP", "$env:TEMP"),
            ("PowerShell", "Get-ChildItem -File", "Get-ChildItem"),
            ("pwsh", "gEt-iTeM -Path .", "-Path"),
            ("psm1", "Write-Host 'it''s #1'", "'it''s #1'"),
            ("ps1", r#"Write-Host "`"ok`"""#, r#""`"ok`"""#),
            ("ps1", "<# a\nб #> b", "<# a\nб #>"),
            ("c", "#include <stdio.h>", "#include"),
            ("c++", "constexpr int count = 42;", "constexpr"),
            ("CSharp", "Console.WriteLine(42);", "WriteLine"),
            ("language-java", "public class Main {}", "public"),
            ("golang", "s := `// a\nб`", "`// a\nб`"),
        ] {
            let job = highlight(None, lang, text, &c, FontId::monospace(14.));
            assert_eq!(job.text, text);
            assert!(
                job.sections.iter().any(|section| {
                    &job.text[section.byte_range.clone()] == marked && section.format.color != c.ink
                }),
                "{lang}"
            );
        }
    }

    #[test]
    fn unlabeled_snippets_use_a_bounded_sample_and_explicit_labels_always_win() {
        for (source, expected) in [
            ("   #!/usr/bin/env python3\nprint('hello')", "Python"),
            ("#!/bin/bash\necho hi", "Bash"),
            ("// проверка\npub fn main() {}", "Rust"),
            ("$logs = Get-ChildItem -File", "PowerShell"),
            ("[ { \"текст\" : 0 } ]", "JSON"),
            ("-- comment\nSELECT id\nFROM items", "SQL"),
            ("using System.IO;", "C#"),
            (
                "public class Example {\n public static void main(String[] args) {}",
                "Java",
            ),
            ("#include <stdio.h>", "C"),
            ("#include <iostream>", "C++"),
            ("package main\nfunc main() {", "Go"),
            ("const msg = 'Привет!'", "JavaScript"),
            ("[ERROR] 10:15:00 example.exe", "Код"),
            ("select a file from your computer", "Код"),
            ("get-started.md", "Код"),
            ("const int x = 1;", "Код"),
            ("", "Код"),
        ] {
            assert_eq!(label("", source), expected, "{source:?}");
            assert_eq!(label("text", source), "text");
        }
        assert_eq!(
            label("", &format!("{}ф{}", " ".repeat(2047), "fn main() {}")),
            "Код"
        );
        assert_eq!(label("", &"fn main() {}\n".repeat(MAX_BYTES / 10)), "Код");
    }

    #[test]
    fn unknown_and_oversized_blocks_stay_plain_and_dense_blocks_are_bounded() {
        let c = crate::ui::by_id("light").colors(None);
        let long = "let x = 1;\n".repeat(7000);
        for (lang, text) in [("plain", "SELECT 12"), ("rust", long.as_str())] {
            let job = highlight(None, lang, text, &c, FontId::monospace(14.));
            assert_eq!(job.sections.len(), 1);
            assert_eq!(job.text, text);
            assert_eq!(job.sections[0].format.color, c.ink);
        }
        let dense = "1,".repeat(8000);
        let job = highlight(None, "json", &dense, &c, FontId::monospace(14.));
        assert!(job.sections.len() <= MAX_SECTIONS);
        assert_eq!(job.text, dense);
    }
}
