//! Menus: a program chain of a menu domain with its buttons, and buttons
//! over a stretch of a title (vtskit/menu.py, ported line by line).
//!
//! A menu is a VOB like a title's, with a subpicture overlay drawn where
//! the buttons light up, and the highlight information (HLI) of every
//! navigation pack's PCI (https://dvdnav.mplayerhq.hu/dvdinfo/pci_pkt.html)
//! saying where each button is, which button each arrow key leads to, and
//! the command a button runs. The choices the descriptions leave open are
//! dvdauthor's, as the Python module's docstring lists them: one group of
//! the normal kind for a 4:3 menu, a wide, a letterbox and a pan-scan group
//! for a 16:9 one (the letterbox group's buttons squeezed into the band a
//! 4:3 set shows), colour table 1 with the pattern code coloured, and the
//! emphasis codes when the menu gives them colours.

use crate::errors::{vts, Result};
use crate::py::{Num, Val};
use crate::spu::{self, Overlay};
use crate::subtitles::Cue;

pub const YELLOW: [i64; 3] = [0xD2, 0x92, 0x10]; // Y, Cr, Cb
pub const RED: [i64; 3] = [0x52, 0xF0, 0x5A];

/// A button: its rectangle (x0, y0, x1, y1, x1 and y1 exclusive), the
/// command it runs (8 bytes), the buttons the arrow keys lead to (0:
/// itself), and whether it runs as soon as it is selected.
#[derive(Clone, Debug)]
pub struct Button {
    pub rect: (i64, i64, i64, i64),
    pub command: Vec<u8>,
    pub up: i64,
    pub down: i64,
    pub left: i64,
    pub right: i64,
    pub auto: bool,
}

/// A menu (vtskit.menu.Menu); `stream` None: a program chain of commands
/// only.
#[derive(Clone, Debug)]
pub struct Menu {
    pub stream: Option<String>,
    pub buttons: Vec<Button>,
    pub overlay: Option<Overlay>,
    pub highlight: Vec<Val>,
    pub select: Vec<Val>,
    pub normal: Option<Vec<Val>>,
    pub cells: Vec<Num>,
    pub pre: Vec<Vec<u8>>,
    pub post: Vec<Vec<u8>>,
    pub entry: Option<String>,
    pub first_button: i64,
    pub button_offset: i64,
    pub uops: i64,
    pub still: Val,
    pub up: Val,
    pub letterbox_buttons: Val,
    /// The colours of the overlay's pixel codes 2 and 3: (normal, highlight,
    /// selection) each, None in a state the code does not show in.
    pub emphasis: Vec<Vec<Option<Vec<Val>>>>,
}

fn ints(c: &[i64]) -> Vec<Val> {
    c.iter().map(|&v| Val::Int(v)).collect()
}

impl Default for Menu {
    fn default() -> Self {
        Menu {
            stream: None,
            buttons: vec![],
            overlay: None,
            highlight: ints(&YELLOW),
            select: ints(&RED),
            normal: None,
            cells: vec![Num::Float(0.0)],
            pre: vec![],
            post: vec![],
            entry: None,
            first_button: 0,
            button_offset: 0,
            uops: 0,
            still: Val::None,
            up: Val::Int(0),
            letterbox_buttons: Val::Bool(true),
            emphasis: vec![],
        }
    }
}

/// Buttons over a stretch of a title (vtskit.menu.TitleButtons): from
/// `start` to `end` (None: to the end), drawn with palette entries and
/// contrasts given as (entry, contrast).
#[derive(Clone, Debug)]
pub struct TitleButtons {
    pub start: Num,
    pub end: Option<Num>,
    pub buttons: Vec<Button>,
    pub highlight: Vec<Val>,
    pub select: Vec<Val>,
    pub normal: Option<Vec<Val>>,
    pub overlay: Option<Overlay>,
    pub first_button: i64,
    pub button_offset: i64,
}

fn crop(o: &Overlay) -> Result<(Overlay, i64, i64)> {
    let Some((x0, y0, x1, y1)) = o.bounds() else { return vts("the overlay is blank") };
    let w = o.width;
    let mut pixels = Vec::new();
    for y in y0..=y1 {
        pixels.extend_from_slice(&o.pixels[(y * w + x0) as usize..(y * w + x1 + 1) as usize]);
    }
    Ok((Overlay::new(x1 - x0 + 1, y1 - y0 + 1, pixels)?, x0, y0))
}

