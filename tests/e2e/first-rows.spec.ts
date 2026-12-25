import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

// History and Devices arrive with their first rows in the page. These hold
// that the rows are there before the program is, that the program does not ask
// for them a second time, and that it writes them the way the server did.
// Runs on the demo data.

test.use({ serviceWorkers: "block" });
test.afterEach(({ page }) => page.unrouteAll({ behavior: "ignoreErrors" }));

const PAGE = 14;
const LISTS = [
  { path: "/history", rows: ".runlog-day" },
  { path: "/history?view=daily", rows: ".daily-log__day" },
  { path: "/settings/devices", rows: ".device-row" },
];
/** What these pages would ask to get their rows. */
const ROWS = /^\/api\/(v1\/)?(irrigation\/(history|snapshot)|devices|config|config\/source_catalog)$/;

const program = "**/pkg/*.wasm";
const hydrated = (page: Page) =>
  expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
const older = (page: Page) => page.locator(".log-end").getByRole("button", { name: "Older days" });

/** The addresses of the requests for rows, as they are made. */
function asked(page: Page) {
  const urls: URL[] = [];
  page.on("request", (request) => {
    const url = new URL(request.url());
    if (ROWS.test(url.pathname)) urls.push(url);
  });
  return urls;
}

/** The values the server sent inside a page. */
function sent(body: string) {
  const values = [...body.matchAll(/__RESOLVED_RESOURCES\["?[\w-]+"?\]\s*=\s*("(?:[^"\\]|\\.)*")/g)]
    .map((match) => JSON.parse(match[1])).find((value) => value.startsWith('{"now_epoch"'));
  expect(values, "the page carries its values").toBeDefined();
  return JSON.parse(values);
}

test("beside its list, the Zones page opens on a zone from the first frame on", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.route(program, (route) => route.abort());
  await page.goto("/zones", { waitUntil: "domcontentloaded" });
  const name = page.locator(".zones-detail .zone-detail__name");
  await expect(name).toBeVisible();
  await expect(page.locator(".zone-card").first()).toContainText(await name.innerText());
});

for (const screen of [
  { name: "desktop", viewport: { width: 1280, height: 900 }, isMobile: false },
  { name: "phone", viewport: { width: 390, height: 844 }, isMobile: true },
]) test.describe(`on a ${screen.name}`, () => {
  test.use({ viewport: screen.viewport, isMobile: screen.isMobile });

  test("the rows are there before the program has loaded", async ({ page }) => {
    const requests = asked(page);
    await page.route(program, (route) => route.abort());
    for (const { path, rows } of LISTS) {
      await page.goto(path, { waitUntil: "domcontentloaded" });
      await expect(page.locator(rows).first(), path).toBeVisible();
    }
    await page.goto("/history", { waitUntil: "domcontentloaded" });
    await expect(page.locator(".runlog-day")).toHaveCount(PAGE);
    await expect(page.locator(".log-end__line")).toHaveText(/^Showing 14 of \d{3} days$/);
    expect(requests).toEqual([]);
  });

  test("the program asks History only for the days the page does not have", async ({ page }) => {
    for (const path of ["/history", "/history?view=daily"]) {
      const requests = asked(page);
      const response = await page.goto(path, { waitUntil: "domcontentloaded" });
      const { window: first } = sent(await response!.text()).rows.History;
      await hydrated(page);
      await expect(older(page)).toBeEnabled();
      await page.waitForTimeout(500);
      expect(requests.map((url) => url.pathname), path).not.toContain("/api/irrigation/snapshot");
      // One for the older days of the log, one for those of the charts.
      expect(requests.map((url) => url.searchParams.get("days")).sort(), path).toEqual(["0", "30"]);
      for (const url of requests) {
        expect(Number(url.searchParams.get("before")), url.href).toBe(first.from_epoch);
        const { runs, daily } = await (await page.request.get(url.href)).json();
        const newest = Math.max(0, ...runs.map((r: any) => r.start_epoch), ...daily.map((d: any) => d.epoch));
        expect(newest, url.href).toBeLessThan(first.from_epoch);
      }
      page.removeAllListeners("request");
    }
  });

  test("a month and a date are in the page whole, and nothing more is asked for the log", async ({ page }) => {
    const { runs, to_epoch } = await (await page.request.get("/api/irrigation/history?days=0")).json();
    const { timezone } = await (await page.request.get("/api/irrigation/snapshot")).json();
    const day = (epoch: number) => new Intl.DateTimeFormat("en-CA", { timeZone: timezone, year: "numeric", month: "2-digit", day: "2-digit" })
      .format(new Date(epoch * 1000));
    const days = [...new Set<string>(runs.map((r: any) => day(r.start_epoch)))];
    // A month in the middle, and a day of it.
    const month = day(to_epoch - 60 * 86_400).slice(0, 7);
    const date = days.filter((d) => d.startsWith(month)).at(-1)!;
    const requests = asked(page);
    for (const [path, count] of [
      [`/history?month=${month}`, days.filter((d) => d.startsWith(month)).length],
      [`/history?date=${date}`, 1],
    ] as const) {
      requests.length = 0;
      await page.goto(path, { waitUntil: "domcontentloaded" });
      await expect(page.locator(".runlog-day"), path).toHaveCount(count);
      await hydrated(page);
      await page.waitForTimeout(500);
      await expect(page.locator(".runlog-day"), path).toHaveCount(count);
      await expect(older(page)).toHaveCount(0);
      // The charts below the log show the last 30 days, whatever it shows.
      expect(requests.map((url) => url.search), path).toEqual(["?days=30"]);
    }
  });

  test("the program does not ask for the devices again", async ({ page }) => {
    const requests = asked(page);
    const health = page.waitForResponse(/\/api\/(v1\/)?health$/);
    await page.goto("/settings/devices", { waitUntil: "domcontentloaded" });
    await hydrated(page);
    await health;
    await page.waitForTimeout(500);
    await expect(page.locator(".device-row").first()).toBeVisible();
    expect(requests.map((url) => url.pathname)).toEqual([]);
    // Another view asks for what it shows.
    await page.getByRole("radiogroup", { name: "Devices view" }).getByRole("radio", { name: "Weather services", exact: true }).click();
    await expect.poll(() => requests.length).toBeGreaterThan(0);
  });
});

