//! What the port needs of Python's own behaviour: round() (half to even),
//! repr() of a str, bisect, and struct.pack's range checks.

use crate::errors::{uncaught, Result};

/// Python's round(x) for a float: the nearest integer, halves to even.
pub fn round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// bisect.bisect_right(a, x, lo, hi) on a sorted list of integers.
pub fn bisect_right(a: &[i64], x: i64, lo: usize, hi: usize) -> usize {
    let (mut lo, mut hi) = (lo, hi);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if x < a[mid] {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// bisect.bisect_right with a float key (Python compares an int and a
/// float exactly; the integers here are far below 2**53, so as floats).
pub fn bisect_right_f(a: &[i64], x: f64, lo: usize, hi: usize) -> usize {
    let (mut lo, mut hi) = (lo, hi);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if x < a[mid] as f64 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// str() of an int or a float that Python holds as one or the other: the
/// frame lengths of ps._FRAME are ints but for 3753.75 and 1501.5.
pub fn num(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

/// repr() of a str.
pub fn repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if crate::unicode::printable(c) => out.push(c),
            c if (c as u32) < 0x100 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x10000 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// struct.pack_into(">I", buf, at, v)
pub fn put_u32(buf: &mut [u8], at: usize, v: i64) -> Result<()> {
    if !(0..=0xFFFF_FFFF).contains(&v) {
        return uncaught("struct.error", "'I' format requires 0 <= number <= 4294967295");
    }
    buf[at..at + 4].copy_from_slice(&(v as u32).to_be_bytes());
    Ok(())
}

/// struct.pack_into(">H", buf, at, v)
pub fn put_u16(buf: &mut [u8], at: usize, v: i64) -> Result<()> {
    if !(0..=0xFFFF).contains(&v) {
        return uncaught("struct.error", "'H' format requires 0 <= number <= 65535");
    }
    buf[at..at + 2].copy_from_slice(&(v as u16).to_be_bytes());
    Ok(())
}

/// struct.pack_into(">B", buf, at, v)
pub fn put_u8(buf: &mut [u8], at: usize, v: i64) -> Result<()> {
    if !(0..=0xFF).contains(&v) {
        return uncaught("struct.error", "'B' format requires 0 <= number <= 255");
    }
    buf[at] = v as u8;
    Ok(())
}

/// struct.pack(">I", v)
pub fn u32_be(v: i64) -> Result<[u8; 4]> {
    let mut b = [0; 4];
    put_u32(&mut b, 0, v)?;
    Ok(b)
}

/// struct.pack(">H", v)
pub fn u16_be(v: i64) -> Result<[u8; 2]> {
    let mut b = [0; 2];
    put_u16(&mut b, 0, v)?;
    Ok(b)
}

/// bytes((v,)): a byte from an int
pub fn byte(v: i64) -> Result<u8> {
    if !(0..=0xFF).contains(&v) {
        return uncaught("ValueError", "bytes must be in range(0, 256)");
    }
    Ok(v as u8)
}


/// A number as Python holds it after json.load or argparse: an int or a
/// float (their str() differs: "1" and "1.0").
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    Int(i64),
    Float(f64),
}

impl Num {
    pub fn f(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(x) => x,
        }
    }
}

impl std::fmt::Display for Num {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Num::Int(i) => write!(f, "{i}"),
            Num::Float(x) => write!(f, "{}", float_repr(*x)),
        }
    }
}

/// repr() of a float: the shortest digits that read back the same, in
/// fixed notation from 1e-4 up to 1e16, in exponent notation outside.
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sci = format!("{:e}", x.abs());
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp: i32 = exp.parse().unwrap();
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    let sign = if x.is_sign_negative() { "-" } else { "" };
    let body = if (-4..16).contains(&exp) {
        if exp >= 0 {
            let e = exp as usize;
            if digits.len() <= e + 1 {
                format!("{digits}{}.0", "0".repeat(e + 1 - digits.len()))
            } else {
                format!("{}.{}", &digits[..e + 1], &digits[e + 1..])
            }
        } else {
            format!("0.{}{digits}", "0".repeat((-exp - 1) as usize))
        }
    } else {
        let tail = if digits.len() > 1 { format!(".{}", &digits[1..]) } else { String::new() };
        format!("{}{tail}e{}{:02}", &digits[..1], if exp < 0 { '-' } else { '+' }, exp.abs())
    };
    format!("{sign}{body}")
}

