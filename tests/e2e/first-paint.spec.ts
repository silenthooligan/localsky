import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import visualDemo from "./fixtures/visual-demo.json";
import { LIVE, live, liveFrom, startEmpty } from "./fixtures/live";
import { PAGES } from "./fixtures/pages";

// A page arrives with its readings in it, and the program takes over what the
// server drew. These hold the three things that can go wrong: the values are
// missing while the program is still downloading, the program draws something
// else than the server did, or a page that cannot be taken over stays dead.

const hydrated = (page: Page) =>
  expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");

test.describe("before the program has loaded", () => {
  test.use({ serviceWorkers: "block" });
  test.beforeEach(async ({ page }) => {
    await page.route("**/pkg/*.wasm", route => route.abort());
  });

  for (const screen of [
    { name: "desktop", viewport: { width: 1280, height: 900 }, isMobile: false },
    { name: "phone", viewport: { width: 390, height: 844 }, isMobile: true },
  ]) test.describe(screen.name, () => {
    test.use({ viewport: screen.viewport, isMobile: screen.isMobile });

    test("Weather shows its readings", async ({ page }) => {
      await page.goto("/", { waitUntil: "domcontentloaded" });
      await expect(page.locator(".panel.humidity .big-number")).toContainText(/\d/);
      await expect(page.locator(".uv-number")).toHaveText(/\d/);
      await expect(page.locator(".home-watering-verdict")).not.toContainText("CHECKING");
      await expect(page.locator("html")).toHaveAttribute("data-demo", "true");
      await expect(page.locator("html")).not.toHaveAttribute("data-no-irrigation");
    });

    test("Irrigation and Zones show the zones", async ({ page }) => {
      await page.goto("/irrigation", { waitUntil: "domcontentloaded" });
      await expect(page.locator(".next-run-headline")).toHaveText(/\S/);
      await expect(page.getByRole("status", { name: "Loading irrigation" })).toHaveCount(0);
      await page.goto("/zones", { waitUntil: "domcontentloaded" });
      await expect(page.getByText("Back Yard", { exact: true }).first()).toBeVisible();
      await expect(page.locator(".zones-kpis .stat-tile__value").first()).toHaveText(/\d/);
    });
  });

  // The program gives a browser that never chose colors the ones of its kind of
  // installation. A page that starts in others changes in front of the reader.
  test("a browser that comes back starts in the colors it keeps", async ({ page }) => {
    await page.addInitScript(() => {
      localStorage.setItem("theme", "light");
      localStorage.setItem("nerd_mode", "0");
    });
    await page.goto("/", { waitUntil: "domcontentloaded" });
    await expect(page.locator("html")).toHaveAttribute("data-style", "field");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
    await expect(page.getByLabel("Display mode")).toHaveValue("light");
  });

  test("a new browser reads the mode it wears", async ({ page }) => {
    await page.goto("/", { waitUntil: "domcontentloaded" });
    await expect(page.locator("html")).not.toHaveAttribute("data-theme");
    await expect(page.getByLabel("Display mode")).toHaveValue("dark");
  });

  // "Nothing here" and 0 are answers, so a page without readings may not give
  // them either.
  test("without readings, Irrigation is loading, not empty", async ({ page }) => {
    await startEmpty(page);
    await page.goto("/irrigation", { waitUntil: "domcontentloaded" });
    await expect(page.getByRole("status", { name: "Loading irrigation" })).toBeVisible();
    await expect(page.getByText("No zones yet")).toHaveCount(0);
  });

  test("without readings, Zones is loading, and counts nothing", async ({ page }) => {
    await startEmpty(page);
    await page.goto("/zones", { waitUntil: "domcontentloaded" });
    await expect(page.locator(".zones-cards .ui-skel").first()).toBeVisible();
    await expect(page.getByText("No zones yet")).toHaveCount(0);
    await expect(page.locator(".zones-kpis .stat-tile__value").first()).toHaveText("-");
  });

  test("without readings, Weather shows dashes and does not call the yard offline", async ({ page }) => {
    await startEmpty(page);
    await page.goto("/", { waitUntil: "domcontentloaded" });
    await expect(page.locator(".panel.humidity .big-number")).toContainText("—");
    await expect(page.locator(".uv-number")).toHaveText("—");
    await expect(page.locator(".home-watering-verdict")).toContainText("CHECKING");
    await expect(page.locator(".home-watering-verdict")).not.toContainText("OFFLINE");
  });

  test("a page with readings in it is never stored", async ({ page }) => {
    const response = await page.goto("/", { waitUntil: "domcontentloaded" });
    expect(response!.headers()["cache-control"]).toContain("no-store");
  });
});

