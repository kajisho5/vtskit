//! The DVD virtual machine's instructions as 8-byte commands
//! (vtskit/vm.py, ported line by line).
//!
//! The encoding is https://dvdnav.mplayerhq.hu/dvdinfo/vmi.html (types 0
//! to 3). `assemble` turns instructions, `If` and `Any` blocks, labels and
//! gotos into commands the way the Python module does: an instruction that
//! can carry a comparison takes it, otherwise `If` becomes a Goto past its
//! body, a NOP gives a last Goto a line to land on, and a Set followed by a
//! Link within the domain becomes one command.

use std::collections::HashMap;
use std::fmt;

use crate::errors::{uncaught, vts, Result};
use crate::pyint::Int;

/// An operand as Python passes it: a register (vm.Register), a number (an
/// int of any size), or a word of a command text that reached a number's
/// place (a str: comparing it with an int raises TypeError).
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Reg(u8),
    Imm(Int),
    Word(String),
}

impl Op {
    pub fn num(v: i64) -> Op {
        Op::Imm(Int::small(v))
    }

    pub fn is_reg(&self) -> bool {
        matches!(self, Op::Reg(_))
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Op::Reg(c) if *c >= 0x80 => write!(f, "SPRM({})", c - 0x80),
            Op::Reg(c) => write!(f, "GPRM({c})"),
            Op::Imm(v) => write!(f, "{v}"),
            Op::Word(w) => write!(f, "{w}"),
        }
    }
}

fn type_error<T>() -> Result<T> {
    uncaught("TypeError", "'<=' not supported between instances of 'int' and 'str'")
}

/// GPRM(n)
pub fn gprm(n: &Op) -> Result<Op> {
    let v = value_of(n)?;
    if !v.within(0, 15) {
        return vts(format!("GPRM {n}: general registers are 0 to 15"));
    }
    Ok(Op::Reg(v.as_i64().unwrap() as u8))
}

/// SPRM(n)
pub fn sprm(n: &Op) -> Result<Op> {
    let v = value_of(n)?;
    if !v.within(0, 23) {
        return vts(format!("SPRM {n}: system registers are 0 to 23"));
    }
    Ok(Op::Reg(0x80 + v.as_i64().unwrap() as u8))
}

/// An operand's value as an int (a register is its code).
fn value_of(v: &Op) -> Result<Int> {
    match v {
        Op::Reg(c) => Ok(Int::small(*c as i64)),
        Op::Imm(i) => Ok(i.clone()),
        Op::Word(_) => type_error(),
    }
}

// comparisons (vmi.html, "CMP op")
pub const BC: i64 = 1;
pub const EQ: i64 = 2;
pub const NE: i64 = 3;
pub const GE: i64 = 4;
pub const GT: i64 = 5;
pub const LE: i64 = 6;
pub const LT: i64 = 7;

fn inverse_op(op: i64) -> Option<i64> {
    match op {
        EQ => Some(NE),
        NE => Some(EQ),
        GE => Some(LT),
        LT => Some(GE),
        GT => Some(LE),
        LE => Some(GT),
        _ => None,
    }
}

// set operations ("SET op")
pub const MOV: i64 = 1;
pub const ADD: i64 = 3;
pub const SUB: i64 = 4;
pub const MUL: i64 = 5;
pub const DIV: i64 = 6;
pub const MOD: i64 = 7;
pub const RND: i64 = 8;
pub const AND: i64 = 9;
pub const OR: i64 = 10;
pub const XOR: i64 = 11;
// the Link subset
pub const TOP_CELL: i64 = 1;
pub const NEXT_CELL: i64 = 2;
pub const PREV_CELL: i64 = 3;
pub const TOP_PG: i64 = 5;
pub const NEXT_PG: i64 = 6;
pub const PREV_PG: i64 = 7;
pub const TOP_PGC: i64 = 9;
pub const NEXT_PGC: i64 = 10;
pub const PREV_PGC: i64 = 11;
pub const GOUP_PGC: i64 = 12;
pub const TAIL_PGC: i64 = 13;
pub const RSM: i64 = 16;
// menus, for JumpSS and CallSS
pub const MENU_TITLE: i64 = 2;
pub const MENU_ROOT: i64 = 3;
pub const MENU_SUBPICTURE: i64 = 4;
pub const MENU_AUDIO: i64 = 5;
pub const MENU_ANGLE: i64 = 6;
pub const MENU_PTT: i64 = 7;

