//! Artwork: downloads, exact-size decoding, placeholders, and a bounded cache.
//!
//! Pictures are cropped, scaled, and rounded on worker threads, so drawing them is a plain
//! copy. Each finished picture has a number; components receive the number and ask for the
//! picture only when they are drawn.

use crate::blurhash;
use crate::http::{self, Method, Request};
use crate::model::Artwork;
use image::imageops::{self, FilterType};
use image::{ImageBuffer, ImageReader, Limits, Rgba, RgbaImage};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::collections::HashMap;
use std::io::Cursor;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use url::Url;

const WORKERS: usize = 4;
/// Requests beyond this belong to pages already scrolled past.
const QUEUE: usize = 64;
const CACHE_BYTES: usize = 96 * 1024 * 1024;
const RETRY_AFTER: f64 = 30.0;
/// Average lightness, up to 255, below which a logo disappears into the page.
const DARKEST_LOGO: f64 = 40.0;
const PREVIEW_RETRY_AFTER: f64 = 1.5;

/// The size of a picture in physical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    pub radius: u32,
    /// Fits the whole picture inside, without its empty edges, instead of filling the shape.
    pub contain: bool,
}

impl Size {
    /// Keeps the picture as it is.
    pub const ORIGINAL: Size = Size { width: 0, height: 0, radius: 0, contain: false };
}

type Key = (String, Size);

/// Produces the bytes behind a URL. Runs on worker threads.
type Fetch = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

enum State {
    Loading,
    Failed { at: f64 },
    Ready { id: i32, bytes: usize, used: u64 },
}

enum Outcome {
    Ready(RgbaImage),
    Failed,
    /// It arrived, but is not worth showing. Asking again would not change that.
    Rejected,
    Skipped,
}

#[derive(Default)]
struct QueueState {
    pending: Vec<Key>,
    shutdown: bool,
    /// Latest trickplay preview URL wanted; older queued previews are skipped.
    latest_preview: Option<String>,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<QueueState>,
    ready: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Images {
    entries: HashMap<Key, State>,
    pictures: HashMap<i32, Image>,
    queue: Arc<Queue>,
    finished: Receiver<(Key, Outcome)>,
    next_id: i32,
    total: usize,
    /// Counts redraws. Pictures used by the latest one are never evicted.
    frame: u64,
    now: f64,
}

impl Images {
    pub fn new() -> Images {
        let agent = http::agent();
        Images::with(Arc::new(move |url| {
            let request = Request {
                method: Method::Get,
                url: Url::parse(url).ok()?,
                body: Vec::new(),
                authorization: String::new(),
                ordered: false,
            };
            let response = http::fetch(&agent, &request);
            (!response.failed && response.status == 200).then_some(response.body)
        }))
    }

    pub fn with(fetch: Fetch) -> Images {
        let queue = Arc::new(Queue::default());
        let (sender, finished) = mpsc::channel();
        for _ in 0..WORKERS {
            let (queue, fetch, sender) = (queue.clone(), fetch.clone(), sender.clone());
            thread::spawn(move || work(&queue, &fetch, &sender));
        }
        Images {
            entries: HashMap::new(),
            pictures: HashMap::new(),
            queue,
            finished,
            next_id: 1,
            total: 0,
            frame: 0,
            now: 0.0,
        }
    }

    /// Collects finished pictures. Returns whether anything can now be shown.
    pub fn poll(&mut self, now: f64) -> bool {
        self.now = now;
        let mut changed = false;
        while let Ok((key, outcome)) = self.finished.try_recv() {
            match outcome {
                Outcome::Ready(picture) => {
                    self.insert(key, &picture);
                    changed = true;
                }
                Outcome::Failed => {
                    self.entries.insert(key, State::Failed { at: now });
                }
                Outcome::Rejected => {
                    self.entries.insert(key, State::Failed { at: f64::INFINITY });
                }
                Outcome::Skipped => {
                    if matches!(self.entries.get(&key), Some(State::Loading)) {
                        self.entries.remove(&key);
                    }
                }
            }
        }
        changed
    }

    /// Call before looking up everything one redraw needs.
    pub fn begin(&mut self) {
        self.frame += 1;
    }

