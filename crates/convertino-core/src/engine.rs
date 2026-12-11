//! Running a conversion: checks, the sandboxed worker, progress, cancel, and
//! publishing the result without overwriting anything.

use std::ffi::OsString;
use std::io;
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crate::capability::{Capabilities, Capability};
use crate::detect::detect;
use crate::error::ConvertError;
use crate::format::{Family, Format};
use crate::job::{JobDir, clean_stale_jobs};
use crate::naming::{candidate, clean_stem};
use crate::plan::{Target, recipe, targets, tools_needed};
use crate::preview::{MAX_WIRE_BYTES, Preview, previewable};
use crate::publish::{Copier, Found, OutputDir, Strategy, find_result, open_dir_at};
use crate::run::{Output, RunError, run};
use crate::sandbox::{Launch, Sandbox, SandboxKind, View, WorkerLimits};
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
    /// Replace a file that already has the result's name, after the user
    /// said so ("Replace holiday.jpg?", spec 7.2). Otherwise the result gets
    /// the next free name. Folders are never replaced.
    pub replace: bool,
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
    sandbox: Option<Sandbox>,
    tools: ToolSet,
    caps: Arc<RwLock<Option<Capabilities>>>,
    extra_env: Vec<(OsString, OsString)>,
}

/// Safety limits for one conversion (design spec section 11).
#[derive(Debug, Clone, Copy)]
struct JobLimits {
    max_input: u64,
    worker: WorkerLimits,
}

/// Media files are often huge and are streamed, so their size and time
/// limits are generous; everything else gets 2 GB in and 10 minutes.
fn limits_for(from: Format) -> JobLimits {
    match from.family() {
        Family::Audio | Family::Video => JobLimits {
            max_input: 64 << 30,
            worker: WorkerLimits {
                file_size: 64 << 30,
                memory: 2 << 30,
                time: Duration::from_secs(6 * 3600),
            },
        },
        _ => JobLimits {
            max_input: 2 << 30,
            worker: WorkerLimits {
                file_size: 8 << 30,
                memory: 2 << 30,
                time: Duration::from_secs(600),
            },
        },
    }
}

/// Previews get far less (design spec 5.6).
const PREVIEW_LIMITS: WorkerLimits = WorkerLimits {
    file_size: 256 << 20,
    memory: 512 << 20,
    time: Duration::from_secs(10),
};

/// Capability checks: generous, since LibreOffice may start cold.
const PROBE_LIMITS: WorkerLimits = WorkerLimits {
    file_size: 1 << 30,
    memory: 2 << 30,
    time: Duration::from_secs(120),
};

/// Name added to a result folder: "Report pages", "Budget sheets".
fn folder_suffix(from: Format, to: Format) -> &'static str {
    match (from, to.family()) {
        (Format::Pdf, Family::Image) => " pages",
        (_, Family::Table) => " sheets",
        _ => "",
    }
}

/// Maps a publishing failure to the error people see.
fn publish_error(e: &io::Error) -> ConvertError {
    match e.kind() {
        io::ErrorKind::Interrupted => ConvertError::Cancelled,
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            ConvertError::FolderNotWritable
        }
        io::ErrorKind::InvalidData => ConvertError::Failed,
        k => ConvertError::Io(k),
    }
}

impl Engine {
    /// An engine using the worker at `worker`, the tools installed now and
    /// the first sandbox backend that works here.
    pub fn new(worker: PathBuf) -> Self {
        let sandbox = Sandbox::choose(&worker);
        Self::with(worker, sandbox)
    }

    /// An engine using exactly backend `kind`, or no sandbox at all if it
    /// doesn't work here. For tests and diagnostics; [`Engine::new`] picks
    /// the best backend by itself.
    pub fn with_backend(worker: PathBuf, kind: SandboxKind) -> Self {
        let sandbox = Sandbox::probe(kind, &worker);
        Self::with(worker, sandbox)
    }

    fn with(worker: PathBuf, sandbox: Option<Sandbox>) -> Self {
        Engine {
            worker,
            sandbox,
            tools: ToolSet::detect(),
            caps: Arc::new(RwLock::new(None)),
            extra_env: Vec::new(),
        }
    }

