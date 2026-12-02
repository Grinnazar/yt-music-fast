use std::collections::{HashMap, HashSet};
use std::time::Duration;

use egui::load::SizedTexture;
use egui::{ColorImage, CornerRadius, Image, Rect, TextureHandle, TextureId, TextureOptions, Ui};
use image::imageops::FilterType;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use crate::icons;

/// Strict upper bound on textures resident in GPU VRAM.
pub const MAX_CACHED_TEXTURES: usize = 64;
/// Maximum width/height in pixels before uploading a thumbnail to the GPU.
pub const MAX_THUMB_DIM: u32 = 256;
const MAX_FAILED_CACHE: usize = 256;

struct CacheEntry {
    texture: TextureHandle,
    last_used: u64,
}

/// Async thumbnail fetcher and strictly bounded LRU GPU texture cache.
pub struct ArtCache {
    rt_handle: Handle,
    http: reqwest::Client,
    entries: HashMap<String, CacheEntry>,
    in_flight: HashSet<String>,
    failed: HashSet<String>,
    access_tick: u64,
    tx: mpsc::UnboundedSender<(String, Option<ColorImage>)>,
    rx: mpsc::UnboundedReceiver<(String, Option<ColorImage>)>,
}

impl ArtCache {
    pub fn new(rt_handle: Handle) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("yt-music-fast/0.1")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            rt_handle,
            http,
            entries: HashMap::with_capacity(MAX_CACHED_TEXTURES),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            access_tick: 0,
            tx,
            rx,
        }
    }

    /// Drains completed thumbnail decodes, uploads textures, and enforces the 64-entry LRU cap.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut updated = false;
        while let Ok((url, maybe_img)) = self.rx.try_recv() {
            self.in_flight.remove(&url);
            match maybe_img {
                Some(img) => {
                    self.access_tick = self.access_tick.wrapping_add(1);
                    let handle =
                        ctx.load_texture(format!("art:{url}"), img, TextureOptions::LINEAR);
                    self.entries.insert(
                        url,
                        CacheEntry {
                            texture: handle,
                            last_used: self.access_tick,
                        },
                    );
                    self.evict_if_needed();
                    updated = true;
                }
                None => {
                    if self.failed.len() >= MAX_FAILED_CACHE {
                        self.failed.clear();
                    }
                    self.failed.insert(url);
                }
            }
        }
        updated
    }

    /// Returns a GPU texture ID if already cached, otherwise queues an async fetch/decode.
    pub fn get_or_request(&mut self, url: &str, ctx: &egui::Context) -> Option<TextureId> {
        if url.is_empty() {
            return None;
        }
        if let Some(entry) = self.entries.get_mut(url) {
            self.access_tick = self.access_tick.wrapping_add(1);
            entry.last_used = self.access_tick;
            return Some(entry.texture.id());
        }

        // Local synthetic album art for explicit `--demo-view` screenshots (zero network).
        if let Some(tag) = url.strip_prefix("demo://") {
            let img = generate_demo_cover(tag, 192);
            self.access_tick = self.access_tick.wrapping_add(1);
            let handle = ctx.load_texture(format!("art:{url}"), img, TextureOptions::LINEAR);
            let id = handle.id();
            self.entries.insert(
                url.to_owned(),
                CacheEntry {
                    texture: handle,
                    last_used: self.access_tick,
                },
            );
            self.evict_if_needed();
            return Some(id);
        }

        if self.failed.contains(url) || !self.in_flight.insert(url.to_owned()) {
            return None;
        }

        let url_owned = url.to_owned();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();

        self.rt_handle.spawn(async move {
            let decoded = fetch_and_decode(&http, &url_owned).await;
            let _ = tx.send((url_owned, decoded));
            ctx_clone.request_repaint();
        });

        None
    }

    /// Paints rounded cover art if loaded, or a crisp studio placeholder if pending/unavailable.
    pub fn paint_thumbnail(
        &mut self,
        ui: &Ui,
        rect: Rect,
        url: Option<&str>,
        corner_radius: CornerRadius,
        fallback_seed: &str,
    ) {
        if let Some(tex_id) = url.and_then(|u| self.get_or_request(u, ui.ctx())) {
            Image::from_texture(SizedTexture::new(tex_id, rect.size()))
                .corner_radius(corner_radius)
                .paint_at(ui, rect);
        } else {
            icons::paint_art_placeholder(ui.painter(), rect, corner_radius, fallback_seed);
        }
    }

    pub fn has_in_flight(&self) -> bool {
        !self.in_flight.is_empty()
    }

    fn evict_if_needed(&mut self) {
        while self.entries.len() > MAX_CACHED_TEXTURES {
            let oldest_key = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone());
            if let Some(key) = oldest_key {
                self.entries.remove(&key);
            } else {
                break;
            }
        }
    }
}

async fn fetch_and_decode(http: &reqwest::Client, url: &str) -> Option<ColorImage> {
    let resp = http.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return None;
    }

    tokio::task::spawn_blocking(move || decode_and_downscale(&bytes))
        .await
        .ok()
        .flatten()
}

/// Decodes an image buffer, center-crops to square if needed, and downscales to `<= 256x256`.
pub fn decode_and_downscale(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return None;
    }

    // Center-crop wide YouTube thumbnails (e.g. 16:9) cleanly to square album art.
    let cropped = if w != h {
        let side = w.min(h);
        let x = (w - side) / 2;
        let y = (h - side) / 2;
        img.crop_imm(x, y, side, side)
    } else {
        img
    };

    let resized = if cropped.width() > MAX_THUMB_DIM || cropped.height() > MAX_THUMB_DIM {
        cropped.resize(MAX_THUMB_DIM, MAX_THUMB_DIM, FilterType::Triangle)
    } else {
        cropped
    };

    let rgba = resized.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// Generates sleek procedural studio album cover art for explicit `--demo-view` mode only.
