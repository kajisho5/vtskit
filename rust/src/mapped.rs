//! A title's stream as vtskit holds it (ps.Mapped): a file mapped
//! read-only, with what is written into it (the navigation packs) kept
//! aside, or bytes in memory (a stream whose packs of padding alone were
//! dropped). A title of gigabytes is never read into memory.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;

use crate::errors::{os_error, Error, Result};

/// The bytes of a file, mapped where the system allows it.
pub struct Map {
    #[cfg(all(unix, target_pointer_width = "64"))]
    ptr: *const u8,
    #[cfg(all(unix, target_pointer_width = "64"))]
    len: usize,
    #[cfg(not(all(unix, target_pointer_width = "64")))]
    data: Vec<u8>,
}

#[cfg(all(unix, target_pointer_width = "64"))]
mod sys {
    use std::os::raw::{c_int, c_void};
    pub const PROT_READ: c_int = 1;
    pub const MAP_PRIVATE: c_int = 2;
    extern "C" {
        pub fn mmap(addr: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64)
            -> *mut c_void;
        pub fn munmap(addr: *mut c_void, len: usize) -> c_int;
    }
}

impl Map {
    #[cfg(all(unix, target_pointer_width = "64"))]
    fn new(file: &File, len: usize, path: &str) -> Result<Map> {
        use std::os::unix::io::AsRawFd;
        // SAFETY: a private read-only mapping of an open file, unmapped in Drop.
        let p = unsafe { sys::mmap(std::ptr::null_mut(), len, sys::PROT_READ, sys::MAP_PRIVATE, file.as_raw_fd(), 0) };
        if p as isize == -1 {
            return Err(os_error(&std::io::Error::last_os_error(), path));
        }
        Ok(Map { ptr: p as *const u8, len })
    }

    #[cfg(not(all(unix, target_pointer_width = "64")))]
    fn new(file: &File, _len: usize, path: &str) -> Result<Map> {
        use std::io::Read;
        let mut data = Vec::new();
        (&*file).read_to_end(&mut data).map_err(|e| os_error(&e, path))?;
        Ok(Map { data })
    }

    pub fn bytes(&self) -> &[u8] {
        #[cfg(all(unix, target_pointer_width = "64"))]
        {
            // SAFETY: the mapping lives as long as self and is never written.
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
        #[cfg(not(all(unix, target_pointer_width = "64")))]
        {
            &self.data
        }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        #[cfg(all(unix, target_pointer_width = "64"))]
        unsafe {
            sys::munmap(self.ptr as *mut _, self.len);
        }
    }
}

/// Open a file as Python's open(path, "rb") does: an error for a missing
/// file or a folder.
pub fn open(path: &str) -> Result<File> {
    let f = File::open(path).map_err(|e| os_error(&e, path))?;
    let meta = f.metadata().map_err(|e| os_error(&e, path))?;
    if meta.is_dir() {
        return Err(os_error(&std::io::Error::from_raw_os_error(21), path)); // EISDIR
    }
    Ok(f)
}

/// open(path, "rb").read()
pub fn read(path: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut f = open(path)?;
    let size = f.metadata().map(|m| m.len() as usize).unwrap_or(0);
    let mut data = Vec::with_capacity(size + 1);
    f.read_to_end(&mut data).map_err(|e| os_error(&e, path))?;
    Ok(data)
}

pub enum Buffer {
    Mem(Vec<u8>),
    Mapped { map: Map, patches: BTreeMap<usize, Vec<u8>> },
}

impl Buffer {
    /// ps.Mapped(path)
    pub fn map(path: &str) -> Result<Buffer> {
        let f = open(path)?;
        let len = f.metadata().map_err(|e| os_error(&e, path))?.len() as usize;
        if len == 0 {
            return Err(Error::Vts(format!("{path}: cannot mmap an empty file")));
        }
        Ok(Buffer::Mapped { map: Map::new(&f, len, path)?, patches: BTreeMap::new() })
    }

