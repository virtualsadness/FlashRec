//! Écriture d'un fichier MP4 (H.264 ou AV1 + pistes AAC), index en tête pour une lecture immédiate.

use std::io::Write;
use std::path::Path;

/// Découpe un flux « Annex B » en unités NAL (sans les codes de départ).
pub fn nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut e = if k + 1 < starts.len() { starts[k + 1] - 3 } else { data.len() };
        while e > s && data[e - 1] == 0 {
            e -= 1; // zéro du code de départ suivant (00 00 00 01)
        }
        if e > s {
            out.push(&data[s..e]);
        }
    }
    out
}

pub fn is_keyframe(data: &[u8]) -> bool {
    nals(data).iter().any(|n| n[0] & 0x1f == 5)
}

/// AV1 : lit un entier « leb128 ». Renvoie (valeur, octets lus).
fn leb128(d: &[u8]) -> Option<(usize, usize)> {
    let mut v = 0usize;
    for i in 0..8 {
        let b = *d.get(i)?;
        v |= ((b & 0x7f) as usize) << (7 * i);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

fn put_leb128(out: &mut Vec<u8>, mut v: usize) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// AV1 : découpe une image en OBU. Renvoie (type, en-tête sans le champ taille, contenu).
pub fn obus(data: &[u8]) -> Vec<(u8, Vec<u8>, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let h = data[i];
        let (kind, ext, sized) = ((h >> 3) & 0x0f, h & 0x04 != 0, h & 0x02 != 0);
        let mut head = vec![h & !0x02];
        i += 1;
        if ext {
            match data.get(i) {
                Some(e) => head.push(*e),
                None => break,
            }
            i += 1;
        }
        let len = if sized {
            match leb128(&data[i..]) {
                Some((n, k)) => {
                    i += k;
                    n
                }
                None => break,
            }
        } else {
            data.len() - i
        };
        let end = (i + len).min(data.len());
        out.push((kind, head, &data[i..end]));
        i = end;
    }
    out
}

/// AV1 : image clé ? (en-tête d'image : show_existing_frame = 0 et frame_type = KEY_FRAME)
pub fn av1_is_key(data: &[u8]) -> bool {
    obus(data).iter().any(|(k, _, p)| (*k == 3 || *k == 6) && p.first().is_some_and(|b| b & 0x80 == 0 && (b >> 5) & 3 == 0))
}

/// AV1 : OBU réécrite au format MP4 (avec son champ taille).
fn obu_sized(head: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 8);
    v.push(head[0] | 0x02);
    v.extend_from_slice(&head[1..]);
    put_leb128(&mut v, payload.len());
    v.extend_from_slice(payload);
    v
}

pub struct Video {
    pub width: u32,
    pub height: u32,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// (données « longueur + NAL », durée en 1/90000 s, image clé), dans l'ordre de décodage
    pub samples: Vec<(Vec<u8>, u32, bool)>,
    /// images B : décalage affichage − décodage de chaque image (vide sinon) et retard initial
    pub ctts: Vec<u32>,
    pub delay: u32,
    /// AV1 : `sps` contient alors l'OBU « en-tête de séquence »
    pub av1: bool,
}

impl Video {
    /// Construit la piste à partir d'images Annex B horodatées (secondes).
    pub fn from_packets(width: u32, height: u32, fps: u32, pk: &[(f64, &[u8])], params: (&[u8], &[u8])) -> Video {
        let (mut sps, mut pps) = (params.0.to_vec(), params.1.to_vec());
        let mut samples = Vec::with_capacity(pk.len());
        for (i, (t, d)) in pk.iter().enumerate() {
            let mut buf = Vec::with_capacity(d.len() + 16);
            let mut key = false;
            for n in nals(d) {
                match n[0] & 0x1f {
                    7 => sps = n.to_vec(),
                    8 => pps = n.to_vec(),
                    9 => {}
                    t => {
                        key |= t == 5;
                        buf.extend_from_slice(&(n.len() as u32).to_be_bytes());
                        buf.extend_from_slice(n);
                    }
                }
            }
            let dur = match pk.get(i + 1) {
                Some((t2, _)) => ((t2 - t) * 90_000.0).round().max(1.0) as u32,
                None => 90_000 / fps.max(1),
            };
            samples.push((buf, dur, key));
        }
        let (mut ctts, mut delay) = (Vec::new(), 0);
        if pk.windows(2).any(|w| w[1].0 < w[0].0) {
            // images B : arrivent dans l'ordre de décodage, horodatées à l'affichage.
            // Décodage = horodatages triés, reculés du retard nécessaire pour ne jamais afficher avant de décoder.
            let t0 = pk.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let pts: Vec<i64> = pk.iter().map(|p| ((p.0 - t0) * 90_000.0).round() as i64).collect();
            let mut sorted = pts.clone();
            sorted.sort_unstable();
            let d = pts.iter().zip(&sorted).map(|(p, s)| s - p).max().unwrap_or(0).max(0);
            let dts: Vec<i64> = sorted.iter().map(|s| s - d).collect();
            let last = 90_000 / fps.max(1) as i64;
            for i in 0..samples.len() {
                samples[i].1 = dts.get(i + 1).map(|n| n - dts[i]).unwrap_or(last).max(1) as u32;
            }
            ctts = pts.iter().zip(&dts).map(|(p, q)| (p - q) as u32).collect();
            delay = d as u32;
        }
        Video { width, height, sps, pps, samples, ctts, delay, av1: false }
    }

