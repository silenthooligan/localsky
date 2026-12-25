import { expect, test } from "@playwright/test";
import type { Page, TestInfo } from "@playwright/test";
import visualDemo from "./fixtures/visual-demo.json";
import { installClock } from "./fixtures/fake-clock";
import { LIVE, live, liveFrom, startEmpty } from "./fixtures/live";

// What a home sees that has no weather station and no sprinklers, that a home
// with both loses nothing, and what every page says when something stops.

test.use({ serviceWorkers: "block", timezoneId: "America/New_York", locale: "en-US" });

type Answers = Record<string, any>;
// The second the recorded answers were taken, 21:16 in the home's time zone.
const NOW = Date.parse(visualDemo.now) / 1000;
const HOUR = 3600;
const NO_RUNS = { from_epoch: NOW - 30 * 24 * HOUR, to_epoch: NOW, runs: [], daily: [] };
const WAITING = "Waiting for your station's first report.";

/** The recorded home: a station and zones. */
const withStation = (): Answers => {
  const answers = structuredClone(visualDemo.responses) as Answers;
  answers["/api/snapshot"].station_configured = true;
  return answers;
};

/** The same place without a station: one weather service reports, and what it
 *  does not know is null. */
const withoutStation = (): Answers => {
  const answers = withStation();
  Object.assign(answers["/api/snapshot"], {
    has_live_station: false, station_configured: false, last_packet_epoch: 0,
    station_serial: "", hub_serial: "", source_label: "nws",
    wind_avg_mph: 7, wind_dir_deg: 225, wind_lull_mph: null, wind_gust_mph: null,
    rapid_wind_mph: null, rapid_wind_dir: null, illuminance_lx: null,
    rain_in_last_min: null, battery_v: null, battery_pct: null,
  });
  answers["/api/forecast/snapshot"].source_label = "nws";
  Object.assign(answers["/api/health"], {
    sources: [source("nws", "active", 46), source("open_meteo", "standby", 46)],
    conditions: ["Air temperature", "Humidity", "Wind", "Rain"].map((field) => ({ field, source: "National Weather Service" })),
  });
  Object.assign(answers["/api/irrigation/snapshot"], {
    current_weather: {}, field_sources: { air_temp_f: "nws", wind_mph: "nws" },
  });
  return answers;
};

/** Neither a station nor sprinklers. */
const weatherOnly = (): Answers => {
  const answers = withoutStation();
  Object.assign(answers["/api/irrigation/snapshot"], {
    zones: [], water_plan: [], zone_verdicts: [], water_budgets: [], soil_forecasts: [],
    seven_day_verdicts: [],
  });
  answers["/api/info"].has_irrigation = false;
  for (const key of Object.keys(answers)) if (key.startsWith("/api/irrigation/history")) answers[key] = NO_RUNS;
  return answers;
};

const source = (kind: string, status: string, quietFor: number) => ({
  id: kind, kind, enabled: true, status, last_seen_epoch: NOW - quietFor, stale_for_s: quietFor,
});

async function answer(page: Page, answers: Answers) {
  await startEmpty(page);
  await page.clock.setFixedTime(new Date(visualDemo.now));
  await page.route("**/api/**", async (route) => {
    const url = new URL(route.request().url());
    const key = url.pathname.replace("/api/v1/", "/api/") + url.search;
    if (key === "/api/live/stream") return route.fulfill(liveFrom(answers));
    return route.request().method() !== "GET" || answers[key] === undefined
      ? route.continue() : route.fulfill({ json: answers[key] });
  });
}

