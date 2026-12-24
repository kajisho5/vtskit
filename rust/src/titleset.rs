//! Write a titleset: the title VOBs with their navigation packs filled, and
//! VTS_nn_0.IFO with its BUP (vtskit/titleset.py, ported line by line).
//!
//! The tables (https://dvdnav.mplayerhq.hu/dvdinfo/ ifo.html, ifo_vts.html,
//! pgc.html): the VTS_MAT header with the streams' attributes;
//! VTS_PTT_SRPT, each title's chapters as (program chain, program);
//! VTS_PGCI, one program chain a title, its programs and cells one a
//! chapter; VTS_TMAPT, a time map a program chain with an entry a second;
//! VTS_C_ADT, the cells' sectors; VTS_VOBU_ADMAP, every VOBU's first
//! sector. Each table starts at a sector; the BUP is the IFO again. Where
//! the descriptions leave a choice open, the choice is dvdauthor's, as the
//! Python module's docstring lists them; titles of several parts and angle
//! blocks (interleaved units, SML_AGLI or NSML_AGLI) are laid out as there.
//!
//! With menus (vtskit.menu), the titleset also holds VTS_nn_0.VOB (every
//! menu's VOB with its subpicture overlay and highlight information), and
//! the IFO its VTSM_PGCI_UT, VTSM_C_ADT and VTSM_VOBU_ADMAP and the menus'
//! attributes; `menu_domain` makes them, for the VMG's menus too. A title's
//! buttons (vtskit.menu.TitleButtons) are written into the navigation packs
//! of the VOBUs that play while they show.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Write;
use std::path::Path;

use crate::errors::{os_error, uncaught, vts, Error, Result};
use crate::mapped::{self, Buffer};
use crate::menu::{self as menus_, Menu, TitleButtons};
use crate::nav::{self, CellRef, Ilvu, Vobu};
use crate::ps::{self, Stream, SECTOR};
use crate::py::{self, Num};
use crate::spu;
use crate::vm;

pub const VOB_FILE_SECTORS: i64 = 524272; // one VOB file is under 1 GiB (Inside DVD-Video)
pub const EXIT: [u8; 8] = [0x30, 0x01, 0, 0, 0, 0, 0, 0]; // the VM command Exit (dvdinfo vmi.html)
const BLACK: (i64, i64, i64) = (0x10, 0x80, 0x80); // Y, Cr, Cb

/// A subpicture stream's code extension (the attributes' sixth byte, SPRM
/// 19's values), in the order the Python CONTENT dict lists them.
pub const CONTENT: [(&str, u8); 10] = [
    ("normal", 1), ("large", 2), ("children", 3), ("normal_captions", 5), ("large_captions", 6),
    ("children_captions", 7), ("forced", 9), ("director", 13), ("large_director", 14), ("children_director", 15),
];

/// A sound stream's attributes: language (ISO 639-1) and channels.
#[derive(Clone, Debug)]
pub struct Audio {
    pub lang: Option<String>,
    pub channels: i64,
}

impl Default for Audio {
    fn default() -> Self {
        Audio { lang: None, channels: 2 }
    }
}

/// A subpicture stream's attributes: language and what it holds.
#[derive(Clone, Debug, Default)]
pub struct Subpicture {
    pub lang: Option<String>,
    pub content: Option<String>,
}

/// A part of a title: a program stream, or an angle block of 2 to 9.
#[derive(Clone, Debug)]
pub enum Part {
    Stream(String),
    Angles { streams: Vec<String>, seamless: bool, ilvu_vobus: Option<i64> },
    /// a part that is neither (Python: None)
    Nothing,
}

/// A title, as vtskit.titleset.Title (without buttons).
#[derive(Clone, Debug)]
pub struct Title {
    pub stream: Option<String>,
    pub chapters: Vec<Num>,
    pub audio: Vec<Audio>,
    pub subpictures: Vec<Subpicture>,
    pub palette: Vec<(i64, i64, i64)>,
    pub pre: Vec<Vec<u8>>,
    pub post: Vec<Vec<u8>>,
    /// {chapter: command}, in the dict's order
    pub cell_commands: Vec<(i64, Vec<u8>)>,
    /// {chapter: seconds 1-254, or None: until Play}
    pub stills: Vec<(i64, Option<Num>)>,
    pub uops: i64,
    pub parts: Vec<Part>,
    pub next_pgc: i64,
    pub prev_pgc: i64,
    pub up_pgc: i64,
    /// buttons over stretches of the title
    pub buttons: Vec<TitleButtons>,
}

