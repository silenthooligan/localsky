import { devices, expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { PAGES, open } from "./fixtures/pages";
import { animationsOver } from "./fixtures/settled";
import { foreignType } from "./fixtures/theme";

// What holds on every page, on a phone and on a desktop:
//
// 1. One title, no skipped heading level, nothing axe finds, and a browser tab
//    that names the page first.
// 2. Every button is tall enough for a finger where fingers are used.
// 3. Nothing moves once it is on the screen, however late the data and the
//    fonts come: both are held back, so a fast machine cannot hide a jump.
// 4. No request to LocalSky fails and nothing is written to the console as an
//    error.
// 5. Every button and form field is in the app's typeface, not the browser's.
// 6. A sheet lies over the window, however long the page under it is, and so
//    does a question that a sheet asks.
// 7. A page scrolls under the bars of a phone, with its help open too.
//
// A new page belongs in fixtures/pages.ts and is held to all of it.

test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });

// No route, and a route to a zone and to a setup step that are not there.
const NOWHERE = ["/no-such-page", "/zones/no_such_zone", "/setup/no-such-step"];
const ALL = [...new Set([...PAGES, ...NOWHERE])];
const FINGER = 44;
/** The sum a page may shift, in shares of the window: a line of text on a phone. */
const SHIFT = 0.03;
/** How long an answer is held back. Notifications stops waiting after 1500 ms. */
const LATE = 400;

const watchShifts = () => {
  const w = window as any;
  w.__shifts = [];
  new PerformanceObserver((list) => {
    for (const e of list.getEntries() as any[]) {
      if (e.hadRecentInput) continue;
      w.__shifts.push([e.value, (e.sources ?? []).slice(0, 3).map((s: any) =>
        `${s.node?.className?.toString?.().slice(0, 60) || s.node?.nodeName} ${Math.round(s.previousRect.top)}->${Math.round(s.currentRect.top)}`)]);
    }
  }).observe({ type: "layout-shift", buffered: true });
};

const look = (page: Page, finger: number) => page.evaluate((finger) => {
  const shown = (e: Element) => {
    const r = e.getBoundingClientRect(), s = getComputedStyle(e);
    return r.width > 1 && r.height > 1 && s.visibility !== "hidden" && +s.opacity > 0.05;
  };
  // A switch reaches further than it is drawn (`::before`).
  const reach = (e: Element) => Math.max(
    e.getBoundingClientRect().height, parseFloat(getComputedStyle(e, "::before").height) || 0);
  const name = (e: Element) =>
    `${e.getAttribute("aria-label") || e.textContent!.trim().slice(0, 30)} (${e.className.toString().slice(0, 50)})`;
  return {
    tab: document.title,
    // One for a screen reader alone counts too.
    titles: [...document.querySelectorAll("h1")].filter((h) => h.checkVisibility({ visibilityProperty: true }))
      .map((h) => h.textContent!.trim()),
    low: finger ? [...document.querySelectorAll("button, select, summary, .btn, .ui-empty__cta")]
      // The map draws its own controls.
      .filter((e) => shown(e) && !e.closest(".leaflet-container") && reach(e) < finger - 0.5)
      .map((e) => `${Math.round(reach(e))} px ${name(e)}`) : [],
    shifts: (window as any).__shifts as [number, string[]][],
  };
}, finger);

/** Holds back every font and every answer but the live stream; resolves once the
 *  page asks no more. */
const holdBack = async (page: Page) => {
  let waiting = 0, last = Date.now();
  await page.route(/\/api\/|\/fonts\/.*\.woff2/, async (route) => {
    if (route.request().resourceType() === "eventsource") return route.fallback();
    waiting += 1;
    await new Promise((done) => setTimeout(done, LATE));
    waiting -= 1;
    last = Date.now();
    await route.fallback().catch(() => {});
  });
  return () => expect.poll(() => waiting === 0 && Date.now() - last > LATE * 2).toBe(true);
};

