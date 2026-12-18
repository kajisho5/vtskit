//! dvdauthor's command language compiled to VM commands (vtskit/lang.py,
//! ported line by line).
//!
//! A `Disc` knows the disc's titles and menus and compiles each command
//! text for the domain it runs in ("fp", "vmgm", "vtsm" or "vts"). Numbers
//! in a text are Python ints of any size, and the tokens are read with
//! Python's Unicode classes (`\d`, `\w`, `\s`), so that every text gives
//! the commands, or the error, the Python module gives.

use std::collections::{BTreeSet, HashMap};
use std::fmt;

use crate::errors::{vts, Result};
use crate::py::repr_str;
use crate::pyint::Int;
use crate::unicode;
use crate::vm::{self, Condition, Item, Op};

pub const CODE_REG: i64 = 15;
pub const SCRATCH: i64 = 14;
pub const SCRATCH2: i64 = 13;
pub const PAD_TARGETS: usize = 30;

/// A token: a number or a word (a name or an operator).
#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Num(Int),
    Word(String),
}

impl Tok {
    fn is(&self, w: &str) -> bool {
        matches!(self, Tok::Word(s) if s == w)
    }

    fn repr(&self) -> String {
        match self {
            Tok::Num(i) => i.to_string(),
            Tok::Word(s) => repr_str(s),
        }
    }

    fn op(&self) -> Op {
        match self {
            Tok::Num(i) => Op::Imm(i.clone()),
            Tok::Word(s) => Op::Word(s.clone()),
        }
    }
}

impl fmt::Display for Tok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Tok::Num(i) => write!(f, "{i}"),
            Tok::Word(s) => write!(f, "{s}"),
        }
    }
}

fn repr_opt(t: Option<&Tok>) -> String {
    t.map_or("None".to_string(), Tok::repr)
}

const OPS2: [&str; 14] = ["||", "&&", "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^="];
const OPS1: &str = "-+*/%&|^<>=(){};,";

fn digits(chars: &[char]) -> Int {
    Int::from_digits(&chars.iter().map(|c| unicode::decimal(*c).unwrap()).collect::<Vec<_>>())
}

/// The tokens of a command text.
pub fn tokens(text: &str) -> Result<Vec<Tok>> {
    let text: Vec<char> = unicode::strip(text).chars().collect();
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let mut p = pos;
        while p < text.len() && unicode::space(text[p]) {
            p += 1;
        }
        let start = p;
        let c = text.get(p).copied();
        let tok = match c {
            Some(c) if unicode::decimal(c).is_some() => {
                while p < text.len() && unicode::decimal(text[p]).is_some() {
                    p += 1;
                }
                Some(Tok::Num(digits(&text[start..p])))
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                p += 1;
                while p < text.len() && unicode::word(text[p]) {
                    p += 1;
                }
                Some(Tok::Word(text[start..p].iter().collect()))
            }
            Some(c) => {
                let two: String = text[p..(p + 2).min(text.len())].iter().collect();
                if OPS2.contains(&two.as_str()) {
                    p += 2;
                    Some(Tok::Word(two))
                } else if OPS1.contains(c) {
                    p += 1;
                    Some(Tok::Word(c.to_string()))
                } else {
                    None
                }
            }
            None => None,
        };
        let Some(tok) = tok else {
            let at: String = text[pos..(pos + 20).min(text.len())].iter().collect();
            return vts(format!("cannot read the command at {}", repr_str(&at)));
        };
        pos = p;
        out.push(tok);
    }
    Ok(out)
}

/// re.fullmatch(r"<letter>\d+", word): the number after the letter.
fn register_name(word: &str, letters: &[char]) -> Option<(char, Int)> {
    let chars: Vec<char> = word.chars().collect();
    if chars.len() < 2 || !letters.contains(&chars[0]) || !chars[1..].iter().all(|c| unicode::decimal(*c).is_some()) {
        return None;
    }
    Some((chars[0], digits(&chars[1..])))
}

