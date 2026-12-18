//! Read a DVD program stream: its packs, VOBUs, pictures and sound
//! (vtskit/ps.py, ported line by line).
//!
//! The input is what oncemore's encoder makes (ffmpeg `-f dvd`): 2048-byte
//! packs, each VOBU starting with a navigation pack whose PCI and DSI are
//! still empty. This module only reads; `nav` fills the navigation packs
//! from what is read here.
//!
//! The MPEG-2 headers are those of ISO/IEC 13818-1 (pack, system and PES
//! headers) and 13818-2 (sequence, GOP and picture headers); the DVD's own
//! use of private streams is described at https://dvdnav.mplayerhq.hu/dvdinfo/.

use std::collections::BTreeSet;

use crate::errors::{uncaught, vts, Result};
use crate::py;

pub const SECTOR: usize = 2048;

const PICTURE: u8 = 0x00;
const SEQ: u8 = 0xB3;
const EXT: u8 = 0xB5;
const GOP: u8 = 0xB8;
const SEQ_END: u8 = 0xB7;

pub fn is_spu(sub: u8) -> bool {
    (0x20..0x40).contains(&sub)
}
pub fn is_ac3(sub: u8) -> bool {
    (0x80..0x88).contains(&sub)
}
pub fn is_dts(sub: u8) -> bool {
    (0x88..0x90).contains(&sub)
}
pub fn is_lpcm(sub: u8) -> bool {
    (0xA0..0xA8).contains(&sub)
}

/// frame_rate_code: 90 kHz ticks per frame
fn frame_of(code: u8) -> Option<f64> {
    match code {
        1 => Some(3753.75),
        2 => Some(3750.0),
        3 => Some(3600.0),
        4 => Some(3003.0),
        5 => Some(3000.0),
        6 => Some(1800.0),
        7 => Some(1501.5),
        8 => Some(1500.0),
        _ => None,
    }
}

fn pts_at(b: &[u8], o: usize) -> Result<i64> {
    if o + 4 >= b.len() {
        return uncaught("IndexError", "index out of range");
    }
    Ok((((b[o] >> 1) & 7) as i64) << 30
        | (b[o + 1] as i64) << 22
        | ((b[o + 2] >> 1) as i64) << 15
        | (b[o + 3] as i64) << 7
        | (b[o + 4] >> 1) as i64)
}

fn at(b: &[u8], i: usize) -> Result<u8> {
    match b.get(i) {
        Some(&v) => Ok(v),
        None => uncaught("IndexError", "index out of range"),
    }
}

/// One PES packet in a pack; its payload as byte offsets (in the pack while
/// parsing, in the stream in a `Pack`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pes {
    pub sid: u8,
    pub sub: Option<u8>,
    pub pts: Option<i64>,
    pub start: usize,
    pub end: usize,
    /// (audio) frames that begin in this packet
    pub frames: Option<u8>,
    /// (LPCM) the byte of its format, see lpcm_format
    pub lpcm: Option<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pack {
    pub sector: usize,
    pub scr: i64,
    pub nav: bool,
    pub pes: Vec<Pes>,
}

/// One pack's SCR, whether it is a navigation pack, and its packets
/// (offsets in the pack). `i`: its sector, for the errors.
fn parse_pack(p: &[u8], i: usize, pes: &mut Vec<Pes>) -> Result<(i64, bool)> {
    if p[..4] != [0, 0, 1, 0xBA] || (p[4] >> 6) != 1 {
        return vts(format!("sector {i} is not an MPEG-2 pack"));
    }
    let scr = (((p[4] >> 3) & 7) as i64) << 30
        | ((p[4] & 3) as i64) << 28
        | (p[5] as i64) << 20
        | ((p[6] >> 3) as i64) << 15
        | ((p[6] & 3) as i64) << 13
        | (p[7] as i64) << 5
        | (p[8] >> 3) as i64;
    let mut o = 14 + (p[13] & 7) as usize;
    let mut nav = false;
    pes.clear();
    while o + 6 <= SECTOR && p[o..o + 3] == [0, 0, 1] {
        let sid = p[o + 3];
        let end = o + 6 + ((p[o + 4] as usize) << 8 | p[o + 5] as usize);
        if end > SECTOR {
            return vts(format!("sector {i}: a packet runs past the pack"));
        }
        if sid == 0xBF {
            nav = true;
        } else if sid == 0xE0 || sid == 0xBD || (0xC0..=0xDF).contains(&sid) {
            let pts = if at(p, o + 7)? & 0x80 != 0 { Some(pts_at(p, o + 9)?) } else { None };
            let start = o + 9 + at(p, o + 8)? as usize;
            if sid == 0xBD {
                let sub = at(p, start)?;
                let frames = if (0x80..0x90).contains(&sub) || is_lpcm(sub) { Some(at(p, start + 1)?) } else { None };
                let lpcm = if is_lpcm(sub) && start + 5 < end { Some(p[start + 5]) } else { None };
                pes.push(Pes { sid, sub: Some(sub), pts, start: start + 1, end, frames, lpcm });
            } else {
                pes.push(Pes { sid, sub: None, pts, start, end, frames: None, lpcm: None });
            }
        }
        o = end;
    }
    Ok((scr, nav))
}