impl TitleButtons {
    /// The overlay as a subtitle cue for subtitles::mux: forced, from
    /// `start` to `end` (or `length` seconds), transparent or in the normal
    /// colour.
    pub fn cue(&self, width: i64, height: i64, length: Option<Num>) -> Result<Cue> {
        let Some(end) = self.end.or(length) else {
            return vts("buttons without an end: give the title's length");
        };
        let o = match &self.overlay {
            Some(o) => o.clone(),
            None => Overlay::from_rects(width, height, &self.buttons.iter().map(|b| b.rect).collect::<Vec<_>>(), 1)?,
        };
        if (o.width, o.height) != (width, height) {
            return vts("the overlay is not the picture's size");
        }
        let (picture, x0, y0) = crop(&o)?;
        let (entry, contrast) = match &self.normal {
            Some(n) => (n.first().and_then(Val::int).unwrap_or(0), n.get(1).and_then(Val::int).unwrap_or(0)),
            None => (0, 0),
        };
        let mut cue = Cue::new(self.start, end, picture, x0, y0);
        cue.colours = vec![0, entry, 0, 0];
        cue.contrasts = vec![0, contrast, 0, 0];
        cue.forced = true;
        Ok(cue)
    }

    /// The highlight information shown from `s_ptm` to `e_ptm`.
    pub fn hli(&self, s_ptm: i64, e_ptm: i64) -> Result<Vec<u8>> {
        let pair = |p: &[Val]| [(p[0].int().unwrap_or(0), p[1].int().unwrap_or(0))];
        hli_bytes(&self.buttons, s_ptm, e_ptm, self.button_offset, self.first_button,
                  [&pair(&self.highlight), &pair(&self.select)], &[], 0)
    }
}

/// Refuse buttons a title cannot carry.
pub fn check_title_buttons(tb: &TitleButtons, width: i64, height: i64, what: &str) -> Result<()> {
    for (name, pair) in [("highlight", Some(&tb.highlight)), ("selection", Some(&tb.select)), ("normal", tb.normal.as_ref())] {
        let Some(pair) = pair else { continue };
        if pair.len() != 2 || !pair.iter().all(|v| v.int().is_some_and(|v| (0..=15).contains(&v))) {
            return vts(format!("{what}: the {name} is (palette entry 0-15, contrast 0-15)"));
        }
    }
    if tb.start.f() < 0.0 || tb.end.is_some_and(|e| e.f() <= tb.start.f()) {
        let end = tb.end.map_or("None".into(), |e| e.to_string());
        return vts(format!("{what}: buttons from {} to {end} s", tb.start));
    }
    if tb.buttons.is_empty() {
        return vts(format!("{what}: no buttons"));
    }
    check_buttons(&tb.buttons, tb.first_button, tb.button_offset, width, height)
}

pub const ENTRY_TYPES: [(&str, i64); 6] = [("title", 2), ("root", 3), ("subpicture", 4), ("audio", 5), ("angle", 6), ("ptt", 7)];
pub const ENTRY_FLAGS: [(&str, i64); 6] =
    [("title", 0x80), ("root", 0x80), ("subpicture", 0x40), ("audio", 0x20), ("angle", 0x10), ("ptt", 0x08)];

pub fn entry_type(kind: &str) -> i64 {
    ENTRY_TYPES.iter().find(|e| e.0 == kind).map(|e| e.1).unwrap()
}

pub fn entry_flag(kind: &str) -> i64 {
    ENTRY_FLAGS.iter().find(|e| e.0 == kind).map(|e| e.1).unwrap()
}

/// (Y, Cr, Cb), contrast of a colour given as 3 or 4 numbers.
pub fn colour(c: &[Val], what: &str) -> Result<([i64; 3], i64)> {
    if !(c.len() == 3 || c.len() == 4) || !c.iter().all(|v| v.int().is_some()) {
        return vts(format!("the {what} colour is (Y, Cr, Cb) or (Y, Cr, Cb, contrast)"));
    }
    let contrast = if c.len() == 4 { c[3].int().unwrap() } else { 15 };
    if !(0..=15).contains(&contrast) {
        return vts(format!("the {what} colour's contrast is 0 to 15"));
    }
    Ok(([c[0].int().unwrap(), c[1].int().unwrap(), c[2].int().unwrap()], contrast))
}

