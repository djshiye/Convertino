#!/usr/bin/env python3
"""Generate the Convertino design mockups as SVG.

Run:  python3 docs/design/tools/render_mockups.py
Then: node docs/design/tools/rasterize.js   (PNG at 1x and 2x)

The geometry and colours here are the reference values from SPEC.md
section 5. Change them there first, then here.
"""
import math
import pathlib

OUT = pathlib.Path(__file__).resolve().parent.parent / "mockups"
OUT.mkdir(exist_ok=True)

# Frame and ring geometry (logical px, 1x)
W, H = 560, 600
CX, CY = 280, 300
SURFACE_R = 202     # outer edge of the ring surface (rim carries the 1–8 key numbers)
WEDGE_R1 = 82       # inner edge of wedges
WEDGE_R2 = 178      # outer edge of wedges
HUB_R = 72          # centre drop zone
GAP = 4             # gap between wedges (drawn as surface-coloured stroke)

FONT = "Inter, 'Adwaita Sans', Cantarell, sans-serif"

THEMES = {
    "light": dict(
        wall1="#cfe0f5", wall2="#a9c4e8", wall3="#e8eef7",
        surface="#ffffff", surface_border="rgba(0,0,6,0.12)",
        shadow="rgba(0,0,6,0.28)",
        wedge="#f1f1f3", wedge_dim="#f6f6f7",
        hub="#fafafb",
        fg="#2e2e33", fg2="#5e5e66", fg_faint="#9a9aa2",
        accent="#3584e4", accent_strong="#2967b2", accent_fg="#ffffff",
        accent_tint="rgba(53,132,228,0.12)", accent_text="#1c63c4",
        focus="rgba(53,132,228,0.6)",
        success="#1b8553", success_bg="rgba(38,162,105,0.14)",
        error="#c01c28", error_bg="rgba(224,27,36,0.10)",
        pill="rgba(0,0,6,0.78)", pill_fg="#ffffff",
        btn="#ebebed", btn_fg="#2e2e33",
        key="rgba(255,255,255,0.14)",
        thumb1="#f6d365", thumb2="#fda085",
        win="#fafafb", row="#ffffff", row_border="rgba(0,0,6,0.08)",
        switch_off="#d4d4d8",
    ),
    "dark": dict(
        wall1="#1f2a3a", wall2="#15202e", wall3="#2a3546",
        surface="#36363a", surface_border="rgba(255,255,255,0.10)",
        shadow="rgba(0,0,0,0.55)",
        wedge="#424247", wedge_dim="#3c3c40",
        hub="#2e2e32",
        fg="#ffffff", fg2="#c0c0c6", fg_faint="#8a8a92",
        accent="#3584e4", accent_strong="#2967b2", accent_fg="#ffffff",
        accent_tint="rgba(53,132,228,0.22)", accent_text="#8cbcf2",
        focus="rgba(120,174,237,0.75)",
        success="#8ff0a4", success_bg="rgba(38,162,105,0.25)",
        error="#ff938c", error_bg="rgba(224,27,36,0.22)",
        pill="rgba(0,0,0,0.80)", pill_fg="#ffffff",
        btn="#4a4a4f", btn_fg="#ffffff",
        key="rgba(255,255,255,0.16)",
        thumb1="#f6d365", thumb2="#fda085",
        win="#222226", row="#2e2e32", row_border="rgba(255,255,255,0.07)",
        switch_off="#55555a",
    ),
}

# 16x16 symbolic icons (stroke, drawn on a 16 grid, Adwaita style)
ICONS = {
    "image": '<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><circle cx="5.5" cy="6" r="1.3"/><path d="M2 12l4-4 3 3 2-2 3.5 3.5"/>',
    "video": '<rect x="1.5" y="3.5" width="9" height="9" rx="2"/><path d="M10.5 7l4-2.5v7l-4-2.5"/>',
    "audio": '<path d="M6 12.5V3.5l7-1.5v9"/><circle cx="4" cy="12.5" r="2"/><circle cx="11" cy="11" r="2"/>',
    "pdf": '<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3"/><path d="M5.5 8.5h5M5.5 11h5"/>',
    "doc": '<path d="M3.5 1.5h6l3 3v10h-9z"/><path d="M9.5 1.5v3h3"/><path d="M5.5 7.5h5M5.5 9.5h5M5.5 11.5h3"/>',
    "md": '<rect x="1" y="3.5" width="14" height="9" rx="2"/><path d="M3.5 10V6l2 2 2-2v4M11 6v4M9.5 8.5L11 10l1.5-1.5"/>',
    "table": '<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="M1.5 6.5h13M1.5 10h13M6 2.5v11"/>',
    "drop": '<path d="M8 2v8M4.5 6.5L8 10l3.5-3.5"/><path d="M2 10.5v1.5a2 2 0 002 2h8a2 2 0 002-2v-1.5"/>',
    "close": '<path d="M4 4l8 8M12 4l-8 8"/>',
    "gear": '<circle cx="8" cy="8" r="2.2"/><path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M3.4 12.6l1.4-1.4M11.2 4.8l1.4-1.4"/>',
    "check": '<path d="M3.5 8.5l3 3 6-7"/>',
    "error": '<path d="M8 4.5v4.5"/><circle cx="8" cy="11.6" r="0.4"/>',
    "folder": '<path d="M1.5 4a1.5 1.5 0 011.5-1.5h3l1.5 1.5h5.5A1.5 1.5 0 0114.5 5.5v6.5a1.5 1.5 0 01-1.5 1.5H3A1.5 1.5 0 011.5 12z"/>',
    "keyboard": '<rect x="1" y="4" width="14" height="8" rx="1.5"/><path d="M4 7h1M7.5 7h1M11 7h1M4.5 9.5h7"/>',
}


