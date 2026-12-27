/* Take the guide's pictures of the app, so a release can retake them all.

   node guide-pictures.cjs <node_modules> <base url> [<out dir>] [<fresh install url>]

   <base url>           a demo-mode installation: its yard is made up
   <out dir>            docs/src/img when left out
   <fresh install url>  an installation without a configuration, for the setup
                        pictures. The script fills in the wizard's draft there
                        and never finishes it.

   Every picture is light, still and in English with New York time. A file over
   350 KB, or 3 MB in all, fails the run. */
const fs = require('node:fs');
const path = require('node:path');
const zlib = require('node:zlib');

const [,, modules, base, outArg, fresh] = process.argv;
if (!modules || !base) {
  console.error('usage: guide-pictures.cjs <node_modules> <base url> [<out dir>] [<fresh install url>]');
  process.exit(2);
}
const { chromium } = require(path.join(path.resolve(modules), '@playwright/test'));
const out = path.resolve(outArg || path.join(__dirname, '../../docs/src/img'));

const DESKTOP = { viewport: { width: 1200, height: 760 }, deviceScaleFactor: 1 };
// Narrow enough that the map panel is wide: beside the readings it is a tall column.
const WIDE_MAP = { ...DESKTOP, viewport: { width: 900, height: 760 } };
// The app looks for its service worker before it offers to connect a device.
const WITH_WORKER = { ...DESKTOP, serviceWorkers: 'allow' };
const PHONE = { viewport: { width: 390, height: 780 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true };
const FILE_LIMIT = 350 * 1024;
const ALL_LIMIT = 3 * 1024 * 1024;
const WAIT = 45_000;

// `ready` is something only the loaded page shows.
const PICTURES = [
  { name: 'weather', at: '/', ready: '.weather-grid', map: true },
  { name: 'irrigation', at: '/irrigation', ready: '.quick-run-entry' },
  { name: 'irrigation-phone', at: '/irrigation', ready: '.quick-run-entry', shape: PHONE },
  { name: 'week', at: '/week', ready: '.wk-list > *' },
  { name: 'decisions', at: '/irrigation/decisions', ready: '.watering-decisions' },
  { name: 'zones', at: '/zones', ready: '.zone-card' },
  { name: 'zone-detail', at: firstZone, ready: 'main h1' },
  { name: 'history', at: '/history', ready: '.hist-columns' },
  { name: 'rule-lab', at: '/rules', ready: '.rulelab-conditions' },
  { name: 'devices', at: '/settings?section=devices', ready: '.settings-shell.has-detail' },
  { name: 'restrictions', at: '/settings?section=restrictions', ready: '.settings-shell.has-detail' },
  { name: 'notifications', at: '/settings?section=notifications', ready: '.settings-shell.has-detail', shape: WITH_WORKER },
  { name: 'radar', at: '/', ready: '.radar-panel', map: true, only: '.radar-panel', shape: WIDE_MAP },
];

/** The address of the zone that /zones lists first. */
async function firstZone(page) {
  const answer = await page.request.get(new URL('/api/v1/irrigation/snapshot', base).href, { timeout: WAIT });
  if (!answer.ok()) throw new Error(`the zones did not load (HTTP ${answer.status()})`);
  const zone = (await answer.json()).zones[0];
  if (!zone) throw new Error('this installation has no zone');
  return `/zones/${zone.slug}`;
}

async function newPage(browser, shape) {
  const context = await browser.newContext({
    serviceWorkers: 'block', ...shape, colorScheme: 'light', reducedMotion: 'reduce',
    locale: 'en-US', timezoneId: 'America/New_York',
  });
  await context.addInitScript(() => {
    localStorage.setItem('theme', 'light');
    localStorage.setItem('style', 'field');
    localStorage.setItem('nerd_mode', '0');
    // A headless browser says notifications are blocked; a new one has not been asked.
    Object.defineProperty(Notification, 'permission', { get: () => 'default' });
  });
  const page = await context.newPage();
  // The requests under way, without the live stream, which never ends.
  page.asked = new Set();
  page.on('request', r => { if (r.resourceType() !== 'eventsource') page.asked.add(r); });
  for (const end of ['requestfinished', 'requestfailed']) page.on(end, r => page.asked.delete(r));
  return page;
}

/** Attached handlers, own fonts, no placeholder, no answer missing, a height that holds. */
async function settled(page) {
  await page.waitForFunction(() => document.documentElement.dataset.hydrated === 'true', null, { timeout: WAIT });
  await page.evaluate(() => document.fonts.ready);
  const until = Date.now() + WAIT;
  let last = '';
  for (let still = 0; still < 6;) {
    if (Date.now() > until) throw new Error(`still loading: ${[...page.asked].map(r => r.url()).slice(0, 3).join(', ') || last}`);
    const now = await page.evaluate(() => {
      const waiting = [...document.querySelectorAll('[class*="skeleton"], [aria-busy="true"]')]
        .filter(e => e.checkVisibility()).length + (/\b(?:Loading|Checking)\b[^\n]*…/.test(document.body.innerText) ? 1 : 0);
      return `${waiting} placeholders, height ${document.documentElement.scrollHeight}`;
    });
    // A map asks for its next frames for as long as it plays; its own check follows.
    const quiet = [...page.asked].every(r => r.resourceType() === 'image');
    still = quiet && now === last && now.startsWith('0 ') ? still + 1 : 0;
    last = now;
    await page.waitForTimeout(100);
  }
}

/** Every tile of the base map is there and has faded in, and so has the rain. */
async function mapDrawn(page) {
  await page.waitForFunction(() => {
    const drawn = image => image.complete && image.naturalWidth > 0 && getComputedStyle(image).opacity === '1';
    const ground = [...document.querySelectorAll('#radar-map .radar-basemap img.leaflet-tile')];
    const rain = [...document.querySelectorAll('#radar-map .leaflet-layer.radar-frame')]
      .filter(layer => parseFloat(layer.style.opacity || '1') > 0)
      .flatMap(layer => [...layer.querySelectorAll('img.leaflet-tile')]);
    return ground.length > 0 && ground.every(drawn) && rain.length > 0 && rain.every(i => i.complete);
  }, null, { timeout: WAIT, polling: 200 });
}

/** The same picture in 256 colors: a map is a photo to PNG, and too big without this. */
async function fewerColors(page, image) {
  const { width, height, colors, dots } = await page.evaluate(async data => {
    const bitmap = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
    const { width, height } = bitmap;
    const pen = new OffscreenCanvas(width, height).getContext('2d');
    pen.drawImage(bitmap, 0, 0);
    const rgba = pen.getImageData(0, 0, width, height).data;
    // How often each color occurs, at 5 bits a channel, with its true sum.
    const seen = new Map();
    const keyAt = i => (rgba[i] >> 3) << 10 | (rgba[i + 1] >> 3) << 5 | rgba[i + 2] >> 3;
    for (let i = 0; i < rgba.length; i += 4) {
      const key = keyAt(i);
      let c = seen.get(key);
      if (!c) seen.set(key, c = { key, n: 0, sum: [0, 0, 0] });
      c.n += 1;
      for (let k = 0; k < 3; k += 1) c.sum[k] += rgba[i + k];
    }
    for (const c of seen.values()) c.at = c.sum.map(v => v / c.n);
    // Median cut: halve the box that spreads widest until there are 256.
    const box = list => {
      const spread = [0, 1, 2].map(k => {
        const values = list.map(c => c.at[k]);
        return Math.max(...values) - Math.min(...values);
      });
      const axis = spread.indexOf(Math.max(...spread));
      const n = list.reduce((sum, c) => sum + c.n, 0);
      return { list, axis, n, weight: list.length > 1 ? spread[axis] * Math.cbrt(n) : 0 };
    };
    const boxes = [box([...seen.values()])];
    while (boxes.length < 256) {
      const widest = boxes.reduce((a, b) => (b.weight > a.weight ? b : a));
      if (!widest.weight) break;
      const list = widest.list.sort((a, b) => a.at[widest.axis] - b.at[widest.axis]);
      let cut = 0;
      for (let n = 0; cut < list.length - 1 && n < widest.n / 2; cut += 1) n += list[cut].n;
      boxes.splice(boxes.indexOf(widest), 1, box(list.slice(0, cut)), box(list.slice(cut)));
    }
    const index = new Map();
    const colors = boxes.flatMap((b, i) => {
      for (const c of b.list) index.set(c.key, i);
      return [0, 1, 2].map(k => Math.round(b.list.reduce((sum, c) => sum + c.sum[k], 0) / b.n));
    });
    const bytes = new Uint8Array(width * height);
    for (let i = 0; i < bytes.length; i += 1) bytes[i] = index.get(keyAt(i * 4));
    const dots = await new Promise(done => {
      const reader = new FileReader();
      reader.onload = () => done(reader.result.split(',')[1]);
      reader.readAsDataURL(new Blob([bytes]));
    });
    return { width, height, colors, dots };
  }, image.toString('base64'));
  const pixels = Buffer.from(dots, 'base64');
  const rows = [];
  for (let y = 0; y < height; y += 1) rows.push(Buffer.from([0]), pixels.subarray(y * width, (y + 1) * width));
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const size = Buffer.alloc(4), sum = Buffer.alloc(4);
    size.writeUInt32BE(data.length);
    sum.writeUInt32BE(zlib.crc32(body));
    return Buffer.concat([size, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 3], 8); // 8 bits a dot, by palette
  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'), chunk('IHDR', head), chunk('PLTE', Buffer.from(colors)),
    chunk('IDAT', zlib.deflateSync(Buffer.concat(rows), { level: 9 })), chunk('IEND', Buffer.alloc(0)),
  ]);
}

