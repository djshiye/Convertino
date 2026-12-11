// Render every SVG mockup to PNG at 1x and 2x with headless Chromium.
// Run: node docs/design/tools/rasterize.js
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

const dir = path.resolve(__dirname, '..', 'mockups');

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
      await page.screenshot({ path: path.join(outDir, f.replace('.svg', '.png')), clip: { x: 0, y: 0, width: w, height: h } });
    }
    await page.close();
  }
  await browser.close();
})();