const phone = devices["Pixel 7"];
for (const screen of [
  { name: "phone", finger: FINGER, use: { viewport: { width: 390, height: 844 }, userAgent: phone.userAgent, hasTouch: true, isMobile: true } },
  { name: "desktop", finger: 0, use: { viewport: { width: 1440, height: 900 } } },
]) test.describe(screen.name, () => {
  test.use(screen.use);

  test("every page is titled, reachable, still and quiet", async ({ context, baseURL }) => {
    test.setTimeout(240_000);
    await context.addInitScript(watchShifts);
    const queue = [...ALL];
    const walk = async () => {
      for (let path = queue.shift(); path; path = queue.shift()) {
        const page = await context.newPage();
        const settled = await holdBack(page);
        const wrong: string[] = [];
        // The fixture keeps every other host away, which the console tells too.
        page.on("console", (m) => {
          if (m.type() === "error" && !/^https?:/.test(m.location().url.replace(baseURL!, ""))) wrong.push(m.text().slice(0, 200));
        });
        page.on("pageerror", (e) => wrong.push(String(e).slice(0, 200)));
        page.on("response", (r) => {
          if (r.status() >= 400 && r.url().startsWith(baseURL!)) wrong.push(`${r.status()} ${r.url()}`);
        });
        await open(page, path, baseURL!);
        await settled();
        const seen = await look(page, screen.finger);
        const axe = await new AxeBuilder({ page }).exclude(".leaflet-container").analyze();
        const at = `${path} on a ${screen.name}`;
        expect.soft(seen.tab, `${at}: the tab`).toMatch(/^\S.* · LocalSky$/);
        expect.soft(seen.titles, `${at}: titles`).toHaveLength(1);
        expect.soft(seen.low, `${at}: too low for a finger`).toEqual([]);
        expect.soft(await foreignType(page), `${at}: in a typeface of the browser`).toEqual([]);
        const moved = seen.shifts.reduce((sum, [value]) => sum + value, 0);
        expect.soft(moved, `${at} moved: ${JSON.stringify(seen.shifts)}`).toBeLessThan(SHIFT);
        expect.soft(axe.violations.map((v) => `${v.id}: ${v.nodes.slice(0, 3).map((n) => n.target.join(" ")).join(", ")}`), `${at}: axe`).toEqual([]);
        // The browser reports the page that is not there by itself.
        if (!NOWHERE.includes(path)) expect.soft(wrong, `${at}: errors`).toEqual([]);
        else expect.soft(seen.titles, at).toEqual(["Page not found"]);
        await page.close();
      }
    };
    // A browser opens six connections to one server, and each page keeps one
    // for its live stream: four pages at a time leave two for the answers.
    await Promise.all(Array.from({ length: 4 }, walk));
  });
});

// A page comes in with a short movement. Holding its last frame would keep the
// page the frame of every sheet in it: the sheet then opens somewhere down the
// page. Reduced motion has no such movement, so it cannot show this.
for (const screen of [
  { name: "phone", viewport: { width: 390, height: 844 } },
  { name: "desktop", viewport: { width: 1280, height: 720 } },
]) test.describe(`with motion, ${screen.name}`, () => {
  test.use({ contextOptions: { reducedMotion: "no-preference" }, viewport: screen.viewport });

  test("a sheet lies over the window on every page", async ({ context, baseURL }) => {
    test.setTimeout(120_000);
    const queue = [...PAGES];
    let sheets = 0, asked = 0;
    const walk = async () => {
      for (let path = queue.shift(); path; path = queue.shift()) {
        const page = await context.newPage();
        await open(page, path, baseURL!);
        await animationsOver(page);
        await page.addStyleTag({ content: ".sheet, .sheet * { transition: none !important; }" });
        const seen = await page.evaluate(() => [...document.querySelectorAll(".sheet")]
          .flatMap((e) => {
            // The sheets that this one is asked from are open under it.
            const open = [e];
            for (let up = e.parentElement!.closest(".sheet"); up; up = up.parentElement!.closest(".sheet")) open.push(up);
            // Help that was left open in the panel does not hold its sheet down.
            const help = [...(e.closest(".panel") ?? e).querySelectorAll<HTMLDetailsElement>(".help-hint")];
            const show = (on: boolean) => {
              for (const sheet of open) sheet.classList.toggle("sheet--open", on);
              for (const hint of help) hint.open = on;
            };
            show(true);
            // A pane that a phone leaves out has nothing to press.
            if (!e.parentElement!.checkVisibility()) return show(false), [];
            const { left, top, width, height } = e.getBoundingClientRect();
            const wrong = left || top || width !== document.documentElement.clientWidth || height !== innerHeight
              ? [`lies at ${[left, top, width, height].map(Math.round)}`] : [];
            // Where the bars of a phone are, a finger meets the sheet.
            for (const [bar, y] of [["app", 90], ["tab", innerHeight - 20]] as const) {
              const met = document.elementFromPoint(innerWidth / 2, y);
              if (!e.contains(met)) wrong.push(`under the ${bar} bar: ${met?.className}`);
            }
            show(false);
            return [{ asked: open.length > 1, wrong: wrong.length ? `${e.querySelector(".sheet__title")!.textContent} ${wrong.join(", ")}` : "" }];
          }));
        sheets += seen.length;
        asked += seen.filter((sheet) => sheet.asked).length;
        expect.soft(seen.map((sheet) => sheet.wrong).filter(Boolean), path).toEqual([]);
        await page.close();
      }
    };
    await Promise.all(Array.from({ length: 4 }, walk));
    expect(sheets, "sheets looked at").toBeGreaterThan(PAGES.length);
    expect(asked, "of them, asked by a sheet").toBeGreaterThan(0);
  });
});