async function open(page: Page, path: string) {
  await page.goto(path, { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
}

async function picture(page: Page, info: TestInfo, name: string) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(true);
  await page.screenshot({ path: info.outputPath(`${name}.png`), fullPage: true });
}

const banner = (page: Page, text: string | RegExp) => page.locator(".health-banner").filter({ hasText: text });

for (const screen of [
  { name: "a dark desktop", viewport: { width: 1280, height: 900 }, colorScheme: "dark" as const },
  { name: "a light phone", viewport: { width: 390, height: 844 }, colorScheme: "light" as const },
]) test.describe(`on ${screen.name}`, () => {
  test.use({ viewport: screen.viewport, colorScheme: screen.colorScheme });

  test("Weather without a station shows what is known and offers a station once", async ({ page }, info) => {
    await answer(page, weatherOnly());
    await open(page, "/");
    // The dial and the card above it tell the same wind.
    const wind = page.locator(".panel.wind");
    await expect(wind.locator(".compass")).toHaveAttribute("aria-label", "Wind from SW");
    await expect(wind.locator(".wind-bar")).toHaveCount(1);
    await expect(wind.locator(".wind-bar-mid .wind-bar-value")).toHaveText("7 mph");
    // No card and no row that only a station fills.
    await expect(page.locator(".panel.lightning")).toHaveCount(0);
    await expect(page.locator(".panel.rain")).not.toContainText("last min");
    await expect(page.locator(".panel.solar")).not.toContainText("illuminance");
    await expect(page.locator(".panel.pressure .trend")).toHaveCount(0);
    await expect(page.getByText(WAITING)).toHaveCount(0);
    // The readings it does have stay.
    await expect(page.locator(".panel.pressure .big-number").first()).toContainText(/\d/);
    await expect(page.locator(".panel.humidity .big-number")).toContainText(/\d/);

    const last = page.locator(".weather-observations > *").last();
    await expect(last).toHaveClass(/station-offer/);
    await expect(last.getByRole("heading")).toHaveText("What a weather station adds");
    await expect(last).toContainText("A sprinkler controller lets LocalSky water by this weather.");
    await expect(last.getByRole("link", { name: "Connect a station", exact: true }))
      .toHaveAttribute("href", /\/settings\?section=devices$/);

    // Names people know, never an id.
    await expect(page.locator(".forecast-daily .forecast-section-meta")).toContainText("National Weather Service");
    await expect(page.locator(".footer-station")).toHaveText("National Weather Service");
    await expect(page.locator("main")).not.toContainText(/open_meteo|\bnws\b|tempest_lan/);
    await picture(page, info, "weather-only");
  });

  test("Sensors without a station leads with what is read now", async ({ page }, info) => {
    await answer(page, weatherOnly());
    await open(page, "/sensors");
    const list = page.getByRole("complementary", { name: "Sensors", exact: true });
    await expect(list.locator(".sensors-list__group").first()).toHaveText("Right now");
    await expect(list.locator(".sensor-row").first()).toContainText("from weather services");
    await expect(list).toContainText("National Weather Service");
    await expect(list).not.toContainText(/open_meteo|\bnws\b|tempest/i);
    await expect(page.locator("main")).not.toContainText("no packet yet");
    // The way to add a source comes after the readings.
    const first = (await list.locator(".sensor-row").first().boundingBox())!;
    const add = (await page.getByRole("button", { name: "Add a data source", exact: true }).boundingBox())!;
    expect(add.y).toBeGreaterThan(first.y + first.height);
    await picture(page, info, "sensors-weather-only");
  });

  test("pages about zones and runs say once that there are none", async ({ page }, info) => {
    await answer(page, weatherOnly());
    for (const path of ["/irrigation", "/zones"]) {
      await open(page, path);
      const empty = page.locator(".ui-empty");
      await expect(empty).toHaveCount(1);
      await expect(page.getByText(/No zones yet/)).toHaveCount(1);
      await expect(empty.getByRole("link")).toHaveText("Add a controller");
      await expect(page.locator(".zones-kpis, .zones-detail, .quick-run-entry")).toHaveCount(0);
      await picture(page, info, `empty-${path.slice(1)}`);
    }
    await open(page, "/history");
    const empty = page.locator(".ui-empty");
    await expect(empty.getByRole("heading")).toHaveText("No watering recorded yet");
    await expect(empty).toContainText("Once LocalSky controls your sprinklers");
    await expect(empty.getByRole("link")).toHaveText("Add a controller");
    for (const gone of [".history-views", ".hist-panel", ".hist-kpis", ".hist-insights-heading", ".hist-page__tools"]) {
      await expect(page.locator(gone).first()).toBeHidden();
    }
    await picture(page, info, "empty-history");
  });

  test("a home with a station loses nothing", async ({ page }, info) => {
    const answers = withStation();
    await answer(page, answers);
    // The second time as a server from before `station_configured` answers.
    for (const told of [true, false]) {
      if (!told) delete answers["/api/snapshot"].station_configured;
      await open(page, "/");
      await expect(page.locator(".panel.lightning")).toBeVisible();
      for (const bar of ["cool", "mid", "hot", "live"]) {
        await expect(page.locator(`.wind-bar-${bar} .wind-bar-value`)).toHaveText(/\d/);
      }
      await expect(page.locator(".panel.rain")).toContainText("last min");
      await expect(page.locator(".panel.solar")).toContainText("illuminance");
      await expect(page.locator(".panel.pressure .trend")).toBeVisible();
      await expect(page.locator(".station-offer")).toHaveCount(0);
      await expect(page.getByText(WAITING)).toHaveCount(0);
      await expect(page.locator(".health-banner")).toHaveCount(0);
    }
    await picture(page, info, "with-station");
    await open(page, "/zones");
    await expect(page.locator(".zones-kpis .stat-tile")).toHaveCount(6);
    await expect(page.getByText("Back Yard", { exact: true }).first()).toBeVisible();
  });

  test("a silent controller is said on every page, with since when and what to do", async ({ page }, info) => {
    const answers = withStation();
    answers["/api/irrigation/snapshot"].silent_controllers = [{ id: "demo_controller", since_epoch: NOW - 2 * HOUR }];
    await answer(page, answers);
    for (const path of ["/", "/irrigation", "/zones"]) {
      await open(page, path);
      const note = banner(page, "The sprinkler controller has not answered since");
      await expect(note).toBeVisible();
      await expect(note).toContainText(/since (19:16|7:16 PM)\./);
      await expect(note).toContainText("Its zones cannot be watered until it answers.");
      await expect(note).toContainText("Check that it has power and a network connection.");
      await expect(note.getByRole("link")).toHaveAttribute("href", /\/settings\?section=devices$/);
    }
    // Nobody knows whether a zone runs, so the page does not count none.
    await expect(page.locator(".zones-kpis .stat-tile").filter({ hasText: "Running" }).locator(".stat-tile__value")).toHaveText("-");
    await picture(page, info, "controller-silent");
  });

  test("every source silent for an hour is said, with what watering does", async ({ page }, info) => {
    const answers = withStation();
    Object.assign(answers["/api/health"], { uptime_s: 90_000, sources: [
      source("open_meteo", "offline", 3 * HOUR), source("tempest_udp", "active", 2 * HOUR),
    ] });
    await answer(page, answers);
    await open(page, "/");
    const note = banner(page, "No weather source has reported since");
    await expect(note).toBeVisible();
    await expect(note).toContainText(/since (19:16|7:16 PM), so the readings are old\./);
    await expect(note).toContainText("LocalSky waters by its last forecast for up to six hours, then skips watering until a source answers.");
    await expect(note).toContainText("Check that the LocalSky server has internet.");
    await expect(page.locator("main")).not.toContainText("No rain source");
    await picture(page, info, "sources-silent");
    await note.getByRole("button", { name: "Dismiss health warning" }).click();
    await expect(note).toHaveCount(0);
  });
});

test("a controller that misses one answer is no news", async ({ page }) => {
  const answers = withStation();
  answers["/api/irrigation/snapshot"].silent_controllers = [{ id: "demo_controller", since_epoch: NOW - 10 }];
  await answer(page, answers);
  await open(page, "/irrigation");
  await expect(page.locator(".irrigation-overview")).toBeVisible();
  await expect(page.locator(".health-banner")).toHaveCount(0);
});

test("a station that is set up and has not reported keeps its cards", async ({ page }) => {
  const answers = withoutStation();
  answers["/api/snapshot"].station_configured = true;
  await answer(page, answers);
  await open(page, "/");
  await expect(page.locator(".panel.lightning")).toContainText(WAITING);
  await expect(page.locator(".panel.wind")).toContainText(WAITING);
  await expect(page.locator(".wind-bar-cool .wind-bar-value")).toHaveText("—");
  await expect(page.locator(".station-offer")).toHaveCount(0);
});

test("a station that stopped an hour ago is not called live", async ({ page }) => {
  const answers = withStation();
  await answer(page, answers);
  const chip = page.locator(".sensor-row").first().locator(".status-chip");
  await open(page, "/sensors");
  await expect(chip).toHaveText("live");
  answers["/api/snapshot"].last_packet_epoch = NOW - 2 * HOUR;
  await open(page, "/sensors");
  await expect(chip).toHaveText("not reporting");
});

test("sprinklers without a station are not offered a controller", async ({ page }) => {
  await answer(page, withoutStation());
  await open(page, "/");
  await expect(page.locator(".station-offer")).toBeVisible();
  await expect(page.locator(".station-offer")).not.toContainText("sprinkler controller");
});

test("a weather-only home is not told about watering when its sources are silent", async ({ page }) => {
  const answers = weatherOnly();
  Object.assign(answers["/api/health"], { uptime_s: 90_000, sources: [source("nws", "offline", 2 * HOUR)] });
  await answer(page, answers);
  await open(page, "/");
  const note = banner(page, "No weather source has reported since");
  await expect(note).toBeVisible();
  await expect(note).not.toContainText("watering");
});

test("without internet the station goes on and the forecast says since when it is silent", async ({ page }) => {
  const answers = withStation();
  Object.assign(answers["/api/forecast/snapshot"], { source_reachable: false, source_label: "open_meteo", last_refresh_epoch: NOW - 3 * HOUR });
  Object.assign(answers["/api/health"], { uptime_s: 90_000, sources: [
    source("open_meteo", "offline", 3 * HOUR), source("tempest_udp", "active", 20),
  ] });
  await answer(page, answers);
  await open(page, "/");
  await expect(page.locator(".forecast-daily .forecast-section-meta")).toHaveText(/^Open-Meteo unreachable since (18:16|6:16 PM)$/);
  await expect(page.locator(".panel.humidity .big-number")).toContainText(/\d/);
  await expect(page.locator(".health-banner")).toHaveCount(0);
});

for (const away of [
  { name: "a device without a network", path: "/zones", offline: true,
    says: "This device is offline.", then: "LocalSky keeps watering without this device." },
  { name: "a server that is away", path: "/", offline: false,
    says: "LocalSky is not answering.", then: "no watering starts while the server is off." },
]) {
  test(`${away.name} is told apart, and the notice goes when the values come back`, async ({ page, context }, info) => {
    await installClock(page);
    let gone = false;
    let sent = 0;
    await page.route(LIVE, async (route) => {
      if (gone) return route.abort();
      sent += 1;
      const yard = structuredClone(visualDemo.responses["/api/irrigation/snapshot"]) as Record<string, unknown>;
      return route.fulfill(live({ irrigation: yard }));
    });
    await open(page, away.path);
    await expect.poll(() => sent).toBeGreaterThan(0);
    const note = banner(page, away.says);
    await expect(note).toHaveCount(0);

    gone = true;
    if (away.offline) await context.setOffline(true);
    // The page looks every 15 seconds: once to see that the stream is gone,
    // and twice before it says so.
    for (let i = 0; i < 5; i++) await page.clock.fastForward(16_000);
    await expect(note).toBeVisible();
    await expect(note).toContainText(/This page shows the values from ([A-Z][a-z]+ \d+, )?\d{1,2}:\d{2}/);
    await expect(note).toContainText(away.then);
    await page.screenshot({ path: info.outputPath("lost.png"), fullPage: true });

    gone = false;
    if (away.offline) await context.setOffline(false);
    await page.clock.fastForward(31_000);
    await expect(note).toHaveCount(0);
  });
}
