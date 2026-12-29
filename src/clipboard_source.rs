//! Optional details from an explicit, validated text capture. No clipboard
//! monitor, browser automation, navigation or requests to the source site.
use crate::store::CaptureSource;
use stash::location::SourcePrefs;
use url::Url;

pub(crate) const MAX_HEADER: usize = 8192;

pub(crate) struct Application {
    name: &'static str,
    browser: bool,
}

// Ctrl+C can interrupt a process in terminals, including ones embedded in
// editors. Unknown applications therefore always use the manual path.
pub(crate) fn application(executable: &str) -> Option<Application> {
    let (name, browser) = match executable {
        "notepad.exe" => ("Блокнот", false),
        "notepad++.exe" => ("Notepad++", false),
        "explorer.exe" => ("Проводник", false),
        "chrome.exe" => ("Google Chrome", true),
        "msedge.exe" => ("Microsoft Edge", true),
        "firefox.exe" => ("Mozilla Firefox", true),
        "brave.exe" => ("Brave", true),
        "opera.exe" => ("Opera", true),
        "vivaldi.exe" => ("Vivaldi", true),
        "browser.exe" => ("Браузер (browser.exe)", true),
        "yandex.exe" => ("Яндекс Браузер", true),
        _ => return None,
    };
    Some(Application { name, browser })
}

fn hidden(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

impl Application {
    pub(crate) fn details(
        &self,
        prefs: SourcePrefs,
        title: impl FnOnce() -> String,
        url: impl FnOnce() -> Option<String>,
    ) -> CaptureSource {
        let mut source = CaptureSource::default();
        if prefs.window {
            source.app = self.name.to_owned();
            source.title = title().replace(hidden, " ").trim().to_owned();
        }
        if prefs.url && self.browser {
            source.url = url().unwrap_or_default();
        }
        source
    }
}

// CF_HTML offsets are byte offsets, not character counts. Never search the
// HTML fragment for "SourceURL", which could be part of the selected text.
pub(crate) fn source_url(bytes: &[u8]) -> Option<String> {
    let bytes = &bytes[..bytes.len().min(MAX_HEADER)];
    let mut fields = bytes
        .split(|c| matches!(c, b'\r' | b'\n'))
        .filter(|s| !s.is_empty());
    let version = fields.next()?.strip_prefix(b"Version:")?;
    if version.is_empty() || !version.iter().all(|b| b.is_ascii_digit() || *b == b'.') {
        return None;
    }
    let mut start = fields.next()?.strip_prefix(b"StartHTML:")?;
    if start == b"-1" {
        // With no surrounding HTML context, the fragment follows the header.
        fields.next()?.strip_prefix(b"EndHTML:")?;
        start = fields.next()?.strip_prefix(b"StartFragment:")?;
    }
    let offset = std::str::from_utf8(start).ok()?.parse::<usize>().ok()?;
    let header = std::str::from_utf8(bytes.get(..offset)?).ok()?;
    if !header.ends_with(['\r', '\n']) || header.contains(['<', '>', '\0']) {
        return None;
    }
    let mut values = header
        .split(['\r', '\n'])
        .filter_map(|line| line.strip_prefix("SourceURL:"));
    let value = values.next()?.trim_matches(' ');
    if values.next().is_some() || value.contains([' ', '\\']) || value.contains(hidden) {
        return None;
    }

    // Only the HTTP(S) origin and path. Query strings, fragments and URL
    // credentials can contain private tokens or user identifiers.
    let (scheme, rest) = value.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || rest.starts_with('/')
    {
        return None;
    }
    let mut url = Url::parse(value).ok()?;
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    (url.has_host() && url.as_str().len() <= 4096).then(|| url.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(lines: &str, body: &str) -> Vec<u8> {
        let header =
            format!("Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000009000\r\n{lines}");
        let offset = format!("{:010}", header.len());
        format!("{}{body}", header.replacen("0000000000", &offset, 1)).into_bytes()
    }

    #[test]
    fn disabled_options_never_request_private_data() {
        let chrome = application("chrome.exe").unwrap();
        let disabled = chrome.details(Default::default(), || panic!(), || panic!());
        assert!(disabled.is_empty());
        let prefs = SourcePrefs {
            url: true,
            ..Default::default()
        };
        let link = chrome.details(prefs, || panic!(), || Some("https://example.com/".into()));
        assert!(link.app.is_empty() && link.title.is_empty());
        assert_eq!(link.url, "https://example.com/");
        let note = application("notepad.exe").unwrap().details(
            SourcePrefs {
                window: true,
                ..prefs
            },
            || " Test\u{202e}окно\n".into(),
            || panic!(),
        );
        assert_eq!(note.app, "Блокнот");
        assert_eq!(note.title, "Test окно");
        assert!(note.url.is_empty());
        let window = chrome.details(
            SourcePrefs {
                window: true,
                ..Default::default()
            },
            String::new,
            || panic!(),
        );
        assert_eq!(window.app, "Google Chrome");
        assert!(window.url.is_empty());
    }

    #[test]
    fn only_a_complete_header_may_supply_a_url() {
        let fake = "SourceURL:https://fake.test/\r\n";
        assert!(source_url(&html("", fake)).is_none());
        assert!(source_url(&html(&fake.repeat(2), "")).is_none());
        let incomplete = html(fake, "");
        assert!(source_url(&incomplete[..incomplete.len() - 1]).is_none());
        assert!(source_url(&html(&format!("{}\r\n{fake}", "a".repeat(MAX_HEADER)), "")).is_none());
        let lines = "SourceURL:https://bob:secret@Example.COM:8443/тест?token=abc#private\r\n";
        assert_eq!(
            source_url(&html(lines, fake)).as_deref(),
            Some("https://example.com:8443/%D1%82%D0%B5%D1%81%D1%82")
        );
        let mut raw = html("SourceURL:http://localhost:3000/path\n", "<b>");
        raw.extend([0xff, 0]);
        assert_eq!(
            source_url(&raw).as_deref(),
            Some("http://localhost:3000/path")
        );
    }

    #[test]
    fn context_free_fragment_has_a_separate_header_boundary() {
        let header = "Version:1.0\nStartHTML:-1\nEndHTML:-1\nStartFragment:0000000000\nEndFragment:0000000128\nSourceURL:https://example.org\n";
        let data = header.replacen("0000000000", &format!("{:010}", header.len()), 1)
            + "SourceURL:http://fake.test/\n";
        assert_eq!(
            source_url(data.as_bytes()).as_deref(),
            Some("https://example.org/")
        );
        let oversized = format!("SourceURL:https://example.org/{}\r\n", "a".repeat(4096));
        assert!(source_url(&html(&oversized, "")).is_none());
    }

    #[test]
    fn refuses_unsafe_or_ambiguous_urls() {
        for url in [
            "",
            "http://",
            "https:///path",
            "https://a/b c",
            "https://example.com/\t",
            "https:\\\\example.com",
            "C:\\tmp",
            "file:///C:/s",
            "javascript:void(0)",
            "data:text/html,test",
            "about:blank",
            "chrome-extension://id/foo",
            "ftp://example.com",
            "//example.com",
        ] {
            assert!(
                source_url(&html(&format!("SourceURL:{url}\r\n"), "")).is_none(),
                "{url:?}"
            );
        }
    }
}
