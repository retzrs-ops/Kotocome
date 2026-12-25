//! 色つきの絵文字を描く。Direct2D と DirectWrite で WIC のビットマップに描き、
//! OBS に渡せる BGRA（アルファ乗算済み）の画素にする。GDI の白黒の文字とは別の経路。
use crate::draw::Image;
use windows::core::{w, Result};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICImagingFactory, GUID_WICPixelFormat32bppPBGRA,
    WICBitmapCacheOnLoad,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};

/// 1つの絵文字（文字列）を、色つきで `size` 画素の字の大きさに描く。
/// 絵文字フォント（Segoe UI Emoji）で描くので、字形がない字は空に近い絵になる。
pub fn render(text: &str, size: f32) -> Result<Image> {
    unsafe { render_unsafe(text, size) }
}

unsafe fn render_unsafe(text: &str, size: f32) -> Result<Image> {
    // 同じ呼び出しが何度来ても、COM の初期化は1回で足りる。既に済んでいても無害。
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

    let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

    // 字の周りに余白を持たせる。絵文字は字の枠より少し大きく描かれることがあるため。
    let side = (size * 1.5).ceil().max(8.0) as u32;
    let bitmap = wic.CreateBitmap(side, side, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;

    let props = D2D1_RENDER_TARGET_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        ..Default::default()
    };
    let target = d2d.CreateWicBitmapRenderTarget(&bitmap, &props)?;

    let format = dwrite.CreateTextFormat(
        w!("Segoe UI Emoji"),
        None,
        DWRITE_FONT_WEIGHT_NORMAL,
        DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_STRETCH_NORMAL,
        size,
        w!("ja-JP"),
    )?;
    let white = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    let brush = target.CreateSolidColorBrush(&white, None)?;

    let clear = D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    let wide: Vec<u16> = text.encode_utf16().collect();
    let rect = D2D_RECT_F { left: 0.0, top: 0.0, right: side as f32, bottom: side as f32 };

    target.BeginDraw();
    target.Clear(Some(&clear));
    target.DrawText(
        &wide,
        &format,
        &rect,
        &brush,
        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        DWRITE_MEASURING_MODE_NATURAL,
    );
    target.EndDraw(None, None)?;

    let stride = side * 4;
    let mut pixels = vec![0u8; (stride * side) as usize];
    bitmap.CopyPixels(std::ptr::null(), stride, &mut pixels)?;
    Ok(Image { width: side, height: side, pixels })
}

#[cfg(test)]
mod tests {
    use super::render;

    #[test]
    fn grinning_face_has_colored_pixels() {
        let image = render("\u{1F600}", 32.0).expect("色つき絵文字の描画");
        let opaque: Vec<&[u8]> = image.pixels.chunks_exact(4).filter(|p| p[3] > 0).collect();
        assert!(!opaque.is_empty(), "透明でない画素がない");
        // 白黒ではなく色がある（BGR のどれかが他と違う画素がある）
        assert!(opaque.iter().any(|p| p[0] != p[1] || p[1] != p[2]), "色がない");
    }
}