    /// Adds an environment variable for the sandboxed worker. Only meant
    /// for tests (such as hiding a decoder plugin); nothing else from the
    /// app's environment reaches the worker.
    #[doc(hidden)]
    pub fn with_worker_env(mut self, key: &str, value: &str) -> Self {
        self.extra_env.push((key.into(), value.into()));
        self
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

    /// Whether conversions can run at all (a sandbox works and the worker
    /// exists).
    pub fn sandbox_ready(&self) -> bool {
        self.sandbox.is_some() && self.worker.is_file()
    }

    /// The sandbox backend conversions run in, or `None` if none works
    /// here (then every conversion fails with
    /// [`ConvertError::SandboxUnavailable`]).
    pub fn sandbox_kind(&self) -> Option<SandboxKind> {
        self.sandbox.as_ref().map(Sandbox::kind)
    }

    /// The conversions offered for `from`. Once
    /// [`Engine::probe_capabilities`] has run, pairs whose converter failed
    /// its check are left out.
    pub fn targets(&self, from: Format) -> Vec<Target> {
        let all = targets(from, &self.tools);
        match self.capabilities() {
            Some(c) => all
                .into_iter()
                .filter(|t| c.allows(from, t.format))
                .collect(),
            None => all,
        }
    }

    /// The cached results of [`Engine::probe_capabilities`], if it ran.
    pub fn capabilities(&self) -> Option<Capabilities> {
        self.caps.read().ok().and_then(|c| c.clone())
    }

    /// Checks, inside the sandbox, what each installed converter can really
    /// do, by converting tiny embedded samples. Blocks for a few seconds
    /// (LibreOffice is the slowest), so call it on a background thread at
    /// start-up. The result is cached and shared by clones of this engine.
    pub fn probe_capabilities(&self) -> Capabilities {
        let mut report = Capabilities::default();
        let mut queue = Vec::new();
        for c in Capability::all() {
            if self.sandbox.is_none() || self.tools.first_missing(c.tools()).is_some() {
                report.skipped.push(c);
            } else {
                queue.push(c);
            }
        }
        let queue = std::sync::Mutex::new(queue);
        let results = std::sync::Mutex::new(Vec::new());
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 6));
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    loop {
                        let next = queue.lock().ok().and_then(|mut q| q.pop());
                        let Some(c) = next else { break };
                        let ok = self.probe_one(c);
                        if let Ok(mut r) = results.lock() {
                            r.push((c, ok));
                        }
                    }
                });
            }
        });
        for (c, ok) in results.into_inner().unwrap_or_default() {
            if ok {
                report.passed.push(c);
            } else {
                report.failed.push(c);
            }
        }
        if let Ok(mut cache) = self.caps.write() {
            *cache = Some(report.clone());
        }
        report
    }

    fn probe_one(&self, c: Capability) -> bool {
        let args = |_: &View| vec!["probe".into(), c.id().into()];
        self.run_job(
            None,
            PROBE_LIMITS,
            &args,
            Output::Lines,
            &mut |_| {},
            &CancelToken::new(),
        )
        .is_ok()
    }

    /// Starts the worker in a fresh job folder and waits for it. Returns the
    /// job folder (still holding the result) and the worker's raw output.
    fn run_job(
        &self,
        input: Option<(&Path, Format)>,
        limits: WorkerLimits,
        args: &dyn Fn(&View) -> Vec<OsString>,
        output: Output,
        on_progress: &mut dyn FnMut(f32),
        cancel: &CancelToken,
    ) -> Result<(JobDir, Vec<u8>), RunError> {
        let sandbox = self.sandbox.as_ref().ok_or(RunError::Sandbox)?;
        if !self.worker.is_file() {
            return Err(RunError::Sandbox);
        }
        let job = JobDir::create().map_err(|_| RunError::Sandbox)?;
        let name = input.map(|(_, f)| format!("input.{}", f.extension()));
        let mut staging = crate::sandbox::Staging::Bind;
        if let (Some((path, _)), Some(name)) = (input, &name) {
            staging = sandbox.staging_for(path);
            sandbox
                .stage(staging, &job, path, name)
                .map_err(|_| RunError::Crashed)?;
        }
        let view = sandbox.view(job.path(), name.as_deref().unwrap_or("none"));
        let launch = Launch {
            worker: &self.worker,
            job: job.path(),
            input: input.zip(name.as_deref()).map(|((p, _), n)| (p, n)),
            staging,
            limits,
            env: &self.extra_env,
            args: args(&view),
        };
        let bytes = run(
            sandbox.command(&launch),
            output,
            limits,
            on_progress,
            cancel,
        )?;
        Ok((job, bytes))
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
        let unsupported = ConvertError::Unsupported { from, to };
        if recipe(from, to).is_none() {
            return Err(unsupported);
        }
        if let Some(t) = self.tools.first_missing(&tools_needed(from, to)) {
            return Err(ConvertError::MissingTool(t));
        }
        if self.capabilities().is_some_and(|c| !c.allows(from, to)) {
            return Err(unsupported);
        }
        if !self.sandbox_ready() {
            return Err(ConvertError::SandboxUnavailable);
        }
        let lim = limits_for(from);
        if std::fs::metadata(&input)?.len() > lim.max_input {
            return Err(ConvertError::TooLarge);
        }
        let folder = match &req.folder {
            Some(f) => f.clone(),
            None => input
                .parent()
                .map(Path::to_path_buf)
                .ok_or(ConvertError::NotAFile)?,
        };
        let out = OutputDir::open(&folder).map_err(|e| publish_error(&e))?;
        if !out.writable() {
            return Err(ConvertError::FolderNotWritable);
        }
        let stem = clean_stem(&req.input);
        let args = |v: &View| -> Vec<OsString> {
            vec![
                "convert".into(),
                from.id().into(),
                to.id().into(),
                v.input.clone().into_os_string(),
                v.out.clone().into_os_string(),
                stem.clone().into(),
            ]
        };
        // The conversion is 95% of the bar; copying the result the rest.
        let (job, _) = self
            .run_job(
                Some((&input, from)),
                lim.worker,
                &args,
                Output::Lines,
                &mut |p| on_progress(p * 0.95),
                cancel,
            )
            .map_err(|e| e.into_error(from, to))?;
        let (name, is_folder) = Self::publish(
            &job,
            &out,
            &stem,
            (from, to),
            req.replace,
            on_progress,
            cancel,
        )?;
        on_progress(1.0);
        Ok(Outcome {
            output: folder.join(name),
            is_folder,
            from,
        })
    }

    /// Copies the result out of `job` into `out` (design spec 11.1).
    fn publish(
        job: &JobDir,
        out: &OutputDir,
        stem: &str,
        (from, to): (Format, Format),
        replace: bool,
        on_progress: &mut dyn FnMut(f32),
        cancel: &CancelToken,
    ) -> Result<(String, bool), ConvertError> {
        let failed = |_| ConvertError::Failed;
        let job_fd =
            open_dir_at(rustix::fs::CWD.as_fd(), job.path().as_os_str()).map_err(failed)?;
        let out_fd = open_dir_at(job_fd.as_fd(), "out".as_ref()).map_err(failed)?;
        let found = find_result(out_fd.as_fd(), to.extension()).map_err(failed)?;
        let mut report = |done: u64, total: u64| {
            on_progress(0.95 + 0.05 * (done as f32 / total.max(1) as f32));
            !cancel.is_cancelled()
        };
        let result = match found {
            Found::File(mut f) => {
                let total = f.metadata().map_or(0, |m| m.len());
                let names = |n| candidate(stem, to.extension(), n);
                out.publish_file(
                    &mut f,
                    &names,
                    &mut Copier::new(total, &mut report),
                    if replace {
                        Strategy::Replace
                    } else {
                        Strategy::Rename
                    },
                )
                .map(|n| (n, false))
            }
            Found::Folder(dir) => {
                let (total, _) =
                    crate::publish::plain_folder_size(dir.as_fd(), 0).map_err(failed)?;
                let base = format!("{stem}{}", folder_suffix(from, to));
                let names = |n| candidate(&base, "", n);
                out.publish_folder(dir.as_fd(), &names, &mut Copier::new(total, &mut report))
                    .map(|n| (n, true))
            }
        };
        result.map_err(|e| publish_error(&e))
    }

    /// Makes a small preview of `input` in the sandbox (design spec 5.6):
    /// pictures, a video frame at 10% of its length, a PDF's first page, or
    /// an audio file's cover art. `None` for other files, or if the job
    /// fails, runs out of its 10 seconds or 512 MB, or is cancelled; a
    /// preview is optional. Blocks; call it off the UI thread.
    pub fn preview(&self, input: &Path, cancel: &CancelToken) -> Option<Preview> {
        let input = std::fs::canonicalize(input).ok()?;
        let from = detect(&input).ok()?;
        if !previewable(from) {
            return None;
        }
        let decoder = match from {
            Format::Heic => Some(Capability::HeicDecode),
            Format::Avif => Some(Capability::AvifDecode),
            _ => None,
        };
        if let (Some(d), Some(c)) = (decoder, self.capabilities())
            && c.failed.contains(&d)
        {
            return None;
        }
        let args = |v: &View| -> Vec<OsString> {
            vec![
                "thumbnail".into(),
                from.id().into(),
                v.input.clone().into_os_string(),
            ]
        };
        let (_job, bytes) = self
            .run_job(
                Some((&input, from)),
                PREVIEW_LIMITS,
                &args,
                Output::Binary(MAX_WIRE_BYTES),
                &mut |_| {},
                cancel,
            )
            .ok()?;
        Preview::from_wire(&bytes)
    }

    /// Runs a confinement self-test in the sandbox (see
    /// `worker::selftest`), with the usual job limits. `Ok(true)` means the
    /// action worked, `Ok(false)` that it was refused, and an error that
    /// the job itself failed (such as being stopped for memory). For the
    /// test suite.
    #[doc(hidden)]
    pub fn selftest(&self, args: &[OsString]) -> Result<bool, ConvertError> {
        let mut all: Vec<OsString> = vec!["selftest".into()];
        all.extend_from_slice(args);
        let build = |_: &View| all.clone();
        match self.run_job(
            None,
            limits_for(Format::Png).worker,
            &build,
            Output::Lines,
            &mut |_| {},
            &CancelToken::new(),
        ) {
            Ok(_) => Ok(true),
            Err(RunError::Worker(crate::protocol::WorkerError::Failed)) => Ok(false),
            Err(e) => Err(e.into_error(Format::Png, Format::Png)),
        }
    }

    /// Removes what conversions that were cut short (crash, power loss)
    /// left behind: partial files in `folder`, and job folders in the cache
    /// that no running job holds.
    pub fn clean_stale(folder: &Path) {
        if let Ok(dir) = OutputDir::open(folder) {
            dir.clean_partials();
        }
        clean_stale_jobs();
    }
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
    fn engine_without_worker_is_not_ready() {
        let e = Engine::new(PathBuf::from("/nonexistent/worker"));
        assert!(!e.sandbox_ready());
        assert_eq!(
            e.preview(Path::new("/nonexistent"), &CancelToken::new()),
            None
        );
        assert_eq!(
            e.selftest(&["confined".into()]),
            Err(ConvertError::SandboxUnavailable)
        );
    }

    #[test]
    fn stale_partials_are_removed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".a.png.convertino-partial-xyz"), b"x").unwrap();
        std::fs::write(d.path().join("keep.txt"), b"x").unwrap();
        Engine::clean_stale(d.path());
        assert!(!d.path().join(".a.png.convertino-partial-xyz").exists());
        assert!(d.path().join("keep.txt").exists());
    }

    #[test]
    fn publishing_errors_are_plain() {
        let e = |k| publish_error(&io::Error::from(k));
        assert_eq!(e(io::ErrorKind::Interrupted), ConvertError::Cancelled);
        assert_eq!(
            e(io::ErrorKind::PermissionDenied),
            ConvertError::FolderNotWritable
        );
        assert_eq!(
            e(io::ErrorKind::ReadOnlyFilesystem),
            ConvertError::FolderNotWritable
        );
        assert_eq!(e(io::ErrorKind::InvalidData), ConvertError::Failed);
        assert_eq!(
            e(io::ErrorKind::StorageFull),
            ConvertError::Io(io::ErrorKind::StorageFull)
        );
        assert_eq!(folder_suffix(Format::Pdf, Format::Png), " pages");
        assert_eq!(folder_suffix(Format::Xlsx, Format::Csv), " sheets");
        assert_eq!(folder_suffix(Format::Docx, Format::Markdown), "");
        assert!(limits_for(Format::Mp4).max_input > limits_for(Format::Png).max_input);
    }
}
