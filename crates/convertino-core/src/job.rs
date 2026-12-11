//! Private job folders in the user's cache, one per sandboxed run.
//!
//! A job folder is `$XDG_CACHE_HOME/convertino/jobs/job-<random>/`, mode
//! 0700, holding `in/` (the input, when it is copied or linked), `out/`
//! (what the worker produces) and `tmp/` (the worker's scratch space). It is
//! locked with `flock` while in use, so [`clean_stale_jobs`] never removes
//! the folder of a running job, and it is deleted when the job ends.

use std::fs::File;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use rustix::fs::FlockOperation;

/// The folder holding every job folder, or `None` without a home folder.
pub fn jobs_root() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".cache"))
        })?;
    Some(cache.join("convertino").join("jobs"))
}

/// A job folder, deleted on drop.
#[derive(Debug)]
pub struct JobDir {
    dir: tempfile::TempDir,
    // Held for the job's lifetime: the flock marks the folder as in use.
    _lock: File,
}

impl JobDir {
    /// Makes a new, empty job folder under [`jobs_root`].
    pub fn create() -> io::Result<JobDir> {
        let root = jobs_root().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        Self::create_in(&root)
    }

    /// Makes a new, empty job folder under `root`.
    pub fn create_in(root: &Path) -> io::Result<JobDir> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)?;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .prefix("job-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        for sub in ["in", "out", "tmp"] {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(dir.path().join(sub))?;
        }
        let lock = File::open(dir.path())?;
        rustix::fs::flock(&lock, FlockOperation::NonBlockingLockExclusive)?;
        Ok(JobDir { dir, _lock: lock })
    }

    /// The job folder itself.
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    /// Where the input is linked or copied.
    pub fn input_dir(&self) -> PathBuf {
        self.path().join("in")
    }
    /// Where the worker writes its result.
    pub fn out(&self) -> PathBuf {
        self.path().join("out")
    }
    /// The worker's scratch folder.
    pub fn tmp(&self) -> PathBuf {
        self.path().join("tmp")
    }
}

/// Removes job folders that no running job holds (left by a crash or power
/// loss). A folder is in use while its owner holds its `flock`.
pub fn clean_stale_jobs() {
    if let Some(root) = jobs_root() {
        clean_stale_jobs_in(&root);
    }
}

/// [`clean_stale_jobs`] for a given root.
pub fn clean_stale_jobs_in(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for e in entries.flatten() {
        let is_job = e.file_name().to_string_lossy().starts_with("job-")
            && e.file_type().is_ok_and(|t| t.is_dir());
        if !is_job {
            continue;
        }
        let path = e.path();
        let Ok(dir) = File::open(&path) else { continue };
        if rustix::fs::flock(&dir, FlockOperation::NonBlockingLockExclusive).is_ok() {
            // std's remove_dir_all never follows symlinks inside the folder.
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_folders_are_private_and_cleaned() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let job = JobDir::create_in(root.path()).unwrap();
        let mode = std::fs::metadata(job.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        for d in [job.input_dir(), job.out(), job.tmp()] {
            assert!(d.is_dir());
        }
        let path = job.path().to_owned();
        // A running job is never touched.
        clean_stale_jobs_in(root.path());
        assert!(path.exists());
        // An abandoned one (no lock) is removed, and other files are kept.
        let stale = root.path().join("job-stale");
        std::fs::create_dir_all(stale.join("out")).unwrap();
        std::os::unix::fs::symlink("/etc", stale.join("out/link")).unwrap();
        std::fs::write(root.path().join("keep"), b"x").unwrap();
        clean_stale_jobs_in(root.path());
        assert!(!stale.exists());
        assert!(root.path().join("keep").exists());
        drop(job);
        assert!(!path.exists(), "removed when the job ends");
    }

    #[test]
    fn root_follows_xdg() {
        // Only checks the shape; the environment is shared between tests.
        if let Some(r) = jobs_root() {
            assert!(r.ends_with("convertino/jobs"));
        }
    }
}
