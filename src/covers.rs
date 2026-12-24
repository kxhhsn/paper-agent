//! Album covers, decoded and scaled once for the panel.

use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use image::imageops::{self, FilterType};
use image::{DynamicImage, GrayImage, ImageReader, Luma};
use parking_lot::Mutex;
use tokio::sync::OnceCell;

use crate::audio::decode::embedded_picture;
use crate::render::canvas::Gray;

const KEEP: usize = 24;
const MAX_FILE: u64 = 16 * 1024 * 1024;

/// Where a picture comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// A music file: its embedded picture or one beside it.
    Track(PathBuf),
    /// A downloaded picture.
    Picture(PathBuf),
}

type Key = (Source, u64, i32, i32);
type Slot = Arc<OnceCell<Option<Arc<Gray>>>>;

/// A picture as it was stored, for the control page.
pub fn original(source: &Source) -> Option<Vec<u8>> {
    match source {
        Source::Picture(path) => fs::read(path).ok(),
        Source::Track(path) => embedded_picture(path).or_else(|| beside(path).find_map(|p| fs::read(p).ok())),
    }
}

/// Files that may hold the cover of a song without a picture inside.
fn beside(path: &Path) -> impl Iterator<Item = PathBuf> {
    let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
    [
        path.with_extension("jpg"),
        path.with_extension("png"),
        folder.join("cover.jpg"),
        folder.join("cover.png"),
        folder.join("folder.jpg"),
    ]
    .into_iter()
}

#[derive(Default)]
pub struct Covers(Mutex<(HashMap<Key, Slot>, Vec<Key>)>);

impl Covers {
    /// The picture filling `w`×`h`, or `None` when there is none.
    pub async fn get(&self, source: &Source, w: i32, h: i32) -> Option<Arc<Gray>> {
        let path = match source {
            Source::Track(path) | Source::Picture(path) => path,
        };
        // A replaced file is a different picture.
        let changed = fs::metadata(path).and_then(|m| m.modified()).ok()?;
        let changed = changed.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let key = (source.clone(), changed, w, h);
        let slot = {
            let (slots, order) = &mut *self.0.lock();
            if !slots.contains_key(&key) {
                if order.len() >= KEEP {
                    slots.remove(&order.remove(0));
                }
                order.push(key.clone());
            }
            slots.entry(key).or_default().clone()
        };
        let source = source.clone();
        let load = || async move {
            tokio::task::spawn_blocking(move || load(&source, w as u32, h as u32).map(Arc::new)).await.unwrap_or(None)
        };
        slot.get_or_init(load).await.clone()
    }
}

fn load(source: &Source, w: u32, h: u32) -> Option<Gray> {
    let picture = match source {
        Source::Picture(path) => read_picture(path)?,
        Source::Track(path) => match embedded_picture(path).and_then(|data| decode(&data)) {
            Some(picture) => picture,
            None => beside(path).find_map(|p| read_picture(&p))?,
        },
    };
    Some(fill(&grey(picture), w, h))
}

fn read_picture(path: &Path) -> Option<DynamicImage> {
    if fs::metadata(path).ok()?.len() > MAX_FILE {
        return None;
    }
    decode(&fs::read(path).ok()?)
}

fn decode(data: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

/// Brightness as seen on white paper.
fn grey(picture: DynamicImage) -> GrayImage {
    if !picture.color().has_alpha() {
        return picture.into_luma8();
    }
    let picture = picture.into_luma_alpha8();
    GrayImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [value, alpha] = picture.get_pixel(x, y).0;
        Luma([((value as u32 * alpha as u32 + 255 * (255 - alpha as u32) + 127) / 255) as u8])
    })
}

/// Cut the centre to the target's shape and scale it.
fn fill(picture: &GrayImage, w: u32, h: u32) -> Gray {
    let (pw, ph) = picture.dimensions();
    let scale = f64::max(w as f64 / pw as f64, h as f64 / ph as f64);
    let (cw, ch) = (((w as f64 / scale).round() as u32).clamp(1, pw), ((h as f64 / scale).round() as u32).clamp(1, ph));
    let part = imageops::crop_imm(picture, (pw - cw) / 2, (ph - ch) / 2, cw, ch);
    let scaled = imageops::resize(&*part, w, h, FilterType::Lanczos3);
    Gray { w: w as usize, h: h as usize, px: scaled.into_raw() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};

    #[test]
    fn pictures_fill_the_area_without_distortion() {
        // Left and right thirds are black, the middle is white.
        let wide = GrayImage::from_fn(300, 100, |x, _| Luma([if (100..200).contains(&x) { 255 } else { 0 }]));
        let g = fill(&wide, 50, 50);
        assert_eq!((g.w, g.h), (50, 50));
        assert!(g.px.iter().all(|p| *p > 200));
    }

    #[test]
    fn transparency_becomes_white() {
        let clear = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 0]));
        assert!(grey(DynamicImage::ImageRgba8(clear)).pixels().all(|p| p.0[0] == 255));
    }

    #[tokio::test]
    async fn sidecar_pictures_are_found_and_cached() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("a.mp3");
        fs::write(&track, b"not music").unwrap();
        let covers = Covers::default();
        let source = Source::Track(track.clone());
        assert!(covers.get(&source, 20, 20).await.is_none());
        let picture = GrayImage::from_pixel(40, 40, Luma([90]));
        picture.save_with_format(dir.path().join("cover.png"), ImageFormat::Png).unwrap();
        let other = dir.path().join("b.mp3");
        fs::write(&other, b"x").unwrap();
        let source = Source::Track(other);
        let first = covers.get(&source, 20, 20).await.unwrap();
        assert!(first.px.iter().all(|p| (88..=92).contains(p)));
        assert!(Arc::ptr_eq(&first, &covers.get(&source, 20, 20).await.unwrap()));
    }
}