impl Default for Title {
    fn default() -> Self {
        Title {
            stream: None,
            chapters: vec![Num::Float(0.0)],
            audio: vec![],
            subpictures: vec![],
            palette: vec![],
            pre: vec![],
            post: vec![EXIT.to_vec()],
            cell_commands: vec![],
            stills: vec![],
            uops: 0,
            parts: vec![],
            next_pgc: 0,
            prev_pgc: 0,
            up_pgc: 0,
            buttons: vec![],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub number: i64,
    pub vob_id: i64,
    pub cell_id: i64,
    pub first_vobu: usize,
    pub last_vobu: usize,
    pub first_sector: i64,
    pub first_ilvu_end: i64,
    pub last_vobu_sector: i64,
    pub last_sector: i64,
    pub s_ptm: i64,
    pub e_ptm: i64,
    pub program: i64,
    pub angle: i64,
    pub angles: i64,
    pub stc_discontinuity: bool,
    pub seamless: bool,
    pub interleaved: bool,
    pub seamless_angle: bool,
    pub last_of_program: bool,
    pub segment: (usize, usize),
}

impl Cell {
    /// The first byte of the cell category.
    pub fn category(&self) -> i64 {
        let mut kind = 0;
        if self.angle != 0 {
            kind = if self.angle == 1 { 0x40 } else if self.angle == self.angles { 0xC0 } else { 0x80 };
            kind |= 0x10;
        }
        kind | if self.seamless { 0x08 } else { 0 }
            | if self.interleaved { 0x04 } else { 0 }
            | if self.stc_discontinuity { 0x02 } else { 0 }
            | if self.seamless_angle && self.angle != 0 { 0x01 } else { 0 }
    }
}

/// A part's stream as read: its scan, VOBUs and bytes.
pub struct Loaded {
    pub stream: Stream,
    pub vs: Vec<Vobu>,
    pub buf: Buffer,
}

/// A title's VOBs as written.
pub struct WrittenTitle {
    pub number: i64,
    pub vob_id: i64,
    pub sectors: i64,
    pub first_sector: i64,
    pub cells: Vec<Cell>,
    pub programs: Vec<i64>,
    pub angles: usize,
    /// (sector, (part, angle), first byte, end) to lay on the disc
    pub chunks: Vec<(i64, (usize, usize), usize, usize)>,
    /// (tick from the start, sector, cell number) of each VOBU played
    pub timeline: Vec<(i64, i64, i64)>,
    pub end: i64,
    pub vobu_sectors: Vec<i64>,
    /// the streams read, one a part and angle (a menu: its one VOB; a menu
    /// of commands alone: none)
    pub parts: Vec<Vec<Loaded>>,
    pub uops: i64,
}

impl WrittenTitle {
    /// The first VOB's stream (its attributes).
    pub fn stream(&self) -> &Stream {
        &self.parts[0][0].stream
    }

    /// The first VOB's stream, None for a menu of commands alone.
    pub fn stream_opt(&self) -> Option<&Stream> {
        self.parts.first().map(|p| &p[0].stream)
    }
}

/// What was written: for the VMG, and to place the titleset on a disc.
pub struct Titleset {
    pub vts: i64,
    pub ifo_sectors: i64,
    pub vob_sectors: i64,
    pub files: Vec<String>,
    pub menu_sectors: i64,
    /// program chains in its menu domain (0: none)
    pub menus: usize,
    pub titles: Vec<WrittenTitle>,
    /// the VTS_MAT from 0x100 on, as VTS_ATRT copies it
    pub attributes: Vec<u8>,
}

impl Titleset {
    pub fn sectors(&self) -> i64 {
        2 * self.ifo_sectors + self.menu_sectors + self.vob_sectors
    }
}

fn lang(code: &Option<String>) -> Result<[u8; 2]> {
    let Some(code) = code else { return Ok([0, 0]) };
    let ok = code.chars().count() == 2 && code.chars().all(|c| c.is_ascii_alphabetic());
    if !ok {
        return vts(format!("{} is not an ISO 639-1 language code", py::repr_str(code)));
    }
    let b = code.to_ascii_lowercase().into_bytes();
    Ok([b[0], b[1]])
}

fn truthy(s: &Option<String>) -> bool {
    s.as_deref().is_some_and(|s| !s.is_empty())
}

/// Frames a second as the time code counts them.
fn nominal(frame: f64) -> i64 {
    if frame == 3600.0 { 25 } else { 30 }
}

/// The VOBUs (indexes) where cells start: for each chapter time, the VOBU
/// whose start is nearest, in frames; the first always starts a cell.
pub fn cell_starts(vobus: &[Vobu], frame: f64, chapters: &[Num]) -> Result<Vec<usize>> {
    let starts: Vec<i64> = vobus.iter().map(|v| v.s_ptm - vobus[0].s_ptm).collect();
    let fps = nominal(frame);
    let mut out = std::collections::BTreeSet::from([0usize]);
    for &t in chapters {
        if t.f() < 0.0 {
            return vts(format!("a chapter at {t} s, before the start"));
        }
        let want = t.f() * fps as f64 * frame;
        let mut best = (f64::INFINITY, 0usize);
        for (i, &s) in starts.iter().enumerate() {
            let d = (s as f64 - want).abs();
            if i == 0 || d < best.0 {
                best = (d, i);
            }
        }
        out.insert(best.1);
    }
    Ok(out.into_iter().collect())
}

fn video_attributes(stream: &Stream, pan_scan: bool, letterbox: bool, captions: (bool, bool)) -> Result<[u8; 2]> {
    let Some((width, height, aspect, rate)) = stream.sequence else {
        return vts("the video has no sequence header");
    };
    if ![1, 3, 4].contains(&rate) {
        return vts(format!("frame rate code {rate} is not a DVD frame rate"));
    }
    let pal = rate == 3;
    let lines = if pal { 576 } else { 480 };
    let size = match (width, height) {
        (720, h) if h == lines => 0,
        (704, h) if h == lines => 1,
        (352, h) if h == lines => 2,
        (352, h) if h == lines / 2 => 3,
        _ => {
            return vts(format!("{width}x{height} is not a DVD picture size for {}", if pal { "PAL" } else { "NTSC" }))
        }
    };
    let flags = match aspect {
        2 => 0x03, // 4:3: pan-scan and letterbox forbidden
        3 => (if pan_scan { 0 } else { 0x02 }) | (if letterbox { 0 } else { 0x01 }),
        _ => return vts(format!("aspect ratio code {aspect} is neither 4:3 nor 16:9")),
    };
    let byte0 = 0x40 | (if pal { 0x10 } else { 0 }) | (if aspect == 3 { 0x0C } else { 0 }) | flags;
    let cc = (if captions.0 { 0x80 } else { 0 }) | (if captions.1 { 0x40 } else { 0 });
    if cc != 0 && pal {
        return vts("line-21 closed captions are NTSC only");
    }
    Ok([byte0, cc | size << 3])
}

#[derive(PartialEq)]
enum Kind {
    Ac3,
    Dts,
    Mpeg,
    Lpcm,
}

fn audio_kind(key: ps::AudioKey) -> Result<Kind> {
    let (sid, sub) = key;
    if sid != 0xBD {
        return Ok(Kind::Mpeg);
    }
    let sub = sub.unwrap();
    if ps::is_ac3(sub) {
        Ok(Kind::Ac3)
    } else if ps::is_dts(sub) {
        Ok(Kind::Dts)
    } else if ps::is_lpcm(sub) {
        Ok(Kind::Lpcm)
    } else {
        vts(format!("sub-stream {sub:#x} is not a sound stream"))
    }
}

/// The top four bits of an LPCM stream's second attribute byte, from its
/// packets' format byte (observed: dvdauthor writes them as they are in
/// the packets; see the Python function's docstring).
fn lpcm_depth_and_rate(stream: &Stream, sub: u8) -> Result<u8> {
    let Some((_, formats)) = stream.lpcm.iter().find(|l| l.0 == sub) else { return Ok(0) };
    if formats.len() > 1 {
        let list: Vec<String> = formats.iter().map(|b| format!("{b:#04x}")).collect();
        return vts(format!("LPCM sub-stream {sub:#x} changes its format ({})", list.join(", ")));
    }
    let Some(&byte) = formats.iter().next() else { return Ok(0) };
    ps::lpcm_format(byte)?; // refuses the reserved values
    Ok(byte & 0xF0)
}

fn audio_attributes(stream: &Stream, audio: &[Audio]) -> Result<(usize, Vec<u8>)> {
    let keys: Vec<ps::AudioKey> = stream.audio.iter().map(|a| a.0).collect();
    if keys.len() > 8 {
        return vts(format!("{} sound streams (a title has at most 8)", keys.len()));
    }
    if audio.len() > keys.len() {
        return vts(format!("{} sound streams described, {} in the stream", audio.len(), keys.len()));
    }
    let mut out = Vec::new();
    let default = Audio::default();
    for (n, key) in keys.iter().enumerate() {
        let a = audio.get(n).unwrap_or(&default);
        let kind = audio_kind(*key)?;
        let (coding, mut second) = match kind {
            Kind::Ac3 => (0, 0xC0),
            Kind::Dts => (6, 0xC0),
            Kind::Mpeg => (2, 0x40),
            Kind::Lpcm => (4, 0x00),
        };
        if !(1..=8).contains(&a.channels) {
            return vts(format!("{} channels", a.channels));
        }
        if kind == Kind::Lpcm {
            second = lpcm_depth_and_rate(stream, key.1.unwrap())?;
        }
        out.push(coding << 5 | if truthy(&a.lang) { 0x04 } else { 0 });
        out.push(second | (a.channels - 1) as u8);
        out.extend_from_slice(&lang(&a.lang)?);
        out.extend_from_slice(&[0; 4]);
    }
    out.resize(64, 0);
    Ok((keys.len(), out))
}

fn subpicture_attributes(stream: &Stream, subpictures: &[Subpicture]) -> Result<(usize, Vec<u8>, Vec<u8>)> {
    let mut subs: Vec<u8> = stream.subpictures.iter().map(|s| s.0).collect();
    subs.sort();
    if subs.len() > 32 {
        return vts(format!("{} subpicture streams (a title has at most 32)", subs.len()));
    }
    if subpictures.len() > subs.len() {
        return vts(format!("{} subpicture streams described, {} in the stream", subpictures.len(), subs.len()));
    }
    let mut out = Vec::new();
    let default = Subpicture::default();
    for n in 0..subs.len() {
        let s = subpictures.get(n).unwrap_or(&default);
        let content = match &s.content {
            None => 0,
            Some(c) => match CONTENT.iter().find(|x| x.0 == c) {
                Some(x) => x.1,
                None => {
                    let names: Vec<&str> = CONTENT.iter().map(|x| x.0).collect();
                    return vts(format!("subpicture content {} (one of {})", py::repr_str(c), names.join(", ")));
                }
            },
        };
        out.extend_from_slice(&[if truthy(&s.lang) { 0x01 } else { 0 }, 0]);
        out.extend_from_slice(&lang(&s.lang)?);
        out.extend_from_slice(&[0, content]);
    }
    out.resize(192, 0);
    Ok((subs.len(), out, subs))
}

fn palette(colours: &[(i64, i64, i64)]) -> Result<Vec<u8>> {
    if colours.len() > 16 {
        return vts("a program chain's palette has 16 colours");
    }
    let mut out = Vec::with_capacity(64);
    for k in 0..16 {
        let (y, cr, cb) = colours.get(k).copied().unwrap_or(BLACK);
        if ![y, cr, cb].iter().all(|c| (0..=255).contains(c)) {
            return vts("a colour's Y, Cr and Cb are 0 to 255");
        }
        out.extend_from_slice(&[0, y as u8, cr as u8, cb as u8]);
    }
    Ok(out)
}

fn still(seconds: Option<Num>) -> Result<i64> {
    match seconds {
        None => Ok(0xFF),
        Some(s) if !(1.0..=254.0).contains(&s.f()) => vts(format!("a still of {s} s: 1 to 254, or None for ever")),
        Some(Num::Int(i)) => Ok(i),
        Some(Num::Float(_)) => uncaught("struct.error", "required argument is not an integer"),
    }
}

/// What a program chain is made of besides its cells: its commands
/// (pre, post, {chapter: command}), colours, stills (chapter: seconds or
/// None, the picture held at the chapter's last cell's end), user
/// operations, the next, previous and group program chain numbers (0:
/// none), whether it is a title's, a menu's still time (the last cell's
/// still byte alone, its category kept, as dvdauthor writes `<vob
/// pause>`) and the stream (0-31) a 16:9 menu's letterboxed picture shows.
pub struct PgcSpec<'a> {
    pub pre: &'a [Vec<u8>],
    pub post: &'a [Vec<u8>],
    pub cell_commands: &'a [(i64, Vec<u8>)],
    pub palette: &'a [(i64, i64, i64)],
    pub stills: &'a [(i64, Option<Num>)],
    pub uops: i64,
    pub links: (i64, i64, i64),
    pub title: bool,
    pub last_still: i64,
    pub letterbox_sub: Option<i64>,
}

/// One program chain. `video`: the domain's video attribute bytes, for the
/// subpicture streams of a 16:9 picture.
fn pgc(spec: &PgcSpec, written: &WrittenTitle, frame: f64, subs: &[u8], video: [u8; 2]) -> Result<Vec<u8>> {
    let (pre, post, cell_commands, stills, uops) = (spec.pre, spec.post, spec.cell_commands, spec.stills, spec.uops);
    let cells = &written.cells;
    let programs: Vec<i64> = if written.programs.is_empty() { vec![1] } else { written.programs.clone() };
    for (n, _) in stills {
        if !(1..=programs.len() as i64).contains(n) {
            return vts(format!("a still for chapter {n}; there are {}", programs.len()));
        }
    }
    if !(0..1 << 25).contains(&uops) {
        return vts("the user operations are a 25-bit mask");
    }
    for (n, _) in cell_commands {
        if !(1..=programs.len() as i64).contains(n) {
            return vts(format!("a cell command for chapter {n}; there are {}", programs.len()));
        }
    }
    let mut sorted: Vec<&(i64, Vec<u8>)> = cell_commands.iter().collect();
    sorted.sort_by_key(|c| c.0);
    let cell_list: Vec<&Vec<u8>> = sorted.iter().map(|c| &c.1).collect();
    for c in pre.iter().chain(post).chain(cell_list.iter().copied()) {
        if c.len() != 8 {
            return vts("a VM command is 8 bytes");
        }
        // (a title may jump within its titleset, call a menu or the first
        // play chain, or exit; JumpTT and JumpSS belong to menus)
        if spec.title && c[0] == 0x30 && [2, 6].contains(&(c[1] & 0x0F)) {
            return vts("a title cannot JumpTT or JumpSS: call a menu or the first-play chain");
        }
    }
    if cells.len() > 255 {
        return vts(format!("{} cells (a program chain has at most 255)", cells.len()));
    }
    let mut head = vec![0u8; 0xEC];
    head[2] = if cells.is_empty() { 0 } else { py::byte(programs.len() as i64)? };
    head[3] = cells.len() as u8;
    let playing: i64 = cells.iter().filter(|c| c.angle <= 1).map(|c| c.e_ptm - c.s_ptm).sum();
    head[4..8].copy_from_slice(&nav::elapsed(playing, frame)?);
    py::put_u32(&mut head, 8, uops)?;
    // streams: available, numbered as the VOB numbers them
    if let Some(stream) = written.stream_opt() {
        for (n, (key, _)) in stream.audio.iter().enumerate() {
            let number = if key.0 == 0xBD { key.1.unwrap() & 7 } else { key.0 & 7 };
            py::put_u16(&mut head, 0x0C + 2 * n, 0x8000 | (number as i64) << 8)?;
        }
        // a subpicture stream's entry names the stream for a 4:3 picture
        // and, for a 16:9 one, the streams for a wide, a letterboxed and a
        // pan-scanned display (see the Python function)
        let wide = video[0] & 0x0C == 0x0C;
        for (n, &sub) in subs.iter().enumerate() {
            let k = sub as i64 - 0x20;
            let entry = if wide {
                let lb = spec.letterbox_sub.unwrap_or(k);
                0x80 << 24 | k << 16 | (if video[0] & 0x01 != 0 { 0 } else { lb }) << 8 | (if video[0] & 0x02 != 0 { 0 } else { k })
            } else {
                (0x80 | k) << 24
            };
            py::put_u32(&mut head, 0x1C + 4 * n, entry)?;
        }
    }
    py::put_u16(&mut head, 0x9C, spec.links.0)?;
    py::put_u16(&mut head, 0x9E, spec.links.1)?;
    py::put_u16(&mut head, 0xA0, spec.links.2)?;
    head[0xA4..0xE4].copy_from_slice(&palette(spec.palette)?);
    let mut table = Vec::new();
    table.extend_from_slice(&py::u16_be(pre.len() as i64)?);
    table.extend_from_slice(&py::u16_be(post.len() as i64)?);
    table.extend_from_slice(&py::u16_be(cell_list.len() as i64)?);
    table.extend_from_slice(&py::u16_be(8 + 8 * (pre.len() + post.len() + cell_list.len()) as i64 - 1)?);
    for c in pre.iter().chain(post).chain(cell_list.iter().copied()) {
        table.extend_from_slice(c);
    }
    let command_of: HashMap<i64, i64> = sorted.iter().enumerate().map(|(k, c)| (c.0, k as i64 + 1)).collect();
    let mut program_map = Vec::new();
    for &p in &programs {
        program_map.push(py::byte(p)?);
    }
    if program_map.len() % 2 == 1 {
        program_map.push(0);
    }
    let stills_of: HashMap<i64, Option<Num>> = stills.iter().cloned().collect();
    let mut playback = Vec::new();
    for (ci, c) in cells.iter().enumerate() {
        let ends = c.last_of_program; // the chapter's last cell(s)
        let still = if ends && stills_of.contains_key(&c.program) { still(stills_of[&c.program])? } else { 0 };
        if spec.last_still != 0 && ci + 1 == cells.len() {
            playback.push(py::byte(c.category())?);
            playback.push(0);
            playback.push(py::byte(spec.last_still)?);
            playback.push(0);
        } else {
            let category = if still != 0 { c.category() & !0x08 } else { c.category() }; // (a stop is not seamless)
            let command = if ends { command_of.get(&c.program).copied().unwrap_or(0) } else { 0 };
            playback.push(py::byte(category)?);
            playback.push(0);
            playback.push(py::byte(still)?);
            playback.push(py::byte(command)?);
        }
        playback.extend_from_slice(&nav::elapsed(c.e_ptm - c.s_ptm, frame)?);
        for x in [c.first_sector, c.first_ilvu_end, c.last_vobu_sector, c.last_sector] {
            playback.extend_from_slice(&py::u32_be(x)?);
        }
    }
    let mut position = Vec::new();
    for c in cells {
        position.extend_from_slice(&py::u16_be(c.vob_id)?);
        position.push(0);
        position.push(py::byte(c.cell_id)?);
    }
    let o = head.len() as i64;
    if !cells.is_empty() {
        let t = table.len() as i64;
        let m = program_map.len() as i64;
        py::put_u16(&mut head, 0xE4, o)?;
        py::put_u16(&mut head, 0xE6, o + t)?;
        py::put_u16(&mut head, 0xE8, o + t + m)?;
        py::put_u16(&mut head, 0xEA, o + t + m + playback.len() as i64)?;
    } else {
        // commands alone: no program map, no cells
        py::put_u16(&mut head, 0xE4, o)?;
        program_map.clear();
    }
    let mut out = head;
    out.extend(table);
    out.extend(program_map);
    out.extend(playback);
    out.extend(position);
    Ok(out)
}

/// A program chain of commands alone (no cells): dvdauthor's chapter menu
/// that links to the root.
fn empty_pgc(commands: &[[u8; 8]]) -> Result<Vec<u8>> {
    let mut out = vec![0u8; 0xEC];
    py::put_u16(&mut out, 0xE4, 0xEC)?;
    out.extend_from_slice(&py::u16_be(commands.len() as i64)?);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&py::u16_be(8 + 8 * commands.len() as i64 - 1)?);
    for c in commands {
        out.extend_from_slice(c);
    }
    Ok(out)
}

