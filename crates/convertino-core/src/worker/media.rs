//! Audio and video through FFmpeg.
//!
//! Streams are copied unchanged when the target container accepts their
//! codec (fast and lossless) and re-encoded otherwise.

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::process::Stdio;

use super::{Job, Reporter, WResult, command, ensure_output};
use crate::format::{Family, Format};
use crate::options::Options;
use crate::protocol::WorkerError;
use crate::tools::Tool;

/// One stream reported by ffprobe.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stream {
    pub index: u32,
    pub kind: String,
    pub codec: String,
    pub attached_pic: bool,
    pub sample_fmt: String,
}

/// What ffprobe says about the input.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Probe {
    pub duration: Option<f64>,
    pub streams: Vec<Stream>,
    /// Metadata keys, in the file or any stream, that hold a location
    /// (such as QuickTime's `com.apple.quicktime.location.ISO6709`).
    pub location_keys: Vec<String>,
}

/// Whether a metadata key holds a place on Earth.
fn is_location_key(key: &str) -> bool {
    let k = key.to_ascii_lowercase();
    k.contains("location") || k.contains("gps")
}

/// Keys of a `tags` object that hold a location.
fn location_keys_in(tags: Option<&serde_json::Value>) -> impl Iterator<Item = String> + '_ {
    tags.and_then(|t| t.as_object())
        .into_iter()
        .flat_map(|o| o.keys())
        .filter(|k| is_location_key(k))
        .cloned()
}

impl Probe {
    /// Whether there is a real video stream (not just cover art).
    pub(crate) fn has_video(&self) -> bool {
        self.video().next().is_some()
    }
    /// Stream index of the embedded cover art, if any.
    pub(crate) fn cover_index(&self) -> Option<u32> {
        self.covers().next().map(|s| s.index)
    }
    fn video(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|s| s.kind == "video" && !s.attached_pic)
    }
    fn audio(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.kind == "audio")
    }
    fn covers(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|s| s.kind == "video" && s.attached_pic)
    }
    fn subtitles(&self) -> impl Iterator<Item = &Stream> {
        self.streams
            .iter()
            .filter(|s| s.kind == "subtitle" && TEXT_SUBS.contains(&s.codec.as_str()))
    }
}

const TEXT_SUBS: &[&str] = &["subrip", "ass", "ssa", "mov_text", "webvtt", "text"];

/// Parses `ffprobe -print_format json -show_format -show_streams` output.
pub(crate) fn parse_probe(json: &str) -> Option<Probe> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let duration = v
        .pointer("/format/duration")
        .and_then(|d| d.as_str())
        .and_then(|d| d.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);
    let mut location_keys: Vec<String> = location_keys_in(v.pointer("/format/tags")).collect();
    for s in v.get("streams")?.as_array()? {
        location_keys.extend(location_keys_in(s.get("tags")));
    }
    location_keys.sort();
    location_keys.dedup();
    let streams = v
        .get("streams")?
        .as_array()?
        .iter()
        .filter_map(|s| {
            Some(Stream {
                index: u32::try_from(s.get("index")?.as_u64()?).ok()?,
                kind: s.get("codec_type")?.as_str()?.to_owned(),
                codec: s
                    .get("codec_name")
                    .and_then(|c| c.as_str())
                    .unwrap_or("")
                    .to_owned(),
                attached_pic: s
                    .pointer("/disposition/attached_pic")
                    .and_then(|a| a.as_u64())
                    == Some(1),
                sample_fmt: s
                    .get("sample_fmt")
                    .and_then(|c| c.as_str())
                    .unwrap_or("")
                    .to_owned(),
            })
        })
        .collect();
    Some(Probe {
        duration,
        streams,
        location_keys,
    })
}

/// Runs ffprobe on `input`.
pub(crate) fn probe_file(input: &std::path::Path) -> WResult<Probe> {
    let out = command(Tool::Ffprobe)?
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(input)
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| WorkerError::Missing(Tool::Ffprobe))?;
    if !out.status.success() {
        return Err(WorkerError::Damaged);
    }
    parse_probe(&String::from_utf8_lossy(&out.stdout)).ok_or(WorkerError::Damaged)
}

