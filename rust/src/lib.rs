//! vtskit in Rust: a port of the Python package's program-stream reading
//! (vtskit.ps), navigation packs (vtskit.nav), subpicture units
//! (vtskit.spu), subtitles (vtskit.subtitles), menus and a title's buttons
//! (vtskit.menu) and titleset writer (vtskit.titleset), byte for byte.
//!
//! Written from vtskit's own Python source; its tests compare the two on
//! the same inputs (tests/test_rust_parity.py in the repository).

pub mod contract;
pub mod errors;
pub mod json;
pub mod mapped;
pub mod menu;
pub mod nav;
pub mod ps;
pub mod py;
pub mod spu;
pub mod subtitles;
pub mod titleset;

pub use errors::{Error, Result};
