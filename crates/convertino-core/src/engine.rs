//! Running a conversion: checks, the sandboxed worker, progress, cancel, and
//! moving the result into place without overwriting anything.

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::detect::detect;
use crate::error::ConvertError;
use crate::format::{Family, Format};
use crate::naming::{clean_stem, move_into_place};
use crate::plan::{Target, recipe, targets, tools_needed};
use crate::protocol::{Message, RESULT_NAME, WorkerError};
use crate::sandbox::{Limits, SandboxSpec};
use crate::tools::ToolSet;

/// A shared flag that asks a running conversion to stop.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that has not been cancelled.
    pub fn new() -> Self {
        Self::default()
    }
    /// Asks the conversion to stop as soon as possible.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    /// Whether [`CancelToken::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// What to convert, and where to put the result.
#[derive(Debug, Clone)]
pub struct Request {
    /// The file to convert.
    pub input: PathBuf,
    /// The format to produce.
    pub to: Format,
    /// Folder for the result. `None` means next to the input.
    pub folder: Option<PathBuf>,
}

/// A finished conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The new file, or folder for multi-file results such as PDF pages.
    pub output: PathBuf,
    /// Whether `output` is a folder.
    pub is_folder: bool,
    /// The detected source format.
    pub from: Format,
}

/// Runs conversions in a sandbox.
#[derive(Debug, Clone)]
pub struct Engine {
    worker: PathBuf,
    bwrap: Option<PathBuf>,
    prlimit: Option<PathBuf>,
    tools: ToolSet,
}

const SYSTEM_DIRS: &[&str] = &["/usr/bin", "/bin", "/usr/local/bin"];