    /// Marks an already-loaded picture as still visible on this frame so it is not evicted.
    pub fn keep(&mut self, id: i32) -> bool {
        if id == 0 || !self.pictures.contains_key(&id) {
            return false;
        }
        for state in self.entries.values_mut() {
            if let State::Ready { id: entry_id, used, .. } = state
                && *entry_id == id
            {
                *used = self.frame;
                return true;
            }
        }
        false
    }

    /// Clears the active preview target when scrubbing ends.
    pub fn clear_preview(&mut self) {
        self.queue.lock().latest_preview = None;
    }

    /// Looks up a trickplay preview sheet, dropping stale unstarted preview sheets so fast scrubbing stays responsive.
    pub fn get_preview(&mut self, url: &str) -> i32 {
        if url.is_empty() {
            return 0;
        }
        let key = (url.to_string(), Size::ORIGINAL);
        {
            let mut queue = self.queue.lock();
            queue.latest_preview = Some(url.to_string());
            // Drop stale unstarted trickplay sheets from the queue.
            let mut i = 0;
            while i < queue.pending.len() {
                if queue.pending[i].1 == Size::ORIGINAL && queue.pending[i] != key {
                    let dropped = queue.pending.remove(i);
                    if matches!(self.entries.get(&dropped), Some(State::Loading)) {
                        self.entries.remove(&dropped);
                    }
                } else {
                    i += 1;
                }
            }
        }
        match self.entries.get_mut(&key) {
            Some(State::Ready { id, used, .. }) => {
                *used = self.frame;
                return *id;
            }
            Some(State::Loading) => {
                let mut queue = self.queue.lock();
                if let Some(pos) = queue.pending.iter().position(|item| item == &key) {
                    let item = queue.pending.remove(pos);
                    queue.pending.push(item);
                    self.queue.ready.notify_one();
                }
                return 0;
            }
            Some(State::Failed { at }) if self.now < *at + PREVIEW_RETRY_AFTER => return 0,
            _ => {}
        }
        self.entries.insert(key.clone(), State::Loading);
        let mut queue = self.queue.lock();
        queue.pending.push(key);
        if queue.pending.len() > QUEUE {
            let dropped = queue.pending.remove(0);
            self.entries.remove(&dropped);
        }
        self.queue.ready.notify_one();
        0
    }

    /// The number of the best picture available now, or 0. Starts loading the real one.
    pub fn get(&mut self, art: &Artwork, size: Size) -> i32 {
        if art.url.is_empty() {
            return 0;
        }
        let id = self.lookup(&art.url, size);
        if id != 0 || art.blur_hash.is_empty() {
            return id;
        }
        self.placeholder(&art.blur_hash, size)
    }

    fn lookup(&mut self, url: &str, size: Size) -> i32 {
        let key = (url.to_string(), size);
        match self.entries.get_mut(&key) {
            Some(State::Ready { id, used, .. }) => {
                *used = self.frame;
                return *id;
            }
            Some(State::Loading) => {
                let mut queue = self.queue.lock();
                if let Some(pos) = queue.pending.iter().position(|item| item == &key) {
                    let item = queue.pending.remove(pos);
                    queue.pending.push(item);
                }
                return 0;
            }
            Some(State::Failed { at }) if self.now < *at + RETRY_AFTER => return 0,
            _ => {}
        }
        self.entries.insert(key.clone(), State::Loading);
        let mut queue = self.queue.lock();
        queue.pending.push(key);
        if queue.pending.len() > QUEUE {
            // It is requested again if it is still wanted at the next redraw.
            let dropped = queue.pending.remove(0);
            self.entries.remove(&dropped);
        }
        self.queue.ready.notify_one();
        0
    }

    fn placeholder(&mut self, hash: &str, size: Size) -> i32 {
        let key = (format!("blurhash:{hash}"), size);
        match self.entries.get_mut(&key) {
            Some(State::Ready { id, used, .. }) => {
                *used = self.frame;
                return *id;
            }
            Some(_) => return 0,
            None => {}
        }
        let (width, height) = (32, (32 * size.height).checked_div(size.width).unwrap_or(18).clamp(8, 64));
        let small = blurhash::decode(hash, width as usize, height as usize)
            .and_then(|rgb| ImageBuffer::from_raw(width, height, rgb))
            .map(|rgb: image::RgbImage| image::DynamicImage::ImageRgb8(rgb).into_rgba8());
        let Some(mut picture) = small else {
            self.entries.insert(key, State::Failed { at: self.now });
            return 0;
        };
        // Without corners to cut, the renderer can do the scaling.
        if size.radius > 0 {
            picture = imageops::resize(&picture, size.width, size.height, FilterType::Triangle);
            round_corners(&mut picture, size.radius);
        }
        self.insert(key, &picture)
    }

