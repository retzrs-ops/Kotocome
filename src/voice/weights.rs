//! model.safetensors の読み込み。必要な重みだけを1つずつ読み、ファイル全体は抱えない。
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub type Res<T> = Result<T, String>;

pub struct Weights {
    file: File,
    base: u64,
    index: HashMap<String, (Vec<usize>, u64, u64)>,
}

impl Weights {
    pub fn open(path: &Path) -> Res<Self> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let mut file = File::open(path).map_err(err)?;
        let total = file.metadata().map_err(err)?.len();
        let mut n = [0u8; 8];
        file.read_exact(&mut n).map_err(err)?;
        let n = u64::from_le_bytes(n);
        if n > 16 << 20 || n + 8 > total {
            return Err(format!("{}: 見出しが壊れています", path.display()));
        }
        let mut head = vec![0u8; n as usize];
        file.read_exact(&mut head).map_err(err)?;
        let head: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(&head).map_err(|e| e.to_string())?;
        let base = 8 + n;
        let mut index = HashMap::new();
        for (name, v) in head {
            if name == "__metadata__" {
                continue;
            }
            if v["dtype"] != "F32" {
                return Err(format!("{name}: F32 ではありません"));
            }
            let nums = |v: &serde_json::Value| -> Option<Vec<u64>> {
                v.as_array()?.iter().map(|x| x.as_u64()).collect()
            };
            let (Some(shape), Some(at)) = (nums(&v["shape"]), nums(&v["data_offsets"])) else {
                return Err(format!("{name}: 見出しが壊れています"));
            };
            if at.len() != 2 || at[1] < at[0] || at[1] > total - base {
                return Err(format!("{name}: 位置が範囲の外です"));
            }
            index.insert(name, (shape.iter().map(|&x| x as usize).collect(), at[0], at[1]));
        }
        Ok(Self { file, base, index })
    }

    /// 形が違えばエラー。
    pub fn get(&mut self, name: &str, shape: &[usize]) -> Res<Vec<f32>> {
        let (found, a, b) = self.index.get(name).ok_or_else(|| format!("重み {name} がありません"))?;
        let count: usize = shape.iter().product();
        if found != shape || (b - a) as usize != count * 4 {
            return Err(format!("重み {name} の形が {found:?} で、{shape:?} ではありません"));
        }
        self.file.seek(SeekFrom::Start(self.base + a)).map_err(|e| e.to_string())?;
        let mut out = Vec::with_capacity(count);
        let mut buf = vec![0u8; 1 << 16];
        let mut left = count * 4;
        while left > 0 {
            let n = left.min(buf.len());
            self.file.read_exact(&mut buf[..n]).map_err(|e| e.to_string())?;
            out.extend(buf[..n].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
            left -= n;
        }
        Ok(out)
    }
}
