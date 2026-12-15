//! The worker's command line:
//!
//! ```text
//! convertino-worker [options] convert <from> <to> <input> <out-dir> <title>
//! convertino-worker [options] thumbnail <from> <input>
//! convertino-worker [options] probe <capability>
//! convertino-worker [options] selftest <action> [args…]
//!
//! options:
//!   --fsize=<bytes>       largest file it may write
//!   --mem=<bytes>         most resident memory for the whole job
//!   --time=<seconds>      wall-clock limit
//!   --landlock=<job dir>  confine itself with Landlock to this folder
//!   --allow-read=<path>   with --landlock, a file it may also read
//!   --quality=<preset>    smaller, balanced (default) or best
//!   --keep-location       keep GPS location data where the target can hold it
//! ```

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::Duration;

use super::Job;
use crate::capability::Capability;
use crate::format::Format;
use crate::options::{KEEP_LOCATION_FLAG, Options, QUALITY_FLAG, Quality};
use crate::sandbox::confine::Confinement;

/// What the worker was asked to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    /// Convert a file.
    Convert(Job),
    /// Write a small RGBA preview of a file to standard output.
    Thumbnail {
        /// Detected format.
        from: Format,
        /// The input.
        input: PathBuf,
    },
    /// Check one capability with an embedded sample.
    Probe(Capability),
    /// Check every capability in turn, one line each on standard error
    /// (used by the Flatpak build's smoke test).
    ProbeAll,
    /// A confinement check for the test suite (see `selftest`).
    SelfTest(Vec<OsString>),
}

/// A parsed command line.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    /// How to confine the process.
    pub confine: Confinement,
    /// Memory limit for the whole job.
    pub memory: Option<u64>,
    /// Wall-clock limit.
    pub time: Option<Duration>,
    /// The work.
    pub mode: Mode,
}

/// The value of `--name=value`, as raw bytes (paths need not be UTF-8).
fn value<'a>(arg: &'a OsStr, name: &str) -> Option<&'a OsStr> {
    use std::os::unix::ffi::OsStrExt;
    let rest = arg
        .as_bytes()
        .strip_prefix(name.as_bytes())?
        .strip_prefix(b"=")?;
    Some(OsStr::from_bytes(rest))
}

fn number(arg: &OsStr, name: &str) -> Option<Option<u64>> {
    let v = value(arg, name)?;
    Some(v.to_str().and_then(|s| s.parse().ok()))
}

fn text(a: &OsStr) -> Option<&str> {
    a.to_str()
}