fn find_system(name: &str) -> Option<PathBuf> {
    SYSTEM_DIRS
        .iter()
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

impl Engine {
    /// An engine using the worker at `worker` and the tools installed now.
    pub fn new(worker: PathBuf) -> Self {
        Engine {
            worker,
            bwrap: find_system("bwrap"),
            prlimit: find_system("prlimit"),
            tools: ToolSet::detect(),
        }
    }

    /// Finds the worker: next to the running program, then in libexec.
    pub fn locate_worker() -> Option<PathBuf> {
        let dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        // Beside the app (cargo builds), then PREFIX/libexec (make install).
        let local = dir.iter().flat_map(|d| {
            [
                d.join("convertino-worker"),
                d.join("../libexec/convertino-worker"),
            ]
        });
        local
            .collect::<Vec<_>>()
            .into_iter()
            .chain(
                [
                    "/app/libexec/convertino-worker",
                    "/usr/libexec/convertino-worker",
                ]
                .map(PathBuf::from),
            )
            .find(|p| p.is_file())
    }

    /// The installed tools this engine knows about.
    pub fn tools(&self) -> &ToolSet {
        &self.tools
    }

    /// Whether conversions can run at all (Bubblewrap and the worker exist).
    pub fn sandbox_ready(&self) -> bool {
        self.bwrap.is_some() && self.worker.is_file()
    }

    /// The conversions offered for `from`.
    pub fn targets(&self, from: Format) -> Vec<Target> {
        targets(from, &self.tools)
    }

    /// Converts `req.input` to `req.to`. Blocks until done; call it off the UI
    /// thread. `on_progress` receives fractions from 0.0 to 1.0.
    pub fn convert(
        &self,
        req: &Request,
        on_progress: &mut dyn FnMut(f32),
        cancel: &CancelToken,
    ) -> Result<Outcome, ConvertError> {
        let input = std::fs::canonicalize(&req.input)?;
        let from = detect(&input)?;
        let to = req.to;
        let recipe = recipe(from, to).ok_or(ConvertError::Unsupported { from, to })?;
        if let Some(t) = self.tools.first_missing(&tools_needed(from, to)) {
            return Err(ConvertError::MissingTool(t));
        }
        let bwrap = self
            .bwrap
            .as_deref()
            .ok_or(ConvertError::SandboxUnavailable)?;
        if !self.worker.is_file() {
            return Err(ConvertError::SandboxUnavailable);
        }
        let size = std::fs::metadata(&input)?.len();
        if size > limits_for(from).max_input {
            return Err(ConvertError::TooLarge);
        }
        let folder = match &req.folder {
            Some(f) => f.clone(),
            None => input
                .parent()
                .map(Path::to_path_buf)
                .ok_or(ConvertError::NotAFile)?,
        };
        let work = tempfile::Builder::new()
            .prefix(".convertino-")
            .tempdir_in(&folder)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => {
                    ConvertError::FolderNotWritable
                }
                k => ConvertError::Io(k),
            })?;
        let stem = clean_stem(&req.input);
        let input_name = format!("input.{}", from.extension());
        let worker_args: Vec<OsString> = vec![
            from.id().into(),
            to.id().into(),
            crate::sandbox::in_path(&input_name).into_os_string(),
            crate::sandbox::OUT_DIR.into(),
            stem.clone().into(),
        ];
        let spec = SandboxSpec {
            bwrap,
            prlimit: self.prlimit.as_deref(),
            worker: &self.worker,
            input: &input,
            input_name: &input_name,
            out_dir: work.path(),
            worker_args,
            limits: Limits {
                file_size: limits_for(from).max_output,
            },
        };
        let _ = recipe;
        let lim = limits_for(from);
        run_worker(bwrap, &spec.args(), lim, on_progress, cancel)
            .map_err(|e| e.into_error(from, to))?;

        let (produced, is_folder) = find_result(work.path(), to)?;
        sync_tree(&produced)?;
        let (name, ext) = if is_folder {
            (format!("{stem}{}", folder_suffix(from, to)), "")
        } else {
            (stem.clone(), to.extension())
        };
        let output = move_into_place(&produced, &folder, &name, ext).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                ConvertError::FolderNotWritable
            } else {
                ConvertError::from(e)
            }
        })?;
        if let Ok(dir) = std::fs::File::open(&folder) {
            let _ = dir.sync_all();
        }
        on_progress(1.0);
        Ok(Outcome {
            output,
            is_folder,
            from,
        })
    }

    /// Removes work folders left in `folder` by conversions that were cut
    /// short (power loss, crash). Only `.convertino-*` folders older than an
    /// hour are touched, so a running conversion is never disturbed.
    pub fn clean_stale(folder: &Path) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for e in entries.flatten() {
            let stale = e.file_name().to_string_lossy().starts_with(".convertino-")
                && e.file_type().is_ok_and(|t| t.is_dir())
                && e.metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(3600));
            if stale {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Name added to a result folder: "Report pages", "Budget sheets".
fn folder_suffix(from: Format, to: Format) -> &'static str {
    match (from, to.family()) {
        (Format::Pdf, Family::Image) => " pages",
        (_, Family::Table) => " sheets",
        _ => "",
    }
}

/// Flushes a result file, or every file in a result folder, to disk.
fn sync_tree(path: &Path) -> Result<(), ConvertError> {
    if path.is_dir() {
        for e in std::fs::read_dir(path)? {
            sync_tree(&e?.path())?;
        }
        Ok(())
    } else {
        std::fs::File::open(path)?
            .sync_all()
            .map_err(ConvertError::from)
    }
}

/// Safety limits for one conversion (design spec section 11).
#[derive(Debug, Clone, Copy)]
struct JobLimits {
    max_input: u64,
    max_output: u64,
    max_memory: u64,
    max_time: Duration,
}

