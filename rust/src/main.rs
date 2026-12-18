//! The `vtskit` command: `contract` and `--version` as the Python package's
//! `python -m vtskit` gives them, and the ported layers as the test driver
//! `tests/parity_cli.py` gives them:
//!
//!   vtskit scan STREAM [--packs]
//!   vtskit fill STREAM OUT [--lbn N] [--uops N] [--chapter SECONDS ...]
//!   vtskit titleset SPEC.json FOLDER
//!   vtskit subtitles SPEC.json OUT
//!   vtskit spu SPEC.json OUT
//!
//! A VtsError or an OSError is printed as `vtskit: error: ...` (exit status
//! 1); an exception Python would not catch, as a traceback's last line.

use std::io::Write;
use std::process::ExitCode;

use vtskit::errors::{os_error, uncaught, Error, Result};
use vtskit::json::{self, Json};
use vtskit::mapped;
use vtskit::nav;
use vtskit::ps;
use vtskit::menu::{Button, Menu, TitleButtons};
use vtskit::py::{self, Num, Val};
use vtskit::spu::{self, Overlay};
use vtskit::subtitles::{self, Cue};
use vtskit::titleset::{self, Audio, Part, Subpicture, Title};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn usage_error(prog: &str, usage: &str, msg: &str) -> ExitCode {
    eprintln!("usage: {prog} {usage}\n{prog}: error: {msg}");
    ExitCode::from(2)
}

/// `python -m vtskit`: `contract [--json]` and `--version`.
fn vtskit_main(args: &[String]) -> ExitCode {
    const PROG: &str = "python -m vtskit";
    const USAGE: &str = "[-h] [--version] {contract} ...";
    let mut command = None;
    for a in args {
        match a.as_str() {
            "--version" => {
                println!("vtskit {VERSION}");
                return ExitCode::SUCCESS;
            }
            "-h" | "--help" => {
                println!("usage: {PROG} {USAGE}\n\nDVD-Video titlesets (a Python library); this prints its contract.");
                return ExitCode::SUCCESS;
            }
            "--json" if command.is_some() => {}
            "contract" if command.is_none() => command = Some("contract"),
            other => {
                return usage_error(PROG, USAGE, &format!("unrecognized arguments: {other}"));
            }
        }
    }
    if command.is_none() {
        return usage_error(PROG, USAGE, "the following arguments are required: command");
    }
    println!("{}", json::dumps(&vtskit::contract::contract()));
    ExitCode::SUCCESS
}

fn opt(x: &Option<i64>) -> String {
    x.map_or("None".into(), |v| v.to_string())
}

fn py_bool(b: bool) -> &'static str {
    if b { "True" } else { "False" }
}

fn scan(path: &str, packs: bool) -> Result<String> {
    let data = mapped::read(path)?;
    let mut list = Vec::new();
    let st = ps::scan_with(&data, if packs { Some(&mut list) } else { None })?;
    let end = st.end()?;
    let mut out = vec![
        format!("sectors {}", st.sectors),
        format!("frame {}", st.frame.map_or("None".into(), py::num)),
        match st.sequence {
            Some((w, h, a, r)) => format!("sequence {w} {h} {a} {r}"),
            None => "sequence None".into(),
        },
        format!("end {} video_end {}", opt(&end), opt(&st.video_end())),
    ];
    out.extend(st.navs.iter().map(|(s, scr)| format!("nav {s} {scr}")));
    for p in &st.pictures {
        out.push(format!("picture {} {} {} {} {} {} {}", p.kind, p.start, p.end.map_or("None".into(), |e| e.to_string()),
                         opt(&p.pts), p.fields, p.order, p.closed.map_or("None", py_bool)));
    }
    for ((sid, sub), packets) in &st.audio {
        out.push(format!("audio {sid} {} {}", sub.map_or("None".into(), |s| s.to_string()), packets.len()));
        for (s, pts, n) in packets {
            out.push(format!("  {s} {} {}", opt(pts), n.map_or("None".into(), |n| n.to_string())));
        }
    }
    for (sub, fmts) in &st.lpcm {
        let list: Vec<String> = fmts.iter().map(|f| f.to_string()).collect();
        out.push(format!("lpcm {sub} {}", list.join(" ")));
    }
    for (sid, n, first) in &st.mpeg_audio {
        let hex: String = first.iter().map(|b| format!("{b:02x}")).collect();
        out.push(format!("mpeg {sid} {n} {hex}"));
    }
    for (sub, units) in &st.subpictures {
        for (s, a, b) in units {
            out.push(format!("subpicture {sub} {s} {a} {}", opt(b)));
        }
    }
    let o = |x: Option<u8>| x.map_or("None".into(), |v| v.to_string());
    for p in &list {
        let pes: Vec<String> = p.pes.iter()
            .map(|e| format!("{},{},{},{},{},{},{}", e.sid, o(e.sub), opt(&e.pts), e.start, e.end, o(e.frames), o(e.lpcm)))
            .collect();
        out.push(format!("pack {} {} {} {}", p.sector, p.scr, py_bool(p.nav), pes.join(" ")));
    }
    Ok(out.join("\n"))
}

