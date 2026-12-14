# Convertino brutal assessment rubric

Every design spec and every build PR is scored against this rubric. The assessor
builds, runs and screenshots the work before scoring. Scores are earned with
evidence, never assumed. "It should work" scores 0.

## Pass rule

A submission **passes only if all of these are true**:

1. Weighted overall score is **4.8 / 5 or higher**.
2. **No criterion scores below 4.5.** One weak area fails the whole submission.
3. **Zero open blockers** (see "Automatic fails" below).
4. The assessor could build and run it from a clean checkout using only the
   documented steps.

Anything else is **FAIL**, with a numbered list of required fixes. Re-reviews
start from zero: a fix that breaks something else costs points.

## How scores work

- Each criterion is scored 0.0 to 5.0 in steps of 0.1.
- Start at 5.0 and deduct for every defect found. Deductions are listed below.
- A 5.0 means the assessor actively tried to break it and could not.
- Criteria that do not apply to a submission (for example, test coverage on a
  pure design spec) are marked N/A and their weight is spread over the rest.

| # | Criterion | Weight | Applies to |
|---|-----------|-------:|------------|
| 1 | UX polish | 15% | Design, Build |
| 2 | GNOME-native fit | 12% | Design, Build |
| 3 | Accessibility | 12% | Design, Build |
| 4 | Security | 15% | Design, Build |
| 5 | Correctness | 15% | Build |
| 6 | Test coverage | 8% | Build |
| 7 | Performance | 8% | Design (budgets), Build |
| 8 | Code quality | 8% | Build |
| 9 | Format coverage | 7% | Design, Build |

## Automatic fails (blockers)

Any one of these fails the submission regardless of score:

- Shell command built by string concatenation with file names or user input
  (command injection). Use `Command::new` with separate args only.
- Writing output over the source file, or over any existing file, without an
  explicit user choice.
- Network access during conversion, telemetry, or auto-update without consent.
- Secrets, tokens or personal paths committed to the repo.
- A global keybinding that needs root, an X11-only hack, or a keylogger-style
  input grab. It must work on GNOME Wayland via a supported route
  (GNOME custom shortcut / `org.freedesktop.portal.GlobalShortcuts`).
- Panic, crash or hang reachable from a normal user action (bad file, huge file,
  cancelled conversion, missing backend tool).
- `unsafe` Rust without a written justification and a test.
- CI red, `cargo clippy -- -D warnings` failing, or `cargo fmt --check` failing.
- Downloads of tools or models without checksum verification.

## 1. UX polish (15%)

What 5.0 looks like: the radial menu opens in under 150 ms, is centred on the
pointer, and looks like it shipped with GNOME. Dragging a file onto it shows only
the conversions that make sense for that file. One drop, one click, done.
Progress, success and failure are always visible and plain-language.

Deductions:
- −1.0 any flow needs more than drop + one choice for a common conversion.
- −0.8 offers conversions that cannot work for the dropped file.
- −0.5 each: no visible progress, no cancel, silent failure, jargon error text
  ("ffmpeg exited 1"), no way to open the result or its folder.
- −0.5 animation that stutters, overshoots, or ignores "reduce animation".
- −0.3 each: misaligned item, clipped label, inconsistent spacing, blurry icon
  at 1x or 2x scale, colours that break in dark mode.
- −0.3 Escape or clicking outside does not dismiss the menu.

Evidence required: screenshots in light and dark mode at 100% and 200% scale,
plus a screen recording of drop → convert → open result.

## 2. GNOME-native fit (12%)

What 5.0 looks like: GTK4 + libadwaita (gtk4-rs / libadwaita-rs), follows the
GNOME HIG, uses the system accent colour, symbolic icons, Adwaita typography,
`AdwToast` for results, portals for file access, and a proper app ID, `.desktop`
file and metainfo. Ships as a Flatpak that passes `flatpak-builder-lint`.

Deductions:
- −1.5 not GTK4/libadwaita (Electron, Qt, egui, web view).
- −1.0 global shortcut only works on X11.
- −0.5 each: hard-coded colours instead of named Adwaita colours, custom title
  bars that fight the compositor, non-symbolic icons in the menu, missing
  `.desktop` / metainfo / app icon.
- −0.5 broad Flatpak permissions (`--filesystem=home`/`host`) when portals would
  do.
- −0.3 each HIG violation found (button order, capitalisation, wording).

## 3. Accessibility (12%)

What 5.0 looks like: the whole flow works with keyboard only and with the Orca
screen reader. A file can be chosen without drag-and-drop (paste, file chooser
or Nautilus "Open With"). Every control has an accessible name and role.

Deductions:
- −1.5 drag-and-drop is the only way in.
- −1.0 menu items unreachable by keyboard (arrows / Tab / number keys).
- −0.5 each: missing accessible label, focus not visible, text contrast below
  WCAG 2.2 AA (4.5:1 text, 3:1 graphics), info shown by colour alone.
- −0.5 broken at large text or high contrast setting.
- −0.3 Orca announces nothing on success or failure.

## 4. Security (15%)

