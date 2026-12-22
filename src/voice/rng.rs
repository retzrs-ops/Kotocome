//! torch.randn(n, generator=manual_seed(seed)) と同じ並びの乱数。Python 版と同じ雑音にして突き合わせるため。
struct Mt {
    state: [u32; 624],
    at: usize,
}

impl Mt {
    fn new(seed: u32) -> Self {
        let mut state = [seed; 624];
        for i in 1..624 {
            state[i] = 1_812_433_253u32.wrapping_mul(state[i - 1] ^ (state[i - 1] >> 30)).wrapping_add(i as u32);
        }
        Self { state, at: 624 }
    }
    fn next(&mut self) -> u32 {
        if self.at == 624 {
            for i in 0..624 {
                let y = (self.state[i] & 0x8000_0000) | (self.state[(i + 1) % 624] & 0x7fff_ffff);
                self.state[i] = self.state[(i + 397) % 624] ^ (y >> 1) ^ if y & 1 == 1 { 0x9908_b0df } else { 0 };
            }
            self.at = 0;
        }
        let mut y = self.state[self.at];
        self.at += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }
}

/// n は 16 の倍数（1コマが 256 なので必ずそうなる）。
pub fn randn(n: usize, seed: u32) -> Vec<f32> {
    assert_eq!(n % 16, 0);
    let mut mt = Mt::new(seed);
    let mut out: Vec<f32> = (0..n).map(|_| (mt.next() & 0xff_ffff) as f32 / 16_777_216.0).collect();
    for b in out.chunks_exact_mut(16) {
        for j in 0..8 {
            let radius = (-2.0 * (1.0 - b[j]).ln()).sqrt();
            let (sin, cos) = (2.0 * std::f32::consts::PI * b[j + 8]).sin_cos();
            (b[j], b[j + 8]) = (radius * cos, radius * sin);
        }
    }
    out
}
