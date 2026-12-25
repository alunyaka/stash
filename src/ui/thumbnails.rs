//! Bounded, lazy thumbnail cache for visible rows. The UI never waits on I/O.
use crate::store::Incoming;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use image::{ImageFormat, ImageReader, Limits};
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufRead, BufReader, Cursor, Seek},
    path::{Path, PathBuf},
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc, OnceLock, Weak,
    },
    thread,
};

const SIDE: u32 = 224;
const CAPACITY: usize = 32; // At most ~6 MiB of RGBA pixels.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

// Empty while queued. Cache failed decodes too, to avoid retrying every frame.
type Slot = OnceLock<Option<TextureHandle>>;
type Job = (PathBuf, Weak<Slot>);

#[derive(Default)]
pub(crate) struct Thumbnails {
    worker: OnceLock<Option<SyncSender<Job>>>,
    recent: VecDeque<(PathBuf, Arc<Slot>)>,
}

impl Thumbnails {
    pub(crate) fn texture(&mut self, ctx: &Context, path: &Path) -> Option<TextureHandle> {
        if let Some(index) = self.recent.iter().position(|(key, _)| key == path) {
            let entry = self.recent.remove(index)?;
            let handle = entry.1.get().cloned().flatten();
            self.recent.push_front(entry);
            return handle;
        }

        let jobs = self.worker.get_or_init(|| worker(ctx.clone())).as_ref()?;
        let slot = Arc::new(Slot::new());
        // A full queue is fine. Each completion repaints the still-visible rows.
        jobs.try_send((path.to_owned(), Arc::downgrade(&slot)))
            .ok()?;
        self.recent.push_front((path.to_owned(), slot));
        self.recent.truncate(CAPACITY);
        None
    }

    pub(crate) fn clear(&mut self) {
        // The worker only has weak references, so old jobs cannot refill this cache.
        self.recent.clear();
    }
}

fn worker(ctx: Context) -> Option<SyncSender<Job>> {
    let (tx, rx) = sync_channel::<Job>(4);
    thread::Builder::new()
        .name("stash-thumbnails".into())
        .spawn(move || {
            for (path, slot) in rx {
                if slot.strong_count() > 0 {
                    let pixels = decode(&Incoming::File(path), SIDE);
                    if let Some(slot) = slot.upgrade() {
                        let _ = slot.set(pixels.map(|image| upload(&ctx, image)));
                    }
                }
                ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
            }
        })
        .ok()?;
    Some(tx)
}

pub(super) fn preview(ctx: &Context, source: &Incoming, size: u32) -> Option<TextureHandle> {
    Some(upload(ctx, decode(source, size)?))
}

fn upload(ctx: &Context, image: ColorImage) -> TextureHandle {
    ctx.load_texture("preview", image, TextureOptions::LINEAR)
}

fn decode(source: &Incoming, size: u32) -> Option<ColorImage> {
    match source {
        Incoming::File(path) => {
            let meta = path.metadata().ok()?;
            if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
                return None;
            }
            resize(BufReader::new(File::open(path).ok()?), size)
        }
        Incoming::Png(data) if data.len() as u64 <= MAX_FILE_BYTES => {
            resize(Cursor::new(data), size)
        }
        Incoming::Png(_) => None,
    }
}

fn resize(input: impl BufRead + Seek, size: u32) -> Option<ColorImage> {
    let mut reader = ImageReader::new(input).with_guessed_format().ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits.max_image_width = Some(10_000);
    limits.max_image_height = Some(10_000);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let size = size.min(image.width().max(image.height()));
    let image = image.thumbnail(size, size).into_rgba8();
    let dims = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(dims, image.as_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn decode_respects_dimensions_and_rejects_bad_files() {
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::new(64, 32)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let source = Incoming::Png(png.into_inner());
        assert_eq!(decode(&source, 16).unwrap().size, [16, 8]);
        assert_eq!(decode(&source, 128).unwrap().size, [64, 32]);
        assert!(decode(&Incoming::Png(vec![0; 32]), SIDE).is_none());
        assert!(decode(&Incoming::File("missing.jpg".into()), SIDE).is_none());
    }

    #[test]
    fn worker_decodes_once_and_clear_discards_results() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("1.jpg");
        image::RgbImage::new(320, 160).save(&file).unwrap();
        let mut cache = Thumbnails::default();
        let ctx = Context::default();
        assert!(cache.texture(&ctx, &file).is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        let loaded = loop {
            if let Some(loaded) = cache.texture(&ctx, &file) {
                break loaded;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(loaded.size(), [224, 112]);
        assert_eq!(cache.texture(&ctx, &file).unwrap().id(), loaded.id());
        assert_eq!(cache.recent.len(), 1);
        cache.clear();
        assert!(cache.recent.is_empty());
    }
}