    /// AV1 : une image par paquet, sans les délimiteurs ; l'en-tête de séquence est gardé pour « av1C ».
    pub fn from_av1_packets(width: u32, height: u32, fps: u32, pk: &[(f64, &[u8])]) -> Video {
        let mut seq = Vec::new();
        let mut samples = Vec::with_capacity(pk.len());
        for (i, (t, d)) in pk.iter().enumerate() {
            let mut buf = Vec::with_capacity(d.len() + 8);
            for (kind, head, payload) in obus(d) {
                match kind {
                    2 | 15 => {} // délimiteur temporel, remplissage
                    _ => {
                        let o = obu_sized(&head, payload);
                        if kind == 1 && seq.is_empty() {
                            seq = o.clone();
                        }
                        buf.extend_from_slice(&o);
                    }
                }
            }
            let dur = match pk.get(i + 1) {
                Some((t2, _)) => ((t2 - t) * 90_000.0).round().max(1.0) as u32,
                None => 90_000 / fps.max(1),
            };
            samples.push((buf, dur, av1_is_key(d)));
        }
        Video { width, height, sps: seq, pps: Vec::new(), samples, ctts: Vec::new(), delay: 0, av1: true }
    }
}

/// Lecteur de bits (en-tête de séquence AV1).
struct Bits<'a> {
    d: &'a [u8],
    i: usize,
}

impl Bits<'_> {
    fn get(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            let b = self.d.get(self.i / 8).map(|x| (x >> (7 - self.i % 8)) & 1).unwrap_or(0);
            v = (v << 1) | b as u32;
            self.i += 1;
        }
        v
    }
}

/// « av1C » : profil, niveau et palier lus dans l'en-tête de séquence (le reste : 8 bits, 4:2:0).
fn av1c(seq: &[u8]) -> Vec<u8> {
    let (mut profile, mut level, mut tier) = (0, 8, 0);
    if let Some((_, _, p)) = obus(seq).into_iter().find(|o| o.0 == 1) {
        let mut b = Bits { d: p, i: 0 };
        profile = b.get(3);
        let _still = b.get(1);
        if b.get(1) == 1 {
            level = b.get(5);
        } else {
            let timing = b.get(1);
            let mut dm = 0;
            let mut buf_len = 0;
            if timing == 1 {
                b.get(32);
                b.get(32);
                if b.get(1) == 1 {
                    // num_ticks_per_picture_minus_1 (uvlc)
                    let mut z = 0;
                    while b.get(1) == 0 && z < 32 {
                        z += 1;
                    }
                    if z < 32 {
                        b.get(z);
                    }
                }
                dm = b.get(1);
                if dm == 1 {
                    buf_len = b.get(5) + 1;
                    b.get(32);
                    b.get(10);
                }
            }
            let idd = b.get(1);
            let _n = b.get(5);
            b.get(12);
            level = b.get(5);
            if level > 7 {
                tier = b.get(1);
            }
            let _ = (dm, buf_len, idd);
        }
    }
    let mut c = vec![0x81, ((profile as u8) << 5) | (level as u8 & 0x1f), ((tier as u8) << 7) | 0x0c, 0];
    c.extend_from_slice(seq);
    c
}

