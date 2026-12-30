//! Streaming reader for fragmented MP4 / AAC (what YouTube serves). It starts at the first
//! fragment and reads one fragment at a time, so playback does not wait for the whole file.
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use symphonia::core::audio::Channels;
use symphonia::core::codecs::{CodecParameters, CODEC_TYPE_AAC};
use symphonia::core::formats::Packet;
use symphonia::core::io::MediaSource;

const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

struct Sample {
    off: u64,
    size: u32,
    ts: u64,
    dur: u32,
}

#[derive(Default)]
struct Init {
    track_id: u32,
    timescale: u32,
    duration: u64,
    asc: Vec<u8>,
    def_dur: u32,
    def_size: u32,
}

pub struct Frag {
    src: Box<dyn MediaSource>,
    init: Init,
    first_moof: u64,
    next_box: u64,
    next_ts: u64,
    queue: VecDeque<Sample>,
    /// (start time, file offset) of each fragment, from the `sidx` box.
    index: Vec<(u64, u64)>,
    total_secs: f64,
    /// The last read failed before the end of the file (the connection dropped).
    broken: bool,
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

/// Child boxes of a box body as (type, body).
fn children(b: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p + 8 <= b.len() {
        let n = be32(b, p).unwrap_or(0) as usize;
        if n < 8 || n > b.len() - p {
            break;
        }
        out.push(([b[p + 4], b[p + 5], b[p + 6], b[p + 7]], &b[p + 8..p + n]));
        p += n;
    }
    out
}
fn child<'a>(b: &'a [u8], t: &[u8; 4]) -> Option<&'a [u8]> {
    children(b).into_iter().find(|(k, _)| k == t).map(|(_, v)| v)
}

/// Reads one MPEG-4 descriptor: (tag, body).
fn descriptor(b: &[u8]) -> Option<(u8, &[u8])> {
    let tag = *b.first()?;
    let mut len = 0usize;
    let mut p = 1usize;
    for _ in 0..4 {
        let c = *b.get(p)?;
        p += 1;
        len = (len << 7) | (c & 0x7f) as usize;
        if c & 0x80 == 0 {
            break;
        }
    }
    Some((tag, b.get(p..(p + len).min(b.len()))?))
}

fn audio_config(esds: &[u8]) -> Option<Vec<u8>> {
    let (tag, es) = descriptor(esds.get(4..)?)?;
    if tag != 3 {
        return None;
    }
    let flags = *es.get(2)?;
    let mut p = 3usize;
    if flags & 0x80 != 0 {
        p += 2;
    }
    if flags & 0x40 != 0 {
        p += 1 + *es.get(p)? as usize;
    }
    if flags & 0x20 != 0 {
        p += 2;
    }
    let (tag, cfg) = descriptor(es.get(p..)?)?;
    if tag != 4 {
        return None;
    }
    let (tag, asc) = descriptor(cfg.get(13..)?)?;
    if tag != 5 || asc.len() < 2 {
        return None;
    }
    Some(asc.to_vec())
}

fn parse_moov(moov: &[u8]) -> Option<Init> {
    // without `mvex` this is an ordinary MP4: leave it to symphonia
    let mvex = child(moov, b"mvex")?;
    let mut init = Init::default();
    for (kind, trak) in children(moov) {
        if &kind != b"trak" {
            continue;
        }
        let Some(mdia) = child(trak, b"mdia") else { continue };
        if child(mdia, b"hdlr").and_then(|h| h.get(8..12)) != Some(&b"soun"[..]) {
            continue;
        }
        let tkhd = child(trak, b"tkhd")?;
        init.track_id = be32(tkhd, if tkhd.first() == Some(&1) { 20 } else { 12 })?;
        let mdhd = child(mdia, b"mdhd")?;
        if mdhd.first() == Some(&1) {
            init.timescale = be32(mdhd, 20)?;
            init.duration = be64(mdhd, 24)?;
        } else {
            init.timescale = be32(mdhd, 12)?;
            init.duration = be32(mdhd, 16)? as u64;
        }
        let stsd = child(child(child(mdia, b"minf")?, b"stbl")?, b"stsd")?;
        let (kind, entry) = children(stsd.get(8..)?).into_iter().next()?;
        if &kind != b"mp4a" {
            return None;
        }
        init.asc = audio_config(child(entry.get(28..)?, b"esds")?)?;
    }
    for (kind, trex) in children(mvex) {
        if &kind == b"trex" && be32(trex, 4) == Some(init.track_id) {
            init.def_dur = be32(trex, 12)?;
            init.def_size = be32(trex, 16)?;
        }
    }
    (init.timescale > 0 && !init.asc.is_empty()).then_some(init)
}

