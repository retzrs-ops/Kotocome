//! 映像のソース2つ：コメントの表示と、コメントした人の一覧。
use crate::draw::{self, Image, Row, Style};
use crate::hub;
use crate::pic;
use crate::theme;
use crate::abi::KindApi;
use crate::obs::{self, Data, Prop, Props, Source, Texture};
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_TEXT: usize = 200;
const RECEIVING: &str = "コメントを受信中";
/// 流れる表示で、同時に画面にいられる数。超えた分は出さない。
const MAX_FLOWING: usize = 80;
/// 流れる表示で、段が空くのを待たせる長さの上限（秒）。これより待つ物は出さない。
const MAX_WAIT: f64 = 20.0;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Comments,
    People,
}

struct Inner {
    style: Style,
    show_name: bool,
    show_count: bool,
    include_owner: bool,
    show_status: bool,
    /// コメントを消すまでの秒数（0 で消さない）
    expire: u64,
    seen: u64,
    signature: u64,
    clock: f32,
    dirty: bool,
    slot: Arc<Slot>,
    texture: *mut Texture,
    texture_size: (u32, u32),
    prev_target: Option<String>,
    /// 右から左へ流す（ニコニコ動画のような形）
    flow: bool,
    /// 画面の幅を横切るのにかける秒数
    cross: f64,
    now: f64,
    /// ここより後に届いたコメントを流す
    flow_from: Option<Instant>,
    incoming: Arc<Mutex<Vec<Image>>>,
    items: Vec<Item>,
    /// 段ごとの、次の物を入れてよくなる時刻
    lanes: Vec<f64>,
    /// 最後に見た、絵文字の画像の取れた数（取れたら描き直す）
    pics_seen: u64,
}

/// 流れている1件。
struct Item {
    texture: *mut Texture,
    w: u32,
    h: u32,
    lane: usize,
    born: f64,
}

/// 絵は裏のスレッドで作り、できた物をここに置く（OBS の描画を待たせない）。
#[derive(Default)]
struct Slot {
    busy: AtomicBool,
    image: Mutex<Option<Image>>,
}

struct View {
    kind: Kind,
    source: *mut Source,
    width: AtomicU32,
    height: AtomicU32,
    inner: Mutex<Inner>,
}

fn rgb(v: i64) -> [u8; 3] {
    [v as u8, (v >> 8) as u8, (v >> 16) as u8]
}

fn short(text: &str) -> String {
    if text.chars().count() <= MAX_TEXT {
        return text.into();
    }
    text.chars().take(MAX_TEXT).chain(['…']).collect()
}