/// a // b, Python's floor division of integers.
pub fn floordiv(a: i64, b: i64) -> Result<i64> {
    if b == 0 {
        return uncaught("ZeroDivisionError", "integer division or modulo by zero");
    }
    let q = a / b;
    Ok(if a % b != 0 && ((a < 0) != (b < 0)) { q - 1 } else { q })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_reprs() {
        for (x, want) in [(1.0, "1.0"), (-0.5, "-0.5"), (1e-5, "1e-05"), (1.5e-5, "1.5e-05"), (1e16, "1e+16"),
                          (123456789012345.6, "123456789012345.6"), (0.0001, "0.0001"), (2.5e100, "2.5e+100"), (-0.0, "-0.0")] {
            assert_eq!(float_repr(x), want);
        }
        assert_eq!(floordiv(-90000, 7).unwrap(), -12858);
        assert_eq!(floordiv(90000, -7).unwrap(), -12858);
        assert_eq!(-floordiv(-90000, 3003).unwrap(), 30);
    }

    #[test]
    fn rounds_half_to_even() {
        assert_eq!(round(0.5), 0);
        assert_eq!(round(1.5), 2);
        assert_eq!(round(2.5), 2);
        assert_eq!(round(-0.5), 0);
        assert_eq!(round(2.4999), 2);
    }

    #[test]
    fn repr_like_python() {
        assert_eq!(repr_str("en"), "'en'");
        assert_eq!(repr_str("it's"), "\"it's\"");
        assert_eq!(repr_str("a\tb\\"), "'a\\tb\\\\'");
        assert_eq!(repr_str("\u{7f}é"), "'\\x7fé'");
    }

    #[test]
    fn bisects() {
        let a = [0, 10, 10, 20];
        assert_eq!(bisect_right(&a, 10, 0, 4), 3);
        assert_eq!(bisect_right(&a, -1, 0, 4), 0);
        assert_eq!(bisect_right_f(&a, 10.5, 0, 4), 3);
        assert_eq!(bisect_right_f(&a, 25.0, 1, 4), 4);
    }

    #[test]
    fn struct_ranges() {
        let mut b = [0u8; 4];
        assert!(put_u32(&mut b, 0, -1).is_err());
        assert!(put_u16(&mut b, 0, 65536).is_err());
        put_u16(&mut b, 1, 0x1234).unwrap();
        assert_eq!(b, [0, 0x12, 0x34, 0]);
    }
}

/// A value as Python holds it after json.load, where the code checks its
/// type itself (isinstance) and prints its repr().
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Val>),
}

impl Val {
    pub fn repr(&self) -> String {
        match self {
            Val::None => "None".into(),
            Val::Bool(b) => (if *b { "True" } else { "False" }).into(),
            Val::Int(i) => i.to_string(),
            Val::Float(x) => float_repr(*x),
            Val::Str(s) => repr_str(s),
            Val::List(v) => format!("[{}]", v.iter().map(|x| x.repr()).collect::<Vec<_>>().join(", ")),
        }
    }

    /// isinstance(v, int) (a bool is one), and its value
    pub fn int(&self) -> Option<i64> {
        match self {
            Val::Int(i) => Some(*i),
            Val::Bool(b) => Some(*b as i64),
            _ => None,
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Val::None => false,
            Val::Bool(b) => *b,
            Val::Int(i) => *i != 0,
            Val::Float(x) => *x != 0.0,
            Val::Str(s) => !s.is_empty(),
            Val::List(v) => !v.is_empty(),
        }
    }
}

/// float(s) of a str: Python's syntax (surrounding whitespace, Unicode
/// decimal digits, "_" between digits, inf / infinity / nan in any case),
/// correctly rounded; ValueError as Python words it otherwise.
pub fn float_str(s: &str) -> Result<f64> {
    let bad = || crate::errors::uncaught("ValueError", format!("could not convert string to float: {}", repr_str(s)));
    let mut t = String::new();
    for c in crate::unicode::strip(s).chars() {
        if let Some(d) = crate::unicode::decimal(c) {
            t.push(char::from_digit(d, 10).unwrap());
        } else if crate::unicode::space(c) {
            t.push(' ');
        } else if c.is_ascii() {
            t.push(c);
        } else {
            return bad();
        }
    }
    let b = t.as_bytes();
    for (k, c) in b.iter().enumerate() {
        if *c == b'_' && !(k > 0 && b[k - 1].is_ascii_digit() && b.get(k + 1).is_some_and(|n| n.is_ascii_digit())) {
            return bad();
        }
    }
    let t: String = t.chars().filter(|c| *c != '_').collect();
    let (sign, body) = match t.strip_prefix('-') {
        Some(r) => (-1.0, r),
        None => (1.0, t.strip_prefix('+').unwrap_or(&t)),
    };
    let lower = body.to_ascii_lowercase();
    if lower == "inf" || lower == "infinity" {
        return Ok(sign * f64::INFINITY);
    }
    if lower == "nan" {
        return Ok(f64::NAN.copysign(sign));
    }
    // digits [. digits] [e [sign] digits], at least one digit before the exponent
    let bytes = body.as_bytes();
    let mut k = 0;
    let digits = |k: &mut usize| {
        let s = *k;
        while *k < bytes.len() && bytes[*k].is_ascii_digit() {
            *k += 1;
        }
        *k - s
    };
    let mut n = digits(&mut k);
    if k < bytes.len() && bytes[k] == b'.' {
        k += 1;
        n += digits(&mut k);
    }
    if n == 0 {
        return bad();
    }
    if k < bytes.len() && (bytes[k] == b'e' || bytes[k] == b'E') {
        k += 1;
        if k < bytes.len() && (bytes[k] == b'+' || bytes[k] == b'-') {
            k += 1;
        }
        if digits(&mut k) == 0 {
            return bad();
        }
    }
    if k != bytes.len() {
        return bad();
    }
    Ok(sign * body.parse::<f64>().unwrap())
}

/// str.splitlines()
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((k, c)) = chars.next() {
        if matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(&s[start..k]);
            let mut end = k + c.len_utf8();
            if c == '\r' && chars.peek().is_some_and(|(_, n)| *n == '\n') {
                chars.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}
