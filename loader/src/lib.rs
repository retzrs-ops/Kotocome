//! コトコメの入口。OBS が読み込むのはこの DLL だけで、仕事は中身（kotocome_core.dll）がする。
//!
//! 中身のファイルが置き換わると、OBS を開いたまま読み込み直す：
//!   1. 新しい中身を別の名前で写して読み込む（元のファイルはいつでも上書きできる）
//!   2. 古い中身のソースを片づけ、同じ設定で新しい中身のソースを作り直す
//! 古い中身は外さない（残ったスレッドや設定画面のボタンが、消えたコードを踏まないように）。
//! そのぶん、更新1回につき数 MB が OBS を閉じるまで残る。
#[path = "../../src/abi.rs"]
mod abi;

use abi::{CoreApi, KindApi};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, SystemTime};

const LOG_WARNING: c_int = 200;
const LOG_INFO: c_int = 300;

type Cb<A, R> = Option<unsafe extern "C" fn(A) -> R>;

/// `struct obs_source_info` の先頭から icon_type まで。大きさを一緒に渡すので、後ろは要らない。
#[repr(C)]
struct SourceInfo {
    id: *const c_char,
    kind: c_int,
    output_flags: u32,
    get_name: Cb<*mut c_void, *const c_char>,
    create: Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void>,
    destroy: Cb<*mut c_void, ()>,
    get_width: Cb<*mut c_void, u32>,
    get_height: Cb<*mut c_void, u32>,
    get_defaults: Cb<*mut c_void, ()>,
    get_properties: Cb<*mut c_void, *mut c_void>,
    update: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    activate: usize,
    deactivate: usize,
    show: usize,
    hide: usize,
    video_tick: Option<unsafe extern "C" fn(*mut c_void, f32)>,
    video_render: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    /// filter_video 〜 filter_remove
    unused1: [usize; 11],
    type_data: usize,
    free_type_data: usize,
    /// audio_render 〜 audio_mix
    unused2: [usize; 7],
    icon_type: c_int,
}

#[link(name = "obs", kind = "raw-dylib")]
extern "C" {
    fn blog(level: c_int, format: *const c_char, ...);
    fn bfree(ptr: *mut c_void);
    fn obs_register_source_s(info: *const SourceInfo, size: usize);
    fn obs_find_module_file(module: *mut c_void, file: *const c_char) -> *mut c_char;
    fn obs_source_get_settings(source: *mut c_void) -> *mut c_void;
    fn obs_data_release(data: *mut c_void);
    fn obs_properties_create() -> *mut c_void;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleExW(flags: u32, name: *const u16, module: *mut *mut c_void) -> i32;
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

fn log(level: c_int, text: &str) {
    if let Ok(line) = CString::new(format!("[kotocome] {text}")) {
        unsafe { blog(level, c"%s".as_ptr(), line.as_ptr()) }
    }
}

/// OBS から見たソース1つ。中身が入れ替わっても、これは同じ物のまま。
struct Wrap {
    kind: usize,
    source: *mut c_void,
    /// 中身が作った物。中身がまだ無い間と、入れ替えの途中は null。
    data: *mut c_void,
}

struct Global {
    core: Option<&'static CoreApi>,
    wraps: Vec<*mut Wrap>,
}

unsafe impl Send for Global {}
unsafe impl Sync for Global {}

static GLOBAL: RwLock<Global> = RwLock::new(Global { core: None, wraps: Vec::new() });
/// 入れ替えと、ソースを消すのを同時にしない（片づけの途中でソースが消えないように）。
static SWAP: Mutex<()> = Mutex::new(());
static MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
static STOP: AtomicBool = AtomicBool::new(false);
static SERIAL: AtomicU32 = AtomicU32::new(0);
static PATHS: OnceLock<Option<(PathBuf, PathBuf)>> = OnceLock::new();

fn read() -> std::sync::RwLockReadGuard<'static, Global> {
    GLOBAL.read().unwrap_or_else(|e| e.into_inner())
}