#[derive(Clone, Debug)]
pub enum Expr {
    Reg(u8),
    Num(Int),
    Random(Tok),
    Arith(Box<Expr>, String, Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum Cond {
    Compare(Expr, i64, Expr),
    /// "and" (false) or "or" (true) of the parts
    Junction(bool, Vec<Cond>),
}

#[derive(Clone, Debug)]
pub enum Target {
    G(Int),
    Sys(String),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Assign(Target, String, Expr),
    If(Cond, Vec<Stmt>, Vec<Stmt>),
    Jump(Vec<Tok>),
    Call(Vec<Tok>, Tok),
    Word(String),
}

const SYSTEM: [(&str, i64); 4] = [("audio", 1), ("subtitle", 2), ("angle", 3), ("button", 8)];

fn system(name: &str) -> Option<i64> {
    SYSTEM.iter().find(|(n, _)| *n == name).map(|(_, c)| *c)
}

fn compare_op(t: &Tok) -> Option<i64> {
    let Tok::Word(w) = t else { return None };
    Some(match w.as_str() {
        "==" | "eq" => vm::EQ,
        "!=" | "ne" => vm::NE,
        ">=" | "ge" => vm::GE,
        ">" | "gt" => vm::GT,
        "<=" | "le" => vm::LE,
        "<" | "lt" => vm::LT,
        _ => return None,
    })
}

fn mirror(op: i64) -> i64 {
    match op {
        vm::GE => vm::LE,
        vm::LE => vm::GE,
        vm::GT => vm::LT,
        vm::LT => vm::GT,
        other => other,
    }
}

fn arith(op: &str) -> Option<i64> {
    Some(match op {
        "+" => vm::ADD,
        "-" => vm::SUB,
        "*" => vm::MUL,
        "/" => vm::DIV,
        "%" => vm::MOD,
        "&" => vm::AND,
        "|" => vm::OR,
        "^" => vm::XOR,
        _ => return None,
    })
}

fn is_arith(t: Option<&Tok>) -> bool {
    matches!(t, Some(Tok::Word(w)) if arith(w).is_some())
}

fn link_subset(a: &str, b: Option<&Tok>) -> Option<i64> {
    let Some(Tok::Word(b)) = b else { return None };
    Some(match (a, b.as_str()) {
        ("next", "pgc") => vm::NEXT_PGC,
        ("prev", "pgc") => vm::PREV_PGC,
        ("pgc", "top") => vm::TOP_PGC,
        ("pgc", "tail") => vm::TAIL_PGC,
        ("up", "pgc") => vm::GOUP_PGC,
        ("next", "program") => vm::NEXT_PG,
        ("prev", "program") => vm::PREV_PG,
        ("program", "top") => vm::TOP_PG,
        ("next", "cell") => vm::NEXT_CELL,
        ("prev", "cell") => vm::PREV_CELL,
        ("cell", "top") => vm::TOP_CELL,
        _ => return None,
    })
}

fn entry_kind(t: Option<&Tok>) -> Option<i64> {
    let Some(Tok::Word(w)) = t else { return None };
    Some(match w.as_str() {
        "title" => vm::MENU_TITLE,
        "root" => vm::MENU_ROOT,
        "subtitle" => vm::MENU_SUBPICTURE,
        "audio" => vm::MENU_AUDIO,
        "angle" => vm::MENU_ANGLE,
        "ptt" => vm::MENU_PTT,
        _ => return None,
    })
}

struct Parser {
    t: Vec<Tok>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }

    fn peek_is(&self, w: &str) -> bool {
        self.peek().is_some_and(|t| t.is(w))
    }

    fn take(&mut self, want: Option<&str>) -> Result<Tok> {
        let tok = self.peek().cloned();
        match (&tok, want) {
            (None, None) => return vts("the command ends early"),
            (None, Some(w)) => return vts(format!("expected {}, found None", repr_str(w))),
            (Some(t), Some(w)) if !t.is(w) => return vts(format!("expected {}, found {}", repr_str(w), t.repr())),
            _ => {}
        }
        self.i += 1;
        Ok(tok.unwrap())
    }

    fn program(&mut self) -> Result<Vec<Stmt>> {
        let mut out = Vec::new();
        while self.peek().is_some() {
            out.push(self.statement()?);
        }
        Ok(out)
    }

    fn block(&mut self) -> Result<Vec<Stmt>> {
        if self.peek_is("{") {
            self.take(Some("{"))?;
            let mut out = Vec::new();
            while !self.peek_is("}") {
                out.push(self.statement()?);
            }
            self.take(Some("}"))?;
            return Ok(out);
        }
        Ok(vec![self.statement()?])
    }

    fn statement(&mut self) -> Result<Stmt> {
        let tok = self.take(None)?;
        if tok.is("if") {
            self.take(Some("("))?;
            let cond = self.condition()?;
            self.take(Some(")"))?;
            let then = self.block()?;
            let mut orelse = Vec::new();
            if self.peek_is("else") {
                self.take(Some("else"))?;
                orelse = self.block()?;
            }
            return Ok(Stmt::If(cond, then, orelse));
        }
        if tok.is("jump") || tok.is("call") {
            let mut words = Vec::new();
            while self.peek().is_some() && !self.peek_is(";") {
                words.push(self.take(None)?);
            }
            self.take(Some(";"))?;
            if tok.is("call") {
                let mut resume = Tok::Num(Int::small(1));
                if words.len() >= 2 && words[words.len() - 2].is("resume") {
                    resume = words[words.len() - 1].clone();
                    words.truncate(words.len() - 2);
                    if !matches!(resume, Tok::Num(_)) {
                        return vts(format!("call ... resume {}: the cell to resume at is a number", resume.repr()));
                    }
                }
                return Ok(Stmt::Call(words, resume));
            }
            return Ok(Stmt::Jump(words));
        }
        if tok.is("resume") || tok.is("exit") || tok.is("break") {
            self.take(Some(";"))?;
            let Tok::Word(w) = tok else { unreachable!() };
            return Ok(Stmt::Word(w));
        }
        if let Tok::Word(w) = &tok {
            let g = register_name(w, &['g']);
            if system(w).is_some() || g.is_some() {
                let target = match g {
                    Some((_, n)) if system(w).is_none() => Target::G(n),
                    _ => Target::Sys(w.clone()),
                };
                let op = self.take(None)?;
                let assignment = ["=", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^="];
                let op = match op {
                    Tok::Word(w) if assignment.contains(&w.as_str()) => w,
                    other => return vts(format!("{} is not an assignment", other.repr())),
                };
                let value = self.expression()?;
                self.take(Some(";"))?;
                return Ok(Stmt::Assign(target, op, value));
            }
        }
        vts(format!("cannot read the statement starting {}", tok.repr()))
    }

    fn condition(&mut self) -> Result<Cond> {
        let mut parts = vec![self.conjunction()?];
        while self.peek_is("or") || self.peek_is("||") {
            self.take(None)?;
            parts.push(self.conjunction()?);
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap() } else { Cond::Junction(true, parts) })
    }

    fn conjunction(&mut self) -> Result<Cond> {
        let mut parts = vec![self.comparison()?];
        while self.peek_is("and") || self.peek_is("&&") {
            self.take(None)?;
            parts.push(self.comparison()?);
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap() } else { Cond::Junction(false, parts) })
    }