/// Returns ((start time, offset) per fragment, total seconds).
fn parse_sidx(b: &[u8], end_of_box: u64) -> Option<(Vec<(u64, u64)>, f64)> {
    let timescale = be32(b, 8)?;
    let (mut ts, first, mut p) = if b.first() == Some(&0) {
        (be32(b, 12)? as u64, be32(b, 16)? as u64, 20usize)
    } else {
        (be64(b, 12)?, be64(b, 20)?, 28usize)
    };
    let count = be32(b, p)? & 0xffff;
    p += 4;
    let mut off = end_of_box + first;
    let mut out = Vec::new();
    for _ in 0..count {
        out.push((ts, off));
        off += (be32(b, p)? & 0x7fff_ffff) as u64;
        ts += be32(b, p + 4)? as u64;
        p += 12;
    }
    (timescale > 0).then(|| (out, ts as f64 / timescale as f64))
}

/// (type, header length, total size) of the box at `pos`.
fn header(src: &mut dyn MediaSource, pos: u64) -> Option<([u8; 4], u64, u64)> {
    src.seek(SeekFrom::Start(pos)).ok()?;
    let mut h = [0u8; 8];
    src.read_exact(&mut h).ok()?;
    let mut size = be32(&h, 0)? as u64;
    let mut hl = 8;
    if size == 1 {
        let mut l = [0u8; 8];
        src.read_exact(&mut l).ok()?;
        size = u64::from_be_bytes(l);
        hl = 16;
    }
    (size >= hl).then(|| ([h[4], h[5], h[6], h[7]], hl, size))
}

fn body(src: &mut dyn MediaSource, len: u64) -> Option<Vec<u8>> {
    if len > 4 << 20 {
        return None;
    }
    let mut v = vec![0u8; len as usize];
    src.read_exact(&mut v).ok()?;
    Some(v)
}

impl Frag {
    /// Gives the source back (rewound) if it is not fragmented AAC.
    pub fn open(mut src: Box<dyn MediaSource>) -> Result<Frag, Box<dyn MediaSource>> {
        let mut pos = 0u64;
        let mut init: Option<Init> = None;
        let mut index = Vec::new();
        let mut total_secs = 0.0;
        loop {
            let Some((kind, hl, size)) = header(&mut *src, pos) else { break };
            match &kind {
                b"moov" => {
                    init = body(&mut *src, size - hl).and_then(|b| parse_moov(&b));
                    if init.is_none() {
                        break;
                    }
                }
                b"sidx" => {
                    if let Some((i, t)) = body(&mut *src, size - hl).and_then(|b| parse_sidx(&b, pos + size)) {
                        index = i;
                        total_secs = t;
                    }
                }
                b"moof" => {
                    let Some(init) = init else { break };
                    if total_secs <= 0.0 {
                        total_secs = init.duration as f64 / init.timescale as f64;
                    }
                    return Ok(Frag { src, init, first_moof: pos, next_box: pos, next_ts: 0, queue: VecDeque::new(), index, total_secs, broken: false });
                }
                b"mdat" => break,
                _ => {}
            }
            pos += size;
        }
        let _ = src.seek(SeekFrom::Start(0));
        Err(src)
    }

    pub fn track_id(&self) -> u32 {
        self.init.track_id
    }
    pub fn duration(&self) -> f64 {
        self.total_secs
    }
    /// True when the last `next_packet` or `seek` stopped at data that could not be read, rather
    /// than at the end of the file.
    pub fn broken(&self) -> bool {
        self.broken
    }

    pub fn params(&self) -> CodecParameters {
        let a = &self.init.asc;
        let idx = (((a[0] & 7) << 1) | (a[1] >> 7)) as usize;
        let ch = (a[1] >> 3) & 15;
        let mut p = CodecParameters::new();
        p.for_codec(CODEC_TYPE_AAC)
            .with_sample_rate(RATES.get(idx).copied().unwrap_or(44100))
            .with_channels(if ch == 1 { Channels::FRONT_LEFT } else { Channels::FRONT_LEFT | Channels::FRONT_RIGHT })
            .with_extra_data(a.clone().into_boxed_slice());
        p
    }