/// A program chain's time map: for each whole second t before the title
/// ends, the VOBU playing at frame t * 30 (25), its top bit set when the
/// next entry is in another cell or there is none.
fn time_map(written: &WrittenTitle, frame: f64) -> Result<Vec<u8>> {
    let fps = nominal(frame) as f64;
    let ticks: Vec<i64> = written.timeline.iter().map(|t| t.0).collect();
    let mut picks = Vec::new();
    let mut t = 1i64;
    while (t as f64 * fps * frame) < written.end as f64 {
        let k = py::bisect_right_f(&ticks, t as f64 * fps * frame, 0, ticks.len());
        if k == 0 {
            return uncaught("IndexError", "list index out of range");
        }
        picks.push(k - 1);
        t += 1;
    }
    let mut out = vec![1, 0];
    out.extend_from_slice(&py::u16_be(picks.len() as i64)?);
    for (k, &i) in picks.iter().enumerate() {
        let last = k + 1 == picks.len() || written.timeline[picks[k + 1]].2 != written.timeline[i].2;
        out.extend_from_slice(&py::u32_be(if last { 0x8000_0000 } else { 0 } | written.timeline[i].1)?);
    }
    Ok(out)
}

/// A table of a count, an end address and offsets to its parts (the head
/// ">HHI": count, 0, end).
fn table(offsets_from: usize, parts: &[Vec<u8>]) -> Result<Vec<u8>> {
    let n = parts.len();
    let mut body = Vec::new();
    let mut o = offsets_from + 4 * n;
    for p in parts {
        body.extend_from_slice(&py::u32_be(o as i64)?);
        o += p.len();
    }
    for p in parts {
        body.extend_from_slice(p);
    }
    let mut out = Vec::new();
    out.extend_from_slice(&py::u16_be(n as i64)?);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&py::u32_be((offsets_from + body.len()) as i64 - 1)?);
    out.extend(body);
    Ok(out)
}

pub(crate) fn pad(mut b: Vec<u8>) -> Vec<u8> {
    let n = b.len().div_ceil(SECTOR) * SECTOR;
    b.resize(n, 0);
    b
}

/// A title's stream: mapped from its file, its navigation packs to be
/// filled aside, unless it has packs of padding alone to drop, which takes
/// a copy in memory.
pub fn load(path: &str) -> Result<Loaded> {
    let mut buf = Buffer::map(path)?;
    if ps::has_padding(buf.base()) {
        buf = Buffer::Mem(ps::drop_padding(buf.base()));
    }
    let stream = ps::scan(buf.base())?;
    let vs = nav::vobus(&stream)?;
    Ok(Loaded { stream, vs, buf })
}

/// Angles must have the same VOBUs in time (the same GOPs) and length.
fn aligned(loaded: &[Loaded], at: &str) -> Result<()> {
    let first = &loaded[0];
    for (k, other) in loaded.iter().enumerate().skip(1) {
        let k = k + 1;
        let (fs, fv, os, ov) = (&first.stream, &first.vs, &other.stream, &other.vs);
        let starts: Vec<(i64, i64)> = fv.iter().zip(ov).map(|(a, b)| (a.s_ptm - fv[0].s_ptm, b.s_ptm - ov[0].s_ptm)).collect();
        let why;
        if fv.len() != ov.len() {
            why = format!("{} VOBUs in angle 1, {} in angle {k}", fv.len(), ov.len());
        } else if let Some((i, (a, b))) = starts.iter().enumerate().find(|(_, ab)| ab.0 != ab.1) {
            why = format!("VOBU {} starts {a} ticks into angle 1, {b} into angle {k}", i + 1);
        } else {
            let (fe, oe) = (fs.video_end().unwrap_or(0) - fv[0].s_ptm, os.video_end().unwrap_or(0) - ov[0].s_ptm);
            if fe != oe {
                why = format!("angle 1 is {fe} ticks long, angle {k} {oe}");
            } else {
                continue;
            }
        }
        return vts(format!("{at}: angle {k} differs from angle 1 in length or GOP layout ({why}; {} and {} pictures)",
                           fs.pictures.len(), os.pictures.len()));
    }
    Ok(())
}

