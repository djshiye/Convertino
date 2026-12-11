# Rendering the ring states

The app can render each ring state to PNG for design review. Build with the
`screenshots` feature and point it at an output folder and a sample file:

    cargo build -p convertino --features screenshots
    CONVERTINO_SCREENSHOTS=/tmp/shots CONVERTINO_SAMPLE=~/Pictures/photo.heic \
        target/debug/convertino

It shows the ring, walks through Idle, the Ctrl+V note, Menu (pointer on the
first wedge), Menu with the keyboard, Converting, Success, Error and Drag
over, saves one PNG per state at the display's scale, then quits. Use
`ADW_DEBUG_COLOR_SCHEME=prefer-dark` for dark mode. Headless runs work under
`weston --backend=headless` with `GSK_RENDERER=cairo`.

The feature is off in release builds.
