//! Write the video manager: VIDEO_TS.IFO and its BUP, and VIDEO_TS.VOB
//! when the disc has menus there (vtskit/vmg.py, ported line by line).
//!
//! The VMG IFO (https://dvdnav.mplayerhq.hu/dvdinfo/ ifo.html,
//! ifo_vmg.html): the VMGI_MAT header with the first-play program chain
//! after it, TT_SRPT, VTS_ATRT and, with menus, VMGM_PGCI_UT, VMGM_C_ADT
//! and VMGM_VOBU_ADMAP, each at a sector. The choices the descriptions
//! leave open are dvdauthor's, as the Python module's docstring lists them.

use std::path::Path;

use crate::errors::{os_error, vts, Result};
use crate::menu::Menu;
use crate::nav;
use crate::ps::SECTOR;
use crate::py;
use crate::titleset::{menu_domain, pad, Titleset, VOB_FILE_SECTORS};
use crate::vm::{self, Item, Op};

pub const VMG_SECTORS: i64 = 32;

fn sectors_of(len: usize) -> i64 {
    len.div_ceil(SECTOR) as i64
}

/// Write VIDEO_TS.IFO and VIDEO_TS.BUP (and VIDEO_TS.VOB) for the
/// titlesets (numbered 1, 2, ... in order) and the VMG's menus. Returns
/// the sectors of the whole VIDEO_TS, VMG first.
#[allow(clippy::too_many_arguments)]
pub fn write(folder: &str, titlesets: &[Titleset], menus: &[Menu], first_play: Option<Vec<Vec<u8>>>,
             language: &Option<String>, provider: &str, pal: Option<bool>, pan_scan: bool, letterbox: bool)
             -> Result<i64> {
    if titlesets.is_empty() {
        return vts("a disc has at least one titleset");
    }
    if titlesets.iter().enumerate().any(|(k, t)| t.vts != k as i64 + 1) {
        return vts("titlesets are numbered 1, 2, ... in order");
    }
    if titlesets.iter().map(|t| t.titles.len()).sum::<usize>() > 99 {
        return vts("a disc has at most 99 titles");
    }
    for m in menus {
        if !matches!(m.entry.as_deref(), None | Some("title")) {
            let e = m.entry.as_ref().unwrap();
            return vts(format!("a VMG menu answers the Title key or none, not {}", py::repr_str(e)));
        }
    }
    let first_play: Vec<Vec<u8>> = match first_play {
        Some(f) => f,
        None => {
            let ins = if !menus.is_empty() {
                vm::jump_ss_vmgm_menu(&Op::num(vm::MENU_TITLE))?
            } else if titlesets[0].menus != 0 {
                vm::jump_ss_vtsm(&Op::num(1), &Op::num(1), &Op::num(vm::MENU_ROOT))?
            } else {
                vm::jump_tt(&Op::num(1))?
            };
            vm::assemble(&[Item::Ins(ins)])?.into_iter().map(|c| c.to_vec()).collect()
        }
    };
    if first_play.iter().any(|c| c.len() != 8) {
        return vts("a VM command is 8 bytes");
    }
    if !(1..=128).contains(&first_play.len()) {
        return vts("the first-play chain has 1 to 128 commands");
    }
    let mut prov: Vec<u8> = provider.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).take(32).collect();
    prov.resize(32, 0);
    let pal = pal.unwrap_or_else(|| titlesets[0].titles[0].stream().frame == Some(3600.0));
    let frame = if pal { 3600.0 } else { 3003.0 };

    // the first-play program chain: no cells, pre commands only
    let mut fp = vec![0u8; 0xEC];
    fp[4..8].copy_from_slice(&nav::elapsed(0, frame)?);
    py::put_u16(&mut fp, 0xE4, 0xEC)?;
    let n = first_play.len() as i64;
    for v in [n, 0, 0, 8 + 8 * n - 1] {
        fp.extend_from_slice(&py::u16_be(v)?);
    }
    for c in &first_play {
        fp.extend_from_slice(c);
    }

    let domain = if menus.is_empty() {
        None
    } else {
        // (a video manager whose menus are commands alone: dvdauthor marks
        // the picture format 0xFFF8)
        Some(menu_domain(menus, language, 0, pan_scan, letterbox, Some(frame), Some([0xFF, 0xF8]), true)?)
    };
    let menu_sectors = domain.as_ref().map_or(0, |d| d.sectors());
    if menu_sectors > VOB_FILE_SECTORS {
        return vts("the VMG menus are larger than one VOB file");
    }

    // the tables, each at a sector
    let mut order: Vec<&str> = vec!["tt_srpt"];
    if domain.is_some() {
        order.push("vmgm_pgci_ut");
    }
    order.push("vts_atrt");
    if domain.is_some() {
        order.extend(["vmgm_c_adt", "vmgm_admap"]);
    }
    let mut head = vec![0u8; 0x400];
    head.extend_from_slice(&fp);
    let head = pad(head);
    let mut ifo_sectors = (head.len() / SECTOR) as i64;
    if let Some(d) = &domain {
        for t in [&d.pgci_ut, &d.c_adt, &d.admap] {
            ifo_sectors += sectors_of(t.len());
        }
    }
    let titles: usize = titlesets.iter().map(|t| t.titles.len()).sum();
    ifo_sectors += sectors_of(8 + 12 * titles);
    ifo_sectors += sectors_of(8 + (4 + 8 + 0x300) * titlesets.len());
    let vmg_sectors = (2 * ifo_sectors + menu_sectors).max(VMG_SECTORS);

    // TT_SRPT: the titles of the disc
    let mut entries = Vec::new();
    let mut start = vmg_sectors;
    let mut count = 0;
    for ts in titlesets {
        for t in &ts.titles {
            count += 1;
            entries.push(py::byte(0x3C | (t.uops & 3))?);
            entries.push(py::byte(t.angles as i64)?);
            entries.extend_from_slice(&py::u16_be(if t.programs.is_empty() { 1 } else { t.programs.len() as i64 })?);
            entries.extend_from_slice(&[0, 0]);
            entries.push(py::byte(ts.vts)?);
            entries.push(py::byte(t.number)?);
            entries.extend_from_slice(&py::u32_be(start)?);
        }
        start += ts.sectors();
    }
    let mut tt_srpt = Vec::new();
    tt_srpt.extend_from_slice(&py::u16_be(count)?);
    tt_srpt.extend_from_slice(&[0, 0]);
    tt_srpt.extend_from_slice(&py::u32_be(8 + entries.len() as i64 - 1)?);
    tt_srpt.extend(entries);

    // VTS_ATRT: each titleset's attributes
    let mut atrs = Vec::new();
    for ts in titlesets {
        if ts.attributes.len() != 0x300 {
            return vts(format!("titleset {}: attributes are 0x300 bytes", ts.vts));
        }
        let mut a = py::u32_be(8 + 0x300 - 1)?.to_vec();
        a.extend_from_slice(&[0, 0, 0, 0]);
        a.extend_from_slice(&ts.attributes);
        atrs.push(a);
    }
    let mut offsets = Vec::new();
    let mut o = 8 + 4 * atrs.len() as i64;
    for a in &atrs {
        offsets.push(o);
        o += a.len() as i64;
    }
    let mut vts_atrt = Vec::new();
    vts_atrt.extend_from_slice(&py::u16_be(atrs.len() as i64)?);
    vts_atrt.extend_from_slice(&[0, 0]);
    vts_atrt.extend_from_slice(&py::u32_be(o - 1)?);
    for off in offsets {
        vts_atrt.extend_from_slice(&py::u32_be(off)?);
    }
    for a in atrs {
        vts_atrt.extend(a);
    }

    let table = |name: &str| -> Vec<u8> {
        match name {
            "tt_srpt" => pad(tt_srpt.clone()),
            "vts_atrt" => pad(vts_atrt.clone()),
            "vmgm_pgci_ut" => pad(domain.as_ref().unwrap().pgci_ut.clone()),
            "vmgm_c_adt" => pad(domain.as_ref().unwrap().c_adt.clone()),
            _ => pad(domain.as_ref().unwrap().admap.clone()),
        }
    };
    let tables: Vec<Vec<u8>> = order.iter().map(|n| table(n)).collect();
    let mut sectors = (head.len() / SECTOR) as i64;
    let mut pointers: Vec<(&str, i64)> = Vec::new();
    for (name, t) in order.iter().zip(&tables) {
        pointers.push((name, sectors));
        sectors += (t.len() / SECTOR) as i64;
    }
    let at = |name: &str| pointers.iter().find(|(n, _)| *n == name).map_or(0, |(_, s)| *s);
    if sectors != ifo_sectors {
        return vts("the title table or the attributes are not the size counted");
    }
    let mut mat = head;
    mat[..12].copy_from_slice(b"DVDVIDEO-VMG");
    py::put_u32(&mut mat, 0x0C, vmg_sectors - 1)?;
    py::put_u32(&mut mat, 0x1C, sectors - 1)?;
    py::put_u16(&mut mat, 0x20, 0x0011)?;
    py::put_u16(&mut mat, 0x26, 1)?;
    py::put_u16(&mut mat, 0x28, 1)?;
    py::put_u8(&mut mat, 0x2A, 1)?; // one volume, this is it, side 1
    py::put_u16(&mut mat, 0x3E, titlesets.len() as i64)?;
    mat[0x40..0x60].copy_from_slice(&prov);
    py::put_u32(&mut mat, 0x80, 0x400 + fp.len() as i64 - 1)?;
    py::put_u32(&mut mat, 0x84, 0x400)?;
    py::put_u32(&mut mat, 0xC0, if domain.is_some() { sectors } else { 0 })?;
    py::put_u32(&mut mat, 0xC4, at("tt_srpt"))?;
    py::put_u32(&mut mat, 0xC8, at("vmgm_pgci_ut"))?;
    py::put_u32(&mut mat, 0xCC, 0)?;
    py::put_u32(&mut mat, 0xD0, at("vts_atrt"))?;
    py::put_u32(&mut mat, 0xD8, at("vmgm_c_adt"))?;
    py::put_u32(&mut mat, 0xDC, at("vmgm_admap"))?;
    let attributes = domain.as_ref().map_or(vec![0u8; 0x100], |d| d.attributes.clone());
    mat[0x100..0x200].copy_from_slice(&attributes);
    let mut ifo = mat;
    for t in &tables {
        ifo.extend_from_slice(t);
    }

    std::fs::create_dir_all(folder).map_err(|e| os_error(&e, folder))?;
    for name in ["VIDEO_TS.IFO", "VIDEO_TS.BUP"] {
        let path = Path::new(folder).join(name);
        std::fs::write(&path, &ifo).map_err(|e| os_error(&e, &path.to_string_lossy()))?;
    }
    if menu_sectors != 0 {
        let path = Path::new(folder).join("VIDEO_TS.VOB");
        std::fs::write(&path, domain.as_ref().unwrap().vob()).map_err(|e| os_error(&e, &path.to_string_lossy()))?;
    }
    Ok(start)
}