/// An angle is switched to at the start of an interleaved unit: the
/// pictures there must not lean on the group before (an open GOP's leading
/// B-pictures); such a stream is refused.
fn clean_starts(at: &str, stream: &Stream, vs: &[Vobu], starts: &[usize]) -> Result<()> {
    let pictures = &stream.pictures;
    for &i in starts {
        let k = pictures.partition_point(|p| p.start < vs[i].start);
        if k >= pictures.len() || pictures[k].kind != 'I' {
            continue;
        }
        let head = &pictures[k];
        let mut leading = 0;
        for p in &pictures[k + 1..] {
            if p.kind != 'B' {
                break;
            }
            if p.order < head.order {
                leading += 1;
            }
        }
        if leading > 0 && head.closed != Some(true) {
            return vts(format!(
                "{at}: the group of pictures that starts an interleaved unit (VOBU {}) is open: {leading} \
                 B-pictures shown before its I-picture lean on the group before, which is another angle's after a \
                 switch. Encode the angles with closed groups (ffmpeg -flags +cgop) or without B-pictures",
                i + 1));
        }
    }
    Ok(())
}

/// Read a title's parts, place its chapters, lay its VOBUs on the disc
/// (interleaving the angle blocks) and fill their navigation packs:
/// (WrittenTitle, the next free sector, the next VOB id).
fn lay_title(number: i64, title: &Title, offset: i64, mut vob_id: i64) -> Result<(WrittenTitle, i64, i64)> {
    let parts: Vec<Part> = if title.parts.is_empty() {
        vec![title.stream.clone().map_or(Part::Nothing, Part::Stream)]
    } else {
        title.parts.clone()
    };
    if truthy(&title.stream) && !title.parts.is_empty() {
        return vts(format!("title {number}: give a stream or parts, not both"));
    }
    let mut loaded: Vec<Vec<Loaded>> = Vec::new();
    for (k, part) in parts.iter().enumerate() {
        let k = k + 1;
        match part {
            Part::Angles { streams, .. } => {
                if !(2..=9).contains(&streams.len()) {
                    return vts(format!("title {number}, part {k}: 2 to 9 angles"));
                }
                let mut angles = Vec::new();
                for p in streams {
                    angles.push(load(p)?);
                }
                aligned(&angles, &format!("title {number}, part {k}"))?;
                loaded.push(angles);
            }
            Part::Stream(p) => loaded.push(vec![load(p)?]),
            Part::Nothing => return vts(format!("title {number}, part {k}: a stream path or Angles")),
        }
    }
    let frame = loaded[0][0].stream.frame.unwrap();
    if loaded.iter().flatten().any(|a| a.stream.frame != Some(frame)) {
        return vts(format!("title {number}: its parts differ in frame rate"));
    }
    let fps = nominal(frame);

    // the chapters, on the title's own time line, each at the nearest VOBU start
    let mut part_start = Vec::new(); // tick at which each part begins
    let mut tick = 0;
    for part in &loaded {
        part_start.push(tick);
        tick += part[0].stream.end_required()? - part[0].vs[0].s_ptm;
    }
    let mut end = 0;
    for part in &loaded {
        end += part[0].stream.end_required()? - part[0].vs[0].s_ptm;
    }
    let mut starts = Vec::new();
    for (k, part) in loaded.iter().enumerate() {
        for (i, v) in part[0].vs.iter().enumerate() {
            starts.push((part_start[k] + v.s_ptm - part[0].vs[0].s_ptm, k, i));
        }
    }
    let mut chapter_at = std::collections::BTreeSet::from([(0usize, 0usize)]);
    for &t in &title.chapters {
        if t.f() < 0.0 {
            return vts(format!("a chapter at {t} s, before the start"));
        }
        let want = t.f() * fps as f64 * frame;
        let mut best: Option<(f64, usize, usize)> = None;
        for &(s, k, i) in &starts {
            let d = (s as f64 - want).abs();
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, k, i));
            }
        }
        let (_, k, i) = best.unwrap();
        chapter_at.insert((k, i));
    }
    let mut programs: Vec<i64> = Vec::new(); // entry cell of each chapter
    let mut cells: Vec<Cell> = Vec::new();
    let (mut timeline, mut vobu_sectors) = (Vec::new(), Vec::new());
    let mut ilvu_info: HashMap<(usize, usize), HashMap<usize, Ilvu>> = HashMap::new();
    let mut nsml_info: HashMap<(usize, usize), HashMap<usize, [i64; 9]>> = HashMap::new();
    let mut layouts: HashMap<(usize, usize), Vec<i64>> = HashMap::new();
    let first_vob = vob_id;
    let mut sector = offset;
    let mut jobs = Vec::new(); // (part, angle, VOB id) to fill
    let mut preceding: Vec<(usize, usize, usize)> = Vec::new();
    let is_angles = |k: usize| matches!(parts[k], Part::Angles { .. });
    for (k, part) in loaded.iter().enumerate() {
        let n_angles = part.len();
        let vs0 = &part[0].vs;
        let mut bounds: Vec<usize> = chapter_at.iter().filter(|c| c.0 == k).map(|c| c.1).collect();
        bounds.push(vs0.len());
        if bounds[0] != 0 {
            bounds.insert(0, 0);
        }
        for a in 0..n_angles {
            layouts.insert((k, a), vec![-1; vs0.len()]);
            ilvu_info.insert((k, a), HashMap::new());
            nsml_info.insert((k, a), HashMap::new());
        }
        for (seg, w) in bounds.windows(2).enumerate() {
            let seg = seg + 1;
            let (i0, i1) = (w[0], w[1]);
            if chapter_at.contains(&(k, i0)) {
                programs.push(cells.len() as i64 + 1);
            }
            if n_angles == 1 {
                let (st, vs) = (&part[0].stream, &part[0].vs);
                let lay = layouts.get_mut(&(k, 0)).unwrap();
                for i in i0..i1 {
                    lay[i] = sector;
                    timeline.push((part_start[k] + vs[i].s_ptm - vs[0].s_ptm, sector, cells.len() as i64 + 1));
                    vobu_sectors.push(sector);
                    preceding.push((k, 0, i));
                    sector += (vs[i].end - vs[i].start + 1) as i64;
                }
                let e = if i1 < vs.len() { vs[i1].s_ptm } else { st.end_required()? };
                let last = i1 - 1;
                cells.push(Cell {
                    number: cells.len() as i64 + 1,
                    vob_id,
                    cell_id: seg as i64,
                    first_vobu: i0,
                    last_vobu: last,
                    first_sector: lay[i0],
                    first_ilvu_end: 0,
                    last_vobu_sector: lay[last],
                    last_sector: lay[last] + (vs[last].end - vs[last].start) as i64,
                    s_ptm: vs[i0].s_ptm,
                    e_ptm: e,
                    program: programs.len() as i64,
                    angle: 0,
                    angles: 0,
                    stc_discontinuity: seg == 1,
                    seamless: seg > 1,
                    interleaved: false,
                    seamless_angle: false,
                    last_of_program: true,
                    segment: (k, seg),
                });
            } else {
                let Part::Angles { seamless, ilvu_vobus, .. } = &parts[k] else { unreachable!() };
                let seamless = *seamless;
                let unit = match ilvu_vobus {
                    Some(u) => *u,
                    None => {
                        // as many VOBUs as make a second
                        let span = if i1 - i0 > 1 { vs0[i0 + 1].s_ptm - vs0[i0].s_ptm } else { 90000 };
                        1.max(-py::floordiv(-90000, span)?)
                    }
                };
                if unit < 1 {
                    return vts("an interleaved unit holds at least one VOBU");
                }
                let unit = unit as usize;
                let groups: Vec<(usize, usize)> = (i0..i1).step_by(unit).map(|g| (g, (g + unit).min(i1))).collect();
                let group_starts: Vec<usize> = groups[1..].iter().map(|g| g.0).collect();
                for a in 0..n_angles {
                    clean_starts(&format!("title {number}, part {}, angle {}", k + 1, a + 1), &part[a].stream,
                                 &part[a].vs, &group_starts)?;
                }
                // the three VOBUs before the block: PREU (the first of them
                // Unit_Start, the last Unit_End), when they are not interleaved
                let before: Vec<(usize, usize, usize)> = preceding[preceding.len().saturating_sub(3)..]
                    .iter().filter(|p| !is_angles(p.0)).copied().collect();
                for (n, &(pk, pa, pi)) in before.iter().enumerate() {
                    let flags = 0x8000 | (if n == 0 { 0x2000 } else { 0 }) | (if n == before.len() - 1 { 0x1000 } else { 0 });
                    ilvu_info.get_mut(&(pk, pa)).unwrap().insert(pi, (flags, 0, 0, 0, [(0, 0); 9]));
                }
                // lay the units out, angle by angle within each group
                let mut unit_start: HashMap<(usize, usize), i64> = HashMap::new();
                let mut unit_size: HashMap<(usize, usize), i64> = HashMap::new();
                for (g, &(r0, r1)) in groups.iter().enumerate() {
                    for (a, angle) in part.iter().enumerate() {
                        let vs = &angle.vs;
                        unit_start.insert((a, g), sector);
                        for i in r0..r1 {
                            layouts.get_mut(&(k, a)).unwrap()[i] = sector;
                            vobu_sectors.push(sector);
                            if a == 0 {
                                timeline.push((part_start[k] + vs[i].s_ptm - vs[0].s_ptm, sector, cells.len() as i64 + 1));
                            }
                            preceding.push((k, a, i));
                            sector += (vs[i].end - vs[i].start + 1) as i64;
                        }
                        unit_size.insert((a, g), sector - unit_start[&(a, g)]);
                    }
                }
                for a in 0..n_angles {
                    let vs = &part[a].vs;
                    let lay = layouts[&(k, a)].clone();
                    for (g, &(r0, r1)) in groups.iter().enumerate() {
                        let unit_end = unit_start[&(a, g)] + unit_size[&(a, g)] - 1;
                        let last_group = g + 1 == groups.len();
                        for i in r0..r1 {
                            let flags = 0x4000 | (if i == r0 { 0x2000 } else { 0 }) | (if i == r1 - 1 { 0x1000 } else { 0 });
                            let (nxt_sa, nxt_sz) = if last_group {
                                (0xFFFF_FFFF, 0xFFFF)
                            } else {
                                (unit_start[&(a, g + 1)] - lay[i], unit_size[&(a, g + 1)])
                            };
                            // a seamless block says where every angle's next
                            // unit is (SML_AGLI) and leaves NSML_AGLI empty; a
                            // block switched with a break, the other way round
                            let mut agli = [(0i64, 0i64); 9];
                            for (b, x) in agli.iter_mut().enumerate() {
                                if b >= n_angles || !seamless {
                                    *x = (0, 0);
                                } else if last_group {
                                    *x = (0x7FFF_FFFF, 0);
                                } else {
                                    *x = (unit_start[&(b, g + 1)] - lay[i], unit_size[&(b, g + 1)]);
                                }
                            }
                            ilvu_info.get_mut(&(k, a)).unwrap().insert(i, (flags, unit_end - lay[i], nxt_sa, nxt_sz, agli));
                            let mut nsml = [0i64; 9];
                            for (b, x) in nsml.iter_mut().enumerate() {
                                if b < n_angles && !seamless {
                                    let d = layouts[&(k, b)][i] - lay[i];
                                    *x = if d >= 0 { d } else { 0x8000_0000 | -d };
                                }
                            }
                            nsml_info.get_mut(&(k, a)).unwrap().insert(i, nsml);
                        }
                    }
                    let st = &part[a].stream;
                    let e = if i1 < vs.len() { vs[i1].s_ptm } else { st.end_required()? };
                    let first_end = unit_start[&(a, 0)] + unit_size[&(a, 0)] - 1;
                    let last = i1 - 1;
                    cells.push(Cell {
                        number: cells.len() as i64 + 1,
                        vob_id: vob_id + a as i64,
                        cell_id: seg as i64,
                        first_vobu: i0,
                        last_vobu: last,
                        first_sector: lay[i0],
                        first_ilvu_end: first_end,
                        last_vobu_sector: lay[last],
                        last_sector: lay[last] + (vs[last].end - vs[last].start) as i64,
                        s_ptm: vs[i0].s_ptm,
                        e_ptm: e,
                        program: programs.len() as i64,
                        angle: a as i64 + 1,
                        angles: n_angles as i64,
                        stc_discontinuity: seg == 1,
                        seamless: seamless && seg > 1,
                        interleaved: true,
                        seamless_angle: seamless,
                        last_of_program: true,
                        segment: (k, seg),
                    });
                }
            }
        }
        for a in 0..n_angles {
            jobs.push((k, a, vob_id + a as i64));
        }
        vob_id += n_angles as i64;
    }
    let highlights = title_buttons(number, title, &loaded, &part_start)?;
    // fill every VOB now that every sector, and every flag of the VOBUs
    // before an angle block, is known
    let mut chunks = Vec::new();
    for &(k, a, vid) in &jobs {
        let vob_cells: Vec<CellRef> = cells.iter().filter(|c| c.vob_id == vid)
            .map(|c| (vid, c.cell_id, c.first_vobu, c.last_vobu)).collect();
        let lay = &layouts[&(k, a)];
        let part = &mut loaded[k][a];
        nav::fill(&mut part.buf, &vob_cells, 0, 0, &part.stream, Some(lay), &ilvu_info[&(k, a)], &nsml_info[&(k, a)], None,
                  highlights.get(&(k, a)))?;
        if loaded[k].len() == 1 {
            chunks.push((lay[0], (k, a), 0, loaded[k][a].buf.len()));
        } else {
            for (i, v) in loaded[k][a].vs.iter().enumerate() {
                chunks.push((lay[i], (k, a), v.start * SECTOR, (v.end + 1) * SECTOR));
            }
        }
    }
    // a chapter's last cells: those of its last stretch (every angle of it)
    let mut last: HashMap<i64, (usize, usize)> = HashMap::new();
    for c in &cells {
        let e = last.entry(c.program).or_insert((0, 0));
        *e = (*e).max(c.segment);
    }
    for c in cells.iter_mut() {
        c.last_of_program = c.segment == last[&c.program];
    }
    let angles = loaded.iter().map(|p| p.len()).max().unwrap();
    let w = WrittenTitle {
        number,
        vob_id: first_vob,
        sectors: sector - offset,
        first_sector: offset,
        cells,
        programs,
        angles,
        chunks,
        timeline,
        end,
        vobu_sectors,
        parts: loaded,
        uops: 0,
    };
    Ok((w, sector, vob_id))
}

