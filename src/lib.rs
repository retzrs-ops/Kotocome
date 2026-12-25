//! コトコメの中身：コメントを受け、表示・コメントした人の一覧・読み上げをする。
//! OBS が直接読むのは入口（loader/、kotocome.dll）で、これはその入口から呼ばれる。
//! 入口は、このファイルが置き換わると OBS を開いたまま読み込み直す。
mod abi;
mod chat;
mod draw;
mod emoji;
mod hub;
mod obs;
mod pic;
mod speak;
mod theme;
mod view;
mod voice;
mod words;

use abi::CoreApi;
use std::ffi::{c_char, CStr};
use std::path::PathBuf;
use std::sync::OnceLock;

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static API: OnceLock<CoreApi> = OnceLock::new();

/// 声のデータ（voices・yomi）が入っているフォルダ。
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("KOTOCOME_DATA") {
        return Some(dir.into());
    }
    DATA_DIR.get().cloned()
}

unsafe extern "C" fn init(data_dir: *const c_char) {
    obs::guard((), || {
        if !data_dir.is_null() {
            let _ = DATA_DIR.set(PathBuf::from(CStr::from_ptr(data_dir).to_string_lossy().into_owned()));
        }
        obs::info(concat!("中身を読み込みました（", env!("CARGO_PKG_VERSION"), "）"));
    })
}

unsafe extern "C" fn shutdown() {
    obs::guard((), hub::stop)
}

/// 入口が最初に呼ぶ。約束（ABI）が合わなければ何も渡さない。
#[no_mangle]
pub extern "C" fn kotocome_core(abi: u32) -> *const CoreApi {
    if abi != abi::ABI {
        return std::ptr::null();
    }
    API.get_or_init(|| {
        let [comments, people] = view::kinds();
        CoreApi {
            abi: abi::ABI,
            version: concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr() as *const c_char,
            init,
            shutdown,
            kinds: [comments, people, speak::kind()],
        }
    })
}
