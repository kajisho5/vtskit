//! Python's unbounded int, as far as vtskit.lang needs it: numbers read
//! from a command text (any number of digits), compared, printed, and the
//! one bitwise OR of a jump code (`0x8000 | ttn << 8 | pttn`).

use std::cmp::Ordering;
use std::fmt;

/// An int: `S` for every value an i128 holds, `B` above it (magnitude as
/// little-endian 32-bit limbs; only positive values get that large here).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Int {
    S(i128),
    B(Vec<u32>),
}

fn trim(mut limbs: Vec<u32>) -> Vec<u32> {
    while limbs.last() == Some(&0) {
        limbs.pop();
    }
    limbs
}

fn from_limbs(limbs: Vec<u32>) -> Int {
    let limbs = trim(limbs);
    if limbs.len() <= 4 {
        let mut v: u128 = 0;
        for (k, l) in limbs.iter().enumerate() {
            v |= (*l as u128) << (32 * k);
        }
        if v <= i128::MAX as u128 {
            return Int::S(v as i128);
        }
    }
    Int::B(limbs)
}

impl Int {
    pub fn small(v: i64) -> Int {
        Int::S(v as i128)
    }

    /// int() of decimal digit values (most significant first).
    pub fn from_digits(digits: &[u32]) -> Int {
        let mut limbs: Vec<u32> = Vec::new();
        for &d in digits {
            let mut carry = d as u64;
            for l in limbs.iter_mut() {
                let v = *l as u64 * 10 + carry;
                *l = v as u32;
                carry = v >> 32;
            }
            if carry > 0 {
                limbs.push(carry as u32);
            }
        }
        from_limbs(limbs)
    }

    /// The value when it fits an i64.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Int::S(v) => i64::try_from(*v).ok(),
            Int::B(_) => None,
        }
    }

    pub fn is_zero(&self) -> bool {
        *self == Int::S(0)
    }

    /// `low <= self <= high`
    pub fn within(&self, low: i64, high: i64) -> bool {
        match self {
            Int::S(v) => (low as i128) <= *v && *v <= high as i128,
            Int::B(_) => false,
        }
    }

    /// `a | self` for an `a` that fits an i128 (Python's two's complement
    /// on unbounded ints).
    pub fn or_small(&self, a: i128) -> Int {
        match self {
            Int::S(v) => Int::S(a | v),
            Int::B(limbs) => {
                if a < 0 {
                    // every bit above an i128's is set in `a`: the result is negative and fits
                    let mut low: u128 = 0;
                    for (k, l) in limbs.iter().take(4).enumerate() {
                        low |= (*l as u128) << (32 * k);
                    }
                    Int::S(a | low as i128)
                } else {
                    let mut out = limbs.clone();
                    for k in 0..4 {
                        out[k] |= ((a as u128) >> (32 * k)) as u32;
                    }
                    from_limbs(out)
                }
            }
        }
    }
}

fn limbs_of(v: u128) -> Vec<u32> {
    trim((0..4).map(|k| (v >> (32 * k)) as u32).collect())
}

impl Int {
    /// The limbs of a value that is not negative.
    fn magnitude(&self) -> Vec<u32> {
        match self {
            Int::S(v) => limbs_of(*v as u128),
            Int::B(l) => l.clone(),
        }
    }

    /// int(x) of a float that is a whole number (math.ceil, round).
    pub fn from_f64(x: f64) -> Int {
        if x.abs() < 1.7e38 {
            return Int::S(x as i128);
        }
        if x < 0.0 {
            return Int::S(i128::MIN); // (no value this large and negative reaches here)
        }
        let bits = x.to_bits();
        let exp = ((bits >> 52) & 0x7FF) as i64 - 1075;
        let mant = (bits & ((1u64 << 52) - 1)) | (1u64 << 52);
        let (words, shift) = ((exp / 32) as usize, (exp % 32) as u32);
        let mut out = vec![0u32; words + 3];
        let m = (mant as u128) << shift;
        for k in 0..3 {
            out[words + k] = (m >> (32 * k)) as u32;
        }
        from_limbs(out)
    }

