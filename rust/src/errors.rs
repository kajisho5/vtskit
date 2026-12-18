//! The errors: `VtsError` (the one vtskit raises), an operating system
//! error (Python's OSError, as `open` raises it), and a stand-in for an
//! exception the Python code does not catch (a traceback there).

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// vtskit.errors.VtsError
    Vts(String),
    /// OSError, already in Python's words ("[Errno 2] No such file or directory: 'x'")
    Os(String),
    /// an exception Python would not catch: its type and message
    Uncaught(&'static str, String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn vts<T>(msg: impl Into<String>) -> Result<T> {
    Err(Error::Vts(msg.into()))
}

pub fn uncaught<T>(kind: &'static str, msg: impl Into<String>) -> Result<T> {
    Err(Error::Uncaught(kind, msg.into()))
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Vts(m) | Error::Os(m) => write!(f, "{m}"),
            Error::Uncaught(k, m) => write!(f, "{k}: {m}"),
        }
    }
}

impl std::error::Error for Error {}

/// An io::Error as Python's OSError prints it, for the file `path`.
pub fn os_error(e: &std::io::Error, path: &str) -> Error {
    match e.raw_os_error() {
        Some(code) => {
            let text = e.to_string();
            let text = match text.rfind(" (os error ") {
                Some(k) => text[..k].to_string(),
                None => text,
            };
            Error::Os(format!("[Errno {code}] {text}: {}", crate::py::repr_str(path)))
        }
        None => Error::Os(e.to_string()),
    }
}
