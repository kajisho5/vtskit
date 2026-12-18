//! Fill the navigation packs of a VOB (vtskit/nav.py, ported line by line).
//!
//! Every VOBU starts with a navigation pack: a PCI packet (presentation:
//! times) and a DSI packet (search: where this VOBU ends, where its
//! reference pictures end, where the VOBUs 0.5 s to 120 s away start, where
//! its sound starts). ffmpeg's `-f dvd` leaves both empty; `fill` writes
//! them, and no pack moves.
//!
//! The fields are those described at https://dvdnav.mplayerhq.hu/dvdinfo/
//! (pci_pkt.html, dsi_pkt.html). Where the description leaves a choice
//! open, the choice is the one dvdauthor makes, found by comparing its
//! output bytes (the Python package's tests/test_nav.py).
//!
//! A menu's or a title's buttons are written as given (the highlight
//! information, vtskit.menu makes it).

use std::collections::HashMap;

use crate::errors::{uncaught, vts, Result};
use crate::mapped::Buffer;
use crate::ps::{Stream, SECTOR};
use crate::py;

pub const PCI: usize = 0x2D;
pub const DSI: usize = 0x407;
/// the highlight information in the PCI data, to 0x316
pub const HLI: usize = 0x60;

/// the search spans of VOBU_SRI, in half seconds, nearest first
const SPANS_ASCENDING: [i64; 19] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 20, 60, 120, 240];
const COARSE: [i64; 4] = [20, 60, 120, 240];
const NONE: i64 = 0x3FFF_FFFF;
const NO_VIDEO: i64 = 0xBFFF_FFFF;
const VALID: i64 = 0x8000_0000;
const BETWEEN: i64 = 0x4000_0000;

/// One VOBU of a stream: its sectors (nav pack first, last), times and
/// what the DSI points at.
#[derive(Clone, Debug, PartialEq)]
pub struct Vobu {
    pub start: usize,
    pub end: usize,
    pub scr: i64,
    pub s_ptm: i64,
    pub e_ptm: i64,
    pub video: bool,
    pub refs: Vec<i64>,
}

/// (vob id, cell id, index of its first VOBU, of its last)
pub type CellRef = (i64, i64, usize, usize);

/// The VOBUs of a scanned stream, with their times and reference pictures.
pub fn vobus(stream: &Stream) -> Result<Vec<Vobu>> {
    if stream.navs.is_empty() || stream.navs[0].0 != 0 {
        return vts("the stream does not start with a navigation pack");
    }
    let n = stream.navs.len();
    let mut out = Vec::with_capacity(n);
    let mut s_ptm: Vec<Option<i64>> = vec![None; n];
    for (k, &(s, scr)) in stream.navs.iter().enumerate() {
        let e = if k + 1 < n { stream.navs[k + 1].0 } else { stream.sectors };
        out.push(Vobu { start: s, end: e - 1, scr, s_ptm: 0, e_ptm: 0, video: false, refs: Vec::new() });
    }
    let mut k = 0;
    for p in &stream.pictures {
        while k + 1 < out.len() && p.start >= out[k + 1].start {
            k += 1;
        }
        let v = &mut out[k];
        v.video = true;
        if let Some(pts) = p.pts {
            if s_ptm[k].is_none_or(|s| pts < s) {
                s_ptm[k] = Some(pts);
            }
        }
        if (p.kind == 'I' || p.kind == 'P') && v.refs.len() < 3 {
            match p.end {
                Some(end) => v.refs.push(end as i64 - v.start as i64),
                None => return uncaught("TypeError", "unsupported operand type(s) for -: 'NoneType' and 'int'"),
            }
        }
    }
    if s_ptm.iter().any(|s| s.is_none()) {
        return vts("a VOBU without video: a stream of sound alone is not a DVD title (dvdauthor \
                    refuses it too; a still is one picture, with the sound after it)");
    }
    for (v, s) in out.iter_mut().zip(&s_ptm) {
        v.s_ptm = s.unwrap();
    }
    for k in 0..out.len() - 1 {
        out[k].e_ptm = out[k + 1].s_ptm;
    }
    out.last_mut().unwrap().e_ptm = stream.end_required()?;
    Ok(out)
}

fn bcd(n: i64) -> Result<u8> {
    py::byte(((n / 10) << 4) | (n % 10))
}

