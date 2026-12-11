// Render every SVG mockup to PNG at 1x and 2x with headless Chromium.
// Run: node docs/design/tools/rasterize.js
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

// Guard: mockups must stay truecolour (PNG colour type 2 RGB or 6 RGBA).
// Palette quantising once erased the faint wedge fills, gaps and notches.
// Run this after any optimiser too: node rasterize.js --check
function assertTruecolour(file) {
  const b = fs.readFileSync(file);
  const colourType = b[25]; // IHDR: 8 signature + 8 chunk header + 9 bytes in
  if (colourType !== 2 && colourType !== 6) {
    throw new Error(`${file}: PNG colour type ${colourType}, expected truecolour (2 or 6). Do not quantise mockups.`);
  }
}

const dir = path.resolve(__dirname, '..', 'mockups');

if (process.argv.includes('--check')) {
  for (const sub of ['png-1x', 'png-2x', '.']) {
    const d = path.join(dir, sub);
    for (const f of fs.readdirSync(d).filter((n) => n.endsWith('.png'))) assertTruecolour(path.join(d, f));
  }
  console.log('All mockup PNGs are truecolour.');
  process.exit(0);
}

(async () => {
  const browser = await chromium.launch();
  for (const scale of [1, 2]) {
    const outDir = path.join(dir, `png-${scale}x`);
    fs.mkdirSync(outDir, { recursive: true });
    const page = await browser.newPage({ deviceScaleFactor: scale });
    for (const f of fs.readdirSync(dir).filter((n) => n.endsWith('.svg')).sort()) {
      const svg = fs.readFileSync(path.join(dir, f), 'utf8');
      const m = svg.match(/width="(\d+)" height="(\d+)"/);
      const [w, h] = [Number(m[1]), Number(m[2])];
      await page.setViewportSize({ width: w, height: h });
      await page.setContent(`<html><body style="margin:0">${svg}</body></html>`);
      const out = path.join(outDir, f.replace('.svg', '.png'));
      await page.screenshot({ path: out, clip: { x: 0, y: 0, width: w, height: h } });
      assertTruecolour(out);
    }
    await page.close();
  }
  await browser.close();
})();
