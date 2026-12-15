//! Open a file for reading without following a symlink or waiting on a pipe.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// The caller checks the opened handle is a regular file. Fails closed where this cannot be
/// promised (non-unix).
pub fn open_nofollow(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits().cast_signed())
            .open(path)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, OpenOptions::new());
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
}
