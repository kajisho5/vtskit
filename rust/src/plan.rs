//! A bitrate plan for a long programme on one DVD, and its chapters
//! (vtskit/plan.py, ported line by line). Arithmetic only.
//!
//! The figures keep Python's kinds: a parameter given as an int stays an
//! int through the sums and products Python keeps as ints, and becomes a
//! float where Python's does, so that every bitrate, size and line of the
//! summary reads the same.

use std::cmp::Ordering;
use std::fmt;

use crate::errors::{uncaught, vts, Result};
use crate::py::{float_repr, float_str, repr_str, splitlines};
use crate::pyint::Int;
use crate::unicode;

pub const SECTOR: i128 = 2048;

#[derive(Clone, Copy, Debug)]
pub struct Disc {
    pub name: &'static str,
    pub sectors: i128,
}

impl Disc {
    pub fn bytes(&self) -> i128 {
        self.sectors * SECTOR
    }
}

pub const DVD5: Disc = Disc { name: "DVD-5", sectors: 2_295_104 };
pub const DVD9: Disc = Disc { name: "DVD-9", sectors: 4_171_712 };

pub const MAX_VIDEO: i128 = 9_800_000;
pub const MAX_MUX: i128 = 10_080_000;
pub const DEFAULT_FLOOR: i128 = 3_500_000;
pub const DEFAULT_AUDIO: i128 = 192_000;
pub const DEFAULT_RESERVE: i128 = 32 * 1024 * 1024;
pub const DEFAULT_MARGIN: f64 = 0.02;
pub const NAV_RATE: i128 = 2 * SECTOR * 8;
pub const PACK_OVERHEAD: f64 = 0.015;
pub const MAX_CHAPTERS: usize = 99;

/// A Python number: an int or a float, with Python's arithmetic between them.
#[derive(Clone, Copy, Debug)]
pub enum N {
    I(i128),
    F(f64),
}

impl N {
    pub fn f(self) -> f64 {
        match self {
            N::I(i) => i as f64,
            N::F(x) => x,
        }
    }

    fn op(self, other: N, i: fn(i128, i128) -> Option<i128>, f: fn(f64, f64) -> f64) -> N {
        match (self, other) {
            (N::I(a), N::I(b)) => N::I(i(a, b).expect("an int beyond 128 bits")),
            _ => N::F(f(self.f(), other.f())),
        }
    }

    pub fn add(self, o: N) -> N {
        self.op(o, i128::checked_add, |a, b| a + b)
    }

    pub fn sub(self, o: N) -> N {
        self.op(o, i128::checked_sub, |a, b| a - b)
    }

    pub fn mul(self, o: N) -> N {
        self.op(o, i128::checked_mul, |a, b| a * b)
    }

    /// Python's comparison of ints and floats: exact; None with a NaN.
    pub fn cmp(self, o: N) -> Option<Ordering> {
        match (self, o) {
            (N::I(a), N::I(b)) => Some(a.cmp(&b)),
            (N::F(a), N::F(b)) => a.partial_cmp(&b),
            (N::I(a), N::F(b)) => int_float(a, b),
            (N::F(a), N::I(b)) => int_float(b, a).map(Ordering::reverse),
        }
    }

    pub fn lt(self, o: N) -> bool {
        self.cmp(o) == Some(Ordering::Less)
    }

    pub fn le(self, o: N) -> bool {
        matches!(self.cmp(o), Some(Ordering::Less | Ordering::Equal))
    }

    pub fn gt(self, o: N) -> bool {
        self.cmp(o) == Some(Ordering::Greater)
    }

    pub fn ge(self, o: N) -> bool {
        matches!(self.cmp(o), Some(Ordering::Greater | Ordering::Equal))
    }
}

/// An int against a float, exactly.
fn int_float(a: i128, b: f64) -> Option<Ordering> {
    if b.is_nan() {
        return None;
    }
    if b >= 1.7e38 {
        return Some(Ordering::Less);
    }
    if b <= -1.7e38 {
        return Some(Ordering::Greater);
    }
    let t = b.trunc();
    Some(a.cmp(&(t as i128)).then_with(|| 0.0f64.partial_cmp(&(b - t)).unwrap()))
}

impl fmt::Display for N {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            N::I(i) => write!(f, "{i}"),
            N::F(x) => write!(f, "{}", float_repr(*x)),
        }
    }
}

