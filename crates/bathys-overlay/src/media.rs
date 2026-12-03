// SPDX-License-Identifier: GPL-2.0-or-later
//! Images (SPEC §6.4, §6.5): every raster image a plugin supplies reaches renderers only
//! re-encoded by hostd's media worker, so this module never decodes plugin bytes from anywhere
//! but hostd: `asset:` paths through `/plugin-assets/<id>/<path>`, `data-sha256:` references and
//! remote URLs through `/media/<id>?u=…`. A raw `data:` URL (never in a delivered tree) draws the
//! placeholder. Decoded images are kept as textures in an LRU cache bounded by bytes.

use std::collections::HashMap;

use bathys_proto::manifest::PluginId;
use bathys_proto::ui::ImageSrc;
use eframe::egui;

use crate::client::{percent_encode, percent_encode_path, Client};

/// Decoded images kept in memory (RGBA bytes).
pub const CACHE_BYTES: usize = 96 * 1024 * 1024;
/// Images larger than this on either side are scaled down before upload.
pub const MAX_SIDE: u32 = 4096;

/// A decoded RGBA image.
#[derive(Debug, Clone)]
pub struct Decoded {
    /// Width, height.
    pub size: [usize; 2],
    /// RGBA8, unmultiplied.
    pub rgba: Vec<u8>,
}

/// Decode PNG, JPEG or WebP bytes (from hostd) with bounded dimensions and memory.
pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let mut reader =
        image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| e.to_string())?;
    let img = if img.width() > MAX_SIDE || img.height() > MAX_SIDE {
        img.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    Ok(Decoded { size: [rgba.width() as usize, rgba.height() as usize], rgba: rgba.into_raw() })
}

/// The hostd path that serves `src` for `plugin`, or `None` (a raw `data:` URL, which must not
/// be decoded without the media worker).
pub fn hostd_path(plugin: &PluginId, src: &ImageSrc) -> Option<String> {
    let id = plugin.as_str();
    match src {
        ImageSrc::Asset(p) => Some(format!("/plugin-assets/{id}/{}", percent_encode_path(p))),
        ImageSrc::DataRef(h) => Some(format!("/media/{id}?u={}", percent_encode(&format!("data-sha256:{h}")))),
        ImageSrc::Remote(u) => Some(format!("/media/{id}?u={}", percent_encode(u))),
        ImageSrc::Data { .. } => None,
    }
}

/// What a widget gets for an image.
#[derive(Debug, Clone)]
pub enum Img {
    /// Not loaded (yet): draw the placeholder.
    Loading,
    /// Failed or not allowed: draw the placeholder with the alt text.
    Failed,
    /// Ready.
    Ready(egui::TextureId, egui::Vec2),
}

enum Entry {
    Pending,
    Failed,
    Ready(egui::TextureHandle, egui::Vec2, usize),
}

struct Slot {
    entry: Entry,
    used: u64,
}

/// The texture cache.
pub struct Media {
    client: Option<Client>,
    slots: HashMap<String, Slot>,
    bytes: usize,
    tick: u64,
}

impl Media {
    /// A cache fetching through `client` (`None`: everything is a placeholder, for tests).
    pub fn new(client: Option<Client>) -> Media {
        Media { client, slots: HashMap::new(), bytes: 0, tick: 0 }
    }

    /// Call once per frame.
    pub fn begin_frame(&mut self) {
        self.tick += 1;
    }

    /// Image `src` of `plugin`; starts the fetch the first time it is asked for (callers ask
    /// only for images within a viewport of being visible, §6.2 `lazy`).
    pub fn image(&mut self, plugin: &PluginId, src: &ImageSrc) -> Img {
        match hostd_path(plugin, src) {
            Some(path) => self.path(&path),
            None => Img::Failed,
        }
    }

    /// An image at a hostd path (consent icon, plugin icons).
    pub fn path(&mut self, path: &str) -> Img {
        let tick = self.tick;
        if let Some(s) = self.slots.get_mut(path) {
            s.used = tick;
            return match &s.entry {
                Entry::Pending => Img::Loading,
                Entry::Failed => Img::Failed,
                Entry::Ready(t, size, _) => Img::Ready(t.id(), *size),
            };
        }
        let Some(client) = &self.client else { return Img::Failed };
        if !path.starts_with('/') {
            return Img::Failed;
        }
        client.fetch(path.to_owned(), path.to_owned());
        self.slots.insert(path.to_owned(), Slot { entry: Entry::Pending, used: tick });
        Img::Loading
    }

