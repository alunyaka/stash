use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::ImageEncoder;
use serde_json::{json, Value};
use stash::location::Location;

#[test]
fn only_our_extension_can_invoke_the_native_host() {
    let args = |values: &[&str]| {
        values
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into_iter()
    };
    assert!(trusted_args(ORIGIN, args(&[])));
    assert!(trusted_args(ORIGIN, args(&["--parent-window=0"])));
    assert!(trusted_args(ORIGIN, args(&["--parent-window=1495284"])));
    for bad in [
        "",
        "chrome-extension://other/",
        "https://example.org",
        &format!("{ORIGIN}other"),
    ] {
        assert!(!trusted_args(bad, args(&[])));
    }
    assert!(!trusted_args(ORIGIN, args(&["--parent-window=broken"])));
    assert!(!trusted_args(ORIGIN, args(&["--parent-window=0", "file"])));
}

#[test]
fn frame_is_bounded_binary_and_does_not_wait_for_eof() -> Result<()> {
    let bytes = "Статья\n🌒".as_bytes();
    let mut buffer = Vec::new();
    write_frame(&mut buffer, bytes)?;
    assert_eq!(buffer[..4], (bytes.len() as u32).to_le_bytes());
    for n in 0..buffer.len() {
        assert!(read_frame(&buffer[..n]).is_err());
    }
    for n in [0, article::MAX_PACKAGE as u32 + 1, u32::MAX] {
        assert!(read_frame(n.to_le_bytes().as_slice()).is_err());
    }
    write_frame(&mut buffer, b"second")?;
    let mut stream = buffer.as_slice();
    assert_eq!(read_frame(&mut stream)?, bytes);
    assert_eq!(read_frame(&mut stream)?, b"second");
    Ok(())
}

#[test]
fn only_a_committed_save_returns_success() -> Result<()> {
    for outcome in [
        Outcome::Saved,
        Outcome::Disabled,
        Outcome::Invalid,
        Outcome::Failed,
        Outcome::Busy,
        Outcome::Unknown,
    ] {
        let mut bytes = Vec::new();
        outcome.reply(&mut bytes)?;
        let mut stream = bytes.as_slice();
        let reply: Value = serde_json::from_slice(&read_frame(&mut stream)?)?;
        assert!(stream.is_empty());
        assert_eq!(reply["ok"], outcome == Outcome::Saved);
        if outcome == Outcome::Saved {
            assert_eq!(reply, json!({"ok":true}));
        } else {
            assert!(!reply["error"].as_str().unwrap().is_empty());
            assert_eq!(reply["uncertain"], outcome == Outcome::Unknown);
        }
    }
    Ok(())
}

#[test]
fn direct_import_uses_selected_library_and_opt_in_source_fields() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    let profile = Location::new(dir.path())?;
    drop(Store::open(target.path())?);
    profile.save(target.path())?;
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(
        &[0, 90, 160],
        1,
        1,
        image::ExtendedColorType::Rgb8,
    )?;
    let token = "1234567890abcdef1234567890abcdef";
    let body =
        format!("# Разбор\n\n[Ссылка](https://example.org/)\n\n![Рисунок](stash-image:{token})");
    let data = json!({
        "version":1, "app":"Microsoft Edge","title":"Разбор",
        "url":"https://docs.example.org/page?private=yes#top",
        "markdown":body,"images":[{"token":token,"png":STANDARD.encode(&png)}]
    });
    let bytes = serde_json::to_vec(&data)?;
    for (window, url) in [(false, false), (true, false), (false, true), (true, true)] {
        profile.save_source_prefs(SourcePrefs {
            window,
            url,
            files: true,
        })?;
        save_closed(&profile, decode(&bytes)?)?;
        let db = Store::open_profile(&profile)?;
        let row = &db.search("Разбор", false, 1)?[0];
        assert_eq!(row.body, body);
        let sources = db.sources(row.id)?;
        assert!(sources.files.is_empty());
        assert_eq!(
            sources.capture.app,
            if window { "Microsoft Edge" } else { "" }
        );
        assert_eq!(sources.capture.title, if window { "Разбор" } else { "" });
        assert_eq!(
            sources.capture.url,
            if url {
                "https://docs.example.org/page"
            } else {
                ""
            }
        );
        assert_eq!(db.article_images(row.id)?, [(0, token.into())]);
        assert_eq!(std::fs::read(&row.files[0].path)?, png);
    }
    let db = Store::open_profile(&profile)?;
    assert_eq!(db.search("site:example.org app:edge", false, 10)?.len(), 1);
    assert_eq!(db.search("Разбор", false, 10)?.len(), 4);
    drop(db);
    target.close()?;
    assert!(save_closed(&profile, decode(&bytes)?).is_err());
    assert!(!dir.path().join("stash.sqlite3").exists());
    Ok(())
}