/// A time as the PGC and navigation packs give it: BCD hh:mm:ss:ff, the top
/// two bits of ff saying 30 (11) or 25 (01) frames a second.
pub fn elapsed(ticks: i64, frame: f64) -> Result<[u8; 4]> {
    let (fps, flag) = if frame == 3600.0 { (25, 0x40) } else { (30, 0xC0) };
    let frames = py::round(ticks as f64 / frame);
    let (s, f) = (frames.div_euclid(fps), frames.rem_euclid(fps));
    let (m, s) = (s.div_euclid(60), s.rem_euclid(60));
    let (h, m) = (m.div_euclid(60), m.rem_euclid(60));
    Ok([bcd(h)?, bcd(m)?, bcd(s)?, py::byte(bcd(f)? as i64 | flag)?])
}

/// VOBU_SRI of VOBU i, its cell being VOBUs first..last (`times`: the start
/// of each VOBU, `pos`: the sector of each VOBU on the disc).
fn search(vs: &[Vobu], times: &[i64], i: usize, first: usize, last: usize, pos: &[i64]) -> [i64; 42] {
    let v = &vs[i];
    let end = vs[last].e_ptm;
    let find = |t: i64| -> Option<usize> {
        if t < times[first] || t >= end {
            return None;
        }
        Some(py::bisect_right(times, t, first, last + 1) - 1)
    };
    // (the coarse spans, 10 s and up, also say whether VOBUs lie between
    // their target and the nearer span's, or past it when they have none)
    let entries = |sign: i64| -> [i64; 19] {
        let mut out = [0; 19];
        let mut nearer = Some(i as i64);
        for (n, &span) in SPANS_ASCENDING.iter().enumerate() {
            let j = find(v.s_ptm + sign * span * 45000);
            let coarse = COARSE.contains(&span) && nearer.is_some();
            match j {
                None => {
                    let beyond = if coarse {
                        let x = nearer.unwrap() + sign;
                        first as i64 <= x && x <= last as i64
                    } else {
                        false
                    };
                    out[n] = NONE | if beyond { BETWEEN } else { 0 };
                }
                Some(j) => {
                    let mut val = VALID | (pos[j] - pos[i]).abs();
                    if coarse && (j as i64 - nearer.unwrap()).abs() > 1 {
                        val |= BETWEEN;
                    }
                    out[n] = val;
                }
            }
            nearer = j.map(|j| j as i64);
        }
        out // nearest first
    };
    let fwd = entries(1);
    let bwd = entries(-1);
    let nxt = if i < last { VALID | (pos[i + 1] - pos[i]) } else { NONE };
    let prv = if i > first { VALID | (pos[i] - pos[i - 1]) } else { NONE };
    let nvwv = ((i + 1)..=last).find(|&j| vs[j].video).map_or(NO_VIDEO, |j| VALID | (pos[j] - pos[i]));
    let pvwv = (first..i).rev().find(|&j| vs[j].video).map_or(NO_VIDEO, |j| VALID | (pos[i] - pos[j]));
    let mut out = [0; 42];
    out[0] = nvwv;
    for (n, x) in fwd.iter().rev().enumerate() {
        out[1 + n] = *x;
    }
    out[20] = nxt;
    out[21] = prv;
    out[22..41].copy_from_slice(&bwd);
    out[41] = pvwv;
    out
}

/// a_synca of each VOBU: per sound stream (numbered in the order the streams
/// first appear), the offset to the stream's last packet stamped at or
/// before the VOBU's start (or its first, if none is).
fn audio_sync(stream: &Stream, vs: &[Vobu], pos: &[i64], final_: &dyn Fn(usize) -> i64) -> Result<Vec<[i64; 8]>> {
    if stream.audio.len() > 8 {
        return vts(format!("{} sound streams (a DVD title has at most 8)", stream.audio.len()));
    }
    let mut out = vec![[0i64; 8]; vs.len()];
    for (n, (_, packets)) in stream.audio.iter().enumerate() {
        let stamped: Vec<(usize, i64)> = packets.iter().filter_map(|&(s, p, _)| p.map(|p| (s, p))).collect();
        if stamped.is_empty() {
            continue;
        }
        let mut k = 0;
        for (i, (row, v)) in out.iter_mut().zip(vs).enumerate() {
            while k + 1 < stamped.len() && stamped[k + 1].1 <= v.s_ptm {
                k += 1;
            }
            let off = final_(stamped[k].0) - pos[i];
            row[n] = if off >= 0 { off } else { 0x8000 | -off };
        }
    }
    Ok(out)
}