/// int(round(x * 90000)) of an int or a float
fn ticks(x: Num) -> i64 {
    match x {
        Num::Int(i) => i * 90000,
        Num::Float(f) => py::round(f * 90000.0),
    }
}

/// A title's pre commands: with buttons, first the first button
/// highlighted (SetHL_BTNN 1), as dvdauthor writes it for a title with
/// buttons.
fn title_pre(title: &Title) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if !title.buttons.is_empty() {
        out.push(vec![0x56, 0, 0, 0, 0x04, 0, 0, 0]);
    }
    // (they stand one line further on, and the lines they go to as well)
    let by = out.len() as u8;
    out.extend(title.pre.iter().map(|c| vm::moved(c, by)));
    out
}

type Highlights = HashMap<(usize, usize), HashMap<usize, Vec<u8>>>;

/// The HLI of the title's buttons: {(part, angle): {VOBU: HLI}}, in the
/// VOBUs that play during each stretch (every angle's), shown from the
/// stretch's start to its end in the VOB's time; where two stretches meet
/// inside a VOBU, it carries the one that covers more of it.
fn title_buttons(number: i64, title: &Title, loaded: &[Vec<Loaded>], part_start: &[i64]) -> Result<Highlights> {
    if title.buttons.is_empty() {
        return Ok(HashMap::new());
    }
    let Some((width, height, _, _)) = loaded[0][0].stream.sequence else {
        return uncaught("TypeError", "'NoneType' object is not subscriptable");
    };
    let mut stretches: Vec<(i64, Option<i64>, &TitleButtons, String)> = Vec::new();
    for (n, tb) in title.buttons.iter().enumerate() {
        let what = format!("title {number}, buttons {}", n + 1);
        menus_::check_title_buttons(tb, width as i64, height as i64, &what)?;
        stretches.push((ticks(tb.start), tb.end.map(ticks), tb, what));
    }
    stretches.sort_by_key(|x| x.0);
    for w in stretches.windows(2) {
        if w[0].1.is_none_or(|e1| e1 > w[1].0) {
            return vts(format!("{} and {} overlap in time", w[0].3, w[1].3));
        }
    }
    let mut out: Highlights = HashMap::new();
    let (mut touched, mut used) = (vec![false; stretches.len()], vec![false; stretches.len()]);
    for (k, part) in loaded.iter().enumerate() {
        for (a, angle) in part.iter().enumerate() {
            let vs = &angle.vs;
            let (base, vob_end) = (vs[0].s_ptm, vs.last().unwrap().e_ptm);
            let mut table = HashMap::new();
            for (i, v) in vs.iter().enumerate() {
                let t0 = part_start[k] + v.s_ptm - base;
                let t1 = part_start[k] + v.e_ptm - base;
                // (two stretches in a VOBU: the one covering more of it, the
                // later on a tie; a VOBU carries one set of buttons)
                let mut best: Option<(i64, usize)> = None;
                for (n, (s, e, _, _)) in stretches.iter().enumerate() {
                    let cover = t1.min(e.unwrap_or(t1)) - t0.max(*s);
                    if cover > 0 {
                        touched[n] = true;
                        if best.is_none_or(|b| cover >= b.0) {
                            best = Some((cover, n));
                        }
                    }
                }
                let Some((_, n)) = best else { continue };
                let (s, e, tb, _) = &stretches[n];
                let he = match e {
                    None => 0xFFFF_FFFF,
                    Some(e) => (base + e - part_start[k]).min(vob_end),
                };
                table.insert(i, tb.hli(base + (s - part_start[k]).max(0), he)?);
                used[n] = true;
            }
            out.insert((k, a), table);
        }
    }
    for (n, (_, _, _, what)) in stretches.iter().enumerate() {
        if !touched[n] {
            return vts(format!("{what} start after the title ends"));
        }
        if !used[n] {
            return vts(format!("{what} are shown for less of each VOBU they fall in than the buttons \
                                beside them: a VOBU carries one set of buttons"));
        }
    }
    Ok(out)
}

