//! テンプレート（見た目の組み合わせ）。値はコードに持つ。
//! 最初の3つ（ネオン、ポップ、墨）は `templates/` の JSON と同じ値の控え。
//! 実行時にファイルは読まない。色は R, G, B、下地は R, G, B, 濃さ（0〜255）。
use crate::draw::{self, Image, Panel, Pattern, PatternKind, Row, Style};

/// 設定画面の一覧に出す名前。添字がそのまま設定の値になる（0 は「自分で決める」）。
pub const NAMES: [&str; 13] = [
    "自分で決める（下の項目）",
    "ネオン",
    "ポップ",
    "墨",
    "ガラス札",
    "パステル帯",
    "夜空の帯",
    "レトロ札",
    "かわいい札",
    "シンプル",
    "ゴールド札",
    "吹き出し",
    "ネオン吹き出し",
];

pub struct Theme {
    pub face: &'static str,
    pub size: i32,
    pub bold: bool,
    pub name_color: [u8; 3],
    pub text_color: [u8; 3],
    pub outline_color: [u8; 3],
    pub outline: i32,
    /// 下地（積む形・一覧のとき、または札・帯の地）
    pub back: [u8; 4],
    pub panel: Panel,
    pub radius: i32,
    /// 帯の名前の部分の地の色
    pub strip_color: [u8; 3],
    pub margin: i32,
    /// 背景の柄（パネルの上に敷く）
    pub pattern: Pattern,
}

/// 添字に対応するテンプレート。0 や範囲外は `None`（OBS の項目の値をそのまま使う）。
pub fn get(index: i64) -> Option<Theme> {
    let t = |face, size, bold, name_color, text_color, outline_color, outline, back, panel, radius, strip_color, margin| Theme {
        face,
        size,
        bold,
        name_color,
        text_color,
        outline_color,
        outline,
        back,
        panel,
        radius,
        strip_color,
        margin,
        pattern: Pattern::NONE,
    };
    let none = Panel::None;
    let chip = Panel::Chip;
    let band = Panel::Band;
    let bubble = Panel::Bubble;
    let black = [0x00, 0x00, 0x00];
    Some(match index {
        // 夜のネオン：シアンの名前と紫の縁（templates/neon.json）
        1 => t("Yu Gothic UI", 40, true, [0x5E, 0xE7, 0xFF], [0xFF; 3], [0x3B, 0x07, 0x64], 3, [0x0A, 0x01, 0x18, 170], none, 0, black, 0),
        // ポップ：黄色の名前と赤い縁（templates/pop.json）
        2 => t("Meiryo UI", 40, true, [0xFF, 0xD9, 0x3D], [0xFF; 3], [0xE6, 0x39, 0x46], 3, [0x1D, 0x35, 0x57, 200], none, 0, black, 0),
        // 和風：墨の地に朱の名前、白い文字（templates/sumi.json）
        3 => t("Yu Mincho", 40, false, [0xE4, 0x57, 0x2E], [0xF5, 0xF0, 0xE1], [0x11; 3], 3, [0x1A, 0x1A, 0x1A, 200], none, 0, black, 0),
        // 半透明の白い札に濃い文字。明るい場所でも読める
        4 => t("Yu Gothic UI", 40, false, [0x3A, 0x50, 0x6B], [0x1B, 0x1B, 0x1B], [0xFF; 3], 2, [0xFF, 0xFF, 0xFF, 150], chip, 12, black, 4),
        // 淡いピンクの名前の帯と、白い本文。ふちなし
        // 点の柄を薄く敷く（桃色の点）
        5 => Theme {
            pattern: Pattern { kind: PatternKind::Dots, rgb: [0xFF, 0x8F, 0xB0], alpha: 60 },
            ..t("Meiryo UI", 40, false, [0x5A, 0x2A, 0x3C], [0x3D, 0x2B, 0x33], [0x00; 3], 0, [0xFF, 0xF5, 0xF8, 200], band, 12, [0xFF, 0xB7, 0xC5], 4)
        },
        // 夜空の帯。金色の名前の地に濃い文字
        // 白い細い斜めの線を、夜空に薄く
        6 => Theme {
            pattern: Pattern { kind: PatternKind::Stripes, rgb: [0xFF; 3], alpha: 20 },
            ..t("Yu Gothic UI", 40, true, [0x1B, 0x1B, 0x3A], [0xEA, 0xF0, 0xFF], [0x00; 3], 0, [0x10, 0x18, 0x30, 210], band, 10, [0xF7, 0xC9, 0x48], 4)
        },
        // 黒の札に黄色の名前。ふちはマゼンタ
        7 => t("Yu Gothic UI", 40, true, [0xFF, 0xE0, 0x66], [0xFF; 3], [0xFF, 0x3D, 0xA5], 2, [0x20, 0x10, 0x20, 220], chip, 4, black, 4),
        // 桃色の札に濃い紫の文字。丸みを強く
        8 => t("Meiryo UI", 40, false, [0xFF; 3], [0x4A, 0x19, 0x42], [0x00; 3], 0, [0xFF, 0x8F, 0xAB, 230], chip, 16, black, 4),
        // パネルなし。白い文字に黒いふち（既存の見た目に近い、読みやすさ優先）
        9 => t("Yu Gothic UI", 40, true, [0xFF, 0xD1, 0x66], [0xFF; 3], [0x00; 3], 3, [0x00, 0x00, 0x00, 0], none, 0, black, 0),
        // 黒い札に金色の文字。細いふち
        // 金色のリボンの帯を、黒い札に薄く
        10 => Theme {
            pattern: Pattern { kind: PatternKind::Ribbon, rgb: [0xFF, 0xD7, 0x00], alpha: 26 },
            ..t("Yu Gothic UI", 40, false, [0xFF, 0xD7, 0x00], [0xFF, 0xF8, 0xE7], [0x8B, 0x69, 0x14], 2, [0x1A, 0x1A, 0x1A, 200], chip, 10, black, 4)
        },
        // 白い吹き出しに濃い文字。しっぽつき
        11 => t("Meiryo UI", 40, false, [0xC2, 0x18, 0x5B], [0x33, 0x22, 0x2E], [0x00; 3], 0, [0xFF, 0xFF, 0xFF, 235], bubble, 14, black, 6),
        // 夜の吹き出し。水色の名前と白い文字（柄なし）
        12 => t("Yu Gothic UI", 40, true, [0x5E, 0xE7, 0xFF], [0xFF; 3], [0x3B, 0x07, 0x64], 2, [0x0A, 0x01, 0x18, 200], bubble, 14, black, 6),
        _ => return None,
    })
}

