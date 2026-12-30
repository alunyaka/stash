//! Windows OCR runs entirely on a background thread, using installed language packs.
use anyhow::{bail, ensure, Context, Result};
use image::{GrayImage, ImageFormat, ImageReader, Limits};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    Auto,
    Russian,
}

pub(crate) const RUSSIAN_HELP: &str = "В параметрах языка Windows установите распознавание текста для русского языка (Language.OCR~~~ru-RU~0.0.1.0), затем нажмите «Распознать по-русски».";

// Do not activate WinRT on the UI thread. A manual retry probes installed
// recognizers again, so installing a language does not require a restart.
static RUSSIAN_UNAVAILABLE: AtomicBool = AtomicBool::new(false);
pub(crate) fn russian_unavailable() -> bool {
    RUSSIAN_UNAVAILABLE.load(Ordering::Relaxed)
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

struct Request {
    path: PathBuf,
    mode: Mode,
    finish: Box<dyn FnOnce(Result<String, String>) + Send>,
}

// windows-rs caches agile WinRT factories for the lifetime of the process.
// Give them a matching apartment lifetime. One lazy worker also serializes
// large decodes without repeatedly unloading COM between screenshots.
static QUEUE: OnceLock<Result<mpsc::Sender<Request>, String>> = OnceLock::new();

pub fn submit(
    path: PathBuf,
    mode: Mode,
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
                        run(&request.path, request.mode, &mut apartment)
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
            mode,
            finish: Box::new(finish),
        })
        .map_err(|_| "Поток распознавания недоступен".to_owned())
}

fn run(path: &Path, mode: Mode, apartment: &mut Option<Apartment>) -> Result<String> {
    // Reject broken or unsupported input before touching any native factory.
    let mut pixels = decode(path, 4096)?;
    if apartment.is_none() {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .context("Не удалось запустить Windows OCR")?;
        *apartment = Some(Apartment);
    }
    let limit = OcrEngine::MaxImageDimension().context("Windows OCR недоступен")?;
    ensure!(limit > 0, "Windows OCR недоступен");
    let ru = engine("ru-RU");
    RUSSIAN_UNAVAILABLE.store(ru.is_none(), Ordering::Relaxed);
    if pixels.width().max(pixels.height()) > limit {
        pixels = image::DynamicImage::ImageLuma8(pixels)
            .thumbnail(limit, limit)
            .into_luma8();
    } else if mode == Mode::Russian
        && ru.is_some()
        && pixels.width().max(pixels.height()) <= limit / 2
        && pixels.width() * pixels.height() <= 1024 * 1024
    {
        // Give small screenshot text a second chance on explicit retries.
        // Keep the normal background queue at its original pixel budget.
        pixels = image::imageops::resize(
            &pixels,
            pixels.width() * 2,
            pixels.height() * 2,
            image::imageops::FilterType::CatmullRom,
        );
    }
    let bitmap = bitmap(&pixels)?;
    let deadline = Instant::now() + TIMEOUT;
    if mode == Mode::Russian {
        let text = read(&ru.context(RUSSIAN_HELP)?, &bitmap, deadline)?;
        ensure!(
            text.chars().any(is_russian),
            "Кириллица не найдена. Сохранённый текст оставлен без изменений."
        );
        return Ok(text);
    }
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

fn primary(tag: &str) -> &str {
    tag.split('-').next().unwrap_or(tag)
}

fn engine(tag: &str) -> Option<OcrEngine> {
    let matches = |language: &Language| {
        language.LanguageTag().is_ok_and(|actual| {
            primary(&actual.to_string_lossy()).eq_ignore_ascii_case(primary(tag))
        })
    };
    let create = |language: Language| {
        let engine = OcrEngine::TryCreateFromLanguage(&language).ok()?;
        matches(&engine.RecognizerLanguage().ok()?).then_some(engine)
    };
    if let Some(engine) = Language::CreateLanguage(&HSTRING::from(tag))
        .ok()
        .and_then(create)
    {
        return Some(engine);
    }
    // Windows can advertise a neutral language tag or a different region.
    let languages = OcrEngine::AvailableRecognizerLanguages().ok()?;
    (0..languages.Size().ok()?)
        .filter_map(|i| languages.GetAt(i).ok())
        .filter(matches)
        .find_map(create)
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

fn is_russian(c: char) -> bool {
    matches!(c, 'А'..='я' | 'ё' | 'Ё')
}

// Prefer a whole Russian word even when all its letters have Latin lookalikes.
// Keep mixed substitutions (Еrrоr) and common log tokens (НТТР) in English.
fn best<'a>(ru: &'a str, en: &'a str) -> &'a str {
    let russian = ru.split(|c: char| !c.is_alphabetic()).any(|word| {
        word.chars()
            .any(|c| is_russian(c) && !"АВЕКМНОРСТУХаеорсух".contains(c))
            || (word.chars().count() >= 3
                && word.chars().all(is_russian)
                && word.contains(['А', 'Е', 'О', 'У', 'а', 'е', 'о', 'у']))
    });
    if en.is_empty() || russian {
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
        assert!(run(&path, Mode::Auto, &mut apartment).is_err());
        assert!(apartment.is_none());
    }

    #[test]
    fn consecutive_decodes_share_one_thread_and_complete_after_a_bad_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blank.png");
        image::GrayImage::new(128, 96).save(&path).unwrap();
        let mut first = None;
        for (file, mode) in [
            (path.clone(), Mode::Auto),
            (dir.path().join("missing.png"), Mode::Auto),
            (path.clone(), Mode::Russian),
            (path, Mode::Auto),
        ] {
            let missing = !file.exists();
            let (tx, rx) = mpsc::channel();
            submit(file, mode, move |result| {
                tx.send((std::thread::current().id(), result)).unwrap();
            })
            .unwrap();
            let (id, result) = rx.recv_timeout(TIMEOUT + Duration::from_secs(30)).unwrap();
            assert_eq!(*first.get_or_insert(id), id);
            // Server editions may have no OCR language packs installed.
            if missing || mode == Mode::Russian {
                // An empty image must never overwrite a previous transcription.
                assert!(result.is_err());
            }
            if let Err(message) = result {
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
    fn prefers_full_cyrillic_words_and_keeps_english_log_lines() {
        let ru = "МОСКВА\nНапример заголовок, а потом строка дергается\nЕrrоr 42";
        let en = "MOCKBA\nHanpVIMep 3ar0110BOK, a noTC gcg CTOOKa neoraeTcg\nError 42";
        assert_eq!(
            choose(ru, en),
            "МОСКВА\nНапример заголовок, а потом строка дергается\nError 42"
        );
        assert_eq!(choose("Всё верно", "Bce\nBepHo"), "Всё верно");
        assert_eq!(choose("НТТР 401", "HTTP 401"), "HTTP 401");
        assert_eq!(primary("ru-Cyrl-RU"), "ru");
        assert_eq!(primary("ru"), "ru");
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