for (const start of [
  { name: "a desktop", viewport: { width: 1280, height: 900 }, isMobile: false, colorScheme: "dark" as const, units: "" },
  { name: "a phone that counts in metric", viewport: { width: 390, height: 844 }, isMobile: true, colorScheme: "light" as const, units: "d1111111" },
]) test.describe(`on ${start.name}`, () => {
  test.use({ viewport: start.viewport, isMobile: start.isMobile, colorScheme: start.colorScheme,
    // Nowhere near the demo's own zone: a time written in the viewer's shows.
    timezoneId: "Asia/Tokyo" });

  test("the program takes over every page", async ({ page, context, baseURL }) => {
    test.setTimeout(240_000);
    if (start.units) await context.addCookies([{ name: "localsky_units", value: start.units, url: baseURL! }]);
    const errors: string[] = [];
    page.on("pageerror", error => errors.push(`${page.url()}: ${error.message}`));
    page.on("console", message => {
      if (/panicked/.test(message.text())) errors.push(`${page.url()}: ${message.text().slice(0, 400)}`);
    });
    for (const path of PAGES) {
      await page.goto(path, { waitUntil: "domcontentloaded" });
      await hydrated(page);
    }
    expect(errors).toEqual([]);
    // The second try would have hidden a failed start.
    expect((await context.cookies()).map(cookie => cookie.name)).not.toContain("localsky_plain");
  });

  // A text the two sides write differently does not fail: the server's stays
  // on screen, with nothing to correct it. So the same page is drawn twice,
  // once by the server and taken over, once by the program alone, from the
  // same readings at the same second.
  test("the server draws what the program draws", async ({ page, context, baseURL }) => {
    test.setTimeout(120_000);
    if (start.units) await context.addCookies([{ name: "localsky_units", value: start.units, url: baseURL! }]);
    const text = () => page.evaluate(() => {
      // The answered stream ends at once, so its notice comes and goes, and
      // the map's panel is written by the map's own script.
      document.querySelectorAll<HTMLElement>(".conn-pill, .radar-panel").forEach(part => { part.style.display = "none"; });
      const main = document.querySelector("main") ?? document.body;
      return (main as HTMLElement).innerText.split("\n").map(line => line.trim()).filter(Boolean);
    });
    for (const path of ["/", "/irrigation", "/irrigation/decisions", "/week", "/zones", "/zones/back_yard", "/sensors"]) {
      // Asked for once and handed to the browser as it came, so the clock can
      // be set to the page's own second before the page opens.
      const body = await (await page.request.get(path)).text();
      const sent = [...body.matchAll(/__RESOLVED_RESOURCES\["?[\w-]+"?\]\s*=\s*("(?:[^"\\]|\\.)*")/g)]
        .map(match => JSON.parse(match[1])).find(value => value.startsWith('{"now_epoch"'));
      expect(sent, `${path} carries its readings`).toBeDefined();
      const frame = JSON.parse(sent);
      await page.clock.setFixedTime(frame.now_epoch * 1000);
      await page.route("**/api/**", route => route.abort());
      await page.route(LIVE, route => route.fulfill(live(frame.live)));
      await page.route(url => url.pathname === path, route => route.fulfill({ contentType: "text/html", body }));
      await page.goto(path, { waitUntil: "domcontentloaded" });
      await hydrated(page);
      await page.waitForTimeout(400);
      const taken = await text();

      await page.goto("/about", { waitUntil: "domcontentloaded" });
      await hydrated(page);
      await page.evaluate(to => {
        history.pushState({}, "", to);
        dispatchEvent(new PopStateEvent("popstate"));
      }, path);
      await expect.poll(async () => (await text()).slice(0, 3)).toEqual(taken.slice(0, 3));
      await page.waitForTimeout(400);
      expect.soft(await text(), path).toEqual(taken);
      await page.unrouteAll({ behavior: "ignoreErrors" });
    }
  });
});

// Making a date formatter takes a phone far longer than writing with it, and a
// page writes hundreds of dates. The program keeps the ones it has made, and
// they write what the browser's own call writes.
test("dates are written with formatters that are kept", async ({ page }) => {
  await page.addInitScript(() => {
    const dates = { made: [] as { args: [string[], Intl.DateTimeFormatOptions]; format: Intl.DateTimeFormat }[], single: 0 };
    Object.assign(window, { __dates: dates });
    Intl.DateTimeFormat = new Proxy(Intl.DateTimeFormat, {
      construct(target, args) {
        const format = Reflect.construct(target, args);
        dates.made.push({ args: args as (typeof dates.made)[0]["args"], format });
        return format;
      },
    });
    for (const name of ["toLocaleDateString", "toLocaleTimeString"] as const) {
      const own = Date.prototype[name];
      Date.prototype[name] = function (this: Date, ...args: []) {
        dates.single += 1;
        return own.apply(this, args);
      };
    }
  });
  for (const path of ["/irrigation", "/week", "/history"]) {
    await page.goto(path, { waitUntil: "domcontentloaded" });
    await hydrated(page);
    await page.waitForTimeout(400);
    const seen = await page.evaluate(() => {
      const { made, single } = (window as any).__dates;
      const own = new Date();
      const differ: string[] = [];
      for (const { args: [language, options], format } of made) {
        const call = options.hour ? "toLocaleTimeString" : "toLocaleDateString";
        // Two years by the hour and a bit, so every change of the clock is in it.
        for (let at = 1_767_225_600_000; at < 1_830_297_600_000; at += 25_140_000) {
          own.setTime(at);
          const [kept, once] = [format.format(at), own[call as "toLocaleDateString"](language, options)];
          if (kept !== once) differ.push(`${JSON.stringify(options)} ${at}: ${kept}, not ${once}`);
        }
      }
      return { made: made.map((one: any) => JSON.stringify(one.args)), single, differ: differ.slice(0, 5) };
    });
    expect(seen.made.length, `${path} writes dates`).toBeGreaterThan(1);
    expect(new Set(seen.made).size, `${path} makes each formatter once`).toBe(seen.made.length);
    expect(seen.single, `${path} writes no date with a formatter of its own`).toBe(0);
    expect(seen.differ).toEqual([]);
  }
});

// Drawing a part again that says the same keeps a phone from answering, and
// what is drawn again writes its hours again. The stream starts with the
// forecast the page already has, and the location arrives as it was.
test("the forecast the server drew is not drawn again", async ({ page }) => {
  await page.addInitScript(() => {
    const hours = { now: [] as number[], takenOver: [] as number[] };
    Object.assign(window, { __hours: hours });
    const own = Object.getOwnPropertyDescriptor(Intl.DateTimeFormat.prototype, "format")!;
    Object.defineProperty(Intl.DateTimeFormat.prototype, "format", {
      ...own,
      get() {
        const format = own.get!.call(this);
        return (at: number) => { hours.now.push(at); return format(at); };
      },
    });
    new MutationObserver(() => { hours.takenOver = hours.now.slice(); })
      .observe(document, { subtree: true, attributeFilter: ["data-hydrated"] });
  });
  const read = async (path: string) => (await page.request.get(path)).json();
  const [forecast, weather] = [await read("/api/forecast/snapshot"), await read("/api/snapshot")];
  await page.route(LIVE, route => route.fulfill(live({ forecast, weather: { ...weather, uv_index: 14.2 } })));
  const asked: string[] = [];
  page.on("request", request => asked.push(new URL(request.url()).pathname));
  const location = page.waitForResponse("**/api/v1/location");
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await location;
  await expect(page.locator(".uv-number")).toHaveText("14.2");
  await page.waitForTimeout(500);
  const written = await page.evaluate(hour => {
    const { now, takenOver } = (window as any).__hours;
    return [takenOver, now].map(all => all.filter((at: number) => at === hour).length);
  }, forecast.hourly[20].time_epoch * 1000);
  expect(written[0]).toBeGreaterThan(0);
  expect(written[1]).toBe(written[0]);
  // Read for the welcome card, which this browser does not show.
  expect(asked).not.toContain("/api/v1/irrigation/snapshot");
});

// The new colors open over a few frames; the choice may not wait for them.
test("a display mode is kept even when the page is left at once", async ({ page }) => {
  await page.goto("/settings/theme");
  await hydrated(page);
  const kept = await page.locator(".appearance-control select").evaluate((menu: HTMLSelectElement) => {
    menu.value = "light";
    menu.dispatchEvent(new Event("change", { bubbles: true }));
    return localStorage.getItem("theme");
  });
  expect(kept).toBe("light");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
});

test("a page that cannot be taken over loads once more and works", async ({ page }) => {
  let loads = 0;
  await page.route(url => url.pathname === "/zones", async route => {
    loads += 1;
    const response = await route.fetch();
    const body = await response.text();
    // A part that is not there any more, as after a browser extension or a
    // proxy has rewritten the page.
    return route.fulfill({ response, body: loads === 1 ? body.replace(/<header[\s\S]*?<\/header>/, "gone") : body });
  });
  await page.goto("/zones", { waitUntil: "domcontentloaded" });
  await expect.poll(() => loads).toBe(2);
  await hydrated(page);
  await expect(page.locator("h1").first()).toBeVisible();
  await expect(page.getByText("Back Yard", { exact: true }).first()).toBeVisible();
  await page.waitForTimeout(1000);
  expect(loads).toBe(2);
});

test("a tab nobody looks at gives its connection back", async ({ page }) => {
  const opened: string[] = [], closed: string[] = [];
  page.on("request", request => { if (LIVE.test(request.url())) opened.push(request.url()); });
  page.on("requestfailed", request => { if (LIVE.test(request.url())) closed.push(request.url()); });
  page.on("requestfinished", request => { if (LIVE.test(request.url())) closed.push(request.url()); });
  const show = (visible: boolean) => page.evaluate(hidden => {
    Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
    document.dispatchEvent(new Event("visibilitychange"));
  }, !visible);
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  await expect.poll(() => opened.length).toBe(1);
  await show(false);
  await expect.poll(() => closed.length).toBe(1);
  await page.waitForTimeout(1500);
  expect(opened).toHaveLength(1);
  await show(true);
  await expect.poll(() => opened.length).toBe(2);
});

test("a page the server has outgrown offers the reload", async ({ page }) => {
  await page.route(LIVE, route => route.fulfill(live({ weather: { air_temp_f: "a shape from the future" } })));
  await page.goto("/", { waitUntil: "domcontentloaded" });
  const reload = page.getByRole("status").filter({ hasText: "LocalSky was updated." }).getByRole("button", { name: "Reload" });
  await expect(reload).toBeVisible();
  await page.unroute(LIVE);
  await reload.click();
  await expect(reload).toHaveCount(0);
  await expect(page.locator(".panel.humidity .big-number")).toContainText(/\d/);
});

test("Zones that cannot be read are not called missing", async ({ page }) => {
  await page.route(LIVE, async route => {
    const now = structuredClone((visualDemo.responses as Record<string, any>)["/api/irrigation/snapshot"]);
    Object.assign(now, { last_refresh_epoch: 0, ha_reachable: false, refresh_failed: true, zones: [] });
    await route.fulfill(live({ irrigation: now }));
  });
  for (const path of ["/irrigation", "/zones"]) {
    await page.goto(path, { waitUntil: "domcontentloaded" });
    await expect(page.getByText("Home Assistant is not answering")).toBeVisible();
    await expect(page.getByText("No zones yet")).toHaveCount(0);
    await expect(page.getByText("Zone not found")).toHaveCount(0);
  }
});

test("a reading nobody reports is a dash beside the ones that are", async ({ page }) => {
  const responses = structuredClone(visualDemo.responses) as Record<string, any>;
  const weather = responses["/api/snapshot"];
  for (const name of ["pressure_inhg", "uv_index", "solar_w_m2", "wind_dir_deg", "rain_in_today"]) {
    weather[name] = null;
  }
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await page.clock.setFixedTime(new Date(visualDemo.now));
  await page.route("**/api/**", async route => {
    const url = new URL(route.request().url());
    const key = url.pathname.replace("/api/v1/", "/api/") + url.search;
    if (key === "/api/live/stream") return route.fulfill(liveFrom(responses));
    const response = responses[key];
    return route.request().method() !== "GET" || response === undefined
      ? route.continue() : route.fulfill({ json: response });
  });
  await page.goto("/", { waitUntil: "domcontentloaded" });
  // The humidity is there, so the nulls did not stop the update.
  await expect(page.locator(".panel.humidity .big-number")).toContainText(/\d/);
  await expect(page.locator(".panel.pressure .big-number").first()).toContainText("—");
  await expect(page.locator(".uv-number")).toHaveText("—");
  await expect(page.locator(".uv-label")).toHaveText("not reported");
  await expect(page.locator("main, body").first()).not.toContainText("NaN");
  expect(errors).toEqual([]);
});