fn write() -> std::sync::RwLockWriteGuard<'static, Global> {
    GLOBAL.write().unwrap_or_else(|e| e.into_inner())
}

fn swap_lock() -> MutexGuard<'static, ()> {
    SWAP.lock().unwrap_or_else(|e| e.into_inner())
}

/// 中身の呼び出し先と、中身の作った物。どちらかが無ければ None。
unsafe fn target(g: &Global, wrap: *mut c_void) -> Option<(KindApi, *mut c_void)> {
    let wrap = &*(wrap as *const Wrap);
    let core = g.core?;
    (!wrap.data.is_null()).then(|| (core.kinds[wrap.kind], wrap.data))
}

unsafe fn make(core: &CoreApi, wrap: &mut Wrap, settings: *mut c_void) {
    wrap.data = (core.kinds[wrap.kind].create)(settings, wrap.source);
}

unsafe extern "C" fn create<const K: usize>(settings: *mut c_void, source: *mut c_void) -> *mut c_void {
    let wrap = Box::into_raw(Box::new(Wrap { kind: K, source, data: std::ptr::null_mut() }));
    let mut g = write();
    if let Some(core) = g.core {
        make(core, &mut *wrap, settings);
    }
    g.wraps.push(wrap);
    wrap as *mut c_void
}

unsafe extern "C" fn destroy(data: *mut c_void) {
    if data.is_null() {
        return;
    }
    let _swap = swap_lock();
    let wrap = data as *mut Wrap;
    let mut g = write();
    g.wraps.retain(|&w| w != wrap);
    let core = g.core;
    drop(g);
    let wrap = Box::from_raw(wrap);
    if let (Some(core), false) = (core, wrap.data.is_null()) {
        (core.kinds[wrap.kind].destroy)(wrap.data);
    }
}

unsafe extern "C" fn width(data: *mut c_void) -> u32 {
    let g = read();
    target(&g, data).and_then(|(k, d)| k.width.map(|f| f(d))).unwrap_or(0)
}

unsafe extern "C" fn height(data: *mut c_void) -> u32 {
    let g = read();
    target(&g, data).and_then(|(k, d)| k.height.map(|f| f(d))).unwrap_or(0)
}

unsafe extern "C" fn defaults<const K: usize>(settings: *mut c_void) {
    let g = read();
    if let Some(core) = g.core {
        (core.kinds[K].defaults)(settings);
    }
}

unsafe extern "C" fn properties(data: *mut c_void) -> *mut c_void {
    let g = read();
    if !data.is_null() {
        if let Some((k, d)) = target(&g, data) {
            return (k.properties)(d);
        }
    }
    obs_properties_create()
}

unsafe extern "C" fn update(data: *mut c_void, settings: *mut c_void) {
    let g = read();
    if let Some((k, d)) = target(&g, data) {
        (k.update)(d, settings);
    }
}

unsafe extern "C" fn tick(data: *mut c_void, seconds: f32) {
    let g = read();
    if let Some((k, d)) = target(&g, data) {
        if let Some(f) = k.tick {
            f(d, seconds);
        }
    }
}

unsafe extern "C" fn render(data: *mut c_void, effect: *mut c_void) {
    let g = read();
    if let Some((k, d)) = target(&g, data) {
        if let Some(f) = k.render {
            f(d, effect);
        }
    }
}

unsafe extern "C" fn name<const K: usize>(_: *mut c_void) -> *const c_char {
    [c"コトコメ：コメント表示", c"コトコメ：コメントした人の一覧", c"コトコメ：読み上げ"][K].as_ptr()
}

