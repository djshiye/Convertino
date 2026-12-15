//! Putting a result into the output folder without ever overwriting
//! anything (design spec 11.1).
//!
//! The job folder lives in the cache, often on another file system than
//! the output folder, so results are copied, never renamed across folders:
//!
//! 1. The output folder is opened once (`O_DIRECTORY | O_NOFOLLOW`); every
//!    later step is an `*at()` call relative to it, so a swapped symlink
//!    can't redirect a write.
//! 2. `.<name>.convertino-partial-<random>` is created with
//!    `O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC`, mode 0600.
//! 3. The result is copied in (`copy_file_range`, falling back to
//!    read/write), reporting progress.
//! 4. The copy is flushed with `fsync`, then given mode `0666 & ~umask`.
//! 5. It is published with `renameat2(RENAME_NOREPLACE)` under the first
//!    free name (`name`, `name (1)` … `name (999)`). Where that is not
//!    supported (`EINVAL`), `linkat` + `unlinkat`; where hard links aren't
//!    supported either (FAT, exFAT), the final name is created with
//!    `O_EXCL` and the data copied into it.
//! 6. The folder is flushed with `fsync`.
//! 7. On any failure the partial file is removed.
//!
//! Results are read from the job folder the same way, relative to a
//! descriptor and without following symlinks, because the sandboxed worker
//! could have changed anything in it.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use rustix::fs::{AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags};
use rustix::io::Errno;

/// Marker in the names of partial files.
pub const PARTIAL_MARK: &str = ".convertino-partial-";
/// Most numbered names tried, as in `name (999)`.
const MAX_NUMBER: u32 = 999;
/// How deep a result folder may nest.
const MAX_DEPTH: u32 = 2;

/// Counts copied bytes and reports progress; returning `false` from the
/// callback cancels the copy.
pub struct Copier<'a> {
    done: u64,
    total: u64,
    on_progress: &'a mut dyn FnMut(u64, u64) -> bool,
}

impl<'a> Copier<'a> {
    /// A copier for `total` bytes.
    pub fn new(total: u64, on_progress: &'a mut dyn FnMut(u64, u64) -> bool) -> Self {
        Copier {
            done: 0,
            total,
            on_progress,
        }
    }

    fn advance(&mut self, n: u64) -> io::Result<()> {
        self.done = self.done.saturating_add(n);
        if (self.on_progress)(self.done, self.total.max(self.done)) {
            Ok(())
        } else {
            Err(io::Error::from(io::ErrorKind::Interrupted))
        }
    }
}

/// How to publish, from best to most compatible. Tests start further down
/// the list to exercise the fallbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    /// `renameat2(RENAME_NOREPLACE)`.
    Rename,
    /// `linkat`, then `unlinkat` of the partial file.
    Link,
    /// Create the final name with `O_EXCL` and copy into it.
    Create,
    /// `renameat` over the first name (the user chose Replace); if the
    /// filesystem can't rename, the next free name as with `Rename`.
    Replace,
}

/// A result found in the job's output folder.
#[derive(Debug)]
pub enum Found {
    /// A single regular file.
    File(File),
    /// A folder of plain files (multi-file results).
    Folder(OwnedFd),
}

fn errno(e: Errno) -> io::Error {
    io::Error::from_raw_os_error(e.raw_os_error())
}

/// Opens folder `name` in `dir` without following symlinks.
pub fn open_dir_at(dir: BorrowedFd, name: &OsStr) -> io::Result<OwnedFd> {
    rustix::fs::openat(
        dir,
        name,
        OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
        Mode::empty(),
    )
    .map_err(errno)
}

/// Opens regular file `name` in `dir` for reading, without following
/// symlinks or blocking on a FIFO.
pub fn open_file_at(dir: BorrowedFd, name: &OsStr) -> io::Result<File> {
    let fd = rustix::fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map_err(errno)?;
    let st = rustix::fs::fstat(&fd).map_err(errno)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(File::from(fd))
}

/// Entry names a worker may give the files of a result folder: no hidden
/// names, nothing that could climb out.
fn valid_name(name: &[u8]) -> bool {
    !name.is_empty() && name.len() <= 255 && !name.starts_with(b".") && !name.contains(&b'/')
}