def icon(name, x, y, size, color, sw=1.5):
    s = size / 16
    return (f'<g transform="translate({x - size/2:.1f},{y - size/2:.1f}) scale({s:.4f})" '
            f'fill="none" stroke="{color}" stroke-width="{sw/s*s:.2f}" stroke-linecap="round" '
            f'stroke-linejoin="round" aria-hidden="true">{ICONS[name]}</g>')


def pol(r, deg):
    a = math.radians(deg - 90)  # 0 deg = 12 o'clock, clockwise
    return CX + r * math.cos(a), CY + r * math.sin(a)


def sector(a0, a1, r1=WEDGE_R1, r2=WEDGE_R2):
    large = 1 if (a1 - a0) > 180 else 0
    x0, y0 = pol(r2, a0); x1, y1 = pol(r2, a1)
    x2, y2 = pol(r1, a1); x3, y3 = pol(r1, a0)
    if a1 - a0 >= 359.9:
        # full ring
        return (f"M{CX},{CY-r2} a{r2},{r2} 0 1,1 0,{2*r2} a{r2},{r2} 0 1,1 0,{-2*r2}z "
                f"M{CX},{CY-r1} a{r1},{r1} 0 1,0 0,{2*r1} a{r1},{r1} 0 1,0 0,{-2*r1}z")
    return (f"M{x0:.2f},{y0:.2f} A{r2},{r2} 0 {large},1 {x1:.2f},{y1:.2f} "
            f"L{x2:.2f},{y2:.2f} A{r1},{r1} 0 {large},0 {x3:.2f},{y3:.2f}Z")


def text(x, y, s, size=14, weight=400, color="#000", anchor="middle", extra=""):
    s = s.replace("&", "&amp;").replace("<", "&lt;")
    return (f'<text x="{x:.1f}" y="{y:.1f}" font-family="{FONT}" font-size="{size}" '
            f'font-weight="{weight}" fill="{color}" text-anchor="{anchor}" {extra}>{s}</text>')


def keycap(x, y, label, t):
    w = 8 + 7.2 * len(label)
    return (f'<rect x="{x:.1f}" y="{y-11:.1f}" width="{w:.1f}" height="20" rx="5" fill="{t["key"]}"/>'
            + text(x + w / 2, y + 3.5, label, 12, 600, t["pill_fg"])), w


def hint_pill(t, items):
    # Removed by design decision (SPEC 1, principle 7): the ring carries no hint bar.
    return ""


def _unused_hint_pill(t, items):
    # items: list of (keys, label)
    parts, x = [], 0
    inner = []
    for keys, label in items:
        for k in keys:
            svg, w = keycap(x, 0, k, t)
            inner.append(svg); x += w + 4
        x += 2
        inner.append(text(x, 4, label, 13, 500, t["pill_fg"], "start"))
        x += 7.4 * len(label) + 18
    total = x - 12
    px = CX - total / 2 - 14
    py = CY + SURFACE_R + 34
    parts.append(f'<rect x="{px:.1f}" y="{py-17:.1f}" width="{total+28:.1f}" height="34" rx="17" fill="{t["pill"]}"/>')
    parts.append(f'<g transform="translate({px+14:.1f},{py:.1f})">' + "".join(inner) + "</g>")
    return "".join(parts)


def backdrop(t):
    return (f'<defs><linearGradient id="wall" x1="0" y1="0" x2="1" y2="1">'
            f'<stop offset="0" stop-color="{t["wall3"]}"/><stop offset="0.55" stop-color="{t["wall1"]}"/>'
            f'<stop offset="1" stop-color="{t["wall2"]}"/></linearGradient>'
            f'<filter id="sh" x="-30%" y="-30%" width="160%" height="160%">'
            f'<feDropShadow dx="0" dy="6" stdDeviation="14" flood-color="{t["shadow"]}"/></filter>'
            f'<filter id="shs" x="-100%" y="-100%" width="300%" height="300%">'
            f'<feDropShadow dx="0" dy="2" stdDeviation="3" flood-color="{t["shadow"]}"/></filter>'
            f'<linearGradient id="thumb" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{t["thumb1"]}"/>'
            f'<stop offset="1" stop-color="{t["thumb2"]}"/></linearGradient></defs>'
            f'<rect width="{W}" height="{H}" fill="url(#wall)"/>')