/// int() of a float.
fn int_of(x: f64) -> Result<i128> {
    if x.is_nan() {
        return uncaught("ValueError", "cannot convert float NaN to integer");
    }
    if x.is_infinite() {
        return uncaught("OverflowError", "cannot convert float infinity to integer");
    }
    Ok(x.trunc().clamp(-1.7e38, 1.7e38) as i128)
}

/// math.ceil() of a float.
fn ceil(x: f64) -> Result<Int> {
    int_of(x)?;
    Ok(Int::from_f64(x.ceil()))
}

/// f"{x:.{digits}f}"
pub fn fixed(x: f64, digits: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{x:.digits$}")
}

fn hms(seconds: f64) -> Result<String> {
    if seconds.is_nan() {
        return uncaught("ValueError", "cannot convert float NaN to integer");
    }
    if seconds.is_infinite() {
        return uncaught("OverflowError", "cannot convert float infinity to integer");
    }
    let s = Int::from_f64(if seconds.abs() < 4503599627370496.0 { crate::py::round(seconds) as f64 } else { seconds });
    let (h, _) = s.divmod(3600);
    let (m, _) = s.divmod(60);
    let (_, m) = m.divmod(60);
    let (_, sec) = s.divmod(60);
    Ok(format!("{h}:{m:02}:{sec:02}"))
}

#[derive(Clone, Debug)]
pub struct Session {
    pub start: f64,
    /// str() of the label
    pub label: String,
}

pub struct Plan {
    pub disc: Disc,
    pub duration: f64,
    pub sessions: Vec<Session>,
    pub video_bitrate: i128,
    pub audio_bitrate: N,
    pub subtitle_bitrate: N,
    pub floor: N,
    pub meets_floor: bool,
    pub shortfall_bytes: Int,
    pub shortfall_seconds: f64,
    pub max_duration: f64,
    pub warnings: Vec<String>,
}

impl Plan {
    /// The chapter times, as `repr` of the tuple.
    pub fn chapters(&self) -> String {
        let v: Vec<String> = self.sessions.iter().map(|s| float_repr(s.start)).collect();
        if v.len() == 1 { format!("({},)", v[0]) } else { format!("({})", v.join(", ")) }
    }

    pub fn mux_bitrate(&self) -> f64 {
        mux_bitrate(N::I(self.video_bitrate).add(self.audio_bitrate).add(self.subtitle_bitrate))
    }

    pub fn size(&self) -> Result<Int> {
        ceil(self.mux_bitrate() * self.duration / 8.0)
    }

    pub fn summary(&self) -> Result<String> {
        let mut lines = vec![format!(
            "{}: {} at {} Mbit/s video (floor {} Mbit/s), {} chapters", self.disc.name, hms(self.duration)?,
            fixed(self.video_bitrate as f64 / 1e6, 2), fixed(self.floor.f() / 1e6, 2), self.sessions.len())];
        if !self.meets_floor {
            let bytes = self.shortfall_bytes.to_f64().unwrap();
            lines.push(format!("short by {} MB at the floor: {} too long (the disc holds {})", fixed(bytes / 1e6, 0),
                               hms(self.shortfall_seconds)?, hms(self.max_duration)?));
        }
        for w in &self.warnings {
            lines.push(format!("warning: {w}"));
        }
        for (n, s) in self.sessions.iter().enumerate() {
            lines.push(format!("  {:2} {} {}", n + 1, hms(s.start)?, s.label).trim_end().to_string());
        }
        Ok(lines.join("\n"))
    }
}

/// The program stream's bitrate for `payload` bit/s of elementary streams.
pub fn mux_bitrate(payload: N) -> f64 {
    payload.f() / (1.0 - PACK_OVERHEAD) + NAV_RATE as f64
}

/// The elementary streams' bitrate a program stream of `mux` bit/s carries.
pub fn payload_bitrate(mux: N) -> f64 {
    mux.sub(N::I(NAV_RATE)).f() * (1.0 - PACK_OVERHEAD)
}

