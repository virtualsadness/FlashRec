//! Tampon audio circulaire par blocs de 0,1 s (48 kHz stéréo int16). Les blocs silencieux ne coûtent rien.
//! Chaque échantillon est relié à l'horloge murale pour s'aligner exactement sur la vidéo.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

pub const RATE: usize = 48_000;
pub const CH: usize = 2;
pub const BLOCK: usize = RATE / 10; // trames par bloc

struct Inner {
    max_blocks: u64,
    blocks: HashMap<u64, Option<Box<[i16]>>>,
    cur: Vec<i16>,
    total: u64, // trames reçues depuis le début
    offsets: VecDeque<(f64, f64)>, // (temps mural, temps mural de la trame 0)
    last_push: f64,
    level: f32,
}

pub struct Ring {
    inner: Mutex<Inner>,
}

impl Ring {
    pub fn new(seconds: f64) -> Self {
        Ring {
            inner: Mutex::new(Inner {
                max_blocks: (seconds * 10.0) as u64 + 2,
                blocks: HashMap::new(),
                cur: vec![0; BLOCK * CH],
                total: 0,
                offsets: VecDeque::new(),
                last_push: 0.0,
                level: 0.0,
            }),
        }
    }

    pub fn set_seconds(&self, seconds: f64) {
        self.inner.lock().unwrap().max_blocks = (seconds * 10.0) as u64 + 2;
    }

    pub fn level(&self) -> f32 {
        self.inner.lock().unwrap().level
    }

    pub fn last_push(&self) -> f64 {
        self.inner.lock().unwrap().last_push
    }

    pub fn decay(&self) {
        self.inner.lock().unwrap().level *= 0.5;
    }

    /// pcm : échantillons entrelacés (gauche, droite, gauche…)
    pub fn push(&self, pcm: &[i16], now: f64) {
        let n = pcm.len() / CH;
        if n == 0 {
            return;
        }
        let mut s = self.inner.lock().unwrap();
        let mut i = 0usize;
        let mut peak = 0i32;
        while i < n {
            let off = (s.total % BLOCK as u64) as usize;
            let k = (BLOCK - off).min(n - i);
            s.cur[off * CH..(off + k) * CH].copy_from_slice(&pcm[i * CH..(i + k) * CH]);
            i += k;
            s.total += k as u64;
            if s.total % BLOCK as u64 == 0 {
                let bi = s.total / BLOCK as u64 - 1;
                let loud = s.cur.iter().any(|v| v.unsigned_abs() > 3);
                let data = if loud { Some(s.cur.clone().into_boxed_slice()) } else { None };
                s.blocks.insert(bi, data);
                let max = s.max_blocks;
                if bi >= max {
                    let old = bi - max;
                    s.blocks.retain(|b, _| *b > old);
                }
            }
        }
        for v in pcm {
            peak = peak.max((*v as i32).abs());
        }
        let o = now - s.total as f64 / RATE as f64;
        match s.offsets.back_mut() {
            Some(last) if now - last.0 < 0.25 => {
                if o < last.1 {
                    last.1 = o;
                }
            }
            _ => {
                s.offsets.push_back((now, o));
                if s.offsets.len() > 6000 {
                    s.offsets.pop_front();
                }
            }
        }
        s.last_push = now;
        s.level = 0.8 * s.level + 0.2 * peak as f32 / 32768.0;
    }

    /// Comble un trou (aucune donnée reçue) avec du silence, pour garder l'alignement.
    pub fn pad_to(&self, now: f64) {
        let missing = {
            let s = self.inner.lock().unwrap();
            if s.offsets.is_empty() {
                return;
            }
            let o = s.offsets.iter().rev().take(20).map(|x| x.1).fold(f64::MAX, f64::min);
            ((now - o) * RATE as f64) as i64 - s.total as i64 - (RATE / 20) as i64
        };
        if missing > 0 {
            let m = (missing as usize).min(RATE * 10);
            self.push(&vec![0i16; m * CH], now);
        }
    }

    fn read(s: &Inner, lo: u64, hi: u64, out: &mut [i16]) {
        let cur_bi = s.total / BLOCK as u64;
        let mut b = lo / BLOCK as u64;
        while b * (BLOCK as u64) < hi {
            let st = lo.max(b * BLOCK as u64);
            let en = hi.min((b + 1) * BLOCK as u64);
            let data: Option<&[i16]> = if b == cur_bi { Some(&s.cur) } else { s.blocks.get(&b).and_then(|d| d.as_deref()) };
            if let Some(d) = data {
                let src = &d[((st - b * BLOCK as u64) as usize) * CH..((en - b * BLOCK as u64) as usize) * CH];
                out[((st - lo) as usize) * CH..((en - lo) as usize) * CH].copy_from_slice(src);
            }
            b += 1;
        }
    }

    fn offset_near(s: &Inner, t: f64) -> Option<f64> {
        let near: Vec<f64> = s.offsets.iter().filter(|(w, _)| (w - t).abs() < 4.0).map(|x| x.1).collect();
        let c = if near.is_empty() { s.offsets.iter().rev().take(40).map(|x| x.1).collect() } else { near };
        c.into_iter().reduce(f64::min)
    }

    /// Son entre deux instants (temps mural), entrelacé.
    pub fn get(&self, t0: f64, t1: f64) -> Vec<i16> {
        let n = (((t1 - t0) * RATE as f64).round().max(0.0)) as usize;
        let mut out = vec![0i16; n * CH];
        let s = self.inner.lock().unwrap();
        let oldest = (s.total / BLOCK as u64).saturating_sub(s.max_blocks) * BLOCK as u64;
        let mut prev: Option<f64> = None;
        let mut b0 = 0usize;
        while b0 < n {
            let b1 = n.min(b0 + 2 * RATE);
            if let Some(mut off) = Self::offset_near(&s, t0 + (b0 + b1) as f64 / 2.0 / RATE as f64) {
                if let Some(p) = prev {
                    if (off - p).abs() < 0.02 {
                        off = p;
                    }
                }
                prev = Some(off);
                let i0 = ((t0 - off) * RATE as f64).round() as i64 + b0 as i64;
                let lo = i0.max(oldest as i64);
                let hi = (i0 + (b1 - b0) as i64).min(s.total as i64);
                if hi > lo {
                    let a = (b0 as i64 + lo - i0) as usize;
                    let len = (hi - lo) as usize;
                    Self::read(&s, lo as u64, hi as u64, &mut out[a * CH..(a + len) * CH]);
                }
            }
            b0 = b1;
        }
        out
    }
}