/// What a menu's stream gets before its navigation packs are filled: a
/// subpicture unit after the first navigation pack, or a 16:9 menu's
/// (wide, letterboxed) pair.
enum Extra {
    Nothing,
    One(Vec<u8>),
    Two(Vec<u8>, Vec<u8>),
}

/// Read a menu's stream, place its cells and fill its navigation packs.
fn prepare(number: i64, vob_id: i64, path: &str, cell_times: &[Num], offset: i64, extra: Extra, hli: Option<Vec<u8>>)
    -> Result<WrittenTitle> {
    let mut vob = ps::drop_padding(&mapped::read(path)?);
    if !matches!(extra, Extra::Nothing) {
        let stream = ps::scan(&vob)?;
        let pts = nav::vobus(&stream)?[0].s_ptm;
        match extra {
            Extra::Two(wide, letterboxed) => {
                // (wide, letterboxed): 0x20 after the nav pack, then 0x21
                let before = vob.len();
                vob = spu::insert(&vob, &wide, pts, 0x20, 0)?;
                let after = (vob.len() - before) / SECTOR;
                vob = spu::insert(&vob, &letterboxed, pts, 0x21, after)?;
            }
            Extra::One(unit) => vob = spu::insert(&vob, &unit, pts, 0x20, 0)?,
            Extra::Nothing => {}
        }
    }
    let stream = ps::scan(&vob)?;
    let vs = nav::vobus(&stream)?;
    let starts = cell_starts(&vs, stream.frame.unwrap_or(f64::NAN), cell_times)?;
    let mut bounds = starts.clone();
    bounds.push(vs.len());
    let mut cells = Vec::new();
    for (c, w) in bounds.windows(2).enumerate() {
        let c = c + 1;
        let (a, b) = (w[0], w[1]);
        let end = if b < vs.len() { vs[b].s_ptm } else { stream.end_required()? }; // (the sound may outlast the picture)
        cells.push(Cell {
            number: c as i64,
            vob_id,
            cell_id: c as i64,
            first_vobu: a,
            last_vobu: b - 1,
            first_sector: offset + vs[a].start as i64,
            first_ilvu_end: 0,
            last_vobu_sector: offset + vs[b - 1].start as i64,
            last_sector: offset + vs[b - 1].end as i64,
            s_ptm: vs[a].s_ptm,
            e_ptm: end,
            program: 1,
            angle: 0,
            angles: 0,
            stc_discontinuity: c == 1,
            seamless: c > 1,
            interleaved: false,
            seamless_angle: false,
            last_of_program: c == starts.len(),
            segment: (0, 1),
        });
    }
    let refs: Vec<CellRef> = cells.iter().map(|c| (vob_id, c.cell_id, c.first_vobu, c.last_vobu)).collect();
    let mut buf = Buffer::Mem(vob);
    let none = HashMap::new();
    nav::fill(&mut buf, &refs, offset, 0, &stream, None, &none, &HashMap::new(),
              hli.as_deref().map(|h| (vob_id, h)), None)?;
    let s0 = vs[0].s_ptm;
    let mut timeline = Vec::new();
    for c in &cells {
        for v in &vs[c.first_vobu..=c.last_vobu] {
            timeline.push((v.s_ptm - s0, offset + v.start as i64, c.number));
        }
    }
    let end = vs.last().unwrap().e_ptm - s0;
    let vobu_sectors = vs.iter().map(|v| offset + v.start as i64).collect();
    Ok(WrittenTitle {
        number,
        vob_id,
        sectors: stream.sectors as i64,
        first_sector: offset,
        cells,
        programs: vec![1],
        angles: 1,
        chunks: vec![],
        timeline,
        end,
        vobu_sectors,
        parts: vec![vec![Loaded { stream, vs, buf }]],
        uops: 0,
    })
}

type Attributes = ([u8; 2], usize, Vec<u8>, usize, Vec<u8>, Vec<u8>);

/// (video attr, audio count, audio attrs, subpicture count, subpicture
/// attrs, sub-streams) of the VOBs: the picture the same in every one, the
/// sound and subpicture streams those of the VOB with the most, of which
/// every other VOB has the first ones.
#[allow(clippy::too_many_arguments)]
fn attributes(written: &[&WrittenTitle], audio: &[&[Audio]], subpictures: &[&[Subpicture]], pan_scan: bool,
              letterbox: bool, what: &str, captions: (bool, bool)) -> Result<Attributes> {
    let first = written[0].stream();
    let video = video_attributes(first, pan_scan, letterbox, captions)?;
    let mut audios = Vec::new();
    for (w, a) in written.iter().zip(audio) {
        audios.push(audio_attributes(w.stream(), a)?);
    }
    let mut sps = Vec::new();
    for (w, sp) in written.iter().zip(subpictures) {
        sps.push(subpicture_attributes(w.stream(), sp)?);
    }
    // (max(): the first of the largest)
    let mut ai = 0;
    for (k, a) in audios.iter().enumerate() {
        if a.0 > audios[ai].0 {
            ai = k;
        }
    }
    let mut si = 0;
    for (k, s) in sps.iter().enumerate() {
        if s.0 > sps[si].0 {
            si = k;
        }
    }
    let (audio_count, audio_bytes) = audios[ai].clone();
    let (sp_count, sp_bytes, subs) = sps[si].clone();
    for k in 1..written.len() {
        let w = written[k];
        let (n, a) = &audios[k];
        let (m, sp, _) = &sps[k];
        let same = w.stream().frame == first.frame
            && video_attributes(w.stream(), pan_scan, letterbox, captions)? == video
            && a[..8 * n] == audio_bytes[..8 * n]
            && sp[..6 * m] == sp_bytes[..6 * m];
        if !same {
            return vts(format!("{what} {} differs in its streams from {what} 1 (one titleset, one set of attributes)", w.number));
        }
    }
    Ok((video, audio_count, audio_bytes, sp_count, sp_bytes, subs))
}

/// The VOBs and tables of a menu domain (a titleset's, or the VMG's with
/// `vmgm`), as menu_domain returns them.
pub struct MenuDomain {
    pub written: Vec<WrittenTitle>,
    pub pgci_ut: Vec<u8>,
    pub c_adt: Vec<u8>,
    pub admap: Vec<u8>,
    pub attributes: Vec<u8>,
}

impl MenuDomain {
    pub fn sectors(&self) -> i64 {
        self.written.iter().map(|w| w.sectors).sum()
    }

    /// The menus' VOBs, one after the other.
    pub fn vob(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for w in &self.written {
            if let Some(p) = w.parts.first() {
                out.extend_from_slice(p[0].buf.base());
            }
        }
        out
    }
}