test("an open day stays open, and the focus where it is, when the older days arrive", async ({ page }) => {
  let letGo = () => {};
  const hold = new Promise<void>((resolve) => { letGo = resolve; });
  await page.route(/\/api\/irrigation\/history\?days=0&/, async (route) => { await hold; await route.continue(); });
  await page.goto("/history?view=daily", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  const button = older(page);
  await expect(button).toBeDisabled();
  const second = page.locator(".daily-log__day").nth(1);
  await second.locator("summary").press("Enter");
  await expect(second).toHaveAttribute("open", "");
  await second.evaluate((e) => { (e as HTMLElement).dataset.mine = "1"; });
  letGo();
  await expect(button).toBeEnabled();
  const mine = page.locator(".daily-log__day[data-mine]");
  await expect(mine).toHaveAttribute("open", "");
  await expect(mine.locator("summary")).toBeFocused();
});

test("a search made before the older days are there waits for them", async ({ page }) => {
  let letGo = () => {};
  const hold = new Promise<void>((resolve) => { letGo = resolve; });
  await page.route(/\/api\/irrigation\/history\?days=0&/, async (route) => { await hold; await route.continue(); });
  await page.goto("/history", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  await page.getByRole("searchbox", { name: "Search run log" }).fill("no such zone");
  await expect(page.locator(".runlog-day")).toHaveCount(0);
  await expect(page.getByText("No runs or skips match that search", { exact: false })).toHaveCount(0);
  letGo();
  await expect(page.getByText("No runs or skips match that search", { exact: false })).toBeVisible();
});

test("when the older days cannot be loaded, the first ones stay and the page says so", async ({ page }) => {
  await page.route(/\/api\/irrigation\/history\?days=0&/, (route) => route.fulfill({ status: 503, json: { error: "Unavailable" } }));
  await page.goto("/history", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  await expect(page.locator(".log-end__line")).toHaveText(/^Showing 14 of \d+ days\. The older ones could not be loaded\. Reload to try again\.$/);
  await expect(page.locator(".runlog-day")).toHaveCount(PAGE);
  await expect(older(page)).toHaveCount(0);
});

test.describe("for a reader far from the yard", () => {
  // A time written in the reader's own zone would show.
  test.use({ timezoneId: "Asia/Tokyo" });

  // As in first-paint.spec.ts: a text the two sides write differently stays on
  // the screen as the server wrote it, with nothing to correct it.
  test("the server writes the rows the program writes", async ({ page }) => {
    test.setTimeout(60_000);
    for (const { path, rows } of LISTS) {
      // The word on a device follows the health answer, which is not in the page.
      const text = () => page.locator(rows).evaluateAll((all, first) => all.slice(0, first).map((row) =>
        [...row.querySelectorAll("time, .runlog-day__date, .runlog-row__time, .runlog-row__zone, .runlog-row__badge, .runlog-row__detail, p, .device-row__name, .device-row__kind")]
          .map((part) => part.textContent!.trim())), PAGE);
      const body = await (await page.request.get(path)).text();
      await page.clock.setFixedTime(sent(body).now_epoch * 1000);
      await page.route(program, (route) => route.abort());
      await page.route((url) => url.pathname === path.split("?")[0], (route) => route.fulfill({ contentType: "text/html", body }));
      await page.goto(path, { waitUntil: "domcontentloaded" });
      const drawn = await text();
      expect(drawn.flat().length, path).toBeGreaterThan(1);
      await page.unrouteAll({ behavior: "ignoreErrors" });

      await page.goto("/about", { waitUntil: "domcontentloaded" });
      await hydrated(page);
      await page.evaluate((to) => {
        history.pushState({}, "", to);
        dispatchEvent(new PopStateEvent("popstate"));
      }, path);
      await expect(page.locator(rows).first()).toBeVisible();
      await expect.poll(text, { message: path }).toEqual(drawn);
    }
  });
});