/// 画面に出す文の手入れ。チャンネル独自の絵文字の `:名前:` を `[名前]` に替える。
/// 読み上げ用の words::clean とは別。`12:30` のような時刻や、ただのコロンは変えない。
fn shown(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ':' {
            let end = (i + 1..chars.len()).find(|&j| chars[j] == ':' || chars[j].is_whitespace());
            if let Some(j) = end {
                let name = &chars[i + 1..j];
                if chars[j] == ':' && is_emoji_name(name) {
                    out.push('[');
                    out.extend(name);
                    out.push(']');
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// 文の中の絵文字の画像の対応（`:名前:` → `[名前]` の字と、画像の URL）。
fn pics_of(pics: &[(String, String)]) -> Vec<(String, String)> {
    pics.iter().map(|(label, url)| (shown(label), url.clone())).collect()
}

/// 絵文字の名前として扱う長さと字か。数字だけ（時刻など）は名前にしない。
fn is_emoji_name(name: &[char]) -> bool {
    !name.is_empty() && name.len() <= 32 && !name.iter().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn emoji_names_become_brackets() {
        assert_eq!(shown("こんにちは :ねこ: です"), "こんにちは [ねこ] です");
        assert_eq!(shown(":cat:"), "[cat]");
        assert_eq!(shown("草:grin:草"), "草[grin]草");
    }

    #[test]
    fn plain_colons_are_kept() {
        assert_eq!(shown("12:30 に"), "12:30 に");
        assert_eq!(shown("3:30:45"), "3:30:45");
        assert_eq!(shown("a:b"), "a:b");
        assert_eq!(shown("::"), "::");
        assert_eq!(shown("ふつうの文です"), "ふつうの文です");
    }
}

impl View {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    unsafe fn read(&self, settings: *mut Data) {
        let mut v = self.inner();
        let font = obs::obs_data_get_obj(settings, c"font".as_ptr());
        let back = obs::int(settings, c"back");
        v.style = Style {
            face: obs::string(font, c"face"),
            size: obs::int(font, c"size") as i32,
            bold: obs::int(font, c"flags") & 1 != 0,
            width: obs::int(settings, c"width").clamp(16, draw::MAX_SIDE as i64) as u32,
            height: obs::int(settings, c"height").clamp(16, draw::MAX_SIDE as i64) as u32,
            name_color: rgb(obs::int(settings, c"name_color")),
            text_color: rgb(obs::int(settings, c"text_color")),
            outline_color: rgb(obs::int(settings, c"outline_color")),
            outline: obs::int(settings, c"outline") as i32,
            back: [back as u8, (back >> 8) as u8, (back >> 16) as u8, (back >> 24) as u8],
            bottom: self.kind == Kind::Comments,
            panel: match obs::int(settings, c"panel") {
                1 => draw::Panel::Chip,
                2 => draw::Panel::Band,
                3 => draw::Panel::Bubble,
                _ => draw::Panel::None,
            },
            radius: 10,
            strip_color: [0x1A; 3],
            margin: 0,
            pattern: draw::Pattern::NONE,
        };
        // テンプレートを選んだときは、文字・色・ふち・下地・パネルの値をテンプレートのものにする
        if self.kind == Kind::Comments {
            if let Some(t) = theme::get(obs::int(settings, c"template")) {
                theme::apply(&t, &mut v.style);
            }
        }
        obs::obs_data_release(font);
        v.show_name = obs::flag(settings, c"show_name");
        v.show_count = obs::flag(settings, c"show_count");
        v.include_owner = obs::flag(settings, c"include_owner");
        v.show_status = obs::flag(settings, c"show_status");
        v.expire = obs::int(settings, c"expire").max(0) as u64;
        v.dirty = true;
        v.flow = self.kind == Kind::Comments && obs::int(settings, c"mode") == 1;
        v.cross = obs::int(settings, c"cross").clamp(2, 60) as f64;
        if !v.flow {
            v.flow_from = None;
        } else if v.flow_from.is_none() {
            v.flow_from = Some(Instant::now());
        }
        self.width.store(v.style.width, Ordering::Relaxed);
        self.height.store(v.style.height, Ordering::Relaxed);
        if let Some(target) = hub::sync_target(&obs::string(settings, c"target"), &mut v.prev_target) {
            obs::set_string(settings, c"target", &target);
        }
    }

    fn rows(&self, v: &Inner) -> Vec<Row> {
        let st = hub::state();
        let mut rows: Vec<Row> = match self.kind {
            Kind::Comments => {
                let now = Instant::now();
                let fresh = |e: &&hub::Entry| v.expire == 0 || now.duration_since(e.got) < Duration::from_secs(v.expire);
                let mut rows: Vec<Row> = st.comments.iter().rev().filter(fresh).take(40).map(|e| Row {
                    name: if v.show_name { e.comment.name.clone() } else { String::new() },
                    text: short(&shown(&e.comment.text)),
                    pics: pics_of(&e.comment.pics),
                    ..Default::default()
                }).collect();
                rows.reverse();
                rows
            }
            Kind::People => {
                let all: Vec<Row> = st.people.iter().filter(|p| v.include_owner || !p.owner).enumerate().map(|(i, p)| Row {
                    text: format!("{}  {}", i + 1, p.name),
                    right: if v.show_count { p.count.to_string() } else { String::new() },
                    single: true,
                    ..Default::default()
                }).collect();
                let skip = all.len().saturating_sub(300);
                all.into_iter().skip(skip).collect()
            }
        };
        // つながるまでの様子は、まだ何も出す物がない間だけ見せる
        let waiting = match self.kind {
            Kind::Comments => st.comments.is_empty(),
            Kind::People => st.people.is_empty(),
        };
        if waiting && v.show_status && !st.status.is_empty() && !st.status.starts_with(RECEIVING) {
            rows.push(Row { name: "コトコメ".into(), text: st.status.clone(), ..Default::default() });
        }
        rows
    }

    /// 流れる表示：新しく届いたコメントの絵を、裏のスレッドで作る。
    fn tick_flow(&self, v: &mut Inner) {
        let version = hub::VERSION.load(Ordering::Relaxed);
        if version == v.seen {
            return;
        }
        v.seen = version;
        let from = v.flow_from.unwrap_or_else(Instant::now);
        let st = hub::state();
        let mut fresh: Vec<(String, String, Vec<(String, String)>)> = st.comments.iter().rev().take_while(|e| e.got > from).take(30).map(|e| {
            (if v.show_name { e.comment.name.clone() } else { String::new() }, short(&shown(&e.comment.text)), pics_of(&e.comment.pics))
        }).collect();
        if let Some(newest) = st.comments.back() {
            v.flow_from = Some(newest.got.max(from));
        }
        drop(st);
        if fresh.is_empty() {
            return;
        }
        fresh.reverse();
        let (incoming, style) = (v.incoming.clone(), v.style.clone());
        std::thread::spawn(move || {
            for (name, text, pics) in fresh {
                if let Ok(Some(image)) = std::panic::catch_unwind(|| draw::render_line(&style, &name, &text, &pics)) {
                    incoming.lock().unwrap_or_else(|e| e.into_inner()).push(image);
                }
            }
        });
    }

    fn tick(&self, seconds: f32) {
        let mut v = self.inner();
        v.now += seconds as f64;
        if v.flow {
            self.tick_flow(&mut v);
            return;
        }
        v.clock += seconds;
        if v.slot.busy.load(Ordering::Acquire) {
            return;
        }
        let version = hub::VERSION.load(Ordering::Relaxed);
        // 絵文字の画像が新しく取れたときも描き直す（取れた数が変わる）
        let pics = pic::VERSION.load(Ordering::Relaxed);
        if !(v.dirty || version != v.seen || pics != v.pics_seen || (v.expire > 0 && v.clock >= 0.5)) {
            return;
        }
        v.clock = 0.0;
        v.seen = version;
        v.pics_seen = pics;
        let rows = self.rows(&v);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (&rows, &v.style, pics).hash(&mut hasher);
        let signature = hasher.finish();
        if signature == v.signature && !v.dirty {
            return;
        }
        v.signature = signature;
        v.dirty = false;
        let (slot, style) = (v.slot.clone(), v.style.clone());
        slot.busy.store(true, Ordering::Release);
        std::thread::spawn(move || {
            let image = std::panic::catch_unwind(|| draw::render(&style, &rows)).ok();
            if let Some(image) = image {
                *slot.image.lock().unwrap_or_else(|e| e.into_inner()) = Some(image);
            }
            slot.busy.store(false, Ordering::Release);
        });
    }

    /// 描画スレッドの中から呼ばれる。
    unsafe fn render(&self) {
        let mut v = self.inner();
        if v.flow {
            self.render_flow(&mut v);
            return;
        }
        if !v.items.is_empty() {
            v.items.drain(..).for_each(|item| obs::gs_texture_destroy(item.texture));
            v.lanes.clear();
        }
        let ready = v.slot.image.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(image) = ready {
            let size = (image.width, image.height);
            if v.texture.is_null() || v.texture_size != size {
                if !v.texture.is_null() {
                    obs::gs_texture_destroy(v.texture);
                }
                v.texture = obs::gs_texture_create(size.0, size.1, obs::GS_BGRA, 1, std::ptr::null(), obs::GS_DYNAMIC);
                v.texture_size = size;
            }
            if !v.texture.is_null() {
                obs::gs_texture_set_image(v.texture, image.pixels.as_ptr(), size.0 * 4, false);
            }
        }
        if !v.texture.is_null() {
            obs::gs_blend_state_push();
            obs::gs_blend_function(obs::GS_BLEND_ONE, obs::GS_BLEND_INVSRCALPHA);
            obs::obs_source_draw(v.texture, 0, 0, 0, 0, false);
            obs::gs_blend_state_pop();
        }
    }
}

impl View {
    /// 描画スレッドの中から呼ばれる。流れている物を、いまの位置に描く。
    unsafe fn render_flow(&self, v: &mut Inner) {
        let (width, height) = (v.style.width as f64, v.style.height as f64);
        let speed = width / v.cross;
        let now = v.now;
        let ready = std::mem::take(&mut *v.incoming.lock().unwrap_or_else(|e| e.into_inner()));
        for image in ready {
            if v.items.len() >= MAX_FLOWING {
                break;
            }
            let data = image.pixels.as_ptr();
            let texture = obs::gs_texture_create(image.width, image.height, obs::GS_BGRA, 1, &data, 0);
            if texture.is_null() {
                continue;
            }
            // 空いている段のうち一番上。どこも空いていなければ、一番早く空く段で、空くまで待たせる
            // （重ねない。高さを詰めて段が少ない時は、そのぶん遅れて出る）
            let count = ((height / image.height as f64) as usize).max(1);
            v.lanes.resize(count, 0.0);
            let lane = v.lanes.iter().position(|&free| free <= now).unwrap_or_else(|| {
                (0..count).min_by(|&a, &b| v.lanes[a].total_cmp(&v.lanes[b])).unwrap_or(0)
            });
            let born = now.max(v.lanes[lane]);
            // 待ちが長くなりすぎたら、遅れて出すより捨てる
            if born - now > MAX_WAIT {
                obs::gs_texture_destroy(texture);
                continue;
            }
            v.lanes[lane] = born + (image.width as f64 + v.style.size as f64) / speed;
            v.items.push(Item { texture, w: image.width, h: image.height, lane, born });
        }
        // 左へ抜けた物を片づける
        v.items.retain(|item| {
            let gone = width - speed * (now - item.born) + item.w as f64 <= 0.0;
            if gone {
                obs::gs_texture_destroy(item.texture);
            }
            !gone
        });
        if v.items.is_empty() {
            return;
        }
        let effect = obs::gs_get_effect();
        if effect.is_null() {
            return;
        }
        let param = obs::gs_effect_get_param_by_name(effect, c"image".as_ptr());
        if param.is_null() {
            return;
        }
        let linear = obs::gs_get_linear_srgb();
        let previous = obs::gs_framebuffer_srgb_enabled();
        obs::gs_enable_framebuffer_srgb(linear);
        obs::gs_blend_state_push();
        obs::gs_blend_function(obs::GS_BLEND_ONE, obs::GS_BLEND_INVSRCALPHA);
        for item in &v.items {
            let x = width - speed * (now - item.born);
            let y = (item.lane as u32 * item.h) as f64;
            // ソースの枠からはみ出す分は描かない
            let cut = if x < 0.0 { (-x).ceil() } else { 0.0 };
            let left = x + cut;
            let cx = (item.w as f64 - cut).min((width - left).ceil());
            let cy = (item.h as f64).min(height - y);
            if cx < 1.0 || cy < 1.0 {
                continue;
            }
            if linear {
                obs::gs_effect_set_texture_srgb(param, item.texture);
            } else {
                obs::gs_effect_set_texture(param, item.texture);
            }
            obs::gs_matrix_push();
            obs::gs_matrix_translate3f(left as f32, y as f32, 0.0);
            obs::gs_draw_sprite_subregion(item.texture, 0, cut as u32, 0, cx as u32, cy as u32);
            obs::gs_matrix_pop();
        }
        obs::gs_blend_state_pop();
        obs::gs_enable_framebuffer_srgb(previous);
    }
}

unsafe fn create(kind: Kind, settings: *mut Data, source: *mut Source) -> *mut c_void {
    obs::guard(std::ptr::null_mut(), || {
        let view = Box::new(View {
            kind,
            source,
            width: AtomicU32::new(16),
            height: AtomicU32::new(16),
            inner: Mutex::new(Inner {
                style: Style {
                    face: String::new(), size: 32, bold: true, width: 16, height: 16, name_color: [0; 3], text_color: [255; 3],
                    outline_color: [0; 3], outline: 0, back: [0; 4], bottom: true,
                    panel: draw::Panel::None, radius: 0, strip_color: [0; 3], margin: 0, pattern: draw::Pattern::NONE,
                },
                show_name: true, show_count: true, include_owner: false, show_status: true, expire: 0,
                seen: 0, signature: 0, clock: 0.0, dirty: true, slot: Default::default(),
                texture: std::ptr::null_mut(), texture_size: (0, 0), prev_target: None,
                flow: false, cross: 7.0, now: 0.0, flow_from: None, incoming: Default::default(), items: vec![], lanes: vec![],
                pics_seen: 0,
            }),
        });
        hub::attach();
        view.read(settings);
        Box::into_raw(view) as *mut c_void
    })
}

unsafe extern "C" fn create_comments(settings: *mut Data, source: *mut Source) -> *mut c_void {
    create(Kind::Comments, settings, source)
}

unsafe extern "C" fn create_people(settings: *mut Data, source: *mut Source) -> *mut c_void {
    create(Kind::People, settings, source)
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let view = Box::from_raw(data as *mut View);
    let mut textures: Vec<*mut Texture> = view.inner().items.drain(..).map(|item| item.texture).collect();
    textures.push(view.inner().texture);
    textures.retain(|t| !t.is_null());
    if !textures.is_empty() {
        obs::obs_enter_graphics();
        textures.into_iter().for_each(|t| obs::gs_texture_destroy(t));
        obs::obs_leave_graphics();
    }
    drop(view);
    hub::detach();
}

unsafe extern "C" fn width(data: *mut c_void) -> u32 {
    (*(data as *const View)).width.load(Ordering::Relaxed)
}

unsafe extern "C" fn height(data: *mut c_void) -> u32 {
    (*(data as *const View)).height.load(Ordering::Relaxed)
}

unsafe extern "C" fn update(data: *mut c_void, settings: *mut Data) {
    obs::guard((), || (*(data as *const View)).read(settings))
}

unsafe extern "C" fn tick(data: *mut c_void, seconds: f32) {
    obs::guard((), || (*(data as *const View)).tick(seconds))
}

unsafe extern "C" fn render(data: *mut c_void, _effect: *mut c_void) {
    obs::guard((), || (*(data as *const View)).render())
}

unsafe fn defaults(settings: *mut Data, width: i64, height: i64, size: i64) {
    let font = obs::obs_data_create();
    obs::obs_data_set_default_string(font, c"face".as_ptr(), c"Yu Gothic UI".as_ptr());
    obs::obs_data_set_default_int(font, c"size".as_ptr(), size);
    obs::obs_data_set_default_int(font, c"flags".as_ptr(), 1);
    obs::obs_data_set_default_obj(settings, c"font".as_ptr(), font);
    obs::obs_data_release(font);
    obs::obs_data_set_default_string(settings, c"target".as_ptr(), c"".as_ptr());
    obs::obs_data_set_default_int(settings, c"width".as_ptr(), width);
    obs::obs_data_set_default_int(settings, c"height".as_ptr(), height);
    obs::obs_data_set_default_int(settings, c"mode".as_ptr(), 1);
    obs::obs_data_set_default_int(settings, c"cross".as_ptr(), 7);
    // 色は 0xAABBGGRR
    obs::obs_data_set_default_int(settings, c"name_color".as_ptr(), 0xFFA0_C25E);
    obs::obs_data_set_default_int(settings, c"text_color".as_ptr(), 0xFFFF_FFFF);
    obs::obs_data_set_default_int(settings, c"outline_color".as_ptr(), 0xFF00_0000);
    obs::obs_data_set_default_int(settings, c"outline".as_ptr(), 2);
    obs::obs_data_set_default_int(settings, c"back".as_ptr(), 0x8000_0000);
    obs::obs_data_set_default_bool(settings, c"show_name".as_ptr(), true);
    obs::obs_data_set_default_bool(settings, c"show_count".as_ptr(), true);
    obs::obs_data_set_default_bool(settings, c"include_owner".as_ptr(), false);
    obs::obs_data_set_default_bool(settings, c"show_status".as_ptr(), true);
    obs::obs_data_set_default_int(settings, c"expire".as_ptr(), 0);
    obs::obs_data_set_default_int(settings, c"template".as_ptr(), 0);
    obs::obs_data_set_default_int(settings, c"panel".as_ptr(), 0);
}

unsafe extern "C" fn defaults_comments(settings: *mut Data) {
    // 流れる形が初めの形なので、画面いっぱいの大きさにしておく
    defaults(settings, 1920, 1080, 40)
}

unsafe extern "C" fn defaults_people(settings: *mut Data) {
    defaults(settings, 400, 800, 28)
}

unsafe extern "C" fn on_test(_: *mut Props, _: *mut Prop, _: *mut c_void) -> bool {
    obs::guard((), hub::test_comment);
    false
}

unsafe extern "C" fn on_clear_comments(_: *mut Props, _: *mut Prop, _: *mut c_void) -> bool {
    obs::guard((), hub::clear_comments);
    false
}

unsafe extern "C" fn on_clear_people(_: *mut Props, _: *mut Prop, _: *mut c_void) -> bool {
    obs::guard((), hub::clear_people);
    false
}

/// 3つのソースに共通の先頭2行：配信の場所と、いまの様子。
pub unsafe fn common_properties(source: *mut Source) -> *mut Props {
    let props = obs::obs_properties_create();
    obs::obs_properties_add_text(props, c"target".as_ptr(), c"YouTube のチャンネル（@名前）か配信の URL".as_ptr(), obs::TEXT_DEFAULT);
    if !source.is_null() {
        let settings = obs::obs_source_get_settings(source);
        let status = hub::state().status.clone();
        obs::set_string(settings, c"status", &status);
        obs::obs_data_release(settings);
        obs::obs_properties_add_text(props, c"status".as_ptr(), c"いまの様子".as_ptr(), obs::TEXT_INFO);
    }
    props
}

unsafe extern "C" fn properties(data: *mut c_void) -> *mut Props {
    let view = data as *const View;
    let (kind, source) = if view.is_null() { (Kind::Comments, std::ptr::null_mut()) } else { ((*view).kind, (*view).source) };
    let p = common_properties(source);
    if kind == Kind::Comments {
        let list = obs::obs_properties_add_list(p, c"mode".as_ptr(), c"出し方".as_ptr(), obs::COMBO_TYPE_LIST, obs::COMBO_FORMAT_INT);
        obs::obs_property_list_add_int(list, c"右から左へ流す".as_ptr(), 1);
        obs::obs_property_list_add_int(list, c"下から積む".as_ptr(), 0);
        obs::obs_properties_add_int(p, c"cross".as_ptr(), c"流れる速さ（画面を横切る秒数）".as_ptr(), 2, 60, 1);
        // テンプレート：選ぶと、下の文字・色・ふち・下地・パネルの値はテンプレートのものになる
        let template = obs::obs_properties_add_list(p, c"template".as_ptr(), c"テンプレート（選ぶと下の文字・色・ふち・下地の値は使わない）".as_ptr(), obs::COMBO_TYPE_LIST, obs::COMBO_FORMAT_INT);
        let names: Vec<std::ffi::CString> = theme::NAMES.iter().map(|n| std::ffi::CString::new(*n).unwrap_or_default()).collect();
        for (i, name) in names.iter().enumerate() {
            obs::obs_property_list_add_int(template, name.as_ptr(), i as i64);
        }
        // パネル：「自分で決める」のときの札・帯（テンプレートを選ぶとテンプレートの値）
        let panel = obs::obs_properties_add_list(p, c"panel".as_ptr(), c"パネル（自分で決めるときだけ）".as_ptr(), obs::COMBO_TYPE_LIST, obs::COMBO_FORMAT_INT);
        obs::obs_property_list_add_int(panel, c"なし".as_ptr(), 0);
        obs::obs_property_list_add_int(panel, c"名前の札".as_ptr(), 1);
        obs::obs_property_list_add_int(panel, c"名前と本文の帯".as_ptr(), 2);
        obs::obs_property_list_add_int(panel, c"吹き出し（しっぽつき）".as_ptr(), 3);
    }
    obs::obs_properties_add_font(p, c"font".as_ptr(), c"文字".as_ptr());
    obs::obs_properties_add_int(p, c"width".as_ptr(), c"幅".as_ptr(), 100, draw::MAX_SIDE as i32, 10);
    obs::obs_properties_add_int(p, c"height".as_ptr(), c"高さ".as_ptr(), 50, draw::MAX_SIDE as i32, 10);
    match kind {
        Kind::Comments => {
            obs::obs_properties_add_bool(p, c"show_name".as_ptr(), c"名前を出す".as_ptr());
            obs::obs_properties_add_color(p, c"name_color".as_ptr(), c"名前の色".as_ptr());
            obs::obs_properties_add_color(p, c"text_color".as_ptr(), c"コメントの色".as_ptr());
        }
        Kind::People => {
            obs::obs_properties_add_bool(p, c"show_count".as_ptr(), c"コメントの数を出す".as_ptr());
            obs::obs_properties_add_bool(p, c"include_owner".as_ptr(), c"配信者本人も一覧に入れる".as_ptr());
            obs::obs_properties_add_color(p, c"text_color".as_ptr(), c"名前の色".as_ptr());
            obs::obs_properties_add_color(p, c"name_color".as_ptr(), c"数の色".as_ptr());
        }
    }
    obs::obs_properties_add_int(p, c"outline".as_ptr(), c"ふちの太さ（0 でなし）".as_ptr(), 0, 8, 1);
    obs::obs_properties_add_color(p, c"outline_color".as_ptr(), c"ふちの色".as_ptr());
    obs::obs_properties_add_color_alpha(p, c"back".as_ptr(), c"下地の色と濃さ（積む形・一覧だけ）".as_ptr());
    if kind == Kind::Comments {
        obs::obs_properties_add_int(p, c"expire".as_ptr(), c"コメントを消すまでの秒数（積む形だけ。0 で消さない）".as_ptr(), 0, 3600, 1);
    }
    obs::obs_properties_add_bool(p, c"show_status".as_ptr(), c"つながるまでの様子を画面に出す".as_ptr());
    obs::obs_properties_add_button(p, c"test".as_ptr(), c"テストのコメントを流す".as_ptr(), on_test);
    match kind {
        Kind::Comments => obs::obs_properties_add_button(p, c"clear".as_ptr(), c"表示を消す".as_ptr(), on_clear_comments),
        Kind::People => obs::obs_properties_add_button(p, c"clear".as_ptr(), c"一覧を最初からにする".as_ptr(), on_clear_people),
    };
    p
}

/// 入口に渡す呼び出し先（コメント表示、コメントした人の一覧）。
pub fn kinds() -> [KindApi; 2] {
    use std::mem::transmute;
    type Create = unsafe extern "C" fn(*mut Data, *mut Source) -> *mut c_void;
    unsafe {
        let comments = KindApi {
            create: transmute(create_comments as Create),
            destroy,
            width: Some(width),
            height: Some(height),
            defaults: transmute(defaults_comments as unsafe extern "C" fn(*mut Data)),
            properties: transmute(properties as unsafe extern "C" fn(*mut c_void) -> *mut Props),
            update: transmute(update as unsafe extern "C" fn(*mut c_void, *mut Data)),
            tick: Some(tick),
            render: Some(render),
        };
        let people = KindApi {
            create: transmute(create_people as Create),
            defaults: transmute(defaults_people as unsafe extern "C" fn(*mut Data)),
            ..comments
        };
        [comments, people]
    }
}
