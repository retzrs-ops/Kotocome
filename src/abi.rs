//! 入口（kotocome.dll）と中身（kotocome_core.dll）の約束。両方がこのファイルをそのまま使う。
//! ここを変えたら ABI を上げる。入口は ABI の合わない中身を読み込まない。
#![allow(dead_code)]
use std::ffi::{c_char, c_void};

pub const ABI: u32 = 1;
/// 中身が出す関数の名前：`extern "C" fn(abi: u32) -> *const CoreApi`
pub const ENTRY: &[u8] = b"kotocome_core\0";

/// ソースの種類。`CoreApi::kinds` の添え字。
pub const COMMENTS: usize = 0;
pub const PEOPLE: usize = 1;
pub const VOICE: usize = 2;

/// ソース1種類ぶんの呼び出し先。`data` は `create` が返した物。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KindApi {
    pub create: unsafe extern "C" fn(settings: *mut c_void, source: *mut c_void) -> *mut c_void,
    pub destroy: unsafe extern "C" fn(data: *mut c_void),
    pub width: Option<unsafe extern "C" fn(data: *mut c_void) -> u32>,
    pub height: Option<unsafe extern "C" fn(data: *mut c_void) -> u32>,
    pub defaults: unsafe extern "C" fn(settings: *mut c_void),
    pub properties: unsafe extern "C" fn(data: *mut c_void) -> *mut c_void,
    pub update: unsafe extern "C" fn(data: *mut c_void, settings: *mut c_void),
    pub tick: Option<unsafe extern "C" fn(data: *mut c_void, seconds: f32)>,
    pub render: Option<unsafe extern "C" fn(data: *mut c_void, effect: *mut c_void)>,
}

#[repr(C)]
pub struct CoreApi {
    pub abi: u32,
    /// 中身の版（表示用）
    pub version: *const c_char,
    /// 最初に1回。`data_dir` は声のデータのあるフォルダ（UTF-8）。
    pub init: unsafe extern "C" fn(data_dir: *const c_char),
    /// 入れ替えられる時と OBS が終わる時。受信を止める（待たない）。
    pub shutdown: unsafe extern "C" fn(),
    pub kinds: [KindApi; 3],
}

unsafe impl Sync for CoreApi {}
unsafe impl Send for CoreApi {}