/// Parses the arguments after the program name.
pub fn parse(args: &[OsString]) -> Option<Invocation> {
    let mut confine = Confinement::default();
    let mut memory = None;
    let mut time = None;
    let mut options = Options::default();
    let mut rest = args;
    while let Some((first, tail)) = rest.split_first() {
        if !first.to_string_lossy().starts_with("--") {
            break;
        }
        if let Some(n) = number(first, "--fsize") {
            confine.file_size = Some(n?);
        } else if let Some(n) = number(first, "--mem") {
            memory = Some(n?);
        } else if let Some(n) = number(first, "--time") {
            time = Some(Duration::from_secs(n?));
        } else if let Some(q) = value(first, QUALITY_FLAG) {
            options.quality = Quality::from_id(q.to_str()?)?;
        } else if first.to_str() == Some(KEEP_LOCATION_FLAG) {
            options.keep_location = true;
        } else if let Some(p) = value(first, "--landlock") {
            confine.landlock_job = Some(PathBuf::from(p));
        } else {
            let p = value(first, "--allow-read")?;
            confine.landlock_read.push(PathBuf::from(p));
        }
        rest = tail;
    }
    if !confine.landlock_read.is_empty() && confine.landlock_job.is_none() {
        return None;
    }
    let (mode, args) = rest.split_first()?;
    let mode = match (text(mode)?, args) {
        ("convert", [from, to, input, out, title]) => Mode::Convert(Job {
            from: Format::from_id(text(from)?)?,
            to: Format::from_id(text(to)?)?,
            input: input.into(),
            out_dir: out.into(),
            title: title.to_string_lossy().into_owned(),
            options,
        }),
        ("thumbnail", [from, input]) => Mode::Thumbnail {
            from: Format::from_id(text(from)?)?,
            input: input.into(),
        },
        ("probe", [cap]) if text(cap)? == "all" => Mode::ProbeAll,
        ("probe", [cap]) => Mode::Probe(Capability::from_id(text(cap)?)?),
        ("selftest", rest) if !rest.is_empty() => Mode::SelfTest(rest.to_vec()),
        _ => return None,
    };
    Some(Invocation {
        confine,
        memory,
        time,
        mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_convert_with_options() {
        let inv = parse(&os(&[
            "--fsize=10",
            "--mem=20",
            "--time=30",
            "--landlock=/job",
            "--allow-read=/home/u/a=b.png",
            "convert",
            "png",
            "jpeg",
            "/job/in/input.png",
            "/job/out",
            "Holiday",
        ]))
        .unwrap();
        assert_eq!(inv.confine.file_size, Some(10));
        assert_eq!(inv.memory, Some(20));
        assert_eq!(inv.time, Some(Duration::from_secs(30)));
        assert_eq!(inv.confine.landlock_job, Some(PathBuf::from("/job")));
        assert_eq!(
            inv.confine.landlock_read,
            vec![PathBuf::from("/home/u/a=b.png")]
        );
        let Mode::Convert(job) = inv.mode else {
            panic!("not convert")
        };
        assert_eq!((job.from, job.to), (Format::Png, Format::Jpeg));
        assert_eq!(job.title, "Holiday");
        assert_eq!(job.options, Options::default(), "no flags: defaults");
    }

    #[test]
    fn parses_quality_and_location() {
        let inv = parse(&os(&[
            "--fsize=10",
            "--quality=best",
            "--keep-location",
            "convert",
            "jpeg",
            "png",
            "/in",
            "/out",
            "t",
        ]))
        .unwrap();
        let Mode::Convert(job) = inv.mode else {
            panic!("not convert")
        };
        assert_eq!(
            job.options,
            Options {
                quality: Quality::Best,
                keep_location: true
            }
        );
        // The app's own flags round-trip.
        let mut args = Options {
            quality: Quality::Smaller,
            keep_location: false,
        }
        .worker_args();
        args.extend(os(&["convert", "png", "jpeg", "/in", "/out", "t"]));
        let Mode::Convert(job) = parse(&args).unwrap().mode else {
            panic!("not convert")
        };
        assert_eq!(job.options.quality, Quality::Smaller);
        assert!(!job.options.keep_location);
        // Unknown presets and flags are refused, not ignored.
        assert!(parse(&os(&["--quality=ultra", "probe", "heic-decode"])).is_none());
        assert!(parse(&os(&["--keep-location=yes", "probe", "heic-decode"])).is_none());
    }

    #[test]
    fn parses_other_modes() {
        assert!(matches!(
            parse(&os(&["thumbnail", "pdf", "/in/x.pdf"])).unwrap().mode,
            Mode::Thumbnail {
                from: Format::Pdf,
                ..
            }
        ));
        assert_eq!(
            parse(&os(&["probe", "heic-decode"])).unwrap().mode,
            Mode::Probe(Capability::HeicDecode)
        );
        assert_eq!(parse(&os(&["probe", "all"])).unwrap().mode, Mode::ProbeAll);
        assert_eq!(
            parse(&os(&["selftest", "read", "/x"])).unwrap().mode,
            Mode::SelfTest(os(&["read", "/x"]))
        );
    }

    #[test]
    fn non_utf8_paths_survive() {
        use std::os::unix::ffi::OsStringExt;
        let mut arg = b"--allow-read=/home/u/".to_vec();
        arg.push(0xFF);
        let inv = parse(&[
            OsString::from("--landlock=/j"),
            OsString::from_vec(arg),
            OsString::from("selftest"),
            OsString::from("confined"),
        ])
        .unwrap();
        assert_eq!(inv.confine.landlock_read[0].as_os_str().len(), 9);
    }

    #[test]
    fn rejects_garbage() {
        for bad in [
            &[][..],
            &["convert"][..],
            &["--fsize=x", "probe", "document"][..],
            &["--bogus", "probe", "document"][..],
            &["--allow-read=/x", "probe", "document"][..],
            &["probe", "nope"][..],
            &["thumbnail", "png"][..],
            &["selftest"][..],
            &["convert", "png", "nope", "a", "b", "c"][..],
        ] {
            assert_eq!(parse(&os(bad)), None, "{bad:?}");
        }
    }
}