fn fill(path: &str, out_path: &str, lbn: i64, uops: i64, chapters: &[f64]) -> Result<String> {
    let data = ps::drop_padding(&mapped::read(path)?);
    let mut buf = mapped::Buffer::Mem(data);
    let st = ps::scan(buf.base())?;
    let vs = nav::vobus(&st)?;
    let chapters: Vec<Num> = chapters.iter().map(|&t| Num::Float(t)).collect();
    let starts = titleset::cell_starts(&vs, st.frame.unwrap(), &chapters)?;
    let mut bounds = starts.clone();
    bounds.push(vs.len());
    let cells: Vec<nav::CellRef> = bounds.windows(2).enumerate().map(|(c, w)| (1, c as i64 + 1, w[0], w[1] - 1)).collect();
    let none = Default::default();
    nav::fill(&mut buf, &cells, lbn, uops, &st, None, &none, &Default::default(), None, None)?;
    std::fs::write(out_path, buf.base()).map_err(|e| os_error(&e, out_path))?;
    let mut out: Vec<String> = cells.iter().map(|(_, c, a, b)| format!("cell {c} {a} {b}")).collect();
    for v in &vs {
        let refs: Vec<String> = v.refs.iter().map(|r| r.to_string()).collect();
        out.push(format!("vobu {} {} {} {} {} {} {}", v.start, v.end, v.scr, v.s_ptm, v.e_ptm, py_bool(v.video), refs.join(" ")));
    }
    Ok(out.join("\n"))
}

// -- the titleset's description, as tests/parity_cli.py reads it -----------------------

fn type_error<T>(what: &str) -> Result<T> {
    uncaught("TypeError", format!("unexpected value for {what}"))
}

fn int(v: &Json, what: &str) -> Result<i64> {
    match v {
        Json::Int(i) => Ok(*i),
        Json::Bool(b) => Ok(*b as i64),
        _ => type_error(what),
    }
}

fn num(v: &Json, what: &str) -> Result<Num> {
    match v {
        Json::Int(i) => Ok(Num::Int(*i)),
        Json::Float(x) => Ok(Num::Float(*x)),
        _ => type_error(what),
    }
}

fn opt_str(v: Option<&Json>, what: &str) -> Result<Option<String>> {
    match v {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(s.clone())),
        _ => type_error(what),
    }
}

fn list<'a>(v: Option<&'a Json>, what: &str) -> Result<&'a [Json]> {
    match v {
        None => Ok(&[]),
        Some(Json::Arr(a)) => Ok(a),
        _ => type_error(what),
    }
}

/// bytes.fromhex
fn fromhex(v: &Json) -> Result<Vec<u8>> {
    let Json::Str(s) = v else { return type_error("a command") };
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let hi = chars[i].to_digit(16);
        let lo = chars.get(i + 1).and_then(|c| c.to_digit(16));
        match (hi, lo) {
            (Some(h), Some(l)) => out.push((h * 16 + l) as u8),
            (None, _) => return uncaught("ValueError", format!("non-hexadecimal number found in fromhex() arg at position {i}")),
            (_, None) => return uncaught("ValueError", format!("non-hexadecimal number found in fromhex() arg at position {}", i + 1)),
        }
        i += 2;
    }
    Ok(out)
}

