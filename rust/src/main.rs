//! The `vtskit` command: `contract` and `--version` as the Python package's
//! `python -m vtskit` gives them, and the ported layers as the test driver
//! `tests/parity_cli.py` gives them:
//!
//!   vtskit scan STREAM [--packs]
//!   vtskit fill STREAM OUT [--lbn N] [--uops N] [--chapter SECONDS ...]
//!   vtskit titleset SPEC.json FOLDER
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
use vtskit::py::{self, Num};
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
    nav::fill(&mut buf, &cells, lbn, uops, &st, None, &none, &Default::default())?;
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
    Ok(t)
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
    let ts = titleset::write(folder, vts, &titles, flag("pan_scan"), flag("letterbox"), captions)?;
    let mut out = vec![
        format!("titleset {} ifo {} vob {} sectors {}", ts.vts, ts.ifo_sectors, ts.vob_sectors, ts.sectors()),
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

// -- the command line -----------------------------------------------------------------------

const USAGES: [(&str, &str); 3] = [
    ("scan", "scan [-h] [--packs] stream"),
    ("fill", "fill [-h] [--lbn LBN] [--uops UOPS] [--chapter CHAPTER] stream out"),
    ("titleset", "titleset [-h] spec folder"),
];

enum Parsed {
    Scan { stream: String, packs: bool },
    Fill { stream: String, out: String, lbn: i64, uops: i64, chapters: Vec<f64> },
    Titleset { spec: String, folder: String },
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
        "titleset" | "fill" => 2,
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
        _ => Parsed::Titleset { spec: p.next().unwrap(), folder: p.next().unwrap() },
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || !["scan", "fill", "titleset"].contains(&args[0].as_str()) {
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