/// sp_synca of each VOBU: per subpicture stream (0-31), where the unit on
/// screen during the VOBU is: in this VOBU, or nothing on screen
/// (7fffffff), or the offset to the VOBU it starts in. The unit on screen
/// is the last one shown before the VOBU ends and not gone before it
/// starts; a unit from before the VOBU's cell is not pointed at (a player
/// entering the cell has not read it), as dvdauthor writes them.
fn subpicture_sync(stream: &Stream, vs: &[Vobu], pos: &[i64], covered: &[CellRef]) -> Vec<[i64; 32]> {
    let starts: Vec<i64> = vs.iter().map(|v| v.start as i64).collect();
    let mut cell_start: HashMap<CellRef, usize> = HashMap::new();
    for (i, cell) in covered.iter().enumerate() {
        cell_start.entry(*cell).or_insert(vs[i].start);
    }
    let mut out = vec![[0i64; 32]; vs.len()];
    for (sub, units) in &stream.subpictures {
        let n = (*sub - 0x20) as usize;
        for (i, (row, v)) in out.iter_mut().zip(vs).enumerate() {
            let mut val = 0x7FFF_FFFF;
            for &(sector, shown, until) in units.iter().rev() {
                if sector < cell_start[&covered[i]] {
                    break;
                }
                if shown < v.e_ptm && until.is_none_or(|u| u > v.s_ptm) {
                    let home = pos[py::bisect_right(&starts, sector as i64, 0, starts.len()) - 1];
                    if home > pos[i] {
                        val = home - pos[i];
                    } else if home < pos[i] {
                        val = 0x8000_0000 | (pos[i] - home);
                    }
                    break;
                }
            }
            row[n] = val;
        }
    }
    out
}

/// The SML_PBI and SML_AGLI of a VOBU in or before an interleaved block:
/// (flags, end, next start, next size, [(angle's next unit, size)] * 9).
pub type Ilvu = (i64, i64, i64, i64, [(i64, i64); 9]);

