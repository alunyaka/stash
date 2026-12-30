//! A .stashpage is a data file, not a document to execute or a URL to fetch.
//! Decode and validate it on a worker before presenting the import dialog.
use crate::store::{CaptureSource, Draft, Incoming};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{ImageFormat, ImageReader, Limits};
use pulldown_cmark::{Event, Tag};
use serde::Deserialize;
use std::{
    collections::HashSet,
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use url::Url;

const MIB: usize = 1024 * 1024;
pub(crate) const MAX_PACKAGE: usize = 40 * MIB;
const MAX_IMAGES: usize = 32;
const MAX_IMAGE: usize = 8 * MIB;
const MAX_TOTAL: usize = 24 * MIB;

pub(crate) struct Article {
    pub draft: Draft,
    pub source: CaptureSource,
    pub tokens: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package<'a> {
    version: u8,
    app: String,
    title: String,
    url: String,
    markdown: String,
    #[serde(borrow)]
    images: Vec<Illustration<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Illustration<'a> {
    token: &'a str,
    png: &'a str,
}

pub(crate) fn is_package(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("stashpage"))
}

pub(crate) fn read(path: &Path, cancel: &AtomicBool) -> Result<Article> {
    let file = File::open(path).context("Не удалось открыть файл статьи")?;
    let info = file.metadata()?;
    ensure!(info.is_file(), "Выберите файл статьи");
    ensure!(
        info.len() <= MAX_PACKAGE as u64,
        "Файл статьи больше 40 МиБ"
    );
    let mut bytes = Vec::with_capacity(info.len() as usize);
    file.take(MAX_PACKAGE as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_PACKAGE, "Файл статьи больше 40 МиБ");
    decode(&bytes, cancel)
}

fn web_address(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).context("Не удалось прочитать адрес страницы")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && !raw.contains(['\\', '"'])
            && !raw.contains(char::is_control),
        "Поддерживаются ссылки HTTP и HTTPS без логина и пароля"
    );
    Ok(url)
}

fn validate_article(text: &str, images: &[Illustration<'_>]) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && !text.contains('\0'),
        "Пустой или повреждённый текст статьи"
    );
    ensure!(text.len() <= MIB, "Текст статьи больше 1 МиБ");
    ensure!(images.len() <= MAX_IMAGES, "В статье больше 32 иллюстраций");
    let mut tokens = HashSet::new();
    for image in images {
        ensure!(
            crate::store::valid_article_token(image.token) && tokens.insert(image.token),
            "Повреждён идентификатор иллюстрации"
        );
    }
    let mut links = 0;
    for (event, span) in stash::markup::parse(text).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                let token = crate::store::article_image_token(&text[span.clone()], &dest_url)
                    .context("Некорректная ссылка на иллюстрацию")?;
                let before = text[..span.start].trim_end_matches([' ', '\t']);
                let after = text[span.end..].trim_start_matches([' ', '\t', '\r']);
                ensure!(
                    (before.is_empty() || before.ends_with('\n'))
                        && (after.is_empty() || after.starts_with('\n')),
                    "Иллюстрация должна занимать отдельную строку"
                );
                ensure!(
                    tokens.remove(token),
                    "Не удалось сопоставить иллюстрацию с текстом"
                );
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                web_address(&dest_url)?;
                links += 1;
                ensure!(links <= 4096, "В статье слишком много ссылок");
            }
            Event::Html(_) | Event::InlineHtml(_) | Event::TaskListMarker(_) => {
                anyhow::bail!("Статья содержит HTML или интерактивные элементы")
            }
            _ => {}
        }
    }
    ensure!(
        tokens.is_empty(),
        "В файле есть иллюстрации без места в статье"
    );
    ensure!(
        stash::tags::inline(text).is_empty(),
        "Неэкранированные теги в статье"
    );
    Ok(())
}

fn png(encoded: &str, left: &mut usize) -> Result<Vec<u8>> {
    ensure!(
        encoded.len() <= MAX_IMAGE.div_ceil(3) * 4,
        "Иллюстрация больше 8 МиБ"
    );
    let bytes = STANDARD
        .decode(encoded)
        .context("Некорректное изображение")?;
    ensure!(bytes.len() <= MAX_IMAGE, "Иллюстрация больше 8 МиБ");
    *left = left
        .checked_sub(bytes.len())
        .context("Иллюстрации занимают больше 24 МиБ")?;
    let mut reader = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(2560);
    limits.max_image_height = Some(2560);
    limits.max_alloc = Some(64 * MIB as u64);
    reader.limits(limits);
    reader
        .decode()
        .context("Иллюстрация повреждена или слишком велика")?;
    Ok(bytes)
}