    pub fn len(&self) -> usize {
        self.base().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes as read, without what was written aside.
    pub fn base(&self) -> &[u8] {
        match self {
            Buffer::Mem(v) => v,
            Buffer::Mapped { map, .. } => map.bytes(),
        }
    }

    /// [start, stop), with what was written.
    pub fn slice(&self, start: usize, stop: usize) -> Cow<'_, [u8]> {
        match self {
            Buffer::Mem(v) => Cow::Borrowed(&v[start..stop]),
            Buffer::Mapped { map, patches } => {
                let data = &map.bytes()[start..stop];
                let mut out: Option<Vec<u8>> = None;
                // a patch starting before `start` may reach into the range
                let first = patches.range(..=start).next_back().map(|(&o, _)| o).unwrap_or(start);
                for (&o, b) in patches.range(first..stop) {
                    let (a0, a1) = (o.max(start), (o + b.len()).min(stop));
                    if a0 < a1 {
                        let v = out.get_or_insert_with(|| data.to_vec());
                        v[a0 - start..a1 - start].copy_from_slice(&b[a0 - o..a1 - o]);
                    }
                }
                match out {
                    Some(v) => Cow::Owned(v),
                    None => Cow::Borrowed(data),
                }
            }
        }
    }

    /// buffer[start:start + len(value)] = value
    pub fn set(&mut self, start: usize, value: &[u8]) {
        match self {
            Buffer::Mem(v) => v[start..start + value.len()].copy_from_slice(value),
            Buffer::Mapped { patches, .. } => {
                patches.insert(start, value.to_vec());
            }
        }
    }

    /// Copy [start, stop), as written, into `f`: the stretches no patch
    /// touches straight from the map, each run of patches as patched.
    pub fn write_range(&self, f: &mut impl Write, start: usize, stop: usize) -> std::io::Result<()> {
        match self {
            Buffer::Mem(v) => f.write_all(&v[start..stop]),
            Buffer::Mapped { map, patches } => {
                let data = map.bytes();
                let mut spans: Vec<(usize, usize)> = Vec::new();
                for (&o, b) in patches {
                    let e = o + b.len();
                    match spans.last_mut() {
                        Some(last) if o <= last.1 => last.1 = last.1.max(e),
                        _ => spans.push((o, e)),
                    }
                }
                let (mut k, mut at) = (0, start);
                while at < stop {
                    while k < spans.len() && spans[k].1 <= at {
                        k += 1;
                    }
                    let b;
                    if k < spans.len() && spans[k].0 <= at {
                        b = spans[k].1.min(stop);
                        f.write_all(&self.slice(at, b))?;
                    } else {
                        b = if k < spans.len() { spans[k].0.min(stop) } else { stop };
                        f.write_all(&data[at..b])?;
                    }
                    at = b;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_are_seen_and_written() {
        let dir = std::env::temp_dir().join(format!("vtskit-mapped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.bin");
        let data: Vec<u8> = (0..10000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let mut b = Buffer::map(path.to_str().unwrap()).unwrap();
        let mut want = data.clone();
        for (at, size) in [(0usize, 5usize), (5, 40), (2048 + 0x2D, 0x3D3), (2048 + 0x407, 0x3F9), (9993, 7), (9000, 1)] {
            let v: Vec<u8> = (0..size).map(|k| ((at + k) % 13) as u8).collect();
            b.set(at, &v);
            want[at..at + size].copy_from_slice(&v);
        }
        for (s, e) in [(0usize, 10000usize), (3, 50), (2048 + 0x30, 9001), (2048 + 0x400, 2048 + 0x408), (100, 100)] {
            assert_eq!(&*b.slice(s, e), &want[s..e]);
            let mut out = Vec::new();
            b.write_range(&mut out, s, e).unwrap();
            assert_eq!(out, &want[s..e]);
        }
        drop(b);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