/// {int(k): f(v)}: a repeated key keeps its first place and its last value
fn int_keyed<T>(v: Option<&Json>, what: &str, f: impl Fn(&Json) -> Result<T>) -> Result<Vec<(i64, T)>> {
    let items = match v {
        None => return Ok(vec![]),
        Some(Json::Obj(o)) => o,
        _ => return type_error(what),
    };
    let mut out: Vec<(i64, T)> = Vec::new();
    for (k, x) in items {
        let Ok(n) = k.trim().parse::<i64>() else {
            return uncaught("ValueError", format!("invalid literal for int() with base 10: {}", py::repr_str(k)));
        };
        let x = f(x)?;
        match out.iter_mut().find(|e| e.0 == n) {
            Some(e) => e.1 = x,
            None => out.push((n, x)),
        }
    }
    Ok(out)
}

fn title_of(d: &Json) -> Result<Title> {
    let mut t = Title::default();
    let mut parts = Vec::new();
    for p in list(d.get("parts"), "parts")? {
        parts.push(match p {
            Json::Str(s) => Part::Stream(s.clone()),
            Json::Obj(_) => {
                let streams = list(p.get("angles"), "angles")?.iter()
                    .map(|s| match s {
                        Json::Str(s) => Ok(s.clone()),
                        _ => type_error("an angle"),
                    })
                    .collect::<Result<Vec<_>>>()?;
                let seamless = p.get("seamless").is_none_or(|s| s.truthy());
                let ilvu_vobus = match p.get("ilvu_vobus") {
                    None | Some(Json::Null) => None,
                    Some(v) => Some(int(v, "ilvu_vobus")?),
                };
                Part::Angles { streams, seamless, ilvu_vobus }
            }
            _ => return type_error("a part"),
        });
    }
    t.parts = parts;
    t.stream = opt_str(d.get("stream"), "stream")?;
    if let Some(c) = d.get("chapters") {
        t.chapters = list(Some(c), "chapters")?.iter().map(|x| num(x, "a chapter")).collect::<Result<_>>()?;
    }
    for a in list(d.get("audio"), "audio")? {
        t.audio.push(Audio {
            lang: opt_str(a.get("lang"), "lang")?,
            channels: a.get("channels").map_or(Ok(2), |c| int(c, "channels"))?,
        });
    }
    for s in list(d.get("subpictures"), "subpictures")? {
        t.subpictures.push(Subpicture { lang: opt_str(s.get("lang"), "lang")?, content: opt_str(s.get("content"), "content")? });
    }
    for c in list(d.get("palette"), "palette")? {
        match c {
            Json::Arr(v) if v.len() == 3 => t.palette.push((int(&v[0], "Y")?, int(&v[1], "Cr")?, int(&v[2], "Cb")?)),
            _ => return type_error("a colour"),
        }
    }
    t.pre = list(d.get("pre"), "pre")?.iter().map(fromhex).collect::<Result<_>>()?;
    if let Some(p) = d.get("post") {
        t.post = list(Some(p), "post")?.iter().map(fromhex).collect::<Result<_>>()?;
    }
    t.cell_commands = int_keyed(d.get("cell_commands"), "cell_commands", fromhex)?;
    t.stills = int_keyed(d.get("stills"), "stills", |v| match v {
        Json::Null => Ok(None),
        v => Ok(Some(num(v, "a still")?)),
    })?;
    let get_int = |k: &str| d.get(k).map_or(Ok(0), |v| int(v, k));
    t.uops = get_int("uops")?;
    t.next_pgc = get_int("next_pgc")?;
    t.prev_pgc = get_int("prev_pgc")?;
    t.up_pgc = get_int("up_pgc")?;
    t.buttons = list(d.get("buttons"), "buttons")?.iter().map(title_buttons_of).collect::<Result<_>>()?;
    Ok(t)
}

fn key_error<T>(key: &str) -> Result<T> {
    uncaught("KeyError", py::repr_str(key))
}

fn need<'a>(d: &'a Json, key: &str) -> Result<&'a Json> {
    match d.get(key) {
        Some(v) => Ok(v),
        None => key_error(key),
    }
}

fn val(v: &Json) -> Result<Val> {
    Ok(match v {
        Json::Null => Val::None,
        Json::Bool(b) => Val::Bool(*b),
        Json::Int(i) => Val::Int(*i),
        Json::Float(x) => Val::Float(*x),
        Json::Str(s) => Val::Str(s.clone()),
        Json::Arr(a) => Val::List(a.iter().map(val).collect::<Result<_>>()?),
        Json::Obj(_) => return type_error("a value"),
    })
}