    /// Queues the samples of the next fragment. Returns false at end of stream.
    fn load_fragment(&mut self) -> bool {
        while self.queue.is_empty() {
            let pos = self.next_box;
            let Some((kind, hl, size)) = header(&mut *self.src, pos) else {
                // no box here: the end of the file, unless the file is known to go on
                self.broken = self.src.byte_len().map_or(false, |t| pos + 8 <= t);
                return false;
            };
            if &kind != b"moof" {
                self.next_box = pos + size;
                continue;
            }
            let Some(moof) = body(&mut *self.src, size - hl) else {
                self.broken = true; // `next_box` stays, so a later read tries this fragment again
                return false;
            };
            self.next_box = pos + size;
            if self.parse_moof(&moof, pos, pos + size).is_none() {
                // a fragment that makes no sense is left out; the song goes on with the next one
                self.queue.clear();
            }
        }
        true
    }

    fn parse_moof(&mut self, moof: &[u8], start: u64, end: u64) -> Option<()> {
        for (kind, traf) in children(moof) {
            if &kind != b"traf" {
                continue;
            }
            let tfhd = child(traf, b"tfhd")?;
            let flags = be32(tfhd, 0)? & 0x00ff_ffff;
            if be32(tfhd, 4)? != self.init.track_id {
                continue;
            }
            let mut p = 8usize;
            let mut base = start;
            let (mut dur, mut size) = (self.init.def_dur, self.init.def_size);
            if flags & 0x01 != 0 {
                base = be64(tfhd, p)?;
                p += 8;
            }
            if flags & 0x02 != 0 {
                p += 4;
            }
            if flags & 0x08 != 0 {
                dur = be32(tfhd, p)?;
                p += 4;
            }
            if flags & 0x10 != 0 {
                size = be32(tfhd, p)?;
            }
            if let Some(t) = child(traf, b"tfdt") {
                self.next_ts = if t.first() == Some(&1) { be64(t, 4)? } else { be32(t, 4)? as u64 };
            }
            let mut off = end + 8;
            for (kind, run) in children(traf) {
                if &kind != b"trun" {
                    continue;
                }
                let f = be32(run, 0)? & 0x00ff_ffff;
                let count = be32(run, 4)?;
                let mut p = 8usize;
                if f & 0x01 != 0 {
                    off = (base as i64 + be32(run, p)? as i32 as i64) as u64;
                    p += 4;
                }
                if f & 0x04 != 0 {
                    p += 4;
                }
                for _ in 0..count.min(100_000) {
                    let (mut d, mut s) = (dur, size);
                    if f & 0x100 != 0 {
                        d = be32(run, p)?;
                        p += 4;
                    }
                    if f & 0x200 != 0 {
                        s = be32(run, p)?;
                        p += 4;
                    }
                    if f & 0x400 != 0 {
                        p += 4;
                    }
                    if f & 0x800 != 0 {
                        p += 4;
                    }
                    if s == 0 || s > 1 << 20 {
                        return None;
                    }
                    self.queue.push_back(Sample { off, size: s, ts: self.next_ts, dur: d });
                    off += s as u64;
                    self.next_ts += d as u64;
                }
            }
        }
        Some(())
    }

    pub fn next_packet(&mut self) -> Option<Packet> {
        self.broken = false;
        if !self.load_fragment() {
            return None;
        }
        let s = self.queue.pop_front()?;
        let mut buf = vec![0u8; s.size as usize];
        if self.src.seek(SeekFrom::Start(s.off)).is_err() || self.src.read_exact(&mut buf).is_err() {
            self.broken = true;
            return None;
        }
        Some(Packet::new_from_boxed_slice(self.init.track_id, s.ts, s.dur as u64, buf.into_boxed_slice()))
    }

    pub fn seek(&mut self, secs: f64) -> bool {
        let target = (secs.max(0.0) * self.init.timescale as f64) as u64;
        let (ts, off) = self.index.iter().rev().find(|e| e.0 <= target).copied().unwrap_or((0, self.first_moof));
        self.queue.clear();
        self.broken = false;
        self.next_box = off;
        self.next_ts = ts;
        while self.load_fragment() {
            while self.queue.front().map_or(false, |s| s.ts + s.dur as u64 <= target) {
                self.queue.pop_front();
            }
            if !self.queue.is_empty() {
                return true;
            }
        }
        false
    }
}