pub fn check(menu: &Menu, width: i64, height: i64) -> Result<()> {
    if menu.stream.is_none() && !menu.buttons.is_empty() {
        return vts("a menu without a stream has no buttons");
    }
    if menu.buttons.len() > 36 {
        return vts(format!("{} buttons (a menu has at most 36)", menu.buttons.len()));
    }
    colour(&menu.highlight, "highlight")?;
    colour(&menu.select, "selection")?;
    if let Some(n) = &menu.normal {
        colour(n, "normal")?;
    }
    drawn(menu)?;
    if let Some(e) = &menu.entry {
        if !ENTRY_TYPES.iter().any(|t| t.0 == e) {
            return vts(format!("{} is not a menu entry kind", crate::py::repr_str(e)));
        }
    }
    still_time(menu)?;
    if !matches!(menu.letterbox_buttons, Val::Bool(_)) {
        return vts("letterbox_buttons is True or False");
    }
    if menu.up.int().is_none_or(|u| u < 0) {
        return vts(format!("up {}: a menu's number in its domain, or 0 for none", menu.up.repr()));
    }
    check_buttons(&menu.buttons, menu.first_button, menu.button_offset, width, height)
}

fn check_buttons(buttons: &[Button], first_button: i64, button_offset: i64, width: i64, height: i64) -> Result<()> {
    if buttons.len() > 36 {
        return vts(format!("{} buttons (at most 36)", buttons.len()));
    }
    let n_buttons = buttons.len() as i64;
    for (n, b) in buttons.iter().enumerate() {
        let n = n + 1;
        let (x0, y0, x1, y1) = b.rect;
        if !(0 <= x0 && x0 < x1 && x1 <= width && 0 <= y0 && y0 < y1 && y1 <= height) {
            return vts(format!("button {n}: ({x0}, {y0}, {x1}, {y1}) is not inside {width}x{height}"));
        }
        if b.command.len() != 8 {
            return vts(format!("button {n}: a command is 8 bytes"));
        }
        for k in [b.up, b.down, b.left, b.right] {
            if !(0..=n_buttons).contains(&k) {
                return vts(format!("button {n} points at button {k}, which is not there"));
            }
        }
    }
    if !(0..=n_buttons).contains(&first_button) {
        return vts(format!("first button {first_button}: there are {n_buttons}"));
    }
    if !(0..=255).contains(&button_offset) {
        return vts("the button offset is 0 to 255");
    }
    Ok(())
}

/// The still time of the menu's last cell: 0 (none), 1-254 seconds, or 255
/// (until the viewer acts).
pub fn still_time(menu: &Menu) -> Result<i64> {
    match &menu.still {
        Val::None => Ok(0),
        Val::Str(s) if s == "infinite" => Ok(0xFF),
        Val::Int(s) if (1..=255).contains(s) => Ok(*s),
        s => vts(format!("a menu still of {}: 1 to 254 seconds, or 255 / \"infinite\"", s.repr())),
    }
}

pub const GROUP_WIDE: i64 = 1;
pub const GROUP_LETTERBOX: i64 = 2;
pub const GROUP_PAN_SCAN: i64 = 4; // btn_md group types (dvdauthor's)

/// The button groups' types: none for a 4:3 menu (one group of the normal
/// type), else wide and each other display the attributes permit.
pub fn groups(wide: bool, letterbox: bool, pan_scan: bool) -> Vec<i64> {
    if !wide || !(letterbox || pan_scan) {
        return vec![];
    }
    let mut out = vec![GROUP_WIDE];
    if letterbox {
        out.push(GROUP_LETTERBOX);
    }
    if pan_scan {
        out.push(GROUP_PAN_SCAN);
    }
    out
}

/// The first line of the letterboxed picture at or below line `y` of the
/// full one: three quarters of the lines, with a band of an eighth above
/// and below.
fn letterbox_line(y: i64, height: i64) -> i64 {
    height.div_euclid(8) + -(-3 * y).div_euclid(4)
}

/// A button's rectangle on the letterboxed picture (at least a line).
pub fn letterbox_rect(rect: (i64, i64, i64, i64), height: i64) -> (i64, i64, i64, i64) {
    let (x0, y0, x1, y1) = rect;
    let (a, b) = (letterbox_line(y0, height), letterbox_line(y1, height));
    (x0, a, x1, b.max(a + 1))
}

