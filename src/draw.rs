//! 文字の絵を作る。Windows の GDI で描き、OBS に渡す BGRA（アルファ乗算済み）にする。
//!
//! 赤＝名前、緑＝本文、青＝ふちどり、の3色で黒地に描き、後から好きな色に置き換える。
//! こうすると、文字のなめらかな縁がそのまま透明度になる。
use crate::emoji;
use crate::pic;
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

/// 文の後ろに敷くパネル（角の丸い下地）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Panel {
    None,
    /// 名前だけの小さい札
    Chip,
    /// 1件ずつの帯。上（名前の部分）と下（本文）で色を分ける
    Band,
    /// しっぽつきの吹き出し。1件ずつ、名前と本文の全体を囲む（しっぽは下の左）
    Bubble,
}

/// 背景の柄の種類。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PatternKind {
    None,
    /// 点を格子に並べる
    Dots,
    /// 細い斜めの線
    Stripes,
    /// 太い斜めの帯（リボンのような）
    Ribbon,
}

/// パネルの上に敷く柄。色は R, G, B、濃さは 0〜255。字の後ろに入る。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Pattern {
    pub kind: PatternKind,
    pub rgb: [u8; 3],
    pub alpha: u8,
}

impl Pattern {
    pub const NONE: Pattern = Pattern { kind: PatternKind::None, rgb: [0; 3], alpha: 0 };
}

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
    /// 文の後ろのパネル（流れる表示では、1件ごとの絵の後ろに付いて一緒に流れる）
    pub panel: Panel,
    /// パネルの角の丸さ（ピクセル、0 で四角）
    pub radius: i32,
    /// 帯の、名前の部分の地の色（R, G, B）
    pub strip_color: [u8; 3],
    /// 余白を足す量（ピクセル）。積む形・一覧の余白に足す
    pub margin: i32,
    /// パネルの上の柄（パネルがあるときだけ効く）
    pub pattern: Pattern,
}

/// 1件ぶん。`name` は小さい字で上の行に、`right` は本文の行の右端に出す。
#[derive(Clone, PartialEq, Hash, Default)]
pub struct Row {
    pub name: String,
    pub text: String,
    pub right: String,
    /// 本文を折り返さず、入らない分は … にする
    pub single: bool,
    /// チャンネル独自の絵文字：文の中の `[名前]` と、画像の URL。取れていれば絵で出す
    pub pics: Vec<(String, String)>,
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
    /// 名前の幅（札の大きさに使う）
    name_w: i32,
    height: i32,
    top: i32,
    /// 絵文字を含む行だけ、字の並びを自分で決めて持つ
    pieces: Option<Vec<Piece>>,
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
    let pad = (size / 4).max(4) + edge + style.margin.clamp(0, 40);
    let gap = (size / 5).max(2);
    let inner = (w - pad * 2).max(8);
    let tail = if style.panel == Panel::Bubble { tail_height(size) } else { 0 };