    fn comparison(&mut self) -> Result<Cond> {
        if self.peek_is("(") {
            self.take(Some("("))?;
            let c = self.condition()?;
            self.take(Some(")"))?;
            return Ok(c);
        }
        let left = self.expression()?;
        let op = self.take(None)?;
        let Some(code) = compare_op(&op) else {
            return vts(format!("{} is not a comparison", op.repr()));
        };
        let right = self.expression()?;
        Ok(Cond::Compare(left, code, right))
    }

    fn expression(&mut self) -> Result<Expr> {
        let mut left = self.term()?;
        while is_arith(self.peek()) {
            let Tok::Word(op) = self.take(None)? else { unreachable!() };
            let right = self.term()?;
            left = Expr::Arith(Box::new(left), op, Box::new(right));
        }
        Ok(left)
    }

    fn term(&mut self) -> Result<Expr> {
        let tok = self.take(None)?;
        let w = match tok {
            Tok::Num(i) => return Ok(Expr::Num(i)),
            Tok::Word(w) => w,
        };
        if w == "random" {
            self.take(Some("("))?;
            let n = self.take(None)?;
            if !matches!(n, Tok::Num(_)) {
                return vts(format!("random({}): random takes a number", n.repr()));
            }
            self.take(Some(")"))?;
            return Ok(Expr::Random(n));
        }
        if let Some(code) = system(&w) {
            return Ok(Expr::Reg(0x80 + code as u8));
        }
        if let Some((letter, n)) = register_name(&w, &['g', 's']) {
            let r = if letter == 'g' { vm::gprm(&Op::Imm(n))? } else { vm::sprm(&Op::Imm(n))? };
            let Op::Reg(c) = r else { unreachable!() };
            return Ok(Expr::Reg(c));
        }
        vts(format!("{} is not a value", repr_str(&w)))
    }
}

/// The statements of a command text.
pub fn parse(text: &str) -> Result<Vec<Stmt>> {
    Parser { t: tokens(text)?, i: 0 }.program()
}

/// A menu domain: how many program chains its own menus take, and the
/// number of each entry menu.
#[derive(Clone, Debug, Default)]
pub struct Menus {
    pub count: i64,
    pub entries: Vec<(String, i64)>,
}

impl Menus {
    fn entry(&self, kind: &str) -> Option<i64> {
        self.entries.iter().rev().find(|(k, _)| k == kind).map(|(_, v)| *v)
    }
}

/// The disc a command text is compiled for.
pub struct Disc {
    /// {(titleset, title number in it): title number on the disc}, in order
    titles: Vec<((i64, i64), i64)>,
    by_number: HashMap<i64, (i64, i64)>,
    vmgm: Menus,
    titlesets: HashMap<i64, Menus>,
    /// (titleset, title, chapter) reached through the video manager's pads
    pub vmgm_targets: Vec<(i64, i64, Int)>,
    /// titleset -> {(title, chapter)} decoded by its PTT pad
    pub vts_targets: HashMap<i64, BTreeSet<(i64, Int)>>,
}

const DOMAINS: [&str; 4] = ["fp", "vmgm", "vtsm", "vts"];

fn joined(words: &[Tok]) -> String {
    words.iter().map(|w| w.to_string()).collect::<Vec<_>>().join(" ")
}

fn first_is(w: &[Tok], word: &str) -> bool {
    w.first().is_some_and(|t| t.is(word))
}

impl Disc {
    pub fn new(titles: &[((i64, i64), i64)], vmgm: Option<Menus>, titlesets: Vec<(i64, Menus)>) -> Disc {
        let mut t: Vec<((i64, i64), i64)> = Vec::new();
        for (k, n) in titles {
            match t.iter_mut().find(|(key, _)| key == k) {
                Some(e) => e.1 = *n,
                None => t.push((*k, *n)),
            }
        }
        let mut by_number = HashMap::new();
        for (k, n) in &t {
            by_number.insert(*n, *k);
        }
        Disc {
            titles: t,
            by_number,
            vmgm: vmgm.unwrap_or_default(),
            titlesets: titlesets.into_iter().collect(),
            vmgm_targets: Vec::new(),
            vts_targets: HashMap::new(),
        }
    }