/// The entries of a folder, as (name, type), without following symlinks.
fn entries(dir: BorrowedFd) -> io::Result<Vec<(OsString, FileType)>> {
    let mut out = Vec::new();
    for e in rustix::fs::Dir::read_from(dir).map_err(errno)? {
        let e = e.map_err(errno)?;
        let name = e.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        let os = OsStr::from_bytes(name).to_owned();
        let ty = rustix::fs::statat(dir, &os, AtFlags::SYMLINK_NOFOLLOW)
            .map(|st| FileType::from_raw_mode(st.st_mode))
            .map_err(errno)?;
        out.push((os, ty));
        if out.len() > 100_000 {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Total size of a plain result folder, or an error if it holds anything
/// but regular files and folders, is too deep, or has no file at all.
pub fn plain_folder_size(dir: BorrowedFd, depth: u32) -> io::Result<(u64, usize)> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let (mut size, mut files) = (0u64, 0usize);
    for (name, ty) in entries(dir)? {
        if !valid_name(name.as_bytes()) {
            return Err(bad());
        }
        match ty {
            FileType::RegularFile => {
                let f = open_file_at(dir, &name)?;
                size = size.saturating_add(f.metadata()?.len());
                files += 1;
            }
            FileType::Directory if depth < MAX_DEPTH => {
                let sub = open_dir_at(dir, &name)?;
                let (s, n) = plain_folder_size(sub.as_fd(), depth + 1)?;
                size = size.saturating_add(s);
                files += n;
            }
            _ => return Err(bad()),
        }
    }
    Ok((size, files))
}

/// Finds the worker's result in its output folder `out`: `result.<ext>`, or
/// a folder `result` of plain files. Symlinks, special files and empty
/// results are refused.
pub fn find_result(out: BorrowedFd, ext: &str) -> io::Result<Found> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let file = OsString::from(format!("result.{ext}"));
    match open_file_at(out, &file) {
        Ok(f) if f.metadata()?.len() > 0 => return Ok(Found::File(f)),
        Ok(_) => return Err(bad()),
        Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {}
        Err(_) => return Err(bad()),
    }
    let dir = open_dir_at(out, OsStr::new("result")).map_err(|_| bad())?;
    match plain_folder_size(dir.as_fd(), 0) {
        Ok((_, files)) if files > 0 => Ok(Found::Folder(dir)),
        _ => Err(bad()),
    }
}

/// Copies all of `src` (from its current position) to `dst`, with
/// `copy_file_range` (which may share blocks on file systems that support
/// it) and plain read/write where that is not supported.
fn copy_data(src: &mut File, dst: &mut File, c: &mut Copier) -> io::Result<()> {
    const CHUNK: usize = 8 << 20;
    loop {
        match rustix::fs::copy_file_range(&*src, None, &*dst, None, CHUNK) {
            Ok(0) => return Ok(()),
            Ok(n) => c.advance(n as u64)?,
            Err(Errno::XDEV | Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP | Errno::PERM) => {
                break;
            }
            Err(e) => return Err(errno(e)),
        }
    }
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        dst.write_all(buf.get(..n).unwrap_or_default())?;
        c.advance(n as u64)?;
    }
}

/// A random suffix for partial files.
fn random_suffix() -> String {
    let mut bytes = [0u8; 8];
    let _ = rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty());
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    bytes
        .iter()
        .map(|b| {
            char::from(
                ALPHABET
                    .get(usize::from(*b) % ALPHABET.len())
                    .copied()
                    .unwrap_or(b'x'),
            )
        })
        .collect()
}

/// Whether `name` is one of our partial files.
pub fn is_partial_name(name: &[u8]) -> bool {
    let Ok(s) = std::str::from_utf8(name) else {
        return false;
    };
    s.starts_with('.')
        && s.rfind(PARTIAL_MARK)
            .is_some_and(|i| i > 1 && s.len() > i + PARTIAL_MARK.len())
}

/// Removes `name` from `dir` when the value is dropped, unless disarmed.
struct Cleanup<'a> {
    dir: BorrowedFd<'a>,
    name: Option<OsString>,
}

impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        if let Some(n) = self.name.take() {
            let _ = rustix::fs::unlinkat(self.dir, &n, AtFlags::empty());
        }
    }
}

/// An output folder, opened once.
#[derive(Debug)]
pub struct OutputDir {
    fd: OwnedFd,
}

