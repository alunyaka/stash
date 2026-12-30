//! Bounded, lazy thumbnail cache for visible rows. The UI never waits on I/O.
use crate::store::Incoming;
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions, ViewportId};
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
const READER_SLOTS: usize = 8;
const CAPACITY: usize = 80; // At most ~15 MiB of RGBA pixels.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

// Empty while queued. Cache failed decodes too, to avoid retrying every frame.
#[derive(Clone)]
pub(super) struct Loaded {
    pub texture: TextureHandle,
    pub pixels: [u32; 2],
}

type Slot = OnceLock<Option<Loaded>>;
type Job = (Incoming, Weak<Slot>, ViewportId);

pub(crate) struct Thumbnails {
    side: u32,
    capacity: usize,
    worker: OnceLock<Option<SyncSender<Job>>>,
    recent: VecDeque<(PathBuf, Arc<Slot>)>,
}

impl Default for Thumbnails {
    fn default() -> Self {
        Self::new(SIDE, CAPACITY)
    }
}

impl Thumbnails {
    fn new(side: u32, capacity: usize) -> Self {
        Self {
            side,
            capacity,
            worker: OnceLock::new(),
            recent: VecDeque::new(),
        }
    }

    pub(crate) fn reader() -> Self {
        Self::new(1024, READER_SLOTS)
    }

    pub(super) fn viewer(ctx: &Context) -> Self {
        Self::new(ctx.input(|i| i.max_texture_side).min(4096) as u32, 1)
    }

    pub(crate) fn texture(&mut self, ctx: &Context, path: &Path) -> Option<TextureHandle> {
        self.load(ctx, path)?.map(|item| item.texture)
    }

    /// None means queued. Some(None) is a failed decode.
    pub(super) fn load(&mut self, ctx: &Context, path: &Path) -> Option<Option<Loaded>> {
        if let Some(index) = self.recent.iter().position(|(key, _)| key == path) {
            let entry = self.recent.remove(index)?;
            let handle = entry.1.get().cloned();
            self.recent.push_front(entry);
            return handle;
        }

        let jobs = self
            .worker
            .get_or_init(|| worker(ctx.clone(), self.side, 4));
        let Some(jobs) = jobs else { return Some(None) };
        let slot = Arc::new(Slot::new());
        // A full queue is fine. Each completion repaints the still-visible rows.
        jobs.try_send((
            Incoming::File(path.to_owned()),
            Arc::downgrade(&slot),
            ctx.viewport_id(),
        ))
        .ok()?;
        self.recent.push_front((path.to_owned(), slot));
        self.recent.truncate(self.capacity);
        None
    }

    pub(crate) fn clear(&mut self) {
        // The worker only has weak references, so old jobs cannot refill this cache.
        self.recent.clear();
    }
}

// Short images can stack densely. Keep the high-resolution working set
// bounded and use gallery thumbnails for the rest to avoid cache churn.
pub(super) struct ReaderImages<'a> {
    large: &'a mut Thumbnails,
    small: &'a mut Thumbnails,
    visible: usize,
}

impl<'a> ReaderImages<'a> {
    pub fn new(large: &'a mut Thumbnails, small: &'a mut Thumbnails) -> Self {
        Self {
            large,
            small,
            visible: 0,
        }
    }

    pub fn load(&mut self, ctx: &Context, path: &Path) -> Option<Option<Loaded>> {
        self.visible += 1;
        if self.visible <= READER_SLOTS {
            self.large.load(ctx, path)
        } else {
            self.small.load(ctx, path)
        }
    }
}

fn worker(ctx: Context, side: u32, capacity: usize) -> Option<SyncSender<Job>> {
    let (tx, rx) = sync_channel::<Job>(capacity);
    thread::Builder::new()
        .name("stash-thumbnails".into())
        .spawn(move || {
            for (source, slot, viewport) in rx {
                if slot.strong_count() > 0 {
                    let pixels = decode(&source, side);
                    if let Some(slot) = slot.upgrade() {
                        let _ = slot.set(pixels.map(|image| upload(&ctx, image)));
                    }
                }
                ctx.request_repaint_of(viewport);
            }
        })
        .ok()?;
    Some(tx)
}