/// An overlay squeezed into the letterbox band: line j of the band shows
/// line 4j/3 of the picture.
pub fn letterbox_overlay(o: &Overlay) -> Result<Overlay> {
    let (w, h) = (o.width, o.height);
    let (top, lines) = (h.div_euclid(8), h - 2 * h.div_euclid(8));
    let mut pixels = vec![0u8; (w * h).max(0) as usize];
    for j in 0..lines {
        let src = (4 * j).div_euclid(3);
        if src < h {
            let (d, s) = (((top + j) * w) as usize, (src * w) as usize);
            pixels[d..d + w as usize].copy_from_slice(&o.pixels[s..s + w as usize]);
        }
    }
    Overlay::new(w, h, pixels)
}

/// The menu's overlay: as given, or its buttons' rectangles.
pub fn overlay(menu: &Menu, width: i64, height: i64) -> Result<Overlay> {
    if let Some(o) = &menu.overlay {
        if (o.width, o.height) != (width, height) {
            return vts("the overlay is not the picture's size");
        }
        return Ok(o.clone());
    }
    Overlay::from_rects(width, height, &menu.buttons.iter().map(|b| b.rect).collect::<Vec<_>>(), 1)
}

/// The palette's colours, and what the overlay's codes 1, 2 and 3 are drawn
/// with, a (palette entry, contrast) each, while a button is not selected,
/// selected, and activated.
type Drawn = (Vec<(i64, i64, i64)>, [Vec<(i64, i64)>; 3]);

fn drawn(menu: &Menu) -> Result<Drawn> {
    if menu.emphasis.len() > 2 || menu.emphasis.iter().any(|c| c.len() != 3) {
        return vts("the emphasis is up to two of (normal, highlight, selection)");
    }
    let normal = menu.normal.as_ref().map(|n| colour(n, "normal")).transpose()?;
    let given = [normal, Some(colour(&menu.highlight, "highlight")?), Some(colour(&menu.select, "selection")?)];
    let (mut colours, mut states) = (vec![], [vec![], vec![], vec![]]);
    for (state, c) in states.iter_mut().zip(given) {
        state.push(c.map_or((0, 0), |c| (colours.len() as i64, c.1)));
        colours.extend(c.map(|c| (c.0[0], c.0[1], c.0[2])));
    }
    for code in &menu.emphasis {
        for (state, c) in states.iter_mut().zip(code) {
            let Some(c) = c else {
                state.push((0, 0));
                continue;
            };
            let ([y, cr, cb], contrast) = colour(c, "emphasis")?;
            let entry = colours.iter().position(|&k| k == (y, cr, cb)).unwrap_or_else(|| {
                colours.push((y, cr, cb));
                colours.len() - 1
            });
            state.push((entry as i64, contrast));
        }
    }
    Ok((colours, states))
}

/// The program chain's colours: the normal colour if any, then the
/// highlight and the selection, then those of the emphasis that are not
/// there yet; none for a menu without buttons.
pub fn palette(menu: &Menu) -> Result<Vec<(i64, i64, i64)>> {
    if menu.buttons.is_empty() {
        return Ok(vec![]);
    }
    Ok(drawn(menu)?.0)
}

/// The palette entries and the contrasts of the four pixel codes: the
/// background shows nothing, nor does a code that is not in `drawn`.
fn codes(drawn: &[(i64, i64)]) -> ([i64; 4], [i64; 4]) {
    let (mut entries, mut contrasts) = ([0; 4], [0; 4]);
    for (k, &(entry, contrast)) in drawn.iter().enumerate() {
        entries[k + 1] = entry;
        contrasts[k + 1] = contrast;
    }
    (entries, contrasts)
}

/// The menu's subpicture unit: the overlay, shown in the normal colours or
/// not at all; `letterbox`: squeezed for the letterboxed picture.
pub fn unit(menu: &Menu, width: i64, height: i64, letterbox: bool) -> Result<Vec<u8>> {
    let mut o = overlay(menu, width, height)?;
    if letterbox {
        o = if menu.overlay.is_some() {
            letterbox_overlay(&o)?
        } else {
            let rects: Vec<_> = menu.buttons.iter().map(|b| letterbox_rect(b.rect, height)).collect();
            Overlay::from_rects(width, height, &rects, 1)?
        };
    }
    let (entries, contrasts) = codes(&drawn(menu)?.1[0]);
    spu::encode(&o, true, &entries, &contrasts, None, None)
}