    fn menus(&self, vts_: &Int) -> Result<&Menus> {
        match vts_.as_i64().and_then(|v| self.titlesets.get(&v)) {
            Some(m) => Ok(m),
            None => vts(format!("titleset {vts_} is not on the disc")),
        }
    }

    fn global(&self, vts_: &Int, ttn: &Int) -> Result<i64> {
        let key = vts_.as_i64().zip(ttn.as_i64());
        match key.and_then(|k| self.titles.iter().find(|(t, _)| *t == k)) {
            Some((_, n)) => Ok(*n),
            None => vts(format!("title {ttn} of titleset {vts_} is not on the disc")),
        }
    }

    fn entry(menus: &Menus, kind: Option<&Tok>, where_: &str) -> Result<i64> {
        if entry_kind(kind).is_none() {
            return vts(format!("{} is not a menu entry", repr_opt(kind)));
        }
        let Some(Tok::Word(k)) = kind else { unreachable!() };
        match menus.entry(k) {
            Some(v) => Ok(v),
            None => vts(format!("{where_} has no {k} menu")),
        }
    }

    /// A jump through a pad carries the chapter in GPRM 15's low byte.
    fn pad_chapter(ttn: i64, pttn: &Int) -> Result<()> {
        if *pttn > Int::small(255) {
            return vts(format!("chapter {pttn} of title {ttn}: a jump into another titleset reaches chapters 1 to 255"));
        }
        Ok(())
    }

    fn vts_code(&mut self, vts_: i64, ttn: i64, pttn: &Int) -> Result<Int> {
        Self::pad_chapter(ttn, pttn)?;
        self.vts_targets.entry(vts_).or_default().insert((ttn, pttn.clone()));
        Ok(pttn.or_small(0x8000 | (ttn as i128) << 8))
    }

    /// (code, PGC number) of the video manager pad that reaches `target`.
    fn vmgm_pad(&mut self, target: (i64, i64, Int)) -> (i64, i64) {
        let k = match self.vmgm_targets.iter().position(|t| *t == target) {
            Some(k) => k,
            None => {
                self.vmgm_targets.push(target);
                self.vmgm_targets.len() - 1
            }
        };
        ((k % PAD_TARGETS) as i64 + 1, self.vmgm.count + 1 + (k / PAD_TARGETS) as i64)
    }

    fn to_title(&mut self, vts_: &Int, ttn: &Int, pttn: &Int, domain: &str, here: i64) -> Result<Vec<Item>> {
        if domain == "vts" || domain == "vtsm" {
            if *vts_ == Int::small(here) {
                let ttn = Op::Imm(ttn.clone());
                return Ok(vec![Item::Ins(if !pttn.is_zero() {
                    vm::jump_vts_ptt(&ttn, &Op::Imm(pttn.clone()))?
                } else {
                    vm::jump_vts_tt(&ttn)?
                })]);
            }
            // another titleset: through a pad chain of the video manager
            self.global(vts_, ttn)?;
            Self::pad_chapter(ttn.as_i64().unwrap(), pttn)?;
            let target = (vts_.as_i64().unwrap(), ttn.as_i64().unwrap(), pttn.clone());
            let (code, pgcn) = self.vmgm_pad(target);
            let go = if domain == "vtsm" {
                vm::jump_ss_vmgm_pgc(&Op::num(pgcn))?
            } else {
                vm::call_ss_vmgm_pgc(&Op::num(pgcn), &Op::num(1))?
            };
            return Ok(vec![Item::Ins(vm::set(CODE_REG, vm::MOV, &Op::num(code))?), Item::Ins(go)]);
        }
        let number = self.global(vts_, ttn)?;
        if pttn.is_zero() {
            return Ok(vec![Item::Ins(vm::jump_tt(&Op::num(number))?)]);
        }
        self.menus(vts_)?;
        let code = self.vts_code(vts_.as_i64().unwrap(), ttn.as_i64().unwrap(), pttn)?;
        Ok(vec![Item::Ins(vm::set(CODE_REG, vm::MOV, &Op::Imm(code))?),
                Item::Ins(vm::jump_ss_vtsm(&Op::Imm(vts_.clone()), &Op::num(1), &Op::num(vm::MENU_PTT))?)])
    }

