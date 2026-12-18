//! Subpicture units: the button overlay of a menu, or a subtitle, as a DVD
//! subpicture (vtskit/spu.py, ported line by line).
//!
//! A subpicture unit (https://dvdnav.mplayerhq.hu/dvdinfo/spu.html) is a
//! header, the run-length coded pixels of the top and bottom fields, and
//! display control sequences: the first shows the picture (its colours from
//! the program chain's palette, a contrast each), a second may take it off
//! the screen after a delay. Pixels have four codes: 0 background, 1
//! pattern, 2 and 3 emphasis. The unit is carried in one or more packs of
//! private stream 1, sub-stream 0x20 + n.

use std::collections::BTreeMap;

use crate::errors::{vts, Result};
use crate::ps::{self, SECTOR};
use crate::py::{self, Num};

pub const MAX_UNIT: usize = 53220; // the subpicture buffer

/// A picture of pixel codes (one byte a pixel, row by row).
#[derive(Clone, Debug, PartialEq)]
pub struct Overlay {
    pub width: i64,
    pub height: i64,
    pub pixels: Vec<u8>,
}

/// row[x0:x1] = value, with Python's slice semantics (negative indexes
/// count from the end, out-of-range ones are clipped, the row may grow or
/// shrink).
pub fn slice_assign(row: &mut Vec<u8>, x0: i64, x1: i64, value: &[u8]) {
    let n = row.len() as i64;
    let norm = |i: i64| -> usize {
        let i = if i < 0 { i + n } else { i };
        i.clamp(0, n) as usize
    };
    let a = norm(x0);
    let b = norm(x1).max(a);
    row.splice(a..b, value.iter().copied());
}

impl Overlay {
    pub fn new(width: i64, height: i64, pixels: Vec<u8>) -> Result<Overlay> {
        if pixels.len() as i64 != width * height {
            return vts(format!("{} pixels for {width}x{height}", pixels.len()));
        }
        if pixels.iter().any(|&p| p > 3) {
            return vts("a subpicture pixel is 0 to 3");
        }
        Ok(Overlay { width, height, pixels })
    }

    /// Code `code` inside each (x0, y0, x1, y1) (x1, y1 exclusive), 0 elsewhere.
    pub fn from_rects(width: i64, height: i64, rects: &[(i64, i64, i64, i64)], code: i64) -> Result<Overlay> {
        if !(0..=3).contains(&code) {
            return vts("a subpicture pixel is 0 to 3");
        }
        let mut pixels = Vec::with_capacity((width.max(0) * height.max(0)) as usize);
        for y in 0..height {
            let mut row = vec![0u8; width.max(0) as usize];
            for &(x0, y0, x1, y1) in rects {
                if y0 <= y && y < y1 {
                    let fill = vec![py::byte(code)?; (x1 - x0).max(0) as usize];
                    slice_assign(&mut row, x0, x1, &fill);
                }
            }
            pixels.extend_from_slice(&row);
        }
        Overlay::new(width, height, pixels)
    }

    /// (x0, y0, x1, y1) around the non-zero pixels, inclusive; None if blank.
    pub fn bounds(&self) -> Option<(i64, i64, i64, i64)> {
        let w = self.width as usize;
        let (mut x0, mut x1) = (i64::MAX, i64::MIN);
        let (mut y0, mut y1) = (None, 0);
        for y in 0..self.height as usize {
            let row = &self.pixels[y * w..(y + 1) * w];
            if let Some(first) = row.iter().position(|&p| p != 0) {
                let last = row.iter().rposition(|&p| p != 0).unwrap();
                y0.get_or_insert(y as i64);
                y1 = y as i64;
                x0 = x0.min(first as i64);
                x1 = x1.max(last as i64);
            }
        }
        y0.map(|y0| (x0, y0, x1, y1))
    }
}

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, value: u32, bits: u32) {
        self.acc = (self.acc << bits) | value;
        self.n += bits;
        while self.n >= 8 {
            self.n -= 8;
            self.out.push((self.acc >> self.n) as u8);
        }
        self.acc &= (1 << self.n) - 1;
    }

    fn align(&mut self) {
        if self.n != 0 {
            self.put(0, 8 - self.n);
        }
    }
}

