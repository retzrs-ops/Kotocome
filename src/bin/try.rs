//! OBS なしで部品を確かめる。
//!   kotocome-try draw <出力.png>
//!   kotocome-try preview <出力フォルダ>（テンプレートごとのサンプル）
//!   kotocome-try say <data フォルダ> <文> <出力.wav> [声]
//!   kotocome-try chat <@チャンネル か 動画ID> <秒>
#![allow(dead_code)]
#[path = "../chat.rs"]
mod chat;
#[path = "../draw.rs"]
mod draw;
#[path = "../pic.rs"]
mod pic;
#[path = "../emoji.rs"]
mod emoji;
#[path = "../theme.rs"]
mod theme;
#[path = "../voice/mod.rs"]
mod voice;
#[path = "../words.rs"]
mod words;

use std::path::Path;
use std::time::{Duration, Instant};

fn crc(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// 圧縮なしの PNG（確認用）。
fn png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::new();
    for row in rgba.chunks((width * 4) as usize) {
        raw.push(0);
        raw.extend(row);
    }
    let mut z = vec![0x78, 0x01];
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(block) = blocks.next() {
        z.push(blocks.peek().is_none() as u8);
        z.extend((block.len() as u16).to_le_bytes());
        z.extend((!(block.len() as u16)).to_le_bytes());
        z.extend(block);
    }
    z.extend((b << 16 | a).to_be_bytes());
    let mut out = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let body: Vec<u8> = kind.iter().chain(data).copied().collect();
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend(width.to_be_bytes());
    head.extend(height.to_be_bytes());
    head.extend([8, 6, 0, 0, 0]);
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let arg = |i: usize| args.get(i).map(String::as_str).ok_or("引数が足りません");
    match arg(1)? {
        "draw" => {
            let row = |name: &str, text: &str| draw::Row { name: name.into(), text: text.into(), ..Default::default() };
            let style = draw::Style {
                face: "Yu Gothic UI".into(), size: 32, bold: true, width: 600, height: 500,
                name_color: [0x5E, 0xC2, 0xA0], text_color: [255; 3], outline_color: [0; 3], outline: 2,
                back: [0, 0, 0, 128], bottom: true,
                panel: draw::Panel::None, radius: 10, strip_color: [0x1A; 3], margin: 0, pattern: draw::Pattern::NONE,
            };
            let rows = [
                row("これは入らない", "上にはみ出す分は出ない"),
                row("@tanaka-xy1z", "こんばんは！"),
                row("やまだ", "長めのコメントを書くと、こんなふうに折り返して表示されます。English words wrap too, wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww"),
                row("初見さん", "草 😀 ★"),
                row("", "名前なしの行"),
            ];
            let mut image = draw::render(&style, &rows);
            for _ in 0..3 {
                let begin = Instant::now();
                image = draw::render(&style, &rows);
                println!("コメント {:.1}ms", begin.elapsed().as_secs_f64() * 1e3);
            }
            let people: Vec<draw::Row> = (1..=12).map(|i| draw::Row {
                text: format!("{i}  なまえ{}", "ながい".repeat(i % 5)), right: (i * 3).to_string(), single: true, ..Default::default()
            }).collect();
            let list = draw::render(&draw::Style { width: 360, bottom: false, size: 28, ..style.clone() }, &people);
            // 2枚を並べ、市松の地に重ねて見やすくする
            let (w, h) = (image.width + list.width, image.height.max(list.height));
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let (src, sx) = if x < image.width { (&image, x) } else { (&list, x - image.width) };
                    let p = if y < src.height { &src.pixels[((y * src.width + sx) * 4) as usize..][..4] } else { &[0, 0, 0, 0][..] };
                    let ground = if (x / 16 + y / 16) % 2 == 0 { 150u32 } else { 110 };
                    let o = &mut rgba[((y * w + x) * 4) as usize..][..4];
                    for c in 0..3 {
                        o[c] = (p[2 - c] as u32 + ground * (255 - p[3] as u32) / 255).min(255) as u8;
                    }
                    o[3] = 255;
                }
            }
            std::fs::write(arg(2)?, png(w, h, &rgba)).map_err(|e| e.to_string())?;
        }
        "preview" => {
            // テンプレートごとのサンプルを、1つずつ PNG にする（OBS は使わない）
            let dir = Path::new(arg(2)?);
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            for i in 1..theme::NAMES.len() {
                let image = theme::sample(i as i64).ok_or("テンプレートがありません")?;
                let (w, h) = (image.width, image.height);
                let mut rgba = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let p = &image.pixels[((y * w + x) * 4) as usize..][..4];
                        let ground = if (x / 16 + y / 16) % 2 == 0 { 150u32 } else { 110 };
                        let o = &mut rgba[((y * w + x) * 4) as usize..][..4];
                        for c in 0..3 {
                            o[c] = (p[2 - c] as u32 + ground * (255 - p[3] as u32) / 255).min(255) as u8;
                        }
                        o[3] = 255;
                    }
                }
                let file = dir.join(format!("{:02}_{}.png", i, theme::NAMES[i]));
                std::fs::write(&file, png(w, h, &rgba)).map_err(|e| e.to_string())?;
                println!("{}", file.display());
            }
        }
        "flow" => {
            // 流れる表示の途中の位置を、テンプレートごとに PNG にする（行の絵を、左から 60px の所に置く）
            let dir = Path::new(arg(2)?);
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            for i in [5i64, 6, 11, 12] {
                let theme = theme::get(i).ok_or("テンプレートがありません")?;
                let mut style = draw::Style {
                    face: "Yu Gothic UI".into(), size: 32, bold: false, width: 560, height: 180,
                    name_color: [0; 3], text_color: [255; 3], outline_color: [0; 3], outline: 0,
                    back: [0, 0, 0, 0], bottom: false, panel: draw::Panel::None, radius: 0,
                    strip_color: [0; 3], margin: 0, pattern: draw::Pattern::NONE,
                };
                theme::apply(&theme, &mut style);
                let lines = [("やまだ", "流れている途中のコメントです"), ("@tanaka-xy1z", "草 😀 ★ 吹き出しの例")];
                let (w, h) = (style.width, style.height);
                let mut rgba = vec![0u8; (w * h * 4) as usize];
                for y in 0..h {
                    for x in 0..w {
                        let ground = if (x / 16 + y / 16) % 2 == 0 { 150u32 } else { 110 };
                        let o = &mut rgba[((y * w + x) * 4) as usize..][..4];
                        o[..3].fill(ground as u8);
                        o[3] = 255;
                    }
                }
                let mut top = 6u32;
                for (name, text) in lines {
                    let line = draw::render_line(&style, name, text, &[]).ok_or("1行の描画に失敗")?;
                    for y in 0..line.height {
                        for x in 0..line.width {
                            let (dx, dy) = (x + 60, y + top);
                            if dx >= w || dy >= h {
                                continue;
                            }
                            let p = &line.pixels[((y * line.width + x) * 4) as usize..][..4];
                            let o = &mut rgba[((dy * w + dx) * 4) as usize..][..4];
                            for c in 0..3 {
                                o[c] = (p[2 - c] as u32 + o[c] as u32 * (255 - p[3] as u32) / 255).min(255) as u8;
                            }
                        }
                    }
                    top += line.height + 8;
                }
                let file = dir.join(format!("flow_{:02}_{}.png", i, theme::NAMES[i as usize]));
                std::fs::write(&file, png(w, h, &rgba)).map_err(|e| e.to_string())?;
                println!("{}", file.display());
            }
        }
        "say" => {
            let dir = Path::new(arg(2)?);
            let begin = Instant::now();
            let tts = voice::tts::Tts::load(&dir.join("voices").join("gh_v1"))?;
            let reader = voice::yomi::Reader::load(&dir.join("yomi"))?;
            println!("読み込み {:.0}ms", begin.elapsed().as_secs_f64() * 1e3);
            let line = words::clean(arg(3)?, 60);
            let index = tts.voice(args.get(5).map_or("g", String::as_str)).ok_or("その声はありません")?;
            for _ in 0..2 {
                let t = Instant::now();
                let wave = tts.speak(&reader, &line, index)?;
                println!("「{line}」 合成 {:.0}ms、音 {:.2}秒", t.elapsed().as_secs_f64() * 1e3, wave.len() as f64 / voice::tts::RATE as f64);
                std::fs::write(arg(4)?, voice::tts::wav(&wave)).map_err(|e| e.to_string())?;
            }
        }
        "chat" => {
            let target = arg(2)?;
            let seconds: u64 = arg(3)?.parse().map_err(|_| "秒は数字です")?;
            let video = if chat::is_video_id(target) { target.to_string() } else {
                match chat::find_live(target)? {
                    chat::Live::Now(id) | chat::Live::Upcoming(id) => id,
                    chat::Live::None => return Err("いま配信していません".into()),
                }
            };
            println!("動画 {video}");
            let until = Instant::now() + Duration::from_secs(seconds);
            let mut count = 0;
            chat::Watcher::new(&video, chat::REFRESH).run(
                || Instant::now() < until,
                |c| {
                    count += 1;
                    println!("{}: {}", c.name, c.text);
                },
                |line| println!("（{line}）"),
            )?;
            println!("{count} 件");
        }
        "raw" => {
            let mut c = chat::Chat::open(arg(2)?)?;
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros() as u64;
            for _ in 0..4 {
                match c.read()? {
                    None => println!("終わり"),
                    Some(list) => {
                        println!("{} 件、次まで {:?}", list.len(), c.wait());
                        for m in list.iter().rev().take(3) {
                            println!("  {:.1}秒前 {}: {}", (now as f64 - m.at as f64) / 1e6, m.name, m.text);
                        }
                    }
                }
                std::thread::sleep(c.wait());
            }
        }
        other => return Err(format!("知らない命令: {other}")),
    }
    Ok(())
}