pub(crate) fn decode(bytes: &[u8], cancel: &AtomicBool) -> Result<Article> {
    let package: Package<'_> =
        serde_json::from_slice(bytes).context("Не удалось прочитать файл Stash Clipper")?;
    ensure!(
        package.version == 1,
        "Эта версия файла статьи пока не поддерживается"
    );
    ensure!(
        matches!(package.app.as_str(), "Google Chrome" | "Microsoft Edge"),
        "Неизвестный браузер"
    );
    ensure!(
        !package.title.trim().is_empty()
            && package.title.chars().count() <= 512
            && !package.title.contains(char::is_control),
        "Некорректный заголовок статьи"
    );
    let mut url = web_address(&package.url)?;
    url.set_query(None);
    url.set_fragment(None);
    ensure!(url.as_str().len() <= 4096, "Слишком длинный адрес страницы");
    validate_article(&package.markdown, &package.images)?;
    let mut draft = Draft {
        body: package.markdown,
        ..Draft::default()
    };
    let mut tokens = Vec::with_capacity(package.images.len());
    let mut left = MAX_TOTAL;
    for item in package.images {
        ensure!(!cancel.load(Ordering::Relaxed), "Импорт отменён");
        draft.files.push(Incoming::Png(png(item.png, &mut left)?));
        tokens.push(item.token.to_owned());
    }
    let source = CaptureSource {
        app: package.app,
        title: package.title,
        url: url.into(),
    };
    Ok(Article {
        draft,
        source,
        tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const TOKEN: &str = "545497c854c7571a40b29c67ea4a07a7";

    fn package() -> serde_json::Value {
        json!({
            "version":1,"app":"Microsoft Edge","title":"Моя статья",
            "url":"https://EXAMPLE.org/article?key=private#account",
            "markdown":"# Статья\n\n[Справка](https://example.org/help?q=1#fragment)\n\nТекст \\#метка",
            "images":[]
        })
    }

    fn import(data: &serde_json::Value) -> Result<Article> {
        decode(&serde_json::to_vec(data)?, &AtomicBool::new(false))
    }

    #[test]
    fn strip_only_source_parameters_and_preserve_links_in_article() -> Result<()> {
        let article = import(&package())?;
        assert_eq!(article.source.url, "https://example.org/article");
        assert_eq!(article.source.app, "Microsoft Edge");
        assert_eq!(article.source.title, "Моя статья");
        assert!(article.draft.body.contains("help?q=1#fragment"));
        assert!(article.draft.files.is_empty() && article.tokens.is_empty());
        Ok(())
    }

    #[test]
    fn only_valid_local_images_and_http_links_can_be_imported() {
        for text in [
            "<script>document.write(1)</script>",
            "![alt](https://example.org/avatar.png)",
            "[link](file:///C:/test)",
            "[link](javascript:alert())",
            "[link](https://account:password@example.org/)",
            "![alt](stash-image:545497c854c7571a40b29c67ea4a07a7)",
            "- [ ] Не создавать задачу",
            "#snippets/yara",
            "\0",
        ] {
            let mut input = package();
            input["markdown"] = json!(text);
            assert!(import(&input).is_err(), "{text}");
        }
        let mut input = package();
        input["version"] = json!(2);
        assert!(import(&input).is_err());
    }

    #[test]
    fn refuse_corrupt_mismatched_and_excess_images_before_saving() {
        let mut input = package();
        let image = json!({"token":TOKEN, "png":STANDARD.encode(b"not an image")});
        input["images"] = json!([image.clone()]);
        assert!(import(&input).is_err());
        input["markdown"] = json!(format!("# Фото\n\n![Тест](stash-image:{TOKEN})"));
        assert!(import(&input).is_err());
        input["images"] = json!([image.clone(), image.clone()]);
        assert!(import(&input).is_err());
        input["images"] = json!(vec![image; MAX_IMAGES + 1]);
        assert!(import(&input).is_err());
        let mut budget = 1;
        assert!(png("YWJj", &mut budget).is_err());
        let oversized = "A".repeat(MAX_IMAGE.div_ceil(3) * 4 + 1);
        assert!(png(&oversized, &mut budget).is_err());
    }

    #[test]
    fn reject_oversized_input_before_reading_the_body() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("page.STASHPAGE");
        assert!(is_package(&path));
        File::create(&path)?.set_len(MAX_PACKAGE as u64 + 1)?;
        assert!(read(&path, &AtomicBool::new(false)).is_err());
        Ok(())
    }
}