/// One cache per draft. Inputs are appended in order or removed via
/// `remove`. Dropping the draft invalidates its outstanding weak slots.
#[derive(Default)]
pub struct Previews {
    cards: DraftCache,
    photos: DraftCache,
}

impl Previews {
    pub(super) fn texture(
        &mut self,
        ctx: &Context,
        index: usize,
        source: &Incoming,
    ) -> Option<TextureHandle> {
        let quick = ctx.viewport_id() == ViewportId::from_hash_of("quick");
        let (side, slots) = if quick { (640, 6) } else { (96, 12) };
        self.cards
            .load(ctx, index, source, side, slots)?
            .map(|v| v.texture)
    }

    /// Only newly pasted images use this cache. Once the file is saved, the
    /// editor and reader share the same lazy, high-resolution texture.
    pub(super) fn photo(
        &mut self,
        ctx: &Context,
        index: usize,
        source: &Incoming,
    ) -> Option<Option<Loaded>> {
        self.photos.load(ctx, index, source, 1024, READER_SLOTS)
    }

    pub(super) fn remove(&mut self, index: usize) {
        self.cards.remove(index);
        self.photos.remove(index);
    }

    pub(crate) fn clear(&mut self) {
        self.cards.recent.clear();
        self.photos.recent.clear();
    }
}

#[derive(Default)]
struct DraftCache {
    recent: VecDeque<(usize, Arc<Slot>)>,
    worker: OnceLock<Option<SyncSender<Job>>>,
}

impl DraftCache {
    fn load(
        &mut self,
        ctx: &Context,
        index: usize,
        source: &Incoming,
        side: u32,
        capacity: usize,
    ) -> Option<Option<Loaded>> {
        if let Some(at) = self.recent.iter().position(|(key, _)| *key == index) {
            let entry = self.recent.remove(at)?;
            let texture = entry.1.get().cloned();
            self.recent.push_front(entry);
            return texture;
        }
        // Do not clone a PNG on every frame while another one is being
        // decoded. Completion schedules a new pass over the visible rows.
        if matches!(source, Incoming::Png(bytes) if bytes.len() as u64 > MAX_FILE_BYTES) {
            return Some(None);
        }
        if self.recent.iter().any(|(_, slot)| slot.get().is_none()) {
            return None;
        }
        let Some(jobs) = self.worker.get_or_init(|| worker(ctx.clone(), side, 1)) else {
            return Some(None);
        };
        let slot = Arc::new(Slot::new());
        jobs.try_send((source.clone(), Arc::downgrade(&slot), ctx.viewport_id()))
            .ok()?;
        self.recent.push_front((index, slot));
        self.recent.truncate(capacity);
        None
    }

    pub(super) fn remove(&mut self, index: usize) {
        self.recent.retain_mut(|(key, _)| {
            if *key == index {
                return false;
            }
            if *key > index {
                *key -= 1;
            }
            true
        });
    }
}

fn upload(ctx: &Context, (image, pixels): (ColorImage, [u32; 2])) -> Loaded {
    Loaded {
        texture: ctx.load_texture("preview", image, TextureOptions::LINEAR),
        pixels,
    }
}