    // 新しい方から、入るだけ選ぶ
    let mut placed: Vec<Placed> = Vec::new();
    let mut used = 0;
    for row in rows.iter().rev() {
        let format = DT_NOPREFIX | if row.single { DT_SINGLELINE | DT_END_ELLIPSIS } else { DT_WORDBREAK | DT_EDITCONTROL };
        let (name, text, right) = (wide(&row.name), wide(&row.text), wide(&row.right));
        canvas.font(true);
        let (name_w, name_height) = if row.name.is_empty() {
            (0, 0)
        } else {
            (canvas.line_size(&name).0, canvas.measure(&name, inner, DT_NOPREFIX | DT_SINGLELINE))
        };
        canvas.font(false);
        let (text_height, pieces) = if has_emoji(&row.text, &row.pics) {
            let line_h = canvas.line_size(&wide("あ")).1;
            let (pieces, lines, _) = flow(&canvas, &row.text, size, if row.single { i32::MAX / 4 } else { inner }, line_h, &row.pics);
            (lines * line_h, Some(pieces))
        } else {
            (if row.text.is_empty() && row.right.is_empty() { 0 } else { canvas.measure(if row.text.is_empty() { &right } else { &text }, inner, format) }, None)
        };
        let total = pad * 2 + name_height + text_height + tail;
        if !placed.is_empty() && used + gap + total > h {
            break;
        }
        used += total + if placed.is_empty() { 0 } else { gap };
        placed.push(Placed { name, text, right, format, name_height, name_w, height: total, top: 0, pieces });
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
            if let Some(pieces) = &p.pieces {
                for piece in pieces {
                    if let Piece::Text { run, x: px, y: py } = piece {
                        canvas.text(run, x + px, top + p.name_height + py, inner, DT_NOPREFIX | DT_SINGLELINE | DT_NOCLIP, if last { GREEN } else { BLUE });
                    }
                }
            } else if p.text.len() > 1 {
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
    if style.back[3] > 0 && style.panel == Panel::None {
        for p in &placed {
            for y in p.top.max(0)..(p.top + p.height).min(h) {
                band[y as usize] = true;
            }
        }
    }
    let bits = unsafe { std::slice::from_raw_parts(canvas.bits, (width * height) as usize) };
    compose(bits, width, style, &band, &mut pixels);
    // パネルは字の後ろに敷く。字の絵（pixels）を、パネルの絵の上に重ねる
    if style.panel != Panel::None {
        let mut layer = vec![0u8; pixels.len()];
        paint_panels(&mut layer, width, height, style, &placed, pad);
        over_all(&mut layer, &pixels);
        pixels = layer;
    }
    // 色つきの絵文字は、字の絵の上に重ねる（絵文字の位置は行ごとに決めてある）
    for p in &placed {
        let Some(pieces) = &p.pieces else { continue };
        for piece in pieces {
            if let Piece::Emoji { x, y, left, image: Some(image), .. } = piece {
                blend_over(&mut pixels, width, height, image, pad + x - left, p.top + pad + p.name_height + y);
            }
        }
    }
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
pub fn render_line(style: &Style, name: &str, text: &str, pics: &[(String, String)]) -> Option<Image> {
    let size = style.size.clamp(8, 400);
    let style = &Style { size, ..style.clone() };
    let edge = style.outline.clamp(0, 8);
    // パネルがあるときは、字と囲みの間に余白を取る（render と同じ量）。なしなら今のままの余白
    let pad = if style.panel == Panel::None { edge + 2 } else { (size / 4).max(4) + edge + style.margin.clamp(0, 40) };
    let tail = if style.panel == Panel::Bubble { tail_height(size) } else { 0 };
    let raw = text;
    let (name, text) = (wide(name), wide(text));
    let probe = Canvas::new(1, 1, style)?;
    probe.font(true);
    let (name_w, name_h) = if name.len() > 1 { probe.line_size(&name) } else { (0, 0) };
    probe.font(false);
    let (text_w, text_h) = probe.line_size(if text.len() > 1 { &text } else { &name });
    let text_w = if text.len() > 1 { text_w } else { 0 };
    let flowed = if has_emoji(raw, pics) {
        let line_h = probe.line_size(&wide("あ")).1;
        Some(flow(&probe, raw, size, i32::MAX / 4, line_h, pics))
    } else {
        None
    };
    let (text_w, text_h) = match &flowed {
        Some((_, _, fw)) => (*fw, text_h.max(size)),
        None => (text_w, text_h),
    };
    drop(probe);
    let gap = if name_w > 0 && text_w > 0 { size / 3 } else { 0 };
    let w = (pad * 2 + name_w + gap + text_w).clamp(4, MAX_SIDE as i32);
    let h = (pad * 2 + text_h + tail).clamp(4, MAX_SIDE as i32);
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
            match &flowed {
                Some((pieces, _, _)) => {
                    for piece in pieces {
                        if let Piece::Text { run, x: px, y: py } = piece {
                            canvas.text(run, x + px + dx, pad + dy + py, (w - x).max(1), DT_NOPREFIX | DT_SINGLELINE | DT_NOCLIP, if last { GREEN } else { BLUE });
                        }
                    }
                }
                None => canvas.text(&text, x + dx, pad + dy, (w - pad - x).max(1), format & !DT_NOCLIP, if last { GREEN } else { BLUE }),
            }
        }
    }
    unsafe { GdiFlush() };
    let (width, height) = (w as u32, h as u32);
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let bits = unsafe { std::slice::from_raw_parts(canvas.bits, (width * height) as usize) };
    compose(bits, width, style, &vec![false; height as usize], &mut pixels);
    // パネルは字の後ろに敷く。絵ごと流れるので、パネルも字と一緒に動く
    if style.panel != Panel::None {
        let mut layer = vec![0u8; pixels.len()];
        paint_line_panel(&mut layer, width, height, style, name_w > 0, name_w, pad);
        over_all(&mut layer, &pixels);
        pixels = layer;
    }
    if let Some((pieces, _, _)) = &flowed {
        let x_text = pad + name_w + gap;
        for piece in pieces {
            if let Piece::Emoji { x: px, y: py, left, image: Some(image), .. } = piece {
                blend_over(&mut pixels, width, height, image, x_text + px - left, pad + py);
            }
        }
    }
    Some(Image { width, height, pixels })
}

/// 絵文字の絵を、下の絵の上に重ねる（前から後ろへの重ね合わせ。どちらもアルファ乗算済み）。
fn blend_over(pixels: &mut [u8], width: u32, height: u32, src: &Image, x: i32, y: i32) {
    for sy in 0..src.height as i32 {
        let dy = y + sy;
        if dy < 0 || dy >= height as i32 {
            continue;
        }
        for sx in 0..src.width as i32 {
            let dx = x + sx;
            if dx < 0 || dx >= width as i32 {
                continue;
            }
            let s = ((sy as u32 * src.width + sx as u32) * 4) as usize;
            let d = ((dy as u32 * width + dx as u32) * 4) as usize;
            let a = src.pixels[s + 3] as u32;
            if a == 0 {
                continue;
            }
            for c in 0..4 {
                pixels[d + c] = (src.pixels[s + c] as u32 + pixels[d + c] as u32 * (255 - a) / 255).min(255) as u8;
            }
        }
    }
}

/// 文の一部。絵文字は塊のまま、それ以外は行ごとのまとまり。位置は文の左上からの画素。
enum Piece {
    Text { run: Vec<u16>, x: i32, y: i32 },
    /// 絵文字。`image` は色つきの絵、`left` は絵の中で色のついた部分が始まる位置。
    /// 行の中で場所を取る幅は、組むときに決めて `x` の次の位置に使う。
    Emoji { x: i32, y: i32, left: i32, image: Option<Image> },
}

/// パネルの色と濃さ。
#[derive(Clone, Copy)]
struct Fill {
    rgb: [u8; 3],
    alpha: u8,
}

/// 角の丸い四角。`split` より上（y が小さい側）は `top`、下は `bottom` の色で塗る。
/// `by_x` が true なら、上下ではなく左右で分ける（`split` より左が `top`）。
struct Shape {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    radius: f32,
    split: i32,
    by_x: bool,
    top: Fill,
    bottom: Fill,
}

/// 画素の中心 (x, y) が、角の丸い四角の中にどれだけ入っているか（0〜1）。
fn rounded_cover(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    // 角の丸みの芯になる四角からの距離で決める（芯から r 以内が中）
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    ((r + 0.5) - ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()).clamp(0.0, 1.0)
}

/// 角の丸い四角を、アルファ乗算済みの絵（BGRA）の上に重ねる。角の外は透明のまま。
/// 柄（`pattern`）は、四角の中だけ、四角の左上を起点に重ねる。
fn paint(layer: &mut [u8], width: u32, height: u32, s: &Shape, pattern: Pattern) {
    if s.x1 <= s.x0 || s.y1 <= s.y0 {
        return;
    }
    let r = s.radius.min((s.x1 - s.x0) as f32 / 2.0).min((s.y1 - s.y0) as f32 / 2.0).max(0.0);
    for y in s.y0.max(0)..s.y1.min(height as i32) {
        for x in s.x0.max(0)..s.x1.min(width as i32) {
            let i = ((y as u32 * width + x as u32) * 4) as usize;
            let along = if s.by_x { x } else { y };
            let fill = if along < s.split { s.top } else { s.bottom };
            let cover = rounded_cover(x as f32 + 0.5, y as f32 + 0.5, s.x0 as f32, s.y0 as f32, s.x1 as f32, s.y1 as f32, r);
            blend(layer, i, fill.rgb, (fill.alpha as f32 * cover).round() as u32);
            if pattern.kind != PatternKind::None {
                let m = pattern_mask(pattern.kind, (x - s.x0) as f32 + 0.5, (y - s.y0) as f32 + 0.5);
                blend(layer, i, pattern.rgb, (pattern.alpha as f32 * m * cover).round() as u32);
            }
        }
    }
}

/// 色 `rgb` を濃さ `a`（0〜255）で、画素 `i` の上に重ねる（どちらもアルファ乗算済みの絵）。
fn blend(layer: &mut [u8], i: usize, rgb: [u8; 3], a: u32) {
    if a == 0 {
        return;
    }
    let src = [rgb[2] as u32 * a / 255, rgb[1] as u32 * a / 255, rgb[0] as u32 * a / 255, a];
    for c in 0..4 {
        layer[i + c] = (src[c] + layer[i + c] as u32 * (255 - a) / 255).min(255) as u8;
    }
}

/// 柄の濃さ（0〜1）。(x, y) は四角の左上からの位置。
fn pattern_mask(kind: PatternKind, x: f32, y: f32) -> f32 {
    match kind {
        PatternKind::None => 0.0,
        PatternKind::Dots => {
            // 12px の格子の真ん中に、半径 2.5px の点
            const P: f32 = 12.0;
            let dx = x.rem_euclid(P) - P / 2.0;
            let dy = y.rem_euclid(P) - P / 2.0;
            (3.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
        }
        // 45 度の細い線（幅 4px、間隔 14px）
        PatternKind::Stripes => if (x + y).rem_euclid(14.0) < 4.0 { 1.0 } else { 0.0 },
        // 45 度の太い帯（幅 30px、間隔 64px）
        PatternKind::Ribbon => if (x - y).rem_euclid(64.0) < 30.0 { 1.0 } else { 0.0 },
    }
}

/// 吹き出しのしっぽの高さ（字の大きさから）。
fn tail_height(size: i32) -> i32 {
    (size / 3).max(6)
}

/// 吹き出しのしっぽ。左の辺から、直角の三角形を下に出す（斜めの辺が右下に来る）。
fn paint_tail(layer: &mut [u8], width: u32, height: u32, left: i32, bottom: i32, tail: i32, fill: Fill) {
    for y in bottom.max(0)..(bottom + tail).min(height as i32) {
        for x in left.max(0)..(left + tail).min(width as i32) {
            let (px, py) = (x as f32 + 0.5 - left as f32, y as f32 + 0.5 - bottom as f32);
            if px + py <= tail as f32 {
                blend(layer, ((y as u32 * width + x as u32) * 4) as usize, fill.rgb, fill.alpha as u32);
            }
        }
    }
}

/// 行ごとのパネルを敷く。札は名前の後ろ、帯は1件ぶんの全体（名前の部分は別の地の色）。
fn paint_panels(layer: &mut [u8], width: u32, height: u32, style: &Style, placed: &[Placed], pad: i32) {
    let back = Fill { rgb: [style.back[0], style.back[1], style.back[2]], alpha: style.back[3] };
    let radius = style.radius.max(0) as f32;
    let tail = tail_height(style.size);
    for p in placed {
        let named = p.name.len() > 1;
        let shape = match style.panel {
            Panel::None => continue,
            Panel::Chip => {
                if !named {
                    continue;
                }
                Shape {
                    x0: pad / 2,
                    y0: p.top + pad / 2,
                    x1: pad + p.name_w + pad / 2,
                    y1: p.top + pad + p.name_height,
                    radius: radius.min(p.name_height as f32 / 2.0),
                    split: i32::MAX,
                    by_x: false,
                    top: back,
                    bottom: back,
                }
            }
            Panel::Band => Shape {
                x0: 0,
                y0: p.top,
                x1: width as i32,
                y1: p.top + p.height,
                radius,
                split: if named { p.top + pad + p.name_height } else { i32::MIN },
                by_x: false,
                top: Fill { rgb: style.strip_color, alpha: 235 },
                bottom: back,
            },
            // 名前と本文の全体を囲む。しっぽの分だけ下を空ける（字は囲みの中に入る）
            Panel::Bubble => Shape {
                x0: pad / 2,
                y0: p.top + pad / 2,
                x1: width as i32 - pad / 2,
                y1: p.top + p.height - tail,
                radius,
                split: i32::MAX,
                by_x: false,
                top: back,
                bottom: back,
            },
        };
        paint(layer, width, height, &shape, style.pattern);
        if style.panel == Panel::Bubble {
            paint_tail(layer, width, height, pad / 2 + radius as i32 + 2, shape.y1, tail, back);
        }
    }
}

/// 流れる行の後ろのパネル。行の絵いっぱいに敷く（札・帯・吹き出しは、名前と本文の並びに合わせる）。
/// `named` は名前があるか、`name_w` は名前の幅、`pad` は字と囲みの間の余白。
fn paint_line_panel(layer: &mut [u8], width: u32, height: u32, style: &Style, named: bool, name_w: i32, pad: i32) {
    let back = Fill { rgb: [style.back[0], style.back[1], style.back[2]], alpha: style.back[3] };
    let strip = Fill { rgb: style.strip_color, alpha: 235 };
    let radius = style.radius.max(0) as f32;
    let (w, h) = (width as i32, height as i32);
    let tail = tail_height(style.size);
    let shape = match style.panel {
        Panel::None => return,
        Panel::Chip => {
            if !named {
                return;
            }
            Shape {
                x0: pad / 2,
                y0: pad / 2,
                x1: pad + name_w + pad / 2,
                y1: h - pad / 2,
                radius: radius.min((h - pad) as f32 / 2.0),
                split: i32::MAX,
                by_x: false,
                top: back,
                bottom: back,
            }
        }
        // 行の全体。名前の部分（左）だけ別の地の色
        Panel::Band => Shape {
            x0: 0,
            y0: 0,
            x1: w,
            y1: h,
            radius,
            split: if named { pad + name_w + pad / 2 } else { i32::MIN },
            by_x: true,
            top: strip,
            bottom: back,
        },
        // 字の全体を囲む。しっぽの分だけ下を空ける（字は囲みの中に、上下も同じ余白）
        Panel::Bubble => Shape {
            x0: pad / 2,
            y0: pad / 2,
            x1: w - pad / 2,
            y1: h - tail - pad / 2,
            radius,
            split: i32::MAX,
            by_x: false,
            top: back,
            bottom: back,
        },
    };
    paint(layer, width, height, &shape, style.pattern);
    if style.panel == Panel::Bubble {
        // しっぽは行の左下
        paint_tail(layer, width, height, pad / 2 + radius as i32 + 2, shape.y1, tail, back);
    }
}

/// 字の絵（src）を、下の絵（dst）の上に重ねる。どちらもアルファ乗算済み。
fn over_all(dst: &mut [u8], src: &[u8]) {
    for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        let a = s[3] as u32;
        for c in 0..4 {
            d[c] = (s[c] as u32 + d[c] as u32 * (255 - a) / 255).min(255) as u8;
        }
    }
}

/// 絵の中で、色のついた部分（アルファが 8 より大きい画素）の左端と右端（右端は含まない）。
fn ink_span(image: &Image) -> (i32, i32) {
    let (w, mut lo, mut hi) = (image.width as usize, i32::MAX, -1i32);
    for (i, p) in image.pixels.chunks_exact(4).enumerate() {
        if p[3] > 8 {
            let x = (i % w) as i32;
            lo = lo.min(x);
            hi = hi.max(x);
        }
    }
    if hi < 0 {
        (0, image.width as i32)
    } else {
        (lo, hi + 1)
    }
}

/// 絵文字（1つの塊になるもの）かどうか。文字の並び `chars` の `i` 番目で判定する。
/// 文字の見た目だけの記号（♪ や ★ など）は、直後に異体字セレクタ（FE0F）があるときだけ絵文字にする。
fn is_emoji_at(chars: &[char], i: usize) -> bool {
    let c = chars[i] as u32;
    let next_vs = chars.get(i + 1) == Some(&'\u{FE0F}');
    match c {
        0x1F000..=0x1FAFF => true,
        0x231A..=0x231B | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE | 0x2614..=0x2615
        | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB | 0x26BD..=0x26BE
        | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD
        | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E | 0x2753..=0x2755 | 0x2757
        | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 => true,
        0x2600..=0x27BF | 0x2194..=0x2199 | 0x21A9..=0x21AA | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0x00A9 | 0x00AE => next_vs,
        _ => false,
    }
}

/// 文を、絵文字の塊と、それ以外の字のまとまりに分ける。
fn units(text: &str, pics: &[(String, String)]) -> Vec<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = picture_at(&chars, i, pics) {
            // チャンネル独自の絵文字（絵が取れている物だけ）は、塊として扱う
            out.push((chars[i..end].iter().collect(), true));
            i = end;
        } else if is_emoji_at(&chars, i) {
            let mut s = String::from(chars[i]);
            let regional = |c: char| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c);
            let first = chars[i];
            i += 1;
            // 国旗（地域指示子の2文字）は2文字で1つ
            if regional(first) && i < chars.len() && regional(chars[i]) {
                s.push(chars[i]);
                i += 1;
            }
            while i < chars.len() {
                let n = chars[i];
                if n == '\u{FE0F}' || n == '\u{FE0E}' || ('\u{1F3FB}'..='\u{1F3FF}').contains(&n) {
                    s.push(n);
                    i += 1;
                } else if n == '\u{200D}' && i + 1 < chars.len() && is_emoji_at(&chars, i + 1) {
                    s.push(n);
                    s.push(chars[i + 1]);
                    i += 2;
                } else {
                    break;
                }
            }
            out.push((s, true));
        } else {
            match out.last_mut() {
                Some((s, false)) => s.push(chars[i]),
                _ => out.push((chars[i].to_string(), false)),
            }
            i += 1;
        }
    }
    out
}