def surface(t):
    return (f'<circle cx="{CX}" cy="{CY}" r="{SURFACE_R}" fill="{t["surface"]}" filter="url(#sh)"/>'
            f'<circle cx="{CX}" cy="{CY}" r="{SURFACE_R-0.5}" fill="none" stroke="{t["surface_border"]}"/>')


def corner_buttons(t):
    # Removed: Esc, a click outside or the shortcut close the ring; Preferences open from the app grid.
    return ""


def _unused_corner_buttons(t):
    out = []
    for deg, ic, lbl in ((-45, "gear", "Preferences"), (45, "close", "Close")):
        x, y = pol(SURFACE_R + 24, deg)
        out.append(f'<g role="button" aria-label="{lbl}"><circle cx="{x:.1f}" cy="{y:.1f}" r="17" fill="{t["surface"]}" '
                   f'stroke="{t["surface_border"]}" filter="url(#shs)"/>' + icon(ic, x, y, 16, t["fg"]) + "</g>")
    return "".join(out)


def wedges(t, items, active=None, focus=None, dim_all=False, faded=None, numbers=False):
    n = len(items)
    span = 360 / n
    start = -span / 2
    out = []
    for i, it in enumerate(items):
        a0 = start + i * span; a1 = a0 + span
        is_active = (i == active)
        fill = t["accent_strong"] if is_active else (t["wedge_dim"] if dim_all else t["wedge"])
        op = 1.0
        if faded is not None and i != faded:
            op = 0.38
        path = sector(a0, a1)
        out.append(f'<g opacity="{op}" role="menuitem" aria-label="{it["name"]}">')
        out.append(f'<path d="{path}" fill="{fill}" stroke="{t["surface"]}" stroke-width="{GAP}" stroke-linejoin="round"/>')
        if i == focus:
            # Focus ring: 2 px window-fg line with a 2 px surface-coloured halo on each side,
            # so it reads on a filled (accent) wedge and on a plain one (SPEC 5.3).
            fr = sector(a0 + 1.6, a1 - 1.6, WEDGE_R1 + 5, WEDGE_R2 - 5)
            out.append(f'<path d="{fr}" fill="none" stroke="{t["surface"]}" stroke-width="6" stroke-linejoin="round"/>')
            out.append(f'<path d="{fr}" fill="none" stroke="{t["fg"]}" stroke-width="2" stroke-linejoin="round"/>')
        mid = (a0 + a1) / 2
        lx, ly = pol((WEDGE_R1 + WEDGE_R2) / 2 + 2, mid)
        fg = t["accent_fg"] if is_active else t["fg"]
        fg2 = t["accent_fg"] if is_active else t["fg2"]
        if it.get("icon"):
            out.append(icon(it["icon"], lx, ly - 14, 20, fg))
            out.append(text(lx, ly + 12, it["name"], 13, 600, fg))
        else:
            # Only the active wedge shows its second line; the rest show just the format name.
            show_sub = bool(it.get("sub")) and is_active
            out.append(text(lx, ly + (0 if show_sub else 5), it["name"], 16, 700, fg))
            if show_sub:
                out.append(text(lx, ly + 16, it["sub"], 12, 500, fg2))
        if numbers:
            nx, ny = pol((WEDGE_R2 + SURFACE_R) / 2, mid)
            out.append(text(nx, ny + 4.5, str(i + 1), 12, 700, t["accent_text"] if is_active else t["fg2"]))
        out.append("</g>")
    return "".join(out)


def hub(t, inner, ring=None, fill=None, dashed=False, stroke=None):
    out = [f'<circle cx="{CX}" cy="{CY}" r="{HUB_R}" fill="{fill or t["hub"]}"/>']
    if dashed:
        out.append(f'<circle cx="{CX}" cy="{CY}" r="{HUB_R-6}" fill="none" stroke="{stroke or t["fg_faint"]}" '
                   f'stroke-width="2" stroke-dasharray="6 5" stroke-linecap="round"/>')
    elif stroke:
        out.append(f'<circle cx="{CX}" cy="{CY}" r="{HUB_R-6}" fill="none" stroke="{stroke}" stroke-width="2.5"/>')
    if ring is not None:
        r = HUB_R - 6
        c = 2 * math.pi * r
        out.append(f'<circle cx="{CX}" cy="{CY}" r="{r}" fill="none" stroke="{t["wedge"]}" stroke-width="6"/>')
        out.append(f'<circle cx="{CX}" cy="{CY}" r="{r}" fill="none" stroke="{t["accent"]}" stroke-width="6" '
                   f'stroke-linecap="round" stroke-dasharray="{c*ring:.1f} {c:.1f}" '
                   f'transform="rotate(-90 {CX} {CY})"/>')
    out.append(inner)
    return "".join(out)


def thumb(t, x, y, w=44, h=34):
    return (f'<rect x="{x-w/2}" y="{y-h/2}" width="{w}" height="{h}" rx="6" fill="url(#thumb)"/>'
            f'<path d="M{x-w/2+5},{y+h/2-6} l10,-11 l8,8 l6,-5 l10,8" fill="none" stroke="#fff" stroke-width="2" '
            f'stroke-linejoin="round" stroke-linecap="round" opacity="0.9"/>'
            f'<circle cx="{x+w/2-10}" cy="{y-h/2+9}" r="3.5" fill="#fff" opacity="0.9"/>')