fn decode(source: &Incoming, size: u32) -> Option<(ColorImage, [u32; 2])> {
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

fn resize(input: impl BufRead + Seek, size: u32) -> Option<(ColorImage, [u32; 2])> {
    let mut reader = ImageReader::new(input).with_guessed_format().ok()?;
    if !matches!(
        reader.format(),
        Some(
            ImageFormat::Png
                | ImageFormat::Jpeg
                | ImageFormat::Gif
                | ImageFormat::WebP
                | ImageFormat::Bmp
                | ImageFormat::Tiff
        )
    ) {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_alloc = Some(64 * 1024 * 1024);
    limits.max_image_width = Some(10_000);
    limits.max_image_height = Some(10_000);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let pixels = [image.width(), image.height()];
    if pixels.contains(&0) {
        return None;
    }
    let image = if image.width().max(image.height()) > size {
        image.thumbnail(size, size)
    } else {
        image
    }
    .into_rgba8();
    let dims = [image.width() as usize, image.height() as usize];
    Some((
        ColorImage::from_rgba_unmultiplied(dims, image.as_raw()),
        pixels,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn draft_jobs_follow_removals_and_never_fill_the_next_draft() {
        let ctx = Context::default();
        let mut previews = Previews::default();
        let (tx, rx) = sync_channel(2);
        assert!(previews.cards.worker.set(Some(tx)).is_ok());
        let file = Incoming::Png(vec![1, 2, 3]);
        assert!(previews.texture(&ctx, 14, &file).is_none());
        let (_, slot, _) = rx.try_recv().unwrap();
        // One in-flight PNG even if the UI repaints or scrolls rapidly.
        assert!(previews.texture(&ctx, 15, &file).is_none());
        assert!(rx.try_recv().is_err());
        previews.remove(4);
        let image = ColorImage::new([2, 1], eframe::egui::Color32::RED);
        let loaded = upload(&ctx, (image, [2, 1]));
        let expected = loaded.texture.id();
        assert!(slot.upgrade().unwrap().set(Some(loaded)).is_ok());
        assert_eq!(previews.texture(&ctx, 13, &file).unwrap().id(), expected);
        assert!(previews.texture(&ctx, 14, &file).is_none());
        let (_, removed, _) = rx.try_recv().unwrap();
        previews.remove(14);
        assert!(removed.upgrade().is_none());
        assert_eq!(previews.texture(&ctx, 13, &file).unwrap().id(), expected);
        previews.clear();
        assert!(slot.upgrade().is_none());
    }

    #[test]
    fn quick_draft_only_schedules_the_visible_row() {
        use eframe::egui::{CentralPanel, RawInput};
        let ctx = Context::default();
        crate::ui::setup(&ctx);
        let mut previews = Previews::default();
        let (tx, rx) = sync_channel(2);
        assert!(previews.cards.worker.set(Some(tx)).is_ok());
        let mut files: Vec<_> = (0..100).map(|i| Incoming::Png(vec![i])).collect();
        for _ in 0..4 {
            let _ = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    crate::ui::editor::incoming(
                        ui,
                        &mut files,
                        &[],
                        &mut previews,
                        44.,
                        crate::ui::palette(ctx),
                    );
                });
            });
            while let Ok((source, slot, _)) = rx.try_recv() {
                assert!(matches!(source, Incoming::Png(v) if v == [0]));
                assert!(slot.upgrade().unwrap().set(None).is_ok());
            }
        }
        assert_eq!(previews.cards.recent.len(), 1);
    }

    #[test]
    fn decode_respects_dimensions_and_rejects_bad_files() {
        let mut png = Cursor::new(Vec::new());
        image::RgbaImage::new(64, 32)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let source = Incoming::Png(png.into_inner());
        assert_eq!(decode(&source, 16).unwrap().0.size, [16, 8]);
        assert_eq!(decode(&source, 128).unwrap().0.size, [64, 32]);
        assert!(decode(&Incoming::Png(vec![0; 32]), SIDE).is_none());
        assert!(decode(&Incoming::File("missing.jpg".into()), SIDE).is_none());
    }

    #[test]
    fn gallery_formats_decode_and_keep_original_dimensions() {
        for format in [
            ImageFormat::Png,
            ImageFormat::Jpeg,
            ImageFormat::Gif,
            ImageFormat::WebP,
            ImageFormat::Bmp,
            ImageFormat::Tiff,
        ] {
            let mut bytes = Cursor::new(Vec::new());
            image::RgbImage::new(80, 40)
                .write_to(&mut bytes, format)
                .unwrap();
            let (view, source) = resize(Cursor::new(bytes.into_inner()), 20).unwrap();
            assert_eq!(view.size, [20, 10]);
            assert_eq!(source, [80, 40]);
        }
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
