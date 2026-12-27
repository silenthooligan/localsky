import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import visualDemo from "./fixtures/visual-demo.json";
import { LIVE, live, startEmpty } from "./fixtures/live";

// A zone's detail stays open for minutes while the yard reports every few
// seconds. An update writes the number that changed. It does not draw the
// charts again, close what the reader has opened or take the focus away.

test.use({ serviceWorkers: "block" });
test.afterEach(({ page }) => page.unrouteAll({ behavior: "ignoreErrors" }));

const DESKTOP = { viewport: { width: 1280, height: 900 }, isMobile: false };
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true };

/** Opens `path` in the recorded yard. */
async function open(page: Page, path: string) {
  const answers = structuredClone(visualDemo.responses) as Record<string, any>;
  const yard = answers["/api/irrigation/snapshot"];
  const asked = { updates: 0, reports: 0 };
  await startEmpty(page);
  await page.clock.setFixedTime(new Date(visualDemo.now));
  await page.route("**/api/**", async (route) => {
    if (route.request().method() !== "GET") return route.abort();
    const url = new URL(route.request().url());
    if (LIVE.test(url.pathname)) {
      asked.updates += 1;
      return route.fulfill(live({ irrigation: yard }));
    }
    const key = url.pathname.replace("/api/v1/", "/api/") + url.search;
    if (key === "/api/irrigation/tuning") asked.reports += 1;
    return answers[key] === undefined ? route.continue() : route.fulfill({ json: answers[key] });
  });
  await page.goto(path, { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  return {
    zone: yard.zones.find((zone: any) => zone.slug === "back_yard"),
    front: yard.zones.find((zone: any) => zone.slug === "front_yard"),
    asked,
    /** The page has read an update when it asks for the one after it. */
    async update() {
      yard.last_refresh_epoch += 30;
      yard.next_run_epoch += 30;
      const before = asked.updates;
      await expect.poll(() => asked.updates, { timeout: 15_000 }).toBeGreaterThan(before + 1);
    },
  };
}

const detail = (page: Page) => page.locator(".zone-detail");
const planned = (page: Page) =>
  detail(page).locator(".zone-detail__stats > div").filter({ hasText: "Planned" }).locator("dd");
const section = (page: Page, label: string) => detail(page).locator("details").filter({ hasText: label });
/** Keeps what is asked of a valve until the test answers it. */
async function holdRuns(page: Page) {
  const runs: { zone: string; seconds: number; answer: (status: number) => void }[] = [];
  await page.route(/\/api\/(v1\/)?irrigation\/action$/, async (route) => {
    const { zone, seconds } = route.request().postDataJSON();
    const status = await new Promise<number>((answer) => runs.push({ zone, seconds, answer }));
    await route.fulfill(status === 200
      ? { json: { ok: true, dispatched: "controller:demo_controller" } }
      : { status, json: { error: "controller_unreachable" } });
  });
  return runs;
}
/** Its two charts and the tuning report are the last to arrive. */
async function complete(page: Page) {
  await expect(detail(page).locator(".ui-line-chart")).toHaveCount(2);
  await expect(section(page, "Data notes")).toBeVisible();
}

for (const { name, path, screen } of [
  { name: "beside the list", path: "/zones", screen: DESKTOP },
  { name: "on a page of its own", path: "/zones/back_yard", screen: PHONE },
]) test.describe(name, () => {
  test.use(screen);

  test("an update writes its number and leaves the rest alone", async ({ page }) => {
    test.setTimeout(60_000);
    const { zone, asked, update } = await open(page, path);
    await complete(page);
    await expect(planned(page)).toHaveText("60 min");

    for (const label of ["Data notes", "How the estimate works"]) {
      await section(page, label).locator("summary").click();
      await expect(section(page, label)).toHaveAttribute("open", "");
    }
    const chart = detail(page).locator(".ui-line-chart__plot").first();
    await chart.focus();
    const parts = await detail(page).evaluate((root) => {
      const parts = root.querySelectorAll("h1, h2, h3, section, details, button, .zone-detail__stats > div, .stat-tile, .ui-line-chart");
      parts.forEach((part) => part.setAttribute("data-mine", ""));
      return parts.length;
    });
    const stillThere = async () => {
      await expect(detail(page).locator("[data-mine]")).toHaveCount(parts);
      await expect(section(page, "Data notes")).toHaveAttribute("open", "");
      await expect(section(page, "How the estimate works")).toHaveAttribute("open", "");
      await expect(chart).toBeFocused();
    };

    zone.planned_run_seconds = 1500;
    await expect(planned(page)).toHaveText("25 min", { timeout: 15_000 });
    await stillThere();

    // Nothing the page shows is new here. The report is not asked for either.
    await detail(page).evaluate((root) => {
      const drawn = ((window as any).drawn = [] as string[]);
      new MutationObserver((changes) => changes.forEach((change) => drawn.push(change.target.nodeName)))
        .observe(root, { subtree: true, childList: true, characterData: true, attributes: true });
    });
    const { reports } = asked;
    await update();
    expect(await page.evaluate(() => (window as any).drawn)).toEqual([]);
    expect(asked.reports).toBe(reports);
    await stillThere();
  });
});

test.describe("beside the list", () => {
  test.use(DESKTOP);

  test("the page has one title, and the zone's sections are below its name", async ({ page }) => {
    await open(page, "/zones");
    await complete(page);
    await expect(page.locator("h1")).toHaveText(["Zones"]);
    await expect(detail(page).locator("h2:visible")).toHaveText(["Back Yard"]);
    await expect(detail(page).locator("h3.zone-detail__panel-title").first()).toHaveText(/^Soil model/);
  });

  test("each zone keeps its own minutes, and its own start until its own answer", async ({ page }) => {
    test.setTimeout(60_000);
    const { front } = await open(page, "/zones");
    const runs = await holdRuns(page);
    const status = detail(page).locator(".zone-detail__status");
    const minutes = detail(page).locator(".ui-stepper__value");
    const runNow = detail(page).getByRole("button", { name: "Run now" });
    const more = detail(page).getByRole("button", { name: "Increase", exact: true });
    const choose = async (name: string) => {
      await page.getByRole("button", { name: `Open ${name} details`, exact: true }).click();
      await expect(detail(page).locator(".zone-detail__name")).toHaveText(name);
    };

    await choose("Back Yard");
    await expect(minutes).toHaveText("10 min");
    await more.click();
    await expect(minutes).toHaveText("11 min");
    await runNow.click();
    await expect(status).toHaveText("STARTING\u2026");

    // The next zone starts from its own minutes, and says nothing of a start.
    await choose("Front Yard");
    await expect(minutes).toHaveText("10 min");
    await expect(status).not.toHaveText("STARTING\u2026");
    await more.click();
    await more.click();
    await runNow.click();
    await expect(status).toHaveText("STARTING\u2026");
    await expect.poll(() => runs.map(({ zone, seconds }) => [zone, seconds]))
      .toEqual([["back_yard", 660], ["front_yard", 720]]);

    // The first zone still waits for its own answer. When that is a no, it is
    // the first zone that stops waiting, and the second goes on.
    await choose("Back Yard");
    await expect(status).toHaveText("STARTING\u2026");
    await expect(minutes).toHaveText("11 min");
    runs[0].answer(502);
    await expect(page.locator(".ui-toast").filter({ hasText: "Zone command failed" })).toBeVisible();
    await expect(status).not.toHaveText("STARTING\u2026");
    await expect(runNow).toBeEnabled();
    await choose("Front Yard");
    await expect(status).toHaveText("STARTING\u2026");
    await expect(minutes).toHaveText("12 min");

    // "Running" is what the controller reports.
    runs[1].answer(200);
    front.running = true;
    front.running_known = true;
    await expect(status).toHaveText("RUNNING", { timeout: 15_000 });
    await choose("Back Yard");
    await expect(status).not.toHaveText(/STARTING|RUNNING/);
  });
});

test.describe("on a phone", () => {
  test.use(PHONE);

  test("the page has one title, and the zone's sections are below its name", async ({ page }) => {
    await open(page, "/zones/back_yard");
    await complete(page);
    await expect(page.locator("h1")).toHaveText(["Back Yard"]);
    await expect(detail(page).locator("h2.zone-detail__panel-title").first()).toHaveText(/^Soil model/);
  });

  test("another address shows the other zone, in full", async ({ page }) => {
    await open(page, "/zones/front_yard");
    await complete(page);
    await expect(detail(page).locator(".zone-detail__name")).toHaveText("Front Yard");
    const front = await detail(page).innerText();

    await page.goto("/zones/back_yard", { waitUntil: "domcontentloaded" });
    await complete(page);
    await expect(detail(page).locator(".zone-detail__name")).toHaveText("Back Yard");
    expect(await detail(page).innerText()).not.toBe(front);
    await page.evaluate(() => {
      history.pushState({}, "", "/zones/front_yard");
      dispatchEvent(new PopStateEvent("popstate"));
    });
    await expect.poll(() => detail(page).innerText()).toBe(front);
  });

  test("the list does not build the pane it has no room for", async ({ page }) => {
    await open(page, "/zones");
    await expect(page.locator(".zone-card").first()).toBeVisible();
    await expect(detail(page)).toHaveCount(0);
  });
});
