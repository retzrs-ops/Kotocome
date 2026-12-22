//! OBS（libobs）との受け渡し。要る分だけを手で書いてある。
#![allow(dead_code)]
use std::ffi::{c_char, c_int, c_void, CStr, CString};

pub enum Data {}
pub enum Source {}
pub enum Props {}
pub enum Prop {}
pub enum Texture {}
pub enum Module {}
pub enum Effect {}
pub enum Param {}

pub const LOG_ERROR: c_int = 100;
pub const LOG_WARNING: c_int = 200;
pub const LOG_INFO: c_int = 300;

pub const SOURCE_TYPE_INPUT: c_int = 0;
pub const SOURCE_VIDEO: u32 = 1 << 0;
pub const SOURCE_AUDIO: u32 = 1 << 1;
pub const ICON_AUDIO_OUTPUT: c_int = 5;
pub const ICON_TEXT: c_int = 10;

pub const TEXT_DEFAULT: c_int = 0;
pub const TEXT_INFO: c_int = 3;
pub const COMBO_TYPE_LIST: c_int = 2;
pub const COMBO_FORMAT_INT: c_int = 1;
pub const COMBO_FORMAT_STRING: c_int = 3;

pub const GS_BGRA: c_int = 5;
pub const GS_DYNAMIC: u32 = 1 << 1;
pub const GS_BLEND_ONE: c_int = 1;
pub const GS_BLEND_INVSRCALPHA: c_int = 5;

pub const SPEAKERS_MONO: c_int = 1;
pub const AUDIO_FORMAT_FLOAT: c_int = 4;

type Cb<A, R> = Option<unsafe extern "C" fn(A) -> R>;
pub type Clicked = unsafe extern "C" fn(*mut Props, *mut Prop, *mut c_void) -> bool;

/// `struct obs_source_info` の先頭から icon_type まで。大きさを一緒に渡すので、後ろは要らない。
#[repr(C)]
pub struct SourceInfo {
    pub id: *const c_char,
    pub kind: c_int,
    pub output_flags: u32,
    pub get_name: Cb<*mut c_void, *const c_char>,
    pub create: Option<unsafe extern "C" fn(*mut Data, *mut Source) -> *mut c_void>,
    pub destroy: Cb<*mut c_void, ()>,
    pub get_width: Cb<*mut c_void, u32>,
    pub get_height: Cb<*mut c_void, u32>,
    pub get_defaults: Cb<*mut Data, ()>,
    pub get_properties: Cb<*mut c_void, *mut Props>,
    pub update: Option<unsafe extern "C" fn(*mut c_void, *mut Data)>,
    pub activate: usize,
    pub deactivate: usize,
    pub show: usize,
    pub hide: usize,
    pub video_tick: Option<unsafe extern "C" fn(*mut c_void, f32)>,
    pub video_render: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    /// filter_video 〜 filter_remove
    pub unused1: [usize; 11],
    pub type_data: usize,
    pub free_type_data: usize,
    /// audio_render 〜 audio_mix
    pub unused2: [usize; 7],
    pub icon_type: c_int,
}

#[repr(C)]
pub struct SourceAudio {
    pub data: [*const u8; 8],
    pub frames: u32,
    pub speakers: c_int,
    pub format: c_int,
    pub samples_per_sec: u32,
    pub timestamp: u64,
}

