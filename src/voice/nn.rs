//! 2つのモデルが使う層。行列はすべて行優先 [時間, 次元]、1文ずつ（バッチなし）。
use super::weights::{Res, Weights};
use std::sync::atomic::{AtomicUsize, Ordering};

pub static THREADS: AtomicUsize = AtomicUsize::new(1);

/// 行列の見方：`data[start + 行*rs + 列*cs]`
#[derive(Clone, Copy)]
struct View<'a> {
    data: &'a [f32],
    rs: usize,
    cs: usize,
}

/// dst[m, n] = a[m, k] * b[k, n]。このクレートで `unsafe` を書くのはここだけ。
fn matmul(dst: &mut [f32], a: View, b: View, m: usize, k: usize, n: usize) {
    if m == 0 || n == 0 {
        return;
    }
    assert!(k > 0 && dst.len() == m * n);
    assert!((m - 1) * a.rs + (k - 1) * a.cs < a.data.len());
    assert!((k - 1) * b.rs + (n - 1) * b.cs < b.data.len());
    let threads = THREADS.load(Ordering::Relaxed);
    let par = if threads > 1 { gemm::Parallelism::Rayon(threads) } else { gemm::Parallelism::None };
    // SAFETY: 上の assert で、読む所も書く所もスライスの中に収まる。dst は &mut なので重ならない。
    unsafe {
        gemm::gemm(
            m, n, k, dst.as_mut_ptr(), 1, n as isize, false,
            a.data.as_ptr(), a.cs as isize, a.rs as isize,
            b.data.as_ptr(), b.cs as isize, b.rs as isize,
            0.0, 1.0, false, false, false, par,
        );
    }
}

/// まとめて計算できる形（分岐なし）の exp。
#[inline(always)]
pub fn exp(x: f32) -> f32 {
    const MAGIC: f32 = 12_582_912.0;
    let x = x.clamp(-87.0, 88.0);
    let n = x * std::f32::consts::LOG2_E + MAGIC;
    let k = n - MAGIC;
    let r = x - k * 0.693_359_4 + k * 2.121_944_4e-4;
    let p = 1.0 + r * (1.0 + r * (0.5 + r * (1.666_666_6e-1 + r * (4.166_579_6e-2 + r * (8.333_345e-3 + r * 1.388_9e-3)))));
    p * f32::from_bits((n.to_bits().wrapping_sub(MAGIC.to_bits()).wrapping_add(127)) << 23)
}

/// 正確な GELU（erf は Abramowitz-Stegun 7.1.26、誤差 1.5e-7）。
fn gelu(x: &mut [f32]) {
    for v in x {
        let z = v.abs() * std::f32::consts::FRAC_1_SQRT_2;
        let t = 1.0 / (1.0 + 0.327_591_1 * z);
        let tail = t * (0.254_829_6 + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4)))) * exp(-z * z);
        *v = 0.5 * (*v + v.abs() * (1.0 - tail));
    }
}

fn relu(x: &mut [f32]) {
    x.iter_mut().for_each(|v| *v = v.max(0.0));
}

pub fn add(x: &mut [f32], y: &[f32]) {
    assert_eq!(x.len(), y.len());
    x.iter_mut().zip(y).for_each(|(a, b)| *a += b);
}

pub fn argmax(row: &[f32]) -> usize {
    let mut best = 0;
    for (i, v) in row.iter().enumerate() {
        if *v > row[best] {
            best = i;
        }
    }
    best
}

pub struct Linear {
    w: Vec<f32>,
    b: Vec<f32>,
    input: usize,
    pub output: usize,
}

impl Linear {
    pub fn load(w: &mut Weights, name: &str, input: usize, output: usize) -> Res<Self> {
        Ok(Self {
            w: w.get(&format!("{name}.weight"), &[output, input])?,
            b: w.get(&format!("{name}.bias"), &[output])?,
            input,
            output,
        })
    }

    pub fn load_no_bias(w: &mut Weights, name: &str, input: usize, output: usize) -> Res<Self> {
        Ok(Self { w: w.get(&format!("{name}.weight"), &[output, input])?, b: vec![], input, output })
    }