fn encoders() -> WResult<HashSet<String>> {
    let out = command(Tool::Ffmpeg)?
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .output()
        .map_err(|_| WorkerError::Missing(Tool::Ffmpeg))?;
    Ok(parse_encoders(&String::from_utf8_lossy(&out.stdout)))
}

/// Encoder names from `ffmpeg -encoders`.
pub(crate) fn parse_encoders(text: &str) -> HashSet<String> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            (flags.len() == 6 && flags.starts_with(['V', 'A', 'S']) && name != "=")
                .then(|| name.to_owned())
        })
        .collect()
}

/// Builds the FFmpeg arguments that come after the input.
pub(crate) fn plan_args(
    from: Format,
    to: Format,
    p: &Probe,
    enc: &HashSet<String>,
    options: Options,
) -> WResult<Vec<String>> {
    let q = options.quality;
    let has = |e: &str| enc.contains(e);
    let mut a: Vec<String> = Vec::new();
    let mut push = |items: &[&str]| a.extend(items.iter().map(|s| (*s).to_owned()));
    match to.family() {
        Family::Video => {
            let video: Vec<&Stream> = p.video().collect();
            if video.is_empty() {
                return Err(WorkerError::Damaged);
            }
            let (vok, aok): (&[&str], &[&str]) = match to {
                Format::Mp4 => (
                    &["h264", "hevc", "av1", "mpeg4"],
                    &["aac", "mp3", "ac3", "alac"],
                ),
                Format::Mov => (
                    &["h264", "hevc", "mpeg4", "prores", "mjpeg"],
                    &["aac", "mp3", "alac", "pcm_s16le"],
                ),
                Format::Webm => (&["vp8", "vp9", "av1"], &["opus", "vorbis"]),
                _ => (&[], &[]),
            };
            let copy_all = to == Format::Mkv && from != Format::Gif;
            push(&["-map", "0:V"]);
            if from != Format::Gif {
                push(&["-map", "0:a?"]);
            }
            if copy_all || video.iter().all(|s| vok.contains(&s.codec.as_str())) {
                push(&["-c:v", "copy"]);
            } else if matches!(to, Format::Webm) {
                if has("libvpx-vp9") {
                    push(&[
                        "-c:v",
                        "libvpx-vp9",
                        "-crf",
                        q.vp9_crf(),
                        "-b:v",
                        "0",
                        "-row-mt",
                        "1",
                        "-deadline",
                        "good",
                        "-cpu-used",
                        "4",
                    ]);
                } else if has("libvpx") {
                    let (crf, rate) = q.vp8();
                    push(&["-c:v", "libvpx", "-crf", crf, "-b:v", rate]);
                } else {
                    return Err(WorkerError::Missing(Tool::Ffmpeg));
                }
                push(&["-pix_fmt", "yuv420p"]);
            } else {
                if has("libx264") {
                    push(&["-c:v", "libx264", "-preset", "medium", "-crf", q.x264_crf()]);
                } else if has("libopenh264") {
                    push(&["-c:v", "libopenh264", "-b:v", q.openh264_rate()]);
                } else {
                    return Err(WorkerError::Missing(Tool::Ffmpeg));
                }
                // H.264 needs even sizes and 4:2:0 for players to accept it.
                push(&[
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                    "-pix_fmt",
                    "yuv420p",
                ]);
            }
            if from != Format::Gif && p.audio().next().is_some() {
                if copy_all || p.audio().all(|s| aok.contains(&s.codec.as_str())) {
                    push(&["-c:a", "copy"]);
                } else if to == Format::Webm {
                    if has("libopus") {
                        push(&["-c:a", "libopus", "-b:a", "160k"]);
                    } else if has("libvorbis") {
                        push(&["-c:a", "libvorbis", "-q:a", "6"]);
                    } else {
                        return Err(WorkerError::Missing(Tool::Ffmpeg));
                    }
                } else {
                    push(&["-c:a", "aac", "-b:a", "192k"]);
                }
            }
            match to {
                Format::Mkv => {
                    let subs: Vec<&Stream> = p.subtitles().collect();
                    if !subs.is_empty() {
                        push(&["-map", "0:s?"]);
                        let conv = subs.iter().any(|s| s.codec == "mov_text");
                        push(&["-c:s", if conv { "srt" } else { "copy" }]);
                    }
                }
                Format::Mp4 | Format::Mov => {
                    if p.subtitles().next().is_some() && from != Format::Gif {
                        push(&["-map", "0:s?", "-c:s", "mov_text"]);
                    }
                    push(&["-movflags", "+faststart"]);
                }
                _ => {}
            }
        }
        Family::Image if to == Format::Gif => {
            if p.video().next().is_none() {
                return Err(WorkerError::Damaged);
            }
            push(&[
                "-map",
                "0:V:0",
                "-an",
                "-vf",
                "fps=15,scale='min(640,iw)':-1:flags=lanczos,split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4",
                "-loop",
                "0",
                // GIFs are for short clips (design spec 9.3).
                "-t",
                "30",
            ]);
        }
        Family::Audio => {
            let first = p.audio().next().ok_or(WorkerError::NoAudio)?;
            push(&["-map", "0:a:0"]);
            let src = first.codec.as_str();
            let codec: Vec<&str> = match to {
                Format::Mp3 if src == "mp3" => vec!["copy"],
                Format::Mp3 if has("libmp3lame") => vec!["libmp3lame", "-q:a", "2"],
                Format::M4a if matches!(src, "aac" | "alac") => vec!["copy"],
                Format::M4a => vec!["aac", "-b:a", "256k"],
                Format::Ogg if src == "vorbis" => vec!["copy"],
                Format::Ogg if has("libvorbis") => vec!["libvorbis", "-q:a", "6"],
                Format::Opus if src == "opus" => vec!["copy"],
                Format::Opus if has("libopus") => vec!["libopus", "-b:a", "160k"],
                Format::Flac if src == "flac" => vec!["copy"],
                Format::Flac => vec!["flac"],
                Format::Wav if matches!(first.sample_fmt.as_str(), "s32" | "s32p") => {
                    vec!["pcm_s24le"]
                }
                Format::Wav => vec!["pcm_s16le"],
                _ => return Err(WorkerError::Missing(Tool::Ffmpeg)),
            };
            a.push("-c:a".into());
            a.extend(codec.iter().map(|s| (*s).to_owned()));
            // Keep album art where the format can hold it.
            if matches!(to, Format::Mp3 | Format::M4a | Format::Flac)
                && let Some(cover) = p.covers().next()
            {
                a.extend(["-map".into(), format!("0:{}", cover.index)]);
                a.extend(["-c:v", "copy", "-disposition:v:0", "attached_pic"].map(String::from));
            }
            if to == Format::Mp3 {
                a.extend(["-id3v2_version", "3"].map(String::from));
            }
        }
        _ => return Err(WorkerError::Unsupported),
    }
    a.extend(["-map_metadata", "0"].map(String::from));
    if !options.keep_location {
        // Titles, dates and the like are kept; places are not. An empty
        // value removes the key, in the file and in every stream.
        for key in &p.location_keys {
            a.extend(["-metadata".into(), format!("{key}=")]);
            a.extend(["-metadata:s".into(), format!("{key}=")]);
        }
    }
    Ok(a)
}

