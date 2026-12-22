//! 文字の絵を作る。Windows の GDI で描き、OBS に渡す BGRA（アルファ乗算済み）にする。
//!
//! 赤＝名前、緑＝本文、青＝ふちどり、の3色で黒地に描き、後から好きな色に置き換える。
//! こうすると、文字のなめらかな縁がそのまま透明度になる。
use std::ffi::c_void;

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    x_ppm: i32,
    y_ppm: i32,
    used: u32,
    important: u32,
    colors: [u32; 1],
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(dc: isize) -> isize;
    fn DeleteDC(dc: isize) -> i32;
    fn CreateDIBSection(dc: isize, info: *const BitmapInfo, usage: u32, bits: *mut *mut c_void, section: isize, offset: u32) -> isize;
    fn SelectObject(dc: isize, object: isize) -> isize;
    fn DeleteObject(object: isize) -> i32;
    fn CreateFontW(height: i32, width: i32, escapement: i32, orientation: i32, weight: i32, italic: u32, underline: u32,
                   strike: u32, charset: u32, out_precision: u32, clip_precision: u32, quality: u32, pitch: u32, face: *const u16) -> isize;
    fn SetTextColor(dc: isize, color: u32) -> u32;
    fn SetBkMode(dc: isize, mode: i32) -> i32;
    fn GdiFlush() -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn DrawTextW(dc: isize, text: *const u16, len: i32, rect: *mut Rect, format: u32) -> i32;
}

const DT_RIGHT: u32 = 0x2;
const DT_WORDBREAK: u32 = 0x10;
const DT_SINGLELINE: u32 = 0x20;
const DT_NOCLIP: u32 = 0x100;
const DT_CALCRECT: u32 = 0x400;
const DT_NOPREFIX: u32 = 0x800;
const DT_EDITCONTROL: u32 = 0x2000;
const DT_END_ELLIPSIS: u32 = 0x8000;

const RED: u32 = 0x0000FF;
const GREEN: u32 = 0x00FF00;
const BLUE: u32 = 0xFF0000;

pub const MAX_SIDE: u32 = 4096;

#[derive(Clone, PartialEq, Hash)]
pub struct Style {
    pub face: String,
    /// 文字の高さ（ピクセル）
    pub size: i32,
    pub bold: bool,
    pub width: u32,
    pub height: u32,
    /// 色は R, G, B
    pub name_color: [u8; 3],
    pub text_color: [u8; 3],
    pub outline_color: [u8; 3],
    /// ふちの太さ（ピクセル、0 でなし）
    pub outline: i32,
    /// 1件ごとの下地。R, G, B, 濃さ
    pub back: [u8; 4],
    /// true なら下にそろえる（新しい物が下）
    pub bottom: bool,
}

/// 1件ぶん。`name` は小さい字で上の行に、`right` は本文の行の右端に出す。
#[derive(Clone, PartialEq, Hash, Default)]
pub struct Row {
    pub name: String,
    pub text: String,
    pub right: String,
    /// 本文を折り返さず、入らない分は … にする
    pub single: bool,
}

pub struct Image {
    pub width: u32,
    pub height: u32,
    /// BGRA、アルファ乗算済み
    pub pixels: Vec<u8>,
}

fn wide(text: &str) -> Vec<u16> {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().encode_utf16().chain(std::iter::once(0)).collect()
}

struct Canvas {
    dc: isize,
    bitmap: isize,
    old: isize,
    bits: *mut u32,
    fonts: [isize; 2],
}

impl Canvas {
    fn new(width: i32, height: i32, style: &Style) -> Option<Self> {
        unsafe {
            let dc = CreateCompatibleDC(0);
            if dc == 0 {
                return None;
            }
            let info = BitmapInfo {
                size: 40, width, height: -height, planes: 1, bits: 32, compression: 0, image_size: 0,
                x_ppm: 0, y_ppm: 0, used: 0, important: 0, colors: [0],
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &info, 0, &mut bits, 0, 0);
            if bitmap == 0 || bits.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            std::ptr::write_bytes(bits as *mut u8, 0, (width * height * 4) as usize);
            let face = wide(&style.face);
            let weight = if style.bold { 700 } else { 400 };
            // 質 4 ＝ 白黒のなめらか表示（色つきの ClearType は透明度に使えない）
            let font = |size: i32| CreateFontW(-size, 0, 0, 0, weight, 0, 0, 0, 1, 4, 0, 4, 0, face.as_ptr());
            let fonts = [font(style.size), font((style.size * 7 / 10).max(8))];
            SetBkMode(dc, 1);
            Some(Self { dc, bitmap, old, bits: bits as *mut u32, fonts })
        }
    }