pub struct Audio {
    pub title: String,
    pub frames: Vec<Vec<u8>>,
    pub kbps: u32,
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}
fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![version];
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    bx(kind, &b)
}
fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}
fn u16b(v: u16) -> [u8; 2] {
    v.to_be_bytes()
}
fn u32b(v: u32) -> [u8; 4] {
    v.to_be_bytes()
}

const MATRIX: [u32; 9] = [0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x4000_0000];

fn matrix() -> Vec<u8> {
    MATRIX.iter().flat_map(|v| v.to_be_bytes()).collect()
}

struct Track {
    id: u32,
    timescale: u32,
    sizes: Vec<u32>,
    durs: Vec<u32>,
    keys: Option<Vec<u32>>,
    stsd: Vec<u8>,
    handler: &'static [u8; 4],
    name: String,
    video: Option<(u32, u32)>,
    enabled: bool,
    ctts: Vec<u32>,
    delay: u32,
}

impl Track {
    fn duration(&self) -> u64 {
        self.durs.iter().map(|&d| d as u64).sum()
    }

    fn trak(&self, offsets: &[u64], movie_ts: u32) -> Vec<u8> {
        let dur = self.duration();
        let mdur = dur * movie_ts as u64 / self.timescale as u64;
        let mut tk = Vec::new();
        tk.extend_from_slice(&[0; 8]);
        tk.extend_from_slice(&u32b(self.id));
        tk.extend_from_slice(&[0; 4]);
        tk.extend_from_slice(&u32b(mdur as u32));
        tk.extend_from_slice(&[0; 8]);
        tk.extend_from_slice(&u16b(0)); // couche
        tk.extend_from_slice(&u16b(if self.video.is_some() { 0 } else { 1 })); // groupe : une piste son à la fois
        tk.extend_from_slice(&u16b(if self.video.is_some() { 0 } else { 0x0100 }));
        tk.extend_from_slice(&[0; 2]);
        tk.extend_from_slice(&matrix());
        let (w, h) = self.video.unwrap_or((0, 0));
        tk.extend_from_slice(&u32b(w << 16));
        tk.extend_from_slice(&u32b(h << 16));
        let tkhd = full(b"tkhd", 0, if self.enabled { 3 } else { 2 }, &tk);

        let mut md = Vec::new();
        md.extend_from_slice(&[0; 8]);
        md.extend_from_slice(&u32b(self.timescale));
        md.extend_from_slice(&u32b(dur as u32));
        md.extend_from_slice(&u16b(0x55c4)); // « und »
        md.extend_from_slice(&[0; 2]);
        let mdhd = full(b"mdhd", 0, 0, &md);
        let mut hd = vec![0u8; 4];
        hd.extend_from_slice(self.handler);
        hd.extend_from_slice(&[0; 12]);
        hd.extend_from_slice(self.name.as_bytes());
        hd.push(0);
        let hdlr = full(b"hdlr", 0, 0, &hd);

        let xmhd = if self.video.is_some() { full(b"vmhd", 0, 1, &[0; 8]) } else { full(b"smhd", 0, 0, &[0; 4]) };
        let dref = full(b"dref", 0, 0, &cat(&[u32b(1).to_vec(), full(b"url ", 0, 1, &[])]));
        let dinf = bx(b"dinf", &dref);

        // durées compressées (stts)
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for &d in &self.durs {
            match runs.last_mut() {
                Some(r) if r.1 == d => r.0 += 1,
                _ => runs.push((1, d)),
            }
        }
        let mut st = u32b(runs.len() as u32).to_vec();
        for (n, d) in &runs {
            st.extend_from_slice(&u32b(*n));
            st.extend_from_slice(&u32b(*d));
        }
        let stts = full(b"stts", 0, 0, &st);
        let stss = self.keys.as_ref().map(|k| {
            let mut b = u32b(k.len() as u32).to_vec();
            for i in k {
                b.extend_from_slice(&u32b(*i));
            }
            full(b"stss", 0, 0, &b)
        });
        let stsc = full(b"stsc", 0, 0, &cat(&[u32b(1).to_vec(), u32b(1).to_vec(), u32b(1).to_vec(), u32b(1).to_vec()]));
        let mut sz = vec![0u8; 4];
        sz.extend_from_slice(&u32b(self.sizes.len() as u32));
        for s in &self.sizes {
            sz.extend_from_slice(&u32b(*s));
        }
        let stsz = full(b"stsz", 0, 0, &sz);
        let mut co = u32b(offsets.len() as u32).to_vec();
        for o in offsets {
            co.extend_from_slice(&o.to_be_bytes());
        }
        let co64 = full(b"co64", 0, 0, &co);
        let stsd = full(b"stsd", 0, 0, &cat(&[u32b(1).to_vec(), self.stsd.clone()]));
        let mut stbl = vec![stsd, stts];
        if !self.ctts.is_empty() {
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for &c in &self.ctts {
                match runs.last_mut() {
                    Some(r) if r.1 == c => r.0 += 1,
                    _ => runs.push((1, c)),
                }
            }
            let mut b = u32b(runs.len() as u32).to_vec();
            for (n, c) in runs {
                b.extend_from_slice(&u32b(n));
                b.extend_from_slice(&u32b(c));
            }
            stbl.push(full(b"ctts", 0, 0, &b));
        }
        if let Some(s) = stss {
            stbl.push(s);
        }
        stbl.extend([stsc, stsz, co64]);
        let minf = bx(b"minf", &cat(&[xmhd, dinf, bx(b"stbl", &cat(&stbl))]));
        let mdia = bx(b"mdia", &cat(&[mdhd, hdlr, minf]));
        let mut parts = vec![tkhd];
        if self.delay > 0 {
            // l'affichage commence après le retard dû aux images B
            let mut el = u32b(1).to_vec();
            el.extend_from_slice(&u32b(mdur.saturating_sub(self.delay as u64 * movie_ts as u64 / self.timescale as u64) as u32));
            el.extend_from_slice(&u32b(self.delay));
            el.extend_from_slice(&[0, 1, 0, 0]);
            parts.push(bx(b"edts", &full(b"elst", 0, 0, &el)));
        }
        parts.push(mdia);
        if self.video.is_none() {
            // nom de la piste (lu par FFmpeg et les lecteurs comme « title »)
            parts.push(bx(b"udta", &bx(b"name", self.name.as_bytes())));
        }
        bx(b"trak", &cat(&parts))
    }
}