    pub fn run(&self, x: &[f32]) -> Vec<f32> {
        let t = x.len() / self.input;
        assert_eq!(x.len(), t * self.input);
        let mut y = vec![0.0; t * self.output];
        matmul(&mut y, View { data: x, rs: self.input, cs: 1 }, View { data: &self.w, rs: 1, cs: self.input },
               t, self.input, self.output);
        if !self.b.is_empty() {
            y.chunks_exact_mut(self.output).for_each(|row| add(row, &self.b));
        }
        y
    }
}

pub struct Embedding {
    w: Vec<f32>,
    d: usize,
}

impl Embedding {
    pub fn load(w: &mut Weights, name: &str, n: usize, d: usize) -> Res<Self> {
        Ok(Self { w: w.get(&format!("{name}.weight"), &[n, d])?, d })
    }
    pub fn row(&self, i: usize) -> &[f32] {
        &self.w[i * self.d..(i + 1) * self.d]
    }
}

pub struct LayerNorm {
    w: Vec<f32>,
    b: Vec<f32>,
}

impl LayerNorm {
    pub fn load(w: &mut Weights, name: &str, d: usize) -> Res<Self> {
        Ok(Self { w: w.get(&format!("{name}.weight"), &[d])?, b: w.get(&format!("{name}.bias"), &[d])? })
    }
    pub fn run(&self, x: &[f32]) -> Vec<f32> {
        let mut y = x.to_vec();
        let d = self.w.len();
        for row in y.chunks_exact_mut(d) {
            let mean = row.iter().sum::<f32>() / d as f32;
            let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / d as f32;
            let scale = 1.0 / (var + 1e-5).sqrt();
            for ((v, w), b) in row.iter_mut().zip(&self.w).zip(&self.b) {
                *v = (*v - mean) * scale * w + b;
            }
        }
        y
    }
}

/// 位置を回転で入れる表（偶数・奇数の組）。
pub struct Rotary {
    cos: Vec<f32>,
    sin: Vec<f32>,
    half: usize,
}

impl Rotary {
    pub fn new(size: usize, width: usize) -> Self {
        let half = width / 2;
        let (mut cos, mut sin) = (Vec::new(), Vec::new());
        for t in 0..size {
            for i in 0..half {
                let angle = t as f32 * (1.0 / 10000f32.powf((2 * i) as f32 / width as f32));
                cos.push(angle.cos());
                sin.push(angle.sin());
            }
        }
        Self { cos, sin, half }
    }
    fn apply(&self, x: &mut [f32], t: usize) {
        let at = t * self.half;
        for (i, p) in x.chunks_exact_mut(2).enumerate() {
            let (c, s) = (self.cos[at + i], self.sin[at + i]);
            (p[0], p[1]) = (p[0] * c - p[1] * s, p[0] * s + p[1] * c);
        }
    }
}

/// q [t, d]、k と v [s, d] の多頭注意（出口の全結合の手前まで）。
fn attend(q: &[f32], k: &[f32], v: &[f32], d: usize, heads: usize) -> Vec<f32> {
    let (t, s, w) = (q.len() / d, k.len() / d, d / heads);
    let mut out = vec![0.0; t * d];
    let mut score = vec![0.0; t * s];
    let mut part = vec![0.0; t * w];
    let scale = 1.0 / (w as f32).sqrt();
    for h in 0..heads {
        let at = h * w;
        matmul(&mut score, View { data: &q[at..], rs: d, cs: 1 }, View { data: &k[at..], rs: 1, cs: d }, t, w, s);
        for row in score.chunks_exact_mut(s) {
            let top = row.iter().fold(f32::MIN, |a, &b| a.max(b));
            row.iter_mut().for_each(|x| *x = exp((*x - top) * scale));
            let norm = 1.0 / row.iter().sum::<f32>();
            row.iter_mut().for_each(|x| *x *= norm);
        }
        matmul(&mut part, View { data: &score, rs: s, cs: 1 }, View { data: &v[at..], rs: d, cs: 1 }, t, s, w);
        for (o, p) in out.chunks_exact_mut(d).zip(part.chunks_exact(w)) {
            o[at..at + w].copy_from_slice(p);
        }
    }
    out
}