    fn jump(&mut self, words: &[Tok], domain: &str, here: i64) -> Result<Vec<Item>> {
        let mut w: Vec<Tok> = words.to_vec();
        let number = |w: &mut Vec<Tok>, what: &str| -> Result<Int> {
            match w.first() {
                Some(Tok::Num(n)) => {
                    let n = n.clone();
                    w.remove(0);
                    Ok(n)
                }
                _ => vts(format!("jump {}: a {what} number is missing", joined(words))),
            }
        };
        let chapter = |w: &mut Vec<Tok>| -> Result<Int> {
            if first_is(w, "chapter") {
                w.remove(0);
                return number(w, "chapter");
            }
            Ok(Int::small(0))
        };
        if w.is_empty() {
            return vts("jump what?");
        }
        let head = w.remove(0);
        let out;
        if head.is("title") {
            if domain == "vmgm" || domain == "fp" {
                let n = number(&mut w, "title")?;
                let Some(&(v, t)) = n.as_i64().and_then(|n| self.by_number.get(&n)) else {
                    return vts(format!("title {n} is not on the disc"));
                };
                let ch = chapter(&mut w)?;
                out = self.to_title(&Int::small(v), &Int::small(t), &ch, domain, here)?;
            } else {
                let ttn = number(&mut w, "title")?;
                let ch = chapter(&mut w)?;
                out = self.to_title(&Int::small(here), &ttn, &ch, domain, here)?;
            }
        } else if head.is("titleset") {
            let v = number(&mut w, "titleset")?;
            if first_is(&w, "title") {
                w.remove(0);
                let ttn = number(&mut w, "title")?;
                let ch = chapter(&mut w)?;
                out = self.to_title(&v, &ttn, &ch, domain, here)?;
            } else if first_is(&w, "menu") {
                w.remove(0);
                let mut kind = Some(vm::MENU_ROOT);
                if first_is(&w, "entry") {
                    w.remove(0);
                    let k = if w.is_empty() { None } else { Some(w.remove(0)) };
                    kind = entry_kind(k.as_ref());
                    if kind.is_none() {
                        return vts("jump titleset N menu entry what?");
                    }
                }
                out = vec![Item::Ins(vm::jump_ss_vtsm(&Op::Imm(v), &Op::num(1), &Op::num(kind.unwrap()))?)];
            } else {
                return vts("jump titleset N title K or menu");
            }
        } else if head.is("menu") {
            if domain == "vts" {
                return vts("a title cannot jump to a menu: call it");
            }
            let in_vmg = domain == "vmgm" || domain == "fp";
            let menus = if in_vmg { self.vmgm.clone() } else { self.menus(&Int::small(here))?.clone() };
            let pgcn: Op = if first_is(&w, "entry") {
                w.remove(0);
                let k = if w.is_empty() { None } else { Some(w.remove(0)) };
                let where_ = if in_vmg { "the video manager".to_string() } else { format!("titleset {here}") };
                Op::num(Disc::entry(&menus, k.as_ref(), &where_)?)
            } else if let Some(Tok::Num(n)) = w.first() {
                let n = n.clone();
                w.remove(0);
                Op::Imm(n)
            } else {
                let k = Tok::Word((if domain == "vtsm" { "root" } else { "title" }).into());
                Op::num(Disc::entry(&menus, Some(&k), "the menu domain")?)
            };
            out = vec![Item::Ins(if domain == "vtsm" { vm::link_pgcn(&pgcn)? } else { vm::jump_ss_vmgm_pgc(&pgcn)? })];
        } else if head.is("vmgm") {
            if !first_is(&w, "menu") {
                return vts("jump vmgm menu ...");
            }
            w.remove(0);
            if first_is(&w, "entry") {
                w.remove(0);
                let k = if w.is_empty() { None } else { Some(w.remove(0)) };
                let Some(kind) = entry_kind(k.as_ref()) else {
                    return vts("jump vmgm menu entry what?");
                };
                out = vec![Item::Ins(vm::jump_ss_vmgm_menu(&Op::num(kind))?)];
            } else if let Some(Tok::Num(n)) = w.first() {
                let n = n.clone();
                w.remove(0);
                out = vec![Item::Ins(vm::jump_ss_vmgm_pgc(&Op::Imm(n))?)];
            } else {
                out = vec![Item::Ins(vm::jump_ss_vmgm_menu(&Op::num(vm::MENU_TITLE))?)];
            }
        } else if head.is("fpc") {
            out = vec![Item::Ins(vm::jump_ss_fp())];
        } else if head.is("cell") {
            let n = number(&mut w, "cell")?;
            out = vec![Item::Ins(vm::link_cn(&Op::Imm(n), &Op::num(0))?)];
        } else if head.is("program") {
            let n = number(&mut w, "program")?;
            out = vec![Item::Ins(vm::link_pgn(&Op::Imm(n), &Op::num(0))?)];
        } else if head.is("chapter") {
            let n = number(&mut w, "chapter")?;
            out = vec![Item::Ins(vm::link_pttn(&Op::Imm(n), &Op::num(0))?)];
        } else if let Some(s) = match &head {
            Tok::Word(h) => link_subset(h, w.first()),
            Tok::Num(_) => None,
        } {
            w.remove(0);
            out = vec![Item::Ins(vm::link(&Op::num(s), &Op::num(0))?)];
        } else {
            return vts(format!("cannot jump to {}", repr_str(&joined(words))));
        }
        if !w.is_empty() {
            return vts(format!("jump {}: {} left over", joined(words), repr_str(&joined(&w))));
        }
        Ok(out)
    }