    fn font(&self, small: bool) {
        unsafe {
            SelectObject(self.dc, self.fonts[small as usize]);
        }
    }

    /// 1行で書いた時の幅と高さを測る。
    fn line_size(&self, text: &[u16]) -> (i32, i32) {
        let mut r = Rect { left: 0, top: 0, right: 0, bottom: 0 };
        unsafe { DrawTextW(self.dc, text.as_ptr(), -1, &mut r, DT_NOPREFIX | DT_SINGLELINE | DT_CALCRECT) };
        (r.right, r.bottom)
    }

    /// 高さを測る。
    fn measure(&self, text: &[u16], width: i32, format: u32) -> i32 {
        let mut r = Rect { left: 0, top: 0, right: width, bottom: 0 };
        unsafe { DrawTextW(self.dc, text.as_ptr(), -1, &mut r, format | DT_CALCRECT) };
        r.bottom
    }

    fn text(&self, text: &[u16], x: i32, y: i32, width: i32, format: u32, color: u32) {
        let mut r = Rect { left: x, top: y, right: x + width, bottom: y + 10_000 };
        unsafe {
            SetTextColor(self.dc, color);
            DrawTextW(self.dc, text.as_ptr(), -1, &mut r, format | DT_NOCLIP);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            self.fonts.iter().for_each(|&f| {
                DeleteObject(f);
            });
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

struct Placed {
    name: Vec<u16>,
    text: Vec<u16>,
    right: Vec<u16>,
    format: u32,
    name_height: i32,
    height: i32,
    top: i32,
}

/// 並びの後ろ（新しい方）から、高さに入るだけ描く。
pub fn render(style: &Style, rows: &[Row]) -> Image {
    let width = style.width.clamp(16, MAX_SIDE);
    let height = style.height.clamp(16, MAX_SIDE);
    let (w, h) = (width as i32, height as i32);
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let size = style.size.clamp(8, 400);
    let style = &Style { size, ..style.clone() };
    let Some(canvas) = Canvas::new(w, h, style) else {
        return Image { width, height, pixels };
    };
    let edge = style.outline.clamp(0, 8);
    let pad = (size / 4).max(4) + edge;
    let gap = (size / 5).max(2);
    let inner = (w - pad * 2).max(8);

    // 新しい方から、入るだけ選ぶ
    let mut placed: Vec<Placed> = Vec::new();
    let mut used = 0;
    for row in rows.iter().rev() {
        let format = DT_NOPREFIX | if row.single { DT_SINGLELINE | DT_END_ELLIPSIS } else { DT_WORDBREAK | DT_EDITCONTROL };
        let (name, text, right) = (wide(&row.name), wide(&row.text), wide(&row.right));
        canvas.font(true);
        let name_height = if row.name.is_empty() { 0 } else { canvas.measure(&name, inner, DT_NOPREFIX | DT_SINGLELINE) };
        canvas.font(false);
        let text_height = if row.text.is_empty() && row.right.is_empty() { 0 } else { canvas.measure(if row.text.is_empty() { &right } else { &text }, inner, format) };
        let total = pad * 2 + name_height + text_height;
        if !placed.is_empty() && used + gap + total > h {
            break;
        }
        used += total + if placed.is_empty() { 0 } else { gap };
        placed.push(Placed { name, text, right, format, name_height, height: total, top: 0 });
        if used >= h {
            break;
        }
    }
    placed.reverse();
    let mut y = if style.bottom { (h - used).max(0) } else { 0 };
    for p in &mut placed {
        p.top = y;
        y += p.height + gap;
    }

    // ふち（青）→ 名前（赤）→ 本文（緑）の順に重ねる
    let offsets = outline_offsets(edge);
    for (i, &(dx, dy)) in offsets.iter().enumerate() {
        let last = i + 1 == offsets.len();
        for p in &placed {
            let (x, top) = (pad + dx, p.top + pad + dy);
            let right_width = if p.right.len() > 1 { (size * 4).min(inner / 2) } else { 0 };
            if p.name.len() > 1 {
                canvas.font(true);
                canvas.text(&p.name, x, top, inner, DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS, if last { RED } else { BLUE });
            }
            canvas.font(false);
            if p.text.len() > 1 {
                canvas.text(&p.text, x, top + p.name_height, inner - right_width, p.format, if last { GREEN } else { BLUE });
            }
            if p.right.len() > 1 {
                canvas.text(&p.right, x, top + p.name_height, inner, DT_NOPREFIX | DT_SINGLELINE | DT_RIGHT, if last { RED } else { BLUE });
            }
        }
    }
    unsafe { GdiFlush() };

    // 色を置き換えて、下地と重ねる
    let mut band = vec![false; height as usize];
    if style.back[3] > 0 {
        for p in &placed {
            for y in p.top.max(0)..(p.top + p.height).min(h) {
                band[y as usize] = true;
            }
        }
    }
    let bits = unsafe { std::slice::from_raw_parts(canvas.bits, (width * height) as usize) };
    compose(bits, width, style, &band, &mut pixels);
    Image { width, height, pixels }
}

/// ふちをずらして重ねる位置。最後の (0, 0) が文字そのもの。
fn outline_offsets(edge: i32) -> Vec<(i32, i32)> {
    let mut offsets = vec![];
    for dy in -edge..=edge {
        for dx in -edge..=edge {
            if (dx, dy) != (0, 0) && dx * dx + dy * dy <= edge * edge + edge {
                offsets.push((dx, dy));
            }
        }
    }
    offsets.push((0, 0));
    offsets
}

/// 3色で描いた絵を、決めた色に置き換える。`band` が true の行には下地を敷く。
fn compose(bits: &[u32], width: u32, style: &Style, band: &[bool], pixels: &mut [u8]) {
    let alpha = style.back[3] as u32;
    let back = [style.back[0] as u32 * alpha / 255, style.back[1] as u32 * alpha / 255, style.back[2] as u32 * alpha / 255];
    for (i, (&p, out)) in bits.iter().zip(pixels.chunks_exact_mut(4)).enumerate() {
        let on = band[i / width as usize];
        let (n, t, o) = ((p >> 16) & 255, (p >> 8) & 255, p & 255);
        if n | t | o == 0 {
            if on {
                out.copy_from_slice(&[back[2] as u8, back[1] as u8, back[0] as u8, alpha as u8]);
            }
            continue;
        }
        let cover = (n + t + o).min(255);
        let rest = if on { 255 - cover } else { 0 };
        let mix = |c: usize| {
            let front = (style.name_color[c] as u32 * n + style.text_color[c] as u32 * t + style.outline_color[c] as u32 * o) / 255;
            (front.min(cover) + back[c] * rest / 255).min(255) as u8
        };
        out.copy_from_slice(&[mix(2), mix(1), mix(0), (cover + alpha * rest / 255).min(255) as u8]);
    }
}

/// 流れる表示の1件ぶん：名前（小さい字）と本文を1行に並べた、ちょうどの大きさの絵。下地はなし。
pub fn render_line(style: &Style, name: &str, text: &str) -> Option<Image> {
    let size = style.size.clamp(8, 400);
    let style = &Style { size, ..style.clone() };
    let edge = style.outline.clamp(0, 8);
    let pad = edge + 2;
    let (name, text) = (wide(name), wide(text));
    let probe = Canvas::new(1, 1, style)?;
    probe.font(true);
    let (name_w, name_h) = if name.len() > 1 { probe.line_size(&name) } else { (0, 0) };
    probe.font(false);
    let (text_w, text_h) = probe.line_size(if text.len() > 1 { &text } else { &name });
    let text_w = if text.len() > 1 { text_w } else { 0 };
    drop(probe);
    let gap = if name_w > 0 && text_w > 0 { size / 3 } else { 0 };
    let w = (pad * 2 + name_w + gap + text_w).clamp(4, MAX_SIDE as i32);
    let h = (pad * 2 + text_h).clamp(4, MAX_SIDE as i32);
    let canvas = Canvas::new(w, h, style)?;
    let format = DT_NOPREFIX | DT_SINGLELINE | DT_END_ELLIPSIS;
    let offsets = outline_offsets(edge);
    for (i, &(dx, dy)) in offsets.iter().enumerate() {
        let last = i + 1 == offsets.len();
        if name_w > 0 {
            canvas.font(true);
            // 小さい字の下の線を、本文とだいたい合わせる
            canvas.text(&name, pad + dx, pad + dy + (text_h - name_h) * 3 / 4, name_w, format, if last { RED } else { BLUE });
        }
        if text_w > 0 {
            canvas.font(false);
            let x = pad + name_w + gap;
            canvas.text(&text, x + dx, pad + dy, (w - pad - x).max(1), format & !DT_NOCLIP, if last { GREEN } else { BLUE });
        }
    }
    unsafe { GdiFlush() };
    let (width, height) = (w as u32, h as u32);
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let bits = unsafe { std::slice::from_raw_parts(canvas.bits, (width * height) as usize) };
    compose(bits, width, style, &vec![false; height as usize], &mut pixels);
    Some(Image { width, height, pixels })
}