    /// A fetch finished.
    pub fn on_image(&mut self, ctx: &egui::Context, key: String, result: Result<Decoded, String>) {
        let entry = match result {
            Ok(d) => {
                let n = d.rgba.len();
                let size = egui::vec2(d.size[0] as f32, d.size[1] as f32);
                let img = egui::ColorImage::from_rgba_unmultiplied(d.size, &d.rgba);
                let tex = ctx.load_texture(format!("img:{key}"), img, egui::TextureOptions::LINEAR);
                self.bytes += n;
                Entry::Ready(tex, size, n)
            }
            Err(e) => {
                tracing::debug!("image {key}: {e}");
                Entry::Failed
            }
        };
        let used = self.tick;
        if let Some(old) = self.slots.insert(key, Slot { entry, used }) {
            if let Entry::Ready(_, _, n) = old.entry {
                self.bytes = self.bytes.saturating_sub(n);
            }
        }
        self.evict();
    }

    fn evict(&mut self) {
        while self.bytes > CACHE_BYTES {
            let victim = self
                .slots
                .iter()
                .filter(|(_, s)| matches!(s.entry, Entry::Ready(..)) && s.used + 2 < self.tick)
                .min_by_key(|(_, s)| s.used)
                .map(|(k, _)| k.clone());
            let Some(k) = victim else { break };
            if let Some(Slot { entry: Entry::Ready(_, _, n), .. }) = self.slots.remove(&k) {
                self.bytes = self.bytes.saturating_sub(n);
            }
        }
    }

    /// Forget failed entries (after a reconnect, hostd may serve them now).
    pub fn retry_failed(&mut self) {
        self.slots.retain(|_, s| !matches!(s.entry, Entry::Failed | Entry::Pending));
    }

    /// Forget `plugin`'s failed remote images: one of its settings changed, and a `when` toggle
    /// that was off may have refused them (§3.2, §6.4).
    pub fn retry_failed_of(&mut self, plugin: &PluginId) {
        let prefix = format!("/media/{}?", plugin.as_str());
        self.slots.retain(|k, s| !(matches!(s.entry, Entry::Failed) && k.starts_with(&prefix)));
    }

    /// Is the image at this hostd path known to have failed (tests)?
    pub fn failed(&self, path: &str) -> bool {
        self.slots.get(path).is_some_and(|s| matches!(s.entry, Entry::Failed))
    }

    /// Bytes of decoded images held.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn decodes_and_scales_down() {
        let d = decode(&png(3, 2)).unwrap();
        assert_eq!(d.size, [3, 2]);
        assert_eq!(&d.rgba[..4], &[10, 20, 30, 255]);
        let d = decode(&png(5000, 10)).unwrap();
        assert!(d.size[0] <= MAX_SIDE as usize);
        assert!(decode(b"not an image").is_err());
        assert!(decode(&png(4, 4)[..20]).is_err(), "truncated");
    }

    #[test]
    fn only_a_plugins_failed_remote_images_are_retried() {
        let ctx = egui::Context::default();
        let mut m = Media::new(None);
        let (a, b) = (PluginId::new("io.example.a").unwrap(), PluginId::new("io.example.b").unwrap());
        let remote = |p: &PluginId| hostd_path(p, &ImageSrc::Remote("https://hasheous.org/x.png".into())).unwrap();
        let asset = hostd_path(&a, &ImageSrc::Asset("assets/missing.png".into())).unwrap();
        for k in [remote(&a), remote(&b), asset.clone()] {
            m.on_image(&ctx, k, Err("404".into()));
        }
        m.retry_failed_of(&a);
        assert!(!m.failed(&remote(&a)), "fetched again on the next draw");
        assert!(m.failed(&remote(&b)) && m.failed(&asset), "other plugins and assets stay failed");
    }

    #[test]
    fn paths_never_expose_raw_data_urls() {
        let id = PluginId::new("io.example.demo").unwrap();
        assert_eq!(
            hostd_path(&id, &ImageSrc::Asset("assets/a b.png".into())).unwrap(),
            "/plugin-assets/io.example.demo/assets/a%20b.png"
        );
        assert_eq!(
            hostd_path(&id, &ImageSrc::Remote("https://cdn.cloudflare.steamstatic.com/x.jpg?a=1".into())).unwrap(),
            "/media/io.example.demo?u=https%3A%2F%2Fcdn.cloudflare.steamstatic.com%2Fx.jpg%3Fa%3D1"
        );
        let h = "a".repeat(64);
        assert_eq!(
            hostd_path(&id, &ImageSrc::DataRef(h.clone())).unwrap(),
            format!("/media/io.example.demo?u=data-sha256%3A{h}")
        );
        assert!(hostd_path(&id, &ImageSrc::Data { mime: bathys_proto::ui::ImageMime::Png, base64: "AAAA".into() })
            .is_none());
    }
}