/// Fill the navigation packs of a VOB in place.
///
/// `cells`: [(vob id, cell id, first VOBU index, last VOBU index)], every
/// VOBU in one cell. `lbn`: the sector of the stream's first pack in the
/// titleset's VOBs, when the VOB lies whole there; `layout`: the sector of
/// each VOBU on the disc instead, when the VOB is interleaved with others.
/// `ilvu`: {VOBU index: SML_PBI and SML_AGLI}; `nsml`: {VOBU index:
/// [angle's VOBU] * 9}, the PCI's NSML_AGLI. `hli`: (vob id, the highlight
/// information of its menu, 0x2B6 bytes), written into every navigation
/// pack of that VOB; `highlights`: {VOBU index: highlight information},
/// buttons in some VOBUs only (a title's). Returns the VOBUs.
#[allow(clippy::too_many_arguments)]
pub fn fill(data: &mut Buffer, cells: &[CellRef], lbn: i64, uops: i64, stream: &Stream, layout: Option<&[i64]>,
            ilvu: &HashMap<usize, Ilvu>, nsml: &HashMap<usize, [i64; 9]>, hli: Option<(i64, &[u8])>,
            highlights: Option<&HashMap<usize, Vec<u8>>>) -> Result<Vec<Vobu>> {
    let vs = vobus(stream)?;
    let pos: Vec<i64> = match layout {
        Some(l) => l.to_vec(),
        None => vs.iter().map(|v| lbn + v.start as i64).collect(),
    };
    if pos.len() != vs.len() {
        return vts("the layout does not give every VOBU a sector");
    }
    let starts: Vec<i64> = vs.iter().map(|v| v.start as i64).collect();
    let final_ = |sector: usize| -> i64 {
        let k = py::bisect_right(&starts, sector as i64, 0, starts.len()) - 1;
        pos[k] + sector as i64 - vs[k].start as i64
    };
    let mut covered: Vec<Option<CellRef>> = vec![None; vs.len()];
    for cell in cells {
        let (_, _, first, last) = *cell;
        for j in first..=last {
            match covered.get_mut(j) {
                Some(c) => *c = Some(*cell),
                None => return uncaught("IndexError", "list assignment index out of range"),
            }
        }
    }
    if covered.iter().any(|c| c.is_none()) {
        return vts("a VOBU is in no cell");
    }
    let covered: Vec<CellRef> = covered.into_iter().map(|c| c.unwrap()).collect();
    let mut vob_s: HashMap<i64, i64> = HashMap::new();
    let mut vob_e: HashMap<i64, i64> = HashMap::new();
    for (v, cell) in vs.iter().zip(&covered) {
        vob_s.entry(cell.0).or_insert(v.s_ptm);
        vob_e.insert(cell.0, v.e_ptm);
    }
    let times: Vec<i64> = vs.iter().map(|v| v.s_ptm).collect();
    let sync = audio_sync(stream, &vs, &pos, &final_)?;
    let spu = subpicture_sync(stream, &vs, &pos, &covered);
    let frame = stream.frame.unwrap_or(f64::NAN);
    for (i, v) in vs.iter().enumerate() {
        let (vob_id, cell_id, first, last) = covered[i];
        let base = v.start * SECTOR;
        if *data.slice(base + 0x26, base + 0x2D) != [0, 0, 1, 0xBF, 0x03, 0xD4, 0x00]
            || *data.slice(base + 0x400, base + 0x407) != [0, 0, 1, 0xBF, 0x03, 0xFA, 0x01] {
            return vts(format!("sector {}: not a navigation pack of PCI and DSI", v.start));
        }
        let eltm = elapsed(v.s_ptm - vs[first].s_ptm, frame)?;
        let mut pci = vec![0u8; 0x3D4 - 1];
        for (k, x) in [pos[i], 0, uops, v.s_ptm, v.e_ptm, 0, u32::from_be_bytes(eltm) as i64].iter().enumerate() {
            py::put_u32(&mut pci, 4 * k, *x)?;
        }
        if let Some(agl) = nsml.get(&i) {
            for (k, x) in agl.iter().enumerate() {
                py::put_u32(&mut pci, 0x3C + 4 * k, *x)?;
            }
        }
        let mut h: Option<&[u8]> = highlights.and_then(|m| m.get(&i)).map(|v| &v[..]);
        if h.is_none() {
            if let Some((vid, bytes)) = hli {
                if vid == vob_id {
                    h = Some(bytes);
                }
            }
        }
        if let Some(h) = h {
            if h.len() != 0x316 - HLI {
                return vts("the highlight information is 0x2B6 bytes");
            }
            pci[HLI..0x316].copy_from_slice(h);
        }
        let mut dsi = vec![0u8; 0x3FA - 1];
        // (fewer than three reference pictures: the last one's end again, as
        // dvdauthor writes it)
        let mut refs = v.refs.clone();
        let fill_ref = v.refs.last().copied().unwrap_or(0);
        refs.resize(3.max(refs.len()), fill_ref);
        py::put_u32(&mut dsi, 0, v.scr & 0xFFFF_FFFF)?;
        py::put_u32(&mut dsi, 4, pos[i])?;
        py::put_u32(&mut dsi, 8, v.end as i64 - v.start as i64)?;
        for k in 0..3 {
            py::put_u32(&mut dsi, 12 + 4 * k, refs[k])?;
        }
        py::put_u16(&mut dsi, 24, vob_id)?;
        py::put_u8(&mut dsi, 27, cell_id)?;
        dsi[28..32].copy_from_slice(&eltm);
        if let Some(&(flags, ea, sa, sz, agli)) = ilvu.get(&i) {
            py::put_u16(&mut dsi, 0x20, flags)?;
            py::put_u32(&mut dsi, 0x22, ea)?;
            py::put_u32(&mut dsi, 0x26, sa)?;
            py::put_u16(&mut dsi, 0x2A, sz)?;
            for (n, (dsta, size)) in agli.iter().enumerate() {
                py::put_u32(&mut dsi, 0xB4 + 6 * n, *dsta)?;
                py::put_u16(&mut dsi, 0xB8 + 6 * n, *size)?;
            }
        }
        py::put_u32(&mut dsi, 0x2C, vob_s[&vob_id])?;
        py::put_u32(&mut dsi, 0x30, vob_e[&vob_id])?;
        for (k, x) in search(&vs, &times, i, first, last, &pos).iter().enumerate() {
            py::put_u32(&mut dsi, 0xEA + 4 * k, *x)?;
        }
        for (k, x) in sync[i].iter().enumerate() {
            py::put_u16(&mut dsi, 0x192 + 2 * k, *x)?;
        }
        for (k, x) in spu[i].iter().enumerate() {
            py::put_u32(&mut dsi, 0x1A2 + 4 * k, *x)?;
        }
        data.set(base + PCI, &pci);
        data.set(base + DSI, &dsi);
    }
    Ok(vs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_times() {
        // one hour, two minutes, three seconds and four frames at 30 fps
        let ticks = ((3600 + 120 + 3) * 30 + 4) * 3003;
        assert_eq!(elapsed(ticks, 3003.0).unwrap(), [0x01, 0x02, 0x03, 0xC4]);
        assert_eq!(elapsed(25 * 3600 + 3600, 3600.0).unwrap(), [0, 0, 0x01, 0x41]);
        // half a frame rounds to even
        assert_eq!(elapsed(3003 / 2 + 1, 3003.0).unwrap(), [0, 0, 0, 0xC1]);
    }
}
