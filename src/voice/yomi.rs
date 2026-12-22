//! 読みとアクセント（chibi-yomi の移植）：文 → 音素と高低（layer 1）。
use super::nn::{add, argmax, Embedding, Layer, LayerNorm, Linear};
use super::tables::{ONE, TWO, UNITS};
use super::weights::{Res, Weights};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

/// 音素の並びと、それぞれの高低（0〜3）。
pub type Layer1 = (Vec<&'static str>, Vec<u8>);

struct Words {
    map: HashMap<Box<str>, Box<str>>,
    longest: usize,
}

impl Words {
    fn load(path: &Path) -> Res<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut lines = text.lines();
        if lines.next() != Some("chibi-yomi-words 2") {
            return Err(format!("{}: 単語帳の形が違います", path.display()));
        }
        let mut map = HashMap::new();
        let mut longest = 1;
        for line in lines {
            let (word, kana) = line.split_once('\t').ok_or_else(|| format!("単語帳の行が壊れています: {line}"))?;
            longest = longest.max(word.matches(' ').count() + 1);
            map.insert(word.to_ascii_lowercase().into(), kana.into());
        }
        Ok(Self { map, longest })
    }
}

fn table(table: &[(&str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

fn latin(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(c, 'À'..='Ö' | 'Ø'..='ö' | 'ø'..='\u{24f}' | '\u{1e00}'..='\u{1eff}' | '\u{300}'..='\u{36f}')
}

/// 数字のすぐ後（空白1つまで可）の単位 →（置き換えの始まり、読み）
fn unit_at(text: &[char], start: usize, end: usize) -> Option<(usize, &'static str)> {
    let digit = |i: Option<usize>| i.and_then(|i| text.get(i)).is_some_and(char::is_ascii_digit);
    let reading = table(UNITS, &text[start..end].iter().collect::<String>())?;
    if digit(Some(end)) {
        None
    } else if digit(start.checked_sub(1)) {
        Some((start, reading))
    } else if start >= 1 && text[start - 1] == ' ' && digit(start.checked_sub(2)) {
        Some((start - 1, reading))
    } else {
        None
    }
}

fn in_dictionary<'a>(text: &[char], runs: &[(usize, usize)], words: &'a Words) -> Option<(usize, &'a str)> {
    (1..=words.longest.min(runs.len())).rev().find_map(|n| {
        if runs[..n].windows(2).any(|w| text[w[0].1..w[1].0].iter().any(|&c| c != ' ')) {
            return None;
        }
        let key: Vec<String> = runs[..n].iter().map(|&(s, e)| text[s..e].iter().collect()).collect();
        words.map.get(key.join(" ").to_ascii_lowercase().as_str()).map(|v| (n, &**v))
    })
}

/// 英単語と単位を片仮名にする。
fn substitute(text: &[char], words: &Words) -> String {
    let mut runs = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let start = i;
        while i < text.len() && latin(text[i]) {
            i += 1;
        }
        if i == start {
            i += 1;
        } else if text[start..i].iter().all(char::is_ascii) {
            runs.push((start, i));
        }
    }
    let (mut out, mut pos, mut i) = (String::new(), 0, 0);
    while i < runs.len() {
        let (start, end) = runs[i];
        let (from, reading, to, used) = if let Some((from, r)) = unit_at(text, start, end) {
            (from, r, end, 1)
        } else if let Some((n, r)) = in_dictionary(text, &runs[i..], words) {
            (start, r, runs[i + n - 1].1, n)
        } else {
            i += 1;
            continue;
        };
        out.extend(&text[pos..from]);
        out.push_str(reading);
        pos = to;
        i += used;
    }
    out.extend(&text[pos..]);
    out
}

fn pair_at(kana: &[char], i: usize) -> Option<(String, &'static str)> {
    let pair: String = kana.get(i..i + 2)?.iter().collect();
    table(TWO, &pair).map(|v| (pair, v))
}

fn split_moras(kana: &[char]) -> Vec<String> {
    let (mut out, mut i) = (Vec::new(), 0);
    while i < kana.len() {
        let mora = pair_at(kana, i).map_or_else(|| kana[i].to_string(), |p| p.0);
        i += mora.chars().count();
        out.push(mora);
    }
    out
}

type Mora = Vec<&'static str>;

fn vowel_of(mora: &Mora) -> Option<&'static str> {
    mora.iter().rev().copied().find(|p| matches!(*p, "a" | "i" | "u" | "e" | "o"))
}

/// 仮名 → モーラごとの音素。ー は前の母音をくり返す（ンー は ン）。
fn moras_of(kana: &[char]) -> Res<Vec<Mora>> {
    let mut out: Vec<Mora> = Vec::new();
    let mut i = 0;
    while i < kana.len() {
        if let Some((_, phones)) = pair_at(kana, i) {
            out.push(phones.split(' ').collect());
            i += 2;
            continue;
        }
        let c = kana[i];
        out.push(if c == 'ー' {
            if out.last().is_some_and(|m| m == &["N"]) {
                vec!["N"]
            } else {
                vec![out.iter().rev().find_map(vowel_of).ok_or("ー の前に母音がありません")?]
            }
        } else {
            table(ONE, c.encode_utf8(&mut [0; 4])).ok_or_else(|| format!("仮名ではありません: {c}"))?.split(' ').collect()
        });
        i += 1;
    }
    Ok(out)
}

