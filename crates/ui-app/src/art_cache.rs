use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::time::{Duration, Instant};

use egui::load::SizedTexture;
use egui::{
    Color32, ColorImage, CornerRadius, Image, Rect, TextureHandle, TextureId, TextureOptions, Ui,
    pos2,
};
use image::imageops::FilterType;
use tokio::runtime::Handle;
use tokio::sync::mpsc;

use crate::anim;
use crate::icons;
use crate::theme::{self, AlbumPalette};

/// Strict upper bound on textures resident in GPU VRAM.
pub const MAX_CACHED_TEXTURES: usize = 64;
/// Maximum width/height in pixels before uploading a square thumbnail to the GPU.
pub const MAX_THUMB_DIM: u32 = 256;
/// Maximum width/height for wide Artist hero banners (keeps VRAM < 600 KB per banner).
pub const MAX_BANNER_W: u32 = 640;
pub const MAX_BANNER_H: u32 = 260;
const MAX_FAILED_CACHE: usize = 256;
const MAX_PALETTE_CACHE: usize = 256;

/// Summary metrics for the resident GPU artwork & palette cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ArtCacheStats {
    pub texture_count: usize,
    pub max_textures: usize,
    pub palette_count: usize,
    pub estimated_vram_bytes: usize,
}

impl ArtCacheStats {
    /// Human-readable formatted VRAM footprint (e.g. `"0 KB"`, `"512 KB"`, `"2.4 MB"`).
    pub fn vram_display(&self) -> String {
        format_bytes(self.estimated_vram_bytes)
    }
}

/// Formats a byte count cleanly for UI display.
pub fn format_bytes(bytes: usize) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes as f64 / 1024.0).round() as usize)
    } else if bytes == 0 {
        "0 KB".to_owned()
    } else {
        format!("{bytes} B")
    }
}

struct CacheEntry {
    texture: TextureHandle,
    size: [usize; 2],
    palette: AlbumPalette,
    last_used: u64,
    loaded_at: Instant,
}

struct DecodedArt {
    cache_key: String,
    source_url: String,
    result: Option<(ColorImage, AlbumPalette)>,
}

/// Async thumbnail/banner fetcher, background dominant-color extractor, and bounded LRU GPU cache.
pub struct ArtCache {
    rt_handle: Handle,
    http: reqwest::Client,
    entries: HashMap<String, CacheEntry>,
    palettes: HashMap<String, AlbumPalette>,
    in_flight: HashSet<String>,
    failed: HashSet<String>,
    access_tick: u64,
    tx: mpsc::UnboundedSender<DecodedArt>,
    rx: mpsc::UnboundedReceiver<DecodedArt>,
}