    fn call(&mut self, words: &[Tok], resume: &Tok, domain: &str) -> Result<Vec<Item>> {
        let mut w: Vec<Tok> = words.to_vec();
        let resume = resume.op();
        if domain != "vts" {
            return vts("call is for a title's commands");
        }
        let cannot = || vts(format!("cannot call {}", repr_str(&joined(words))));
        if first_is(&w, "vmgm") {
            w.remove(0);
            if !first_is(&w, "menu") {
                return vts("call vmgm menu ...");
            }
            w.remove(0);
            let mut kind = Some(vm::MENU_TITLE);
            if first_is(&w, "entry") {
                w.remove(0);
                let k = if w.is_empty() { None } else { Some(w.remove(0)) };
                kind = entry_kind(k.as_ref());
            } else if let Some(Tok::Num(n)) = w.first() {
                return Ok(vec![Item::Ins(vm::call_ss_vmgm_pgc(&Op::Imm(n.clone()), &resume)?)]);
            }
            let Some(kind) = kind.filter(|_| w.is_empty()) else { return cannot() };
            return Ok(vec![Item::Ins(vm::call_ss_vmgm_menu(&Op::num(kind), &resume)?)]);
        }
        if first_is(&w, "menu") {
            w.remove(0);
            let mut kind = Some(vm::MENU_ROOT);
            if first_is(&w, "entry") {
                w.remove(0);
                let k = if w.is_empty() { None } else { Some(w.remove(0)) };
                kind = entry_kind(k.as_ref());
            }
            let Some(kind) = kind.filter(|_| w.is_empty()) else { return cannot() };
            return Ok(vec![Item::Ins(vm::call_ss_vtsm_menu(&Op::num(kind), &resume)?)]);
        }
        if w.len() == 1 && w[0].is("fpc") {
            return Ok(vec![Item::Ins(vm::call_ss_fp(&resume)?)]);
        }
        cannot()
    }

    // -- compiling ------------------------------------------------------------

    fn value(e: &Expr, what: &str) -> Result<Op> {
        match e {
            Expr::Num(n) => Ok(Op::Imm(n.clone())),
            Expr::Reg(c) => Ok(Op::Reg(*c)),
            _ => vts(format!("{what}: a number or a register")),
        }
    }

    fn assign(target: &Target, op: &str, value: &Expr) -> Result<vm::Instruction> {
        let Target::G(n) = target else {
            return vts("system registers are set in _system");
        };
        let g = Op::Imm(n.clone());
        if op != "=" {
            let a = arith(&op[..1]).unwrap();
            let v = Disc::value(value, &format!("g{n} {op}"))?;
            return vm::set_gprm(&g, &Op::num(a), &v);
        }
        match value {
            Expr::Random(t) => vm::set_gprm(&g, &Op::num(vm::RND), &t.op()),
            Expr::Arith(left, aop, right) => {
                let same = match **left {
                    Expr::Reg(c) => vm::gprm(&g)? == Op::Reg(c),
                    _ => false,
                };
                if !same {
                    return vts(format!(
                        "g{n} = {aop}: only g{n} = g{n} {aop} value is compiled (no scratch registers)"));
                }
                let v = Disc::value(right, &format!("g{n} = g{n} {aop}"))?;
                vm::set_gprm(&g, &Op::num(arith(aop).unwrap()), &v)
            }
            _ => {
                let v = Disc::value(value, &format!("g{n} ="))?;
                vm::set_gprm(&g, &Op::num(vm::MOV), &v)
            }
        }
    }

    /// One SetSTN for a run of audio / subtitle / angle assignments, or a SetHL_BTNN.
    fn system(assigns: &[(&String, &String, &Expr)]) -> Result<vm::Instruction> {
        if assigns[0].0 == "button" {
            let (_, op, value) = assigns[0];
            if op != "=" {
                return vts("button = value");
            }
            return vm::set_hl_btnn(&Disc::value(value, "button =")?);
        }
        let mut fields: HashMap<&str, Op> = HashMap::new();
        for (target, op, value) in assigns {
            if op.as_str() != "=" {
                return vts(format!("{target} = value"));
            }
            fields.insert(target.as_str(), Disc::value(value, &format!("{target} ="))?);
        }
        vm::set_stn(fields.get("audio"), fields.get("subtitle"), fields.get("angle"))
    }

    fn condition(c: &Cond) -> Result<Condition> {
        let Cond::Compare(left, op, right) = c else {
            return vts("and / or inside a comparison");
        };
        let (mut left, mut right, mut op) = (left, right, *op);
        if matches!(left, Expr::Num(_)) && matches!(right, Expr::Reg(_)) {
            (left, right, op) = (right, left, mirror(op));
        }
        let Expr::Reg(a) = left else {
            return vts("a comparison needs a register");
        };
        vm::compare(&Op::Reg(*a), op, &Disc::value(right, "a comparison")?)
    }

