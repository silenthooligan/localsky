import { test, expect } from "@playwright/test";
import type { Page } from "@playwright/test";
import { open } from "./fixtures/pages";
import { drawn, still } from "./fixtures/settled";

// History draws its two logs 14 days at a time. The whole range is loaded, so
// search, the month jump, a date link and Print must behave as if every day
// were on the page. Runs on the demo data, the range All. What the page has
// before the older days are loaded is in first-rows.spec.ts.

test.use({ serviceWorkers: "block", timezoneId: "America/New_York", locale: "en-US" });

const PAGE = 14;
const ALL = "That is everything in this range.";
const days = (page: Page) => page.locator(".runlog-day");
const line = (page: Page) => page.locator(".log-end__line");
const older = (page: Page) => page.getByRole("button", { name: "Older days", exact: true });
const scrollY = (page: Page) => page.evaluate(() => Math.round(window.scrollY));

type Run = Record<string, unknown> & { zone: string; start_epoch: number };
type Log = { runs: Run[] };

/** History with every day of the range loaded, and the range All as the page
 *  asked for it: without the days that came inside the page. */
async function history(page: Page, base: string, path = "/history", extra: Run[] = []): Promise<Log> {
  let log: Log | undefined;
  await page.route(/\/api\/irrigation\/history\?days=0(&|$)/, async (route) => {
    log = (await (await route.fetch()).json()) as Log;
    log.runs.push(...extra);
    await route.fulfill({ json: log });
  });
  await open(page, path, base);
  await expect(page.locator(".runlog-day, .daily-log__day").first()).toBeVisible();
  await expect(page.locator(".log-end .btn--loading")).toHaveCount(0);
  return log ?? { runs: [] };
}

/** "Showing 14 of 445 days", as numbers. */
async function showing(page: Page) {
  const text = await line(page).innerText();
  const found = text.match(/^Showing (\d+) of (\d+) days$/);
  expect(found, `the end line reads "${text}"`).not.toBeNull();
  return { shown: Number(found![1]), total: Number(found![2]) };
}

/** Bring the end line to the lower edge of the window, as a reader would. */
const reachTheEnd = (page: Page) => page.evaluate(() => {
  const end = document.querySelector(".log-end")!.getBoundingClientRect();
  window.scrollBy({ top: end.bottom - window.innerHeight, behavior: "instant" });
  return Math.round(window.scrollY);
});

/** The page has stopped scrolling. */
const stopped = (page: Page) => still(async () => { await drawn(page); return scrollY(page); }, 30);

/** The page has seen where the end line is, and has added days if it wants to.
 *  It looks when the line comes near and again a tenth of a second later
 *  (`load_unless_passing` in src/components/historyview/pages.rs). A timer of
 *  the same length that starts after its timer ends after it. */
async function looked(page: Page) {
  await stopped(page);
  await page.evaluate(() => new Promise((done) => setTimeout(done, 100)));
  await drawn(page);
}

/** No more days come by themselves: the page has looked, and the end line says
 *  the same as before. */
async function noMoreDays(page: Page) {
  let before: string;
  do {
    before = await line(page).innerText();
    await looked(page);
  } while (await line(page).innerText() !== before);
}

/** Real Tab presses from the search box until Older days has the focus. Gives
 *  back how many rows of the daily log had it on the way. */
async function tabToOlderDays(page: Page) {
  await page.getByRole("searchbox", { name: "Search run log" }).click();
  await page.keyboard.press("Tab");
  await expect(page.getByLabel("Jump to a month")).toBeFocused();
  let rows = 0;
  for (let i = 0; i < 400; i++) {
    await page.keyboard.press("Tab");
    await drawn(page);
    const at = await page.evaluate(() => {
      const e = document.activeElement!;
      return e.closest(".log-end") ? "end" : e.closest(".daily-log__day") ? "row" : "other";
    });
    if (at === "end") break;
    if (at === "row") rows++;
  }
  await expect(older(page)).toBeFocused();
  return rows;
}