fn generate_demo_cover(tag: &str, size: usize) -> ColorImage {
    let hash = tag
        .bytes()
        .fold(2166136261u32, |acc, b| acc.wrapping_mul(16777619) ^ b as u32);
    let palettes: [([f32; 3], [f32; 3], [f32; 3]); 8] = [
        ([28.0, 18.0, 44.0], [224.0, 52.0, 92.0], [255.0, 138.0, 128.0]),
        ([14.0, 26.0, 46.0], [40.0, 130.0, 210.0], [120.0, 224.0, 240.0]),
        ([24.0, 16.0, 32.0], [164.0, 66.0, 200.0], [255.0, 118.0, 168.0]),
        ([16.0, 34.0, 32.0], [32.0, 168.0, 136.0], [168.0, 240.0, 204.0]),
        ([38.0, 22.0, 18.0], [220.0, 102.0, 48.0], [255.0, 204.0, 118.0]),
        ([22.0, 24.0, 38.0], [92.0, 102.0, 216.0], [190.0, 164.0, 255.0]),
        ([36.0, 14.0, 28.0], [214.0, 44.0, 108.0], [255.0, 180.0, 198.0]),
        ([18.0, 28.0, 22.0], [88.0, 154.0, 74.0], [202.0, 238.0, 148.0]),
    ];
    let (c0, c1, c2) = palettes[(hash as usize) % palettes.len()];
    let style = (hash >> 4) % 3;

    let mut rgba = vec![0u8; size * size * 4];
    let inv = 1.0 / (size as f32);

    for y in 0..size {
        for x in 0..size {
            let u = x as f32 * inv;
            let v = y as f32 * inv;
            let diag = (u * 0.65 + v * 0.85).clamp(0.0, 1.0);

            let mut r = c0[0] * (1.0 - diag) + c1[0] * diag * 0.65;
            let mut g = c0[1] * (1.0 - diag) + c1[1] * diag * 0.65;
            let mut b = c0[2] * (1.0 - diag) + c1[2] * diag * 0.65;

            let dx = u - 0.5;
            let dy = v - 0.5;
            let dist = dx.hypot(dy);

            // Ambient glowing orb
            let orb_dx = u - 0.68;
            let orb_dy = v - 0.34;
            let glow = (1.0 - orb_dx.hypot(orb_dy) * 1.9).clamp(0.0, 1.0).powi(2);
            r += (c2[0] - r) * glow * 0.55;
            g += (c2[1] - g) * glow * 0.55;
            b += (c2[2] - b) * glow * 0.55;

            match style {
                0 => {
                    // Subtle vinyl rings
                    let ring = ((dist * 34.0).sin() * 0.5 + 0.5) * (1.0 - dist * 1.5).clamp(0.0, 1.0);
                    if dist > 0.14 && dist < 0.42 {
                        r += ring * 18.0;
                        g += ring * 18.0;
                        b += ring * 22.0;
                    }
                    if dist < 0.13 {
                        r = c2[0] * 0.85;
                        g = c2[1] * 0.85;
                        b = c2[2] * 0.85;
                    }
                    if dist < 0.035 {
                        r = 16.0;
                        g = 18.0;
                        b = 24.0;
                    }
                }
                1 => {
                    // Studio geometric horizon waves
                    let wave = (u * 7.5 + (hash as f32) * 0.1).sin() * 0.08 + 0.56;
                    if v > wave {
                        let depth = ((v - wave) * 3.0).clamp(0.0, 1.0);
                        r = r * (1.0 - depth * 0.5) + c0[0] * depth * 0.5;
                        g = g * (1.0 - depth * 0.5) + c0[1] * depth * 0.5;
                        b = b * (1.0 - depth * 0.5) + c0[2] * depth * 0.5;
                    }
                    if (v - wave).abs() < 0.012 {
                        r = c2[0];
                        g = c2[1];
                        b = c2[2];
                    }
                }
                _ => {
                    // Minimal diagonal prism band
                    let band = (u + v - 1.0).abs();
                    if band < 0.14 {
                        let k = 1.0 - band / 0.14;
                        r += (c2[0] - r) * k * 0.45;
                        g += (c2[1] - g) * k * 0.45;
                        b += (c2[2] - b) * k * 0.45;
                    }
                }
            }

            let idx = (y * size + x) * 4;
            rgba[idx] = r.clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = 255;
        }
    }

    ColorImage::from_rgba_unmultiplied([size, size], &rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscales_large_non_square_image_to_max_256_square() {
        let img = image::RgbaImage::from_pixel(640, 360, image::Rgba([255, 59, 92, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .expect("encode png");
        let decoded = decode_and_downscale(buf.get_ref()).expect("decode image");
        assert_eq!(decoded.size, [256, 256]);
    }

    #[test]
    fn keeps_small_square_image_dimensions() {
        let img = image::RgbaImage::from_pixel(128, 128, image::Rgba([20, 30, 40, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .expect("encode png");
        let decoded = decode_and_downscale(buf.get_ref()).expect("decode image");
        assert_eq!(decoded.size, [128, 128]);
    }
}
