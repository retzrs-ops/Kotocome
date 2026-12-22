//! 文の切り分けと、声のモデルに渡す前の無声化（chibi_tts/text.py の移植）。
use super::tables::SYMBOLS;
use super::yomi::Layer1;

const ENDS: &str = "。．！？!?…";
const OPENING: &str = "「『（(【〈《“‘";
const CLOSING: &str = "」』）)】〉》\"'”’";

/// JavaScript の \s と同じ空白。
fn js_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}'
        | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

pub fn id(symbol: &str) -> usize {
    SYMBOLS.iter().position(|s| *s == symbol).expect("表にある記号だけを渡す")
}

fn voiceless(s: &str) -> bool {
    matches!(s, "k" | "s" | "t" | "h" | "p" | "f" | "sh" | "ch" | "ts" | "ky" | "hy" | "py" | "fy" | "ty" | "kw")
}

struct Mora {
    onset: Vec<&'static str>,
    end: usize,
    pitch: u8,
    after: &'static str,
}

/// 無声子音の後の i・u を無声化する（規則 devoice-v2）。
pub fn devoice(layer: &Layer1) -> Vec<&'static str> {
    let (symbols, stress) = layer;
    let mut moras: Vec<Mora> = Vec::new();
    let mut onset = Vec::new();
    for (i, &s) in symbols.iter().enumerate() {
        match s {
            "<sp>" | "_" | "?" | "!" | "<eos>" => {
                if let Some(m) = moras.last_mut().filter(|m| matches!(m.after, "" | "<sp>")) {
                    m.after = s;
                }
            }
            "a" | "i" | "u" | "e" | "o" | "N" | "cl" => {
                moras.push(Mora { onset: std::mem::take(&mut onset), end: i, pitch: stress[i], after: "" });
            }
            "<bos>" => {}
            _ => onset.push(s),
        }
    }
    let is_final = |s: &str| matches!(s, "_" | "?" | "!" | "<eos>");
    let candidate = |m: &Mora| matches!(symbols[m.end], "i" | "u") && m.onset.last().is_some_and(|s| voiceless(s));
    let can_go = |k: usize| {
        let m = &moras[k];
        match moras.get(k + 1) {
            Some(next) if !is_final(m.after) => {
                m.pitch != 3 && symbols[next.end] != "cl" && next.onset.first().is_some_and(|s| voiceless(s))
            }
            _ => m.onset.last() == Some(&"s") && symbols[m.end] == "u",
        }
    };
    let mut out = symbols.clone();
    let mut done = vec![false; moras.len()];
    let mut k = 0;
    while k < moras.len() {
        if !candidate(&moras[k]) || (k > 0 && done[k - 1]) || !can_go(k) {
            k += 1;
            continue;
        }
        let second = moras.get(k + 1).is_some_and(|next| {
            !is_final(moras[k].after)
                && matches!(next.onset.first(), Some(&("s" | "sh" | "h" | "f" | "hy" | "fy")))
                && candidate(next)
                && can_go(k + 1)
        });
        let at = k + second as usize;
        done[at] = true;
        out[moras[at].end] = if symbols[moras[at].end] == "i" { "I" } else { "U" };
        k = at + 1;
    }
    out
}

/// 文に分ける。
pub fn sentences(text: &str) -> Vec<String> {
    let digit = |c: Option<&char>| c.is_some_and(|c| c.is_ascii_digit() || ('０'..='９').contains(c));
    let mut parts: Vec<String> = Vec::new();
    for line in text.split(['\r', '\n']) {
        let mut chars: Vec<char> = Vec::new();
        for c in line.chars() {
            if !js_space(c) {
                chars.push(c);
            } else if chars.last().is_some_and(|&c| c != ' ') {
                chars.push(' ');
            }
        }
        if chars.last() == Some(&' ') {
            chars.pop();
        }
        let (mut current, mut depth, mut ended) = (String::new(), 0, false);
        for (i, &c) in chars.iter().enumerate() {
            if ended && (CLOSING.contains(c) || ENDS.contains(c)) {
                parts.last_mut().expect("ended の時は必ずある").push(c);
                continue;
            }
            ended = false;
            current.push(c);
            let point = c == '．' && i > 0 && digit(chars.get(i - 1)) && digit(chars.get(i + 1));
            if OPENING.contains(c) {
                depth += 1;
            } else if CLOSING.contains(c) && depth > 0 {
                depth -= 1;
            } else if ENDS.contains(c) && depth == 0 && !point {
                parts.push(std::mem::take(&mut current));
                ended = true;
            }
        }
        if current.contains(|c| c != ' ') {
            parts.push(current);
        }
    }
    let mut merged: Vec<String> = Vec::new();
    for part in parts {
        match merged.last_mut() {
            Some(last) if !part.contains(char::is_alphanumeric) => last.push_str(&part),
            _ => merged.push(part),
        }
    }
    merged.retain(|p| p.contains(char::is_alphanumeric));
    merged.iter().map(|p| p.trim_matches(' ').to_string()).collect()
}

/// 終わりの印がなければ 。 を足す（足さないと声が下がらずに切れる）。
pub fn finished(text: &str) -> String {
    let body = text.trim_end_matches(|c| js_space(c));
    let last = body.trim_end_matches(|c| CLOSING.contains(c)).chars().last();
    if body.is_empty() || last.is_some_and(|c| ENDS.contains(c) || "、，,".contains(c)) {
        text.to_string()
    } else {
        format!("{body}。")
    }
}

/// 長すぎる文を 、 などの後で切る。なければ半分にする。1字なら空。
pub fn shorter(text: &str) -> Vec<String> {
    let pieces: Vec<String> = text.split_inclusive(['、', '，', ',', '；', ';', '：', ':']).map(String::from).collect();
    if pieces.len() > 1 {
        return pieces;
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 2 {
        return vec![];
    }
    let (a, b) = chars.split_at(chars.len().div_ceil(2));
    vec![a.iter().collect(), b.iter().collect()]
}
