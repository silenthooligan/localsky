import visualDemo from "./fixtures/visual-demo.json";
import { test, expect, Page, TestInfo } from "@playwright/test";
import { live, startEmpty } from "./fixtures/live";

// A rain gauge that resets its daily total at a set time: the field on each
// mapping form, and the notice that proposes the time. Every write is
// intercepted; nothing reaches a source or a valve.
test.use({ serviceWorkers: "block" });

// 09:02 on 10 June 2026 in Sydney.
const FELL_AT = Date.UTC(2026, 5, 9, 23, 2) / 1000;

const mqtt = {
  id: "paddock", kind: "mqtt", enabled: true, priority: 80,
  config: { broker_host: "192.0.2.10", broker_port: 1883, subscriptions: [
    { topic: "paddock/temperature", field: "air_temp_f", json_path: null, zone_slug: null, scale: 1, offset: 0 },
    { topic: "paddock/rain", field: "rain_today_in", json_path: null, zone_slug: null, scale: 1, offset: 0 },
  ] },
};

async function fixture(page: Page, source: any, fell: number | null = null) {
  let stored: any = {
    schema_version: 3,
    deployment: { location: { lat: -33.87, lon: 151.21 }, units: "metric", timezone: "Australia/Sydney" },
    sources: [source], controllers: [], zones: {},
  };
  const responses = visualDemo.responses as Record<string, any>;
  const irrigation = { ...responses["/api/irrigation/snapshot"], zones: [],
    timezone: "Australia/Sydney", restart_required: false, restart_reasons: [] };
  const writes: any[] = [];
  // The server forgets the fall once a time is saved.
  const weather = () => {
    const suspect = fell !== null && writes.length === 0;
    return { ...responses["/api/snapshot"],
      rain_today_suspect_source: suspect ? source.id : null,
      rain_today_suspect_epoch: suspect ? fell : null };
  };
  const unexpected: string[] = [];
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(error.message));
  await startEmpty(page);
  await page.route("**/api/**", async route => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace("/api/v1/", "/api/");
    if (path === "/api/config" && request.method() === "PUT") {
      stored = request.postDataJSON();
      writes.push(stored);
      return route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
    }
    if (!["GET", "HEAD"].includes(request.method())) {
      unexpected.push(`${request.method()} ${path}`);
      return route.fulfill({ status: 409, json: { error: "Unexpected fixture write" } });
    }
    if (path === "/api/config") return route.fulfill({ json: stored });
    if (path === "/api/irrigation/snapshot") return route.fulfill({ json: irrigation });
    if (path === "/api/live/stream") return route.fulfill(live({ irrigation, weather: weather() }));
    if (path === "/api/config/source_catalog") return route.fulfill({ json: { lat: -33.87, lon: 151.21, cloud_sources: [] } });
    if (path === "/api/devices") return route.fulfill({ json: stored.sources.map((s: any) => ({
      id: `source:${s.id}`, source_id: s.id, source_kind: s.kind, name: "Paddock gauge",
      kind: "weather_gateway", origin: "native", online: true, enabled: s.enabled, children: [],
    })) });
    if (path === "/api/snapshot") return route.fulfill({ json: weather() });
    return route.continue();
  });
  const open = async () => {
    await page.goto("/settings?section=devices", { waitUntil: "domcontentloaded" });
    await page.waitForFunction(() => document.documentElement.dataset.hydrated === "true");
    await expect(page.getByText("Paddock gauge", { exact: true })).toBeVisible();
  };
  const edit = async () => {
    await page.getByRole("button", { name: "Edit Paddock gauge", exact: true }).click();
    await expect(page.locator(".source-editor__title")).toBeVisible();
    await expect(save(page)).toHaveCount(0); // it comes with the first change
  };
  return { writes, unexpected, errors, open, edit };
}

