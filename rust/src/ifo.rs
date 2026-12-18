//! Read the chapters of a DVD-Video disc from its IFO files
//! (vtskit/ifo.py, ported line by line): where each chapter of each title
//! starts, as a sector of the disc. Read-only.

use crate::errors::{os_error, uncaught, vts, Error, Result};

const SECTOR: i64 = 2048;

/// struct.unpack_from(">H" or ">I", b, o) for an offset that is not negative.
fn unpack(b: &[u8], o: i64, size: i64) -> std::result::Result<i64, String> {
    if o + size > b.len() as i64 {
        return Err(format!("unpack_from requires a buffer of at least {} bytes for unpacking {size} bytes at offset {o} \
                            (actual buffer size is {})", o + size, b.len()));
    }
    let o = o as usize;
    Ok(b[o..o + size as usize].iter().fold(0i64, |v, x| v << 8 | *x as i64))
}

fn u16_(b: &[u8], o: i64) -> std::result::Result<i64, String> {
    unpack(b, o, 2)
}

fn u32_(b: &[u8], o: i64) -> std::result::Result<i64, String> {
    unpack(b, o, 4)
}

/// A read failed (struct.error, its message) or a check did (VtsError).
enum Fail {
    Struct(String),
    Vts(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail::Struct(s)
    }
}

fn check(b: &[u8], o: i64, size: i64, what: &str) -> std::result::Result<(), Fail> {
    if o < 0 || o + size > b.len() as i64 {
        return Err(Fail::Vts(format!("{what} is outside the IFO ({o} of {} bytes)", b.len())));
    }
    Ok(())
}

/// The chapters of a VTS_NN_0.IFO: [(title number in the titleset,
/// chapter, first sector)], the sector relative to the title VOBs.
pub fn chapter_cells(ifo: &[u8]) -> Result<Vec<(i64, i64, i64)>> {
    if ifo.len() < 12 || &ifo[..12] != b"DVDVIDEO-VTS" {
        return vts("not a titleset IFO");
    }
    let inner = || -> std::result::Result<Vec<(i64, i64, i64)>, Fail> {
        let ptt = u32_(ifo, 0xC8)? * SECTOR;
        let pgcit = u32_(ifo, 0xCC)? * SECTOR;
        check(ifo, ptt, 8, "the chapter table")?;
        check(ifo, pgcit, 8, "the program chain table")?;
        let ntitles = u16_(ifo, ptt)?;
        let end = ptt + u32_(ifo, ptt + 4)? + 1;
        let mut offsets = Vec::new();
        for k in 0..ntitles {
            offsets.push(ptt + u32_(ifo, ptt + 8 + 4 * k)?);
        }
        offsets.push(end);
        let mut out = Vec::new();
        for ttn in 1..=ntitles {
            let (a, b) = (offsets[ttn as usize - 1], offsets[ttn as usize]);
            let mut o = a;
            let mut ch = 0;
            while o < b - 3 {
                ch += 1;
                let (pgcn, pgn) = (u16_(ifo, o)?, u16_(ifo, o + 2)?);
                if pgcn < 1 || pgn < 1 {
                    return Err(Fail::Vts(format!("title {ttn} chapter {ch} points at no program")));
                }
                let pgc = pgcit + u32_(ifo, pgcit + 8 + 8 * (pgcn - 1) + 4)?;
                check(ifo, pgc, 0xEC, &format!("program chain {pgcn}"))?;
                // (dvdinfo pgc.html: the counts of programs and cells)
                let (programs, cells) = (ifo[pgc as usize + 2] as i64, ifo[pgc as usize + 3] as i64);
                if pgn > programs {
                    return Err(Fail::Vts(format!(
                        "title {ttn} chapter {ch} points at program {pgn} of program chain {pgcn}, which has {programs}")));
                }
                let entry = pgc + u16_(ifo, pgc + 0xE6)? + pgn - 1;
                check(ifo, entry, 1, &format!("program {pgn} of program chain {pgcn}"))?;
                let cell = ifo[entry as usize] as i64; // the program's entry cell
                if !(1..=cells).contains(&cell) {
                    return Err(Fail::Vts(format!(
                        "program {pgn} of program chain {pgcn} enters cell {cell}, which has {cells}")));
                }
                let cpb = pgc + u16_(ifo, pgc + 0xE8)? + 24 * (cell - 1);
                check(ifo, cpb, 24, &format!("cell {cell} of program chain {pgcn}"))?;
                out.push((ttn, ch, u32_(ifo, cpb + 8)?));
                o += 4;
            }
        }
        Ok(out)
    };
    match inner() {
        Ok(v) => Ok(v),
        Err(Fail::Vts(m)) => Err(Error::Vts(m)),
        Err(Fail::Struct(m)) => vts(format!("damaged titleset IFO: {m}")),
    }
}