/// tuple(v) of a list
fn vals(v: &Json, what: &str) -> Result<Vec<Val>> {
    match v {
        Json::Arr(a) => a.iter().map(val).collect(),
        _ => type_error(what),
    }
}

fn opt_vals(v: Option<&Json>, what: &str) -> Result<Option<Vec<Val>>> {
    match v {
        None | Some(Json::Null) => Ok(None),
        Some(v) => Ok(Some(vals(v, what)?)),
    }
}

fn ints(v: &Json, what: &str) -> Result<Vec<i64>> {
    list(Some(v), what)?.iter().map(|x| int(x, what)).collect()
}

fn rect(v: &Json) -> Result<(i64, i64, i64, i64)> {
    let r = ints(v, "a rectangle")?;
    if r.len() != 4 {
        return uncaught("ValueError", format!("wrong number of values to unpack (expected 4, got {})", r.len()));
    }
    Ok((r[0], r[1], r[2], r[3]))
}

fn overlay_of(v: Option<&Json>) -> Result<Option<Overlay>> {
    let d = match v {
        None | Some(Json::Null) => return Ok(None),
        Some(d) => d,
    };
    let (w, h) = (int(need(d, "width")?, "width")?, int(need(d, "height")?, "height")?);
    if d.get("rects").is_some() {
        let rects = list(d.get("rects"), "rects")?.iter().map(rect).collect::<Result<Vec<_>>>()?;
        let code = d.get("code").map_or(Ok(1), |c| int(c, "code"))?;
        return Ok(Some(Overlay::from_rects(w, h, &rects, code)?));
    }
    Ok(Some(Overlay::new(w, h, fromhex(need(d, "pixels")?)?)?))
}

fn button_of(d: &Json) -> Result<Button> {
    let get = |k: &str| d.get(k).map_or(Ok(0), |v| int(v, k));
    Ok(Button {
        rect: rect(need(d, "rect")?)?,
        command: fromhex(need(d, "command")?)?,
        up: get("up")?,
        down: get("down")?,
        left: get("left")?,
        right: get("right")?,
        auto: d.get("auto").is_some_and(|a| a.truthy()),
    })
}

fn title_buttons_of(d: &Json) -> Result<TitleButtons> {
    let get = |k: &str| d.get(k).map_or(Ok(0), |v| int(v, k));
    Ok(TitleButtons {
        start: num(need(d, "start")?, "start")?,
        end: match d.get("end") {
            None | Some(Json::Null) => None,
            Some(e) => Some(num(e, "end")?),
        },
        buttons: list(d.get("buttons"), "buttons")?.iter().map(button_of).collect::<Result<_>>()?,
        highlight: vals(need(d, "highlight")?, "highlight")?,
        select: vals(need(d, "select")?, "select")?,
        normal: opt_vals(d.get("normal"), "normal")?,
        overlay: overlay_of(d.get("overlay"))?,
        first_button: get("first_button")?,
        button_offset: get("button_offset")?,
    })
}

fn commands(v: Option<&Json>, what: &str) -> Result<Vec<Vec<u8>>> {
    list(v, what)?.iter().map(fromhex).collect()
}

fn menu_of(d: &Json) -> Result<Menu> {
    let mut m = Menu { stream: opt_str(d.get("stream"), "stream")?, ..Menu::default() };
    m.buttons = list(d.get("buttons"), "buttons")?.iter().map(button_of).collect::<Result<_>>()?;
    m.overlay = overlay_of(d.get("overlay"))?;
    if let Some(h) = d.get("highlight") {
        m.highlight = vals(h, "highlight")?;
    }
    if let Some(h) = d.get("select") {
        m.select = vals(h, "select")?;
    }
    m.normal = opt_vals(d.get("normal"), "normal")?;
    if let Some(c) = d.get("cells") {
        m.cells = list(Some(c), "cells")?.iter().map(|x| num(x, "a cell")).collect::<Result<_>>()?;
    }
    m.pre = commands(d.get("pre"), "pre")?;
    m.post = commands(d.get("post"), "post")?;
    m.entry = opt_str(d.get("entry"), "entry")?;
    let get = |k: &str| d.get(k).map_or(Ok(0), |v| int(v, k));
    m.first_button = get("first_button")?;
    m.button_offset = get("button_offset")?;
    m.uops = get("uops")?;
    m.still = d.get("still").map_or(Ok(Val::None), val)?;
    m.up = d.get("up").map_or(Ok(Val::Int(0)), val)?;
    m.letterbox_buttons = d.get("letterbox_buttons").map_or(Ok(Val::Bool(true)), val)?;
    Ok(m)
}

