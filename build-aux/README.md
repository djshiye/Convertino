# Packaging notes

| File | What it is |
|---|---|
| `deps.sh` | The one list of system packages (Ubuntu, Fedora). README, `make deps` and CI all read it. |
| `io.github.djshiye.Convertino.yaml` | The Flatpak manifest for the app. |
| `io.github.djshiye.Convertino.Office.yaml` | The optional LibreOffice add-on (a Flatpak extension). |
| `cargo-sources.json` | Every Rust crate with its checksum, made from `Cargo.lock`. |
| `update-cargo-sources.sh` | Remakes `cargo-sources.json`. Run it when `Cargo.lock` changes. |
| `pin-sources.sh` | Lists sources still marked `UNPINNED` and prints their sha256. |
| `lint-check.py`, `lint-allowed.txt` | Runs the Flathub linter's report through the short list of accepted findings. |

## Permissions (`finish-args`)

| Permission | Why |
|---|---|
| `--share=ipc` | Lets GTK share memory with the display server. |
| `--socket=wayland`, `--socket=fallback-x11` | Show the window. X11 is used only when there is no Wayland. |
| `--device=dri` | The graphics card, for smooth drawing. |
| `--filesystem=xdg-download` | Converted files are saved in Downloads. Nothing else on disk is visible. Input files come in through the file chooser and the Document portal, one file at a time. |
| `--talk-name=org.freedesktop.Flatpak` | Each conversion runs in a fresh sandbox started with `flatpak-spawn --sandbox`: no network, no D-Bus, no home folder. This is the one permission Flathub treats as sensitive (linter id `finish-args-flatpak-spawn-access`). CI accepts it on purpose (`lint-allowed.txt`). For a Flathub submission it needs a written request for an exception that says this. |

Not granted: network, home folder, whole filesystem.

## Where the tools are inside the Flatpak

| Tool | Path |
|---|---|
| `ffmpeg`, `ffprobe`, `pandoc`, `pdftoppm`, `pdftohtml`, `heif-convert` | `/app/bin` |
| `convertino-worker` | `/app/libexec` |
| `soffice` (LibreOffice, from the Office add-on) | `/app/office/bin/soffice` |

The Rust code already searches `/app/bin` and `/app/libexec`. It must also
search `/app/office/bin`, and put it in the sandbox `PATH`.

## What is in the bundled tools

- FFmpeg 9.1 with `--disable-everything` and an allow-list (see the manifest).
  It stays under the LGPL, because H.264 is encoded with OpenH264 and not
  x264. The app already prefers `libx264` when it exists and falls back to
  `libopenh264`. To switch to x264 later, add an x264 module, add
  `--enable-gpl --enable-libx264 --enable-encoder=libx264`, and note that
  FFmpeg then becomes GPL.
- libheif 1.23.7 with libde265 (HEIC) and dav1d (AVIF) decoders built in and
  plugin loading off. There is no AVIF or HEIC encoder: the app writes AVIF
  itself.
- No libvips: the Rust code decodes and encodes pictures itself, so the
  design spec's libvips line is not used.

## Checksums

Release tarballs are pinned by sha256. Where a project publishes only a git
tag (FFmpeg, dav1d, libvpx, opus, OpenH264), the source is the git repository
pinned by the tag's full commit id, which is a hash of the whole source tree.
GitHub's generated `.tar.gz` archives could not be downloaded when this was
written, so no tarball hash exists for those.

## Not verified

- Nothing here was built. The Flatpak runtime lives on Flathub, which was not
  reachable from where this was written. CI is the first real build.
- Poppler and LibreOffice are `UNPINNED` (their download hosts were blocked).
  The version numbers for them were chosen without being able to check that
  they exist.
- The FFmpeg option names were written from memory of the FFmpeg build system
  and may need small fixes on the first CI run.
