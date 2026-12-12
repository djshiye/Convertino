# Convertino

Convert files in one move on GNOME. Press a shortcut and a ring opens under
the pointer. Paste (Ctrl+V) or drop a file on it, then pick a format. The new
file lands in Downloads and the original is never touched.

| Kind | Converts between |
|---|---|
| Images | JPEG, PNG, WebP, AVIF, HEIC (read), GIF, TIFF, BMP, PDF |
| Audio | MP3, M4A, Opus, FLAC, WAV (and Ogg in) |
| Video | MP4, WebM, MKV, MOV (and AVI in); video to GIF, MP3 or M4A |
| Documents | PDF, DOCX, ODT, Markdown, HTML, plain text |
| Sheets | CSV, XLSX, XLS (read), ODS |

## Private by design

Files never leave the computer. Each conversion runs in its own
`convertino-worker` process in a sandbox: no network, no access to your home
folder, a read-only view of the one input file and a private output folder.
Results are moved into place without overwriting a file (`photo (1).jpg`),
unless you choose Replace. Memory, time and output size are capped, and zip
bombs are refused.

The sandbox is, in order of preference:

1. **Flatpak** (recommended): `flatpak-spawn --sandbox`.
2. **[Bubblewrap](https://github.com/containers/bubblewrap)**, when the system
   allows unprivileged user namespaces.
3. **Landlock and seccomp**, when it doesn't, as on a stock Ubuntu 24.04
   desktop, which blocks them through AppArmor. Everything still works except
   LibreOffice, which can't run under Landlock. So in this mode **DOCX, ODT
   and ODS output, and conversions of documents and sheets to PDF, are not
   offered**. Use the Flatpak, or allow Bubblewrap, to get them back.

If none of these can start, nothing runs, and the ring says how to fix it.

## Keys

| Key | Does |
|---|---|
| Super+Alt+C | Open or close the ring (set up on first run) |
| Ctrl+V / Ctrl+O | Paste a copied file / choose one |
| 1–8, arrows, Enter | Pick a format |
| Esc | Close, or cancel a conversion |
| Ctrl+, / Ctrl+? | Preferences / all shortcuts |

## Build and install

Needs Rust 1.92+, GTK 4.14+, libadwaita 1.5+, and Bubblewrap or Linux 5.13+ (Landlock). Documents and
spreadsheets (Markdown, HTML, text, DOCX, ODT, CSV, XLSX, XLS, ODS, and PDF
output) are converted by Convertino itself and need only an installed font.
Some conversions use outside tools when present; a format whose tool is
missing is simply not offered: FFmpeg (audio, video), Poppler (PDF input) and
libheif (HEIC). LibreOffice is optional: when installed it is used for the
best-looking DOCX/ODT to PDF and for Excel/OpenDocument sheet conversions, and
nothing is lost when it is missing.

The packages you need are listed in one place, `build-aux/deps.sh`. This
command prints the install line for your computer:

    make deps

Ubuntu or Debian (checked on Ubuntu 24.04):

    sudo apt install $(build-aux/deps.sh ubuntu)

Fedora:

    sudo dnf install $(build-aux/deps.sh fedora)

Fedora does not ship HEIC (iPhone photo) support, because of patents. If you
want it, turn on [RPM Fusion Free](https://rpmfusion.org/Configuration) and
add its package:

    sudo dnf install $(build-aux/deps.sh fedora rpmfusion)

Without it everything else works, and HEIC is simply not offered. Fedora's
`ffmpeg-free` also has no MP3 or H.264 encoder; to get those, use RPM
Fusion's full `ffmpeg` instead.

Then:

    make            # release build
    make check      # format, lint, tests, desktop and metainfo validation
    sudo make install

`make check` makes its own test photos, so it needs the HEIC and AVIF
encoders. `build-aux/deps.sh` includes them (the `test` group).

Run `convertino` once from the app grid to set up the shortcut, or run
`convertino --set-up-shortcut`.

## Flatpak

The Flatpak is the supported way to run Convertino. It has no network access,
and it can see only your Downloads folder and the files you give it. It brings
its own copies of FFmpeg, Poppler and the other tools, so you do not install
them.

Build and install it from this folder (needs `flatpak` and `flatpak-builder`,
and the GNOME 51 runtime, which `flatpak-builder` fetches from Flathub):

    flatpak-builder --user --install --install-deps-from=flathub --force-clean \
        build-dir build-aux/io.github.djshiye.Convertino.yaml
    flatpak run io.github.djshiye.Convertino

LibreOffice (Word, ODT and sheet to PDF) is a separate add-on that Flatpak
downloads for you. Without it those conversions are not offered.

Two sources in the Flatpak files are not pinned to a checksum yet (Poppler and
LibreOffice). The build stops until that is done. `build-aux/pin-sources.sh`
does it. See [`build-aux/README.md`](build-aux/README.md) for the details and
for what each permission is for.

## Design

The design spec lives in [`docs/design/SPEC.md`](docs/design/SPEC.md).
[`docs/SCREENSHOTS.md`](docs/SCREENSHOTS.md) explains how the state
screenshots are rendered.
