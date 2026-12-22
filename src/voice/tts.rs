//! 音素 → 24kHz の音（chibi-tts の移植）。
use super::nn::{add, exp, Embedding, Linear, Predictor, Stack};
use super::rng::randn;
use super::tables::SYMBOLS;
use super::text;
use super::weights::{Res, Weights};
use super::yomi::{Layer1, Reader};
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::f32::consts::PI;
use std::path::Path;
use std::sync::Arc;

pub const RATE: u32 = 24000;
const D: usize = 192;
const HOP: usize = 256;
const MAX_TOKENS: usize = 512 - 12;
const MAX_FRAMES: usize = 3000;
const CAUSAL: usize = 80;
const ANTI: usize = 16;
const NOISE_CEP: usize = 32;

/// 窓を4分の1ずつずらす短時間フーリエ変換で、コマごとに形を変えるフィルタ。
struct Filter {
    size: usize,
    window: Vec<f32>,
    forward: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
}

impl Filter {
    fn new(size: usize) -> Self {
        let mut plan = FftPlanner::new();
        Self {
            size,
            window: (0..size).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / size as f32).cos()).collect(),
            forward: plan.plan_fft_forward(size),
            inverse: plan.plan_fft_inverse(size),
        }
    }

    /// `cepstrum(j, buf)` が j コマ目のケプストラムを buf に書く。
    fn run(&self, source: &[f32], mut cepstrum: impl FnMut(usize, &mut [Complex32])) -> Vec<f32> {
        let (n, hop, half) = (self.size, self.size / 4, self.size / 2);
        let steps = 1 + (source.len() + half) / hop;
        let mut out = vec![0.0f32; steps * hop + n];
        let mut weight = vec![0.0f32; out.len()];
        let zero = Complex32::default();
        let (mut shape, mut frame) = (vec![zero; n], vec![zero; n]);
        let mut scratch = vec![zero; self.forward.get_inplace_scratch_len().max(self.inverse.get_inplace_scratch_len())];
        for j in 0..steps {
            shape.fill(zero);
            cepstrum(j, &mut shape);
            self.forward.process_with_scratch(&mut shape, &mut scratch);
            for (i, f) in frame.iter_mut().enumerate() {
                let s = (j * hop + i).checked_sub(half).and_then(|k| source.get(k)).copied().unwrap_or(0.0);
                *f = Complex32::new(s * self.window[i], 0.0);
            }
            self.forward.process_with_scratch(&mut frame, &mut scratch);
            // 元もケプストラムも実数なので、スペクトルは左右対称のまま
            for (f, s) in frame.iter_mut().zip(&shape) {
                let (sin, cos) = s.im.sin_cos();
                *f *= Complex32::new(cos, sin) * s.re.clamp(-14.0, 6.0).exp();
            }
            self.inverse.process_with_scratch(&mut frame, &mut scratch);
            for (i, f) in frame.iter().enumerate() {
                out[j * hop + i] += f.re / n as f32 * self.window[i];
                weight[j * hop + i] += self.window[i] * self.window[i];
            }
        }
        (half..half + source.len()).map(|i| out[i] / weight[i]).collect()
    }
}

/// 帯域を限ったパルス列。f0 はコマごとの Hz。
fn pulse_train(f0: &[f32]) -> Vec<f32> {
    const STEPS: f32 = 16_777_216.0;
    let mut out = Vec::with_capacity(f0.len() * HOP);
    let mut start = 0u32; // 位相を 2^24 分の1周で持ち越す
    for (i, f) in f0.iter().enumerate() {
        let (a, b) = (f.max(1.0).ln(), f0.get(i + 1).unwrap_or(f).max(1.0).ln());
        let mut within = 0.0f64;
        for j in 0..HOP {
            let ramp = j as f32 / HOP as f32;
            let hz = (a * (1.0 - ramp) + b * ramp).exp();
            within += (hz / RATE as f32) as f64;
            let cycles = within as f32 + start as f32 / STEPS;
            let theta = 2.0 * PI * (cycles - cycles.floor());
            let harmonics = (0.47 * RATE as f32 / hz).max(1.0);
            let whole = harmonics.floor();
            let below = 2.0 * (theta / 2.0).sin();
            let core = if below.abs() < 1e-6 { whole } else { ((whole + 0.5) * theta).sin() / below - 0.5 };
            out.push((core + (harmonics - whole) * ((whole + 1.0) * theta).cos()) * (2.0 / harmonics).sqrt());
        }
        let cycles = within as f32;
        let step = ((cycles - cycles.floor()) * STEPS).round_ties_even() as u32;
        start = (start + step) % (1 << 24);
    }
    out
}

fn lifter(size: usize, first: usize) -> Vec<f32> {
    (first..first + size).map(|i| if i == 0 { 2.0 } else { 1.0 / (1.0 + i as f32 / 4.0) }).collect()
}