    /// self * m + a, for values that are not negative.
    pub fn mul_add(&self, m: u32, a: &Int) -> Int {
        let mut out = self.magnitude();
        let mut carry = 0u64;
        for l in out.iter_mut() {
            let v = *l as u64 * m as u64 + carry;
            *l = v as u32;
            carry = v >> 32;
        }
        out.push(carry as u32);
        let add = a.magnitude();
        let mut carry = 0u64;
        for k in 0..out.len().max(add.len()) {
            if k == out.len() {
                out.push(0);
            }
            let v = out[k] as u64 + *add.get(k).unwrap_or(&0) as u64 + carry;
            out[k] = v as u32;
            carry = v >> 32;
        }
        out.push(carry as u32);
        from_limbs(out)
    }

    /// (self // d, self % d), Python's floor division by a positive number.
    pub fn divmod(&self, d: u32) -> (Int, i64) {
        match self {
            Int::S(v) => (Int::S(v.div_euclid(d as i128)), v.rem_euclid(d as i128) as i64),
            Int::B(limbs) => {
                let mut q = limbs.clone();
                let mut rem = 0u64;
                for l in q.iter_mut().rev() {
                    let v = (rem << 32) | *l as u64;
                    *l = (v / d as u64) as u32;
                    rem = v % d as u64;
                }
                (from_limbs(q), rem as i64)
            }
        }
    }

    /// float(self): correctly rounded, None where Python raises
    /// OverflowError (int too large to convert to float).
    pub fn to_f64(&self) -> Option<f64> {
        let x = match self {
            Int::S(v) => *v as f64,
            Int::B(_) => self.to_string().parse::<f64>().unwrap(),
        };
        x.is_finite().then_some(x)
    }
}

impl Ord for Int {
    fn cmp(&self, other: &Int) -> Ordering {
        match (self, other) {
            (Int::S(a), Int::S(b)) => a.cmp(b),
            (Int::S(_), Int::B(_)) => Ordering::Less,
            (Int::B(_), Int::S(_)) => Ordering::Greater,
            (Int::B(a), Int::B(b)) => a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev())),
        }
    }
}

impl PartialOrd for Int {
    fn partial_cmp(&self, other: &Int) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Int {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Int::S(v) => write!(f, "{v}"),
            Int::B(limbs) => {
                let mut limbs = limbs.clone();
                let mut chunks = Vec::new();
                while !limbs.is_empty() {
                    let mut rem: u64 = 0;
                    for l in limbs.iter_mut().rev() {
                        let v = (rem << 32) | *l as u64;
                        *l = (v / 1_000_000_000) as u32;
                        rem = v % 1_000_000_000;
                    }
                    chunks.push(rem as u32);
                    limbs = trim(limbs);
                }
                let mut s = chunks.pop().unwrap().to_string();
                for c in chunks.iter().rev() {
                    s.push_str(&format!("{c:09}"));
                }
                write!(f, "{s}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn digits(s: &str) -> Vec<u32> {
        s.chars().map(|c| c.to_digit(10).unwrap()).collect()
    }

    #[test]
    fn reads_and_prints() {
        for s in ["0", "7", "65535", "170141183460469231731687303715884105727",
                  "170141183460469231731687303715884105728", "99999999999999999999999999999999999999999999"] {
            let v = Int::from_digits(&digits(s));
            assert_eq!(v.to_string(), s);
        }
        assert_eq!(Int::from_digits(&digits("007")), Int::S(7));
    }

    #[test]
    fn orders_and_ors() {
        let big = Int::from_digits(&digits("340282366920938463463374607431768211456")); // 2**128
        assert!(big > Int::S(i128::MAX));
        assert_eq!(big.or_small(0x8000 | 1 << 8).to_string(), "340282366920938463463374607431768244480");
        assert_eq!(big.or_small(-256).to_string(), "-256");
    }

    #[test]
    fn floats_and_arithmetic() {
        assert_eq!(Int::from_f64(1e300).to_string(), format!("{:.0}", 1e300));
        assert_eq!(Int::from_f64(-7.0), Int::S(-7));
        let h = Int::from_digits(&digits("99999999999999999999999999999999999999999"));
        assert_eq!(h.mul_add(3600, &Int::S(61)).to_string(), "359999999999999999999999999999999999999996461");
        assert_eq!(Int::S(-5).divmod(3600), (Int::S(-1), 3595));
        let (q, r) = Int::from_f64(1e300).divmod(3600);
        assert_eq!(r, 2160);
        assert_eq!(q.to_string(), "277777777777777792362433404223450069084574605863377543032181698753278460552474498829547604189013295567695678842467743938039589787600119604345775606885196384124552000257382167704952842720774469460935820343047444429189199733046566911131847984105595137383127441338904678566143241520054551907072055705");
    }
}