/// 読みの印つき仮名 → layer 1。読む物がなければ None。
fn layer1(text: &str, tokens: &str, long: &[bool]) -> Res<Option<Layer1>> {
    let mut phrases = vec![(Vec::new(), None)];
    for c in tokens.chars() {
        match c {
            '/' | '_' => {
                phrases.last_mut().expect("1つは必ずある").1 = Some(c);
                phrases.push((Vec::new(), None));
            }
            '？' => {}
            _ => phrases.last_mut().expect("1つは必ずある").0.push(c),
        }
    }
    let (mut moras, mut high, mut breaks, mut end_fall) = (vec![], vec![], vec![], vec![]);
    for (phrase, separator) in phrases {
        let plain: Vec<char> = phrase.iter().copied().filter(|&c| c != '\'').collect();
        if plain.is_empty() {
            continue;
        }
        let these = moras_of(&plain)?;
        let n = these.len();
        let mut nucleus = match phrase.iter().position(|&c| c == '\'') {
            Some(at) if at > 0 => moras_of(&phrase[..at])?.len(),
            _ => n,
        };
        if nucleus >= n {
            nucleus = 0;
        }
        for j in 0..n {
            high.push(if nucleus == 1 { j == 0 } else { j > 0 && (nucleus == 0 || j < nucleus) });
            breaks.push(if j + 1 == n { separator } else { None });
            end_fall.push(j + 1 == n && phrase.last() == Some(&'\''));
        }
        moras.extend(these);
    }
    if moras.is_empty() {
        return Ok(None);
    }
    if long.len() != moras.len() {
        return Err("長音の答えの数が合いません".into());
    }
    let count = moras.len();
    breaks[count - 1] = None;
    // オの後のウ、エの後のイを、長音と判断された所だけ前の母音にする
    for j in 1..count {
        let before = vowel_of(&moras[j - 1]);
        if long[j] && moras[j].len() == 1 && matches!((before, moras[j][0]), (Some("o"), "u") | (Some("e"), "i")) {
            moras[j] = vec![before.expect("直前の matches で確かめた")];
        }
    }
    let (mut symbols, mut pitch) = (vec!["<bos>"], vec![0]);
    for j in 0..count {
        let last = breaks[j].is_some() || j + 1 == count;
        let value = match high[j] {
            _ if end_fall[j] => 3,
            false => 1,
            true if !last && !high[j + 1] => 3,
            true => 2,
        };
        for p in &moras[j] {
            symbols.push(p);
            pitch.push(value);
        }
        if let Some(b) = breaks[j] {
            symbols.push(if b == '/' { "<sp>" } else { "_" });
            pitch.push(0);
        }
    }
    let trailing: Vec<char> = text.trim().chars().rev().take_while(|c| !c.is_alphanumeric() && *c != '_').collect();
    let mark = if trailing.contains(&'?') {
        Some("?")
    } else if trailing.contains(&'!') {
        Some("!")
    } else {
        trailing.iter().any(|c| !c.is_whitespace()).then_some("_")
    };
    for s in mark.into_iter().chain(["<eos>"]) {
        symbols.push(s);
        pitch.push(0);
    }
    Ok(Some((symbols, pitch)))
}

const D: usize = 256;
const EMB: usize = 96;
const K: usize = 6;
const MAX_CHARS: usize = 512;
const MAX_MORAS: usize = 1024;

pub struct Reader {
    chars: HashMap<char, u32>,
    tokens: Vec<char>, // 0 番は空白（<blank>）
    moras: HashMap<String, usize>,
    boundaries: Vec<String>,
    words: Words,
    embed: Embedding,
    widen: Linear,
    pos: Embedding,
    encoder: Vec<Layer>,
    expand: Linear,
    slot: Embedding,
    slot_encoder: Vec<Layer>,
    norm: LayerNorm,
    out: Linear,
    mora_embed: Embedding,
    mora_pos: Embedding,
    decoder: Vec<Layer>,
    mora_norm: LayerNorm,
    fall: Linear,
    boundary: Linear,
    long: Linear,
}