/// The packs of a stream, as a list (ps.read_packs).
pub fn read_packs(data: &[u8]) -> Result<Vec<Pack>> {
    let mut out = Vec::new();
    scan_with(data, Some(&mut out))?;
    Ok(out)
}

/// Whether a pack holds nothing but padding packets.
fn only_padding(p: &[u8]) -> bool {
    let mut o = 14 + (p[13] & 7) as usize;
    while o + 6 <= SECTOR && p[o..o + 3] == [0, 0, 1] {
        if p[o + 3] != 0xBE {
            return false;
        }
        o += 6 + ((p[o + 4] as usize) << 8 | p[o + 5] as usize);
    }
    true
}

/// Whether the stream has packs of padding alone.
pub fn has_padding(data: &[u8]) -> bool {
    data[..data.len() / SECTOR * SECTOR].chunks_exact(SECTOR).any(only_padding)
}

/// The stream without its packs of padding alone (spumux leaves some; a
/// VOB has none). Every other pack keeps its order.
pub fn drop_padding(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for p in data[..data.len() / SECTOR * SECTOR].chunks_exact(SECTOR) {
        if !only_padding(p) {
            out.extend_from_slice(p);
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub kind: char,
    pub start: usize,
    /// sector of the picture's last byte
    pub end: Option<usize>,
    pub pts: Option<i64>,
    pub fields: u8,
    /// temporal_reference: its place in its group's display order
    pub order: u16,
    /// the first picture of a group: its header's closed_gop (13818-2)
    pub closed: Option<bool>,
}

/// The next start code at or after `from` that is read here: those that
/// end a picture's data (picture, sequence, GOP, sequence end) and the
/// extension; a slice's are skipped.
fn next_code(buf: &[u8], from: usize) -> Option<usize> {
    let read = |c: u8| c == PICTURE || c == SEQ || c == EXT || c == SEQ_END || c == GOP;
    // i is where a start code's 01 would be; eight places at a time: the
    // bytes that are 1 at i.., 0 at i - 1.. and 0 at i - 2.. (each test
    // exact: the high bit of a byte is set when it is zero)
    const LOW: u64 = 0x7F7F_7F7F_7F7F_7F7F;
    let zeros = |x: u64| !(((x & LOW) + LOW) | x | LOW);
    let word = |at: usize| u64::from_le_bytes(buf[at..at + 8].try_into().unwrap());
    let n = buf.len();
    let mut i = from + 2;
    while i + 8 < n {
        let mut m = zeros(word(i) ^ 0x0101_0101_0101_0101) & zeros(word(i - 1)) & zeros(word(i - 2));
        while m != 0 {
            let j = i + (m.trailing_zeros() / 8) as usize;
            if read(buf[j + 1]) {
                return Some(j - 2);
            }
            m &= m - 1;
        }
        i += 8;
    }
    while i + 1 < n {
        if buf[i] == 1 && buf[i - 1] == 0 && buf[i - 2] == 0 && read(buf[i + 1]) {
            return Some(i - 2);
        }
        i += 1;
    }
    None
}

fn find_start_code(buf: &[u8], from: usize) -> Option<usize> {
    if buf.len() < 3 {
        return None;
    }
    (from..buf.len() - 2).find(|&k| buf[k] == 0 && buf[k + 1] == 0 && buf[k + 2] == 1)
}

/// Find the pictures in the video packets as they come, start codes split
/// between packets included.
#[derive(Default)]
struct Video {
    pictures: Vec<Picture>,
    groups: Vec<Vec<usize>>,
    frame: Option<f64>,
    sequence: Option<(u32, u32, u8, u8)>,
    tail: Vec<u8>,
    tail_sectors: Vec<usize>,
    before: Option<usize>,
    pending_pts: Option<i64>,
    last_sector: Option<usize>,
    gop_closed: Option<bool>,
    joined: Vec<u8>,
}

impl Video {
    fn feed(&mut self, chunk: &[u8], sector: usize, pts: Option<i64>) -> Result<()> {
        let n_tail = self.tail.len();
        let mut joined = std::mem::take(&mut self.joined);
        let buf: &[u8] = if n_tail > 0 {
            joined.clear();
            joined.extend_from_slice(&self.tail);
            joined.extend_from_slice(chunk);
            &joined
        } else {
            chunk
        };
        let n = buf.len();
        // every start code is read but those in the last 8 bytes (read when
        // the rest has come); only the ones that matter here are visited
        let (resume, limit) = match find_start_code(buf, n.saturating_sub(8)) {
            None => (n.saturating_sub(2), n),
            Some(r) => (r, r),
        };
        let mut used = false;
        if let Some(k) = next_code(buf, 0) {
            if k < limit {
                used = self.read(buf, k, limit, n_tail, sector, pts)?;
            }
        }
        if resume >= 1 {
            let j = resume - 1;
            self.before = Some(if j < n_tail { self.tail_sectors[j] } else { sector });
        }
        if resume >= n_tail {
            self.pending_pts = if !used { pts } else { None };
            self.tail_sectors.clear();
            self.tail_sectors.resize(n - resume, sector);
        } else {
            self.tail_sectors.drain(..resume);
            self.tail_sectors.resize(self.tail_sectors.len() + chunk.len(), sector);
        }
        let tail = buf[resume..].to_vec();
        self.tail = tail;
        self.joined = joined;
        self.last_sector = Some(sector);
        Ok(())
    }

    fn sector_of(&self, pos: isize, n_tail: usize, sector: usize) -> Option<usize> {
        if pos < 0 {
            self.before
        } else if (pos as usize) < n_tail {
            Some(self.tail_sectors[pos as usize])
        } else {
            Some(sector)
        }
    }

    /// Read the start codes of `buf` from `k` on, those that begin before
    /// `limit`: whether the packet's PTS went to a picture.
    fn read(&mut self, buf: &[u8], mut k: usize, limit: usize, n_tail: usize, sector: usize, pts: Option<i64>)
        -> Result<bool> {
        let mut used = false;
        loop {
            if k >= limit {
                break;
            }
            let code = buf[k + 3];
            if code != EXT {
                let end = self.sector_of(k as isize - 1, n_tail, sector);
                if let Some(last) = self.pictures.last_mut() {
                    if last.end.is_none() {
                        last.end = end;
                    }
                }
            }
            if code == SEQ && self.frame.is_none() {
                self.frame = frame_of(buf[k + 7] & 0x0F);
                self.sequence = Some((
                    (buf[k + 4] as u32) << 4 | (buf[k + 5] >> 4) as u32,
                    ((buf[k + 5] & 0x0F) as u32) << 8 | buf[k + 6] as u32,
                    buf[k + 7] >> 4,
                    buf[k + 7] & 0x0F,
                ));
            } else if code == GOP {
                self.groups.push(Vec::new());
                self.gop_closed = Some(buf[k + 7] & 0x40 != 0); // (after the 25-bit time code)
            } else if code == PICTURE {
                let kind = match (buf[k + 5] >> 3) & 7 {
                    0 => '?',
                    1 => 'I',
                    2 => 'P',
                    3 => 'B',
                    _ => return uncaught("IndexError", "string index out of range"),
                };
                // a packet's PTS belongs to the first picture that starts in it
                let own = if k < n_tail {
                    self.pending_pts.take()
                } else if pts.is_some() && !used {
                    used = true;
                    pts
                } else {
                    None
                };
                let picture = Picture {
                    kind,
                    start: self.sector_of(k as isize, n_tail, sector).unwrap_or(sector),
                    end: None,
                    pts: own,
                    fields: 2,
                    order: (buf[k + 4] as u16) << 2 | (buf[k + 5] >> 6) as u16,
                    closed: self.gop_closed.take(),
                };
                if self.groups.is_empty() || kind == 'I' && !self.groups.last().unwrap().is_empty() {
                    self.groups.push(Vec::new()); // (a group without its header)
                }
                self.groups.last_mut().unwrap().push(self.pictures.len());
                self.pictures.push(picture);
            } else if code == EXT && !self.pictures.is_empty() && (buf[k + 4] >> 4) == 8 {
                self.pictures.last_mut().unwrap().fields = if buf[k + 7] & 0x02 != 0 { 3 } else { 2 };
            }
            match next_code(buf, k + 3) {
                Some(next) => k = next,
                None => break,
            }
        }
        Ok(used)
    }

    fn close(&mut self) -> Result<()> {
        if let Some(last) = self.pictures.last_mut() {
            if last.end.is_none() {
                last.end = self.last_sector;
            }
        }
        if !self.pictures.is_empty() && self.frame.is_none() {
            return vts("the video has no sequence header");
        }
        self.time_pictures();
        Ok(())
    }

    /// A picture whose packet carries no PTS (ffmpeg's muxer may give one to
    /// the first picture of a packet only) is shown at its place in its
    /// group's display order: temporal_reference counts the pictures of the
    /// group from the first shown, each lasting its fields.
    fn time_pictures(&mut self) {
        let Some(frame) = self.frame else { return };
        for group in &self.groups {
            let mut shown = group.clone();
            shown.sort_by_key(|&p| self.pictures[p].order); // (stable, as sorted())
            let Some(known) = shown.iter().position(|&p| self.pictures[p].pts.is_some()) else { continue };
            if shown.iter().all(|&p| self.pictures[p].pts.is_some()) {
                continue;
            }
            // (Python: `at` is the int 0, then a float)
            let mut times = Vec::with_capacity(shown.len());
            let mut at = 0.0f64;
            for &p in &shown {
                times.push(at);
                at += self.pictures[p].fields as f64 * frame / 2.0;
            }
            let base = self.pictures[shown[known]].pts.unwrap() as f64 - times[known];
            for (&p, &t) in shown.iter().zip(&times) {
                if self.pictures[p].pts.is_none() {
                    self.pictures[p].pts = Some(py::round(base + t));
                }
            }
        }
    }
}

/// A sound stream's key: (0xBD, sub-stream) or (stream id, None).
pub type AudioKey = (u8, Option<u8>);
/// (sector, pts, frames) of a sound packet
pub type AudioPacket = (usize, Option<i64>, Option<u8>);
/// (first sector, shown from, shown until) of a subpicture unit
pub type SpuUnit = (usize, i64, Option<i64>);

/// When a subpicture unit is on screen: its PTS plus the delays (in units
/// of 1024 ticks) of its start and stop display commands (dvdinfo
/// spu.html).
fn spu_times(sector: usize, pts: i64, spu: &[u8]) -> SpuUnit {
    // int.from_bytes of a slice that may run past the end
    let be = |a: usize, b: usize| -> i64 {
        let b = b.min(spu.len());
        if a >= b {
            return 0;
        }
        spu[a..b].iter().fold(0i64, |v, &x| v << 8 | x as i64)
    };
    let mut o = be(2, 4) as usize;
    let (mut start, mut stop) = (None, None);
    let mut seen = BTreeSet::new();
    while o + 4 <= spu.len() && seen.insert(o) {
        let delay = be(o, o + 2) * 1024;
        let nxt = be(o + 2, o + 4) as usize;
        let mut k = o + 4;
        while k < spu.len() {
            let cmd = spu[k];
            if cmd == 0xFF {
                break;
            }
            if (cmd == 0x00 || cmd == 0x01) && start.is_none() {
                start = Some(pts + delay);
            } else if cmd == 0x02 && stop.is_none() {
                stop = Some(pts + delay);
            }
            if cmd == 0x07 {
                // CHG_COLCON: its size word counts itself
                k += 1 + be(k + 1, k + 3) as usize;
            } else {
                k += match cmd {
                    0x03 | 0x04 => 3,
                    0x05 => 7,
                    0x06 => 5,
                    _ => 1,
                };
            }
        }
        if nxt == o {
            break;
        }
        o = nxt;
    }
    (sector, start.unwrap_or(pts), stop)
}

/// Collect the subpicture units of each stream as their packets come.
#[derive(Default)]
struct Subpictures {
    units: Vec<(u8, Vec<SpuUnit>)>,
    current: Vec<(u8, usize, i64, Vec<u8>)>,
}

impl Subpictures {
    fn feed(&mut self, sub: u8, chunk: &[u8], sector: usize, pts: Option<i64>) -> Result<()> {
        let mut k = self.current.iter().position(|c| c.0 == sub);
        if k.is_none() || pts.is_some() {
            let Some(pts) = pts else {
                return vts(format!("sector {sector}: a subpicture unit without a PTS"));
            };
            let unit = (sub, sector, pts, Vec::new());
            match k {
                Some(k) => self.current[k] = unit,
                None => {
                    self.current.push(unit);
                    k = Some(self.current.len() - 1);
                }
            }
        }
        let k = k.unwrap();
        let unit = &mut self.current[k];
        unit.3.extend_from_slice(chunk);
        let size = if unit.3.len() >= 2 { (unit.3[0] as usize) << 8 | unit.3[1] as usize } else { 0 };
        if size != 0 && unit.3.len() >= size {
            let (sub, sector, pts, spu) = self.current.remove(k);
            let times = spu_times(sector, pts, &spu);
            match self.units.iter_mut().find(|u| u.0 == sub) {
                Some(u) => u.1.push(times),
                None => self.units.push((sub, vec![times])),
            }
        }
        Ok(())
    }
}

/// What a navigation pack and a titleset need to know of a stream.
#[derive(Clone, Debug, Default)]
pub struct Stream {
    pub sectors: usize,
    /// (sector, SCR) of each navigation pack
    pub navs: Vec<(usize, i64)>,
    pub pictures: Vec<Picture>,
    /// 90 kHz ticks per frame
    pub frame: Option<f64>,
    /// (width, height, aspect_ratio_information, frame_rate_code)
    pub sequence: Option<(u32, u32, u8, u8)>,
    /// sound streams in the order they first appear, with their packets
    pub audio: Vec<(AudioKey, Vec<AudioPacket>)>,
    /// stream id -> (bytes so far, first 4 bytes)
    pub mpeg_audio: Vec<(u8, usize, Vec<u8>)>,
    /// sub-stream -> units, in the order the first unit of each completed
    pub subpictures: Vec<(u8, Vec<SpuUnit>)>,
    /// LPCM sub-stream -> the format bytes of its packets
    pub lpcm: Vec<(u8, BTreeSet<u8>)>,
}

impl Stream {
    /// When the last picture has been shown.
    pub fn video_end(&self) -> Option<i64> {
        let frame = self.frame?;
        let mut best: Option<f64> = None;
        for p in &self.pictures {
            if let Some(pts) = p.pts {
                let e = pts as f64 + p.fields as f64 * frame / 2.0;
                best = Some(match best {
                    Some(b) if b >= e => b,
                    _ => e,
                });
            }
        }
        best.map(|e| e.trunc() as i64)
    }

    /// When a sound stream ends (None when unknown).
    pub fn audio_end(&self, k: usize) -> Result<Option<i64>> {
        let (key, packets) = &self.audio[k];
        if key.0 != 0xBD {
            let counted = self.mpeg_audio.iter().find(|m| m.0 == key.0).map(|m| (m.1, &m.2[..]));
            return mpeg_audio_end(packets, counted);
        }
        Ok(audio_end(packets, *key))
    }

    /// When the last of the video and the sound ends; None when none of
    /// them has a time (Python: a ValueError).
    pub fn end(&self) -> Result<Option<i64>> {
        let mut best = self.video_end();
        for k in 0..self.audio.len() {
            if let Some(e) = self.audio_end(k)? {
                best = Some(best.map_or(e, |b| b.max(e)));
            }
        }
        Ok(best)
    }

    /// `end`, where a stream without one is refused as Python refuses it.
    pub fn end_required(&self) -> Result<i64> {
        match self.end()? {
            Some(e) => Ok(e),
            None => uncaught("ValueError", "max() iterable argument is empty"),
        }
    }

    pub fn audio_index(&self, key: AudioKey) -> Option<usize> {
        self.audio.iter().position(|a| a.0 == key)
    }
}

/// Read a stream in one pass.
pub fn scan(data: &[u8]) -> Result<Stream> {
    scan_with(data, None)
}

/// Read a stream in one pass; each pack read is also appended to `packs`
/// when it is given (what `read_packs` returns, in the same pass).
pub fn scan_with(data: &[u8], mut packs: Option<&mut Vec<Pack>>) -> Result<Stream> {
    if data.len() % SECTOR != 0 {
        return vts(format!("the stream is not whole 2048-byte packs ({} bytes)", data.len()));
    }
    let mut out = Stream::default();
    let mut video = Video::default();
    let mut spu = Subpictures::default();
    let mut pes = Vec::new();
    let mut last_audio: Option<usize> = None;
    for (i, p) in data.chunks_exact(SECTOR).enumerate() {
        let base = i * SECTOR;
        let (scr, nav) = parse_pack(p, i, &mut pes)?;
        if let Some(list) = packs.as_deref_mut() {
            list.push(Pack {
                sector: i,
                scr,
                nav,
                pes: pes.iter().map(|e| Pes { start: base + e.start, end: base + e.end, ..e.clone() }).collect(),
            });
        }
        if nav {
            out.navs.push((i, scr));
        }
        for e in &pes {
            if e.sid == 0xE0 {
                video.feed(&p[e.start..e.end], i, e.pts)?;
            } else if e.sid == 0xBD && is_spu(e.sub.unwrap()) {
                spu.feed(e.sub.unwrap(), &p[e.start..e.end], i, e.pts)?;
            } else {
                // (sound: 0xBD, 0xC0-0xDF)
                let key = if e.sid == 0xBD { (0xBD, e.sub) } else { (e.sid, None) };
                let k = match last_audio {
                    Some(k) if out.audio[k].0 == key => k,
                    _ => match out.audio_index(key) {
                        Some(k) => k,
                        None => {
                            out.audio.push((key, Vec::new()));
                            out.audio.len() - 1
                        }
                    },
                };
                last_audio = Some(k);
                out.audio[k].1.push((i, e.pts, e.frames));
                if let Some(fmt) = e.lpcm {
                    let sub = e.sub.unwrap();
                    match out.lpcm.iter_mut().find(|l| l.0 == sub) {
                        Some(l) => {
                            l.1.insert(fmt);
                        }
                        None => out.lpcm.push((sub, BTreeSet::from([fmt]))),
                    }
                }
                if e.sid != 0xBD {
                    let m = match out.mpeg_audio.iter().position(|m| m.0 == e.sid) {
                        Some(m) => m,
                        None => {
                            let a = base + e.start;
                            let first = data[a.min(data.len())..(a + 4).min(data.len())].to_vec();
                            out.mpeg_audio.push((e.sid, 0, first));
                            out.mpeg_audio.len() - 1
                        }
                    };
                    out.mpeg_audio[m].1 += e.end - e.start;
                }
            }
        }
        out.sectors += 1;
    }
    video.close()?;
    out.pictures = video.pictures;
    out.frame = video.frame;
    out.sequence = video.sequence;
    out.subpictures = spu.units;
    Ok(out)
}

/// (bits a sample, samples a second, channels) of an LPCM packet's format
/// byte, the fifth after its sub-stream number (dvdinfo lpcm.html).
pub fn lpcm_format(byte: u8) -> Result<(u32, u32, u32)> {
    let bits = [Some(16), Some(20), Some(24), None][(byte >> 6) as usize];
    let rate = [Some(48000), Some(96000), None, None][((byte >> 4) & 3) as usize];
    match (bits, rate) {
        (Some(b), Some(r)) => Ok((b, r, (byte & 7) as u32 + 1)),
        _ => vts(format!("an LPCM packet of a reserved format ({byte:#04x})")),
    }
}

/// 90 kHz ticks per audio frame of a sub-stream (the frames counted in its
/// packet headers); None for MPEG sound, whose packets do not count them.
pub fn audio_frame_ticks(key: AudioKey) -> Option<i64> {
    match key {
        (0xBD, Some(sub)) if is_ac3(sub) => Some(2880), // 1536 samples at 48 kHz
        (0xBD, Some(sub)) if is_dts(sub) => Some(960),  // 512 samples at 48 kHz
        (0xBD, Some(sub)) if is_lpcm(sub) => Some(150), // 1/600 s
        _ => None,
    }
}

/// When a sound stream ends: its last stamped packet's PTS plus the frames
/// that begin there and after (None for MPEG sound).
pub fn audio_end(packets: &[AudioPacket], key: AudioKey) -> Option<i64> {
    let tick = audio_frame_ticks(key)?;
    let (mut last, mut frames) = (None, 0i64);
    for &(_, pts, n) in packets {
        if pts.is_some() {
            last = pts;
            frames = 0;
        }
        frames += n.unwrap_or(0) as i64;
    }
    last.map(|l| l + frames * tick)
}

/// When an MPEG audio stream ends: its first stamped packet's PTS plus the
/// frames its bytes hold (`counted`: bytes, the first frame header), at the
/// constant bit rate of that header. None when nothing is known.
pub fn mpeg_audio_end(packets: &[AudioPacket], counted: Option<(usize, &[u8])>) -> Result<Option<i64>> {
    let Some((count, h)) = counted else { return Ok(None) };
    if count == 0 {
        return Ok(None);
    }
    let Some(first) = packets.iter().find_map(|p| p.1) else { return Ok(None) };
    if h.len() < 4 || h[0] != 0xFF || (h[1] & 0xF8) != 0xF8 {
        return vts("MPEG audio that is not MPEG-1 (the only kind a DVD carries)");
    }
    const LAYER1: [i64; 15] = [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448];
    const LAYER2: [i64; 15] = [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384];
    let layer = (h[1] >> 1) & 3;
    let index = (h[2] >> 4) as usize;
    let bitrate = match layer {
        3 | 2 => {
            let table = if layer == 3 { &LAYER1 } else { &LAYER2 };
            match table.get(index) {
                Some(b) => b * 1000,
                None => return uncaught("IndexError", "tuple index out of range"),
            }
        }
        _ => 0,
    };
    let rate_index = (h[2] >> 2) & 3;
    if !(layer == 2 || layer == 3) || bitrate == 0 || rate_index > 2 {
        return vts("an MPEG audio frame header vtskit cannot read");
    }
    let rate = [44100i64, 48000, 32000][rate_index as usize];
    let samples: i64 = if layer == 3 { 384 } else { 1152 };
    let size = samples / 8 * bitrate / rate;
    Ok(Some(first + py::round(count as f64 / size as f64) * samples * 90000 / rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_codes_skip_slices() {
        let buf = [0, 0, 1, 1, 9, 0, 0, 1, 0xB3, 0, 0, 1, 0xB5, 0, 0, 1];
        assert_eq!(next_code(&buf, 0), Some(5));
        assert_eq!(next_code(&buf, 8), Some(9));
        assert_eq!(next_code(&buf, 12), None);
        // overlapping: 00 00 01 00 00 01 b3
        let buf = [0, 0, 1, 0, 0, 1, 0xB3];
        assert_eq!(next_code(&buf, 0), Some(0));
        assert_eq!(next_code(&buf, 3), Some(3));
        // every place of a start code in a longer run, against a plain search
        let mut buf = vec![0x55u8; 64];
        for at in 0..60 {
            for code in [0x00u8, 0x01, 0xB3, 0xB5, 0xB7, 0xB8, 0xB9] {
                buf.fill(0x55);
                buf[at..at + 4].copy_from_slice(&[0, 0, 1, code]);
                let plain = (0..buf.len() - 3).find(|&k| buf[k] == 0 && buf[k + 1] == 0 && buf[k + 2] == 1
                                                     && [0x00, 0xB3, 0xB5, 0xB7, 0xB8].contains(&buf[k + 3]));
                for from in 0..=at + 1 {
                    assert_eq!(next_code(&buf, from), plain.filter(|&k| k >= from), "at {at} code {code:#x} from {from}");
                }
            }
        }
    }

    #[test]
    fn lpcm_formats() {
        assert_eq!(lpcm_format(0x81).unwrap(), (24, 48000, 2));
        assert_eq!(lpcm_format(0x10).unwrap(), (16, 96000, 1));
        assert!(lpcm_format(0xC0).is_err());
    }

    #[test]
    fn audio_ends() {
        let packets = [(0, Some(100), Some(2)), (1, None, Some(3)), (2, Some(1000), Some(1)), (3, None, None)];
        assert_eq!(audio_end(&packets, (0xBD, Some(0x80))), Some(1000 + 2880));
        assert_eq!(audio_end(&packets, (0xBD, Some(0xA0))), Some(1000 + 150));
        assert_eq!(audio_end(&packets, (0xC0, None)), None);
    }

    #[test]
    fn spu_display_times() {
        // a unit: size 0x10, commands at 4: delay 0 -> start, then at 10: delay 2 -> stop
        let spu = [0x00, 0x10, 0x00, 0x04, 0x00, 0x00, 0x00, 0x0A, 0x01, 0xFF, 0x00, 0x02, 0x00, 0x0A, 0x02, 0xFF];
        assert_eq!(spu_times(7, 1000, &spu), (7, 1000, Some(1000 + 2048)));
    }
}