/// One line of pixel codes as runs: 4, 8, 12 or 16 bits a run, the
/// shortest that holds the count; a run to the end of the line that needs
/// 16 bits (over 63) is count 0 in 16 bits (as spumux chooses).
fn encode_line(bits: &mut Bits, line: &[u8]) {
    let n = line.len();
    let mut x = 0;
    while x < n {
        let code = line[x] as u32;
        let mut run = 1;
        while x + run < n && line[x + run] as u32 == code {
            run += 1;
        }
        let r = run as u32;
        if x + run == n && run > 63 {
            bits.put(code, 16); // count 0, to the end of the line
        } else if run <= 3 {
            bits.put(r << 2 | code, 4);
        } else if run <= 15 {
            bits.put(r << 2 | code, 8);
        } else if run <= 63 {
            bits.put(r << 2 | code, 12);
        } else if run <= 255 {
            bits.put(r << 2 | code, 16);
        } else {
            bits.put(255 << 2 | code, 16);
            run = 255;
        }
        x += run;
    }
    bits.align();
}

/// The subpicture unit of an overlay: its pixels inside their bounds (or
/// the whole picture with its top left corner `at`), shown from its PTS on
/// (`forced`: shown even with subtitles off), the four codes drawn with
/// these palette entries and contrasts, taken off the screen `stop` ticks
/// (90 kHz) after the PTS if given.
pub fn encode(overlay: &Overlay, forced: bool, colours: &[i64], contrasts: &[i64], at: Option<(i64, i64)>,
              stop: Option<Num>) -> Result<Vec<u8>> {
    for (name, values) in [("colours", colours), ("contrasts", contrasts)] {
        if values.len() != 4 || !values.iter().all(|v| (0..=15).contains(v)) {
            return vts(format!("the four {name} are 0 to 15"));
        }
    }
    let (lx0, ly0, lx1, ly1, x0, y0, x1, y1);
    match at {
        None => {
            let Some(b) = overlay.bounds() else { return vts("the overlay is blank") };
            (lx0, ly0, lx1, ly1) = b; // in the picture
            (x0, y0, x1, y1) = b; // on the screen
            if !(x1 < 1 << 10 && y1 < 1 << 10) {
                return vts(format!("a picture of {}x{} with pixels out to ({x1}, {y1}) is off the screen",
                                   overlay.width, overlay.height));
            }
        }
        Some((ax, ay)) => {
            (lx0, ly0, lx1, ly1) = (0, 0, overlay.width - 1, overlay.height - 1);
            (x0, y0) = (ax, ay);
            (x1, y1) = (x0 + overlay.width - 1, y0 + overlay.height - 1);
            if !(0 <= x0 && x1 < 1 << 10 && 0 <= y0 && y1 < 1 << 10) {
                return vts(format!("a picture at ({ax}, {ay}) of {}x{} is off the screen", overlay.width,
                                   overlay.height));
            }
        }
    }
    let w = overlay.width;
    let mut fields = Vec::new();
    for first in [ly0, ly0 + 1] {
        // the top field: lines y0, y0 + 2, ...
        let mut bits = Bits { out: Vec::new(), acc: 0, n: 0 };
        let mut y = first;
        while y <= ly1 {
            let a = (y * w + lx0) as usize;
            let b = (y * w + lx1 + 1) as usize;
            encode_line(&mut bits, &overlay.pixels[a.min(overlay.pixels.len())..b.min(overlay.pixels.len()).max(a.min(overlay.pixels.len()))]);
            y += 2;
        }
        fields.push(bits.out);
    }
    let top = 4usize;
    let bottom = top + fields[0].len();
    let dcsqt = bottom + fields[1].len();
    if dcsqt + 24 > MAX_UNIT {
        return vts(format!("the subpicture unit is over {dcsqt} bytes (at most {MAX_UNIT})"));
    }
    let c = |v: &[i64], k: usize| v[k] as u8;
    let mut commands = vec![if forced { 0x00 } else { 0x01 }];
    commands.extend_from_slice(&[0x03, c(colours, 3) << 4 | c(colours, 2), c(colours, 1) << 4 | c(colours, 0)]);
    commands.extend_from_slice(&[0x04, c(contrasts, 3) << 4 | c(contrasts, 2), c(contrasts, 1) << 4 | c(contrasts, 0)]);
    commands.extend_from_slice(&[0x05, py::byte(x0 >> 4)?, py::byte((x0 & 0xF) << 4 | x1 >> 8)?, (x1 & 0xFF) as u8,
                                 py::byte(y0 >> 4)?, py::byte((y0 & 0xF) << 4 | y1 >> 8)?, (y1 & 0xFF) as u8]);
    commands.push(0x06);
    commands.extend_from_slice(&py::u16_be(top as i64)?);
    commands.extend_from_slice(&py::u16_be(bottom as i64)?);
    commands.push(0xFF);
    let mut dcsq = Vec::new();
    match stop {
        None => {
            // one sequence, pointing at itself
            dcsq.extend_from_slice(&[0, 0]);
            dcsq.extend_from_slice(&py::u16_be(dcsqt as i64)?);
            dcsq.extend_from_slice(&commands);
        }
        Some(stop) => {
            let delay = py::round(stop.f() / 1024.0);
            if !(0 < delay && delay <= 0xFFFF) {
                return vts(format!("a picture shown for {stop} ticks: up to {} and over 0", 0xFFFF * 1024));
            }
            let second = dcsqt + 4 + commands.len();
            dcsq.extend_from_slice(&[0, 0]);
            dcsq.extend_from_slice(&py::u16_be(second as i64)?);
            dcsq.extend_from_slice(&commands);
            dcsq.extend_from_slice(&py::u16_be(delay)?);
            dcsq.extend_from_slice(&py::u16_be(second as i64)?);
            dcsq.extend_from_slice(&[0x02, 0xFF]);
        }
    }
    let size = dcsqt + dcsq.len();
    if size > MAX_UNIT {
        return vts(format!("the subpicture unit is {size} bytes (at most {MAX_UNIT})"));
    }
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&py::u16_be(size as i64)?);
    out.extend_from_slice(&py::u16_be(dcsqt as i64)?);
    for f in fields {
        out.extend(f);
    }
    out.extend(dcsq);
    Ok(out)
}