/// `a` (a register) compared with `b` (a register or a 16-bit number).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Condition {
    pub op: i64,
    pub a: u8,
    pub b: Cb,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cb {
    Reg(u8),
    Imm(u16),
}

impl Condition {
    /// Condition(op, a, b), with its checks.
    pub fn new(op: i64, a: &Op, b: &Op) -> Result<Condition> {
        if inverse_op(op).is_none() && op != BC {
            return vts(format!("comparison {op} is not one of BC, EQ, NE, GE, GT, LE, LT"));
        }
        let Op::Reg(a) = a else {
            return vts("the first operand of a comparison is a register");
        };
        let b = match b {
            Op::Reg(c) => Cb::Reg(*c),
            Op::Word(_) => return type_error(),
            Op::Imm(v) => {
                if !v.within(0, 0xFFFF) {
                    return vts(format!("{v} does not fit a 16-bit value"));
                }
                Cb::Imm(v.as_i64().unwrap() as u16)
            }
        };
        Ok(Condition { op, a: *a, b })
    }

    pub fn immediate(&self) -> bool {
        matches!(self.b, Cb::Imm(_))
    }

    pub fn inverse(&self) -> Result<Condition> {
        match inverse_op(self.op) {
            None => vts("a bitwise comparison has no opposite"),
            Some(op) => Ok(Condition { op, ..*self }),
        }
    }
}