fn avc1(v: &Video) -> Vec<u8> {
    let mut avcc = vec![1, v.sps.get(1).copied().unwrap_or(100), v.sps.get(2).copied().unwrap_or(0), v.sps.get(3).copied().unwrap_or(40), 0xff, 0xe1];
    avcc.extend_from_slice(&u16b(v.sps.len() as u16));
    avcc.extend_from_slice(&v.sps);
    avcc.push(1);
    avcc.extend_from_slice(&u16b(v.pps.len() as u16));
    avcc.extend_from_slice(&v.pps);
    let mut e = vec![0u8; 6];
    e.extend_from_slice(&u16b(1));
    e.extend_from_slice(&[0; 16]);
    e.extend_from_slice(&u16b(v.width as u16));
    e.extend_from_slice(&u16b(v.height as u16));
    e.extend_from_slice(&u32b(0x0048_0000));
    e.extend_from_slice(&u32b(0x0048_0000));
    e.extend_from_slice(&[0; 4]);
    e.extend_from_slice(&u16b(1));
    let mut name = [0u8; 32];
    name[0] = 8;
    name[1..9].copy_from_slice(b"FlashRec");
    e.extend_from_slice(&name);
    e.extend_from_slice(&u16b(0x18));
    e.extend_from_slice(&u16b(0xffff));
    if v.av1 {
        e.extend(bx(b"av1C", &av1c(&v.sps)));
        return bx(b"av01", &e);
    }
    e.extend(bx(b"avcC", &avcc));
    bx(b"avc1", &e)
}

fn mp4a(bitrate: u32) -> Vec<u8> {
    let asc = super::aenc::ASC;
    let mut dcd = vec![0x40, 0x15, 0, 0x18, 0];
    dcd.extend_from_slice(&u32b(bitrate));
    dcd.extend_from_slice(&u32b(bitrate));
    dcd.extend_from_slice(&[0x05, asc.len() as u8]);
    dcd.extend_from_slice(&asc);
    let mut es = vec![0, 0, 0];
    es.extend_from_slice(&[0x04, dcd.len() as u8]);
    es.extend_from_slice(&dcd);
    es.extend_from_slice(&[0x06, 1, 2]);
    let mut desc = vec![0x03, es.len() as u8];
    desc.extend_from_slice(&es);
    let esds = full(b"esds", 0, 0, &desc);
    let mut e = vec![0u8; 6];
    e.extend_from_slice(&u16b(1));
    e.extend_from_slice(&[0; 8]);
    e.extend_from_slice(&u16b(2));
    e.extend_from_slice(&u16b(16));
    e.extend_from_slice(&[0; 4]);
    e.extend_from_slice(&u32b(super::aenc::RATE << 16));
    e.extend(esds);
    bx(b"mp4a", &e)
}