/// A decoded unit: its area (x0, x1, y0, y1), its pixels {(x, y): code}
/// and its commands from the first sequence on.
pub type Decoded = ((i64, i64, i64, i64), BTreeMap<(i64, i64), u8>, Vec<u8>);

/// The pixel codes of a unit and its commands (spu.decode, for tests).
pub fn decode(unit: &[u8]) -> Result<Decoded> {
    let be16 = |o: usize| -> Result<usize> {
        match unit.get(o..o + 2) {
            Some(b) => Ok((b[0] as usize) << 8 | b[1] as usize),
            None => crate::errors::uncaught("struct.error", format!(
                "unpack_from requires a buffer of at least {} bytes for unpacking 2 bytes at offset {o} (actual buffer size is {})",
                o + 2, unit.len())),
        }
    };
    let size = be16(0)?;
    let dcsqt = be16(2)?;
    if size != unit.len() {
        return vts("the unit's size does not match");
    }
    let cmds = unit.get(dcsqt + 4..).unwrap_or(&[]).to_vec();
    let (mut area, mut top, mut bottom) = (None, 0usize, 0usize);
    let mut i = 0;
    let get = |k: usize| -> Result<u8> {
        cmds.get(k).copied().map_or_else(|| crate::errors::uncaught("IndexError", "index out of range"), Ok)
    };
    while i < cmds.len() && cmds[i] != 0xFF {
        let c = cmds[i];
        match c {
            0x00..=0x02 => i += 1,
            0x03 | 0x04 => i += 3,
            0x05 => {
                let b: Vec<i64> = (1..7).map(|k| get(i + k).map(|v| v as i64)).collect::<Result<_>>()?;
                area = Some((b[0] << 4 | b[1] >> 4, (b[1] & 0xF) << 8 | b[2], b[3] << 4 | b[4] >> 4, (b[4] & 0xF) << 8 | b[5]));
                i += 7;
            }
            0x06 => {
                let b: Vec<usize> = (1..5).map(|k| get(i + k).map(|v| v as usize)).collect::<Result<_>>()?;
                top = b[0] << 8 | b[1];
                bottom = b[2] << 8 | b[3];
                i += 5;
            }
            _ => return vts(format!("subpicture command {c:#x} is not decoded here")),
        }
    }
    let Some((x0, x1, y0, y1)) = area else {
        return crate::errors::uncaught("TypeError", "cannot unpack non-iterable NoneType object");
    };
    let width = x1 - x0 + 1;
    let mut pixels = BTreeMap::new();
    let mut read_field = |offset: usize, first: i64| -> Result<()> {
        let mut pos = offset * 8;
        let mut y = first;
        while y <= y1 {
            let mut x = 0;
            while x < width {
                let (mut v, mut bits) = (0i64, 0);
                loop {
                    let byte = match unit.get(pos >> 3) {
                        Some(&b) => b as i64,
                        None => return crate::errors::uncaught("IndexError", "index out of range"),
                    };
                    v = v << 4 | (byte >> (4 - (pos & 7))) & 0xF;
                    pos += 4;
                    bits += 4;
                    if v >= 1 << (bits / 2) || bits == 16 {
                        break;
                    }
                }
                let (mut n, code) = (v >> 2, (v & 3) as u8);
                if n == 0 {
                    n = width - x;
                }
                for k in 0..n {
                    pixels.insert((x0 + x + k, y), code);
                }
                x += n;
            }
            pos = (pos + 7) & !7;
            y += 2;
        }
        Ok(())
    };
    read_field(top, y0)?;
    read_field(bottom, y0 + 1)?;
    Ok(((x0, x1, y0, y1), pixels, cmds))
}