    fn statements(&mut self, stmts: &[Stmt], domain: &str, here: i64) -> Result<Vec<Item>> {
        let mut out: Vec<Item> = Vec::new();
        let mut i = 0;
        while i < stmts.len() {
            let s = &stmts[i];
            if let Stmt::Assign(Target::Sys(t), _, _) = s {
                if t != "button" {
                    let mut run: Vec<(&String, &String, &Expr)> = Vec::new();
                    while let Some(Stmt::Assign(Target::Sys(t), op, value)) = stmts.get(i) {
                        if !["audio", "subtitle", "angle"].contains(&t.as_str()) || run.iter().any(|r| r.0 == t) {
                            break;
                        }
                        run.push((t, op, value));
                        i += 1;
                    }
                    out.push(Item::Ins(Disc::system(&run)?));
                    continue;
                }
            }
            i += 1;
            match s {
                Stmt::Assign(target, op, value) => {
                    let ins = match target {
                        Target::Sys(t) if t == "button" => Disc::system(&[(t, op, value)])?,
                        _ => Disc::assign(target, op, value)?,
                    };
                    out.push(Item::Ins(ins));
                }
                Stmt::If(c, then, orelse) => {
                    let then = self.statements(then, domain, here)?;
                    let orelse = self.statements(orelse, domain, here)?;
                    match c {
                        Cond::Junction(true, parts) => {
                            let conds = parts.iter().map(Disc::condition).collect::<Result<Vec<_>>>()?;
                            out.push(Item::Any(conds, then, orelse));
                        }
                        Cond::Junction(false, parts) => {
                            let conds = parts.iter().map(Disc::condition).collect::<Result<Vec<_>>>()?;
                            out.push(Item::If(conds, then, orelse));
                        }
                        _ => out.push(Item::If(vec![Disc::condition(c)?], then, orelse)),
                    }
                }
                Stmt::Jump(words) => out.extend(self.jump(words, domain, here)?),
                Stmt::Call(words, resume) => out.extend(self.call(words, resume, domain)?),
                Stmt::Word(w) => out.push(Item::Ins(match w.as_str() {
                    "resume" => vm::link(&Op::num(vm::RSM), &Op::num(0))?,
                    "exit" => vm::exit(),
                    _ => vm::break_(),
                })),
            }
            // what follows an unconditional transfer never runs: dvdauthor leaves it out
            if out.last().is_some_and(vm::transfers) {
                break;
            }
        }
        Ok(out)
    }

    fn check_domain(domain: &str) -> Result<()> {
        if !DOMAINS.contains(&domain) {
            return vts(format!("{} is not a domain (fp, vmgm, vtsm, vts)", repr_str(domain)));
        }
        Ok(())
    }

    /// The vm instructions of a command text.
    pub fn instructions(&mut self, text: &str, domain: &str, vts_: i64) -> Result<Vec<Item>> {
        Disc::check_domain(domain)?;
        if (domain == "vtsm" || domain == "vts") && !self.titlesets.contains_key(&vts_) {
            return vts(format!("titleset {vts_} is not on the disc"));
        }
        let stmts = parse(text)?;
        self.statements(&stmts, domain, vts_)
    }

    /// The commands of a command text run in `domain`.
    pub fn compile(&mut self, text: &str, domain: &str, vts_: i64) -> Result<Vec<[u8; 8]>> {
        let items = self.instructions(text, domain, vts_)?;
        vm::assemble(&items)
    }

    /// A menu's buttons and post commands: (one command a button, post commands).
    pub fn menu(&mut self, buttons: &[String], post: &str, domain: &str, vts_: i64)
                -> Result<(Vec<[u8; 8]>, Vec<[u8; 8]>)> {
        Disc::check_domain(domain)?;
        if !["vtsm", "vmgm", "vts"].contains(&domain) {
            return vts("buttons belong to menus and titles");
        }
        let (mut commands, mut deferred) = (Vec::new(), Vec::new());
        for (n, text) in buttons.iter().enumerate() {
            let n = n as i64 + 1;
            let items = self.instructions(text, domain, vts_)?;
            let code = if items.is_empty() { vec![] } else { vm::assemble(&items)? };
            if code.len() == 1 {
                commands.push(code[0]);
            } else {
                deferred.push((n, items));
                let jump = [Item::Ins(vm::set(CODE_REG, vm::MOV, &Op::num(n))?),
                            Item::Ins(vm::link(&Op::num(vm::TAIL_PGC), &Op::num(0))?)];
                commands.push(vm::assemble(&jump)?[0]);
            }
        }
        let post_items = if !post.is_empty() {
            self.instructions(post, domain, vts_)?
        } else {
            vec![Item::Ins(vm::exit())]
        };
        if deferred.is_empty() {
            return Ok((commands, vm::assemble(&post_items)?));
        }
        if !post_items.last().is_some_and(vm::transfers) {
            return vts("a menu with multi-command buttons needs post commands that leave the chain");
        }
        let scratch = Op::Reg(SCRATCH as u8);
        let mut items = vec![Item::Ins(vm::set(SCRATCH, vm::MOV, &Op::Reg(CODE_REG as u8))?),
                             Item::Ins(vm::set(CODE_REG, vm::MOV, &Op::num(0))?)];
        let mut folded = None;
        if deferred.len() == 1 && post_items.len() == 1 {
            if let Item::Ins(p) = &post_items[0] {
                if let Ok(c) = vm::compare(&scratch, vm::NE, &Op::num(deferred[0].0)) {
                    folded = p.when(c).ok();
                }
            }
        }
        match folded {
            Some(f) => items.push(Item::Ins(f)),
            None => {
                for (n, _) in &deferred {
                    let c = vm::compare(&scratch, vm::EQ, &Op::num(*n))?;
                    items.push(Item::Goto(vm::Name::Button(*n), Some(c)));
                }
                items.extend(post_items);
            }
        }
        for (n, body) in deferred {
            items.push(Item::Label(vm::Name::Button(n)));
            items.extend(body);
        }
        Ok((commands, vm::assemble(&items)?))
    }