def doc_thumb(t, x, y):
    return (f'<path d="M{x-14},{y-19} h18 l10,10 v28 h-28z" fill="{t["surface"]}" stroke="{t["fg2"]}" stroke-width="1.5" stroke-linejoin="round"/>'
            f'<path d="M{x+4},{y-19} v10 h10" fill="none" stroke="{t["fg2"]}" stroke-width="1.5" stroke-linejoin="round"/>'
            f'<rect x="{x-14}" y="{y+4}" width="22" height="11" rx="2" fill="#2b5797"/>'
            + text(x - 3, y + 12.5, "DOCX", 7.5, 800, "#ffffff"))


def button(x, y, w, label, t, suggested=False, h=36):
    fill = t["accent_strong"] if suggested else t["btn"]
    fg = t["accent_fg"] if suggested else t["btn_fg"]
    return (f'<g role="button"><rect x="{x-w/2:.1f}" y="{y-h/2:.1f}" width="{w}" height="{h}" rx="{h/2}" fill="{fill}"/>'
            + text(x, y + 5, label, 14, 600, fg) + "</g>")


FAMILIES = [
    dict(name="Images", icon="image"), dict(name="Video", icon="video"),
    dict(name="Audio", icon="audio"), dict(name="PDF", icon="pdf"),
    dict(name="Documents", icon="doc"), dict(name="Markdown", icon="md"),
    dict(name="Sheets", icon="table"),
]
IMAGE_TARGETS = [
    dict(name="JPEG", sub="Photos, small"), dict(name="PNG", sub="Lossless"),
    dict(name="WebP", sub="For the web"), dict(name="AVIF", sub="Smallest"),
    dict(name="GIF", sub="Animation"), dict(name="TIFF", sub="Print"),
    dict(name="BMP", sub="Legacy apps"), dict(name="PDF", sub="Document"),
]
DOC_TARGETS = [
    dict(name="PDF", sub="Share, print"), dict(name="Markdown", sub="Plain text"),
    dict(name="ODT", sub="LibreOffice"),
]


# ---- Fixed slots (SPEC 9.8, research R1) ---------------------------------------------
# Every family sits on one 8-point compass (0 = 12 o'clock, clockwise, 45 degree steps).
# A format always keeps its angle and number key; formats not offered for the input,
# including the input's own format, leave a notch: a faint empty slot, no label.
SLOT_MAPS = {
    "images": [(0, "JPEG", "Photos, small"), (45, "AVIF", "Smallest"), (90, "PNG", "Lossless"),
               (135, "GIF", "Animation"), (180, "PDF", "Document"), (225, "TIFF", "Print"),
               (270, "WebP", "For the web"), (315, "BMP", "Legacy apps")],
    "audio": [(0, "MP3", "Plays anywhere"), (45, "Opus", "Small, modern"), (90, "M4A", "Apple devices"),
              (180, "FLAC", "Lossless"), (270, "WAV", "Uncompressed")],
    "documents": [(0, "DOCX", "Microsoft Word"), (45, "HTML", "Web page"), (90, "Markdown", "Plain text"),
                  (180, "PDF", "Share, print"), (270, "ODT", "LibreOffice")],
}


def slot_wedges(t, family, offered, active=None, focus=None, faded=None, numbers=False):
    slots = SLOT_MAPS[family]
    n = len(slots)
    out = []
    for i, (ang, name, sub) in enumerate(slots):
        prev_ang = slots[i - 1][0] - (360 if i == 0 else 0)
        next_ang = slots[(i + 1) % n][0] + (360 if i == n - 1 else 0)
        a0 = (prev_ang + ang) / 2; a1 = (ang + next_ang) / 2
        if name not in offered:
            # Notch: keeps the ring whole but says "nothing here" without words.
            out.append(f'<path d="{sector(a0, a1)}" fill="{t["wedge"]}" opacity="0.32" stroke="{t["surface"]}" '
                       f'stroke-width="{GAP}" stroke-linejoin="round" aria-hidden="true"/>')
            continue
        is_active = (name == active)
        fill = t["accent_strong"] if is_active else t["wedge"]
        op = 0.38 if (faded is not None and name != faded) else 1.0
        out.append(f'<g opacity="{op}" role="menuitem" aria-label="{name}">')
        out.append(f'<path d="{sector(a0, a1)}" fill="{fill}" stroke="{t["surface"]}" stroke-width="{GAP}" '
                   f'stroke-linejoin="round"/>')
        if name == focus:
            fr = sector(a0 + 1.6, a1 - 1.6, WEDGE_R1 + 5, WEDGE_R2 - 5)
            out.append(f'<path d="{fr}" fill="none" stroke="{t["surface"]}" stroke-width="6" stroke-linejoin="round"/>')
            out.append(f'<path d="{fr}" fill="none" stroke="{t["fg"]}" stroke-width="2" stroke-linejoin="round"/>')
        # Label sits on the slot's compass angle, so it never moves between inputs.
        lx, ly = pol((WEDGE_R1 + WEDGE_R2) / 2 + 2, ang)
        fg = t["accent_fg"] if is_active else t["fg"]
        fg2 = t["accent_fg"] if is_active else t["fg2"]
        show_sub = is_active
        out.append(text(lx, ly + (0 if show_sub else 5), name, 16, 700, fg))
        if show_sub:
            out.append(text(lx, ly + 16, sub, 12, 500, fg2))
        if numbers:
            nx, ny = pol((WEDGE_R2 + SURFACE_R) / 2, ang)
            out.append(text(nx, ny + 4.5, str(i + 1), 12, 700, t["accent_text"] if is_active else t["fg2"]))
        out.append("</g>")
    return "".join(out)


