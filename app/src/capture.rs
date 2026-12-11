//! Screen capture and JPEG encoding for the host side.

use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, RgbaImage};

pub struct Captured {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

/// Every monitor, as (name, width, height). Used by the settings picker.
pub fn monitors() -> Vec<(String, u32, u32)> {
    match xcap::Monitor::all() {
        Ok(list) => list
            .iter()
            .enumerate()
            .map(|(index, m)| {
                let name = m
                    .name()
                    .ok()
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("Tela {}", index + 1));
                (
                    name,
                    m.width().unwrap_or(0),
                    m.height().unwrap_or(0),
                )
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

fn monitor_at(index: usize) -> Option<xcap::Monitor> {
    let monitors = xcap::Monitor::all().ok()?;
    if let Some(m) = monitors.get(index) {
        return Some(m.clone());
    }
    let primary = monitors.iter().find(|m| m.is_primary().unwrap_or(false));
    primary.or_else(|| monitors.first()).cloned()
}

/// Origin and size of the chosen monitor, in virtual-desktop pixels.
pub fn screen_bounds(monitor: usize) -> Option<(i32, i32, u32, u32)> {
    let m = monitor_at(monitor)?;
    Some((m.x().ok()?, m.y().ok()?, m.width().ok()?, m.height().ok()?))
}

pub fn capture(monitor: usize, max_width: u32, quality: u8) -> Option<Captured> {
    let monitor = monitor_at(monitor)?;
    let image = monitor.capture_image().ok()?;
    encode(image, max_width, quality)
}

fn encode(image: RgbaImage, max_width: u32, quality: u8) -> Option<Captured> {
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (max_width as f32 / width as f32).min(1.0);
    let new_width = ((width as f32 * scale).round() as u32).max(1);
    let new_height = ((height as f32 * scale).round() as u32).max(1);
    let resized = if scale < 1.0 {
        image::imageops::resize(&image, new_width, new_height, FilterType::Triangle)
    } else {
        image
    };
    let rgb = DynamicImage::ImageRgba8(resized).to_rgb8();
    let jpeg_quality = crate::mechanics::jpeg_quality(quality);
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, jpeg_quality);
    encoder
        .encode(rgb.as_raw(), new_width, new_height, ExtendedColorType::Rgb8)
        .ok()?;
    Some(Captured { width: new_width, height: new_height, jpeg })
}