impl Reader {
    pub fn load(folder: &Path) -> Res<Self> {
        let path = folder.join("config.json");
        let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let config: Value = serde_json::from_slice(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
        let want = [("format", 2), ("d", D), ("emb", EMB), ("layers", 6), ("slot_layers", 2), ("heads", 4), ("ff", 1024),
                    ("k", K), ("max_chars", MAX_CHARS), ("accent_layers", 2), ("accent_ff", 1024), ("accent_max_moras", MAX_MORAS)];
        if let Some((key, _)) = want.iter().find(|(key, v)| config[key].as_u64() != Some(*v as u64)) {
            return Err(format!("{}: {key} がこの版と違います", path.display()));
        }
        let list = |key: &str| -> Res<Vec<&str>> {
            config[key].as_array().and_then(|a| a.iter().map(Value::as_str).collect()).ok_or_else(|| format!("{key} がありません"))
        };
        let (chars, tokens, moras, boundaries) = (list("chars")?, list("tokens")?, list("moras")?, list("boundaries")?);
        let one = |s: &str| {
            let mut it = s.chars();
            it.next().filter(|_| it.next().is_none())
        };
        let w = &mut Weights::open(&folder.join("model.safetensors"))?;
        Ok(Self {
            chars: chars.iter().enumerate().filter_map(|(i, s)| Some((one(s)?, i as u32))).collect(),
            tokens: tokens.iter().map(|s| one(s).unwrap_or('\0')).collect(),
            moras: moras.iter().enumerate().map(|(i, s)| (s.to_string(), i)).collect(),
            boundaries: boundaries.iter().map(|s| s.to_string()).collect(),
            words: Words::load(&folder.join("words.tsv"))?,
            embed: Embedding::load(w, "embed.0", chars.len(), EMB)?,
            widen: Linear::load_no_bias(w, "embed.1", EMB, D)?,
            pos: Embedding::load(w, "pos", MAX_CHARS, D)?,
            encoder: Layer::load_all(w, "encoder", 6, D, 4, 1024, false)?,
            expand: Linear::load(w, "expand", D, K * D)?,
            slot: Embedding::load(w, "slot", K, D)?,
            slot_encoder: Layer::load_all(w, "slot_encoder", 2, D, 4, 1024, false)?,
            norm: LayerNorm::load(w, "norm", D)?,
            out: Linear::load(w, "out", D, tokens.len())?,
            mora_embed: Embedding::load(w, "accent.embed", moras.len(), D)?,
            mora_pos: Embedding::load(w, "accent.pos", MAX_MORAS, D)?,
            decoder: Layer::load_all(w, "accent.decoder", 2, D, 4, 1024, true)?,
            mora_norm: LayerNorm::load(w, "accent.norm", D)?,
            fall: Linear::load(w, "accent.fall", D, 2)?,
            boundary: Linear::load(w, "accent.boundary", D, boundaries.len())?,
            long: Linear::load(w, "accent.long", D, 2)?,
        })
    }

    /// 1文を読む。読む物がなければ None。
    pub fn read(&self, text: &str) -> Res<Option<Layer1>> {
        let text = substitute(&text.nfkc().collect::<Vec<_>>(), &self.words);
        let count = text.chars().count();
        if count == 0 {
            return Ok(None);
        }
        if count > MAX_CHARS {
            return Err(format!("1文が長すぎます（{count}字）"));
        }
        let mut x = Vec::with_capacity(count * EMB);
        for c in text.chars() {
            x.extend_from_slice(self.embed.row(self.chars.get(&c).map_or(1, |&i| i as usize)));
        }
        let mut memory = self.widen.run(&x);
        for (i, row) in memory.chunks_exact_mut(D).enumerate() {
            add(row, self.pos.row(i));
        }
        self.encoder.iter().for_each(|l| l.run(&mut memory, &[]));

        let mut y = self.expand.run(&memory);
        for (i, row) in y.chunks_exact_mut(D).enumerate() {
            add(row, self.slot.row(i % K));
        }
        self.slot_encoder.iter().for_each(|l| l.run(&mut y, &[]));
        let (mut kana, mut previous) = (Vec::new(), 0);
        for row in self.out.run(&self.norm.run(&y)).chunks_exact(self.out.output) {
            let best = argmax(row);
            if best != previous && best != 0 {
                kana.push(self.tokens[best]);
            }
            previous = best;
        }

        let moras = split_moras(&kana);
        if moras.is_empty() {
            return Ok(None);
        }
        if moras.len() > MAX_MORAS {
            return Err("読みが長すぎます".into());
        }
        let mut y = Vec::with_capacity(moras.len() * D);
        for (i, m) in moras.iter().enumerate() {
            y.extend_from_slice(self.mora_embed.row(self.moras.get(m).copied().unwrap_or(1)));
            add(&mut y[i * D..], self.mora_pos.row(i));
        }
        self.decoder.iter().for_each(|l| l.run(&mut y, &memory));
        let y = self.mora_norm.run(&y);
        let pick = |head: &Linear| head.run(&y).chunks_exact(head.output).map(argmax).collect::<Vec<_>>();
        let (falls, bounds, long) = (pick(&self.fall), pick(&self.boundary), pick(&self.long));
        let mut tokens = String::new();
        for (j, m) in moras.iter().enumerate() {
            tokens.push_str(m);
            if falls[j] == 1 {
                tokens.push('\'');
            }
            if j + 1 < moras.len() {
                tokens.push_str(&self.boundaries[bounds[j]]);
            }
        }
        layer1(&text, &tokens, &long.iter().map(|&v| v == 1).collect::<Vec<_>>())
    }
}
