//! チャンネル独自の絵文字の画像。取るのは読み取りのスレッドで、絵文字ごとに1回だけ。
//! 取れた絵は一辺 128px まで縮めて持ち、描くときに字の大きさに合わせる。
//! 取れなかった物は、文の中の `[名前]` のまま出る。
use crate::draw::Image;
use image::{imageops::FilterType, RgbaImage};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// 持っておく絵の数。超えたら古い物から捨てる。
const MAX_CACHE: usize = 300;
/// 持つ絵の一辺の上限（ピクセル）。これより大きい絵は縮める。
const MAX_SIDE: u32 = 128;
/// 取ってくる絵の大きさの上限（バイト）。
const MAX_BYTES: u64 = 1 << 20;

/// 新しく絵が取れるたびに増える。描き直しの合図に使う。
pub static VERSION: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct Cache {
    /// None は取れなかった印（もう取りにいかない）
    map: HashMap<String, Option<RgbaImage>>,
    order: VecDeque<String>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut guard: MutexGuard<'_, Option<Cache>> = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Cache::default))
}

/// 取りにいってよい場所か（https で、Google の画像のサーバー）。知らない場所には行かない。
fn trusted(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    const HOSTS: [&str; 3] = [".ggpht.com", ".googleusercontent.com", ".gstatic.com"];
    !host.contains(['@', ':']) && HOSTS.iter().any(|h| host.ends_with(h))
}

/// 絵を取っておく（まだ無いときだけ取りにいく）。読み取りのスレッドから呼ぶ。
pub fn prefetch(url: &str) {
    if !trusted(url) || with(|c| c.map.contains_key(url)) {
        return;
    }
    let image = fetch(url);
    let got = image.is_some();
    with(|c| insert(c, url, image));
    if got {
        VERSION.fetch_add(1, Ordering::Relaxed);
    }
}

fn insert(c: &mut Cache, url: &str, image: Option<RgbaImage>) {
    c.map.insert(url.into(), image);
    c.order.push_back(url.into());
    while c.order.len() > MAX_CACHE {
        if let Some(old) = c.order.pop_front() {
            c.map.remove(&old);
        }
    }
}

fn fetch(url: &str) -> Option<RgbaImage> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).https_only(true).build();
    let response = agent.get(url).call().ok()?;
    let mut bytes = Vec::new();
    response.into_reader().take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    decode(&bytes)
}

/// PNG か WebP を読む。一辺が大きすぎたら縮める。
fn decode(bytes: &[u8]) -> Option<RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width().max(img.height()) > MAX_SIDE {
        img.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle)
    } else {
        img
    };
    Some(img.to_rgba8())
}

/// テストで、取れた絵を入れる（取りにいかない）。
#[cfg(test)]
pub fn store_for_test(url: &str, image: RgbaImage) {
    with(|c| insert(c, url, Some(image)));
}

/// 絵が取れていて、描けるか。
pub fn ready(url: &str) -> bool {
    with(|c| matches!(c.map.get(url), Some(Some(_))))
}

/// 取れている絵を、字の大きさ（`size`）に合わせて描ける形（BGRA、アルファ乗算済み）にする。
/// 形は絵文字と同じで、一辺が `size` の1.5倍の四角。絵はその中の、字の高さの箱に収める。
/// 取れていなければ None。
pub fn picture(url: &str, size: i32) -> Option<Image> {
    let source = with(|c| c.map.get(url).cloned().flatten())?;
    Some(scale(&source, size))
}

fn scale(source: &RgbaImage, size: i32) -> Image {
    let size = size.clamp(8, 400) as u32;
    let side = (size as f32 * 1.5).ceil() as u32;
    let (w, h) = source.dimensions();
    let k = size as f32 / w.max(h) as f32;
    let (tw, th) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    let small = image::imageops::resize(source, tw, th, FilterType::Triangle);
    // 字の高さの箱の中で、横は真ん中、縦は少し下から（絵文字の字の位置に合わせる）
    let ox = (side - size) / 2 + (size - tw) / 2;
    let oy = size / 10 + (size - th) / 2;
    let mut pixels = vec![0u8; (side * side * 4) as usize];
    for (x, y, p) in small.enumerate_pixels() {
        let a = p[3] as u32;
        let o = (((oy + y) * side + ox + x) * 4) as usize;
        pixels[o..o + 4].copy_from_slice(&[
            (p[2] as u32 * a / 255) as u8,
            (p[1] as u32 * a / 255) as u8,
            (p[0] as u32 * a / 255) as u8,
            a as u8,
        ]);
    }
    Image { width: side, height: side, pixels }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba};
    use std::io::Cursor;

    fn encode(img: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut bytes), format).expect("符号化");
        bytes
    }

    #[test]
    fn only_google_images_over_https() {
        assert!(trusted("https://yt3.ggpht.com/abc=s48"));
        assert!(trusted("https://lh3.googleusercontent.com/x"));
        assert!(!trusted("http://yt3.ggpht.com/abc"));
        assert!(!trusted("https://evil.example/x"));
        assert!(!trusted("https://yt3.ggpht.com@evil.example/x"));
        assert!(!trusted("https://evil.example@yt3.ggpht.com/x"));
    }

    #[test]
    fn png_and_webp_are_read_and_large_ones_shrink() {
        let big = RgbaImage::from_pixel(300, 200, Rgba([10, 200, 30, 255]));
        let png = decode(&encode(&big, ImageFormat::Png)).expect("PNG");
        assert_eq!(png.width().max(png.height()), MAX_SIDE);
        let small = RgbaImage::from_pixel(4, 4, Rgba([10, 200, 30, 255]));
        assert!(decode(&encode(&small, ImageFormat::WebP)).is_some(), "WebP が読めない");
        assert!(decode(b"not an image").is_none());
    }

    #[test]
    fn scaled_picture_is_premultiplied_and_centered() {
        // 半透明の赤（R=255、アルファ128）は、乗算済みで R=128・アルファ128 になる
        let source = RgbaImage::from_pixel(10, 10, Rgba([255, 0, 0, 128]));
        let image = scale(&source, 16);
        assert_eq!(image.width, 24);
        let o = ((12 * 24 + 12) * 4) as usize;
        assert_eq!(&image.pixels[o..o + 4], &[0, 0, 128, 128]);
        // 箱の外の隅は透明のまま
        assert_eq!(image.pixels[3], 0);
    }

    #[test]
    fn cache_is_bounded() {
        // 共有の場所は使わない（ほかのテストが入れた絵を押し出さないように）
        let mut c = Cache::default();
        (0..MAX_CACHE + 5).for_each(|i| insert(&mut c, &format!("https://yt3.ggpht.com/bound{i}"), None));
        assert_eq!(c.map.len(), MAX_CACHE);
        assert!(!c.map.contains_key("https://yt3.ggpht.com/bound0"), "古い物が残っている");
        assert!(c.map.contains_key(&format!("https://yt3.ggpht.com/bound{}", MAX_CACHE + 4)));
    }
}