    // -- the pads --------------------------------------------------------------

    /// The pre commands of each pad program chain the video manager's menus need.
    pub fn vmgm_pads(&mut self) -> Result<Vec<Vec<[u8; 8]>>> {
        let mut pads = Vec::new();
        let targets = self.vmgm_targets.clone();
        for chunk in targets.chunks(PAD_TARGETS) {
            let mut items = vec![Item::Ins(vm::set(SCRATCH, vm::MOV, &Op::Reg(CODE_REG as u8))?),
                                 Item::Ins(vm::set(CODE_REG, vm::MOV, &Op::num(0))?)];
            for (k, (v, ttn, pttn)) in chunk.iter().enumerate() {
                items.push(Item::Ins(vm::set(SCRATCH2, vm::MOV, &Op::num(k as i64 + 1))?));
                let cond = vm::compare(&Op::Reg(SCRATCH as u8), vm::EQ, &Op::Reg(SCRATCH2 as u8))?;
                if !pttn.is_zero() {
                    let code = self.vts_code(*v, *ttn, pttn)?;
                    let set = vm::set(CODE_REG, vm::MOV, &Op::Imm(code))?;
                    let jump = vm::jump_ss_vtsm(&Op::num(*v), &Op::num(1), &Op::num(vm::MENU_PTT))?;
                    items.push(Item::If(vec![cond], vec![Item::Ins(set), Item::Ins(jump)], vec![]));
                } else {
                    let number = self.global(&Int::small(*v), &Int::small(*ttn))?;
                    items.push(Item::If(vec![cond], vec![Item::Ins(vm::jump_tt(&Op::num(number))?)], vec![]));
                }
            }
            // nothing matched: the title menu, else title 1
            items.push(Item::Ins(match self.vmgm.entry("title") {
                Some(t) => vm::jump_ss_vmgm_pgc(&Op::num(t))?,
                None => vm::jump_tt(&Op::num(1))?,
            }));
            pads.push(vm::assemble(&items)?);
        }
        Ok(pads)
    }

    /// The pre commands of titleset `vts_`'s chapter menu chain, or None.
    pub fn vts_pad(&self, vts_: i64) -> Result<Option<Vec<[u8; 8]>>> {
        let targets: Vec<(i64, Int)> = self.vts_targets.get(&vts_).map(|s| s.iter().cloned().collect()).unwrap_or_default();
        if targets.is_empty() {
            return Ok(None);
        }
        let mut items = vec![Item::Ins(vm::set(SCRATCH, vm::MOV, &Op::Reg(CODE_REG as u8))?),
                             Item::Ins(vm::set(CODE_REG, vm::MOV, &Op::num(0))?)];
        for (ttn, pttn) in &targets {
            let code = pttn.or_small(0x8000 | (*ttn as i128) << 8);
            items.push(Item::Ins(vm::set(SCRATCH2, vm::MOV, &Op::Imm(code))?));
            let cond = vm::compare(&Op::Reg(SCRATCH as u8), vm::EQ, &Op::Reg(SCRATCH2 as u8))?;
            let jump = vm::jump_vts_ptt(&Op::num(*ttn), &Op::Imm(pttn.clone()))?;
            items.push(Item::If(vec![cond], vec![Item::Ins(jump)], vec![]));
        }
        let menus = self.menus(&Int::small(vts_))?;
        items.push(Item::Ins(match menus.entry("root") {
            Some(r) => vm::link_pgcn(&Op::num(r))?,
            None => vm::exit(),
        }));
        Ok(Some(vm::assemble(&items)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_as_python_reads_them() {
        let t = tokens(" if (g1 == 1 || g2 >= 0x) ").unwrap();
        let words: Vec<String> = t.iter().map(|t| t.to_string()).collect();
        assert_eq!(words, ["if", "(", "g1", "==", "1", "||", "g2", ">=", "0", "x", ")"]);
        assert_eq!(tokens("g١٢").unwrap(), vec![Tok::Word("g١٢".into())]);
        assert_eq!(tokens("jump é;").unwrap_err().to_string(), "cannot read the command at ' é;'");
    }

    #[test]
    fn compiles_a_menu_jump() {
        let mut d = Disc::new(&[((1, 1), 1)], None, vec![(1, Menus { count: 1, entries: vec![("root".into(), 1)] })]);
        let c = d.compile("g1 = 0; jump menu 1;", "vtsm", 1).unwrap();
        assert_eq!(c, vec![[0x71, 0x04, 0, 1, 0, 0, 0, 1]]);
    }
}