/// The VOBs and tables of a menu domain: the written menus (with their
/// bytes), VTSM/VMGM_PGCI_UT, C_ADT, VOBU_ADMAP and the attributes. `frame`
/// and `video` stand in when no menu has a stream. From dvdauthor's output:
/// a domain always has its main menu, the root (the title menu in the
/// VMG): when no menu is marked so, the first menu becomes it, and the key
/// it was marked for gets a program chain of its own that links to the
/// first menu; a titleset without a PTT menu gets one that links to the
/// first menu too.
#[allow(clippy::too_many_arguments)]
pub fn menu_domain(menus: &[Menu], language: &Option<String>, mut offset: i64, pan_scan: bool, letterbox: bool,
                   frame_in: Option<f64>, video: Option<[u8; 2]>, vmgm: bool) -> Result<MenuDomain> {
    let lang_ = lang(language)?;
    let main = if vmgm { "title" } else { "root" };
    let mut entries: Vec<Option<String>> = menus.iter().map(|m| m.entry.clone()).collect();
    let mut displaced: Option<Option<String>> = None;
    if !menus.is_empty() && !entries.iter().any(|e| e.as_deref() == Some(main)) {
        displaced = Some(entries[0].replace(main.to_string()));
    }
    let mut written: Vec<WrittenTitle> = Vec::new();
    let mut letterboxed = false; // a 16:9 menu with buttons carries a letterbox stream
    for (n, m) in menus.iter().enumerate() {
        let n = n as i64 + 1;
        if m.up.int().is_none_or(|u| !(0..=menus.len() as i64).contains(&u)) {
            return vts(format!("menu {n}: up {}: the domain has {} menus", m.up.repr(), menus.len()));
        }
        let Some(path) = &m.stream else {
            menus_::check(m, 1 << 12, 1 << 12)?;
            written.push(WrittenTitle {
                number: n, vob_id: 0, sectors: 0, first_sector: offset, cells: vec![], programs: vec![], angles: 1,
                chunks: vec![], timeline: vec![], end: 0, vobu_sectors: vec![], parts: vec![], uops: 0,
            });
            continue;
        };
        let (extra, hli);
        if !m.buttons.is_empty() {
            let probe = ps::scan(&ps::drop_padding(&mapped::read(path)?))?;
            let Some((width, height, aspect, _)) = probe.sequence else {
                return vts(format!("menu {n}: the video has no sequence header"));
            };
            let (width, height) = (width as i64, height as i64);
            menus_::check(m, width, height)?;
            let unit = menus_::unit(m, width, height, false)?;
            let s_ptm = nav::vobus(&probe)?[0].s_ptm;
            // (opted out: 0.4.2's one normal group)
            let kinds = if m.letterbox_buttons.truthy() { menus_::groups(aspect == 3, letterbox, pan_scan) } else { vec![] };
            hli = Some(menus_::hli(m, s_ptm, &kinds, height)?);
            if kinds.contains(&menus_::GROUP_LETTERBOX) {
                // (the wide overlay first, as sub-stream 0x20, then the
                // letterboxed one, 0x21)
                extra = Extra::Two(unit, menus_::unit(m, width, height, true)?);
                letterboxed = true;
            } else {
                extra = Extra::One(unit);
            }
        } else {
            menus_::check(m, 1 << 12, 1 << 12)?;
            (extra, hli) = (Extra::Nothing, None);
        }
        let w = prepare(n, n, path, &m.cells, offset, extra, hli)?;
        offset += w.sectors;
        written.push(w);
    }
    let kinds: Vec<&str> = entries.iter().filter_map(|e| e.as_deref()).filter(|e| !e.is_empty()).collect();
    if (1..kinds.len()).any(|k| kinds[..k].contains(&kinds[k])) {
        return vts("two menus answer the same key");
    }
    let with_vob: Vec<&WrittenTitle> = written.iter().filter(|w| w.stream_opt().is_some()).collect();
    let (frame, video_attr, audio_count, audio_bytes, mut sp_count, sp_bytes, mut subs);
    if !with_vob.is_empty() {
        frame = with_vob[0].stream().frame.unwrap_or(f64::NAN);
        let none_a: Vec<&[Audio]> = vec![&[]; with_vob.len()];
        let none_s: Vec<&[Subpicture]> = vec![&[]; with_vob.len()];
        (video_attr, audio_count, audio_bytes, sp_count, sp_bytes, subs) =
            attributes(&with_vob, &none_a, &none_s, pan_scan, letterbox, "menu", (false, false))?;
        if letterboxed {
            // the letterbox stream is named in the wide stream's entry, not
            // counted as a stream of its own (dvdauthor's menu attributes
            // count one subpicture stream)
            subs.retain(|&k| k != 0x21);
            sp_count = subs.len();
        }
    } else {
        let (Some(f), Some(v)) = (frame_in, video) else {
            return vts("menus without streams: the frame rate and video attributes are needed");
        };
        (frame, video_attr, audio_count, audio_bytes, sp_count, sp_bytes, subs) = (f, v, 0, vec![0; 64], 0, vec![0; 192], vec![]);
    }
    let mut pgcs = Vec::new();
    let mut cats: Vec<i64> = Vec::new();
    let exit = vec![EXIT.to_vec()];
    for ((m, w), entry) in menus.iter().zip(&written).zip(&entries) {
        let cat = match entry.as_deref() {
            Some(e) if !e.is_empty() => (0x80 | menus_::entry_type(e)) << 24,
            _ => 0,
        };
        let colours = menus_::palette(m)?;
        let spec = PgcSpec {
            pre: &m.pre,
            post: if m.post.is_empty() { &exit } else { &m.post },
            cell_commands: &[],
            palette: &colours,
            stills: &[],
            uops: m.uops,
            links: (0, 0, m.up.int().unwrap()),
            title: false,
            last_still: if w.cells.is_empty() { 0 } else { menus_::still_time(m)? },
            // (each program chain names its own streams: a menu opted out of
            // the letterbox buttons keeps 0.4.2's entry)
            letterbox_sub: if letterboxed && m.letterbox_buttons.truthy() { Some(1) } else { None },
        };
        pgcs.push(pgc(&spec, w, frame, &subs, video_attr)?);
        cats.push(cat);
    }
    let mut flags = 0;
    for k in &kinds {
        flags |= menus_::entry_flag(k);
    }
    let mut pads: Vec<String> = Vec::new();
    if let Some(Some(d)) = &displaced {
        if d != "ptt" {
            pads.push(d.clone()); // (served by the root menu, which was it)
        }
    }
    if !vmgm && !kinds.contains(&"ptt") {
        pads.push("ptt".into());
    }
    for kind in &pads {
        // (LinkPGCN 1: dvdauthor links these to the first menu, whichever it
        // is, not to the root menu when that comes later)
        pgcs.push(empty_pgc(&[[0x20, 4, 0, 0, 0, 0, 0, 1]])?);
        cats.push((0x80 | menus_::entry_type(kind)) << 24);
        flags |= menus_::entry_flag(kind);
    }
    let mut lu = Vec::new();
    lu.extend_from_slice(&py::u16_be(pgcs.len() as i64)?);
    lu.extend_from_slice(&[0; 6]);
    let mut o = 8 + 8 * pgcs.len() as i64;
    for (cat, p) in cats.iter().zip(&pgcs) {
        lu.extend_from_slice(&py::u32_be(*cat)?);
        lu.extend_from_slice(&py::u32_be(o)?);
        o += p.len() as i64;
    }
    lu[4..8].copy_from_slice(&py::u32_be(o - 1)?);
    for p in &pgcs {
        lu.extend_from_slice(p);
    }
    let mut pgci_ut = Vec::new();
    pgci_ut.extend_from_slice(&[0, 1, 0, 0]);
    pgci_ut.extend_from_slice(&py::u32_be(8 + 8 + lu.len() as i64 - 1)?);
    pgci_ut.extend_from_slice(&lang_);
    pgci_ut.push(0);
    pgci_ut.push(py::byte(flags)?);
    pgci_ut.extend_from_slice(&py::u32_be(16)?);
    pgci_ut.extend(lu);
    let (c_adt, admap) = address_tables(&with_vob)?;
    let mut attrs = vec![0u8; 0x100];
    attrs[0..2].copy_from_slice(&video_attr);
    py::put_u16(&mut attrs, 2, audio_count as i64)?;
    attrs[4..0x44].copy_from_slice(&audio_bytes);
    py::put_u16(&mut attrs, 0x54, sp_count as i64)?;
    attrs[0x56..0x5C].copy_from_slice(&sp_bytes[..6]);
    drop(with_vob);
    Ok(MenuDomain { written, pgci_ut, c_adt, admap, attributes: attrs })
}

/// VTS_C_ADT (the cells by VOB and cell number, the VOBs counted) and
/// VTS_VOBU_ADMAP (every VOBU's sector, in order).
fn address_tables(written: &[&WrittenTitle]) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut cells: Vec<&Cell> = written.iter().flat_map(|w| &w.cells).collect();
    cells.sort_by_key(|c| (c.vob_id, c.cell_id));
    let mut vobs: Vec<i64> = cells.iter().map(|c| c.vob_id).collect();
    vobs.dedup();
    let mut c_adt = Vec::new();
    c_adt.extend_from_slice(&py::u16_be(vobs.len() as i64)?);
    c_adt.extend_from_slice(&[0, 0]);
    c_adt.extend_from_slice(&py::u32_be(8 + 12 * cells.len() as i64 - 1)?);
    for c in &cells {
        c_adt.extend_from_slice(&py::u16_be(c.vob_id)?);
        c_adt.push(py::byte(c.cell_id)?);
        c_adt.push(0);
        c_adt.extend_from_slice(&py::u32_be(c.first_sector)?);
        c_adt.extend_from_slice(&py::u32_be(c.last_sector)?);
    }
    let mut sectors: Vec<i64> = written.iter().flat_map(|w| w.vobu_sectors.iter().copied()).collect();
    sectors.sort();
    let mut admap = Vec::with_capacity(4 + 4 * sectors.len());
    admap.extend_from_slice(&py::u32_be(4 + 4 * sectors.len() as i64 - 1)?);
    for s in sectors {
        admap.extend_from_slice(&py::u32_be(s)?);
    }
    Ok((c_adt, admap))
}

/// Write titleset `vts` (1..99) into `folder` (a VIDEO_TS folder): the
/// title VOBs, the menu VOB if there are menus, VTS_nn_0.IFO and
/// VTS_nn_0.BUP. `language` is the menus' language unit. `pan_scan` and
/// `letterbox` say whether a player may show a 16:9 picture that way on a
/// 4:3 set; `captions` whether the titles' video carries line-21 closed
/// captions in field 1 and in field 2.
#[allow(clippy::too_many_arguments)]
pub fn write(folder: &str, vts_: i64, titles: &[Title], menus: &[Menu], language: &Option<String>, pan_scan: bool,
             letterbox: bool, captions: (bool, bool)) -> Result<Titleset> {
    if !(1..=99).contains(&vts_) {
        return vts(format!("titleset {vts_}: titlesets are numbered 1 to 99"));
    }
    if titles.is_empty() || titles.len() > 99 {
        return vts("a titleset holds 1 to 99 titles");
    }
    let mut written = Vec::new();
    let (mut offset, mut vob_id) = (0, 1);
    for (n, title) in titles.iter().enumerate() {
        let (w, o, v) = lay_title(n as i64 + 1, title, offset, vob_id)?;
        written.push(w);
        offset = o;
        vob_id = v;
    }
    write_written(folder, vts_, titles, written, menus, language, pan_scan, letterbox, captions)
}