    fn insert(&mut self, key: Key, picture: &RgbaImage) -> i32 {
        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(picture, picture.width(), picture.height());
        let (id, bytes) = (self.next_id, picture.len());
        self.next_id += 1;
        self.pictures.insert(id, Image::from_rgba8(buffer));
        self.total += bytes;
        if let Some(State::Ready { id, bytes, .. }) =
            self.entries.insert(key, State::Ready { id, bytes, used: self.frame })
        {
            self.pictures.remove(&id);
            self.total -= bytes;
        }
        self.evict();
        id
    }

    /// Drops the pictures unused for longest, except those on screen.
    fn evict(&mut self) {
        while self.total > CACHE_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter_map(|(key, state)| match state {
                    State::Ready { id, bytes, used } if *used < self.frame => Some((*used, *id, *bytes, key)),
                    _ => None,
                })
                .min_by_key(|&(used, id, ..)| (used, id));
            let Some((_, id, bytes, key)) = oldest else { return };
            let key = key.clone();
            self.entries.remove(&key);
            self.pictures.remove(&id);
            self.total -= bytes;
        }
    }

    pub fn picture(&self, id: i32) -> Image {
        self.pictures.get(&id).cloned().unwrap_or_default()
    }

    /// Whether everything requested has arrived.
    pub fn idle(&self) -> bool {
        !self.entries.values().any(|state| matches!(state, State::Loading))
    }
}

impl Default for Images {
    fn default() -> Images {
        Images::new()
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        let mut queue = self.queue.lock();
        queue.pending.clear();
        queue.shutdown = true;
        self.queue.ready.notify_all();
    }
}

fn work(queue: &Queue, fetch: &Fetch, finished: &Sender<(Key, Outcome)>) {
    loop {
        let mut state = queue.lock();
        let key = loop {
            if state.shutdown {
                return;
            }
            // Newest first: that is what is on screen.
            match state.pending.pop() {
                Some(key) => break key,
                None => state = queue.ready.wait(state).unwrap_or_else(PoisonError::into_inner),
            }
        };
        let is_stale = |state: &QueueState| {
            key.1 == Size::ORIGINAL && state.latest_preview.as_deref().is_some_and(|wanted| wanted != key.0)
        };
        if is_stale(&state) {
            drop(state);
            if finished.send((key, Outcome::Skipped)).is_err() {
                return;
            }
            continue;
        }
        drop(state);
        let bytes = fetch(&key.0);
        if is_stale(&queue.lock()) {
            if finished.send((key, Outcome::Skipped)).is_err() {
                return;
            }
            continue;
        }
        let arrived = bytes.is_some();
        let outcome = match bytes.and_then(|bytes| render(&bytes, key.1)) {
            Some(picture) => Outcome::Ready(picture),
            None if arrived && key.1.contain => Outcome::Rejected,
            None => Outcome::Failed,
        };
        if finished.send((key, outcome)).is_err() {
            return;
        }
    }
}

/// Decodes, crops to cover the requested shape, scales, and rounds.
fn render(bytes: &[u8], size: Size) -> Option<RgbaImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let source = reader.decode().ok()?.into_rgba8();
    if size == Size::ORIGINAL {
        return Some(source);
    }
    let (width, height) = source.dimensions();
    if width == 0 || height == 0 || size.width == 0 || size.height == 0 {
        return None;
    }
    if size.contain {
        return contain(source, size);
    }
    let scale = (f64::from(width) / f64::from(size.width)).min(f64::from(height) / f64::from(size.height));
    let crop = |wanted: u32, available: u32| ((f64::from(wanted) * scale).round() as u32).clamp(1, available);
    let (crop_width, crop_height) = (crop(size.width, width), crop(size.height, height));
    let view =
        imageops::crop_imm(&source, (width - crop_width) / 2, (height - crop_height) / 2, crop_width, crop_height);
    let mut picture = imageops::resize(&*view, size.width, size.height, FilterType::Triangle);
    round_corners(&mut picture, size.radius);
    Some(picture)
}