impl OutputDir {
    /// Opens `path`. The path is resolved once (so a Downloads folder that
    /// is itself a symlink still works); from then on everything is
    /// relative to the open folder.
    pub fn open(path: &Path) -> io::Result<OutputDir> {
        let real = std::fs::canonicalize(path)?;
        let fd = rustix::fs::openat(
            rustix::fs::CWD,
            &real,
            OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDONLY,
            Mode::empty(),
        )
        .map_err(errno)?;
        Ok(OutputDir { fd })
    }

    /// Whether the folder looks writable, checked before a long conversion.
    pub fn writable(&self) -> bool {
        rustix::fs::accessat(
            &self.fd,
            ".",
            rustix::fs::Access::WRITE_OK,
            AtFlags::EACCESS,
        )
        .is_ok()
    }

    /// Publishes regular file `src` as `names(0)`, or the first free
    /// `names(n)`, and returns the name used.
    pub fn publish_file(
        &self,
        src: &mut File,
        names: &dyn Fn(u32) -> String,
        c: &mut Copier,
        strategy: Strategy,
    ) -> io::Result<String> {
        let dir = self.fd.as_fd();
        // A file name holds at most 255 bytes: the partial name keeps as
        // much of the final name as fits beside the marker.
        let room = 255 - 1 - PARTIAL_MARK.len() - 8;
        let partial = OsString::from(format!(
            ".{}{PARTIAL_MARK}{}",
            crate::naming::shorten(&names(0), room),
            random_suffix()
        ));
        let fd = rustix::fs::openat(
            dir,
            &partial,
            OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::RDWR,
            Mode::from_raw_mode(0o600),
        )
        .map_err(errno)?;
        let mut cleanup = Cleanup {
            dir,
            name: Some(partial.clone()),
        };
        // Marks the partial file as in use, so clean-up at start-up skips it.
        let _ = rustix::fs::flock(&fd, FlockOperation::NonBlockingLockExclusive);
        let mut part = File::from(fd);
        copy_data(src, &mut part, c)?;
        part.sync_all()?;
        let mode = 0o666 & !crate::procfs::umask();
        rustix::fs::fchmod(&part, Mode::from_raw_mode(mode)).map_err(errno)?;
        let name = self.place(&mut part, &partial, names, strategy, &mut cleanup)?;
        // After a link or a copy, this removes the partial file.
        drop(cleanup);
        rustix::fs::fsync(dir).map_err(errno)?;
        Ok(name)
    }

