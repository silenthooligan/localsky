// Renders the icons that have to be PNG from the pictures build_logo.py wrote:
//   node docs/assets/brand/render_png.cjs [folder of node_modules with Playwright]
const fs = require('fs');
const path = require('path');

const repo = path.resolve(__dirname, '../../..');
const modules = process.argv[2] || path.join(repo, 'app/tests/e2e/node_modules');
const { chromium } = require(path.join(modules, '@playwright/test'));

// source, target, width, height, height of the picture in it
const ICONS = [
  ['app/public/favicon.svg', 'app/public/icons/icon-192.png', 192, 192],
  ['app/public/favicon.svg', 'app/public/icons/icon-512.png', 512, 512],
  ['app/public/icons/maskable-source.svg', 'app/public/icons/maskable-512.png', 512, 512],
  ['app/public/apple-touch-icon.svg', 'app/public/icons/apple-touch-180.png', 180, 180],
  ['app/public/icons/notification-badge.svg', 'app/public/icons/notification-badge-96.png', 96, 96],
  // For the brand folder of localsky-ha and the app folder of localsky-apps.
  ['app/public/brand-mark.svg', 'docs/assets/brand/home-assistant/icon.png', 256, 256],
  ['app/public/brand-mark.svg', 'docs/assets/brand/home-assistant/icon@2x.png', 512, 512],
  ['app/public/brand-mark.svg', 'docs/assets/brand/home-assistant/logo.png', 250, 100],
];

(async () => {
  const browser = await chromium.launch();
  const page = await browser.newPage();
  for (const [from, to, width, height] of ICONS) {
    const svg = fs.readFileSync(path.join(repo, from)).toString('base64');
    await page.setViewportSize({ width, height });
    await page.setContent(`<body style="margin:0;display:grid;place-items:center;height:${height}px">`
      + `<img src="data:image/svg+xml;base64,${svg}" style="height:${height}px;width:${height}px">`);
    await page.locator('img').evaluate((image) => image.decode());
    fs.mkdirSync(path.dirname(path.join(repo, to)), { recursive: true });
    await page.screenshot({ path: path.join(repo, to), omitBackground: true });
    console.log(to, width, height);
  }
  await browser.close();
})().catch((error) => { console.error(error); process.exit(1); });