/// Media files are often huge and are streamed, so their size and time
/// limits are generous; everything else gets 2 GB in and 10 minutes.
fn limits_for(from: Format) -> JobLimits {
    match from.family() {
        Family::Audio | Family::Video => JobLimits {
            max_input: 64 << 30,
            max_output: 64 << 30,
            max_memory: 2 << 30,
            max_time: Duration::from_secs(6 * 3600),
        },
        _ => JobLimits {
            max_input: 2 << 30,
            max_output: 8 << 30,
            max_memory: 2 << 30,
            max_time: Duration::from_secs(600),
        },
    }
}

enum RunError {
    Worker(WorkerError),
    Cancelled,
    TimedOut,
    OutOfMemory,
    Sandbox,
    Crashed,
}

impl RunError {
    fn into_error(self, from: Format, to: Format) -> ConvertError {
        match self {
            RunError::Worker(e) => e.into_convert_error(from, to),
            RunError::Cancelled => ConvertError::Cancelled,
            RunError::TimedOut => ConvertError::TimedOut,
            RunError::OutOfMemory => ConvertError::OutOfMemory,
            RunError::Sandbox => ConvertError::SandboxUnavailable,
            RunError::Crashed => ConvertError::Failed,
        }
    }
}

fn run_worker(
    bwrap: &Path,
    args: &[OsString],
    lim: JobLimits,
    on_progress: &mut dyn FnMut(f32),
    cancel: &CancelToken,
) -> Result<(), RunError> {
    let debug = std::env::var_os("CONVERTINO_DEBUG").is_some();
    let mut child = Command::new(bwrap)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if debug {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
        .spawn()
        .map_err(|_| RunError::Sandbox)?;
    let Some(stdout) = child.stdout.take() else {
        kill(&mut child);
        return Err(RunError::Sandbox);
    };
    let (tx, rx) = mpsc::channel::<Message>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(m) = Message::parse(&line)
                && tx.send(m).is_err()
            {
                break;
            }
        }
    });
    let started = Instant::now();
    let mut last_memory_check = started;
    let mut done = false;
    let mut failure: Option<WorkerError> = None;
    let result = loop {
        match rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Message::Progress(p)) => on_progress(p),
            Ok(Message::Done) => done = true,
            Ok(Message::Error(e)) => failure = Some(e),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // Output closed: the worker is exiting. Wait for its status.
                let status = child.wait();
                break match (status, failure, done) {
                    (_, Some(e), _) => Err(RunError::Worker(e)),
                    (Ok(s), None, true) if s.success() => Ok(()),
                    // bwrap itself reports setup failures with status 1 and no output.
                    (Ok(s), None, false)
                        if s.code() == Some(1) && started.elapsed() < Duration::from_secs(2) =>
                    {
                        Err(RunError::Sandbox)
                    }
                    _ => Err(RunError::Crashed),
                };
            }
        }
        if cancel.is_cancelled() {
            kill(&mut child);
            break Err(RunError::Cancelled);
        }
        if started.elapsed() > lim.max_time {
            kill(&mut child);
            break Err(RunError::TimedOut);
        }
        if last_memory_check.elapsed() >= Duration::from_millis(200) {
            last_memory_check = Instant::now();
            if tree_rss(child.id()) > lim.max_memory {
                kill(&mut child);
                break Err(RunError::OutOfMemory);
            }
        }
    };
    let _ = reader.join();
    result
}