unsafe fn register() {
    const VIDEO: u32 = 1 << 0;
    const AUDIO: u32 = 1 << 1;
    let mut info = SourceInfo {
        id: c"kotocome_comments".as_ptr(),
        kind: 0,
        output_flags: VIDEO,
        get_name: Some(name::<{ abi::COMMENTS }>),
        create: Some(create::<{ abi::COMMENTS }>),
        destroy: Some(destroy),
        get_width: Some(width),
        get_height: Some(height),
        get_defaults: Some(defaults::<{ abi::COMMENTS }>),
        get_properties: Some(properties),
        update: Some(update),
        activate: 0,
        deactivate: 0,
        show: 0,
        hide: 0,
        video_tick: Some(tick),
        video_render: Some(render),
        unused1: [0; 11],
        type_data: 0,
        free_type_data: 0,
        unused2: [0; 7],
        icon_type: 10, // 文字
    };
    let size = std::mem::size_of::<SourceInfo>();
    obs_register_source_s(&info, size);
    info.id = c"kotocome_people".as_ptr();
    info.get_name = Some(name::<{ abi::PEOPLE }>);
    info.create = Some(create::<{ abi::PEOPLE }>);
    info.get_defaults = Some(defaults::<{ abi::PEOPLE }>);
    obs_register_source_s(&info, size);
    info.id = c"kotocome_voice".as_ptr();
    info.output_flags = AUDIO;
    info.get_name = Some(name::<{ abi::VOICE }>);
    info.create = Some(create::<{ abi::VOICE }>);
    info.get_defaults = Some(defaults::<{ abi::VOICE }>);
    info.get_width = None;
    info.get_height = None;
    info.video_tick = None;
    info.video_render = None;
    info.icon_type = 5; // 音の出力
    obs_register_source_s(&info, size);
}

unsafe fn find(file: &CStr) -> Option<PathBuf> {
    let found = obs_find_module_file(MODULE.load(Ordering::Relaxed), file.as_ptr());
    if found.is_null() {
        return None;
    }
    let path = PathBuf::from(CStr::from_ptr(found).to_string_lossy().into_owned());
    bfree(found as *mut c_void);
    Some(path)
}

/// （声のデータのフォルダ、中身のファイル）。
fn paths() -> Option<&'static (PathBuf, PathBuf)> {
    PATHS.get_or_init(|| unsafe {
        let data = match find(c"core/kotocome_core.dll") {
            Some(core) => core.parent()?.parent()?.to_path_buf(),
            None => find(c"yomi/config.json")?.parent()?.parent()?.to_path_buf(),
        };
        let core = data.join("core").join("kotocome_core.dll");
        Some((data, core))
    }).as_ref()
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// 読み込む用の写しを置く場所。前の回の残りは、消せる物だけ消す。
fn run_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("kotocome-run");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn clean_run_dir() {
    if let Ok(entries) = std::fs::read_dir(run_dir()) {
        for entry in entries.flatten() {
            // ほかの OBS が使っている物は消せないので、そのまま残る
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// ファイルが変わったかを見る目印（大きさと更新時刻）。
fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// 中身を読み込み、動いているソースをそちらへ移す。
fn load(data_dir: &Path, file: &Path) -> Result<String, String> {
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let copy = run_dir().join(format!("core-{}-{serial}.dll", std::process::id()));
    std::fs::copy(file, &copy).map_err(|e| format!("写せません: {e}"))?;
    let core: &'static CoreApi = unsafe {
        let handle = LoadLibraryW(wide(&copy).as_ptr());
        if handle.is_null() {
            return Err(format!("読み込めません（{}）", std::io::Error::last_os_error()));
        }
        let entry = GetProcAddress(handle, abi::ENTRY.as_ptr());
        if entry.is_null() {
            FreeLibrary(handle);
            return Err("コトコメの中身ではありません".into());
        }
        let entry: unsafe extern "C" fn(u32) -> *const CoreApi = std::mem::transmute(entry);
        let api = entry(abi::ABI);
        if api.is_null() || (*api).abi != abi::ABI {
            FreeLibrary(handle);
            return Err("入口と版が合いません。OBS を閉じて、インストーラで入れ直してください".into());
        }
        &*api
    };
    let version = unsafe { CStr::from_ptr(core.version) }.to_string_lossy().into_owned();
    let dir = CString::new(data_dir.to_string_lossy().as_bytes()).map_err(|_| "フォルダの名前が使えません".to_string())?;
    unsafe {
        (core.init)(dir.as_ptr());
        let _swap = swap_lock();
        // 1. 古い中身の物を取り上げる。ここからは、OBS が呼んでも何もしない
        let mut g = write();
        let old = g.core.replace(core);
        let taken: Vec<(usize, *mut c_void)> = g.wraps.iter().map(|&w| ((*w).kind, std::mem::replace(&mut (*w).data, std::ptr::null_mut()))).collect();
        drop(g);
        // 2. 古い中身に片づけさせる（スレッドが止まるのを待つので、鍵は持たない）
        if let Some(old) = old {
            for (kind, data) in taken {
                if !data.is_null() {
                    (old.kinds[kind].destroy)(data);
                }
            }
            (old.shutdown)();
        }
        // 3. 同じ設定で、新しい中身に作らせる
        let g = write();
        for &w in &g.wraps {
            if (*w).data.is_null() {
                let settings = obs_source_get_settings((*w).source);
                make(core, &mut *w, settings);
                obs_data_release(settings);
            }
        }
    }
    Ok(version)
}

/// 中身のファイルを見張り、置き換わったら読み込み直す。
fn watch(data_dir: PathBuf, file: PathBuf, mut loaded: Option<(u64, SystemTime)>) {
    let mut seen = loaded;
    while !STOP.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(1000));
        let now = stamp(&file);
        // 書いている途中を読まないように、2回つづけて同じになるまで待つ
        let settled = now.is_some() && now == seen;
        seen = now;
        if !settled || now == loaded {
            continue;
        }
        loaded = now;
        match std::panic::catch_unwind(|| load(&data_dir, &file)) {
            Ok(Ok(version)) => log(LOG_INFO, &format!("開いたまま更新しました（{version}）")),
            Ok(Err(e)) => log(LOG_WARNING, &format!("更新できません。前の物で動き続けます: {e}")),
            Err(_) => log(LOG_WARNING, "更新の途中で失敗しました"),
        }
    }
}