IMG_ALL = {"JPEG", "AVIF", "PNG", "GIF", "PDF", "TIFF", "WebP", "BMP"}
DOCX_OFFERS = {"Markdown", "PDF", "ODT"}


def frame(t, body, title):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" '
            f'role="img" aria-label="{title}"><title>{title}</title>' + backdrop(t) + body + "</svg>")


def s_idle(t):
    inner = (icon("folder", CX, CY - 20, 26, t["accent_text"], 1.6)
             + text(CX, CY + 12, "Choose a file", 15, 700, t["fg"])
             + text(CX, CY + 30, "or press Ctrl+V", 12, 500, t["fg2"]))
    body = (surface(t) + wedges(t, FAMILIES, dim_all=True, numbers=False)
            + hub(t, inner, dashed=True, stroke=t["accent"]) + corner_buttons(t)
            + hint_pill(t, [(["Ctrl", "V"], "Paste"), (["Ctrl", "O"], "Choose"), (["Esc"], "Close")]))
    return frame(t, body, "Idle: choose or paste a file")


def drag_hub(t):
    # Hub text sits above centre; the pointer and the drag icon occupy the centre.
    return (text(CX, CY - 34, "Release on", 13, 500, t["fg2"])
            + text(CX, CY - 16, "a format", 15, 700, t["fg"])
            + f'<g opacity="0.9">' + thumb(t, CX + 14, CY + 30, 44, 34) + '</g>'
            + f'<path d="M{CX},{CY} l0,18 l5,-5 l4,9 l3,-1.5 l-4,-9 l7,0z" fill="#000" stroke="#fff" '
              f'stroke-width="1.5" stroke-linejoin="round"/>')


def s_drag(t):
    inner = drag_hub(t)
    body = (surface(t) + slot_wedges(t, "images", IMG_ALL)
            + hub(t, inner, fill=t["accent_tint"], stroke=t["accent"]) + corner_buttons(t)
            + hint_pill(t, [(["Esc"], "Cancel")]))
    return frame(t, body, "Drag over: image detected")


def s_menu_image(t):
    inner = (thumb(t, CX, CY - 22)
             + text(CX, CY + 14, "holiday.heic", 14, 700, t["fg"])
             + text(CX, CY + 31, "HEIC · 4.2 MB", 12, 500, t["fg2"]))
    body = (surface(t) + slot_wedges(t, "images", IMG_ALL, active="JPEG") + hub(t, inner) + corner_buttons(t)
            + hint_pill(t, [(["1–8"], "Convert"), (["←", "→"], "Move"), (["Esc"], "Close")]))
    return frame(t, body, "Menu: image formats, JPEG under pointer")


def s_menu_doc_kb(t):
    inner = (doc_thumb(t, CX, CY - 20)
             + text(CX, CY + 18, "Q4 report.docx", 14, 700, t["fg"])
             + text(CX, CY + 35, "Word · 380 KB", 12, 500, t["fg2"]))
    body = (surface(t) + slot_wedges(t, "documents", DOCX_OFFERS, active="PDF", focus="PDF", numbers=True) + hub(t, inner) + corner_buttons(t)
            + hint_pill(t, [(["1–3"], "Convert"), (["←", "→"], "Move"), (["Esc"], "Close")]))
    return frame(t, body, "Menu: document formats, keyboard focus on PDF")


def s_converting(t):
    inner = (text(CX, CY + 2, "62%", 24, 700, t["fg"], extra='font-variant-numeric="tabular-nums"')
             + text(CX, CY + 22, "About 6 s left", 12, 500, t["fg2"]))
    body = (surface(t) + slot_wedges(t, "images", IMG_ALL, active="JPEG", faded="JPEG")
            + hub(t, inner, ring=0.62) + corner_buttons(t)
            + button(CX, CY + 132, 104, "Cancel", t)
            + hint_pill(t, [(["Esc"], "Cancel conversion")]))
    # cover lower wedges behind the button slightly for legibility
    return frame(t, body, "Converting to JPEG, 62 percent")