/// `[名前]` で、その名前の絵が取れている物なら、その終わり（`]` の次）の位置。
fn picture_at(chars: &[char], i: usize, pics: &[(String, String)]) -> Option<usize> {
    if pics.is_empty() || chars[i] != '[' {
        return None;
    }
    let end = (i + 1..chars.len().min(i + 34)).find(|&j| chars[j] == ']')? + 1;
    let key: String = chars[i..end].iter().collect();
    let (_, url) = pics.iter().find(|(k, _)| k.as_str() == key)?;
    pic::ready(url).then_some(end)
}

fn has_emoji(text: &str, pics: &[(String, String)]) -> bool {
    units(text, pics).iter().any(|(_, e)| *e)
}

/// 文の中の絵文字の絵。チャンネル独自の絵文字は取れている画像、ふつうの絵文字は絵文字フォントで描く。
fn emoji_image(unit: &str, size: i32, pics: &[(String, String)]) -> Option<Image> {
    match pics.iter().find(|(key, _)| key.as_str() == unit) {
        Some((_, url)) => pic::picture(url, size),
        None => emoji::render(unit, size as f32).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 色はすべて白にする。こうすると、白黒の字は灰色（R＝G＝B）になり、色つきの画素は絵文字だけになる。
    fn gray_style() -> Style {
        Style {
            face: "Yu Gothic UI".into(),
            size: 32,
            bold: false,
            width: 320,
            height: 80,
            name_color: [255; 3],
            text_color: [255; 3],
            outline_color: [255; 3],
            outline: 0,
            back: [0, 0, 0, 0],
            bottom: false,
            panel: Panel::None,
            radius: 0,
            strip_color: [0; 3],
            margin: 0,
            pattern: Pattern::NONE,
        }
    }

    /// 色のずれ（最大と最小の差）が大きい画素の数
    fn colored(image: &Image) -> usize {
        image
            .pixels
            .chunks_exact(4)
            .filter(|p| {
                let v = [p[0] as i32, p[1] as i32, p[2] as i32];
                p[3] > 0 && v.iter().max().unwrap() - v.iter().min().unwrap() > 40
            })
            .count()
    }

    fn row(text: &str) -> Row {
        Row { text: text.into(), ..Default::default() }
    }

    #[test]
    fn splits_emoji_into_units() {
        assert_eq!(
            units("a\u{1F600}b", &[]),
            vec![("a".to_string(), false), ("\u{1F600}".to_string(), true), ("b".to_string(), false)]
        );
        // 家族（ZWJ でつながる）は1つの塊
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        assert_eq!(units(family, &[]), vec![(family.to_string(), true)]);
        // 国旗（地域指示子2文字）は1つの塊
        assert_eq!(units("\u{1F1EF}\u{1F1F5}", &[]), vec![("\u{1F1EF}\u{1F1F5}".to_string(), true)]);
    }

    #[test]
    fn text_symbols_are_not_emoji() {
        assert!(!has_emoji("12:30 に ♪ ★ ふつうの文", &[]));
        assert!(has_emoji("❤\u{FE0F}", &[]));
        assert!(has_emoji("やあ\u{1F600}", &[]));
    }

    #[test]
    fn plain_text_stays_gray() {
        let image = render(&gray_style(), &[row("ふつうの文です")]);
        assert_eq!(colored(&image), 0);
    }

    #[test]
    fn emoji_in_text_is_colored() {
        let image = render(&gray_style(), &[row("ふつう\u{1F600}の文")]);
        assert!(colored(&image) > 50, "絵文字の色つき画素が無い");
    }

    #[test]
    fn panel_does_not_move_text() {
        let plain = gray_style();
        let mut panel = gray_style();
        panel.panel = Panel::Band;
        panel.back = [0, 0, 0, 200];
        panel.radius = 10;
        let rows = [row("ふつうの文です")];
        let a = render(&plain, &rows);
        let b = render(&panel, &rows);
        assert_eq!((a.width, a.height), (b.width, b.height));
        // 字の完全に不透明な白い画素は、パネルの有無で同じ場所に残る
        let mut checked = 0;
        for i in 0..(a.width * a.height) as usize {
            if a.pixels[i * 4..i * 4 + 4] == [255, 255, 255, 255] {
                checked += 1;
                assert_eq!(&b.pixels[i * 4..i * 4 + 4], &[255, 255, 255, 255][..], "字の位置が変わった（画素 {i}）");
            }
        }
        assert!(checked > 100, "比べる字の画素が少ない");
    }

    #[test]
    fn panel_corner_is_round() {
        let mut style = gray_style();
        style.panel = Panel::Band;
        style.back = [0, 0, 0, 200];
        style.radius = 12;
        let image = render(&style, &[row("ふつう")]);
        let w = image.width as usize;
        let alpha = |x: usize, y: usize| image.pixels[(y * w + x) * 4 + 3];
        assert_eq!(alpha(0, 0), 0, "角が丸くない（角が塗られている）");
        assert!(alpha(1, 28) > 0, "帯の左の辺が塗られていない");
    }

    #[test]
    fn chip_needs_a_name() {
        // 名前のない行には札は出ず、パネルなしと同じ絵になる
        let mut chip = gray_style();
        chip.panel = Panel::Chip;
        chip.back = [0, 0, 0, 200];
        // 札を選んだときは行ごとの下地も出さないので、比べる側も下地なしにする
        let mut none = chip.clone();
        none.panel = Panel::None;
        none.back = [0, 0, 0, 0];
        let rows = [row("名前なし")];
        assert!(render(&chip, &rows).pixels == render(&none, &rows).pixels);
    }

    #[test]
    fn emoji_in_single_line_is_colored() {
        let image = render_line(&gray_style(), "", "a\u{1F600}", &[]).expect("1行の描画");
        assert!(colored(&image) > 50, "1行の絵文字に色が無い");
    }

    #[test]
    fn emoji_is_not_cut_at_line_end() {
        // 行の最後の絵文字は、右の余白（pad の2画素）まで絵が収まる。はみ出すと右端に色が出る。
        let image = render_line(&gray_style(), "", "a\u{1F600}", &[]).expect("1行の描画");
        let w = image.width as usize;
        for y in 0..image.height as usize {
            for x in w - 2..w {
                assert_eq!(image.pixels[(y * w + x) * 4 + 3], 0, "右端の余白に絵がはみ出している");
            }
        }
    }

    #[test]
    fn bubble_has_tail_and_holds_text() {
        let mut plain = gray_style();
        plain.bottom = false;
        let mut bubble = plain.clone();
        bubble.panel = Panel::Bubble;
        bubble.back = [0, 0, 0, 200];
        bubble.radius = 10;
        let rows = [row("ふつうの文です")];
        let text = render(&plain, &rows);
        let image = render(&bubble, &rows);
        let w = image.width as usize;
        let alpha = |x: usize, y: usize| image.pixels[(y * w + x) * 4 + 3];
        // 囲みの下の辺：真ん中の列で、いちばん下の塗られた行の次
        let bottom = (0..image.height as usize).rev().find(|&y| alpha(w / 2, y) > 0).expect("囲みが無い") + 1;
        // 字の一番下は、囲みの中（下に余白を残して収まる）
        let text_bottom = (0..text.height as usize)
            .rev()
            .find(|&y| (0..w).any(|x| text.pixels[(y * w + x) * 4 + 3] > 0))
            .expect("字が無い");
        assert!(text_bottom + 3 < bottom, "字が囲みからはみ出している（字 {text_bottom} 囲み {bottom}）");
        // しっぽ：囲みの下の左寄りに、三角が出ている
        let tail_x = (bubble.radius + 6) as usize;
        assert!(alpha(tail_x + 1, bottom + 1) > 0, "しっぽが出ていない");
        assert_eq!(alpha(tail_x + 1, bottom + 10), 0, "しっぽが長すぎる");
    }

    #[test]
    fn pattern_is_drawn_inside_the_panel() {
        let mut style = gray_style();
        style.panel = Panel::Band;
        style.back = [0, 0, 0, 0];
        style.pattern = Pattern { kind: PatternKind::Dots, rgb: [255, 255, 255], alpha: 200 };
        let image = render(&style, &[Row::default()]);
        let drawn = image.pixels.chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(drawn > 20, "柄が描かれていない");
        style.pattern = Pattern::NONE;
        assert_eq!(render(&style, &[Row::default()]).pixels.iter().filter(|&&v| v > 0).count(), 0, "柄なしなのに絵がある");
    }

    #[test]
    fn channel_picture_replaces_brackets() {
        let url = "https://yt3.ggpht.com/test-channel-emoji";
        crate::pic::store_for_test(url, image::RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255])));
        let pics = [("[猫]".to_string(), url.to_string())];
        let with = render_line(&gray_style(), "", "a[猫]b", &pics).expect("1行の描画");
        assert!(colored(&with) > 20, "取れた絵が出ていない");
        let without = render_line(&gray_style(), "", "a[猫]b", &[]).expect("1行の描画");
        assert_eq!(colored(&without), 0, "絵がないのに色がある");
    }

    /// 白い字（明るく、不透明に近い画素）が、列ごとにあるかどうか
    fn bright_columns(image: &Image) -> Vec<bool> {
        let w = image.width as usize;
        (0..w)
            .map(|x| {
                (0..image.height as usize).any(|y| {
                    let p = &image.pixels[(y * w + x) * 4..][..4];
                    p[3] > 128 && p[2] > 128
                })
            })
            .collect()
    }

    /// 流れる行で、字が左右の余白（枠の内側）に収まり、パネルの有無で字の位置が変わらないことを確かめる。
    /// 余白は size 32 のとき：パネルなし 2px、パネルあり 8px（＝字の大きさ/4 と 4 の大きい方）
    #[test]
    fn flow_line_text_stays_inside_the_frame() {
        let text = "ふつうの文です、長めの文章で確かめます";
        let base = {
            let mut s = gray_style();
            s.back = [0, 0, 0, 255];
            s.radius = 10;
            s
        };
        let mut results = vec![];
        for (panel, pad) in [(Panel::None, 2usize), (Panel::Chip, 8), (Panel::Band, 8), (Panel::Bubble, 8)] {
            let mut style = base.clone();
            style.panel = panel;
            let image = render_line(&style, "なまえ", text, &[]).expect("1行の描画");
            let w = image.width as usize;
            let cols = bright_columns(&image);
            let first = cols.iter().position(|&b| b).expect("字が無い");
            let last = cols.iter().rposition(|&b| b).expect("字が無い");
            assert!(first >= pad, "{panel:?}: 字が左の余白に出ている（列 {first}）");
            assert!(last < w - pad, "{panel:?}: 字が右の余白に出ている（列 {last} / 幅 {w}）");
            results.push((panel, first - pad, w - 1 - last - pad));
        }
        // 字の左と右のすき間は、パネルの有無で同じ
        let (_, left, right) = results[0];
        for &(panel, l, r) in &results[1..] {
            assert_eq!((l, r), (left, right), "{panel:?}: 字の位置が、パネルなしの行とずれた");
        }
    }

    /// 流れる行の吹き出しのしっぽは、左下に出る（右の方には出ない）
    #[test]
    fn flow_bubble_tail_is_at_lower_left() {
        let mut style = gray_style();
        style.back = [0, 0, 0, 255];
        style.radius = 10;
        style.panel = Panel::Bubble;
        let image = render_line(&style, "", "ふつう", &[]).expect("1行の描画");
        let (w, h) = (image.width as usize, image.height as usize);
        let tail = tail_height(style.size) as usize;
        let pad = 8;
        // 囲みの下の辺（y1）の、すぐ下の行はしっぽだけ
        let row = h - tail - pad / 2 + 1;
        let xs: Vec<usize> = (0..w).filter(|&x| image.pixels[(row * w + x) * 4 + 3] > 0).collect();
        assert!(!xs.is_empty(), "しっぽが出ていない");
        assert!(xs[0] >= pad / 2 + style.radius as usize, "しっぽが左の角より外に出ている");
        assert!(*xs.last().unwrap() < pad / 2 + style.radius as usize + 2 + tail, "しっぽが右に寄りすぎ");
    }
}