async function save(page, name, only) {
  // The band that says "Demo mode" is about the demo, not about the app.
  await page.addStyleTag({ content: 'html[data-demo="true"] { --mode-notices-h: 0px !important; --watering-mode-offset: 0px !important; } html[data-demo="true"]::after { display: none !important; }' });
  const file = path.join(out, `${name}.png`);
  const target = only ? page.locator(only) : page;
  const image = await target.screenshot({ animations: 'disabled', caret: 'hide' });
  fs.writeFileSync(file, image.length > FILE_LIMIT ? await fewerColors(page, image) : image);
  return file;
}

async function take(browser, picture) {
  const page = await newPage(browser, picture.shape || DESKTOP);
  try {
    const at = typeof picture.at === 'function' ? await picture.at(page) : picture.at;
    await page.goto(new URL(at, base).href, { waitUntil: 'domcontentloaded', timeout: WAIT });
    await page.locator(picture.ready).first().waitFor({ timeout: WAIT });
    await settled(page);
    if (picture.map) await mapDrawn(page);
    return await save(page, picture.name, picture.only);
  } catch (error) {
    throw new Error(`${picture.name}: ${error.message.split('\n')[0]}`);
  } finally {
    await page.context().close();
  }
}

/** Walks the wizard with a simulated controller and one made-up zone. */
async function setup(browser) {
  const page = await newPage(browser, DESKTOP);
  const files = [];
  const next = async step => {
    await page.getByRole('link', { name: 'Next', exact: true }).click({ timeout: WAIT });
    await page.waitForURL(new RegExp(`/setup/${step}`), { timeout: WAIT });
    await settled(page);
  };
  try {
    await page.goto(new URL('/setup', fresh).href, { waitUntil: 'domcontentloaded', timeout: WAIT });
    await settled(page);
    await page.getByRole('radio', { name: /^Weather and watering/ }).check();
    files.push(await save(page, 'setup-welcome'));
    await next('location');
    for (const [box, value] of [['e.g. 40.7128', '29.65'], ['e.g. -74.0060', '-82.32']]) {
      await page.getByPlaceholder(box).fill(value);
      await page.getByPlaceholder(box).blur();
    }
    await next('sources');
    await next('controllers');
    await page.getByRole('button', { name: /simulate/i }).click();
    await page.locator('.setup-shell .cond-row__name').filter({ hasText: /^simulated$/ }).waitFor();
    await next('zones');
    await page.getByRole('button', { name: /Add your first zone/ }).click();
    await page.getByPlaceholder('Back Yard').fill('Front Lawn');
    await page.getByRole('button', { name: 'Add zone', exact: true }).click();
    await page.getByText('Front Lawn').waitFor();
    await settled(page);
    files.push(await save(page, 'setup-zones'));
    for (const step of ['rules', 'sensors', 'llm', 'notifications', 'account', 'review']) await next(step);
    await page.locator('.review-table').waitFor();
    // The guide shows no coordinates, not even made-up ones.
    await page.locator('.review-table').evaluate(table => {
      const walk = document.createTreeWalker(table, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        walk.currentNode.data = walk.currentNode.data.replace(/-?\d+\.\d{4}, -?\d+\.\d{4}/, 'Your place');
      }
    });
    files.push(await save(page, 'setup-review'));
    return files;
  } catch (error) {
    throw new Error(`setup: ${error.message.split('\n')[0]}`);
  } finally {
    await page.context().close();
  }
}

(async () => {
  fs.mkdirSync(out, { recursive: true });
  const started = Date.now();
  const browser = await chromium.launch();
  let results;
  try {
    results = await Promise.allSettled([
      ...PICTURES.map(picture => take(browser, picture)),
      ...(fresh ? [setup(browser)] : []),
    ]);
  } finally {
    await browser.close();
  }
  const failures = results.filter(r => r.status === 'rejected').map(r => r.reason.message);
  let all = 0;
  for (const file of results.filter(r => r.status === 'fulfilled').flatMap(r => r.value)) {
    const size = fs.statSync(file).size;
    all += size;
    console.log(`${path.basename(file).padEnd(24)} ${String(Math.round(size / 1024)).padStart(4)} KB`);
    if (size > FILE_LIMIT) failures.push(`${path.basename(file)} is over 350 KB`);
  }
  console.log(`${Math.round(all / 1024)} KB in all, ${Math.round((Date.now() - started) / 1000)} s`);
  if (all > ALL_LIMIT) failures.push('the pictures are over 3 MB in all');
  if (failures.length) {
    console.error(failures.join('\n'));
    process.exitCode = 1;
  }
})();