pub fn write(path: &Path, v: &Video, audio: &[Audio]) -> std::io::Result<()> {
    let movie_ts = 1000u32;
    let mut tracks = Vec::new();
    let keys: Vec<u32> = v.samples.iter().enumerate().filter(|(_, s)| s.2).map(|(i, _)| i as u32 + 1).collect();
    tracks.push(Track {
        id: 1,
        timescale: 90_000,
        sizes: v.samples.iter().map(|s| s.0.len() as u32).collect(),
        durs: v.samples.iter().map(|s| s.1).collect(),
        keys: Some(keys),
        stsd: avc1(v),
        handler: b"vide",
        name: "FlashRec".into(),
        video: Some((v.width, v.height)),
        enabled: true,
        ctts: v.ctts.clone(),
        delay: v.delay,
    });
    for (i, a) in audio.iter().enumerate() {
        tracks.push(Track {
            id: i as u32 + 2,
            timescale: super::aenc::RATE,
            sizes: a.frames.iter().map(|f| f.len() as u32).collect(),
            durs: vec![1024; a.frames.len()],
            keys: None,
            stsd: mp4a(a.kbps * 1000),
            handler: b"soun",
            name: a.title.clone(),
            video: None,
            enabled: i == 0,
            ctts: Vec::new(),
            delay: 0,
        });
    }
    let brands: &[u8] = if v.av1 { b"isomiso2av01mp41" } else { b"isomiso2avc1mp41" };
    let ftyp = bx(b"ftyp", &cat(&[b"isom".to_vec(), u32b(512).to_vec(), brands.to_vec()]));

    // 1er passage : taille de l'index (les décalages occupent toujours 8 octets)
    let fake: Vec<Vec<u64>> = tracks.iter().map(|t| vec![0; t.sizes.len()]).collect();
    let moov_len = moov(&tracks, &fake, movie_ts).len();
    let mut pos = (ftyp.len() + moov_len + 16) as u64; // mdat en version 64 bits
    let mut offsets = Vec::new();
    for t in &tracks {
        let mut o = Vec::with_capacity(t.sizes.len());
        for s in &t.sizes {
            o.push(pos);
            pos += *s as u64;
        }
        offsets.push(o);
    }
    let moov = moov(&tracks, &offsets, movie_ts);
    debug_assert_eq!(moov.len(), moov_len);
    let mdat_len: u64 = tracks.iter().flat_map(|t| t.sizes.iter()).map(|&s| s as u64).sum::<u64>() + 16;

    let tmp = path.with_extension("mp4.part");
    let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
    f.write_all(&ftyp)?;
    f.write_all(&moov)?;
    f.write_all(&1u32.to_be_bytes())?;
    f.write_all(b"mdat")?;
    f.write_all(&mdat_len.to_be_bytes())?;
    for s in &v.samples {
        f.write_all(&s.0)?;
    }
    for a in audio {
        for fr in &a.frames {
            f.write_all(fr)?;
        }
    }
    f.flush()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

fn moov(tracks: &[Track], offsets: &[Vec<u64>], movie_ts: u32) -> Vec<u8> {
    let dur = tracks.iter().map(|t| t.duration() * movie_ts as u64 / t.timescale as u64).max().unwrap_or(0);
    let mut mv = Vec::new();
    mv.extend_from_slice(&[0; 8]);
    mv.extend_from_slice(&u32b(movie_ts));
    mv.extend_from_slice(&u32b(dur as u32));
    mv.extend_from_slice(&u32b(0x10000));
    mv.extend_from_slice(&u16b(0x0100));
    mv.extend_from_slice(&[0; 10]);
    mv.extend_from_slice(&matrix());
    mv.extend_from_slice(&[0; 24]);
    mv.extend_from_slice(&u32b(tracks.len() as u32 + 1));
    let mut parts = vec![full(b"mvhd", 0, 0, &mv)];
    for (t, o) in tracks.iter().zip(offsets) {
        parts.push(t.trak(o, movie_ts));
    }
    bx(b"moov", &cat(&parts))
}