/// The IFO files of a disc, by name, as read_folder gives them.
pub type Ifos = Vec<(String, Vec<u8>)>;

fn get<'a>(files: &'a Ifos, name: &str) -> Option<&'a [u8]> {
    files.iter().find(|(n, _)| n == name).map(|(_, b)| b.as_slice())
}

/// {titleset: sector of its title VOBs, relative to VIDEO_TS.IFO}, in the
/// title table's order.
pub fn vts_bases(files: &Ifos) -> Result<Vec<(i64, i64)>> {
    let vmg = get(files, "VIDEO_TS.IFO").unwrap_or(b"");
    if vmg.len() < 12 || &vmg[..12] != b"DVDVIDEO-VMG" {
        return vts("VIDEO_TS.IFO is not a DVD-Video IFO");
    }
    let inner = || -> std::result::Result<Vec<(i64, i64)>, Fail> {
        let tt = u32_(vmg, 0xC4)? * SECTOR;
        check(vmg, tt, 8, "the title table")?;
        let mut starts: Vec<(i64, i64)> = Vec::new();
        for k in 0..u16_(vmg, tt)? {
            let o = tt + 8 + 12 * k;
            check(vmg, o, 12, &format!("title {} of the title table", k + 1))?;
            let (v, s) = (vmg[(o + 6) as usize] as i64, u32_(vmg, o + 8)?);
            match starts.iter_mut().find(|(x, _)| *x == v) {
                Some(e) => e.1 = s,
                None => starts.push((v, s)),
            }
        }
        Ok(starts)
    };
    let starts = match inner() {
        Ok(v) => v,
        Err(Fail::Vts(m)) => return vts(m),
        Err(Fail::Struct(m)) => return vts(format!("damaged VIDEO_TS.IFO: {m}")),
    };
    let mut out = Vec::new();
    for (v, start) in starts {
        let name = format!("VTS_{v:02}_0.IFO");
        let Some(ifo) = get(files, &name) else {
            return vts(format!("the title table names titleset {v}, and {name} is missing"));
        };
        if let Err(Fail::Vts(m)) = check(ifo, 0xC4, 4, &format!("where the title VOBs start in {name}")) {
            return vts(m);
        }
        match u32_(ifo, 0xC4) {
            Ok(base) => out.push((v, start + base)),
            Err(m) => return uncaught("struct.error", m),
        }
    }
    Ok(out)
}

/// Every chapter on the disc: [(titleset, title, chapter, sector relative
/// to VIDEO_TS.IFO)], in disc order.
pub fn chapters(files: &Ifos) -> Result<Vec<(i64, i64, i64, i64)>> {
    let mut bases = vts_bases(files)?;
    bases.sort();
    let mut out = Vec::new();
    for (v, base) in bases {
        for (ttn, ch, s) in chapter_cells(get(files, &format!("VTS_{v:02}_0.IFO")).unwrap())? {
            out.push((v, ttn, ch, base + s));
        }
    }
    out.sort_by_key(|c| c.3);
    Ok(out)
}

/// The IFO files of a VIDEO_TS folder, in the folder's order.
pub fn read_folder(video_ts: &str) -> Result<Ifos> {
    let mut out = Vec::new();
    let dir = std::fs::read_dir(video_ts).map_err(|e| os_error(&e, video_ts))?;
    for entry in dir {
        let entry = entry.map_err(|e| os_error(&e, video_ts))?;
        let n = entry.file_name().to_string_lossy().to_string();
        if n == "VIDEO_TS.IFO" || (n.starts_with("VTS_") && n.ends_with("_0.IFO")) {
            let path = std::path::Path::new(video_ts).join(&n);
            let data = std::fs::read(&path).map_err(|e| os_error(&e, &path.to_string_lossy()))?;
            match out.iter_mut().find(|(k, _): &&mut (String, Vec<u8>)| *k == n) {
                Some(e) => e.1 = data,
                None => out.push((n, data)),
            }
        }
    }
    Ok(out)
}