const resetsAt = (page: Page) => page.getByRole("combobox", { name: "Resets at", exact: true });
const resetTime = (page: Page) => page.getByRole("textbox", { name: "Reset time", exact: true });
const save = (page: Page) => page.getByRole("button", { name: "Save changes", exact: true });
const shot = (page: Page, testInfo: TestInfo, name: string) =>
  page.screenshot({ path: testInfo.outputPath(`${name}.jpg`), type: "jpeg", quality: 75, fullPage: true });
const fits = (page: Page) => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1);

for (const width of [1280, 390]) {
  test(`the notice fills in the time a gauge was seen to reset at ${width}px`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width, height: 900 });
    const f = await fixture(page, mqtt, FELL_AT);
    await f.open();
    const notice = page.locator(".rain-fall-notice");
    await expect(notice).toContainText(/went down at (09:02|9:02 AM)\. If your gauge resets its daily total at a set time, tell LocalSky when\./);
    expect(await fits(page)).toBe(true);
    await shot(page, testInfo, `rain-notice-${width}`);
    await notice.getByRole("button", { name: /^Fill in (09:00|9:00 AM) as the reset time$/ }).click();
    await expect(resetTime(page)).toHaveValue("09:00");
    await expect(resetTime(page)).toBeFocused();
    // Scrolled to the middle of the room above the save bar, which the page
    // keeps free as scroll padding, or as far as the page goes, and not under a
    // bar or another control.
    await expect.poll(() => resetTime(page).evaluate(el => {
      const box = el.getBoundingClientRect();
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
      const room = innerHeight - (parseFloat(getComputedStyle(document.documentElement).scrollPaddingBottom) || 0);
      const atTheEnd = scrollY + innerHeight >= document.documentElement.scrollHeight - 1;
      const there = Math.abs(y - room / 2) < 5 || (atTheEnd && y > room / 2 && box.bottom < room);
      return there && document.elementFromPoint(x, y) === el;
    })).toBe(true);
    await page.screenshot({ path: testInfo.outputPath(`rain-filled-view-${width}.jpg`), type: "jpeg", quality: 75 });
    expect(f.writes).toHaveLength(0); // the user confirms with Save
    expect(await fits(page)).toBe(true);
    await shot(page, testInfo, `rain-notice-filled-${width}`);
    await save(page).click();
    await expect.poll(() => f.writes.length).toBe(1);
    const [temperature, rain] = f.writes[0].sources[0].config.subscriptions;
    expect(rain.resets_at).toBe("09:00");
    expect(temperature).not.toHaveProperty("resets_at");
    await expect(page.getByText("Paddock gauge", { exact: true })).toBeVisible();
    await expect(notice).toHaveCount(0);
    expect(f.unexpected).toEqual([]);
    expect(f.errors).toEqual([]);
  });

  test(`a reset time is set by keyboard, checked at the field and kept at ${width}px`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width, height: 900 });
    const f = await fixture(page, mqtt);
    await f.open();
    await f.edit();
    // Two mappings, and only Rain today has the field.
    await expect(page.locator(".form-row")).toHaveCount(2);
    await expect(resetsAt(page)).toHaveCount(1);
    await expect(resetsAt(page)).toHaveValue("midnight");
    await expect(resetTime(page)).toHaveCount(0);
    const reading = page.locator(".form-row").nth(1).getByRole("combobox", { name: "Reading", exact: true });
    await reading.selectOption("wind_mph");
    await expect(resetsAt(page)).toHaveCount(0);
    await reading.selectOption("rain_today_in");
    await expect(resetsAt(page)).toHaveValue("midnight");
    await shot(page, testInfo, `rain-midnight-${width}`);

    await resetsAt(page).focus();
    await page.keyboard.press("ArrowDown");
    await expect(resetsAt(page)).toHaveValue("time");
    await expect(resetTime(page)).toHaveCount(1);
    await page.keyboard.press("Tab");
    await expect(resetTime(page)).toBeFocused();
    await page.keyboard.type("25:00");
    // Typing is not interrupted; the mistake is named on leaving the field.
    const reason = page.getByText("Use HH:MM, from 00:00 to 23:59. For example 09:00.", { exact: true });
    await expect(reason).toHaveCount(0);
    await page.keyboard.press("Tab");
    await expect(reason).toBeVisible();
    await expect(resetTime(page)).toHaveAttribute("aria-invalid", "true");
    expect(await fits(page)).toBe(true);
    await shot(page, testInfo, `rain-bad-time-${width}`);
    await save(page).focus();
    await page.keyboard.press("Enter");
    await expect(page.locator(".ui-save-bar__text--problem")).toContainText("The reset time under Rain today is not a time.");
    await shot(page, testInfo, `rain-save-refused-${width}`);
    expect(f.writes).toHaveLength(0);

    await resetTime(page).focus();
    await page.keyboard.press("Control+A");
    await page.keyboard.type("9:00");
    await page.keyboard.press("Tab");
    await expect(resetTime(page)).toHaveValue("09:00");
    await expect(reason).toHaveCount(0);
    await save(page).focus();
    await page.keyboard.press("Enter");
    await expect.poll(() => f.writes.length).toBe(1);
    expect(f.writes[0].sources[0].config.subscriptions[1].resets_at).toBe("09:00");

    await f.open();
    await f.edit();
    await expect(resetsAt(page)).toHaveValue("time");
    await expect(resetTime(page)).toHaveValue("09:00");
    await shot(page, testInfo, `rain-saved-${width}`);
    // Back to midnight leaves no trace in the config.
    await resetsAt(page).selectOption("midnight");
    await save(page).click();
    await expect.poll(() => f.writes.length).toBe(2);
    expect(JSON.stringify(f.writes[1])).not.toContain("resets_at");
    expect(f.unexpected).toEqual([]);
    expect(f.errors).toEqual([]);
  });
}