/// Reads `out_time_us=` lines from `-progress` output as seconds.
pub(crate) fn progress_seconds(line: &str) -> Option<f64> {
    let v = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))?;
    let us: f64 = v.trim().parse().ok()?;
    (us >= 0.0).then_some(us / 1_000_000.0)
}

/// Options that go before the input. MPEG program and transport streams
/// (DVD, camcorder and TV recordings) and old AVI, FLV and ASF files may
/// carry packets without timestamps, which Matroska and MP4 refuse when the
/// streams are copied; FFmpeg makes them up from the frame order.
pub(crate) fn input_args(from: Format) -> &'static [&'static str] {
    match from {
        Format::Mpeg | Format::Mts | Format::Avi | Format::Flv | Format::Wmv => {
            &["-fflags", "+genpts"]
        }
        _ => &[],
    }
}

/// Converts audio or video.
pub fn convert(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let p = probe_file(&job.input)?;
    let enc = encoders()?;
    let args = plan_args(job.from, job.to, &p, &enc, job.options)?;
    let out = job.result_file();
    let mut child = command(Tool::Ffmpeg)?
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-protocol_whitelist",
            "file",
        ])
        .args(input_args(job.from))
        .arg("-i")
        .arg(&job.input)
        .args(&args)
        .args(["-progress", "pipe:1", "-nostats", "-n"])
        .arg(&out)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| WorkerError::Missing(Tool::Ffmpeg))?;
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let (Some(t), Some(d)) = (progress_seconds(&line), p.duration) {
                rep.progress((t / d).clamp(0.0, 0.99) as f32);
            }
        }
    }
    let status = child.wait().map_err(|_| WorkerError::Failed)?;
    if !status.success() {
        return Err(WorkerError::Failed);
    }
    ensure_output(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(index: u32, kind: &str, codec: &str) -> Stream {
        Stream {
            index,
            kind: kind.into(),
            codec: codec.into(),
            attached_pic: false,
            sample_fmt: String::new(),
        }
    }

    fn all_encoders() -> HashSet<String> {
        [
            "libx264",
            "libvpx-vp9",
            "libopus",
            "libvorbis",
            "libmp3lame",
        ]
        .map(String::from)
        .into()
    }

    #[test]
    fn parses_probe_json() {
        let json = r#"{"streams":[{"index":0,"codec_type":"video","codec_name":"h264","disposition":{"attached_pic":0}},
            {"index":1,"codec_type":"audio","codec_name":"aac","sample_fmt":"fltp"},
            {"index":2,"codec_type":"video","codec_name":"mjpeg","disposition":{"attached_pic":1}}],
            "format":{"duration":"12.5"}}"#;
        let p = parse_probe(json).unwrap();
        assert_eq!(p.duration, Some(12.5));
        assert_eq!(p.video().count(), 1);
        assert_eq!(p.covers().count(), 1);
        assert_eq!(p.audio().next().unwrap().sample_fmt, "fltp");
        assert_eq!(parse_probe("nope"), None);
    }

    #[test]
    fn parses_encoder_list() {
        let text = "Encoders:\n V..... = Video\n ------\n V....D libx264              H.264\n A....D aac                  AAC\n";
        let e = parse_encoders(text);
        assert!(e.contains("libx264") && e.contains("aac"));
        assert!(!e.contains("="));
    }

    #[test]
    fn copies_compatible_streams() {
        let p = Probe {
            duration: None,
            location_keys: Vec::new(),
            streams: vec![s(0, "video", "h264"), s(1, "audio", "aac")],
        };
        let a = plan_args(
            Format::Mkv,
            Format::Mp4,
            &p,
            &all_encoders(),
            Options::default(),
        )
        .unwrap()
        .join(" ");
        assert!(a.contains("-c:v copy") && a.contains("-c:a copy"), "{a}");
    }

    #[test]
    fn re_encodes_for_webm() {
        let p = Probe {
            duration: None,
            location_keys: Vec::new(),
            streams: vec![s(0, "video", "h264"), s(1, "audio", "aac")],
        };
        let a = plan_args(
            Format::Mp4,
            Format::Webm,
            &p,
            &all_encoders(),
            Options::default(),
        )
        .unwrap()
        .join(" ");
        assert!(a.contains("libvpx-vp9") && a.contains("libopus"), "{a}");
    }

    #[test]
    fn missing_encoder_is_reported() {
        let p = Probe {
            duration: None,
            location_keys: Vec::new(),
            streams: vec![s(0, "video", "vp9")],
        };
        let none = HashSet::new();
        assert_eq!(
            plan_args(Format::Webm, Format::Mp4, &p, &none, Options::default()),
            Err(WorkerError::Missing(Tool::Ffmpeg))
        );
    }

    #[test]
    fn streams_without_timestamps_get_them() {
        assert_eq!(input_args(Format::Mpeg), ["-fflags", "+genpts"]);
        assert_eq!(input_args(Format::Mts), ["-fflags", "+genpts"]);
        assert!(input_args(Format::Mp4).is_empty());
    }

    #[test]
    fn audio_from_silent_video_is_refused() {
        let p = Probe {
            duration: None,
            location_keys: Vec::new(),
            streams: vec![s(0, "video", "h264")],
        };
        assert_eq!(
            plan_args(
                Format::Mp4,
                Format::Mp3,
                &p,
                &all_encoders(),
                Options::default()
            ),
            Err(WorkerError::NoAudio)
        );
    }

    #[test]
    fn keeps_cover_art_for_mp3() {
        let mut cover = s(1, "video", "mjpeg");
        cover.attached_pic = true;
        let p = Probe {
            duration: None,
            location_keys: Vec::new(),
            streams: vec![s(0, "audio", "flac"), cover],
        };
        let a = plan_args(
            Format::Flac,
            Format::Mp3,
            &p,
            &all_encoders(),
            Options::default(),
        )
        .unwrap()
        .join(" ");
        assert!(
            a.contains("-map 0:1") && a.contains("attached_pic") && a.contains("libmp3lame"),
            "{a}"
        );
    }

    #[test]
    fn location_is_removed_unless_kept() {
        let json = r#"{"format":{"duration":"2.0","tags":{"title":"Beach",
            "location":"+52.37+004.89/","com.apple.quicktime.location.ISO6709":"+52.37+004.89+001.0/"}},
            "streams":[{"index":0,"codec_type":"video","codec_name":"h264",
            "tags":{"language":"und","location-eng":"+52.37+004.89/"}}]}"#;
        let p = parse_probe(json).unwrap();
        assert_eq!(
            p.location_keys,
            vec![
                "com.apple.quicktime.location.ISO6709",
                "location",
                "location-eng"
            ]
        );
        let args = plan_args(
            Format::Mov,
            Format::Mkv,
            &p,
            &all_encoders(),
            Options::default(),
        )
        .unwrap();
        let line = args.join(" ");
        for key in &p.location_keys {
            assert!(line.contains(&format!("-metadata {key}= ")), "{line}");
            assert!(line.contains(&format!("-metadata:s {key}=")), "{line}");
        }
        // Everything else (title, language) is still copied.
        assert!(line.contains("-map_metadata 0"), "{line}");
        assert!(!line.contains("title="), "{line}");
        // Kept on request.
        let keep = Options {
            keep_location: true,
            ..Options::default()
        };
        let line = plan_args(Format::Mov, Format::Mkv, &p, &all_encoders(), keep)
            .unwrap()
            .join(" ");
        assert!(!line.contains("location"), "{line}");
    }

    #[test]
    fn quality_sets_the_encoder() {
        use crate::options::Quality;
        let p = Probe {
            duration: None,
            location_keys: Vec::new(),
            streams: vec![s(0, "video", "vp9")],
        };
        let crf = |quality| {
            let o = Options {
                quality,
                keep_location: false,
            };
            plan_args(Format::Webm, Format::Mp4, &p, &all_encoders(), o)
                .unwrap()
                .join(" ")
        };
        assert!(crf(Quality::Smaller).contains("-crf 26"));
        assert!(crf(Quality::Balanced).contains("-crf 20"));
        assert!(crf(Quality::Best).contains("-crf 16"));
        let p = Probe {
            streams: vec![s(0, "video", "h264")],
            ..p
        };
        let webm = plan_args(
            Format::Mp4,
            Format::Webm,
            &p,
            &all_encoders(),
            Options {
                quality: Quality::Best,
                keep_location: false,
            },
        )
        .unwrap()
        .join(" ");
        assert!(webm.contains("libvpx-vp9 -crf 24"), "{webm}");
    }

    #[test]
    fn progress_lines() {
        assert_eq!(progress_seconds("out_time_us=2500000"), Some(2.5));
        assert_eq!(progress_seconds("out_time_us=N/A"), None);
        assert_eq!(progress_seconds("frame=3"), None);
    }
}