#[no_mangle]
pub extern "C" fn obs_module_set_pointer(module: *mut c_void) {
    MODULE.store(module, Ordering::Relaxed);
}

/// 作った時の libobs の版。OBS 30 以降で読み込める。
#[no_mangle]
pub extern "C" fn obs_module_ver() -> u32 {
    30 << 24
}

#[no_mangle]
pub extern "C" fn obs_module_name() -> *const c_char {
    c"コトコメ".as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_description() -> *const c_char {
    c"コメントの表示・コメントした人の一覧・読み上げ（chibi-tts）".as_ptr()
}

#[no_mangle]
pub extern "C" fn obs_module_load() -> bool {
    unsafe {
        // 見張りのスレッドが動いたまま DLL だけ外されると落ちるので、OBS が終わるまで外させない
        let mut handle = std::ptr::null_mut();
        GetModuleHandleExW(0x1 | 0x4, obs_module_load as *const u16, &mut handle);
        register();
    }
    log(LOG_INFO, concat!("入口を読み込みました（", env!("CARGO_PKG_VERSION"), "）"));
    let Some((data_dir, file)) = paths().cloned() else {
        log(LOG_WARNING, "データのフォルダが見つかりません。インストーラで入れ直してください");
        return true;
    };
    clean_run_dir();
    let mut loaded = stamp(&file);
    match std::panic::catch_unwind(|| load(&data_dir, &file)) {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => {
            log(LOG_WARNING, &format!("中身を読み込めません（{}）: {e}", file.display()));
            loaded = None;
        }
        Err(_) => log(LOG_WARNING, "中身の読み込みの途中で失敗しました"),
    }
    std::thread::spawn(move || watch(data_dir, file, loaded));
    true
}

#[no_mangle]
pub extern "C" fn obs_module_unload() {
    STOP.store(true, Ordering::Relaxed);
    if let Some(core) = read().core {
        unsafe { (core.shutdown)() };
    }
}
