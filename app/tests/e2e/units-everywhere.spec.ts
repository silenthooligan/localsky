import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { PAGES, open } from "./fixtures/pages";
import { atRest, drawn } from "./fixtures/settled";

// Who chose metric reads metric on every page, and who chose imperial reads
// imperial: in the readings, in the reasons and in the record. The choice is
// the device's own, so the household's (imperial in the demo) must not show
// through. Everything a page holds behind an arrow is opened first.
//
// A new page belongs in fixtures/pages.ts and is held to it.

test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });

// Settings, Units offers both systems, and /parts shows samples.
const BOTH = ["/settings?section=units", "/parts"];
// The map's own scale and credits, and the variables a script can use, which
// have one unit each.
const NOT_OURS = ".leaflet-container, .rhai-help__vars, code, pre, textarea";

const READERS = [
  {
    name: "metric",
    cookie: "d1111110",
    stored: {
      units_system: "metric", units_temp: "c", units_rain: "mm", units_wind: "kph",
      units_pressure: "hpa", units_distance: "km", units_area: "sqm",
    },
    // Signs that stand for nothing else, wherever they are.
    foreign: /\b(mph|inHg|sq ft|gpm|gal\/min|in\/hr?|kft|inch(es)?|miles?|feet|gallons?|Fahrenheit)\b|°F/,
    // Signs that are a word or a quote elsewhere, so only behind a number.
    // "3 in the last week" counts something.
    behind: /(^|[^\w"])-?\d+(\.\d+)?( ?(ft|mi|gal)(?!\w)| ?in(?!\w)(?! (the|this|a|one|\d+ min)\b)|"(?!\w))/,
  },
  {
    name: "imperial",
    cookie: "d0000000",
    stored: {
      units_system: "imperial", units_temp: "f", units_rain: "in", units_wind: "mph",
      units_pressure: "inhg", units_distance: "mi", units_area: "sqft",
    },
    foreign: /\b(mm|cm|km|km\/h|kph|hPa|L\/min|mm\/hr?|millimeters?|kilometers?|lit(er|re)s?|Celsius)\b|°C|(^|[^/])m²/,
    behind: /(^|\W)-?\d+(\.\d+)? ?(mm|cm|km|L)(?!\w)/,
  },
];

/** The lines a visitor can read, with every explanation open. */
async function lines(page: Page): Promise<string[]> {
  await page.evaluate(() => {
    for (const part of document.querySelectorAll("details")) part.open = true;
  });
  await drawn(page);
  await atRest(page);
  return page.evaluate((notOurs) => {
    document.querySelectorAll<HTMLElement>(notOurs).forEach((part) => { part.style.display = "none"; });
    // A value and its unit may stand in two boxes of one line: read what
    // belongs together as one text.
    return document.body.innerText.split("\n").map((line) => line.replace(/\s+/g, " ").trim()).filter(Boolean);
  }, NOT_OURS);
}

for (const reader of READERS) test(`who chose ${reader.name} finds no other unit on any page`, async ({ context, baseURL }) => {
  test.setTimeout(300_000);
  await context.addCookies([{ name: "localsky_units", value: reader.cookie, url: baseURL! }]);
  await context.addInitScript((stored) => {
    for (const [key, value] of Object.entries(stored)) localStorage.setItem(key, value);
  }, reader.stored);
  const queue = PAGES.filter((path) => !BOTH.includes(path));
  let read = 0;
  const walk = async () => {
    for (let path = queue.shift(); path; path = queue.shift()) {
      const page = await context.newPage();
      await open(page, path, baseURL!);
      const text = await lines(page);
      read += text.length;
      const wrong = text.filter((line) => reader.foreign.test(line) || reader.behind.test(line));
      expect.soft([...new Set(wrong)], `${path} for a ${reader.name} reader`).toEqual([]);
      await page.close();
    }
  };
  // Four at a time, as in every-page.spec.ts: each page keeps a live stream.
  await Promise.all(Array.from({ length: 4 }, walk));
  expect(read, "lines read").toBeGreaterThan(1000);
});

// A device that chose metric before the cookie existed: the server cannot know
// yet and draws the household's units, and the page changes over as soon as it
// runs. Whatever reads its units only once stays behind here.
test("who chose metric before the server could know finds no other unit either", async ({ browser, baseURL }) => {
  test.setTimeout(300_000);
  const reader = READERS[0];
  const queue = PAGES.filter((path) => !BOTH.includes(path));
  let changedOver = 0;
  const walk = async () => {
    const visitor = await browser.newContext({ baseURL, serviceWorkers: "block", reducedMotion: "reduce" });
    await visitor.addInitScript((stored) => {
      for (const [key, value] of Object.entries(stored)) localStorage.setItem(key, value);
    }, reader.stored);
    for (let path = queue.shift(); path; path = queue.shift()) {
      // Each page is a first visit: the one before left the cookie behind.
      await visitor.clearCookies();
      const page = await visitor.newPage();
      await open(page, path, baseURL!);
      const text = await lines(page);
      const cookie = (await visitor.cookies()).find((one) => one.name === "localsky_units");
      if (cookie?.value === reader.cookie) changedOver += 1;
      const wrong = text.filter((line) => reader.foreign.test(line) || reader.behind.test(line));
      expect.soft([...new Set(wrong)], `${path} on the first visit of a ${reader.name} reader`).toEqual([]);
      await page.close();
    }
    await visitor.close();
  };
  await Promise.all(Array.from({ length: 4 }, walk));
  expect(changedOver, "pages that took the stored choice").toBeGreaterThan(20);
});

// The walks above find a unit that is wrong. This one makes sure there are
// units to find: the same readings, in the units of whoever looks.
test("the same page speaks both systems", async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  const seen: Record<string, string> = {};
  for (const reader of READERS) {
    const context = await browser.newContext({ baseURL, serviceWorkers: "block", reducedMotion: "reduce" });
    await context.addCookies([{ name: "localsky_units", value: reader.cookie, url: baseURL! }]);
    await context.addInitScript((stored) => {
      for (const [key, value] of Object.entries(stored)) localStorage.setItem(key, value);
    }, reader.stored);
    const page = await context.newPage();
    for (const path of ["/", "/irrigation", "/history"]) {
      await open(page, path, baseURL!);
      seen[reader.name] = `${seen[reader.name] ?? ""} ${(await lines(page)).join(" ")}`;
    }
    await context.close();
  }
  for (const unit of ["km/h", "mm", "hPa"]) {
    expect(seen.metric, `the metric reader sees ${unit}`).toContain(unit);
    expect(seen.imperial, `the imperial reader sees no ${unit}`).not.toMatch(new RegExp(`\\b${unit}\\b`));
  }
  for (const unit of ["mph", "inHg"]) {
    expect(seen.imperial, `the imperial reader sees ${unit}`).toContain(unit);
    expect(seen.metric, `the metric reader sees no ${unit}`).not.toContain(unit);
  }
});