/// compare(a, op, b)
pub fn compare(a: &Op, op: i64, b: &Op) -> Result<Condition> {
    Condition::new(op, a, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Special,
    Link,
    Jump,
    Set,
    Gprm,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Special => "special",
            Kind::Link => "link",
            Kind::Jump => "jump",
            Kind::Set => "set",
            Kind::Gprm => "gprm",
        }
    }

    /// (byte of cr1, byte of cr2, byte of the immediate, immediate allowed)
    fn slots(self) -> (usize, usize, usize, bool) {
        match self {
            Kind::Special | Kind::Link => (3, 5, 4, true),
            Kind::Jump | Kind::Set => (6, 7, 0, false),
            Kind::Gprm => (2, 7, 6, true),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instruction {
    pub kind: Kind,
    pub body: [u8; 8],
    pub condition: Option<Condition>,
}

impl Instruction {
    pub fn encode(&self) -> Result<[u8; 8]> {
        let mut out = self.body;
        if let Some(c) = self.condition {
            let (cr1, cr2, imm, allowed) = self.kind.slots();
            out[1] |= (c.op << 4) as u8;
            out[cr1] = c.a;
            match c.b {
                Cb::Imm(v) => {
                    if !allowed {
                        return vts(format!("a {} instruction compares registers only", self.kind.name()));
                    }
                    out[1] |= 0x80;
                    out[imm..imm + 2].copy_from_slice(&v.to_be_bytes());
                }
                Cb::Reg(r) => out[cr2] = r,
            }
        }
        Ok(out)
    }

    /// This instruction made conditional.
    pub fn when(&self, condition: Condition) -> Result<Instruction> {
        if self.condition.is_some() {
            return vts("the instruction already has a comparison");
        }
        if self.kind == Kind::Set && self.body[1] & 0x0F != 0 {
            return vts("a set instruction with a link cannot also compare");
        }
        if condition.immediate() && !self.kind.slots().3 {
            return vts(format!("a {} instruction compares registers only", self.kind.name()));
        }
        Ok(Instruction { kind: self.kind, body: self.body, condition: Some(condition) })
    }
}

fn ins(kind: Kind, bytes: &[u8]) -> Instruction {
    let mut body = [0u8; 8];
    body[..bytes.len()].copy_from_slice(bytes);
    Instruction { kind, body, condition: None }
}

fn check(name: &str, value: &Op, low: i64, high: i64) -> Result<i64> {
    let v = value_of(value)?;
    if !v.within(low, high) {
        return vts(format!("{name} {value}: {low} to {high}"));
    }
    Ok(v.as_i64().unwrap())
}

fn h(v: i64) -> [u8; 2] {
    (v as u16).to_be_bytes()
}

// --- type 0: special -------------------------------------------------------

pub fn nop() -> Instruction {
    ins(Kind::Special, &[0, 0])
}

pub fn goto(line: &Op) -> Result<Instruction> {
    Ok(ins(Kind::Special, &[0, 1, 0, 0, 0, 0, 0, check("line", line, 1, 255)? as u8]))
}

pub fn break_() -> Instruction {
    ins(Kind::Special, &[0, 2])
}

/// The 8 bytes of a command whose list now begins `by` lines further on: the
/// line a Goto (or a SetTmpPML) names moves with it.
pub fn moved(command: &[u8], by: u8) -> Vec<u8> {
    let mut c = command.to_vec();
    if c.len() == 8 && c[0] >> 5 == 0 && matches!(c[1] & 0x0F, 1 | 3) {
        c[7] = c[7].saturating_add(by);
    }
    c
}

// --- type 1, Direct 0: links within the domain ------------------------------

fn button_bits(button: &Op) -> Result<i64> {
    Ok(check("button", button, 0, 63)? << 10)
}

fn link_body(cmd: u8, last: i64) -> Instruction {
    let l = h(last);
    ins(Kind::Link, &[0x20, cmd, 0, 0, 0, 0, l[0], l[1]])
}

pub fn link(subset: &Op, button: &Op) -> Result<Instruction> {
    let known = [TOP_CELL, NEXT_CELL, PREV_CELL, TOP_PG, NEXT_PG, PREV_PG, TOP_PGC, NEXT_PGC, PREV_PGC, GOUP_PGC,
                 TAIL_PGC, RSM];
    let s = match subset {
        Op::Reg(c) => Some(*c as i64),
        Op::Imm(v) => v.as_i64(),
        Op::Word(_) => None,
    };
    let Some(s) = s.filter(|s| known.contains(s)) else {
        return vts(format!("{subset} is not a Link subset code"));
    };
    Ok(link_body(1, button_bits(button)? | s))
}

pub fn link_pgcn(pgcn: &Op) -> Result<Instruction> {
    Ok(link_body(4, check("PGC", pgcn, 1, 32767)?))
}

pub fn link_pttn(pttn: &Op, button: &Op) -> Result<Instruction> {
    let b = button_bits(button)?;
    Ok(link_body(5, b | check("PTT", pttn, 1, 99)?))
}

pub fn link_pgn(pgn: &Op, button: &Op) -> Result<Instruction> {
    let b = button_bits(button)?;
    Ok(link_body(6, b | check("program", pgn, 1, 255)?))
}

pub fn link_cn(cn: &Op, button: &Op) -> Result<Instruction> {
    let b = button_bits(button)?;
    Ok(link_body(7, b | check("cell", cn, 1, 255)?))
}

// --- type 1, Direct 1: jumps and calls between domains -----------------------

pub fn exit() -> Instruction {
    ins(Kind::Jump, &[0x30, 1])
}

pub fn jump_tt(ttn: &Op) -> Result<Instruction> {
    Ok(ins(Kind::Jump, &[0x30, 2, 0, 0, 0, check("title", ttn, 1, 99)? as u8]))
}

pub fn jump_vts_tt(ttn: &Op) -> Result<Instruction> {
    Ok(ins(Kind::Jump, &[0x30, 3, 0, 0, 0, check("title", ttn, 1, 99)? as u8]))
}

pub fn jump_vts_ptt(ttn: &Op, pttn: &Op) -> Result<Instruction> {
    let p = h(check("PTT", pttn, 1, 1023)?);
    let t = check("title", ttn, 1, 99)? as u8;
    Ok(ins(Kind::Jump, &[0x30, 5, p[0], p[1], 0, t, 0, 0]))
}

pub fn jump_ss_fp() -> Instruction {
    ins(Kind::Jump, &[0x30, 6])
}

pub fn jump_ss_vmgm_menu(menu: &Op) -> Result<Instruction> {
    Ok(ins(Kind::Jump, &[0x30, 6, 0, 0, 0, 0x40 | check("menu", menu, 2, 7)? as u8]))
}

pub fn jump_ss_vmgm_pgc(pgcn: &Op) -> Result<Instruction> {
    let p = h(check("PGC", pgcn, 1, 32767)?);
    Ok(ins(Kind::Jump, &[0x30, 6, p[0], p[1], 0, 0xC0, 0, 0]))
}

pub fn jump_ss_vtsm(vts_: &Op, ttn: &Op, menu: &Op) -> Result<Instruction> {
    let t = h(check("title", ttn, 1, 99)?);
    let v = check("titleset", vts_, 1, 99)? as u8;
    let m = 0x80 | check("menu", menu, 2, 7)? as u8;
    Ok(ins(Kind::Jump, &[0x30, 6, t[0], t[1], v, m, 0, 0]))
}

fn call(rsm_cell: &Op, byte5: u8, pgcn: i64) -> Result<Instruction> {
    let p = h(pgcn);
    let r = check("resume cell", rsm_cell, 0, 255)? as u8;
    Ok(ins(Kind::Jump, &[0x30, 8, p[0], p[1], r, byte5, 0, 0]))
}

pub fn call_ss_fp(rsm_cell: &Op) -> Result<Instruction> {
    call(rsm_cell, 0, 0)
}

pub fn call_ss_vmgm_menu(menu: &Op, rsm_cell: &Op) -> Result<Instruction> {
    let b = 0x40 | check("menu", menu, 2, 7)? as u8;
    call(rsm_cell, b, 0)
}

pub fn call_ss_vtsm_menu(menu: &Op, rsm_cell: &Op) -> Result<Instruction> {
    let b = 0x80 | check("menu", menu, 2, 7)? as u8;
    call(rsm_cell, b, 0)
}

pub fn call_ss_vmgm_pgc(pgcn: &Op, rsm_cell: &Op) -> Result<Instruction> {
    let p = check("PGC", pgcn, 1, 32767)?;
    call(rsm_cell, 0xC0, p)
}

// --- type 2: the system registers ------------------------------------------

/// SetSTN: the audio stream, subpicture stream and angle, those given.
pub fn set_stn(audio: Option<&Op>, subpicture: Option<&Op>, angle: Option<&Op>) -> Result<Instruction> {
    let values = [audio, subpicture, angle];
    if values.iter().all(|v| v.is_none()) {
        return vts("SetSTN sets at least one of audio, subpicture and angle");
    }
    let regs: Vec<bool> = values.iter().flatten().map(|v| v.is_reg()).collect();
    if regs.iter().any(|r| *r) && !regs.iter().all(|r| *r) {
        return vts("SetSTN takes all registers or all numbers");
    }
    let direct = !regs[0];
    let limits = [("audio", 0, 7), ("subpicture", 0, 127), ("angle", 1, 9)];
    let mut out = [0u8; 8];
    out[0] = (if direct { 0x50 } else { 0x40 }) | 1;
    for (k, (v, (name, low, high))) in values.iter().zip(limits).enumerate() {
        let Some(v) = v else { continue };
        if let Op::Reg(c) = v {
            if *c >= 0x80 {
                return vts("SetSTN reads general registers only");
            }
            out[3 + k] = 0x80 | c;
        } else {
            out[3 + k] = 0x80 | check(name, v, low, high)? as u8;
        }
    }
    Ok(Instruction { kind: Kind::Set, body: out, condition: None })
}

pub fn set_hl_btnn(value: &Op) -> Result<Instruction> {
    if let Op::Reg(c) = value {
        if *c >= 0x80 {
            return vts("SetHL_BTNN reads general registers only");
        }
        return Ok(ins(Kind::Set, &[0x46, 0, 0, 0, 0, *c]));
    }
    let v = h(check("value", value, 0, 0xFFFF)?);
    Ok(ins(Kind::Set, &[0x56, 0, 0, 0, v[0], v[1], 0, 0]))
}

pub fn set_nvtmr(seconds: &Op, pgcn: &Op) -> Result<Instruction> {
    let p = h(check("PGC", pgcn, 1, 32767)?);
    if let Op::Reg(c) = seconds {
        return Ok(ins(Kind::Set, &[0x42, 0, 0, *c, p[0], p[1], 0, 0]));
    }
    let s = h(check("seconds", seconds, 0, 0xFFFF)?);
    Ok(ins(Kind::Set, &[0x52, 0, s[0], s[1], p[0], p[1], 0, 0]))
}

pub fn set_gprmmd(gprm: &Op, value: &Op, counter: bool) -> Result<Instruction> {
    let mode = (if counter { 0x80 } else { 0 }) | check("GPRM", gprm, 0, 15)? as u8;
    if let Op::Reg(c) = value {
        return Ok(ins(Kind::Set, &[0x43, 0, 0, *c, 0, mode, 0, 0]));
    }
    let v = h(check("value", value, 0, 0xFFFF)?);
    Ok(ins(Kind::Set, &[0x53, 0, v[0], v[1], 0, mode, 0, 0]))
}

// --- type 3: arithmetic on the general registers ------------------------------

pub fn set_gprm(gprm: &Op, op: &Op, value: &Op) -> Result<Instruction> {
    check("GPRM", gprm, 0, 15)?;
    let g = h(value_of(gprm)?.as_i64().unwrap());
    let o = value_of(op)?;
    if !o.within(MOV, XOR) {
        return vts(format!("{op} is not a set operation"));
    }
    let o = o.as_i64().unwrap() as u8;
    if let Op::Reg(c) = value {
        return Ok(ins(Kind::Gprm, &[0x60 | o, 0, g[0], g[1], 0, *c, 0, 0]));
    }
    let v = h(check("value", value, 0, 0xFFFF)?);
    Ok(ins(Kind::Gprm, &[0x70 | o, 0, g[0], g[1], v[0], v[1], 0, 0]))
}

/// set_gprm with plain numbers (the compiler's own).
pub fn set(gprm: i64, op: i64, value: &Op) -> Result<Instruction> {
    set_gprm(&Op::num(gprm), &Op::num(op), value)
}

// --- programs -------------------------------------------------------------

/// A label's name: one the caller gives (a str, an int or None, as JSON
/// carries them), a button's dispatcher target, or one of `If`'s own.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Name {
    Str(String),
    Int(i64),
    None,
    Button(i64),
    Anon(usize),
}

impl Name {
    fn repr(&self) -> String {
        match self {
            Name::Str(s) => crate::py::repr_str(s),
            Name::Int(i) => i.to_string(),
            Name::None => "None".into(),
            Name::Button(n) => format!("('button', {n})"),
            Name::Anon(_) => "<object object>".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Item {
    Ins(Instruction),
    /// `then` when every condition holds, else `orelse`
    If(Vec<Condition>, Vec<Item>, Vec<Item>),
    /// `then` when any condition holds, else `orelse`
    Any(Vec<Condition>, Vec<Item>, Vec<Item>),
    Label(Name),
    Goto(Name, Option<Condition>),
}

#[derive(Clone, Debug)]
enum Placed {
    Ins(Instruction),
    Label(Name),
    Goto(Name, Option<Condition>),
}

/// Whether this instruction always leaves the command list.
pub fn transfers(item: &Item) -> bool {
    match item {
        Item::Ins(i) => ins_transfers(i),
        _ => false,
    }
}

fn ins_transfers(i: &Instruction) -> bool {
    i.condition.is_none()
        && (i.kind == Kind::Jump || (matches!(i.kind, Kind::Link | Kind::Set | Kind::Gprm) && i.body[1] & 0x0F != 0))
}

fn placed_transfers(p: &Placed) -> bool {
    matches!(p, Placed::Ins(i) if ins_transfers(i))
}

fn fold(placed: Vec<Placed>) -> Vec<Placed> {
    let mut out: Vec<Placed> = Vec::new();
    for p in placed {
        let fold_in = match (&p, out.last()) {
            (Placed::Ins(link), Some(Placed::Ins(prev))) => {
                link.kind == Kind::Link && link.condition.is_none() && matches!(prev.kind, Kind::Set | Kind::Gprm)
                    && prev.condition.is_none() && prev.body[1] & 0x0F == 0
            }
            _ => false,
        };
        if fold_in {
            let Placed::Ins(link) = &p else { unreachable!() };
            let Some(Placed::Ins(prev)) = out.last_mut() else { unreachable!() };
            let mut body = prev.body;
            body[1] |= link.body[1] & 0x0F;
            body[6] = link.body[6];
            body[7] = link.body[7];
            *prev = Instruction { kind: prev.kind, body, condition: None };
        } else {
            out.push(p);
        }
    }
    out
}

struct Flattener {
    anon: usize,
}

impl Flattener {
    fn fresh(&mut self) -> Name {
        self.anon += 1;
        Name::Anon(self.anon)
    }

    fn flatten(&mut self, items: &[Item], out: &mut Vec<Placed>) -> Result<()> {
        for item in items {
            match item {
                Item::If(conds, then, orelse) | Item::Any(conds, then, orelse) => {
                    let any = matches!(item, Item::Any(..));
                    let mut body = Vec::new();
                    self.flatten(then, &mut body)?;
                    let mut other = Vec::new();
                    self.flatten(orelse, &mut other)?;
                    // one plain instruction that can take the comparison: fold it in
                    if conds.len() == 1 && body.len() == 1 && other.is_empty() {
                        if let Placed::Ins(i) = &body[0] {
                            if i.condition.is_none() {
                                if let Ok(c) = i.when(conds[0]) {
                                    out.push(Placed::Ins(c));
                                    continue;
                                }
                            }
                        }
                    }
                    let end = self.fresh();
                    let else_start = self.fresh();
                    let start = self.fresh();
                    let skip = if other.is_empty() { end.clone() } else { else_start.clone() };
                    if any {
                        if conds.is_empty() {
                            return uncaught("IndexError", "list index out of range");
                        }
                        for c in &conds[..conds.len() - 1] {
                            out.push(Placed::Goto(start.clone(), Some(*c)));
                        }
                        out.push(Placed::Goto(skip, Some(conds[conds.len() - 1].inverse()?)));
                        out.push(Placed::Label(start));
                    } else {
                        for c in conds {
                            out.push(Placed::Goto(skip.clone(), Some(c.inverse()?)));
                        }
                    }
                    let body_transfers = body.last().is_some_and(placed_transfers);
                    out.extend(body);
                    if !other.is_empty() {
                        if !body_transfers {
                            out.push(Placed::Goto(end.clone(), None));
                        }
                        out.push(Placed::Label(else_start));
                        out.extend(other);
                    }
                    out.push(Placed::Label(end));
                }
                Item::Ins(i) => out.push(Placed::Ins(i.clone())),
                Item::Label(n) => out.push(Placed::Label(n.clone())),
                Item::Goto(n, c) => out.push(Placed::Goto(n.clone(), *c)),
            }
        }
        Ok(())
    }
}

/// The commands (8 bytes each) of a list of instructions and blocks.
pub fn assemble(items: &[Item]) -> Result<Vec<[u8; 8]>> {
    let mut flat = Vec::new();
    Flattener { anon: 0 }.flatten(items, &mut flat)?;
    let mut placed = fold(flat);
    let mut lines: HashMap<Name, i64> = HashMap::new();
    let mut n = 0i64;
    for p in &placed {
        if let Placed::Label(name) = p {
            lines.insert(name.clone(), n + 1);
        } else {
            n += 1;
        }
    }
    for p in &placed {
        if let Placed::Goto(name, _) = p {
            if !lines.contains_key(name) {
                return vts(format!("Goto {}: no such Label", name.repr()));
            }
        }
    }
    let needs_landing = placed.iter().any(|p| matches!(p, Placed::Goto(name, _) if lines[name] == n + 1));
    if needs_landing {
        placed.push(Placed::Ins(nop()));
        n += 1;
    }
    if n > 128 {
        return vts(format!("{n} commands (a program chain holds at most 128)"));
    }
    let mut out = Vec::new();
    for p in &placed {
        match p {
            Placed::Ins(i) => out.push(i.encode()?),
            Placed::Goto(name, c) => {
                let g = goto(&Op::num(lines[name]))?;
                let g = match c {
                    Some(c) => g.when(*c)?,
                    None => g,
                };
                out.push(g.encode()?);
            }
            Placed::Label(_) => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_then_link_is_one_command() {
        let items = [Item::Ins(set(1, MOV, &Op::num(0)).unwrap()),
                     Item::Ins(link_pgcn(&Op::num(2)).unwrap())];
        assert_eq!(assemble(&items).unwrap(), vec![[0x71, 0x04, 0, 1, 0, 0, 0, 2]]);
    }

    #[test]
    fn registers_print_as_python() {
        assert_eq!(jump_tt(&Op::Reg(0x81)).unwrap_err().to_string(), "title SPRM(1): 1 to 99");
    }
}