/// The highlight information of the menu's navigation packs (the PCI from
/// 0x60 to 0x316), shown from `s_ptm`; `kinds`: the button groups of a
/// 16:9 menu, `height` its picture's lines.
pub fn hli(menu: &Menu, s_ptm: i64, kinds: &[i64], height: i64) -> Result<Vec<u8>> {
    let [_, selected, activated] = drawn(menu)?.1;
    hli_bytes(&menu.buttons, s_ptm, 0xFFFF_FFFF, menu.button_offset, menu.first_button, [&selected, &activated],
              kinds, height)
}

/// The highlight information (PCI 0x60 to 0x316): the buttons, shown from
/// `s_ptm` to `e_ptm`; `states`: what the overlay's codes from 1 on are
/// drawn with selected and activated, a (palette entry, contrast) each;
/// `kinds`: the types of the button groups (none: one group of the normal
/// type).
#[allow(clippy::too_many_arguments)]
pub fn hli_bytes(buttons: &[Button], s_ptm: i64, e_ptm: i64, button_offset: i64, first_button: i64,
                 states: [&[(i64, i64)]; 2], kinds: &[i64], height: i64) -> Result<Vec<u8>> {
    let mut out = vec![0u8; 0x316 - 0x60];
    if buttons.is_empty() {
        return Ok(out);
    }
    let mut mode = 0x1000;
    if !kinds.is_empty() {
        let per = 36 / kinds.len();
        if buttons.len() > per {
            return vts(format!("{} buttons: a 16:9 menu shown {} ways has at most {per}", buttons.len(), kinds.len()));
        }
        mode = (kinds.len() as i64) << 12;
        for (g, kind) in kinds.iter().enumerate() {
            mode |= kind << (8 - 4 * g as i64);
        }
    }
    let n = buttons.len() as u8;
    crate::py::put_u16(&mut out, 0, 1)?;
    crate::py::put_u32(&mut out, 2, s_ptm)?;
    crate::py::put_u32(&mut out, 6, e_ptm)?;
    crate::py::put_u32(&mut out, 10, e_ptm)?;
    crate::py::put_u16(&mut out, 14, mode)?;
    out[16..22].copy_from_slice(&[button_offset as u8, n, n, 0, first_button as u8, 0]);
    // colour table 1: selected, then activated, the palette entries of the
    // codes 3, 2, 1 and 0 and their contrasts
    for (k, state) in states.into_iter().enumerate() {
        let (e, c) = codes(state);
        for (j, v) in [(0, e), (2, c)] {
            out[0x16 + 4 * k + j] = (v[3] << 4 | v[2]) as u8;
            out[0x17 + 4 * k + j] = (v[1] << 4 | v[0]) as u8;
        }
    }
    let groups: Vec<Option<i64>> = if kinds.is_empty() { vec![None] } else { kinds.iter().map(|&k| Some(k)).collect() };
    for (g, kind) in groups.iter().enumerate() {
        let rects: Vec<_> = buttons.iter()
            .map(|b| if *kind != Some(GROUP_LETTERBOX) { b.rect } else { letterbox_rect(b.rect, height) })
            .collect();
        button_entries(&mut out, 0x2E + 18 * g * (36 / groups.len()), buttons, &rects)?;
    }
    Ok(out)
}

/// A group's button entries (BTN_IT) from `at`: each button's colour
/// table, rectangle, auto action, neighbours (numbered within the group)
/// and command.
fn button_entries(out: &mut [u8], at: usize, buttons: &[Button], rects: &[(i64, i64, i64, i64)]) -> Result<()> {
    use crate::py::byte;
    for (n, (b, &(x0, y0, x1, y1))) in buttons.iter().zip(rects).enumerate() {
        let e = at + 18 * n;
        out[e] = byte(1 << 6 | x0 >> 4)?;
        out[e + 1] = byte((x0 & 0xF) << 4 | x1 >> 8)?;
        out[e + 2] = (x1 & 0xFF) as u8;
        out[e + 3] = byte((if b.auto { 0x40 } else { 0 }) | y0 >> 4)?; // auto action mode 01
        out[e + 4] = byte((y0 & 0xF) << 4 | y1 >> 8)?;
        out[e + 5] = (y1 & 0xFF) as u8;
        for (k, v) in [b.up, b.down, b.left, b.right].iter().enumerate() {
            out[e + 6 + k] = byte(if *v != 0 { *v } else { n as i64 + 1 })?;
        }
        out[e + 10..e + 18].copy_from_slice(&b.command);
    }
    Ok(())
}