// The quarter hour before 09:12 is the time already set, so the button offers
// the minute of the fall.
test("the notice offers the minute of a fall when its quarter hour is already set", async ({ page }) => {
  const source = structuredClone(mqtt) as any;
  source.config.subscriptions[1].resets_at = "09:00";
  const f = await fixture(page, source, FELL_AT + 10 * 60);
  await f.open();
  const notice = page.locator(".rain-fall-notice");
  await expect(notice).toContainText(/went down at (09:12|9:12 AM), not at its reset time of (09:00|9:00 AM)\./);
  await notice.getByRole("button", { name: /^Fill in (09:12|9:12 AM) as the reset time$/ }).click();
  await expect(resetTime(page)).toHaveValue("09:12");
  await save(page).click();
  await expect.poll(() => f.writes.length).toBe(1);
  expect(f.writes[0].sources[0].config.subscriptions[1].resets_at).toBe("09:12");
  await expect(notice).toHaveCount(0);
  expect(f.unexpected).toEqual([]);
  expect(f.errors).toEqual([]);
});

const rainRow = [{ field: "rain_today_in", json_path: "rain", zone_slug: null, scale: 1, offset: 0 }];
for (const [kind, config, stored] of [
  ["http_webhook", { path: "/ingest/paddock", token: null, fields: rainRow }, (c: any) => c.fields[0].resets_at],
  ["rest_poll", { url: "http://192.0.2.11/now", method: "GET", fields: rainRow }, (c: any) => c.fields[0].resets_at],
  ["ha_passthrough", { base_url: "http://192.0.2.12:8123", bearer_token: "fixture-only",
    field_map: { rain_today_in: "sensor.paddock_rain" } }, (c: any) => c.rain_resets_at],
] as [string, any, (c: any) => string][]) {
  test(`the ${kind} form stores a reset time`, async ({ page }) => {
    const f = await fixture(page, { id: "paddock", kind, enabled: true, priority: 80, config });
    await f.open();
    await f.edit();
    await resetsAt(page).selectOption("time");
    await resetTime(page).fill("09:00");
    await save(page).click();
    await expect.poll(() => f.writes.length).toBe(1);
    expect(stored(f.writes[0].sources[0].config)).toBe("09:00");
    expect(f.unexpected).toEqual([]);
    expect(f.errors).toEqual([]);
  });
}