fn write_titleset(spec_path: &str, folder: &str) -> Result<String> {
    let text = String::from_utf8(mapped::read(spec_path)?)
        .or_else(|_| uncaught("UnicodeDecodeError", "'utf-8' codec can't decode the file"))?;
    let spec = json::parse(&text)?;
    let vts = spec.get("vts").map_or(Ok(1), |v| int(v, "vts"))?;
    let titles = list(spec.get("titles"), "titles")?.iter().map(title_of).collect::<Result<Vec<_>>>()?;
    let flag = |k: &str| spec.get(k).is_none_or(|v| v.truthy());
    let captions = match spec.get("captions") {
        None => (false, false),
        Some(Json::Arr(a)) if a.len() >= 2 => (a[0].truthy(), a[1].truthy()),
        Some(_) => return type_error("captions"),
    };
    let menus = list(spec.get("menus"), "menus")?.iter().map(menu_of).collect::<Result<Vec<_>>>()?;
    let language = match spec.get("language") {
        None => Some("en".to_string()),
        v => opt_str(v, "language")?,
    };
    let ts = titleset::write(folder, vts, &titles, &menus, &language, flag("pan_scan"), flag("letterbox"), captions)?;
    let mut out = vec![
        format!("titleset {} ifo {} vob {} sectors {}", ts.vts, ts.ifo_sectors, ts.vob_sectors, ts.sectors()),
        format!("menus {} menu_sectors {}", ts.menus, ts.menu_sectors),
        format!("files {}", ts.files.join(" ")),
    ];
    for w in &ts.titles {
        let programs: Vec<String> = w.programs.iter().map(|p| p.to_string()).collect();
        out.push(format!("title {} vob {} sectors {} first {} angles {} programs {} cells {} vobus {} end {}",
                         w.number, w.vob_id, w.sectors, w.first_sector, w.angles, programs.join(" "), w.cells.len(),
                         w.vobu_sectors.len(), w.end));
    }
    Ok(out.join("\n"))
}

fn read_spec(path: &str) -> Result<Json> {
    let text = String::from_utf8(mapped::read(path)?)
        .or_else(|_| uncaught("UnicodeDecodeError", "'utf-8' codec can't decode the file"))?;
    json::parse(&text)
}

fn cue_of(d: &Json) -> Result<Cue> {
    if let Some(b) = d.get("buttons") {
        let tb = title_buttons_of(b)?;
        let length = match d.get("length") {
            None | Some(Json::Null) => None,
            Some(l) => Some(num(l, "length")?),
        };
        return tb.cue(int(need(d, "width")?, "width")?, int(need(d, "height")?, "height")?, length);
    }
    let start = num(need(d, "start")?, "start")?;
    let end = num(need(d, "end")?, "end")?;
    let picture = overlay_of(Some(need(d, "picture")?))?.unwrap();
    let get = |k: &str| d.get(k).map_or(Ok(0), |v| int(v, k));
    let mut cue = Cue::new(start, end, picture, get("x")?, get("y")?);
    if let Some(c) = d.get("colours") {
        cue.colours = ints(c, "colours")?;
    }
    if let Some(c) = d.get("contrasts") {
        cue.contrasts = ints(c, "contrasts")?;
    }
    cue.forced = d.get("forced").is_some_and(|f| f.truthy());
    Ok(cue)
}

