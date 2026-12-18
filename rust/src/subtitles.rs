//! Subtitles: pictures shown over a title's video for a while, added to its
//! program stream as subpicture packs, as spumux does (vtskit/subtitles.py,
//! ported line by line).
//!
//! A cue is a picture of pixel codes placed at a point of the screen, shown
//! from `start` to `end` (seconds from the title's first picture). `mux`
//! turns the cues of each subpicture stream into units and places their
//! packs after the last pack whose clock (SCR) is `lead` seconds before the
//! cue's time; the other packs stay as they are, and an added pack's clock
//! is the previous pack's plus one.

use std::io::Write;

use crate::errors::{vts, Result};
use crate::nav;
use crate::ps::{self, SECTOR};
use crate::py::{self, Num};
use crate::spu::{self, Overlay};

pub const LEAD: f64 = 0.15;

#[derive(Clone, Debug)]
pub struct Cue {
    pub start: Num,
    pub end: Num,
    pub picture: Overlay,
    pub x: i64,
    pub y: i64,
    /// the palette entry drawing each pixel code
    pub colours: Vec<i64>,
    /// and its contrast, 0 (not drawn) to 15
    pub contrasts: Vec<i64>,
    /// shown even with subtitles off
    pub forced: bool,
}

impl Cue {
    pub fn new(start: Num, end: Num, picture: Overlay, x: i64, y: i64) -> Cue {
        Cue { start, end, picture, x, y, colours: vec![0, 1, 2, 3], contrasts: vec![0, 15, 15, 15], forced: false }
    }
}

fn sub_num(a: Num, b: Num) -> Num {
    match (a, b) {
        (Num::Int(a), Num::Int(b)) => Num::Int(a - b),
        _ => Num::Float(a.f() - b.f()),
    }
}

fn mul_num(a: Num, k: i64) -> Num {
    match a {
        Num::Int(a) => Num::Int(a * k),
        Num::Float(x) => Num::Float(x * k as f64),
    }
}

/// int(round(x)) of an int or a float
fn round_num(a: Num) -> i64 {
    match a {
        Num::Int(i) => i,
        Num::Float(x) => py::round(x),
    }
}

/// The subpicture unit of a cue.
pub fn unit(cue: &Cue) -> Result<Vec<u8>> {
    if !(cue.end.f() > cue.start.f() && cue.start.f() >= 0.0) {
        return vts(format!("a cue from {} to {} s", cue.start, cue.end));
    }
    spu::encode(&cue.picture, cue.forced, &cue.colours, &cue.contrasts, Some((cue.x, cue.y)),
                Some(mul_num(sub_num(cue.end, cue.start), 90000)))
}

/// Where the stream's bytes go: a list in memory, or a file as they come.
pub enum Out<'a> {
    Mem(Vec<u8>),
    File(&'a mut dyn Write, &'a str),
}

impl Out<'_> {
    fn emit(&mut self, data: &[u8]) -> Result<()> {
        match self {
            Out::Mem(v) => {
                v.extend_from_slice(data);
                Ok(())
            }
            Out::File(f, path) => f.write_all(data).map_err(|e| crate::errors::os_error(&e, path)),
        }
    }
}

/// The program stream `data` with the cues of each subpicture stream
/// added: `streams` is [(stream number 0-31, [Cue])] in the dict's order.
/// The bytes go to `out`.
pub fn mux(data: &[u8], streams: &[(i64, Vec<Cue>)], lead: Num, out: &mut Out) -> Result<()> {
    let mut packs = Vec::new();
    let stream = match ps::scan_with(data, Some(&mut packs)) {
        Ok(s) => s,
        Err(e) => {
            // the packs' own errors come first
            let packs = ps::read_packs(data)?;
            if packs.is_empty() || !packs[0].nav {
                return vts("the stream does not start with a navigation pack");
            }
            return Err(e);
        }
    };
    if packs.is_empty() || !packs[0].nav {
        return vts("the stream does not start with a navigation pack");
    }
    let s0 = nav::vobus(&stream)?[0].s_ptm;
    let scrs: Vec<i64> = packs.iter().map(|p| p.scr).collect();
    if scrs.windows(2).any(|w| w[1] <= w[0]) {
        return vts("the packs' clocks are not in order");
    }
    let lead_ticks = match lead {
        Num::Int(i) => i * 90000,
        Num::Float(x) => (x * 90000.0).trunc() as i64,
    };
    let mut events: Vec<(usize, i64, u8, Vec<u8>)> = Vec::new(); // (pack to go before, pts, stream, unit)
    for (number, cues) in streams {
        let number = *number;
        if !(0..=31).contains(&number) {
            return vts(format!("subpicture stream {number}: 0 to 31"));
        }
        if stream.subpictures.iter().any(|s| s.0 as i64 == 0x20 + number) {
            return vts(format!("the stream already has subpicture stream {number}"));
        }
        let mut order: Vec<&Cue> = cues.iter().collect();
        order.sort_by(|a, b| a.start.f().partial_cmp(&b.start.f()).unwrap_or(std::cmp::Ordering::Equal));
        let mut last: Option<Num> = None;
        for cue in order {
            if let Some(l) = last {
                if cue.start.f() < l.f() {
                    return vts(format!("subpicture stream {number}: a cue at {} s overlaps the one before", cue.start));
                }
            }
            last = Some(cue.end);
            let pts = s0 + round_num(mul_num(cue.start, 90000));
            // after the last pack early enough
            let k = py::bisect_right(&scrs, pts - lead_ticks, 0, scrs.len());
            events.push((k.max(1), pts, (0x20 + number) as u8, unit(cue)?));
        }
    }
    events.sort_by_key(|e| (e.0, e.1, e.2));
    let mut e = 0;
    let mut last_scr: i64 = 0;
    let first = &data[..14.min(data.len())];
    let mut k = 0;
    while k < packs.len() {
        while e < events.len() && events[e].0 == k {
            let (_, pts, sub, ref u) = events[e];
            let (added, scr) = spu::packs(u, pts, sub, last_scr, first)?;
            last_scr = scr;
            if last_scr >= packs[k].scr {
                return vts(format!("no room in the clock before pack {k} for the subpicture packs"));
            }
            for p in added {
                out.emit(&p)?;
            }
            e += 1;
        }
        // the stretch of packs up to the next insertion goes through whole
        let nxt = if e < events.len() { events[e].0 } else { packs.len() };
        out.emit(&data[k * SECTOR..(nxt * SECTOR).min(data.len())])?;
        last_scr = packs[nxt - 1].scr;
        k = nxt;
    }
    Ok(())
}