/// Fits a logo inside the size. Gives nothing for one that cannot be read on a dark page.
fn contain(mut logo: RgbaImage, size: Size) -> Option<RgbaImage> {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    let (mut light, mut coverage) = (0.0, 0.0);
    for (x, y, pixel) in logo.enumerate_pixels_mut() {
        let [r, g, b, alpha] = pixel.0;
        if alpha > 8 {
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x), bottom.max(y));
        }
        let opacity = f64::from(alpha) / 255.0;
        light += opacity * (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b));
        coverage += opacity;
        // Otherwise the colour of clear pixels would darken the edges when scaling.
        let [r, g, b] = [r, g, b].map(|channel| (f64::from(channel) * opacity).round() as u8);
        pixel.0 = [r, g, b, alpha];
    }
    if left > right || light / coverage < DARKEST_LOGO {
        return None;
    }
    let (width, height) = (right - left + 1, bottom - top + 1);
    let scale = (f64::from(size.width) / f64::from(width)).min(f64::from(size.height) / f64::from(height));
    let scaled = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
    let view = imageops::crop_imm(&logo, left, top, width, height);
    let mut picture = imageops::resize(&*view, scaled(width), scaled(height), FilterType::Triangle);
    for Rgba([r, g, b, alpha]) in picture.pixels_mut() {
        if *alpha > 0 {
            for channel in [r, g, b] {
                *channel = (f64::from(*channel) * 255.0 / f64::from(*alpha)).round().min(255.0) as u8;
            }
        }
    }
    Some(picture)
}