fn write_subtitles(spec_path: &str, out_path: &str) -> Result<String> {
    let spec = read_spec(spec_path)?;
    let streams = int_keyed(spec.get("streams"), "streams", |v| {
        list(Some(v), "cues")?.iter().map(cue_of).collect::<Result<Vec<_>>>()
    })?;
    let Json::Str(stream) = need(&spec, "stream")? else { return type_error("stream") };
    let data = mapped::read(stream)?;
    let lead = spec.get("lead").map_or(Ok(Num::Float(subtitles::LEAD)), |l| num(l, "lead"))?;
    if spec.get("memory").is_some_and(|m| m.truthy()) {
        let mut out = subtitles::Out::Mem(Vec::new());
        subtitles::mux(&data, &streams, lead, &mut out)?;
        let subtitles::Out::Mem(bytes) = out else { unreachable!() };
        std::fs::write(out_path, bytes).map_err(|e| os_error(&e, out_path))?;
    } else {
        let f = std::fs::File::create(out_path).map_err(|e| os_error(&e, out_path))?;
        let mut w = std::io::BufWriter::new(f);
        let result = subtitles::mux(&data, &streams, lead, &mut subtitles::Out::File(&mut w, out_path));
        w.flush().map_err(|e| os_error(&e, out_path))?;
        result?;
    }
    let size = std::fs::metadata(out_path).map_err(|e| os_error(&e, out_path))?.len() as usize;
    Ok(format!("packs {} added {}", size / ps::SECTOR, size / ps::SECTOR - data.len() / ps::SECTOR))
}

fn write_spu(spec_path: &str, out_path: &str) -> Result<String> {
    let spec = read_spec(spec_path)?;
    let unit = if let Some(raw) = spec.get("raw") {
        (0..int(raw, "raw")?).map(|i| ((7 * i + 3) % 256) as u8).collect::<Vec<u8>>()
    } else {
        let picture = overlay_of(Some(need(&spec, "picture")?))?.unwrap();
        let forced = spec.get("forced").is_none_or(|f| f.truthy());
        let colours = spec.get("colours").map_or(Ok(vec![0; 4]), |c| ints(c, "colours"))?;
        let contrasts = spec.get("contrasts").map_or(Ok(vec![0; 4]), |c| ints(c, "contrasts"))?;
        let at = match spec.get("at") {
            None | Some(Json::Null) => None,
            Some(a) => {
                let a = ints(a, "at")?;
                Some((a[0], a[1]))
            }
        };
        let stop = match spec.get("stop") {
            None | Some(Json::Null) => None,
            Some(s) => Some(num(s, "stop")?),
        };
        spu::encode(&picture, forced, &colours, &contrasts, at, stop)?
    };
    std::fs::write(out_path, &unit).map_err(|e| os_error(&e, out_path))?;
    let mut out = vec![format!("unit {}", unit.len())];
    if let Some(p) = spec.get("packs") {
        let get = |k: &str, d: i64| p.get(k).map_or(Ok(d), |v| int(v, k));
        let like = match p.get("like") {
            Some(l) => fromhex(l)?,
            None => vec![0, 0, 1, 0xba, 0x44, 0, 4, 0, 4, 1, 1, 0x89, 0xc3, 0xf8],
        };
        let (packs, scr) = spu::packs(&unit, get("pts", 90000)?, get("sub", 0x20)? as u8, get("scr", 0)?, &like)?;
        let path = format!("{out_path}.packs");
        std::fs::write(&path, packs.concat()).map_err(|e| os_error(&e, &path))?;
        out.push(format!("packs {} scr {scr}", packs.len()));
    }
    if spec.get("decode").is_some_and(|d| d.truthy()) {
        let ((x0, x1, y0, y1), pixels, cmds) = spu::decode(&unit)?;
        let sum: i64 = pixels.values().map(|&c| c as i64).sum();
        let hex: String = cmds.iter().map(|b| format!("{b:02x}")).collect();
        out.push(format!("area ({x0}, {x1}, {y0}, {y1}) pixels {} sum {sum} commands {hex}", pixels.len()));
        let first: Vec<String> = pixels.iter().take(8).map(|((x, y), c)| format!("{x},{y}={c}")).collect();
        out.push(format!("first {}", first.join(" ")));
    }
    Ok(out.join("\n"))
}

// -- the command line -----------------------------------------------------------------------

const USAGES: [(&str, &str); 5] = [
    ("scan", "scan [-h] [--packs] stream"),
    ("fill", "fill [-h] [--lbn LBN] [--uops UOPS] [--chapter CHAPTER] stream out"),
    ("titleset", "titleset [-h] spec folder"),
    ("subtitles", "subtitles [-h] spec out"),
    ("spu", "spu [-h] spec out"),
];

