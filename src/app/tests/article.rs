use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::ImageEncoder;
use serde_json::json;

const TOKEN: &str = "1234567890abcdef1234567890abcdef";

fn article(s: &Session) -> PathBuf {
    let path = s.dir.path().join("Статья.stashpage");
    let mut image = Vec::new();
    image::codecs::png::PngEncoder::new(&mut image)
        .write_image(&[13, 52, 105], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    let data = json!({
        "version":1, "app":"Google Chrome", "title":"Страница из браузера",
        "url":"https://docs.example.org/page?key=user#top",
        "markdown":format!("# Страница\n\nТекст для чтения\n\n![Диаграмма](stash-image:{TOKEN})\n\n[Ссылка](https://example.org/link)"),
        "images":[{"token":TOKEN,"png":STANDARD.encode(image)}]
    });
    std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    path
}

fn drop_article(s: &mut Session, path: PathBuf) {
    s.frame(RawInput {
        dropped_files: vec![egui::DroppedFile {
            path: Some(path),
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(s.app.article.is_some() && s.app.modal_open());
}

fn wait_label(s: &mut Session, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while painted_text(s, text).is_none() {
        assert!(Instant::now() < deadline, "Missing {text}");
        thread::sleep(Duration::from_millis(5));
    }
    // The modal grows from a short progress panel as the worker completes.
    // Wait until egui has laid out and centred the final scroll area.
    for _ in 0..5 {
        s.frame(RawInput::default());
    }
}

#[test]
fn dropped_article_is_a_separate_note_with_opt_in_searchable_source() {
    let mut s = Session::new();
    resize_main_window(&mut s, 1110., 690.);
    let path = article(&s);
    s.app.draft.body = "Несохранённый черновик".into();
    drop_article(&mut s, path.clone());
    wait_label(&mut s, "Иллюстраций");
    assert!(s.app.rows.is_empty());
    click_label(&mut s, "Адрес страницы");
    click_label(&mut s, "Браузер и заголовок страницы");
    click_label(&mut s, "Сохранить статью");
    s.finish_import();
    assert!(s.app.article.is_none() && s.app.page == Page::Detail);
    assert_eq!(s.app.draft.body, "Несохранённый черновик");
    assert_eq!(s.app.source_prefs, SourcePrefs::default());
    std::fs::remove_file(path).unwrap();
    let row = &s.app.rows[s.app.selected];
    assert_eq!(row.files.len(), 1);
    assert!(row.files[0].path.is_file());
    assert!(row.body.contains("Ссылка"));
    let id = row.id;
    {
        let db = s.app.db.lock().unwrap();
        let data = db.sources(id).unwrap();
        assert_eq!(data.capture.url, "https://docs.example.org/page");
        assert_eq!(data.capture.app, "Google Chrome");
        assert!(data.files.is_empty());
        assert_eq!(db.article_images(id).unwrap(), [(0, TOKEN.into())]);
        assert_eq!(
            db.search("site:example.org app:chrome чтения", false, 2)
                .unwrap()[0]
                .id,
            id
        );
    }
    wait_label(&mut s, "Диаграмма");
    assert!(painted_text(&mut s, TOKEN).is_none());
    assert!(painted_text(&mut s, "Источник  ·  Google Chrome").is_some());
}

#[test]
fn article_can_be_cancelled_then_imported_without_storing_metadata() {
    let mut s = Session::new();
    resize_main_window(&mut s, 680., 420.);
    let path = article(&s);
    drop_article(&mut s, path.clone());
    wait_label(&mut s, "Сохранить статью");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.rows.is_empty() && s.app.article.is_none());
    drop_article(&mut s, path);
    wait_label(&mut s, "Сохранить статью");
    click_label(&mut s, "Сохранить статью");
    s.finish_import();
    assert!(s.app.article.is_none() && s.app.page == Page::Detail);
    let id = s.app.rows[0].id;
    let db = s.app.db.lock().unwrap();
    assert!(db.sources(id).unwrap().is_empty());
    assert_eq!(db.article_images(id).unwrap().len(), 1);
}

#[test]
fn malformed_article_is_not_saved_as_raw_json_or_attached_to_a_draft() {
    let mut s = Session::new();
    let path = s.dir.path().join("error.stashpage");
    std::fs::write(&path, "{").unwrap();
    drop_article(&mut s, path);
    wait_label(&mut s, "Не удалось прочитать файл");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app.rows.is_empty() && !s.app.has_draft());
}

#[test]
fn article_preview_does_not_save_or_replace_open_draft() {
    let mut s = Session::new();
    resize_main_window(&mut s, 980., 640.);
    s.key(CTRL, Key::N);
    s.event(Event::Text("Уже начатая заметка".into()));
    let path = article(&s);
    drop_article(&mut s, path);
    wait_label(&mut s, "Сохранить статью");
    s.key(CTRL, Key::Enter);
    assert!(s.app.article.is_some());
    s.key(Modifiers::NONE, Key::Escape);
    assert_eq!(s.app.draft.body, "Уже начатая заметка");
    assert!(s.app.rows.is_empty() && s.app.page == Page::Compose && s.app.article.is_none());
}