/// `^(?:(\d+):)?(\d{1,2}):(\d{1,2}(?:\.\d+)?)$`: (h, mm, ss)
fn match_time(t: &str) -> Option<(Option<&str>, &str, &str)> {
    let dec = |s: &str| !s.is_empty() && s.chars().all(|c| unicode::decimal(c).is_some());
    let short = |s: &str| dec(s) && s.chars().count() <= 2;
    let secs = |s: &str| match s.split_once('.') {
        None => short(s),
        Some((a, b)) => short(a) && dec(b),
    };
    let parts: Vec<&str> = t.split(':').collect();
    match parts[..] {
        [mm, ss] if short(mm) && secs(ss) => Some((None, mm, ss)),
        [h, mm, ss] if dec(h) && short(mm) && secs(ss) => Some((Some(h), mm, ss)),
        _ => None,
    }
}

fn int_str(s: &str) -> Int {
    Int::from_digits(&s.chars().map(|c| unicode::decimal(c).unwrap()).collect::<Vec<_>>())
}

/// Seconds from "H:MM:SS", "MM:SS" (with decimals) or plain seconds.
pub fn parse_time(text: &str) -> Result<f64> {
    let t = unicode::strip(text);
    let not_a_time = || vts(format!("not a time: {}", repr_str(text)));
    if let Some((h, mm, ss)) = match_time(t) {
        let (m, s) = (int_str(mm), float_str(ss)?);
        if (h.is_some() && m > Int::S(59)) || s >= 60.0 {
            return not_a_time();
        }
        let whole = int_str(h.unwrap_or("0")).mul_add(3600, &m.mul_add(60, &Int::S(0)));
        let Some(whole) = whole.to_f64() else {
            return not_a_time(); // hours beyond a float
        };
        return Ok(whole + s);
    }
    let v = match float_str(t) {
        Ok(v) => v,
        Err(_) => return not_a_time(),
    };
    if !v.is_finite() || v < 0.0 {
        return not_a_time();
    }
    Ok(v)
}