/// 見た目の値を、テンプレートの値で置き換える（文字、色、ふち、下地、パネル、余白）。
pub fn apply(theme: &Theme, style: &mut Style) {
    style.face = theme.face.into();
    style.size = theme.size;
    style.bold = theme.bold;
    style.name_color = theme.name_color;
    style.text_color = theme.text_color;
    style.outline_color = theme.outline_color;
    style.outline = theme.outline;
    style.back = theme.back;
    style.panel = theme.panel;
    style.radius = theme.radius;
    style.strip_color = theme.strip_color;
    style.margin = theme.margin;
    style.pattern = theme.pattern;
}

/// サンプルの文（名前は Retzn）。
const SAMPLE: [(&str, &str); 2] = [("Retzn", "こんばんは！今日も配信ありがとう 😀"), ("Retzn", "草www")];

/// テンプレートの見た目を、サンプルの2行で描いた絵。`index` が 0 や範囲外なら `None`。
/// OBS の中では使わない（kotocome-try の preview とテストで使う）。
#[allow(dead_code)]
pub fn sample(index: i64) -> Option<Image> {
    let theme = get(index)?;
    let mut style = Style {
        face: String::new(),
        size: 40,
        bold: true,
        width: 640,
        height: 360,
        name_color: [0xFF; 3],
        text_color: [0xFF; 3],
        outline_color: [0x00; 3],
        outline: 2,
        back: [0, 0, 0, 0],
        bottom: true,
        panel: Panel::None,
        radius: 10,
        strip_color: [0x20; 3],
        margin: 0,
        pattern: Pattern::NONE,
    };
    apply(&theme, &mut style);
    let rows: Vec<Row> = SAMPLE
        .iter()
        .map(|(name, text)| Row { name: (*name).into(), text: (*text).into(), ..Default::default() })
        .collect();
    Some(draw::render(&style, &rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_choice_has_no_theme() {
        assert!(get(0).is_none());
        assert!(get(99).is_none());
        assert_eq!(NAMES.len(), 13);
    }

    #[test]
    fn patterned_templates_and_bubble() {
        let patterned: Vec<i64> = (1..NAMES.len() as i64)
            .filter(|&i| get(i).is_some_and(|t| t.pattern.kind != PatternKind::None))
            .collect();
        assert_eq!(patterned, vec![5, 6, 10]);
        assert_eq!(get(11).expect("吹き出し").panel, Panel::Bubble);
        assert_eq!(get(12).expect("ネオン吹き出し").panel, Panel::Bubble);
    }

    #[test]
    fn original_three_values_are_kept() {
        let neon = get(1).expect("ネオン");
        assert_eq!(neon.face, "Yu Gothic UI");
        assert_eq!(neon.name_color, [0x5E, 0xE7, 0xFF]);
        assert_eq!(neon.back, [0x0A, 0x01, 0x18, 170]);
        assert_eq!(neon.outline, 3);
        let pop = get(2).expect("ポップ");
        assert_eq!(pop.face, "Meiryo UI");
        assert_eq!(pop.outline_color, [0xE6, 0x39, 0x46]);
        let sumi = get(3).expect("墨");
        assert_eq!(sumi.face, "Yu Mincho");
        assert!(!sumi.bold);
    }

    #[test]
    fn every_template_makes_a_sample_image() {
        for index in 1..NAMES.len() as i64 {
            let image = sample(index).unwrap_or_else(|| panic!("テンプレート {index} の絵が無い"));
            assert_eq!(image.width, 640);
            let drawn = image.pixels.chunks_exact(4).filter(|p| p[3] > 0).count();
            assert!(drawn > 1000, "テンプレート {index} の絵がほとんど空");
        }
        assert!(sample(0).is_none());
    }
}