#[link(name = "obs", kind = "raw-dylib")]
extern "C" {
    pub fn blog(level: c_int, format: *const c_char, ...);
    pub fn bfree(ptr: *mut c_void);
    pub fn os_gettime_ns() -> u64;
    pub fn obs_register_source_s(info: *const SourceInfo, size: usize);
    pub fn obs_find_module_file(module: *mut Module, file: *const c_char) -> *mut c_char;

    pub fn obs_data_create() -> *mut Data;
    pub fn obs_data_release(data: *mut Data);
    pub fn obs_data_get_string(data: *mut Data, name: *const c_char) -> *const c_char;
    pub fn obs_data_get_int(data: *mut Data, name: *const c_char) -> i64;
    pub fn obs_data_get_bool(data: *mut Data, name: *const c_char) -> bool;
    pub fn obs_data_get_obj(data: *mut Data, name: *const c_char) -> *mut Data;
    pub fn obs_data_set_string(data: *mut Data, name: *const c_char, value: *const c_char);
    pub fn obs_data_set_int(data: *mut Data, name: *const c_char, value: i64);
    pub fn obs_data_set_default_string(data: *mut Data, name: *const c_char, value: *const c_char);
    pub fn obs_data_set_default_int(data: *mut Data, name: *const c_char, value: i64);
    pub fn obs_data_set_default_bool(data: *mut Data, name: *const c_char, value: bool);
    pub fn obs_data_set_default_obj(data: *mut Data, name: *const c_char, value: *mut Data);

    pub fn obs_properties_create() -> *mut Props;
    pub fn obs_properties_add_text(p: *mut Props, name: *const c_char, text: *const c_char, kind: c_int) -> *mut Prop;
    pub fn obs_properties_add_int(p: *mut Props, name: *const c_char, text: *const c_char, min: c_int, max: c_int, step: c_int) -> *mut Prop;
    pub fn obs_properties_add_bool(p: *mut Props, name: *const c_char, text: *const c_char) -> *mut Prop;
    pub fn obs_properties_add_color(p: *mut Props, name: *const c_char, text: *const c_char) -> *mut Prop;
    pub fn obs_properties_add_color_alpha(p: *mut Props, name: *const c_char, text: *const c_char) -> *mut Prop;
    pub fn obs_properties_add_font(p: *mut Props, name: *const c_char, text: *const c_char) -> *mut Prop;
    pub fn obs_properties_add_list(p: *mut Props, name: *const c_char, text: *const c_char, kind: c_int, format: c_int) -> *mut Prop;
    pub fn obs_properties_add_button(p: *mut Props, name: *const c_char, text: *const c_char, cb: Clicked) -> *mut Prop;
    pub fn obs_properties_add_button2(p: *mut Props, name: *const c_char, text: *const c_char, cb: Clicked, data: *mut c_void) -> *mut Prop;
    pub fn obs_property_list_add_string(p: *mut Prop, name: *const c_char, value: *const c_char) -> usize;
    pub fn obs_property_list_add_int(p: *mut Prop, name: *const c_char, value: i64) -> usize;

    pub fn obs_source_get_settings(source: *mut Source) -> *mut Data;
    pub fn obs_source_draw(tex: *mut Texture, x: c_int, y: c_int, cx: u32, cy: u32, flip: bool);
    pub fn obs_source_output_audio(source: *mut Source, audio: *const SourceAudio);
    pub fn obs_source_set_monitoring_type(source: *mut Source, kind: c_int);

    pub fn obs_enter_graphics();
    pub fn obs_leave_graphics();
    pub fn gs_texture_create(w: u32, h: u32, format: c_int, levels: u32, data: *const *const u8, flags: u32) -> *mut Texture;
    pub fn gs_texture_destroy(tex: *mut Texture);
    pub fn gs_texture_set_image(tex: *mut Texture, data: *const u8, linesize: u32, invert: bool);
    pub fn gs_blend_state_push();
    pub fn gs_blend_state_pop();
    pub fn gs_blend_function(src: c_int, dest: c_int);
    pub fn gs_matrix_push();
    pub fn gs_matrix_pop();
    pub fn gs_matrix_translate3f(x: f32, y: f32, z: f32);
    pub fn gs_get_effect() -> *mut Effect;
    pub fn gs_effect_get_param_by_name(effect: *const Effect, name: *const c_char) -> *mut Param;
    pub fn gs_effect_set_texture(param: *mut Param, tex: *mut Texture);
    pub fn gs_effect_set_texture_srgb(param: *mut Param, tex: *mut Texture);
    pub fn gs_draw_sprite_subregion(tex: *mut Texture, flip: u32, x: u32, y: u32, cx: u32, cy: u32);
    pub fn gs_enable_framebuffer_srgb(enable: bool);
    pub fn gs_framebuffer_srgb_enabled() -> bool;
    pub fn gs_get_linear_srgb() -> bool;
}

pub fn log(level: c_int, text: &str) {
    if let Ok(line) = CString::new(format!("[kotocome] {text}")) {
        unsafe { blog(level, c"%s".as_ptr(), line.as_ptr()) }
    }
}

pub fn info(text: &str) {
    log(LOG_INFO, text)
}

pub fn warn(text: &str) {
    log(LOG_WARNING, text)
}

/// 設定の文字。
pub unsafe fn string(data: *mut Data, name: &CStr) -> String {
    let p = obs_data_get_string(data, name.as_ptr());
    if p.is_null() {
        return String::new();
    }
    CStr::from_ptr(p).to_string_lossy().into_owned()
}

pub unsafe fn set_string(data: *mut Data, name: &CStr, value: &str) {
    if let Ok(v) = CString::new(value) {
        obs_data_set_string(data, name.as_ptr(), v.as_ptr());
    }
}

pub unsafe fn int(data: *mut Data, name: &CStr) -> i64 {
    obs_data_get_int(data, name.as_ptr())
}

pub unsafe fn flag(data: *mut Data, name: &CStr) -> bool {
    obs_data_get_bool(data, name.as_ptr())
}

/// 呼び出しの中で起きた失敗を OBS まで飛ばさない（飛ばすと OBS ごと落ちる）。
pub fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(_) => {
            warn("内部で失敗しました（続けます）");
            fallback
        }
    }
}