/// Sessions from a chapter list, a line a session.
pub fn parse_chapters(text: &str) -> Result<Vec<Session>> {
    let mut sessions = Vec::new();
    for (n, line) in splitlines(text).into_iter().enumerate() {
        let line = unicode::strip(line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (when, label) = line.split_once(' ').unwrap_or((line, ""));
        let start = match parse_time(when) {
            Ok(s) => s,
            Err(crate::errors::Error::Vts(_)) => {
                return vts(format!("chapter list line {}: no start time in {}", n + 1, repr_str(line)));
            }
            Err(e) => return Err(e),
        };
        sessions.push(Session { start, label: unicode::strip(label).to_string() });
    }
    Ok(sessions)
}

/// A chapter as `plan` takes it.
#[derive(Clone, Debug)]
pub enum Chapter {
    /// an int or a float
    Time(N),
    /// (start, label): the start an int, a float or a str, or None (TypeError)
    Pair(Start, String),
    /// a str that unpacks into its characters, or a pair of the wrong length (ValueError)
    Unpack(Vec<String>),
    /// anything else that cannot unpack: the type's name (TypeError)
    NotIterable(&'static str),
}

#[derive(Clone, Debug)]
pub enum Start {
    Num(N),
    Text(String),
    /// float() of anything else: the type's name
    Other(&'static str),
}

pub enum Chapters {
    Text(String),
    List(Vec<Chapter>),
    /// not a str and not iterable: the type's name (TypeError)
    NotIterable(&'static str),
}

fn sessions_of(chapters: &Chapters, duration: f64) -> Result<Vec<Session>> {
    let mut out = match chapters {
        Chapters::Text(t) => parse_chapters(t)?,
        Chapters::NotIterable(kind) => return uncaught("TypeError", format!("'{kind}' object is not iterable")),
        Chapters::List(list) => {
            let mut out = Vec::new();
            for c in list {
                match c {
                    Chapter::Time(n) => out.push(Session { start: n.f(), label: String::new() }),
                    Chapter::NotIterable(kind) => {
                        return uncaught("TypeError", format!("cannot unpack non-iterable {kind} object"));
                    }
                    Chapter::Unpack(parts) => {
                        if parts.len() > 2 {
                            return uncaught("ValueError", "too many values to unpack (expected 2)");
                        }
                        if parts.len() < 2 {
                            return uncaught("ValueError",
                                            format!("not enough values to unpack (expected 2, got {})", parts.len()));
                        }
                        out.push(Session { start: parse_time(&parts[0])?, label: parts[1].clone() });
                    }
                    Chapter::Pair(start, label) => {
                        let start = match start {
                            Start::Num(n) => n.f(),
                            Start::Text(t) => parse_time(t)?,
                            Start::Other(kind) => {
                                return uncaught("TypeError", format!(
                                    "float() argument must be a string or a real number, not '{kind}'"));
                            }
                        };
                        out.push(Session { start, label: label.clone() });
                    }
                }
            }
            out
        }
    };
    for s in &out {
        if !s.start.is_finite() || s.start < 0.0 {
            return vts(format!("a chapter at {} s, before the start", float_repr(s.start)));
        }
    }
    if out.is_empty() {
        out.push(Session { start: 0.0, label: String::new() });
    }
    if out[0].start > 0.0 {
        out.insert(0, Session { start: 0.0, label: String::new() }); // a title's first chapter is at its start
    }
    for w in out.windows(2) {
        if w[1].start <= w[0].start {
            return vts(format!("chapter at {} does not come after {}", hms(w[1].start)?, hms(w[0].start)?));
        }
    }
    let last = out.last().unwrap().start;
    if last >= duration {
        return vts(format!("chapter at {} is not before the end ({})", hms(last)?, hms(duration)?));
    }
    if out.len() > MAX_CHAPTERS {
        return vts(format!("{} chapters; a title holds {MAX_CHAPTERS}", out.len()));
    }
    Ok(out)
}

/// The parameters of `plan` after the chapters and the duration.
#[derive(Clone, Debug)]
pub struct Options {
    /// "auto", "dvd5", "dvd9", or something else: its repr
    pub disc: std::result::Result<String, String>,
    pub audio: N,
    pub audio_tracks: N,
    pub subtitles: N,
    pub floor: N,
    pub reserve: N,
    pub margin: N,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            disc: Ok("auto".into()),
            audio: N::I(DEFAULT_AUDIO),
            audio_tracks: N::I(1),
            subtitles: N::I(0),
            floor: N::I(DEFAULT_FLOOR),
            reserve: N::I(DEFAULT_RESERVE),
            margin: N::F(DEFAULT_MARGIN),
        }
    }
}

/// Plan a programme of `duration` seconds (float() of it already) with `chapters`.
pub fn plan(chapters: &Chapters, duration: f64, o: &Options) -> Result<Plan> {
    if !duration.is_finite() || duration <= 0.0 {
        return vts("the programme needs a length above zero");
    }
    // (the bitrates of a programme this short, or the bytes of one this
    // long, are beyond a float)
    if !((DVD9.bytes() as f64 * 8.0 / duration).is_finite() && (duration * MAX_MUX as f64).is_finite()) {
        return vts(format!("a programme of {} s cannot be planned", float_repr(duration)));
    }
    for (name, v) in [("floor", o.floor), ("audio", o.audio), ("audio_tracks", o.audio_tracks),
                      ("subtitles", o.subtitles), ("reserve", o.reserve), ("margin", o.margin)] {
        if let N::F(x) = v {
            if !x.is_finite() {
                return vts(format!("{name} {} is not a finite number", float_repr(x)));
            }
        }
    }
    if !o.audio.mul(o.audio_tracks).f().is_finite() {
        return vts("audio * audio_tracks is not a finite number");
    }
    let zero = N::I(0);
    if o.floor.le(zero) || o.audio.lt(zero) || o.audio_tracks.lt(zero) || o.subtitles.lt(zero) || o.reserve.lt(zero)
        || !(zero.le(o.margin) && o.margin.lt(N::I(1))) {
        return vts("bitrates, the reserve and the margin cannot be negative");
    }
    if o.floor.gt(N::I(MAX_VIDEO)) {
        return vts(format!("a floor above {} Mbit/s cannot be met on DVD-Video", float_repr(MAX_VIDEO as f64 / 1e6)));
    }
    let sessions = sessions_of(chapters, duration)?;
    let audio = o.audio.mul(o.audio_tracks);
    let mut disc = o.disc.clone();
    if disc.as_deref() == Ok("auto") {
        if room(DVD5, o.reserve, o.margin).gt(zero) {
            let p = plan_on(&sessions, duration, DVD5, audio, o.subtitles, o.floor, o.reserve, o.margin)?;
            if p.meets_floor {
                return Ok(p);
            }
        }
        disc = Ok("dvd9".into());
    }
    let d = match disc.as_deref() {
        Ok("dvd5") => DVD5,
        Ok("dvd9") => DVD9,
        Ok(other) => return vts(format!("no disc {}; one of dvd5, dvd9 or auto", repr_str(other))),
        Err(repr) => return vts(format!("no disc {repr}; one of dvd5, dvd9 or auto")),
    };
    plan_on(&sessions, duration, d, audio, o.subtitles, o.floor, o.reserve, o.margin)
}

fn room(disc: Disc, reserve: N, margin: N) -> N {
    N::I(disc.bytes()).sub(reserve).mul(N::I(1).sub(margin))
}

#[allow(clippy::too_many_arguments)]
fn plan_on(sessions: &[Session], duration: f64, disc: Disc, audio: N, subtitles: N, floor: N, reserve: N, margin: N)
           -> Result<Plan> {
    let room = room(disc, reserve, margin);
    if room.le(N::I(0)) {
        return vts(format!("the reserve leaves nothing of {}", disc.name));
    }
    let others = audio.add(subtitles);
    if mux_bitrate(others) >= MAX_MUX as f64 {
        return vts("the sound and subtitle streams alone exceed DVD-Video's 10.08 Mbit/s");
    }
    let cap = MAX_VIDEO.min(int_of(N::F(payload_bitrate(N::I(MAX_MUX))).sub(others).f())?);
    if floor.gt(N::I(cap)) {
        return vts(format!("a floor of {} Mbit/s is above the {} Mbit/s of video DVD-Video's stream limit leaves \
                            beside the sound and subtitles", fixed(floor.f() / 1e6, 2), fixed(cap as f64 / 1e6, 2)));
    }
    let room8 = room.mul(N::I(8));
    let video = int_of(N::F(payload_bitrate(N::F(room8.f() / duration))).sub(others).f())?;
    let video = if video < cap { video } else { cap };
    let at_floor = mux_bitrate(floor.add(others));
    let max_duration = room8.f() / at_floor;
    let meets_floor = N::I(video).ge(floor);
    let mut p = Plan {
        disc, duration, sessions: sessions.to_vec(), video_bitrate: video.max(0), audio_bitrate: audio,
        subtitle_bitrate: subtitles, floor, meets_floor, shortfall_bytes: Int::S(0), shortfall_seconds: 0.0,
        max_duration, warnings: vec![],
    };
    if !meets_floor {
        p.shortfall_bytes = ceil(N::F(at_floor * duration / 8.0).sub(room).f())?;
        p.shortfall_seconds = duration - max_duration;
        p.warnings.push(format!("{} Mbit/s of video is below the floor of {} Mbit/s on {}",
                                fixed(video.max(0) as f64 / 1e6, 2), fixed(floor.f() / 1e6, 2), disc.name));
    }
    let mut ends: Vec<f64> = sessions[1..].iter().map(|s| s.start).collect();
    ends.push(duration);
    for (a, b) in sessions.iter().zip(ends) {
        if b - a.start < 1.0 {
            p.warnings.push(format!("chapter at {} lasts under a second; it may land on the next", hms(a.start)?));
        }
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_read_as_python_reads_them() {
        let ok = [("1_0.5", 10.5), (" 12 ", 12.0), ("١٢.٥", 12.5), ("1e1_0", 1e10), (".5", 0.5), ("5.", 5.0),
                  ("  -0.0  ", -0.0), ("\u{2003}1.5\u{2003}", 1.5)];
        for (s, v) in ok {
            assert_eq!(float_str(s).unwrap(), v, "{s:?}");
        }
        for s in ["1__0", "_1", "1_", ".", "e5", "1 2", "0x10", "1e", "1e+", "1_.5", "1._5"] {
            assert!(float_str(s).is_err(), "{s:?}");
        }
        assert_eq!(float_str("+inf").unwrap(), f64::INFINITY);
        assert!(float_str("nAn").unwrap().is_nan());
        assert_eq!(splitlines("a\r\nb\rc\x1cd\u{2028}e\n\nf\n"), ["a", "b", "c", "d", "e", "", "f"]);
    }

    #[test]
    fn a_plan_of_two_hours() {
        let c = Chapters::Text("0:00 Opening\n1:05:30 Panel".into());
        let p = plan(&c, 7200.0, &Options::default()).unwrap();
        assert!(p.summary().unwrap().starts_with("DVD-5: 2:00:00 at "));
    }
}
