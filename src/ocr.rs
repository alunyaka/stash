//! Windows OCR runs entirely on a background thread, using installed language packs.
use anyhow::{bail, ensure, Context, Result};
use image::{GrayImage, ImageFormat, ImageReader, Limits};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, OnceLock};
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

struct Request {
    path: PathBuf,
    finish: Box<dyn FnOnce(Result<String, String>) + Send>,
}

// windows-rs caches agile WinRT factories for the lifetime of the process.
// Give them a matching apartment lifetime. One lazy worker also serializes
// large decodes without repeatedly unloading COM between screenshots.
static QUEUE: OnceLock<Result<mpsc::Sender<Request>, String>> = OnceLock::new();

pub fn submit(
    path: PathBuf,
    finish: impl FnOnce(Result<String, String>) + Send + 'static,
) -> Result<(), String> {
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("stash-ocr".into())
            .spawn(move || {
                let mut apartment = None;
                for request in rx {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run(&request.path, &mut apartment)
                    }))
                    .map_err(|_| "Ошибка распознавания изображения".to_owned())
                    .and_then(|r| r.map_err(|err| format!("{err:#}")));
                    (request.finish)(result);
                }
            })
            .map_err(|err| err.to_string())?;
        Ok(tx)
    });
    queue
        .as_ref()
        .map_err(Clone::clone)?
        .send(Request {
            path,
            finish: Box::new(finish),
        })
        .map_err(|_| "Поток распознавания недоступен".to_owned())
}

fn run(path: &Path, apartment: &mut Option<Apartment>) -> Result<String> {
    // Reject broken or unsupported input before touching any native factory.
    let mut pixels = decode(path, 4096)?;
    if apartment.is_none() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .context("Не удалось запустить Windows OCR")?;
        *apartment = Some(Apartment);
    }
    let limit = OcrEngine::MaxImageDimension().context("Windows OCR недоступен")?;
    ensure!(limit > 0, "Windows OCR недоступен");
    if pixels.width().max(pixels.height()) > limit {
        pixels = image::DynamicImage::ImageLuma8(pixels)
            .thumbnail(limit, limit)
            .into_luma8();
    }
    let bitmap = bitmap(&pixels)?;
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

fn bitmap(pixels: &GrayImage) -> Result<SoftwareBitmap> {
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
    fn invalid_images_never_activate_winrt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("incomplete.png");
        std::fs::write(&path, [1, 2, 3]).unwrap();
        let mut apartment = None;
        assert!(run(&path, &mut apartment).is_err());
        assert!(apartment.is_none());
    }

    #[test]
    fn consecutive_decodes_share_one_thread_and_complete_after_a_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blank.png");
        image::GrayImage::new(128, 96).save(&path).unwrap();
        let mut first = None;
        for file in [path.clone(), dir.path().join("missing.png"), path] {
            let missing = !file.exists();
            let (tx, rx) = mpsc::channel();
            submit(file, move |result| {
                tx.send((std::thread::current().id(), result)).unwrap();
            })
            .unwrap();
            let (id, result) = rx.recv_timeout(TIMEOUT + Duration::from_secs(30)).unwrap();
            assert_eq!(*first.get_or_insert(id), id);
            // Server editions may have no OCR language packs installed.
            if missing {
                assert!(result.is_err());
            } else if let Err(message) = result {
                assert!(!message.is_empty(), "blank OCR error");
                assert_ne!(message, "Ошибка распознавания изображения");
            }
        }
    }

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
