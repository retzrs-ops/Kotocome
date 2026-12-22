//! 読み上げる前の文の手入れ。

/// URL・絵文字の名前を除き、笑いと拍手を読める形にして、長ければ切る。読む物がなければ空。
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if word.starts_with("http://") || word.starts_with("https://") {
            out.push_str("URL ");
            continue;
        }
        out.push_str(&laughs(&strip_emoji_names(word)));
        out.push(' ');
    }
    let out = out.trim();
    if out.chars().count() <= max {
        return out.to_string();
    }
    let head: String = out.chars().take(max).collect();
    format!("{head}、以下略")
}

/// `:name:` の形（YouTube の絵文字）を除く。
fn strip_emoji_names(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ':' {
            let end = (i + 1..chars.len()).find(|&j| !(chars[j].is_ascii_alphanumeric() || chars[j] == '_' || chars[j] == '-'));
            if let Some(j) = end {
                if chars[j] == ':' && j > i + 1 {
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

/// 「www」「888」の並びを読める言葉にする。
fn laughs(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let run = chars[i..].iter().take_while(|&&x| x == c).count();
        match c {
            'w' | 'ｗ' | 'W' | 'Ｗ' if run >= 2 => out.push_str("わらわら"),
            '8' | '８' if run >= 3 => out.push_str("ぱちぱちぱち"),
            _ => {
                out.push(c);
                i += 1;
                continue;
            }
        }
        i += run;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans() {
        assert_eq!(clean("見て https://example.com/a?b ね", 50), "見て URL ね");
        assert_eq!(clean("草www", 50), "草わらわら");
        assert_eq!(clean("8888", 50), "ぱちぱちぱち");
        assert_eq!(clean("やあ:grin:!", 50), "やあ!");
        assert_eq!(clean("12:30 に", 50), "12:30 に");
        assert_eq!(clean("あいうえお", 3), "あいう、以下略");
        assert_eq!(clean("  ", 3), "");
    }
}
