//! vtskit in Rust: a port of the whole Python package, byte for byte:
//! program-stream reading (vtskit.ps), navigation packs (vtskit.nav),
//! subpicture units (vtskit.spu), subtitles (vtskit.subtitles), menus and
//! a title's buttons (vtskit.menu), the titleset writer
//! (vtskit.titleset), the virtual machine's commands (vtskit.vm),
//! dvdauthor's command language (vtskit.lang), the video manager
//! (vtskit.vmg), reading chapters back from the IFOs (vtskit.ifo) and the
//! bitrate plan (vtskit.plan).
//!
//! Written from vtskit's own Python source; its tests compare the two on
//! the same inputs (tests/test_rust_parity.py in the repository). `py`,
//! `pyint` and `unicode` hold what the port needs of Python itself: its
//! number formatting, its unbounded integers and the character classes of
//! its regular expressions and str methods.

pub mod contract;
pub mod errors;
pub mod ifo;
pub mod json;
pub mod lang;
pub mod mapped;
pub mod menu;
pub mod nav;
pub mod plan;
pub mod ps;
pub mod py;
pub mod pyint;
pub mod spu;
pub mod subtitles;
pub mod titleset;
pub mod unicode;
pub mod vm;
pub mod vmg;

pub use errors::{Error, Result};