/// Resident memory of a process and all its descendants, in bytes, read
/// from `/proc`. Address-space limits are not used because FFmpeg and
/// LibreOffice reserve far more virtual memory than they touch.
fn tree_rss(root: u32) -> u64 {
    let page = rustix::param::page_size() as u64;
    let mut total = 0;
    let mut stack = vec![root];
    let mut seen = std::collections::HashSet::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) || seen.len() > 4096 {
            continue;
        }
        if let Ok(statm) = std::fs::read_to_string(format!("/proc/{pid}/statm")) {
            let pages: u64 = statm
                .split_whitespace()
                .nth(1)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            total += pages * page;
        }
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            continue;
        };
        for t in tasks.flatten() {
            if let Ok(children) = std::fs::read_to_string(t.path().join("children")) {
                stack.extend(
                    children
                        .split_whitespace()
                        .filter_map(|c| c.parse::<u32>().ok()),
                );
            }
        }
    }
    total
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Finds and checks what the worker produced. Symlinks, special files and
/// empty results are rejected, so nothing odd lands in the person's folder.
fn find_result(work: &Path, to: Format) -> Result<(PathBuf, bool), ConvertError> {
    let file = work.join(format!("{RESULT_NAME}.{}", to.extension()));
    let dir = work.join(RESULT_NAME);
    if let Ok(meta) = std::fs::symlink_metadata(&file) {
        return if meta.is_file() && meta.len() > 0 {
            Ok((file, false))
        } else {
            Err(ConvertError::Failed)
        };
    }
    let meta = std::fs::symlink_metadata(&dir).map_err(|_| ConvertError::Failed)?;
    if meta.is_dir() && folder_is_plain(&dir, 0)? {
        Ok((dir, true))
    } else {
        Err(ConvertError::Failed)
    }
}

/// True when `dir` holds at least one file, and only regular
/// files and folders (two levels deep at most).
fn folder_is_plain(dir: &Path, depth: u32) -> Result<bool, ConvertError> {
    let mut any = false;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_file() {
            any = true;
        } else if ft.is_dir() && depth < 2 {
            if !folder_is_plain(&entry.path(), depth + 1)? {
                return Ok(false);
            }
        } else {
            return Ok(false);
        }
    }
    Ok(any)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_token_is_shared() {
        let a = CancelToken::new();
        let b = a.clone();
        assert!(!a.is_cancelled());
        b.cancel();
        assert!(a.is_cancelled());
    }

    #[test]
    fn result_checks_reject_symlinks_and_empties() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(
            find_result(d.path(), Format::Png),
            Err(ConvertError::Failed)
        );
        std::fs::write(d.path().join("result.png"), b"").unwrap();
        assert_eq!(
            find_result(d.path(), Format::Png),
            Err(ConvertError::Failed)
        );
        std::fs::write(d.path().join("result.png"), b"x").unwrap();
        assert!(!find_result(d.path(), Format::Png).unwrap().1);

        let d = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/passwd", d.path().join("result.png")).unwrap();
        assert_eq!(
            find_result(d.path(), Format::Png),
            Err(ConvertError::Failed)
        );

        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("result")).unwrap();
        assert_eq!(
            find_result(d.path(), Format::Png),
            Err(ConvertError::Failed)
        );
        std::fs::write(d.path().join("result/page-1.png"), b"x").unwrap();
        assert!(find_result(d.path(), Format::Png).unwrap().1);
        std::os::unix::fs::symlink("/etc", d.path().join("result/link")).unwrap();
        assert_eq!(
            find_result(d.path(), Format::Png),
            Err(ConvertError::Failed)
        );
    }

    #[test]
    fn measures_own_memory() {
        let rss = tree_rss(std::process::id());
        assert!(rss > 1 << 20 && rss < 4 << 30, "{rss}");
    }

    #[test]
    fn stale_work_folders_are_removed() {
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join(".convertino-old");
        let fresh = d.path().join(".convertino-fresh");
        std::fs::create_dir(&old).unwrap();
        std::fs::create_dir(&fresh).unwrap();
        let past = std::time::SystemTime::now() - Duration::from_secs(7200);
        std::fs::File::open(&old)
            .unwrap()
            .set_modified(past)
            .unwrap();
        std::fs::write(d.path().join("keep.txt"), b"x").unwrap();
        Engine::clean_stale(d.path());
        assert!(!old.exists());
        assert!(fresh.exists());
        assert!(d.path().join("keep.txt").exists());
    }

    #[test]
    fn engine_without_worker_is_not_ready() {
        let e = Engine::new(PathBuf::from("/nonexistent/worker"));
        assert!(!e.sandbox_ready());
    }
}