/// [t, 3d] を q・k・v に分ける。
fn split3(x: &[f32], d: usize) -> [Vec<f32>; 3] {
    let mut out = [(); 3].map(|_| Vec::with_capacity(x.len() / 3));
    for row in x.chunks_exact(3 * d) {
        for (o, part) in out.iter_mut().zip(row.chunks_exact(d)) {
            o.extend_from_slice(part);
        }
    }
    out
}

// ---- 声のモデルの層 ----

pub struct Block {
    norm1: LayerNorm,
    qkv: Linear,
    out: Linear,
    norm2: LayerNorm,
    depth_w: Vec<f32>, // [kernel, d]
    depth_b: Vec<f32>,
    expand: Linear,
    project: Linear,
}

pub struct Stack {
    blocks: Vec<Block>,
    norm: LayerNorm,
    d: usize,
    heads: usize,
}

impl Stack {
    pub fn load(w: &mut Weights, name: &str, layers: usize, d: usize, heads: usize, ff: usize, kernel: usize) -> Res<Self> {
        let mut blocks = Vec::new();
        for i in 0..layers {
            let p = format!("{name}.blocks.{i}");
            let raw = w.get(&format!("{p}.depthwise.weight"), &[d, 1, kernel])?;
            let depth_w = (0..kernel).flat_map(|k| (0..d).map(move |c| (c, k))).map(|(c, k)| raw[c * kernel + k]).collect();
            blocks.push(Block {
                norm1: LayerNorm::load(w, &format!("{p}.norm1"), d)?,
                qkv: Linear::load(w, &format!("{p}.attention.qkv"), d, 3 * d)?,
                out: Linear::load(w, &format!("{p}.attention.out"), d, d)?,
                norm2: LayerNorm::load(w, &format!("{p}.norm2"), d)?,
                depth_w,
                depth_b: w.get(&format!("{p}.depthwise.bias"), &[d])?,
                expand: Linear::load(w, &format!("{p}.expand"), d, ff)?,
                project: Linear::load(w, &format!("{p}.project"), ff, d)?,
            });
        }
        Ok(Self { blocks, norm: LayerNorm::load(w, &format!("{name}.norm"), d)?, d, heads })
    }

    pub fn run(&self, mut x: Vec<f32>) -> Vec<f32> {
        let (d, t) = (self.d, x.len() / self.d);
        let table = Rotary::new(t, d / self.heads);
        for b in &self.blocks {
            let [mut q, mut k, v] = split3(&b.qkv.run(&b.norm1.run(&x)), d);
            for m in [&mut q, &mut k] {
                for (i, row) in m.chunks_exact_mut(d).enumerate() {
                    row.chunks_exact_mut(d / self.heads).for_each(|h| table.apply(h, i));
                }
            }
            add(&mut x, &b.out.run(&attend(&q, &k, &v, d, self.heads)));
            let mut y = b.expand.run(&depthwise(&b.norm2.run(&x), &b.depth_w, &b.depth_b));
            gelu(&mut y);
            add(&mut x, &b.project.run(&y));
        }
        self.norm.run(&x)
    }
}

/// 次元ごとの畳み込み。両端は 0 で埋める。w は [kernel, d]。
fn depthwise(x: &[f32], w: &[f32], b: &[f32]) -> Vec<f32> {
    let d = b.len();
    let (t, pad) = (x.len() / d, w.len() / d / 2);
    let mut y = Vec::with_capacity(x.len());
    for i in 0..t {
        y.extend_from_slice(b);
        let row = &mut y[i * d..];
        for (k, w) in w.chunks_exact(d).enumerate() {
            let Some(j) = (i + k).checked_sub(pad).filter(|&j| j < t) else { continue };
            for ((o, w), v) in row.iter_mut().zip(w).zip(&x[j * d..(j + 1) * d]) {
                *o += w * v;
            }
        }
    }
    y
}

/// 幅3の畳み込み。3コマ分を横に並べて全結合にする。
struct Conv3(Linear);

impl Conv3 {
    fn load(w: &mut Weights, name: &str, input: usize, output: usize) -> Res<Self> {
        Ok(Self(Linear {
            w: w.get(&format!("{name}.weight"), &[output, input, 3])?,
            b: w.get(&format!("{name}.bias"), &[output])?,
            input: input * 3,
            output,
        }))
    }
    fn run(&self, x: &[f32]) -> Vec<f32> {
        let d = self.0.input / 3;
        let t = x.len() / d;
        let mut wide = vec![0.0; t * d * 3];
        for i in 0..t {
            for k in 0..3 {
                let Some(j) = (i + k).checked_sub(1).filter(|&j| j < t) else { continue };
                for c in 0..d {
                    wide[i * d * 3 + c * 3 + k] = x[j * d + c];
                }
            }
        }
        self.0.run(&wide)
    }
}