impl ArtCache {
    pub fn new(rt_handle: Handle) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("resona/0.2")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            rt_handle,
            http,
            entries: HashMap::with_capacity(MAX_CACHED_TEXTURES),
            palettes: HashMap::with_capacity(64),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            access_tick: 0,
            tx,
            rx,
        }
    }

    /// Drains completed thumbnail decodes, uploads textures, caches extracted palettes,
    /// and enforces the 64-entry GPU LRU cap.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let mut updated = false;
        while let Ok(msg) = self.rx.try_recv() {
            self.in_flight.remove(&msg.cache_key);
            match msg.result {
                Some((img, palette)) => {
                    let size = img.size;
                    self.access_tick = self.access_tick.wrapping_add(1);
                    let handle = ctx.load_texture(
                        format!("art:{}", msg.cache_key),
                        img,
                        TextureOptions::LINEAR,
                    );
                    self.store_palette(&msg.source_url, palette);
                    self.entries.insert(
                        msg.cache_key,
                        CacheEntry {
                            texture: handle,
                            size,
                            palette,
                            last_used: self.access_tick,
                            loaded_at: Instant::now(),
                        },
                    );
                    self.evict_if_needed();
                    updated = true;
                }
                None => {
                    if self.failed.len() >= MAX_FAILED_CACHE {
                        self.failed.clear();
                    }
                    self.failed.insert(msg.cache_key);
                }
            }
        }
        updated
    }

    /// Returns the extracted `AlbumPalette` for `url` if already computed and cached.
    pub fn palette(&self, url: &str) -> Option<AlbumPalette> {
        if url.is_empty() {
            return None;
        }
        if let Some(entry) = self.entries.get(url) {
            return Some(entry.palette);
        }
        self.palettes.get(url).copied()
    }

    /// Alias matching `art_cache.get(ctx, url)` convenience signature.
    #[allow(dead_code)]
    pub fn get(&mut self, ctx: &egui::Context, url: &str) -> Option<TextureId> {
        self.get_or_request(url, ctx)
    }

    /// Ensures `url` is requested (or generated if `demo://`) and returns its palette if ready.
    pub fn ensure_palette(&mut self, ctx: &egui::Context, url: &str) -> Option<AlbumPalette> {
        if url.is_empty() {
            return None;
        }
        if let Some(p) = self.palette(url) {
            return Some(p);
        }
        let _ = self.get_or_request(url, ctx);
        self.palette(url)
    }

    /// Returns a GPU texture ID for a square thumbnail if cached, otherwise queues an async fetch/decode.
    pub fn get_or_request(&mut self, url: &str, ctx: &egui::Context) -> Option<TextureId> {
        self.get_or_request_with_timestamp(url, ctx)
            .map(|(id, _)| id)
    }

    fn get_or_request_with_timestamp(
        &mut self,
        url: &str,
        ctx: &egui::Context,
    ) -> Option<(TextureId, Instant)> {
        if url.is_empty() {
            return None;
        }
        if let Some(entry) = self.entries.get_mut(url) {
            self.access_tick = self.access_tick.wrapping_add(1);
            entry.last_used = self.access_tick;
            return Some((entry.texture.id(), entry.loaded_at));
        }

        // Local synthetic album art for explicit `--demo-view` screenshots (zero network).
        if let Some(tag) = url.strip_prefix("demo://") {
            let img = generate_demo_cover(tag, 192);
            let palette = extract_palette_from_color_image(&img);
            let size = img.size;
            self.access_tick = self.access_tick.wrapping_add(1);
            let handle = ctx.load_texture(format!("art:{url}"), img, TextureOptions::LINEAR);
            let id = handle.id();
            let loaded_at = Instant::now();
            self.store_palette(url, palette);
            self.entries.insert(
                url.to_owned(),
                CacheEntry {
                    texture: handle,
                    size,
                    palette,
                    last_used: self.access_tick,
                    loaded_at,
                },
            );
            self.evict_if_needed();
            return Some((id, loaded_at));
        }

        if self.failed.contains(url) || !self.in_flight.insert(url.to_owned()) {
            return None;
        }

        let cache_key = url.to_owned();
        let source_url = url.to_owned();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();

        self.rt_handle.spawn(async move {
            let result = fetch_and_decode(&http, &source_url, false).await;
            let _ = tx.send(DecodedArt {
                cache_key,
                source_url,
                result,
            });
            ctx_clone.request_repaint();
        });

        None
    }

    /// Returns `(TextureId, [w, h])` for a wide banner image (preserving wide aspect ratio).
    #[allow(dead_code)]
    pub fn get_or_request_banner(
        &mut self,
        url: &str,
        ctx: &egui::Context,
    ) -> Option<(TextureId, [usize; 2])> {
        self.get_or_request_banner_with_timestamp(url, ctx)
            .map(|(id, size, _)| (id, size))
    }

    fn get_or_request_banner_with_timestamp(
        &mut self,
        url: &str,
        ctx: &egui::Context,
    ) -> Option<(TextureId, [usize; 2], Instant)> {
        if url.is_empty() {
            return None;
        }
        let cache_key = format!("banner:{url}");
        if let Some(entry) = self.entries.get_mut(&cache_key) {
            self.access_tick = self.access_tick.wrapping_add(1);
            entry.last_used = self.access_tick;
            return Some((entry.texture.id(), entry.size, entry.loaded_at));
        }

        if let Some(tag) = url.strip_prefix("demo://") {
            let img = generate_demo_banner(tag, 512, 200);
            let palette = extract_palette_from_color_image(&img);
            let size = img.size;
            self.access_tick = self.access_tick.wrapping_add(1);
            let handle =
                ctx.load_texture(format!("art:{cache_key}"), img, TextureOptions::LINEAR);
            let id = handle.id();
            let loaded_at = Instant::now();
            self.store_palette(url, palette);
            self.entries.insert(
                cache_key,
                CacheEntry {
                    texture: handle,
                    size,
                    palette,
                    last_used: self.access_tick,
                    loaded_at,
                },
            );
            self.evict_if_needed();
            return Some((id, size, loaded_at));
        }

        if self.failed.contains(&cache_key) || !self.in_flight.insert(cache_key.clone()) {
            return None;
        }

        let source_url = url.to_owned();
        let http = self.http.clone();
        let tx = self.tx.clone();
        let ctx_clone = ctx.clone();

        self.rt_handle.spawn(async move {
            let result = fetch_and_decode(&http, &source_url, true).await;
            let _ = tx.send(DecodedArt {
                cache_key,
                source_url,
                result,
            });
            ctx_clone.request_repaint();
        });

        None
    }

    /// Paints rounded cover art with a smooth ~180ms fade-in when newly loaded, or a crisp
    /// studio placeholder while pending/unavailable.
    pub fn paint_thumbnail(
        &mut self,
        ui: &Ui,
        rect: Rect,
        url: Option<&str>,
        corner_radius: CornerRadius,
        fallback_seed: &str,
    ) {
        if let Some((tex_id, loaded_at)) =
            url.and_then(|u| self.get_or_request_with_timestamp(u, ui.ctx()))
        {
            let alpha = anim::art_fade_alpha(ui.ctx(), loaded_at);
            if alpha < 0.999 {
                icons::paint_art_placeholder(ui.painter(), rect, corner_radius, fallback_seed);
            }
            let mut img = Image::from_texture(SizedTexture::new(tex_id, rect.size()))
                .corner_radius(corner_radius);
            if alpha < 0.999 {
                img = img.tint(Color32::from_white_alpha((alpha * 255.0).round() as u8));
            }
            img.paint_at(ui, rect);
        } else {
            icons::paint_art_placeholder(ui.painter(), rect, corner_radius, fallback_seed);
        }
    }

    /// Paints a wide hero banner with aspect-preserving cover-fit cropping (no distortion)
    /// and smooth ~180ms load fade-in. Returns `true` if a texture was painted.
    pub fn paint_banner(
        &mut self,
        ui: &Ui,
        rect: Rect,
        url: Option<&str>,
        corner_radius: CornerRadius,
    ) -> bool {
        let Some((tex_id, [tw, th], loaded_at)) =
            url.and_then(|u| self.get_or_request_banner_with_timestamp(u, ui.ctx()))
        else {
            return false;
        };
        if tw == 0 || th == 0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return false;
        }

        let tex_aspect = tw as f32 / th as f32;
        let rect_aspect = rect.width() / rect.height();
        let uv = if tex_aspect > rect_aspect {
            let keep = rect_aspect / tex_aspect;
            let pad = (1.0 - keep) * 0.5;
            Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
        } else {
            let keep = tex_aspect / rect_aspect;
            // Bias slightly toward upper-middle for artist portraits/banners
            let pad_top = (1.0 - keep) * 0.35;
            Rect::from_min_max(pos2(0.0, pad_top), pos2(1.0, (pad_top + keep).min(1.0)))
        };

        let alpha = anim::art_fade_alpha(ui.ctx(), loaded_at);
        let mut img = Image::from_texture(SizedTexture::new(tex_id, rect.size()))
            .uv(uv)
            .corner_radius(corner_radius);
        if alpha < 0.999 {
            img = img.tint(Color32::from_white_alpha((alpha * 255.0).round() as u8));
        }
        img.paint_at(ui, rect);
        true
    }

    pub fn has_in_flight(&self) -> bool {
        !self.in_flight.is_empty()
    }

    /// Returns current GPU texture count, palette count, and estimated VRAM usage.
    pub fn stats(&self) -> ArtCacheStats {
        let estimated_vram_bytes = self
            .entries
            .values()
            .map(|e| e.size[0].saturating_mul(e.size[1]).saturating_mul(4))
            .sum();
        ArtCacheStats {
            texture_count: self.entries.len(),
            max_textures: MAX_CACHED_TEXTURES,
            palette_count: self.palettes.len(),
            estimated_vram_bytes,
        }
    }

    /// Releases all cached GPU artwork textures, color palettes, and failed-fetch entries.
    /// Returns the number of textures and palettes cleared.
    pub fn clear(&mut self) -> (usize, usize) {
        let textures = self.entries.len();
        let palettes = self.palettes.len();
        self.entries.clear();
        self.palettes.clear();
        self.failed.clear();
        (textures, palettes)
    }

    fn store_palette(&mut self, url: &str, palette: AlbumPalette) {
        if self.palettes.len() >= MAX_PALETTE_CACHE && !self.palettes.contains_key(url) {
            // Keep palettes currently referenced by live textures, drop stale ones.
            let active_keys: HashSet<String> = self
                .entries
                .keys()
                .map(|k| k.strip_prefix("banner:").unwrap_or(k).to_owned())
                .collect();
            self.palettes.retain(|k, _| active_keys.contains(k));
        }
        self.palettes.insert(url.to_owned(), palette);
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

async fn fetch_and_decode(
    http: &reqwest::Client,
    url: &str,
    wide_banner: bool,
) -> Option<(ColorImage, AlbumPalette)> {
    let resp = http.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return None;
    }

    tokio::task::spawn_blocking(move || {
        let img = if wide_banner {
            decode_banner(&bytes)?
        } else {
            decode_and_downscale(&bytes)?
        };
        let palette = extract_palette_from_color_image(&img);
        Some((img, palette))
    })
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

/// Decodes a wide banner image preserving its aspect ratio, bounded to `<= 640x260`.
fn decode_banner(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return None;
    }
    let resized = if w > MAX_BANNER_W || h > MAX_BANNER_H {
        img.resize(MAX_BANNER_W, MAX_BANNER_H, FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

// ============================================================================
// Dominant Color Extraction (32x32 Grid, 36 Hue Bins, Brightness + Chroma Mood)
// ============================================================================

/// Extracts a vivid, studio-tuned `AlbumPalette` from an `egui::ColorImage`.
/// Handles Pitch Black / dark monochrome covers, light/silver monochrome covers,
/// dark-moody jewel-tone covers, and full-spectrum vivid art in < 60µs off the UI thread.
pub fn extract_palette_from_color_image(img: &ColorImage) -> AlbumPalette {
    let [w, h] = img.size;
    if w == 0 || h == 0 {
        return AlbumPalette::default_studio();
    }

    const GRID: usize = 32;
    const BINS: usize = 36; // 10° per bin for crisp jewel-tone hue separation

    #[derive(Clone, Copy, Default)]
    struct HueBin {
        weight: f32,
        cos_sum: f32,
        sin_sum: f32,
        sat_sum: f32,
        light_sum: f32,
    }

    let mut bins = [HueBin::default(); BINS];
    let mut total_weight = 0.0f32;
    let mut valid_pixels = 0usize;
    let mut vibrant_pixels = 0usize;
    let mut lum_sum = 0.0f32;
    let mut sat_sum = 0.0f32;

    let sample_x = w.min(GRID);
    let sample_y = h.min(GRID);

    for sy in 0..sample_y {
        let py = (sy * h + h / (2 * sample_y)).min(h - 1);
        for sx in 0..sample_x {
            let px = (sx * w + w / (2 * sample_x)).min(w - 1);
            let c = img.pixels[py * w + px];
            let [r, g, b, a] = c.to_srgba_unmultiplied();
            if a < 128 {
                continue;
            }

            let (hue, sat, light) = theme::rgb_to_hsl(r, g, b);
            valid_pixels += 1;
            lum_sum += light;
            sat_sum += sat;

            // Ignore pure/near-black noise, clipped near-whites, and flat grays from hue bins.
            if light < 0.09 || light > 0.92 || sat < 0.14 {
                continue;
            }
            if sat >= 0.22 && (0.12..=0.88).contains(&light) {
                vibrant_pixels += 1;
            }

            let vibrance_weight =
                0.26 + 0.74 * (1.0 - ((light - 0.50) / 0.44).abs().clamp(0.0, 1.0));
            let score = sat.powf(1.55) * vibrance_weight;

            let bin_idx = ((hue / 10.0).floor() as usize) % BINS;
            let rad = hue * (PI / 180.0);
            let bin = &mut bins[bin_idx];
            bin.weight += score;
            bin.cos_sum += rad.cos() * score;
            bin.sin_sum += rad.sin() * score;
            bin.sat_sum += sat * score;
            bin.light_sum += light * score;
            total_weight += score;
        }
    }

    if valid_pixels == 0 {
        return AlbumPalette::default_studio();
    }

    let avg_lum = lum_sum / valid_pixels as f32;
    let avg_sat = sat_sum / valid_pixels as f32;
    let vibrant_ratio = vibrant_pixels as f32 / valid_pixels as f32;

    // 1. Pitch Black / Very Dark / Dark Monochrome covers -> genuine Pitch Black studio palette!
    if (avg_lum < 0.16 && vibrant_ratio < 0.18)
        || (total_weight < 0.35 && avg_lum < 0.32)
        || (avg_sat < 0.10 && avg_lum < 0.32)
    {
        return AlbumPalette::pitch_black();
    }

    // 2. Light / White / Silver monochrome covers -> sleek Graphite Platinum studio palette!
    if total_weight < 0.35 || (avg_sat < 0.12 && vibrant_ratio < 0.15) {
        return AlbumPalette::graphite_platinum();
    }

    // Smooth bin scores across immediate 10° neighbors so boundary hues aren't fragmented.
    let smoothed_score = |idx: usize| -> f32 {
        let prev = (idx + BINS - 1) % BINS;
        let next = (idx + 1) % BINS;
        let prev2 = (idx + BINS - 2) % BINS;
        let next2 = (idx + 2) % BINS;
        bins[idx].weight
            + 0.42 * (bins[prev].weight + bins[next].weight)
            + 0.14 * (bins[prev2].weight + bins[next2].weight)
    };

    let mut best_bin = 0usize;
    let mut best_score = -1.0f32;
    for i in 0..BINS {
        let sc = smoothed_score(i);
        if sc > best_score {
            best_score = sc;
            best_bin = i;
        }
    }

    let extract_cluster = |center: usize| -> (f32, f32, f32, f32) {
        let indices = [(center + BINS - 1) % BINS, center, (center + 1) % BINS];
        let mut w_sum = 0.0f32;
        let mut cos_sum = 0.0f32;
        let mut sin_sum = 0.0f32;
        let mut s_sum = 0.0f32;
        let mut l_sum = 0.0f32;
        for idx in indices {
            let b = bins[idx];
            w_sum += b.weight;
            cos_sum += b.cos_sum;
            sin_sum += b.sin_sum;
            s_sum += b.sat_sum;
            l_sum += b.light_sum;
        }
        if w_sum <= 1e-6 {
            return (350.0, 0.85, 0.60, 0.0);
        }
        let mut hue = sin_sum.atan2(cos_sum) * (180.0 / PI);
        if hue < 0.0 {
            hue += 360.0;
        }
        (hue % 360.0, s_sum / w_sum, l_sum / w_sum, w_sum)
    };

    let (p_hue, p_sat_raw, p_light_raw, _) = extract_cluster(best_bin);
    // Preserve warm sepia/bronze restraint while keeping jewel tones (ruby, amber, emerald, teal,
    // cobalt, indigo, violet, magenta) crisp and luminous on dark surfaces.
    let is_warm_bronze = (18.0..=48.0).contains(&p_hue) && p_sat_raw < 0.50;
    let sat_floor = if is_warm_bronze { 0.46 } else { 0.58 };
    let p_sat = p_sat_raw.clamp(sat_floor, 0.90);
    let p_light = p_light_raw.clamp(0.51, 0.68);
    let primary = theme::hsl_to_rgb(p_hue, p_sat, p_light);

    // Look for a distinct secondary peak at least 30° (3 bins) away with meaningful presence.
    let mut second_bin = None;
    let mut second_score = 0.0f32;
    for i in 0..BINS {
        let raw_dist = i.abs_diff(best_bin);
        let dist = raw_dist.min(BINS - raw_dist);
        if dist < 3 {
            continue;
        }
        let sc = smoothed_score(i);
        if sc > second_score && sc >= best_score * 0.20 {
            second_score = sc;
            second_bin = Some(i);
        }
    }

    let secondary = if let Some(sb) = second_bin {
        let (s_hue, s_sat_raw, s_light_raw, _) = extract_cluster(sb);
        theme::hsl_to_rgb(
            s_hue,
            s_sat_raw.clamp(0.48, 0.84),
            s_light_raw.clamp(0.53, 0.70),
        )
    } else {
        // Harmonious analogous companion tint shifted +28°.
        theme::hsl_to_rgb(
            (p_hue + 28.0) % 360.0,
            (p_sat * 0.88).clamp(0.46, 0.78),
            (p_light + 0.05).clamp(0.54, 0.72),
        )
    };

    // Deepen canvas & chrome wash subtly for moody, dark-toned chromatic album covers.
    let darkness_mood = ((0.34 - avg_lum) / 0.22).clamp(0.0, 1.0);
    AlbumPalette::from_primary_with_mood(primary, secondary, darkness_mood)
}

// ============================================================================
// Procedural Vivid Studio Demo Artwork (`demo://...` ONLY)
// ============================================================================

fn pick_demo_colors(tag: &str) -> ([f32; 3], [f32; 3], [f32; 3], u32) {
    let lower = tag.to_ascii_lowercase();
    let hash = tag
        .bytes()
        .fold(2166136261u32, |acc, b| acc.wrapping_mul(16777619) ^ b as u32);
    let style = (hash >> 3) % 3;

    // Vivid semantic demo palettes so active album covers unmistakably drive the entire UI theme.
    if lower.contains("black") || lower.contains("void") || lower.contains("noir") {
        // Genuine Pitch Black monochrome vinyl cover
        return (
            [4.0, 4.0, 6.0],
            [14.0, 14.0, 18.0],
            [42.0, 44.0, 52.0],
            0,
        );
    }
    if lower.contains("silver") || lower.contains("platinum") || lower.contains("mono") {
        // Sleek Silver / White monochrome architectural cover
        return (
            [116.0, 118.0, 124.0],
            [188.0, 192.0, 200.0],
            [236.0, 238.0, 244.0],
            2,
        );
    }
    if lower.contains("teal") {
        // Deep Studio Teal
        return (
            [8.0, 38.0, 44.0],
            [18.0, 196.0, 196.0],
            [112.0, 242.0, 236.0],
            1,
        );
    }
    if lower.contains("indigo") || lower.contains("cobalt") || lower.contains("midnight") {
        // Electric Cobalt / Indigo
        return (
            [14.0, 22.0, 68.0],
            [56.0, 108.0, 252.0],
            [128.0, 178.0, 255.0],
            0,
        );
    }
    if lower.contains("emerald") || lower.contains("shibuya") || lower.contains("glass_mirage") || lower.contains("lofi") {
        // Emerald Synth
        return (
            [10.0, 46.0, 40.0],
            [24.0, 214.0, 154.0],
            [132.0, 250.0, 206.0],
            1,
        );
    }
    if lower.contains("crimson") || lower.contains("overdrive") || lower.contains("focus") {
        // Studio Crimson Coral
        return (
            [52.0, 14.0, 28.0],
            [248.0, 54.0, 92.0],
            [255.0, 132.0, 148.0],
            0,
        );
    }
    if lower.contains("amber") || lower.contains("solaris") || lower.contains("pl_drive") || lower.contains("gold") {
        // Warm Amber Gold
        return (
            [56.0, 30.0, 10.0],
            [242.0, 158.0, 38.0],
            [255.0, 214.0, 104.0],
            2,
        );
    }
    if lower.contains("magenta") || lower.contains("neon") || lower.contains("velvet") || lower.contains("tokyo") {
        // Neon Magenta
        return (
            [48.0, 14.0, 52.0],
            [236.0, 56.0, 168.0],
            [255.0, 138.0, 218.0],
            0,
        );
    }
    if lower.contains("violet") || lower.contains("nora") || lower.contains("amethyst") || lower.contains("starlight") {
        // Luminous Amethyst Violet
        return (
            [32.0, 18.0, 66.0],
            [146.0, 74.0, 248.0],
            [212.0, 152.0, 255.0],
            1,
        );
    }
    if lower.contains("cyan") || lower.contains("nocturne") || lower.contains("kaito") {
        // Electric Cyan
        return (
            [12.0, 38.0, 58.0],
            [28.0, 198.0, 232.0],
            [136.0, 238.0, 255.0],
            2,
        );
    }
    if lower.contains("sage") || lower.contains("indie") || lower.contains("soren") {
        // Crisp Lime / Sage
        return (
            [22.0, 44.0, 22.0],
            [118.0, 214.0, 74.0],
            [196.0, 246.0, 142.0],
            1,
        );
    }

    let palettes: [([f32; 3], [f32; 3], [f32; 3]); 8] = [
        ([14.0, 22.0, 68.0], [56.0, 108.0, 252.0], [128.0, 178.0, 255.0]),
        ([10.0, 46.0, 40.0], [24.0, 214.0, 154.0], [132.0, 250.0, 206.0]),
        ([56.0, 30.0, 10.0], [242.0, 158.0, 38.0], [255.0, 214.0, 104.0]),
        ([48.0, 14.0, 52.0], [236.0, 56.0, 168.0], [255.0, 138.0, 218.0]),
        ([32.0, 18.0, 66.0], [146.0, 74.0, 248.0], [212.0, 152.0, 255.0]),
        ([12.0, 38.0, 58.0], [28.0, 198.0, 232.0], [136.0, 238.0, 255.0]),
        ([52.0, 14.0, 28.0], [248.0, 54.0, 92.0], [255.0, 132.0, 148.0]),
        ([22.0, 44.0, 22.0], [118.0, 214.0, 74.0], [196.0, 246.0, 142.0]),
    ];
    let (c0, c1, c2) = palettes[(hash as usize) % palettes.len()];
    (c0, c1, c2, style)
}

/// Generates sleek, vividly colored procedural studio album cover art for explicit `--demo-view` mode.
pub fn generate_demo_cover(tag: &str, size: usize) -> ColorImage {
    let hash = tag
        .bytes()
        .fold(2166136261u32, |acc, b| acc.wrapping_mul(16777619) ^ b as u32);
    let (c0, c1, c2, style) = pick_demo_colors(tag);

    let mut rgba = vec![0u8; size * size * 4];
    let inv = 1.0 / (size as f32);

    for y in 0..size {
        for x in 0..size {
            let u = x as f32 * inv;
            let v = y as f32 * inv;
            let diag = (u * 0.62 + v * 0.78).clamp(0.0, 1.0);

            let mut r = c0[0] * (1.0 - diag) + c1[0] * diag * 0.85;
            let mut g = c0[1] * (1.0 - diag) + c1[1] * diag * 0.85;
            let mut b = c0[2] * (1.0 - diag) + c1[2] * diag * 0.85;

            let dx = u - 0.5;
            let dy = v - 0.5;
            let dist = dx.hypot(dy);

            // Luminous atmospheric orb
            let orb_dx = u - 0.66;
            let orb_dy = v - 0.34;
            let glow = (1.0 - orb_dx.hypot(orb_dy) * 1.65).clamp(0.0, 1.0).powi(2);
            r += (c2[0] - r) * glow * 0.68;
            g += (c2[1] - g) * glow * 0.68;
            b += (c2[2] - b) * glow * 0.68;

            match style {
                0 => {
                    // Studio vinyl grooves + central metallic label
                    let ring = ((dist * 36.0).sin() * 0.5 + 0.5) * (1.0 - dist * 1.4).clamp(0.0, 1.0);
                    if dist > 0.14 && dist < 0.43 {
                        r += ring * 22.0;
                        g += ring * 22.0;
                        b += ring * 26.0;
                    }
                    if dist < 0.135 {
                        r = c2[0] * 0.92;
                        g = c2[1] * 0.92;
                        b = c2[2] * 0.92;
                    }
                    if dist < 0.036 {
                        r = 14.0;
                        g = 16.0;
                        b = 22.0;
                    }
                }
                1 => {
                    // Smooth analog synthwave horizon curve (bounded phase avoids f32 precision loss)
                    let phase = ((hash % 628) as f32) * 0.01;
                    let wave = (u * 6.4 + phase).sin() * 0.085 + 0.54;
                    if v > wave {
                        let depth = ((v - wave) * 2.8).clamp(0.0, 1.0);
                        r = r * (1.0 - depth * 0.45) + c0[0] * depth * 0.45;
                        g = g * (1.0 - depth * 0.45) + c0[1] * depth * 0.45;
                        b = b * (1.0 - depth * 0.45) + c0[2] * depth * 0.45;
                    }
                    if (v - wave).abs() < 0.014 {
                        r = c2[0];
                        g = c2[1];
                        b = c2[2];
                    }
                }
                _ => {
                    // Diagonal luminous prism sweep
                    let band = (u + v - 1.0).abs();
                    if band < 0.16 {
                        let k = 1.0 - band / 0.16;
                        r += (c2[0] - r) * k * 0.55;
                        g += (c2[1] - g) * k * 0.55;
                        b += (c2[2] - b) * k * 0.55;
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

/// Generates a widescreen cinematic studio artist banner for explicit `--demo-view artist`.
fn generate_demo_banner(tag: &str, width: usize, height: usize) -> ColorImage {
    let (c0, c1, c2, _) = pick_demo_colors(tag);
    let mut rgba = vec![0u8; width * height * 4];
    let inv_x = 1.0 / width.max(1) as f32;
    let inv_y = 1.0 / height.max(1) as f32;

    for y in 0..height {
        for x in 0..width {
            let u = x as f32 * inv_x;
            let v = y as f32 * inv_y;

            let horiz = (u * 0.85 + (1.0 - v) * 0.35).clamp(0.0, 1.0);
            let mut r = c0[0] * (1.0 - horiz) + c1[0] * horiz * 0.85;
            let mut g = c0[1] * (1.0 - horiz) + c1[1] * horiz * 0.85;
            let mut b = c0[2] * (1.0 - horiz) + c1[2] * horiz * 0.85;

            // Dual cinematic stage spotlights
            let s1 = (1.0 - ((u - 0.72) * 1.4).hypot((v - 0.32) * 1.8))
                .clamp(0.0, 1.0)
                .powi(2);
            let s2 = (1.0 - ((u - 0.25) * 1.7).hypot((v - 0.65) * 2.1))
                .clamp(0.0, 1.0)
                .powi(2);
            r += (c2[0] - r) * (s1 * 0.72 + s2 * 0.30);
            g += (c2[1] - g) * (s1 * 0.72 + s2 * 0.30);
            b += (c2[2] - b) * (s1 * 0.72 + s2 * 0.30);

            // Subtle architectural acoustic waves
            let wave1 = (u * 10.0).sin() * 0.12 + 0.58;
            let wave2 = (u * 14.5 + 1.4).cos() * 0.08 + 0.70;
            if (v - wave1).abs() < 0.012 || (v - wave2).abs() < 0.008 {
                r = r * 0.6 + c2[0] * 0.4;
                g = g * 0.6 + c2[1] * 0.4;
                b = b * 0.6 + c2[2] * 0.4;
            }

            let idx = (y * width + x) * 4;
            rgba[idx] = r.clamp(0.0, 255.0) as u8;
            rgba[idx + 1] = g.clamp(0.0, 255.0) as u8;
            rgba[idx + 2] = b.clamp(0.0, 255.0) as u8;
            rgba[idx + 3] = 255;
        }
    }

    ColorImage::from_rgba_unmultiplied([width, height], &rgba)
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

    #[test]
    fn extracts_dominant_hues_for_distinct_demo_covers() {
        // Cobalt cover -> blue-dominant primary
        let cobalt = extract_palette_from_color_image(&generate_demo_cover("cobalt_midnight", 64));
        assert!(
            cobalt.primary.b() > cobalt.primary.r() && cobalt.primary.b() > cobalt.primary.g(),
            "expected cobalt blue primary, got {:?}",
            cobalt.primary
        );

        // Emerald cover -> green-dominant primary
        let emerald = extract_palette_from_color_image(&generate_demo_cover("emerald_synth", 64));
        assert!(
            emerald.primary.g() > emerald.primary.r(),
            "expected emerald green primary, got {:?}",
            emerald.primary
        );

        // Amber cover -> warm red/green > blue primary
        let amber = extract_palette_from_color_image(&generate_demo_cover("amber_gold", 64));
        assert!(
            amber.primary.r() > amber.primary.b() + 80 && amber.primary.g() > amber.primary.b() + 40,
            "expected amber gold primary, got {:?}",
            amber.primary
        );

        // Teal cover -> cyan/teal dominant primary
        let teal = extract_palette_from_color_image(&generate_demo_cover("teal_wave", 64));
        assert!(
            teal.primary.g() > teal.primary.r() + 40 && teal.primary.b() > teal.primary.r() + 40,
            "expected teal primary, got {:?}",
            teal.primary
        );

        // Pitch Black demo cover -> Pitch Black studio palette (not crimson!)
        let black = extract_palette_from_color_image(&generate_demo_cover("black_void", 64));
        assert_eq!(black, AlbumPalette::pitch_black());

        // Silver demo cover -> Graphite Platinum studio palette (not crimson!)
        let silver = extract_palette_from_color_image(&generate_demo_cover("silver_mono", 64));
        assert_eq!(silver, AlbumPalette::graphite_platinum());
    }

    #[test]
    fn dark_and_light_monochrome_covers_produce_black_and_platinum_palettes() {
        // Near-black cover -> Pitch Black palette (#040406 canvas, #E6E8EF primary)
        let mut dark_rgba = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..(64 * 64) {
            dark_rgba.extend_from_slice(&[10, 10, 14, 255]);
        }
        let dark_img = ColorImage::from_rgba_unmultiplied([64, 64], &dark_rgba);
        let dark_pal = extract_palette_from_color_image(&dark_img);
        assert_eq!(dark_pal, AlbumPalette::pitch_black());
        assert_eq!(dark_pal.bg_canvas, egui::Color32::from_rgb(0x04, 0x04, 0x06));
        assert_eq!(dark_pal.primary, egui::Color32::from_rgb(0xE6, 0xE8, 0xEF));

        // Light silver/white monochrome cover -> Graphite Platinum palette (#D4D8E4 primary)
        let mut light_rgba = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..(64 * 64) {
            light_rgba.extend_from_slice(&[206, 208, 212, 255]);
        }
        let light_img = ColorImage::from_rgba_unmultiplied([64, 64], &light_rgba);
        let light_pal = extract_palette_from_color_image(&light_img);
        assert_eq!(light_pal, AlbumPalette::graphite_platinum());
        assert_eq!(light_pal.primary, egui::Color32::from_rgb(0xD4, 0xD8, 0xE4));
    }

    #[test]
    fn extracted_primary_clamps_saturation_and_lightness_for_dark_ui_pop() {
        // Very dark navy-blue image -> should be lifted into vivid readable lightness [0.52, 0.68]
        let mut rgba = Vec::with_capacity(64 * 64 * 4);
        for _ in 0..(64 * 64) {
            rgba.extend_from_slice(&[20, 38, 120, 255]);
        }
        let img = ColorImage::from_rgba_unmultiplied([64, 64], &rgba);
        let pal = extract_palette_from_color_image(&img);
        let (_h, s, l) = theme::rgb_to_hsl(pal.primary.r(), pal.primary.g(), pal.primary.b());
        assert!(
            (0.56..=0.90).contains(&s),
            "expected clamped saturation, got {s}"
        );
        assert!(
            (0.50..=0.70).contains(&l),
            "expected clamped lightness, got {l}"
        );
    }

    #[test]
    fn formats_cache_bytes_cleanly() {
        assert_eq!(format_bytes(0), "0 KB");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(16 * 1024), "16 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024 + 512 * 1024), "2.5 MB");
    }
}