/// The stream with the unit added right after its first navigation pack
/// (and the `after` packs that follow it), in packs of private stream 1,
/// sub-stream `sub`, stamped `pts`, their clock going on from the pack
/// before.
pub fn insert(data: &[u8], unit: &[u8], pts: i64, sub: u8, after: usize) -> Result<Vec<u8>> {
    let packs_ = ps::read_packs(data)?;
    if packs_.is_empty() || !packs_[0].nav {
        return vts("the stream does not start with a navigation pack");
    }
    let Some(p) = packs_.get(after) else {
        return crate::errors::uncaught("IndexError", "list index out of range");
    };
    let (added, _) = packs(unit, pts, sub, p.scr, &data[..SECTOR])?;
    let cut = ((1 + after) * SECTOR).min(data.len());
    let mut out = Vec::with_capacity(data.len() + added.len() * SECTOR);
    out.extend_from_slice(&data[..cut]);
    for p in added {
        out.extend(p);
    }
    out.extend_from_slice(&data[cut..]);
    Ok(out)
}

/// The 2048-byte packs carrying a unit in private stream 1, sub-stream
/// `sub`, the first packet stamped `pts`, the packs' clocks `scr` + 1 on
/// (the pack header otherwise that of the pack `like`). Returns the packs
/// and the last clock.
///
/// A pack the unit does not fill ends in a padding packet (6 bytes at
/// least); when the last piece leaves 1 to 5 bytes they go into its PES
/// header as stuffing bytes, as spumux was observed to do (see the Python
/// function).
pub fn packs(unit: &[u8], pts: i64, sub: u8, mut scr: i64, like: &[u8]) -> Result<(Vec<Vec<u8>>, i64)> {
    let mut out = Vec::new();
    let mut remaining = unit;
    let mut first = true;
    while !remaining.is_empty() {
        let room = SECTOR - 14 - 6 - if first { 3 + 5 } else { 3 } - 1; // pack, PES, header, sub id
        let (chunk, rest) = remaining.split_at(room.min(remaining.len()));
        remaining = rest;
        let fields: Vec<u8> = if first { pts_bytes(pts).to_vec() } else { vec![] }; // a PTS, or nothing
        let flags = if first { 0x80 } else { 0x00 };
        let gap = room - chunk.len();
        let stuffing = if gap < 6 { gap } else { 0 };
        let mut header = vec![0x81, flags, (fields.len() + stuffing) as u8];
        header.extend_from_slice(&fields);
        header.resize(header.len() + stuffing, 0xFF);
        let mut pack = pack_header(scr + 1, like);
        scr += 1;
        pack.extend_from_slice(&[0, 0, 1, 0xBD]);
        pack.extend_from_slice(&py::u16_be((header.len() + 1 + chunk.len()) as i64)?);
        pack.extend_from_slice(&header);
        pack.push(sub);
        pack.extend_from_slice(chunk);
        let pad = SECTOR - pack.len();
        if pad != 0 {
            if pad < 6 {
                return vts("no room for the padding packet"); // (cannot happen: stuffed above)
            }
            pack.extend_from_slice(&[0, 0, 1, 0xBE]);
            pack.extend_from_slice(&py::u16_be(pad as i64 - 6)?);
            pack.resize(SECTOR, 0xFF);
        }
        out.push(pack);
        first = false;
    }
    Ok((out, scr))
}