// What a page raises over its own panels (a panel whose help is open, the help
// itself, a chart's readout, the save bar) stays under the bars.
test("a page scrolls under a phone's bars, with its help open", async ({ context, baseURL }) => {
  test.setTimeout(120_000);
  // Setup and sign-in have no bars.
  const queue = PAGES.filter((path) => !/^\/(setup|login)/.test(path));
  let helps = 0;
  const walk = async () => {
    for (let path = queue.shift(); path; path = queue.shift()) {
      const page = await context.newPage();
      await page.setViewportSize({ width: 390, height: 844 });
      await open(page, path, baseURL!);
      const seen = await page.evaluate(() => {
        const help = [...document.querySelectorAll<HTMLDetailsElement>(".help-hint")].filter((h) => h.checkVisibility());
        for (const hint of help) hint.open = true;
        const bars = [".mobile-app-bar", ".mobile-tab-bar"].flatMap((bar) => document.querySelector(bar) ?? []);
        const over = new Set<string>();
        const end = document.documentElement.scrollHeight - innerHeight;
        // In steps shorter than a bar, so nothing passes one unseen.
        for (let y = 0; y <= end + 40 && y < 30_000; y += 40) {
          scrollTo({ top: y, behavior: "instant" });
          for (const bar of bars) {
            const { top, height } = bar.getBoundingClientRect();
            for (const x of [12, 100, 195, 290, 378]) {
              const met = document.elementFromPoint(x, top + height / 2);
              if (!met?.closest(".mobile-app-bar, .mobile-tab-bar, .page-header")) {
                over.add(`${met?.className || met?.nodeName} over ${bar.className}`);
              }
            }
          }
        }
        return { help: help.length, bars: bars.length, over: [...over] };
      });
      helps += seen.help;
      expect.soft(seen.over, path).toEqual([]);
      expect.soft(seen.bars, `${path}: bars`).toBe(2);
      await page.close();
    }
  };
  await Promise.all(Array.from({ length: 4 }, walk));
  expect(helps, "help texts opened").toBeGreaterThan(10);
});

// One rule such as `:has(> .x) ~ *` is enough to break this: the browser then
// styles every element again whenever a number changes, on every page.
test("a small change does not restyle the whole page", async ({ browser, page, baseURL }) => {
  test.setTimeout(90_000);
  // A late answer draws its own rows, which is no small change.
  const settled = await holdBack(page);
  for (const path of ["/", "/irrigation", "/zones", "/settings/devices"]) {
    await open(page, path, baseURL!);
    await settled();
    await browser.startTracing(page, { categories: ["devtools.timeline"] });
    const all = await page.evaluate(() => {
      for (const at of [...document.querySelectorAll("#main-content :is(section, ul, div)")].slice(0, 40)) {
        const small = at.appendChild(document.createElement("i"));
        void getComputedStyle(small).color;
        small.remove();
        void getComputedStyle(at).color;
      }
      return document.querySelectorAll("*").length;
    });
    const trace = JSON.parse((await browser.stopTracing()).toString()).traceEvents as any[];
    const restyled = trace.filter((e) => e.name === "UpdateLayoutTree").map((e) => e.args.elementCount);
    expect(restyled.length, path).toBeGreaterThan(10);
    expect(Math.max(...restyled), `${path}: the browser counts`).toBeGreaterThan(0);
    expect.soft(Math.max(...restyled), `${path}: of ${all} elements`).toBeLessThan(all / 3);
  }
});

test("the narrowest phone has room for the bar's controls", async ({ page, baseURL }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await open(page, "/history", baseURL!);
  const [brand, tools] = await Promise.all(
    [".mobile-app-bar .header-brand", ".page-header"].map((s) => page.locator(s).boundingBox()));
  expect(brand!.x + brand!.width).toBeLessThanOrEqual(tools!.x);
  expect(tools!.x + tools!.width).toBeLessThanOrEqual(320);
});