pub struct Predictor {
    conv1: Conv3,
    conv2: Conv3,
    norm1: LayerNorm,
    norm2: LayerNorm,
    out: Linear,
}

impl Predictor {
    pub fn load(w: &mut Weights, name: &str, d: usize, p: usize, outputs: usize) -> Res<Self> {
        Ok(Self {
            conv1: Conv3::load(w, &format!("{name}.conv1"), d, p)?,
            conv2: Conv3::load(w, &format!("{name}.conv2"), p, p)?,
            norm1: LayerNorm::load(w, &format!("{name}.norm1"), p)?,
            norm2: LayerNorm::load(w, &format!("{name}.norm2"), p)?,
            out: Linear::load(w, &format!("{name}.out"), p, outputs)?,
        })
    }
    pub fn run(&self, x: &[f32]) -> Vec<f32> {
        let mut x = self.conv1.run(x);
        gelu(&mut x);
        let mut x = self.conv2.run(&self.norm1.run(&x));
        gelu(&mut x);
        self.out.run(&self.norm2.run(&x))
    }
}

// ---- 読みのモデルの層（PyTorch の Transformer、norm_first、relu） ----

struct Mha {
    qkv: [Linear; 3],
    out: Linear,
    heads: usize,
}

impl Mha {
    fn load(w: &mut Weights, name: &str, d: usize, heads: usize) -> Res<Self> {
        let weight = w.get(&format!("{name}.in_proj_weight"), &[3 * d, d])?;
        let bias = w.get(&format!("{name}.in_proj_bias"), &[3 * d])?;
        let part = |i: usize| Linear {
            w: weight[i * d * d..(i + 1) * d * d].to_vec(),
            b: bias[i * d..(i + 1) * d].to_vec(),
            input: d,
            output: d,
        };
        Ok(Self { qkv: [part(0), part(1), part(2)], out: Linear::load(w, &format!("{name}.out_proj"), d, d)?, heads })
    }
    fn run(&self, x: &[f32], memory: &[f32]) -> Vec<f32> {
        let [q, k, v] = &self.qkv;
        self.out.run(&attend(&q.run(x), &k.run(memory), &v.run(memory), self.out.output, self.heads))
    }
}

/// エンコーダの層。`cross` があればデコーダの層。
pub struct Layer {
    own: Mha,
    cross: Option<Mha>,
    norms: Vec<LayerNorm>,
    linear1: Linear,
    linear2: Linear,
}

impl Layer {
    pub fn load_all(w: &mut Weights, name: &str, layers: usize, d: usize, heads: usize, ff: usize, decoder: bool) -> Res<Vec<Self>> {
        (0..layers)
            .map(|i| {
                let p = format!("{name}.layers.{i}");
                Ok(Self {
                    own: Mha::load(w, &format!("{p}.self_attn"), d, heads)?,
                    cross: if decoder { Some(Mha::load(w, &format!("{p}.multihead_attn"), d, heads)?) } else { None },
                    norms: (1..=if decoder { 3 } else { 2 })
                        .map(|n| LayerNorm::load(w, &format!("{p}.norm{n}"), d))
                        .collect::<Res<_>>()?,
                    linear1: Linear::load(w, &format!("{p}.linear1"), d, ff)?,
                    linear2: Linear::load(w, &format!("{p}.linear2"), ff, d)?,
                })
            })
            .collect()
    }
    pub fn run(&self, x: &mut [f32], memory: &[f32]) {
        let mut norms = self.norms.iter();
        let mut norm = |x: &[f32]| norms.next().expect("層の数は load_all が決める").run(x);
        let y = norm(x);
        add(x, &self.own.run(&y, &y));
        if let Some(cross) = &self.cross {
            let y = norm(x);
            add(x, &cross.run(&y, memory));
        }
        let mut y = self.linear1.run(&norm(x));
        relu(&mut y);
        add(x, &self.linear2.run(&y));
    }
}
