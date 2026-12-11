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
`convertino-worker` process inside [Bubblewrap](https://github.com/containers/bubblewrap):
no network, no access to your home folder, a read-only view of the one input
file and a private output folder. Results are moved into place without ever
overwriting a file (`photo (1).jpg`). Memory, time and output size are capped,
and zip bombs are refused.

## Keys

| Key | Does |
|---|---|
| Super+Alt+C | Open or close the ring (set up on first run) |
| Ctrl+V / Ctrl+O | Paste a copied file / choose one |
| 1–8, arrows, Enter | Pick a format |
| Esc | Close, or cancel a conversion |
| Ctrl+, / Ctrl+? | Preferences / all shortcuts |

## Build and install

Needs Rust 1.88+, GTK 4.14+, libadwaita 1.5+ and Bubblewrap. Conversions use
these tools when present; a format whose tool is missing is simply not offered:
FFmpeg (audio, video), Pandoc (Markdown, HTML), LibreOffice (DOCX, ODT, ODS,
PDF output), Poppler (PDF input) and libheif (HEIC).

Fedora:

    sudo dnf install gtk4-devel libadwaita-devel bubblewrap ffmpeg-free pandoc libreoffice-writer libreoffice-calc poppler-utils libheif-tools

Ubuntu or Debian:

    sudo apt install libgtk-4-dev libadwaita-1-dev bubblewrap ffmpeg pandoc libreoffice-writer libreoffice-calc poppler-utils libheif-examples libheif-plugin-aomenc libheif-plugin-dav1d

Then:

    make            # release build
    make check      # format, lint, tests, desktop and metainfo validation
    sudo make install

Run `convertino` once from the app grid to set up the shortcut, or run
`convertino --set-up-shortcut`.

## Design

The design spec lives in [`docs/design/SPEC.md`](docs/design/SPEC.md).
[`docs/SCREENSHOTS.md`](docs/SCREENSHOTS.md) explains how the state
screenshots are rendered.
