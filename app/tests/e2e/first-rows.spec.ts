import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { sent } from "./fixtures/sent";
import { atRest, still, taken } from "./fixtures/settled";

// History, Devices, Irrigation and Rule Lab arrive with their first rows in the page,
// and About with its values. These hold that the rows are there before the program is, that the program does not ask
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

  test("Irrigation opens with the outcome of today and its suggestions", async ({ page }) => {
    const outcome = page.locator(".irrigation-overview .next-run-headline");
    const count = page.locator(".tuning-strip__count");
    const { zones } = await (await page.request.get("/api/irrigation/tuning")).json();
    const suggestions = zones.filter((zone: any) => zone.recommendation).length;
    expect(suggestions, "the demo has a suggestion").toBeGreaterThan(0);
    // One load, with the program held back: the demo's weather moves on, and a
    // second load can meet another day.
    let start = () => {};
    const held = new Promise<void>((go) => { start = go; });
    await page.route(program, async (route) => { await held; await route.continue(); });
    await page.goto("/irrigation", { waitUntil: "domcontentloaded" });
    await expect(count).toContainText(String(suggestions));
    await expect(outcome).not.toHaveText("Loading today");
    const drawn = await outcome.innerText();
    await expect(page.locator("html")).not.toHaveAttribute("data-hydrated", "true");
    start();
    await hydrated(page);
    await expect(count).toContainText(String(suggestions));
    await expect(outcome).toHaveText(drawn);
  });

  test("About shows its values before the program has loaded, and the program keeps them", async ({ page }) => {
    const facts = page.locator(".about-page .facts dd");
    const health = await (await page.request.get("/api/v1/health")).json();
    const requests: string[] = [];
    page.on("request", (request) => requests.push(new URL(request.url()).pathname));
    await page.route(program, (route) => route.abort());
    await page.goto("/about", { waitUntil: "domcontentloaded" });
    const drawn = await facts.allInnerTexts();
    expect(drawn.length).toBeGreaterThan(4);
    // A row whose value nobody knows keeps its dash; these are known.
    const row = (name: string) => page.locator(".about-page .facts dt", { hasText: name }).locator("xpath=following-sibling::dd[1]");
    for (const name of ["Version", "Status", "Weather from", "Build"]) await expect(row(name), name).not.toHaveText("-");
    // Up to three sources are named, more are counted.
    const on = (health.sources ?? []).filter((source: any) => source.enabled !== false).length;
    if (on > 3) await expect(row("Weather from")).toHaveText(`${on} sources`);
    await page.unrouteAll({ behavior: "ignoreErrors" });
    requests.length = 0;
    await page.goto("/about", { waitUntil: "domcontentloaded" });
    await hydrated(page);
    await atRest(page);
    for (const name of ["Version", "Status", "Weather from", "Build"]) await expect(row(name), name).not.toHaveText("-");
    expect(requests.filter((path) => /\/updates$/.test(path))).toEqual([]);
  });

  test("Rule Lab shows its rules before the program has loaded, and does not ask for them again", async ({ page }) => {
    const { conditions } = await (await page.request.get("/api/config")).json();
    const custom = page.locator(".cond-row--rule .cond-row__name");
    const names = (conditions.rules ?? []).map((rule: any) => rule.name || rule.id);
    const shown = async () => {
      await expect(page.locator(".gate-row")).not.toHaveCount(0);
      await expect(custom).toHaveText(names);
      if (!names.length) await expect(page.getByText("No rules of your own yet.", { exact: false })).toBeVisible();
      await expect(page.getByText(/^Loading /)).toHaveCount(0);
    };
    await page.route(program, (route) => route.abort());
    await page.goto("/rules", { waitUntil: "domcontentloaded" });
    await shown();
    await page.unrouteAll({ behavior: "ignoreErrors" });
    const requests = asked(page);
    await page.goto("/rules", { waitUntil: "domcontentloaded" });
    await hydrated(page);
    await atRest(page);
    await shown();
    expect(requests.map((url) => url.pathname)).toEqual([]);
  });

  test("the demo's Watering decisions has an answer for every zone and a plan for the days ahead", async ({ page }) => {
    await page.goto("/irrigation/decisions", { waitUntil: "domcontentloaded" });
    await hydrated(page);
    await expect(page.locator(".water-plan__day")).toHaveCount(6);
    await expect(page.locator(".decision-zone")).toHaveCount(4);
    await expect(page.locator("main")).not.toContainText(/Waiting for data|Unknown|No forecast yet|No plan yet/);
  });

  test("the Week page's decisions stand under each other", async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await page.goto("/week", { waitUntil: "domcontentloaded" });
    await hydrated(page);
    const plans = page.locator(".wk-row__plan");
    await expect(plans).toHaveCount(7);
    const edges = await plans.evaluateAll((all) => all.map((e) => Math.round(e.getBoundingClientRect().left)));
    expect(new Set(edges).size, `left edges ${edges}`).toBe(1);
  });

  test("Rule Lab opens on the recorded decisions, and a day has its checks once they are here", async ({ page }) => {
    const DECISIONS = /\/api\/(v1\/)?irrigation\/decisions\?days=30$/;
    const { decisions } = await (await page.request.get("/api/irrigation/decisions?days=30")).json();
    expect(decisions.length, "the demo has decided something").toBeGreaterThan(0);
    const days = page.locator(".rulelab-history__item");
    await page.route(program, (route) => route.abort());
    await page.goto("/rules?tab=decisions", { waitUntil: "domcontentloaded" });
    // The first item is the live decision.
    await expect(days.nth(1)).toBeVisible();
    const drawn = await days.allInnerTexts();
    await page.unrouteAll({ behavior: "ignoreErrors" });
    let letGo = () => {};
    const hold = new Promise<void>((resolve) => { letGo = resolve; });
    await page.route(DECISIONS, async (route) => { await hold; await route.continue(); });
    await page.goto("/rules?tab=decisions", { waitUntil: "domcontentloaded" });
    await hydrated(page);
    await days.nth(1).click();
    await expect(page.getByText("Loading the details of this decision…")).toBeVisible();
    letGo();
    await expect(page.getByText("Loading the details of this decision…")).toHaveCount(0);
    await expect(days.nth(1)).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".rulelab-verdict__eyebrow, .rulelab-main .empty-note").first()).toBeVisible();
    expect(await days.allInnerTexts()).toEqual(drawn);
  });

  test("the program asks History only for the days the page does not have", async ({ page }) => {
    for (const path of ["/history", "/history?view=daily"]) {
      const requests = asked(page);
      const response = await page.goto(path, { waitUntil: "domcontentloaded" });
      const { window: first } = sent(await response!.text()).rows.History;
      await hydrated(page);
      await expect(older(page)).toBeEnabled();
      await still(async () => requests.length, 200);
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
      await still(async () => requests.length, 200);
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
    await taken(page, health);
    await still(async () => requests.length, 200);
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

test("when the checks of the decisions cannot be loaded, the days stay and the page says so", async ({ page }) => {
  const DECISIONS = /\/api\/(v1\/)?irrigation\/decisions\?days=30$/;
  const days = page.locator(".rulelab-history__item");
  const notice = page.locator(".rulelab-history").getByRole("alert");
  await page.route(DECISIONS, (route) => route.fulfill({ status: 503, json: { error: "Unavailable" } }));
  await page.goto("/rules?tab=decisions", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  await expect(notice.locator("p")).toHaveText("The details of these decisions could not be loaded.");
  // The first item is the live decision.
  await expect(days.nth(1)).toBeVisible();
  const listed = await days.allInnerTexts();
  await days.nth(1).click();
  await expect(days.nth(1)).toHaveAttribute("aria-pressed", "true");
  await expect(page.getByText("Loading the details of this decision")).toHaveCount(0);
  await page.unroute(DECISIONS);
  await notice.getByRole("button", { name: "Retry decisions", exact: true }).click();
  await expect(notice).toHaveCount(0);
  await expect(page.locator(".rulelab-verdict__eyebrow, .rulelab-main .empty-note:not([role])").first()).toBeVisible();
  expect(await days.allInnerTexts()).toEqual(listed);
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