for (const width of [1440, 390]) {
  test.describe(`${width}px`, () => {
    test.use({ viewport: { width, height: 900 } });

    test("the run log opens with 14 days and grows to the oldest one as the reader goes on", async ({ page, baseURL }) => {
      test.setTimeout(120_000);
      const log = await history(page, baseURL!);
      expect(await page.locator("*").count()).toBeLessThan(4_000);
      expect(await page.evaluate(() => document.documentElement.scrollHeight)).toBeLessThan(15_000);
      const { shown, total } = await showing(page);
      expect(shown).toBe(PAGE);
      expect(total).toBeGreaterThan(300);
      await expect(days(page)).toHaveCount(PAGE);

      let drawn = PAGE;
      while (drawn < total) {
        const y = await reachTheEnd(page);
        const kept = days(page).nth(drawn - 1);
        const top = (await kept.boundingBox())!.y;
        const next = Math.min(drawn + PAGE, total);
        await expect(line(page)).toHaveText(next < total ? `Showing ${next} of ${total} days` : ALL);
        await expect(days(page)).toHaveCount(next);
        expect(await scrollY(page), "the page stays where the reader is").toBe(y);
        expect(Math.abs((await kept.boundingBox())!.y - top)).toBeLessThan(1);
        drawn = next;
      }
      await expect(older(page)).toHaveCount(0);
      const oldest = Math.min(...log.runs.map((r) => r.start_epoch));
      const tz = (await (await page.request.get("/api/v1/irrigation/snapshot")).json()).timezone;
      const header = new Intl.DateTimeFormat("en-US", { weekday: "long", month: "short", day: "numeric", timeZone: tz })
        .format(new Date(oldest * 1000));
      await expect(days(page).last().locator(".runlog-day__date")).toHaveText(header);
    });

    test("Older days works from the keyboard and keeps the focus and the place", async ({ page, baseURL }) => {
      await history(page, baseURL!, "/history?log=30");
      const { total } = await showing(page);
      expect(total).toBeGreaterThan(2 * PAGE);
      expect(total).toBeLessThanOrEqual(3 * PAGE);
      // Without scrolling to it, or the page would go on by itself.
      await older(page).evaluate((e: HTMLElement) => e.focus({ preventScroll: true }));
      await page.keyboard.press("Enter");
      await expect(line(page)).toHaveText(`Showing ${2 * PAGE} of ${total} days`);
      await expect(page.locator(".log-end [role=status]")).toHaveText(`14 more days shown. Showing ${2 * PAGE} of ${total} days.`);
      await expect(older(page)).toBeFocused();
      expect(await scrollY(page)).toBe(0);
      await page.keyboard.press("Enter");
      await expect(line(page)).toHaveText(ALL);
      await expect(days(page)).toHaveCount(total);
      // The button has gone; the line beside it has the focus.
      await expect(line(page)).toBeFocused();
      expect(await scrollY(page)).toBe(0);
    });

    test("Tab reaches Older days after the days shown, and going on adds nothing", async ({ page, baseURL }) => {
      test.setTimeout(60_000);
      await history(page, baseURL!);
      const { total } = await showing(page);
      await tabToOlderDays(page);
      await looked(page);
      await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);
      await expect(older(page)).toBeFocused();
      await expect(older(page)).toBeInViewport();
      await page.keyboard.press("Tab");
      await expect(page.getByRole("link", { name: "History retention", exact: true })).toBeFocused();
      for (let i = 0; i < 4; i++) {
        await looked(page);
        await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);
        await page.keyboard.press("Tab");
      }
    });

    test("Tab goes through the days of the daily log once and reaches Older days", async ({ page, baseURL }) => {
      test.setTimeout(120_000);
      // Each day is a row that takes the focus.
      await history(page, baseURL!, "/history?view=daily");
      await noMoreDays(page);
      const daily = await showing(page);
      const rows = await tabToOlderDays(page);
      await looked(page);
      expect(rows).toBe(daily.shown);
      expect(await showing(page)).toEqual(daily);
      await expect(older(page)).toBeFocused();
    });

    test("a row clicked with the mouse does not stop the days from coming", async ({ page, baseURL }) => {
      await history(page, baseURL!, "/history?view=daily");
      await noMoreDays(page);
      const { shown } = await showing(page);
      await page.locator(".daily-log__day summary").first().click();
      expect(await page.evaluate(() => !!document.activeElement!.closest(".daily-log__day"))).toBe(true);
      for (let i = 0; i < 60 && (await showing(page)).shown === shown; i++) {
        await page.mouse.wheel(0, 300);
        await looked(page);
      }
      expect((await showing(page)).shown).toBeGreaterThan(shown);
    });

    test("a click that stays on the page stores no place to go back to", async ({ page, baseURL }) => {
      await history(page, baseURL!);
      const { total } = await showing(page);
      // Down the page, and not so far that the next days come.
      await page.evaluate(() => window.scrollTo({ top: 400, behavior: "instant" }));
      await page.locator('a[href="/history"]:visible').first().click();
      await stopped(page);
      await page.evaluate(() => window.scrollTo({ top: 0, behavior: "instant" }));
      const search = page.getByRole("searchbox", { name: "Search run log" });
      await search.fill("no such zone");
      await expect(days(page)).toHaveCount(0);
      const y = await scrollY(page);
      await search.fill("");
      await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);
      expect(await stopped(page)).toBe(y);
    });

    test("a search, a month and a date look through the whole range", async ({ page, baseURL }) => {
      const all = (await (await page.request.get("/api/irrigation/history?days=0")).json()) as Log;
      const oldest = Math.min(...all.runs.map((r) => r.start_epoch));
      await history(page, baseURL!, "/history", [{ ...all.runs[0], zone: "winter_orchard",
        start_epoch: oldest + 60, duration_s: 600, session_id: null, skip_reason: null, status: "completed" }]);
      const { total } = await showing(page);
      const search = page.getByRole("searchbox", { name: "Search run log" });
      await search.fill("winter orchard");
      await expect(days(page)).toHaveCount(1);
      await expect(days(page)).toContainText("winter orchard");
      await expect(line(page)).toHaveText(ALL);
      expect(await scrollY(page)).toBe(0);
      await search.fill("");
      await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);

      // A month is small: it is drawn whole, to its first day.
      const month = page.getByLabel("Jump to a month");
      const lastMonth = await month.locator("option").nth(3).getAttribute("value");
      await month.selectOption(lastMonth!);
      await expect(line(page)).toHaveText(ALL);
      expect(await days(page).count()).toBeGreaterThan(PAGE);
      await expect(days(page).last().locator(".runlog-day__date")).toHaveText(/ 1$/);

      const tz = (await (await page.request.get("/api/v1/irrigation/snapshot")).json()).timezone;
      const date = new Intl.DateTimeFormat("en-CA", { timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit" })
        .format(new Date(oldest * 1000));
      await history(page, baseURL!, `/history?date=${date}`);
      await expect(days(page)).toHaveCount(1);
      await expect(line(page)).toHaveText(ALL);
    });

    test("Download CSV asks for the range the page shows", async ({ page, baseURL }) => {
      await history(page, baseURL!);
      const link = page.getByRole("link", { name: "Download CSV", exact: true });
      const range = page.getByRole("radiogroup", { name: "Run log range" });
      const days = async () => new URL((await link.getAttribute("href"))!, baseURL).searchParams.get("days");
      // It opens with All: the most the route gives.
      expect(await days()).toBe("3650");
      for (const [name, asked] of [["30 days", "30"], ["7 days", "7"], ["90 days", "90"], ["All", "3650"]]) {
        await range.getByRole("radio", { name, exact: true }).click();
        await expect.poll(days).toBe(asked);
      }
      // A month: back to its first day.
      const month = page.getByLabel("Jump to a month");
      await month.selectOption((await month.locator("option").nth(3).getAttribute("value"))!);
      await expect.poll(async () => Number(await days())).toBeLessThan(65);
      expect(Number(await days())).toBeGreaterThan(28);
      // The file is what the link names.
      await range.getByRole("radio", { name: "30 days", exact: true }).click();
      await expect.poll(days).toBe("30");
      const file = await page.request.get((await link.getAttribute("href"))!);
      expect(file.headers()["content-type"]).toContain("text/csv");
      const stamps = (await file.text()).trim().split("\n").slice(1).map((l) => Date.parse(l.split(",")[0]));
      expect(stamps.length).toBeGreaterThan(0);
      expect(Math.min(...stamps)).toBeGreaterThan(Date.now() - 31 * 86_400_000);
    });

    test("printing covers every day of the range, and the short page comes back", async ({ page, baseURL }) => {
      test.setTimeout(60_000);
      // Added before the page's own listener, which puts the short page back. A
      // window runs its listeners in the order they were added.
      await page.addInitScript(() => window.addEventListener("afterprint", () => {
        (window as unknown as { own?: number }).own = document.querySelectorAll(".runlog-day").length;
      }));
      await history(page, baseURL!);
      const { total } = await showing(page);
      // On paper the line says how much is there; the button is for the screen.
      await expect(page.locator(".log-end .btn")).toBeVisible();
      await page.emulateMedia({ media: "print" });
      await expect(line(page)).toBeVisible();
      await expect(page.locator(".log-end .btn")).toBeHidden();
      await page.emulateMedia({ media: null });
      await page.evaluate(() => window.dispatchEvent(new Event("beforeprint")));
      await expect(days(page)).toHaveCount(total);
      await page.evaluate(() => window.dispatchEvent(new Event("afterprint")));
      await expect(days(page)).toHaveCount(PAGE);

      // The Print button: what is on the page at the moment print() is called.
      await page.evaluate(() => {
        const w = window as unknown as { printed?: number };
        window.print = () => { w.printed = document.querySelectorAll(".runlog-day").length; window.dispatchEvent(new Event("afterprint")); };
      });
      await page.getByRole("button", { name: "Print", exact: true }).click();
      await expect.poll(() => page.evaluate(() => (window as unknown as { printed?: number }).printed)).toBe(total);
      await expect(days(page)).toHaveCount(PAGE);

      // The browser's own print, which only sends the events.
      await page.evaluate(() => { (window as unknown as { own?: number }).own = 0; });
      await page.pdf();
      expect(await page.evaluate(() => (window as unknown as { own?: number }).own)).toBe(total);
    });

    test("the short page comes back when the browser never says the print is over", async ({ page, baseURL }) => {
      await page.addInitScript(() => { window.print = () => {}; });
      await history(page, baseURL!);
      const { total } = await showing(page);
      await page.getByRole("button", { name: "Print", exact: true }).click();
      await expect(days(page)).toHaveCount(total);
      await expect.soft(line(page)).toHaveText(ALL);
      await expect.soft(older(page)).toHaveCount(0);
      await page.keyboard.press("Shift");
      await expect(days(page)).toHaveCount(PAGE);
      await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);
      await expect(older(page)).toBeVisible();
    });

    test("the daily log pages the same way, and Back returns to the day the reader left", async ({ page, baseURL }) => {
      await history(page, baseURL!, "/history?view=daily");
      const rows = page.locator(".daily-log__day");
      const first = await showing(page);
      await expect(rows).toHaveCount(first.shown);
      await reachTheEnd(page);
      await expect.poll(async () => (await showing(page)).shown).toBeGreaterThan(first.shown);
      await reachTheEnd(page);
      await expect.poll(async () => (await showing(page)).shown).toBeGreaterThan(first.shown + PAGE);
      // Short rows: one page may not fill the distance, and the next follows.
      await noMoreDays(page);
      const { shown } = await showing(page);
      await expect(rows).toHaveCount(shown);

      const day = rows.nth(shown - 5);
      const date = await day.locator("time").innerText();
      const key = await day.locator("time").getAttribute("datetime");
      await day.locator("summary").click();
      const sessions = day.getByRole("link", { name: "This day in the run log →", exact: true });
      await day.evaluate((e) => e.scrollIntoView({ block: "center", behavior: "instant" }));
      const y = await stopped(page);
      expect(y).toBeGreaterThan(900);
      await sessions.evaluate((e: HTMLElement) => e.click());
      await expect(page).toHaveURL(new RegExp(`date=${key}`));
      await expect(days(page)).toHaveCount(1);
      await page.goBack();
      await expect(rows.filter({ hasText: date })).toBeInViewport();
      await expect.poll(async () => Math.abs((await scrollY(page)) - y)).toBeLessThan(2);

      // From another page too.
      await page.getByRole("link", { name: "History retention", exact: true }).evaluate((e: HTMLElement) => e.click());
      await expect(page).toHaveURL(/\/settings/);
      await page.goBack();
      await expect(rows.filter({ hasText: date })).toBeInViewport();
      await expect.poll(async () => Math.abs((await scrollY(page)) - y)).toBeLessThan(2);
    });

    test("Back into a page that loads anew finds the day once the older ones are there", async ({ page, baseURL }) => {
      let hold: Promise<void> | undefined, letGo = () => {};
      await page.route(/\/api\/irrigation\/history\?days=0(&|$)/, async (route) => {
        await hold;
        await route.continue();
      });
      await open(page, "/history?view=daily", baseURL!);
      const rows = page.locator(".daily-log__day");
      await expect(page.locator(".log-end .btn--loading")).toHaveCount(0);
      for (let i = 0; i < 3; i++) {
        const { shown } = await showing(page);
        await reachTheEnd(page);
        await expect.poll(async () => (await showing(page)).shown).toBeGreaterThan(shown);
      }
      await noMoreDays(page);
      const { shown } = await showing(page);
      const day = rows.nth(shown - 5);
      const date = await day.locator("time").innerText();
      await day.evaluate((e) => e.scrollIntoView({ block: "center", behavior: "instant" }));
      const y = await stopped(page);

      await page.getByRole("link", { name: "History retention", exact: true }).evaluate((e: HTMLElement) => e.click());
      await expect(page).toHaveURL(/\/settings/);
      // Past a page of its own document the way back is a load, not a turn of
      // the program.
      await page.goto("/about", { waitUntil: "domcontentloaded" });
      hold = new Promise((resolve) => { letGo = resolve; });
      await page.evaluate(() => history.go(-2));
      await page.waitForURL(/\/history\?view=daily/, { waitUntil: "domcontentloaded" });
      await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
      await expect(page.locator(".log-end .btn--loading")).toHaveCount(1);
      await expect(rows).toHaveCount(PAGE);
      letGo();
      await expect(rows.filter({ hasText: date })).toBeInViewport();
      await expect.poll(async () => Math.abs((await scrollY(page)) - y)).toBeLessThan(2);
      expect((await showing(page)).shown).toBeGreaterThanOrEqual(shown);
    });

    test("Back before the program is up opens the page it goes to, and leaving asks for nothing", async ({ page, baseURL }) => {
      const errors: string[] = [];
      page.on("console", (message) => { if (message.type() === "error") errors.push(message.text().slice(0, 300)); });
      await open(page, "/history?view=daily", baseURL!);
      const asked: string[] = [];
      page.on("request", (request) => { if (/\/irrigation\/(history|accuracy)/.test(request.url())) asked.push(request.url()); });
      await page.getByRole("link", { name: "History retention", exact: true }).evaluate((e: HTMLElement) => e.click());
      await expect(page).toHaveURL(/\/settings/);
      await expect(page.locator(".daily-log__day")).toHaveCount(0);
      await still(async () => { await drawn(page); return asked.length; });
      expect(asked).toEqual([]);

      let letGo = () => {};
      const hold = new Promise<void>((resolve) => { letGo = resolve; });
      await page.route(/\.wasm$/, async (route) => { await hold; await route.continue(); });
      await page.reload({ waitUntil: "domcontentloaded" });
      const loaded = page.waitForResponse((r) => r.request().resourceType() === "document" && r.url().includes("/history?view=daily"));
      await page.evaluate(() => history.back());
      await loaded;
      letGo();
      await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
      await expect(page.locator(".daily-log__day").first()).toBeVisible();
      expect(await page.evaluate(() => document.cookie)).not.toContain("localsky_plain");
      expect(errors).toEqual([]);
    });

    test("past the log nothing is added until the reader asks", async ({ page, baseURL }) => {
      await history(page, baseURL!);
      const { total } = await showing(page);
      // The End key goes past the line to what is below; then up again to it.
      await page.keyboard.press("End");
      await expect.poll(() => page.evaluate(() =>
        document.documentElement.scrollHeight - window.innerHeight - window.scrollY)).toBeLessThan(2);
      await looked(page);
      await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);
      for (let i = 0; i < 60 && (await line(page).boundingBox())!.y < 200; i++) {
        await page.evaluate(() => window.scrollBy({ top: -250, behavior: "instant" }));
        await drawn(page);
      }
      await expect(line(page)).toBeInViewport();
      await looked(page);
      await expect(line(page)).toHaveText(`Showing ${PAGE} of ${total} days`);
      // The new days take the place of the line; the page does not move.
      const y = await scrollY(page);
      await older(page).click();
      await expect(line(page)).toHaveText(`Showing ${2 * PAGE} of ${total} days`);
      expect(await scrollY(page)).toBe(y);
      await expect(days(page).nth(PAGE)).toBeInViewport();
    });
  });
}