What 5.0 looks like: least privilege everywhere. Conversions run in a sandbox
(Flatpak or bubblewrap/landlock) with no network, read access only to the input
and write access only to the chosen output folder. Untrusted files are treated
as hostile. Dependencies are audited.

Deductions (on top of the automatic fails):
- −1.0 converters run with full user privileges and network access.
- −1.0 no `cargo audit` / `cargo deny` in CI, or known advisories ignored.
- −0.5 each: temp files in predictable paths or world-readable, file names not
  sanitised, symlink-following on output, macros/scripts in DOCX/XLSX executed,
  no size or time limits (zip bombs, decompression bombs, huge images).
- −0.5 logs contain full file paths or file content by default.
- −0.3 each unpinned or unmaintained dependency.

## 5. Correctness (15%)

What 5.0 looks like: every advertised conversion produces a valid, faithful file,
verified by opening it. Edge cases are handled: unicode and spaces in names,
read-only folders, existing output names, empty files, corrupt files, very large
files, missing backend tools.

Deductions:
- −1.0 any advertised conversion produces an invalid or empty file.
- −0.5 each: lost content (tables, images, sheets, metadata that should be kept),
  wrong encoding, wrong page size, broken unicode file names.
- −0.5 output name collision overwrites or fails instead of `name (1).ext`.
- −0.3 each edge case above that is not handled with a clear message.

## 6. Test coverage (8%)

What 5.0 looks like: unit tests for format detection, conversion planning and
file naming; integration tests that convert real sample files for every
advertised pair and validate the output; CI runs them. Line coverage ≥ 80% on
non-UI crates (measured with `cargo llvm-cov`).

Deductions:
- −1.5 no integration tests on real files.
- −0.5 per 10 points of coverage below 80%.
- −0.5 tests that only assert "no error" without checking the output.
- −0.3 flaky or slow (> 2 min) test suite.

## 7. Performance (8%)

Budgets (measured on the assessor's machine, release build):
- Shortcut to menu visible, warm, GNOME animations on: first visible frame
  ≤ 250 ms p95 from the chord's final key, with Convertino's own share
  ≤ 10 ms from portal `Activated` to map and ≤ 1 frame from GNOME's first
  pointer position to the first visible frame. GNOME Shell's window-open zoom
  is excluded, because Mutter withholds the pointer position from every app
  until it ends (Dino's decision, 2026-12-14; see design spec section 12).
- Shortcut to menu visible, warm, animations off: ≤ 150 ms p95.
- Cold open: ≤ 400 ms.
- Idle memory of a resident daemon, if any: ≤ 30 MB RSS, 0% CPU.
- UI never blocks: conversions run off the main thread.
- Image conversion of a 12 MP JPEG to PNG: ≤ 1.5 s.

Deductions: −0.5 per budget missed by up to 2x, −1.0 per budget missed by more.
−1.0 any UI freeze during conversion.

## 8. Code quality (8%)

What 5.0 looks like: clear crate/module split (core conversion library with no
GTK dependency, UI crate, backends behind a trait), typed errors (`thiserror`),
no `unwrap()`/`expect()` on fallible runtime paths, documented public API, a
README with build/run/install steps, small focused PRs.

Deductions:
- −0.5 each: `unwrap()` on runtime paths, god modules (> 600 lines), copy-pasted
  logic, dead code, commented-out code, TODOs without an issue.
- −0.5 UI and conversion logic mixed in the same module.
- −0.3 each missing doc comment on a public item, unclear naming.

## 9. Format coverage (7%)

Required families (from the project goal): media (audio and video), PDF, DOCX,
Markdown, CSV, Excel, images.

What 5.0 looks like, at minimum:
- Images: PNG, JPEG, WebP, AVIF, GIF, BMP, TIFF, HEIC (read), SVG (read) ↔ each other.
- Audio: MP3, AAC/M4A, OGG/Opus, FLAC, WAV ↔ each other.
- Video: MP4, WebM, MKV, MOV ↔ each other; video → GIF; video → audio.
- Documents: DOCX ↔ PDF, DOCX ↔ Markdown, Markdown → PDF, Markdown → HTML,
  ODT ↔ DOCX.
- Tables: CSV ↔ XLSX, CSV ↔ ODS, XLSX → PDF.
- Images → PDF and PDF → images.

Deductions: −0.3 per missing pair above, −1.0 per missing family. Pairs listed
in the UI that are not implemented count as correctness failures instead.

## Scorecard template

Each review posts this table on the PR:

```
Convertino assessment — <PR title> — round <n>
Verdict: PASS / FAIL

| Criterion        | Weight | Score | Key evidence |
|------------------|-------:|------:|--------------|
| UX polish        | 15% | x.x | ... |
| GNOME-native fit | 12% | x.x | ... |
| Accessibility    | 12% | x.x | ... |
| Security         | 15% | x.x | ... |
| Correctness      | 15% | x.x | ... |
| Test coverage    |  8% | x.x | ... |
| Performance      |  8% | x.x | ... |
| Code quality     |  8% | x.x | ... |
| Format coverage  |  7% | x.x | ... |
| **Overall**      |     | **x.xx** | |

Blockers: ...
Required fixes (numbered, each with file:line or screenshot): ...
```
