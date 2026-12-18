//! vtskit in Rust: a port of the Python package's program-stream reading
//! (vtskit.ps), navigation packs (vtskit.nav) and titleset writer
//! (vtskit.titleset, without menus and title buttons), byte for byte.
//!
//! Written from vtskit's own Python source; its tests compare the two on
//! the same inputs (tests/test_rust_parity.py in the repository).

pub mod contract;
pub mod errors;
pub mod json;
pub mod mapped;
pub mod nav;
pub mod ps;
pub mod py;
pub mod titleset;

pub use errors::{Error, Result};