fn pts_bytes(t: i64) -> [u8; 5] {
    [(0x21 | (t >> 29) & 0x0E) as u8, ((t >> 22) & 0xFF) as u8, (0x01 | (t >> 14) & 0xFE) as u8,
     ((t >> 7) & 0xFF) as u8, (0x01 | (t << 1) & 0xFE) as u8]
}

/// A pack header with this SCR (90 kHz; extension 0) and the mux rate of
/// the pack `like`.
fn pack_header(scr: i64, like: &[u8]) -> Vec<u8> {
    let mut b = like[..14].to_vec();
    b[4] = (0x44 | ((scr >> 30) & 7) << 3 | (scr >> 28) & 3) as u8;
    b[5] = ((scr >> 20) & 0xFF) as u8;
    b[6] = (0x04 | ((scr >> 15) & 0x1F) << 3 | (scr >> 13) & 3) as u8;
    b[7] = ((scr >> 5) & 0xFF) as u8;
    b[8] = (0x04 | ((scr & 0x1F) << 3)) as u8;
    b[9] = 0x01;
    b[13] = 0xF8; // no stuffing
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_like_python() {
        let mut r = vec![0u8; 5];
        slice_assign(&mut r, 1, 3, &[1, 1]);
        assert_eq!(r, [0, 1, 1, 0, 0]);
        slice_assign(&mut r, 3, 8, &[2; 5]);
        assert_eq!(r, [0, 1, 1, 2, 2, 2, 2, 2]);
        slice_assign(&mut r, -2, 100, &[]);
        assert_eq!(r, [0, 1, 1, 2, 2, 2]);
        slice_assign(&mut r, 4, 2, &[]);
        assert_eq!(r.len(), 6);
    }

    #[test]
    fn encodes_and_decodes() {
        let o = Overlay::from_rects(40, 20, &[(3, 2, 30, 9), (5, 11, 39, 18)], 1).unwrap();
        let unit = encode(&o, true, &[0, 1, 2, 3], &[0, 15, 15, 15], None, Some(Num::Int(90000))).unwrap();
        let (area, pixels, _) = decode(&unit).unwrap();
        assert_eq!(area, (3, 38, 2, 17));
        assert_eq!(pixels[&(10, 5)], 1);
        assert_eq!(pixels[&(4, 12)], 0);
        let (p, scr) = packs(&unit, 1000, 0x20, 7, &[0u8; 14]).unwrap();
        assert_eq!((p.len(), scr), (1, 8));
        assert!(p.iter().all(|p| p.len() == SECTOR));
    }
}