/// 絵文字を含む文の並びを作る。絵文字の幅は文字の高さ（`size`）と同じ。
/// `width` を超えたら次の行へ送る。返り値は（並び、行数、いちばん広い行の幅）。
fn flow(canvas: &Canvas, text: &str, size: i32, width: i32, line_h: i32, pics: &[(String, String)]) -> (Vec<Piece>, i32, i32) {
    fn flush(pieces: &mut Vec<Piece>, run: &mut String, run_x: i32, y: i32) {
        if !run.is_empty() {
            pieces.push(Piece::Text { run: wide(run), x: run_x, y });
            run.clear();
        }
    }
    let mut pieces: Vec<Piece> = Vec::new();
    let (mut x, mut line, mut widest) = (0, 0, 0);
    let mut run = String::new();
    let mut run_x = 0;
    for (unit, emoji) in units(text, pics) {
        if emoji {
            // 絵は一度だけ作り、色のついた部分が場所に収まる幅を取る
            let image = emoji_image(&unit, size, pics);
            let (left, right) = match &image {
                Some(img) => ink_span(img),
                None => (0, size),
            };
            let adv = (right - left).max(size);
            if x + adv > width && x > 0 {
                flush(&mut pieces, &mut run, run_x, line * line_h);
                line += 1;
                x = 0;
            }
            flush(&mut pieces, &mut run, run_x, line * line_h);
            pieces.push(Piece::Emoji { x, y: line * line_h, left, image });
            x += adv;
        } else {
            for c in unit.chars() {
                let (cw, _) = canvas.line_size(&wide(&c.to_string()));
                if x + cw > width && x > 0 {
                    flush(&mut pieces, &mut run, run_x, line * line_h);
                    line += 1;
                    x = 0;
                }
                if run.is_empty() {
                    run_x = x;
                }
                run.push(c);
                x += cw;
            }
        }
        widest = widest.max(x);
    }
    flush(&mut pieces, &mut run, run_x, line * line_h);
    (pieces, line + 1, widest)
}
