//! Windows OCR runs entirely on a background thread, using installed language packs.
use anyhow::{bail, ensure, Context, Result};
use image::{GrayImage, ImageFormat, ImageReader, Limits};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::{
    core::HSTRING,
    Foundation::AsyncStatus,
    Globalization::Language,
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

const MAX_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TEXT: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

pub fn recognize(path: &Path) -> Result<String, String> {
    run(path).map_err(|err| format!("{err:#}"))
}

fn run(path: &Path) -> Result<String> {
    // All WinRT objects drop before their thread's apartment.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.context("Не удалось запустить Windows OCR")?;
    let _apartment = Apartment;
    let limit = OcrEngine::MaxImageDimension()
        .context("Windows OCR недоступен")?
        .min(4096);
    let bitmap = bitmap(path, limit)?;
    let deadline = Instant::now() + TIMEOUT;
    let ru = engine("ru-RU");
    let en = engine("en-US");
    match (ru, en) {
        (Some(ru), Some(en)) => {
            let first = read(&ru, &bitmap, deadline);
            if Instant::now() >= deadline {
                return first;
            }
            match (first, read(&en, &bitmap, deadline)) {
                (Ok(russian), Ok(english)) => Ok(choose(&russian, &english)),
                (Ok(text), _) | (_, Ok(text)) if !text.is_empty() => Ok(text),
                (Err(err), _) | (_, Err(err)) => Err(err),
            }
        }
        (Some(engine), None) | (None, Some(engine)) => read(&engine, &bitmap, deadline),
        (None, None) => {
            let engine = OcrEngine::TryCreateFromUserProfileLanguages()
                .context("Добавьте распознавание текста в языковых параметрах Windows")?;
            read(&engine, &bitmap, deadline)
        }
    }
}

fn engine(tag: &str) -> Option<OcrEngine> {
    let language = Language::CreateLanguage(&HSTRING::from(tag)).ok()?;
    if !OcrEngine::IsLanguageSupported(&language).ok()? {
        return None;
    }
    OcrEngine::TryCreateFromLanguage(&language).ok()
}

fn decode(path: &Path, limit: u32) -> Result<GrayImage> {
    let meta = path.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= MAX_BYTES && limit > 0,
        "Для распознавания нужен файл до 32 МБ"
    );
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    ensure!(
        matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)),
        "Распознавание доступно для PNG и JPEG"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let mut image = reader.decode()?;
    if image.width().max(image.height()) > limit {
        image = image.thumbnail(limit, limit);
    }
    if !image.color().has_alpha() {
        return Ok(image.into_luma8());
    }
    // Composite onto white so transparent backgrounds don't become black.
    let pixels = image.into_luma_alpha8();
    Ok(GrayImage::from_fn(
        pixels.width(),
        pixels.height(),
        |x, y| {
            let [luma, alpha] = pixels.get_pixel(x, y).0;
            image::Luma([255 - ((255 - u16::from(luma)) * u16::from(alpha) / 255) as u8])
        },
    ))
}

fn bitmap(path: &Path, limit: u32) -> Result<SoftwareBitmap> {
    let pixels = decode(path, limit)?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(pixels.as_raw())?;
    let buffer = writer.DetachBuffer()?;
    Ok(SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Gray8,
        pixels.width() as i32,
        pixels.height() as i32,
    )?)
}

fn read(engine: &OcrEngine, bitmap: &SoftwareBitmap, deadline: Instant) -> Result<String> {
    let op = engine.RecognizeAsync(bitmap)?;
    while op.Status()? == AsyncStatus::Started {
        if Instant::now() >= deadline {
            let _ = op.Cancel();
            bail!("Превышено время ожидания Windows OCR");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let lines = op.GetResults()?.Lines()?;
    let mut text = String::new();
    for index in 0..lines.Size()? {
        let line = lines.GetAt(index)?.Text()?.to_string_lossy();
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if text.len() + line.len() + 1 > MAX_TEXT {
            break;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line);
    }
    Ok(text)
}

// OCR can mistake Latin characters in error messages for similar Cyrillic ones.
// Never concatenate two transcriptions of the same screenshot.
fn best<'a>(ru: &'a str, en: &'a str) -> &'a str {
    let cyrillic = ru.chars().any(|c| {
        (('А'..='я').contains(&c) && !"АВЕКМНОРСТУХаеорсух".contains(c)) || matches!(c, 'ё' | 'Ё')
    });
    if en.is_empty() || cyrillic {
        ru
    } else {
        en
    }
}

fn choose(ru: &str, en: &str) -> String {
    if ru.lines().count() != en.lines().count() {
        return best(ru, en).to_owned();
    }
    ru.lines()
        .zip(en.lines())
        .map(|(r, e)| best(r, e))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_transcript_preserves_language_and_repeated_lines() {
        let ru = "Ошибка сети\nЕrrоr 42\nЕrrоr 42";
        let en = "Unknown\nError 42\nError 42";
        assert_eq!(choose(ru, en), "Ошибка сети\nError 42\nError 42");
        assert_eq!(choose(ru, ""), ru);
        assert_eq!(choose("", en), en);
        assert_eq!(choose(ru, ru), ru);
    }

    #[test]
    fn decode_bounds_and_flattens_without_needing_a_language_pack() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("скриншот.png");
        image::RgbaImage::new(120, 80).save(&path).unwrap();
        let pixels = decode(&path, 60).unwrap();
        assert_eq!(pixels.dimensions(), (60, 40));
        assert_eq!(pixels.get_pixel(0, 0).0, [255]);
        std::fs::write(&path, b"not an image").unwrap();
        assert!(decode(&path, 60).is_err());
    }
}