def s_success(t):
    inner = (f'<circle cx="{CX}" cy="{CY-16}" r="20" fill="{t["success_bg"]}"/>'
             + icon("check", CX, CY - 16, 22, t["success"], 2)
             + text(CX, CY + 20, "Converted", 15, 700, t["fg"]))
    ring_txt = (text(CX, CY - 112, "holiday.jpg", 15, 700, t["fg"])
                + text(CX, CY - 92, "Saved in Downloads · 1.1 MB", 12, 500, t["fg2"]))
    body = (surface(t) + hub(t, inner, fill=t["hub"]) + ring_txt
            + button(CX - 64, CY + 120, 120, "Show in Files", t)
            + button(CX + 64, CY + 120, 104, "Open", t, suggested=True)
            + corner_buttons(t)
            + hint_pill(t, [(["↵"], "Open"), (["Esc"], "Close")]))
    return frame(t, body, "Done: saved holiday.jpg")


def s_error(t):
    inner = (f'<circle cx="{CX}" cy="{CY-16}" r="20" fill="{t["error_bg"]}"/>'
             + f'<circle cx="{CX}" cy="{CY-16}" r="11" fill="none" stroke="{t["error"]}" stroke-width="2"/>'
             + icon("error", CX, CY - 16, 22, t["error"], 2.2)
             + text(CX, CY + 20, "Couldn’t convert", 14, 700, t["fg"]))
    ring_txt = (text(CX, CY - 124, "Protected with a password", 14, 700, t["fg"])
                + text(CX, CY - 105, "Remove the password from", 12, 500, t["fg2"])
                + text(CX, CY - 89, "Q4 report.docx, then try again.", 12, 500, t["fg2"]))
    body = (surface(t) + hub(t, inner) + ring_txt
            + button(CX - 70, CY + 120, 100, "Details", t)
            + button(CX + 66, CY + 120, 128, "Choose File…", t, suggested=True)
            + corner_buttons(t)
            + hint_pill(t, [(["Esc"], "Close")]))
    return frame(t, body, "Error: password-protected document")


def s_prefs(t):
    PW, PH = 560, 630
    rows = [
        ("Shortcut", None),
        ("Open Convertino", "kbd:Super+Alt+C"),
        ("Open the ring now", "go:"),
        ("Output", None),
        ("Save converted files in", "drop:Downloads"),
        ("If a file with that name exists", "drop:Keep both"),
        ("Privacy", None),
        ("Remove location from photos and videos", "sw:on"),
        ("Quality", None),
        ("Image and video quality", "drop:Balanced"),
    ]
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{PW}" height="{PH}" viewBox="0 0 {PW} {PH}" role="img" '
           f'aria-label="Preferences dialog"><title>Preferences dialog</title>',
           f'<rect width="{PW}" height="{PH}" fill="{t["win"]}"/>',
           text(PW / 2, 32, "Preferences", 15, 700, t["fg"]),
           f'<circle cx="{PW-28}" cy="27" r="13" fill="{t["btn"]}"/>' + icon("close", PW - 28, 27, 14, t["fg"])]
    y = 70
    x0, x1 = 32, PW - 32
    group = []

    def flush(group, y):
        if not group:
            return y
        h = 52 * len(group)
        out.append(f'<rect x="{x0}" y="{y}" width="{x1-x0}" height="{h}" rx="12" fill="{t["row"]}" '
                   f'stroke="{t["row_border"]}"/>')
        for i, (lbl, ctl) in enumerate(group):
            ry = y + 52 * i
            if i:
                out.append(f'<path d="M{x0},{ry} H{x1}" stroke="{t["row_border"]}"/>')
            out.append(text(x0 + 16, ry + 31, lbl, 14, 500, t["fg"], "start"))
            kind, val = ctl.split(":", 1)
            if kind == "kbd":
                xx = x1 - 16
                for k in reversed(val.split("+")):
                    w = 14 + 7.6 * len(k)
                    xx -= w
                    out.append(f'<rect x="{xx:.1f}" y="{ry+14}" width="{w:.1f}" height="24" rx="6" fill="{t["btn"]}"/>')
                    out.append(text(xx + w / 2, ry + 31, k, 12, 600, t["fg"]))
                    xx -= 4
            elif kind == "drop":
                out.append(text(x1 - 38, ry + 31, val, 14, 500, t["fg2"], "end"))
                out.append(f'<path d="M{x1-30},{ry+23} l5,5 l5,-5" fill="none" stroke="{t["fg2"]}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>')
            elif kind == "go":
                out.append(f'<path d="M{x1-26},{ry+21} l5,5 l-5,5" fill="none" stroke="{t["fg2"]}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>')
            elif kind == "sw":
                on = val == "on"
                out.append(f'<rect x="{x1-62}" y="{ry+14}" width="46" height="24" rx="12" fill="{t["accent_strong"] if on else t["switch_off"]}"/>')
                out.append(f'<circle cx="{x1-28 if on else x1-50}" cy="{ry+26}" r="9" fill="#ffffff"/>')
        return y + h + 8

    for lbl, ctl in rows:
        if ctl is None:
            y = flush(group, y); group = []
            y += 10
            out.append(text(x0 + 4, y + 10, lbl, 14, 700, t["fg"], "start"))
            y += 22
        else:
            group.append((lbl, ctl))
    y = flush(group, y)
    out.append(text(x0 + 4, y + 18, "Files never leave this computer. Conversions run offline in a sandbox.", 12, 500, t["fg2"], "start"))
    out.append("</svg>")
    return "".join(out)