fn round_corners(picture: &mut RgbaImage, radius: u32) {
    let (width, height) = picture.dimensions();
    let radius = radius.min(width / 2).min(height / 2);
    let r = f64::from(radius);
    for y in 0..radius {
        for x in 0..radius {
            let distance = (r - f64::from(x) - 0.5).hypot(r - f64::from(y) - 0.5);
            let coverage = (r - distance + 0.5).clamp(0.0, 1.0);
            if coverage < 1.0 {
                for (x, y) in [(x, y), (width - 1 - x, y), (x, height - 1 - y), (width - 1 - x, height - 1 - y)] {
                    let Rgba([.., alpha]) = picture.get_pixel_mut(x, y);
                    *alpha = (f64::from(*alpha) * coverage).round() as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        RgbaImage::from_fn(width, height, |x, y| Rgba(pixel(x, y)))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    fn settle(images: &mut Images, now: f64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !images.idle() {
            assert!(Instant::now() < deadline, "pictures did not arrive");
            images.poll(now);
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn art(url: &str, blur_hash: &str) -> Artwork {
        Artwork { url: url.into(), blur_hash: blur_hash.into() }
    }

    #[test]
    fn pictures_cover_their_shape_and_have_round_corners() {
        // Red edges fall outside the square cut from the middle.
        let wide = png(60, 20, |x, _| if (20..40).contains(&x) { [0, 255, 0, 255] } else { [255, 0, 0, 255] });
        let picture = render(&wide, Size { width: 40, height: 40, radius: 10, contain: false }).unwrap();
        assert_eq!(picture.dimensions(), (40, 40));
        assert_eq!(picture.get_pixel(20, 20).0, [0, 255, 0, 255]);
        assert_eq!(picture.get_pixel(20, 0).0[3], 255);
        for corner in [(0, 0), (39, 0), (0, 39), (39, 39)] {
            assert_eq!(picture.get_pixel(corner.0, corner.1).0[3], 0);
        }
        assert_eq!(render(&wide, Size::ORIGINAL).unwrap().dimensions(), (60, 20));
        assert!(render(b"not a picture", Size::ORIGINAL).is_none());
    }

    #[test]
    fn logos_keep_their_shape_and_lose_empty_edges() {
        let logo = |color: [u8; 3]| {
            png(100, 60, move |x, y| {
                let inside = (20..80).contains(&x) && (20..40).contains(&y);
                if inside { [color[0], color[1], color[2], 255] } else { [0, 0, 0, 0] }
            })
        };
        let size = Size { width: 120, height: 100, radius: 0, contain: true };
        let picture = render(&logo([250, 250, 250]), size).unwrap();
        assert_eq!(picture.dimensions(), (120, 40));
        assert_eq!(picture.get_pixel(0, 0).0, [250, 250, 250, 255]);
        assert!(render(&logo([10, 10, 10]), size).is_none(), "black on a dark page");
        assert!(render(&png(8, 8, |_, _| [255, 255, 255, 0]), size).is_none(), "nothing to see");
    }

    #[test]
    fn unreadable_logos_are_not_requested_again() {
        let requests = Arc::new(Mutex::new(0));
        let count = requests.clone();
        let mut images = Images::with(Arc::new(move |_| {
            *count.lock().unwrap() += 1;
            Some(png(8, 8, |_, _| [5, 5, 5, 255]))
        }));
        let size = Size { width: 16, height: 16, radius: 0, contain: true };
        for now in [0.0, 60.0, 600.0] {
            images.poll(now);
            assert_eq!(images.get(&art("dark", ""), size), 0);
            settle(&mut images, now);
        }
        assert_eq!(*requests.lock().unwrap(), 1);
    }

    #[test]
    fn placeholder_is_replaced_and_failures_wait_before_retrying() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let mut images = Images::with(Arc::new(move |url| {
            log.lock().unwrap().push(url.to_string());
            (url == "good").then(|| png(8, 8, |_, _| [9, 9, 9, 255]))
        }));
        let size = Size { width: 16, height: 16, radius: 4, contain: false };
        images.begin();
        let good = art("good", "LEHV6nWB2yk8pyo0adR*.7kCMdnj");
        let placeholder = images.get(&good, size);
        assert_ne!(placeholder, 0);
        assert_eq!(images.get(&art("bad", ""), size), 0);
        assert_eq!(images.get(&art("", "LEHV6nWB2yk8pyo0adR*.7kCMdnj"), size), 0);
        settle(&mut images, 0.0);
        let real = images.get(&good, size);
        assert!(real != 0 && real != placeholder);
        assert_eq!(images.picture(real).size().width, 16);
        assert_eq!(images.picture(12345).size().width, 0);

        images.poll(10.0);
        images.get(&art("bad", ""), size);
        assert_eq!(requests.lock().unwrap().len(), 2);
        images.poll(31.0);
        images.get(&art("bad", ""), size);
        settle(&mut images, 31.0);
        assert_eq!(requests.lock().unwrap().iter().filter(|url| *url == "bad").count(), 2);
    }

    #[test]
    fn cache_stays_bounded_without_dropping_what_is_shown() {
        let mut images = Images::with(Arc::new(|_| None));
        images.begin();
        // 4 MB each.
        let large = RgbaImage::new(1024, 1024);
        let shown = images.insert(("shown".into(), Size::ORIGINAL), &large);
        for n in 0..40 {
            images.begin();
            assert_eq!(images.lookup("shown", Size::ORIGINAL), shown);
            images.insert((n.to_string(), Size::ORIGINAL), &large);
            assert!(images.total <= CACHE_BYTES);
        }
        assert_eq!(images.picture(shown).size().width, 1024);
        assert_eq!(images.pictures.len(), 24);
    }

    #[test]
    fn fast_scrub_replaces_stale_previews_and_retries_quickly() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let mut images = Images::with(Arc::new(move |url| {
            log.lock().unwrap().push(url.to_string());
            (url == "sheet9").then(|| png(16, 16, |_, _| [10, 20, 30, 255]))
        }));
        images.begin();
        for n in 0..10 {
            images.get_preview(&format!("sheet{n}"));
        }
        settle(&mut images, 0.0);
        // The latest sheet loaded, and stale skipped sheets are not stuck failed.
        let latest = images.get_preview("sheet9");
        assert_ne!(latest, 0);
        assert!(images.keep(latest));

        // A failed preview sheet retries quickly (after PREVIEW_RETRY_AFTER, not 30s).
        images.poll(0.0);
        images.get_preview("bad-sheet");
        settle(&mut images, 0.0);
        let count_at_1 = requests.lock().unwrap().iter().filter(|u| *u == "bad-sheet").count();
        images.poll(1.0);
        images.get_preview("bad-sheet");
        assert_eq!(requests.lock().unwrap().iter().filter(|u| *u == "bad-sheet").count(), count_at_1);
        images.poll(2.0);
        images.get_preview("bad-sheet");
        settle(&mut images, 2.0);
        assert_eq!(requests.lock().unwrap().iter().filter(|u| *u == "bad-sheet").count(), count_at_1 + 1);
    }
}