/// 途中の値（Python 版との突き合わせ用）。
pub struct Stages {
    pub hidden: Vec<f32>,
    pub durations: Vec<f32>,
    pub prosody: Vec<f32>,
    pub acoustic: Vec<f32>,
    pub noise: Vec<f32>,
    pub wave: Vec<f32>,
}

pub struct Tts {
    voices: Vec<String>,
    tokens: Embedding,
    stress: Embedding,
    token_voices: Embedding,
    encoder: Stack,
    duration: Predictor,
    frame_voices: Embedding,
    frame_position: Linear,
    prosody_stack: Stack,
    prosody_head: Linear,
    prosody_projection: Linear,
    acoustic_stack: Stack,
    harmonic: Linear,
    noise: Linear,
    harmonic_filter: Filter,
    noise_filter: Filter,
}

impl Tts {
    pub fn load(folder: &Path) -> Res<Self> {
        let path = folder.join("config.json");
        let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let c: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
        let want = [("format", 1), ("sample_rate", RATE as usize), ("hop", HOP), ("channels", D), ("heads", 4), ("feedforward", 640),
                    ("kernel", 7), ("encoder_layers", 4), ("prosody_layers", 2), ("acoustic_layers", 5), ("predictor_channels", 128),
                    ("synth_fft", 512), ("synth_hop", 128), ("noise_fft", 256), ("noise_hop", 64), ("cep_causal", CAUSAL),
                    ("cep_anti", ANTI), ("noise_cep", NOISE_CEP), ("max_tokens", 512), ("max_frames", MAX_FRAMES)];
        if let Some((key, _)) = want.iter().find(|(key, v)| c[key].as_u64() != Some(*v as u64)) {
            return Err(format!("{}: {key} がこの版と違います", path.display()));
        }
        let voices: Vec<String> = c["voices"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect();
        let n = voices.len();
        let w = &mut Weights::open(&folder.join("model.safetensors"))?;
        let mut stack = |name: &str, layers| Stack::load(w, name, layers, D, 4, 640, 7);
        let (encoder, prosody_stack, acoustic_stack) = (stack("encoder", 4)?, stack("prosody_stack", 2)?, stack("acoustic_stack", 5)?);
        Ok(Self {
            voices,
            tokens: Embedding::load(w, "tokens", SYMBOLS.len(), D)?,
            stress: Embedding::load(w, "stress", 4, D)?,
            token_voices: Embedding::load(w, "voices", n, D)?,
            encoder,
            duration: Predictor::load(w, "duration", D, 128, 2)?,
            frame_voices: Embedding::load(w, "frame_voices", n, D)?,
            frame_position: Linear::load(w, "frame_position", 3, D)?,
            prosody_stack,
            prosody_head: Linear::load(w, "prosody_head", D, 3)?,
            prosody_projection: Linear::load(w, "prosody_projection", 3, D)?,
            acoustic_stack,
            harmonic: Linear::load(w, "vocoder.harmonic", D, CAUSAL + ANTI + 2)?,
            noise: Linear::load(w, "vocoder.noise", D, NOISE_CEP + 4)?,
            harmonic_filter: Filter::new(512),
            noise_filter: Filter::new(256),
        })
    }

    /// 1文の音。長すぎて作れない時は None。
    pub fn utterance(&self, layer: &Layer1, voice: usize, seed: u32) -> Option<Stages> {
        let symbols = text::devoice(layer);
        if symbols.len() > MAX_TOKENS {
            return None;
        }
        let mut x = Vec::with_capacity(symbols.len() * D);
        for (i, (s, &p)) in symbols.iter().zip(&layer.1).enumerate() {
            x.extend_from_slice(self.tokens.row(text::id(s)));
            add(&mut x[i * D..], self.stress.row(p as usize));
            add(&mut x[i * D..], self.token_voices.row(voice));
        }
        let hidden = self.encoder.run(x);

        // 音素ごとの長さ（コマ数）
        let edge = |s: &str| matches!(s, "<bos>" | "<eos>");
        let durations: Vec<usize> = self.duration.run(&hidden).chunks_exact(2).zip(&symbols).map(|(o, s)| {
            let pause = matches!(*s, "<sp>" | "_" | "?" | "!");
            if pause && o[1] <= 0.0 {
                return 0;
            }
            (o[0].clamp(0.0, 401f32.ln()).exp_m1().round_ties_even() as usize).max(1)
        }).collect();
        let frames: usize = durations.iter().sum();
        if frames > MAX_FRAMES {
            return None;
        }

        // コマに引き伸ばす
        let (mut position, mut owner) = (Vec::with_capacity(frames * 3), Vec::with_capacity(frames));
        for (i, &n) in durations.iter().enumerate() {
            for j in 0..n {
                let at = (j as f32 + 0.5) / n as f32;
                position.extend([at, 1.0 - at, (n as f32).ln_1p() / 4.0]);
                owner.push(i);
            }
        }
        let mut x = self.frame_position.run(&position);
        for (row, &i) in x.chunks_exact_mut(D).zip(&owner) {
            add(row, &hidden[i * D..(i + 1) * D]);
            add(row, self.frame_voices.row(voice));
        }

        // 高さ・有声・強さ
        let mut x = self.prosody_stack.run(x);
        let mut prosody = self.prosody_head.run(&x);
        for (p, &i) in prosody.chunks_exact_mut(3).zip(&owner) {
            if matches!(symbols[i], "a" | "i" | "u" | "e" | "o") {
                p[1] = p[1].max(2.0);
            }
        }
        let condition: Vec<f32> = prosody.chunks_exact(3)
            .flat_map(|p| [p[0].clamp(-2.0, 1.8), (p[1] > 0.0) as u8 as f32, p[2].clamp(-4.5, 3.0)]).collect();
        add(&mut x, &self.prosody_projection.run(&condition));
        let acoustic = self.acoustic_stack.run(x);

        let f0: Vec<f32> = prosody.chunks_exact(3).map(|p| (200.0 * exp(p[0])).clamp(50.0, 1100.0)).collect();
        let noise = randn(frames * HOP, seed);
        let mut wave = self.vocode(&acoustic, &f0, &noise);

        // 両端の無音をなめらかに消す
        let quarter = |s: &str, n: usize| if edge(s) { n as f32 * HOP as f32 / 4.0 } else { 0.0 };
        let last = symbols.len() - 1;
        let (lead, trail) = (quarter(symbols[0], durations[0]), quarter(symbols[last], durations[last]));
        let end = wave.len() as f32;
        let rise = |v: f32| 0.5 - 0.5 * (PI * v.clamp(0.0, 1.0)).cos();
        for (i, v) in wave.iter_mut().enumerate() {
            let at = i as f32;
            let up = if lead > 0.0 { (at - lead) / lead } else { 1.0 };
            let down = if trail > 0.0 { (end - trail - at) / trail } else { end - at };
            *v *= rise(up) * rise(down);
        }
        Some(Stages { hidden, durations: durations.iter().map(|&n| n as f32).collect(), prosody, acoustic, noise, wave })
    }

    /// パルス列と雑音を、それぞれコマごとのフィルタに通して足す。
    fn vocode(&self, acoustic: &[f32], f0: &[f32], noise: &[f32]) -> Vec<f32> {
        let last = f0.len() - 1;
        let h = self.harmonic.run(acoustic);
        let width = self.harmonic.output;
        let (causal, anti) = (lifter(CAUSAL, 0), lifter(ANTI, 1));
        let mut wave = self.harmonic_filter.run(&pulse_train(f0), |j, buf| {
            let sub = j.min(2 * last + 1);
            let a = &h[sub / 2 * width..][..width];
            let b = &h[((sub + 1) / 2).min(last) * width..][..width];
            for i in 0..CAUSAL {
                buf[i].re = 0.5 * (a[i] + b[i]) * causal[i];
            }
            buf[0].re += a[CAUSAL + ANTI + sub % 2];
            for i in 0..ANTI {
                buf[512 - 1 - i].re = 0.5 * (a[CAUSAL + i] + b[CAUSAL + i]) * anti[i];
            }
        });
        let n = self.noise.run(acoustic);
        let width = self.noise.output;
        let shape = lifter(NOISE_CEP, 0);
        let hiss = self.noise_filter.run(noise, |j, buf| {
            let sub = j.min(4 * last + 3);
            let a = &n[sub / 4 * width..][..width];
            for i in 0..NOISE_CEP {
                buf[i].re = a[i] * shape[i];
            }
            buf[0].re += a[NOISE_CEP + sub % 4];
        });
        add(&mut wave, &hiss);
        wave
    }

    pub fn voice(&self, name: &str) -> Option<usize> {
        self.voices.iter().position(|v| v == name)
    }

    /// 文章全体の音。読む物がなければ空。
    pub fn speak(&self, reader: &Reader, text: &str, voice: usize) -> Res<Vec<f32>> {
        let mut queue = text::sentences(&text::finished(text));
        queue.reverse();
        let (mut wave, mut count) = (Vec::new(), 0);
        while let Some(piece) = queue.pop() {
            let Some(layer) = reader.read(&piece)? else { continue };
            if let Some(s) = self.utterance(&layer, voice, count) {
                if s.wave.iter().any(|v| !v.is_finite()) {
                    return Err("音が壊れました".into());
                }
                wave.extend(s.wave);
                count += 1;
                continue;
            }
            let pieces = text::shorter(&piece);
            if pieces.is_empty() {
                return Err("1語が長すぎます".into());
            }
            queue.extend(pieces.into_iter().rev());
        }
        let peak = wave.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        if peak > 0.99 {
            wave.iter_mut().for_each(|v| *v *= 0.99 / peak);
        }
        Ok(wave)
    }
}

pub fn wav(wave: &[f32]) -> Vec<u8> {
    let bytes = wave.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]); // PCM、モノラル
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend(wave.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()));
    out
}