def s_summon(t):
    """E2: user drags a file out of Files, presses the shortcut mid-drag.
    The ring maps on top, centred on the pointer, already in Drag over."""
    FW, FH = 960, 640
    dx, dy = 600 - CX, 330 - CY
    px_c, py_c = 600, 330
    win_bg = t["win"]; side = "#ebebed" if t is THEMES["light"] else "#2e2e32"
    hb = "#ebebed" if t is THEMES["light"] else "#2e2e32"
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{FW}" height="{FH}" viewBox="0 0 {FW} {FH}" role="img" '
           f'aria-label="Drag a file from Files, press the shortcut, ring opens on top under the pointer">'
           f'<title>Drag and summon: ring opens on top of Files</title>']
    out.append(backdrop(t).replace(f'width="{W}" height="{H}"', f'width="{FW}" height="{FH}"'))
    # Files window (generic file manager), deliberately overlapping where the ring opens
    x0, y0, ww, wh = 40, 40, 720, 540
    out.append(f'<rect x="{x0}" y="{y0}" width="{ww}" height="{wh}" rx="12" fill="{win_bg}" filter="url(#shs)"/>')
    out.append(f'<rect x="{x0}" y="{y0}" width="180" height="{wh}" rx="12" fill="{side}"/>'
               f'<rect x="{x0+168}" y="{y0}" width="12" height="{wh}" fill="{side}"/>')
    out.append(f'<rect x="{x0+180}" y="{y0}" width="{ww-180}" height="46" fill="{hb}" rx="0"/>')
    out.append(text(x0 + 470, y0 + 29, "Pictures", 14, 700, t["fg"]))
    for i, lbl in enumerate(["Home", "Desktop", "Documents", "Downloads", "Music", "Pictures", "Videos"]):
        yy = y0 + 70 + i * 36
        if lbl == "Pictures":
            out.append(f'<rect x="{x0+8}" y="{yy-20}" width="164" height="32" rx="6" fill="{t["wedge"] if t is THEMES["dark"] else "#dcdce0"}"/>')
        out.append(icon("folder", x0 + 26, yy - 4, 16, t["fg2"]))
        out.append(text(x0 + 44, yy + 1, lbl, 13, 500, t["fg"], "start"))
    names = ["beach.jpg", "holiday.heic", "garden.png", "scan 01.tiff", "sunset.webp", "dog.avif",
             "map.png", "kids.jpg", "logo.svg", "boat.heic", "snow.jpg", "city.png"]
    for i, n in enumerate(names):
        cx = x0 + 240 + (i % 4) * 130; cy = y0 + 110 + (i // 4) * 140
        op = 0.35 if n == "holiday.heic" else 1
        out.append(f'<g opacity="{op}">' + thumb(t, cx, cy, 72, 56) + text(cx, cy + 50, n, 12, 500, t["fg"]) + "</g>")
    # the ring, on top, under the pointer
    ring = (surface(t) + slot_wedges(t, "images", IMG_ALL)
            + hub(t, drag_hub(t), fill=t["accent_tint"], stroke=t["accent"])
            + corner_buttons(t) + hint_pill(t, [(["Esc"], "Cancel")]))
    out.append(f'<g transform="translate({dx},{dy})">{ring}</g>')
    # Design annotation, NOT product UI: dashed outline, "Annotation" tag, leader line.
    ann = "#9141ac" if t is THEMES["light"] else "#dc8add"
    out.append(f'<rect x="{FW-196}" y="40" width="176" height="62" rx="4" fill="none" stroke="{ann}" '
               f'stroke-width="1.5" stroke-dasharray="5 4"/>'
               f'<rect x="{FW-196}" y="24" width="84" height="20" rx="4" fill="{ann}"/>'
               + text(FW - 154, 38, "Annotation", 11, 700, "#ffffff" if t is THEMES["light"] else "#1d1d20")
               + text(FW - 108, 66, "User is holding a file", 12, 600, t["fg"])
               + text(FW - 108, 84, "and presses Super+Alt+C", 12, 600, t["fg"])
               + f'<path d="M{FW-196},{90} C{FW-200},{130} {px_c+140},{py_c-180} {px_c+128},{py_c-158}" fill="none" '
                 f'stroke="{ann}" stroke-width="1.5" stroke-dasharray="5 4"/>')
    out.append("</svg>")
    return "".join(out)


def s_long_name(t):
    # 60+ character name: middle-ellipsised, extension and last 12 characters kept (SPEC 7.2)
    inner = (f'<circle cx="{CX}" cy="{CY-16}" r="20" fill="{t["success_bg"]}"/>'
             + icon("check", CX, CY - 16, 22, t["success"], 2)
             + text(CX, CY + 20, "Converted", 15, 700, t["fg"]))
    ring_txt = (text(CX, CY - 112, "2026 Annual Bu…Draft v3.jpg", 15, 700, t["fg"])
                + text(CX, CY - 92, "Saved in Downloads · 1.1 MB", 12, 500, t["fg2"]))
    body = (surface(t) + hub(t, inner) + ring_txt
            + button(CX - 64, CY + 120, 120, "Show in Files", t)
            + button(CX + 64, CY + 120, 104, "Open", t, suggested=True)
            + corner_buttons(t)
            + hint_pill(t, [(["↵"], "Open"), (["Esc"], "Close")]))
    return frame(t, body, "Done, long file name middle-ellipsised")


def s_large_error(t):
    # Large Text (1.25x): the whole ring scales, the error body wraps to 4 lines
    FW, FH = 700, 760
    inner = (f'<circle cx="{CX}" cy="{CY-16}" r="20" fill="{t["error_bg"]}"/>'
             + f'<circle cx="{CX}" cy="{CY-16}" r="11" fill="none" stroke="{t["error"]}" stroke-width="2"/>'
             + icon("error", CX, CY - 16, 22, t["error"], 2.2)
             + text(CX, CY + 20, "Couldn’t convert", 14, 700, t["fg"]))
    ring_txt = (text(CX, CY - 160, "Protected with a password", 14, 700, t["fg"])
                + text(CX, CY - 141, "Remove the password from", 12, 500, t["fg2"])
                + text(CX, CY - 125, "Q4 Board Report – Final.docx", 12, 500, t["fg2"])
                + text(CX, CY - 109, "in your word processor, then", 12, 500, t["fg2"])
                + text(CX, CY - 93, "try again.", 12, 500, t["fg2"]))
    ring = (surface(t) + hub(t, inner) + ring_txt
            + button(CX - 70, CY + 120, 100, "Details", t)
            + button(CX + 66, CY + 120, 128, "Choose File…", t, suggested=True)
            + corner_buttons(t) + hint_pill(t, [(["Esc"], "Close")]))
    s = 1.25
    out = (f'<svg xmlns="http://www.w3.org/2000/svg" width="{FW}" height="{FH}" viewBox="0 0 {FW} {FH}" role="img" '
           f'aria-label="Error at Large Text"><title>Error at Large Text (1.25x)</title>'
           + backdrop(t).replace(f'width="{W}" height="{H}"', f'width="{FW}" height="{FH}"')
           + f'<g transform="translate({FW/2},{360}) scale({s}) translate({-CX},{-CY})">{ring}</g></svg>')
    return out


def s_notch(t):
    # A PNG input: PNG keeps its slot at 3 o'clock as an empty notch; everything else stays put.
    inner = (thumb(t, CX, CY - 22)
             + text(CX, CY + 14, "logo.png", 14, 700, t["fg"])
             + text(CX, CY + 31, "PNG · 860 KB", 12, 500, t["fg2"]))
    body = (surface(t) + slot_wedges(t, "images", IMG_ALL - {"PNG"}, active="PDF") + hub(t, inner))
    return frame(t, body, "Menu: PNG input, its own format left as an empty notch at 3 o'clock")


def s_audio(t):
    # MP3 input: 12 o'clock is its own notch; uneven 45-90 degree sectors, hover on Opus (the 45 degree one).
    inner = (icon("audio", CX, CY - 22, 30, t["accent_text"], 1.5)
             + text(CX, CY + 14, "interview.mp3", 14, 700, t["fg"])
             + text(CX, CY + 31, "MP3 · 6.1 MB", 12, 500, t["fg2"]))
    body = (surface(t) + slot_wedges(t, "audio", {"Opus", "M4A", "FLAC", "WAV"}, active="Opus") + hub(t, inner))
    return frame(t, body, "Menu: MP3 input, own slot at 12 o'clock left as a notch, Opus under pointer")


def s_markdown(t):
    # Markdown input: its own slot at 3 o'clock is a notch; HTML (45 degree sector) under pointer.
    inner = (icon("md", CX, CY - 22, 30, t["accent_text"], 1.5)
             + text(CX, CY + 14, "README.md", 14, 700, t["fg"])
             + text(CX, CY + 31, "Markdown · 12 KB", 12, 500, t["fg2"]))
    body = (surface(t) + slot_wedges(t, "documents", {"DOCX", "HTML", "PDF", "ODT"}, active="HTML") + hub(t, inner))
    return frame(t, body, "Menu: Markdown input, own slot at 3 o'clock left as a notch, HTML under pointer")


STATES = [
    ("01-idle", s_idle), ("02-drag-over", s_drag), ("03-menu-image", s_menu_image),
    ("04-menu-keyboard", s_menu_doc_kb), ("05-converting", s_converting),
    ("06-success", s_success), ("07-error", s_error), ("08-preferences", s_prefs), ("09-drag-and-summon", s_summon),
    ("10-long-name", s_long_name), ("11-large-text-error", s_large_error),
    ("12-own-format-notch", s_notch),
    ("13-audio-mp3", s_audio), ("14-markdown", s_markdown),
]

if __name__ == "__main__":
    for name, fn in STATES:
        for theme, t in THEMES.items():
            p = OUT / f"{name}-{theme}.svg"
            p.write_text(fn(t))
            print(p.relative_to(OUT.parent.parent.parent))