#[allow(clippy::too_many_arguments)]
fn write_written(folder: &str, vts_: i64, titles: &[Title], mut written: Vec<WrittenTitle>, menus: &[Menu],
                 language: &Option<String>, pan_scan: bool, letterbox: bool, captions: (bool, bool)) -> Result<Titleset> {
    let frame = written[0].stream().frame.unwrap();
    let refs: Vec<&WrittenTitle> = written.iter().collect();
    let audio: Vec<&[Audio]> = titles.iter().map(|t| &t.audio[..]).collect();
    let subpics: Vec<&[Subpicture]> = titles.iter().map(|t| &t.subpictures[..]).collect();
    let (video, audio_count, audio, sp_count, subpictures, _) =
        attributes(&refs, &audio, &subpics, pan_scan, letterbox, "title", captions)?;
    drop(refs);
    let domain = if menus.is_empty() {
        None
    } else {
        // (menus of commands alone take the titles' picture format)
        Some(menu_domain(menus, language, 0, pan_scan, letterbox, Some(frame), Some(video), false)?)
    };
    let menu_attributes = domain.as_ref().map_or(vec![0u8; 0x100], |d| d.attributes.clone());
    let menu_sectors = domain.as_ref().map_or(0, |d| d.sectors());

    // the tables
    let mut ptt_parts = Vec::new();
    for w in &written {
        let mut p = Vec::new();
        for k in 1..=w.programs.len() as i64 {
            p.extend_from_slice(&py::u16_be(w.number)?);
            p.extend_from_slice(&py::u16_be(k)?);
        }
        ptt_parts.push(p);
    }
    let ptt = table(8, &ptt_parts)?;
    for (n, t) in titles.iter().enumerate() {
        for (name, value) in [("next_pgc", t.next_pgc), ("prev_pgc", t.prev_pgc), ("up_pgc", t.up_pgc)] {
            if !(0..=titles.len() as i64).contains(&value) {
                return vts(format!("title {}: {name} {value}: the titleset has {} program chains", n + 1, titles.len()));
            }
        }
    }
    let mut pgcs = Vec::new();
    for (t, w) in titles.iter().zip(&written) {
        let mut subs: Vec<u8> = w.stream().subpictures.iter().map(|s| s.0).collect();
        subs.sort();
        let pre = title_pre(t);
        let spec = PgcSpec {
            pre: &pre,
            post: &t.post,
            cell_commands: &t.cell_commands,
            palette: &t.palette,
            stills: &t.stills,
            uops: t.uops,
            links: (t.next_pgc, t.prev_pgc, t.up_pgc),
            title: true,
            last_still: 0,
            letterbox_sub: None,
        };
        pgcs.push(pgc(&spec, w, frame, &subs, video)?);
    }
    let mut pgci = Vec::new();
    pgci.extend_from_slice(&py::u16_be(pgcs.len() as i64)?);
    pgci.extend_from_slice(&[0; 6]);
    let mut o = 8 + 8 * pgcs.len() as i64;
    for (w, p) in written.iter().zip(&pgcs) {
        pgci.extend_from_slice(&py::u32_be(0x8000_0000 | w.number << 24)?);
        pgci.extend_from_slice(&py::u32_be(o)?);
        o += p.len() as i64;
    }
    pgci[4..8].copy_from_slice(&py::u32_be(o - 1)?);
    for p in &pgcs {
        pgci.extend_from_slice(p);
    }
    let mut maps = Vec::new();
    for w in &written {
        maps.push(time_map(w, frame)?);
    }
    let tmapt = table(8, &maps)?;
    let (c_adt, admap) = address_tables(&written.iter().collect::<Vec<_>>())?;

    let mut order: Vec<(&str, Vec<u8>)> = vec![("ptt", ptt), ("pgci", pgci)];
    if let Some(d) = &domain {
        order.push(("vtsm_pgci_ut", d.pgci_ut.clone()));
    }
    order.push(("tmapt", tmapt));
    if let Some(d) = &domain {
        order.push(("vtsm_c_adt", d.c_adt.clone()));
        order.push(("vtsm_admap", d.admap.clone()));
    }
    order.push(("c_adt", c_adt));
    order.push(("admap", admap));
    let mut tables = Vec::new();
    let mut sectors = 1i64;
    let mut pointers: BTreeMap<&str, i64> = BTreeMap::new();
    for (name, t) in order {
        let t = pad(t);
        pointers.insert(name, sectors);
        sectors += (t.len() / SECTOR) as i64;
        tables.push(t);
    }
    let get = |k: &str| pointers.get(k).copied().unwrap_or(0);
    let last = written.last().unwrap();
    let vob_sectors = last.first_sector + last.sectors;
    let mut mat = vec![0u8; SECTOR];
    mat[..12].copy_from_slice(b"DVDVIDEO-VTS");
    py::put_u32(&mut mat, 0x0C, 2 * sectors + menu_sectors + vob_sectors - 1)?;
    py::put_u32(&mut mat, 0x1C, sectors - 1)?;
    py::put_u16(&mut mat, 0x20, 0x0011)?;
    py::put_u32(&mut mat, 0x80, 0x7FF)?;
    py::put_u32(&mut mat, 0xC0, if domain.is_some() { sectors } else { 0 })?;
    py::put_u32(&mut mat, 0xC4, sectors + menu_sectors)?;
    for (k, x) in [get("ptt"), get("pgci"), get("vtsm_pgci_ut"), get("tmapt"), get("vtsm_c_adt"), get("vtsm_admap"),
                   get("c_adt"), get("admap")].iter().enumerate() {
        py::put_u32(&mut mat, 0xC8 + 4 * k, *x)?;
    }
    mat[0x100..0x200].copy_from_slice(&menu_attributes);
    mat[0x200..0x202].copy_from_slice(&video);
    py::put_u16(&mut mat, 0x202, audio_count as i64)?;
    mat[0x204..0x244].copy_from_slice(&audio);
    py::put_u16(&mut mat, 0x254, sp_count as i64)?;
    mat[0x256..0x316].copy_from_slice(&subpictures);
    let mut ifo = mat;
    for t in &tables {
        ifo.extend_from_slice(t);
    }

    std::fs::create_dir_all(folder).map_err(|e| os_error(&e, folder))?;
    let mut files = Vec::new();
    for name in [format!("VTS_{vts_:02}_0.IFO"), format!("VTS_{vts_:02}_0.BUP")] {
        let path = Path::new(folder).join(&name);
        std::fs::write(&path, &ifo).map_err(|e| os_error(&e, &path.to_string_lossy()))?;
        files.push(name);
    }
    if menu_sectors != 0 {
        if menu_sectors > VOB_FILE_SECTORS {
            return vts("the menus are larger than one VOB file");
        }
        let name = format!("VTS_{vts_:02}_0.VOB");
        let path = Path::new(folder).join(&name);
        std::fs::write(&path, domain.as_ref().unwrap().vob()).map_err(|e| os_error(&e, &path.to_string_lossy()))?;
        files.push(name);
    }
    files.extend(write_vobs(folder, vts_, &written)?);
    for (t, w) in titles.iter().zip(written.iter_mut()) {
        w.uops = t.uops;
    }
    let attributes = ifo[0x100..0x400].to_vec();
    let menus = domain.as_ref().map_or(0, |d| d.written.len());
    Ok(Titleset { vts: vts_, ifo_sectors: sectors, vob_sectors, files, menu_sectors, menus, titles: written, attributes })
}

/// The title VOBs as VTS_nn_1.VOB, VTS_nn_2.VOB, ... each at most
/// VOB_FILE_SECTORS, cut at VOBU starts.
fn write_vobs(folder: &str, vts_: i64, written: &[WrittenTitle]) -> Result<Vec<String>> {
    let mut starts: Vec<i64> = written.iter().flat_map(|w| w.vobu_sectors.iter().copied()).collect();
    starts.sort();
    let last = written.last().unwrap();
    let total = last.first_sector + last.sectors;
    let mut cuts = vec![0i64];
    while total - cuts.last().unwrap() > VOB_FILE_SECTORS {
        let c = *cuts.last().unwrap();
        match starts.iter().filter(|&&s| c < s && s <= c + VOB_FILE_SECTORS).next_back() {
            Some(&s) => cuts.push(s),
            None => return vts("a VOBU is larger than a VOB file"),
        }
    }
    cuts.push(total);
    if cuts.len() - 1 > 9 {
        return vts("the titles need more than 9 VOB files (over 9 GiB)");
    }
    // (sector, title, (part, angle), first byte, end), in disc order
    let mut chunks: Vec<(i64, usize, (usize, usize), usize, usize)> = Vec::new();
    for (t, w) in written.iter().enumerate() {
        for &(s, pa, a, b) in &w.chunks {
            chunks.push((s, t, pa, a, b));
        }
    }
    chunks.sort_by_key(|c| c.0);
    let mut at = 0;
    for &(s, _, _, a, b) in &chunks {
        if s != at || (b - a) % SECTOR != 0 {
            return vts("the VOBUs do not fill the title VOBs");
        }
        at += ((b - a) / SECTOR) as i64;
    }
    if at != total {
        return vts("the VOBUs do not fill the title VOBs");
    }
    let mut names = Vec::new();
    for (k, w) in cuts.windows(2).enumerate() {
        let (a, b) = (w[0] as usize * SECTOR, w[1] as usize * SECTOR);
        let name = format!("VTS_{vts_:02}_{}.VOB", k + 1);
        let path = Path::new(folder).join(&name);
        let err = |e: std::io::Error| -> Error { os_error(&e, &path.to_string_lossy()) };
        let mut f = File::create(&path).map_err(err)?;
        for &(s, t, (pk, pa), start, stop) in &chunks {
            let s = s as usize * SECTOR;
            let lo = a.max(s) as isize - s as isize + start as isize;
            let hi = b.min(s + stop - start) as isize - s as isize + start as isize;
            if lo >= hi {
                continue;
            }
            written[t].parts[pk][pa].buf.write_range(&mut f, lo as usize, hi as usize).map_err(err)?;
        }
        f.flush().map_err(err)?;
        names.push(name);
    }
    Ok(names)
}