enum Parsed {
    Scan { stream: String, packs: bool },
    Fill { stream: String, out: String, lbn: i64, uops: i64, chapters: Vec<f64> },
    Titleset { spec: String, folder: String },
    Subtitles { spec: String, out: String },
    Spu { spec: String, out: String },
}

fn parse_args(args: &[String]) -> std::result::Result<Parsed, String> {
    let command = args[0].as_str();
    let mut positional = Vec::new();
    let (mut packs, mut lbn, mut uops, mut chapters) = (false, 0i64, 0i64, Vec::new());
    let mut i = 1;
    let mut only_positional = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if only_positional || !a.starts_with('-') || a == "-" || a.parse::<f64>().is_ok() {
            positional.push(a.clone());
            continue;
        }
        if a == "--" {
            only_positional = true;
            continue;
        }
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if a.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        let mut value = |name: &str| -> std::result::Result<String, String> {
            if let Some(v) = &inline {
                return Ok(v.clone());
            }
            match args.get(i) {
                Some(v) if !v.starts_with('-') || v.parse::<f64>().is_ok() => {
                    i += 1;
                    Ok(v.clone())
                }
                _ => Err(format!("argument {name}: expected one argument")),
            }
        };
        match (command, name.as_str()) {
            ("scan", "--packs") if inline.is_none() => packs = true,
            ("fill", "--lbn") => {
                let v = value("--lbn")?;
                lbn = v.trim().parse().map_err(|_| format!("argument --lbn: invalid int value: '{v}'"))?;
            }
            ("fill", "--uops") => {
                let v = value("--uops")?;
                uops = v.trim().parse().map_err(|_| format!("argument --uops: invalid int value: '{v}'"))?;
            }
            ("fill", "--chapter") => {
                let v = value("--chapter")?;
                chapters.push(v.trim().parse().map_err(|_| format!("argument --chapter: invalid float value: '{v}'"))?);
            }
            _ => return Err(format!("unrecognized arguments: {a}")),
        }
    }
    let want = match command {
        "scan" => 1,
        "titleset" | "fill" | "subtitles" | "spu" => 2,
        _ => unreachable!(),
    };
    if positional.len() < want {
        return Err("the following arguments are required".into());
    }
    if positional.len() > want {
        return Err(format!("unrecognized arguments: {}", positional[want..].join(" ")));
    }
    let mut p = positional.into_iter();
    Ok(match command {
        "scan" => Parsed::Scan { stream: p.next().unwrap(), packs },
        "fill" => Parsed::Fill { stream: p.next().unwrap(), out: p.next().unwrap(), lbn, uops, chapters },
        "subtitles" => Parsed::Subtitles { spec: p.next().unwrap(), out: p.next().unwrap() },
        "spu" => Parsed::Spu { spec: p.next().unwrap(), out: p.next().unwrap() },
        _ => Parsed::Titleset { spec: p.next().unwrap(), folder: p.next().unwrap() },
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || !USAGES.iter().any(|u| u.0 == args[0]) {
        return vtskit_main(&args);
    }
    if args[1..].iter().any(|a| a == "-h" || a == "--help") {
        let usage = USAGES.iter().find(|u| u.0 == args[0]).unwrap().1;
        println!("usage: vtskit {usage}");
        return ExitCode::SUCCESS;
    }
    let parsed = match parse_args(&args) {
        Ok(p) => p,
        Err(msg) => {
            let usage = USAGES.iter().find(|u| u.0 == args[0]).unwrap().1;
            return usage_error("vtskit", usage, &msg);
        }
    };
    let result = match parsed {
        Parsed::Scan { stream, packs } => scan(&stream, packs),
        Parsed::Fill { stream, out, lbn, uops, chapters } => fill(&stream, &out, lbn, uops, &chapters),
        Parsed::Titleset { spec, folder } => write_titleset(&spec, &folder),
        Parsed::Subtitles { spec, out } => write_subtitles(&spec, &out),
        Parsed::Spu { spec, out } => write_spu(&spec, &out),
    };
    match result {
        Ok(text) => {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{text}");
            ExitCode::SUCCESS
        }
        Err(Error::Uncaught(kind, msg)) => {
            eprintln!("Traceback (most recent call last):\n  (the Rust implementation stands in for Python's traceback)\n{kind}: {msg}");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("vtskit: error: {e}");
            ExitCode::from(1)
        }
    }
}