    /// Gives the finished partial file its final name (step 5).
    fn place(
        &self,
        part: &mut File,
        partial: &OsStr,
        names: &dyn Fn(u32) -> String,
        mut strategy: Strategy,
        cleanup: &mut Cleanup,
    ) -> io::Result<String> {
        let dir = self.fd.as_fd();
        let mut n = 0;
        while n <= MAX_NUMBER {
            let name = names(n);
            let result = match strategy {
                // Atomically replaces the existing name, which is never
                // followed if it is a link (rename acts on the entry itself).
                Strategy::Replace if n == 0 => {
                    rustix::fs::renameat(dir, partial, dir, &name).map(|()| cleanup.name = None)
                }
                Strategy::Rename | Strategy::Replace => {
                    rustix::fs::renameat_with(dir, partial, dir, &name, RenameFlags::NOREPLACE)
                        .map(|()| cleanup.name = None)
                }
                Strategy::Link => rustix::fs::linkat(dir, partial, dir, &name, AtFlags::empty()),
                Strategy::Create => self
                    .create_copy(part, &name)
                    .map_err(|e| e.raw_os_error().map_or(Errno::IO, Errno::from_raw_os_error)),
            };
            match (strategy, result) {
                (_, Ok(())) => return Ok(name),
                (_, Err(Errno::EXIST)) => n += 1,
                // Replace never puts a file over a folder: next free name.
                (Strategy::Replace, Err(Errno::ISDIR | Errno::NOTEMPTY)) => n += 1,
                (
                    Strategy::Rename | Strategy::Replace,
                    Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP),
                ) => {
                    strategy = Strategy::Link;
                }
                (
                    Strategy::Link,
                    Err(Errno::PERM | Errno::OPNOTSUPP | Errno::NOSYS | Errno::MLINK | Errno::XDEV),
                ) => strategy = Strategy::Create,
                (_, Err(e)) => return Err(errno(e)),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    /// Creates `name` exclusively and copies the partial file into it. A
    /// half-written `name` is removed again.
    fn create_copy(&self, part: &mut File, name: &str) -> io::Result<()> {
        let dir = self.fd.as_fd();
        let fd = rustix::fs::openat(
            dir,
            name,
            OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::WRONLY,
            Mode::from_raw_mode(0o666),
        )
        .map_err(errno)?;
        let mut done = Cleanup {
            dir,
            name: Some(name.into()),
        };
        let mut out = File::from(fd);
        part.seek(SeekFrom::Start(0))?;
        copy_data(part, &mut out, &mut Copier::new(0, &mut |_, _| true))?;
        out.sync_all()?;
        done.name = None;
        Ok(())
    }

    /// Creates folder `names(0)`, or the first free `names(n)`, and returns
    /// its name and the opened folder.
    pub fn make_folder(&self, names: &dyn Fn(u32) -> String) -> io::Result<(String, OutputDir)> {
        for n in 0..=MAX_NUMBER {
            let name = names(n);
            match rustix::fs::mkdirat(&self.fd, &name, Mode::from_raw_mode(0o777)) {
                Ok(()) => {
                    let fd = open_dir_at(self.fd.as_fd(), OsStr::new(&name))?;
                    return Ok((name, OutputDir { fd }));
                }
                Err(Errno::EXIST) => {}
                Err(e) => return Err(errno(e)),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    /// Publishes result folder `src` as a new folder `names(n)`, copying
    /// its files the safe way. On failure, whatever was created is removed.
    pub fn publish_folder(
        &self,
        src: BorrowedFd,
        names: &dyn Fn(u32) -> String,
        c: &mut Copier,
    ) -> io::Result<String> {
        let (name, dest) = self.make_folder(names)?;
        match dest.copy_tree(src, c, 0) {
            Ok(()) => {
                rustix::fs::fsync(&self.fd).map_err(errno)?;
                Ok(name)
            }
            Err(e) => {
                let _ = remove_tree_at(self.fd.as_fd(), OsStr::new(&name), 0);
                Err(e)
            }
        }
    }

    fn copy_tree(&self, src: BorrowedFd, c: &mut Copier, depth: u32) -> io::Result<()> {
        for (name, ty) in entries(src)? {
            let text = name.to_string_lossy().into_owned();
            if !valid_name(name.as_bytes()) || text.as_bytes() != name.as_bytes() {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            match ty {
                FileType::RegularFile => {
                    let mut f = open_file_at(src, &name)?;
                    let fixed = text.clone();
                    self.publish_file(&mut f, &move |_| fixed.clone(), c, Strategy::Rename)?;
                }
                FileType::Directory if depth < MAX_DEPTH => {
                    let sub = open_dir_at(src, &name)?;
                    let (_, dest) = self.make_folder(&|_| text.clone())?;
                    dest.copy_tree(sub.as_fd(), c, depth + 1)?;
                }
                _ => return Err(io::Error::from(io::ErrorKind::InvalidData)),
            }
        }
        rustix::fs::fsync(&self.fd).map_err(errno)
    }

    /// Removes partial files left in this folder by publishing that was cut
    /// short. A partial file still being written is locked and kept.
    pub fn clean_partials(&self) {
        let Ok(list) = entries(self.fd.as_fd()) else {
            return;
        };
        for (name, ty) in list {
            if ty != FileType::RegularFile || !is_partial_name(name.as_bytes()) {
                continue;
            }
            let Ok(f) = open_file_at(self.fd.as_fd(), &name) else {
                continue;
            };
            if rustix::fs::flock(&f, FlockOperation::NonBlockingLockExclusive).is_ok() {
                let _ = rustix::fs::unlinkat(&self.fd, &name, AtFlags::empty());
            }
        }
    }
}

/// Removes `name` (a file or a folder we created) from `dir`.
fn remove_tree_at(dir: BorrowedFd, name: &OsStr, depth: u32) -> io::Result<()> {
    if let Ok(sub) = open_dir_at(dir, name) {
        if depth <= MAX_DEPTH + 1 {
            for (child, _) in entries(sub.as_fd())? {
                let _ = remove_tree_at(sub.as_fd(), &child, depth + 1);
            }
        }
        rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR).map_err(errno)
    } else {
        rustix::fs::unlinkat(dir, name, AtFlags::empty()).map_err(errno)
    }
}

#[cfg(test)]
#[path = "publish_tests.rs"]
mod tests;
