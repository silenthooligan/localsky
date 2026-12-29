import AxeBuilder from "@axe-core/playwright";
import { test, expect, Page } from "@playwright/test";
import { LIVE, live, startEmpty } from "./fixtures/live";

// Settings, Devices: three views chosen with one control. The demo's own
// answers are used where they can be, with two gauges added whose rain total
// has a reset time, and every write is kept here.
test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });
// The page keeps reading while a test ends, and an answer cut off then is no fault.
// Only what comes after the last check is covered; an error before it still fails.
test.afterEach(({ page }) => page.unrouteAll({ behavior: "ignoreErrors" }));

const rain = (more: object) => ({ field: "rain_today_in", json_path: null, zone_slug: null, scale: 1, offset: 0, ...more });
const GAUGES = [
  { id: "paddock", kind: "mqtt", enabled: true, priority: 80, config: { broker_host: "192.0.2.10", broker_port: 1883, subscriptions: [
    { topic: "paddock/temperature", field: "air_temp_f", json_path: null, zone_slug: null, scale: 1, offset: 0 },
    { topic: "paddock/rain", ...rain({ resets_at: "09:00" }) },
  ] } },
  { id: "shed", kind: "rest_poll", enabled: true, priority: 70, config: { url: "http://192.0.2.11/now", method: "GET", fields: [rain({ json_path: "rain" })] } },
];
const NAMES: Record<string, string> = { paddock: "Paddock gauge", shed: "Shed gauge" };

async function fixture(page: Page, more: any[] = [], controller: object = {}) {
  let stored: any;
  let catalog: any;
  let refusal: object | null = null;
  const writes: any[] = [];
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await startEmpty(page);
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace("/api/v1/", "/api/");
    const own = async () => (await route.fetch()).json();
    // The server's config with the gauges, until something is saved.
    const config = async () => {
      if (!stored) {
        const seed = await (await route.fetch({ url: new URL("/api/config", request.url()).href })).json();
        seed.sources.push(...structuredClone([...GAUGES, ...more]));
        Object.assign(seed.controllers[0], controller);
        stored ??= seed;
      }
      return stored;
    };
    if (path === "/api/config" && request.method() === "PUT") {
      if (refusal) {
        const json = refusal;
        refusal = null;
        return route.fulfill({ status: 400, json });
      }
      stored = request.postDataJSON();
      writes.push(stored);
      return route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
    }
    if (!["GET", "HEAD"].includes(request.method())) return route.fulfill({ status: 409, json: { error: "Unexpected fixture write" } });
    if (path === "/api/config") return route.fulfill({ json: await config() });
    if (path === "/api/config/field_sources") {
      return route.fulfill({ json: { ...await own(), forecast_provider: (await config()).forecast_provider ?? null } });
    }
    if (path === "/api/devices") {
      const gauges = GAUGES.map((g) => ({ id: `source:${g.id}`, source_id: g.id, source_kind: g.kind, name: NAMES[g.id],
        model: g.kind === "mqtt" ? "MQTT" : "REST API", kind: g.kind === "mqtt" ? "virtual" : "weather_cloud", origin: "native",
        online: null, enabled: true, children: [{ id: `source:${g.id}:rain_today_in`, label: "Rain today", type: "sensor", role: "rain" }] }));
      return route.fulfill({ json: [...await own(), ...gauges] });
    }
    if (path === "/api/config/source_catalog") {
      catalog = await own();
      // As the server says it: whether a service has an entry, and whether that is on.
      const { sources } = await config();
      for (const service of catalog.cloud_sources) {
        const entries = sources.filter((s: any) => s.kind === service.kind);
        service.configured_present = entries.length > 0;
        service.already_configured = entries.some((s: any) => s.enabled);
      }
      return route.fulfill({ json: catalog });
    }
    if (path === "/api/health") {
      const health = await own();
      const now = Math.floor(Date.now() / 1000);
      return route.fulfill({ json: { ...health, sources: [
        ...(health.sources ?? []).map((s: any) => ({ ...s, last_seen_epoch: now - 130 })),
        ...GAUGES.map((g) => ({ id: g.id, kind: g.kind, enabled: true, last_seen_epoch: now - 250, stale_for_s: 250, status: "watching" })),
      ] } });
    }
    return route.continue();
  });
  // The next save is answered with this error, once.
  const refuse = (detail: string) => { refusal = { error: "config_write_failed", detail }; };
  return { writes, errors, refuse, catalog: () => catalog };
}

async function open(page: Page, path: string) {
  await page.goto(path, { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await page.evaluate(() => document.fonts.ready);
}
// The same promise as `readable` in stable-ux.spec.ts: it fits, and it can be read.
async function readable(page: Page) {
  await page.evaluate(async () => {
    await Promise.all(document.getAnimations()
      .filter((a) => a.effect?.getComputedTiming().endTime !== Infinity)
      .map((a) => a.finished.catch(() => {})));
  });
  expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), "horizontal overflow").toBe(false);
  const axe = await new AxeBuilder({ page }).include("#main-content").withTags(["wcag2a", "wcag2aa", "wcag21aa"]).analyze();
  expect(axe.violations.filter((v) => ["serious", "critical"].includes(v.impact ?? ""))).toEqual([]);
}
// The page's own column, without what the app pins to the window.
async function shot(page: Page, name: string) {
  const style = await page.addStyleTag({ content: "html::before, html::after, .mobile-app-bar, .mobile-tab-bar, .sidebar, .beta-fb { display: none !important }" });
  await page.locator(".settings-shell__detail").screenshot({ path: test.info().outputPath(`${name}.png`) });
  await style.evaluate((e) => (e as Element).remove());
}
const theme = (page: Page, value: string) => page.addInitScript((t) => localStorage.setItem("theme", t), value);

const DEVICES = "/settings?section=devices";
const view = (page: Page, name: string) => page.getByRole("radiogroup", { name: "Devices view" }).getByRole("radio", { name, exact: true });
const row = (page: Page, name: string) => page.locator(".device-row").filter({ has: page.getByText(name, { exact: true }) });
const provider = (page: Page, name: string | RegExp) => page.locator(".cloud-row").filter({ has: page.locator(".cloud-row__title", { hasText: name }) });
const filled = (page: Page) => page.locator("#main-content .btn--primary:visible, #main-content .ui-empty__cta:visible");

test("a device says On, or anything else, only when somebody reported it", async ({ page }) => {
  await fixture(page);
  const [yard, devices] = await Promise.all(["irrigation/snapshot", "devices"]
    .map(async (path) => (await page.request.get(`/api/v1/${path}`)).json()));
  const { name, source_id: id } = devices.find((d: any) => d.kind === "irrigation_controller");
  delete yard.answering_controllers;
  await page.route(LIVE, (route) => route.fulfill(live({ irrigation: yard })));
  // The health check answers, and knows nothing of the station.
  await page.route(/\/api\/(v1\/)?health$/, (route) => route.fulfill({ json: { sources: [] } }));
  await open(page, DEVICES);
  const says = (device: string) => row(page, device).locator(".device-row__status");
  // Nobody asked the controller yet.
  await expect(says(name)).toHaveText("Unknown");
  await expect(says("Tempest")).toHaveText("Unknown");
  // The word changes on the open page.
  yard.answering_controllers = [id];
  await expect(says(name)).toHaveText("On", { timeout: 15_000 });
  yard.answering_controllers = [];
  yard.silent_controllers = [{ id, since_epoch: yard.last_refresh_epoch - 7_200 }];
  await expect(says(name)).toHaveText(/^Offline · no answer since (\w{3} \d{1,2}, )?\d\d:\d\d$/, { timeout: 15_000 });
});

for (const width of [1440, 390]) {
  test.describe(`Devices at ${width}px`, () => {
    test.beforeEach(async ({ page }) => { await page.setViewportSize({ width, height: 900 }); });

    test("the control changes the view, the address carries it and old addresses land on it", async ({ page }) => {
      test.setTimeout(60_000);
      const f = await fixture(page);
      await open(page, DEVICES);
      await expect(view(page, "Your devices")).toHaveAttribute("aria-checked", "true");
      // One line, also on a phone.
      const tops = await page.getByRole("radiogroup", { name: "Devices view" }).getByRole("radio")
        .evaluateAll((all) => all.map((e) => Math.round(e.getBoundingClientRect().top)));
      expect(new Set(tops).size).toBe(1);
      await view(page, "Weather services").click();
      await expect(page).toHaveURL(/section=devices&view=services$/);
      await expect(page.locator(".cloud-row").first()).toBeVisible();
      await expect(page.locator(".device-row")).toHaveCount(0);
      // By keyboard too: the choice moves and keeps the focus.
      await view(page, "Weather services").focus();
      await page.keyboard.press("ArrowRight");
      await expect(page).toHaveURL(/section=devices&view=priority$/);
      await expect(view(page, "Reading priority")).toBeFocused();
      await expect(page.getByLabel("Forecast provider")).toBeVisible();
      await page.goBack();
      await expect(view(page, "Weather services")).toHaveAttribute("aria-checked", "true");
      for (const [path, name] of [
        ["/settings/sources", "Your devices"], ["/settings/controllers", "Your devices"], ["/settings/devices", "Your devices"],
        ["/settings/data-sources", "Reading priority"], ["/settings?section=data-sources", "Reading priority"],
        ["/settings/devices?view=services", "Weather services"], ["/settings/devices?view=priority", "Reading priority"],
      ]) {
        await open(page, path);
        await expect(view(page, name), path).toHaveAttribute("aria-checked", "true");
      }
      expect(f.errors).toEqual([]);
    });

    test("your devices: each row has its switch and Edit, and one button is filled", async ({ page }) => {
      const f = await fixture(page);
      await open(page, DEVICES);
      await expect(row(page, "Shed gauge")).toBeVisible();
      const rows = page.locator(".device-row");
      const count = await rows.count();
      expect(count).toBeGreaterThanOrEqual(5); // two stations, two gauges, one controller
      for (let i = 0; i < count; i++) {
        await expect(rows.nth(i).getByRole("switch")).toBeVisible();
        await expect(rows.nth(i).getByRole("button", { name: /^Edit/ })).toBeVisible();
      }
      await expect(filled(page)).toHaveText(["Add a device"]);
      // The word for its state, and how old its last report is.
      await expect(row(page, "Tempest").locator(".device-row__status")).toHaveText(/^\w+ · 2 min ago$/);
      // Every sensor is named: no "+N more".
      await expect(row(page, "Tempest")).toContainText("Lightning distance");
      await expect(page.getByText(/^\+\d+ more$/)).toHaveCount(0);
      // The three ways to add one, and Escape goes back to the button.
      const add = page.getByRole("button", { name: "Add a device", exact: true });
      await add.click();
      const sheet = page.getByRole("dialog", { name: "Add a device" });
      for (const name of [/^Weather source/, /^Controller/, /^Scan the network/]) await expect(sheet.getByRole("button", { name })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(add).toBeFocused();
      // The editor opens from the row and Cancel comes back to the list.
      await row(page, "Tempest").getByRole("button", { name: /^Edit/ }).click();
      await page.getByRole("button", { name: "Cancel", exact: true }).click();
      await expect(row(page, "Tempest")).toBeVisible();
      await row(page, "Tempest").getByRole("switch").click();
      await expect.poll(() => f.writes.length).toBe(1);
      expect(f.writes[0].sources.find((s: any) => s.id === "tempest").enabled).toBe(false);
      await readable(page);
      expect(f.errors).toEqual([]);
    });

    test("weather services: every provider is a row, none of it folded away", async ({ page }) => {
      const f = await fixture(page);
      await open(page, `${DEVICES}&view=services`);
      await expect(page.locator(".cloud-row").first()).toBeVisible();
      const known = f.catalog().cloud_sources.length;
      expect(known).toBeGreaterThan(8);
      await expect(page.locator(".cloud-row:visible")).toHaveCount(known);
      await expect(page.getByText(/Show \d+ more/)).toHaveCount(0);
      expect(await page.locator("#main-content details:not(.help-hint)").count(), "nothing is inside a closed section").toBe(0);
      await expect(filled(page)).toHaveCount(0);
      await expect(page.locator(".cloud-group > .cloud-group__title")).toHaveText(["Set up", "Free in your region", "Needs a key", "Other regions"]);
      const key = provider(page, "Pirate Weather").getByRole("button", { name: /^Add key/ });
      await key.click();
      const sheet = page.getByRole("dialog", { name: "Pirate Weather" });
      await expect(sheet.getByRole("link", { name: /Get a key/ })).toBeVisible();
      await expect(sheet.getByRole("button", { name: "Save key and turn on", exact: true })).toBeDisabled();
      await page.keyboard.press("Escape");
      await expect(sheet).not.toBeVisible();
      await expect(key).toBeFocused();
      await key.click();
      await sheet.locator("input").fill("fixture-key");
      await sheet.getByRole("button", { name: "Save key and turn on", exact: true }).click();
      await expect.poll(() => f.writes.length).toBe(1);
      expect(f.writes[0].sources.find((s: any) => s.kind === "pirate_weather")).toMatchObject({ enabled: true, config: { api_key: "fixture-key" } });
      await expect(sheet).not.toBeVisible();
      // The closed sheet is still in the page, without the key.
      await expect(page.locator(".cloud-key input")).toHaveValue("");
      // A free one is one switch.
      await provider(page, "NOAA radar rain").getByRole("switch").click();
      await expect.poll(() => f.writes.length).toBe(2);
      expect(f.writes[1].sources.find((s: any) => s.kind === "noaa_mrms").enabled).toBe(true);
      // The form says why its button is off.
      const models = page.getByRole("region", { name: "Extra forecast models" });
      await expect(models.getByRole("button", { name: "Add model" })).toBeDisabled();
      await expect(models.getByText("Enter a short name to add a model.")).toBeVisible();
      await readable(page);
      expect(f.errors).toEqual([]);
    });

    test("links that name the reading order or the rain services open that view", async ({ page }) => {
      test.setTimeout(60_000);
      const f = await fixture(page);
      // A wind reading with its source, which the Wind panel's link sits beside,
      // and the demo's weather, which the temperature's link names.
      await page.route(/\/api\/(v1\/)?(irrigation\/snapshot|live\/stream)$/, async (route) => {
        const url = new URL("/api/irrigation/snapshot", route.request().url()).href;
        const json = async (from: string) => (await route.fetch({ url: from, headers: { accept: "application/json" } })).json();
        const snap = await json(url);
        snap.current_weather = { ...snap.current_weather, wind_mph: { value: 4.6, source_id: "nws",
          observed_epoch: snap.last_refresh_epoch, max_age_s: 2100, measured: true, selection_reason: "Preferred source" } };
        return route.request().url().endsWith("stream")
          ? route.fulfill(live({ irrigation: snap, weather: await json(url.replace("/irrigation/snapshot", "/snapshot")) }))
          : route.fulfill({ json: snap });
      });
      const wind = page.locator("details.wind-evidence");
      const search = page.getByRole("searchbox", { name: "Find a setting" });
      for (const [path, link, before, key, name] of [
        ["/", page.getByRole("link", { name: /^Temperature from/ }), null, "priority", "Reading priority"],
        ["/", wind.getByRole("link", { name: "Change wind sources" }), () => wind.locator("summary").click(), "priority", "Reading priority"],
        ["/irrigation", page.getByRole("link", { name: /^Choose where rain comes from/ }), null, "services", "Weather services"],
        ["/settings", page.getByRole("link", { name: /^Source priority/ }), () => search.fill("source priority"), "priority", "Reading priority"],
      ] as const) {
        await open(page, path);
        await before?.();
        await expect.soft(link).toHaveAttribute("href", `/settings?section=devices&view=${key}`);
        await link.click();
        await expect(page).toHaveURL(new RegExp(`/settings\\?section=devices&view=${key}$`));
        await expect(view(page, name), `${path} to ${name}`).toHaveAttribute("aria-checked", "true");
      }
      expect(f.errors).toEqual([]);
    });

    test("a saved reading order survives a switch on Your devices", async ({ page }) => {
      const f = await fixture(page);
      await open(page, DEVICES);
      await expect(row(page, "Shed gauge")).toBeVisible();
      await view(page, "Reading priority").click();
      await page.getByRole("button", { name: /^Move .* down, position 1 of/ }).first().click();
      await expect.poll(() => f.writes.length).toBe(1);
      const order = f.writes[0].field_source_chains;
      expect(Object.keys(order).length).toBeGreaterThan(0);
      // The change of view reads the stored config again, and the switch saves on top of it.
      const read = page.waitForResponse((r) => /\/api\/(v1\/)?config$/.test(new URL(r.url()).pathname) && r.request().method() === "GET");
      await view(page, "Your devices").click();
      await read;
      await row(page, "Tempest").getByRole("switch").click();
      await expect.poll(() => f.writes.length).toBe(2);
      expect(f.writes[1].sources.find((s: any) => s.id === "tempest").enabled).toBe(false);
      expect(f.writes[1].field_source_chains).toEqual(order);
      expect(f.errors).toEqual([]);
    });

    test("the Weather services link opens that view at its top", async ({ page }) => {
      const f = await fixture(page);
      await open(page, DEVICES);
      const link = page.locator(".device-list__services").getByRole("button", { name: "Weather services", exact: true });
      await link.evaluate((e) => e.scrollIntoView({ block: "center" }));
      const control = page.getByRole("radiogroup", { name: "Devices view" });
      if (width === 390) await expect(control).not.toBeInViewport();
      await link.click();
      await expect(page.locator(".cloud-row").first()).toBeVisible();
      await expect(control).toBeInViewport({ ratio: 1 });
      await expect.poll(() => page.evaluate(() => scrollY)).toBe(0);
      expect(f.errors).toEqual([]);
    });

    test("a service with a stored key that is switched off does not ask for one", async ({ page }) => {
      const f = await fixture(page, [{ id: "pirate_weather", kind: "pirate_weather", enabled: false, priority: 40, config: { api_key: "***redacted***" } }]);
      await open(page, `${DEVICES}&view=services`);
      const group = (title: string) => page.locator(".cloud-group").filter({ has: page.getByRole("heading", { name: title, exact: true }) });
      const pirate = group("Set up").locator('[data-provider="pirate_weather"]');
      await expect(pirate.getByRole("switch")).toHaveAttribute("aria-checked", "false");
      await expect(pirate.locator(".cloud-row__state")).toHaveText("Off");
      await expect(group("Needs a key").locator(".cloud-row").first()).toBeVisible();
      await expect(group("Needs a key").locator('[data-provider="pirate_weather"]')).toHaveCount(0);
      expect(f.errors).toEqual([]);
    });

    test("a rain gauge shows when its total resets, and Change lands on the field", async ({ page }) => {
      const f = await fixture(page);
      await open(page, DEVICES);
      await expect(row(page, "Paddock gauge").getByText(/^Rain total resets at (09:00|9:00 AM)$/)).toBeVisible();
      await expect(row(page, "Shed gauge").getByText("Rain total resets at midnight", { exact: true })).toBeVisible();
      // The Tempest counts rain by the minute, so the setting does not apply.
      await expect(row(page, "Tempest")).toBeVisible();
      await expect(row(page, "Tempest").getByText(/Rain total resets/)).toHaveCount(0);
      await row(page, "Shed gauge").getByRole("button", { name: /^Change/ }).click();
      await expect(page.getByRole("combobox", { name: "Resets at", exact: true })).toBeFocused();
      await expect(page.getByRole("combobox", { name: "Resets at", exact: true })).toHaveValue("midnight");
      await page.getByRole("button", { name: "Cancel", exact: true }).click();
      await row(page, "Paddock gauge").getByRole("button", { name: /^Change/ }).click();
      const time = page.getByRole("textbox", { name: "Reset time", exact: true });
      await expect(time).toBeFocused();
      await expect(time).toHaveValue("09:00");
      await expect(page.getByRole("heading", { name: "Rain today", exact: true })).toBeVisible();
      await readable(page);
      await shot(page, `editor-${width}-dark`);
      // Nothing in the form is inside a closed section. With a change, Save is
      // in the window beside the field, and Discard puts the stored time back.
      await expect(page.locator(".source-editor details:not(.help-hint)")).toHaveCount(0);
      const bar = page.getByRole("region", { name: "Unsaved changes" });
      await expect(bar).toHaveCount(0);
      await expect(filled(page)).toHaveCount(0);
      await time.fill("08:30");
      await expect(bar).toBeInViewport({ ratio: 1 });
      await expect(filled(page)).toHaveText(["Save changes"]);
      await page.screenshot({ path: test.info().outputPath(`editor-save-${width}-dark.png`) });
      await bar.getByRole("button", { name: "Discard", exact: true }).click();
      await expect(bar).toHaveCount(0);
      await expect(time).toHaveValue("09:00");
      expect(f.writes).toHaveLength(0);
      expect(f.errors).toEqual([]);
    });

    test("reading priority says how it works once", async ({ page }) => {
      const f = await fixture(page);
      await open(page, `${DEVICES}&view=priority`);
      await expect(page.locator(".data-source-chain").first()).toBeVisible();
      await expect(page.getByText(/if it goes quiet the next takes over/)).toHaveCount(1);
      // Every choice is stored as it is made, so there is nothing to press.
      await expect(filled(page)).toHaveCount(0);
      // An order changes with the arrows, and goes back.
      await page.getByRole("button", { name: /^Move .* down, position 1 of/ }).first().click();
      await expect.poll(() => f.writes.length).toBe(1);
      await readable(page);
      expect(f.errors).toEqual([]);
    });

    test("the forecast provider is stored at once, and Undo puts it back", async ({ page }) => {
      const f = await fixture(page);
      await open(page, `${DEVICES}&view=priority`);
      const pick = page.getByLabel("Forecast provider");
      const undo = page.locator(".ui-toast").getByRole("button", { name: "Undo", exact: true });
      await expect(pick).toHaveValue("open_meteo");
      await pick.selectOption("nws");
      await expect.poll(() => f.writes.map((w) => w.forecast_provider)).toEqual(["nws"]);
      await undo.click();
      await expect.poll(() => f.writes.map((w) => w.forecast_provider)).toEqual(["nws", "open_meteo"]);
      await expect(pick).toHaveValue("open_meteo");
      const undone = page.locator(".ui-toast").filter({ hasText: "Undone. The previous forecast provider is saved again." });
      await expect(undone).toBeVisible();
      await expect(undo).toHaveCount(0); // not a second one
      await undone.getByRole("button", { name: "Dismiss", exact: true }).click();
      // It is not lost with a change of view, and neither is Undo.
      await pick.selectOption("");
      await expect.poll(() => f.writes.length).toBe(3);
      expect(f.writes[2].forecast_provider).toBeNull();
      await view(page, "Your devices").click();
      await expect(row(page, "Shed gauge")).toBeVisible();
      await undo.click();
      await expect(undone).toBeVisible();
      await expect.poll(() => f.writes.length).toBe(4);
      expect(f.writes[3].forecast_provider).toBe("open_meteo");
      expect(f.writes[3].field_source_chains).toEqual(f.writes[0].field_source_chains);
      await view(page, "Reading priority").click();
      await expect(pick).toHaveValue("open_meteo");
      expect(f.errors).toEqual([]);
    });

    test("a refused choice in reading priority says why and shows what is stored", async ({ page }) => {
      const f = await fixture(page);
      await open(page, `${DEVICES}&view=priority`);
      const pick = page.getByLabel("Forecast provider");
      const reason = page.locator(".ui-toast--error");
      f.refuse("The configuration folder is read-only.");
      await pick.selectOption("nws");
      await expect(reason).toContainText("The configuration folder is read-only.");
      await expect(reason).toBeInViewport({ ratio: 1 });
      await expect(pick).toHaveValue("open_meteo");
      await reason.getByRole("button", { name: "Dismiss", exact: true }).click();
      // The same for an order.
      const chain = page.locator(".data-source-chain").first();
      const before = await chain.innerText();
      f.refuse("The configuration folder is read-only.");
      await chain.getByRole("button", { name: /^Move .* down, position 1 of/ }).click();
      await expect(reason).toContainText("The configuration folder is read-only.");
      await expect.poll(() => chain.innerText()).toBe(before);
      // And the next choice is stored as usual.
      await pick.selectOption("nws");
      await expect.poll(() => f.writes.map((w) => w.forecast_provider)).toEqual(["nws"]);
      expect(f.errors).toEqual([]);
    });

    test("a refused save says why in the editor and keeps what was typed", async ({ page }) => {
      const f = await fixture(page);
      await open(page, DEVICES);
      await row(page, "Paddock gauge").getByRole("button", { name: /^Edit/ }).click();
      const id = page.getByRole("textbox", { name: "Name", exact: true });
      const time = page.getByRole("textbox", { name: "Reset time", exact: true });
      const bar = page.getByRole("region", { name: "Unsaved changes" });
      const save = bar.getByRole("button", { name: "Save changes", exact: true });
      await id.fill("north_paddock");
      await time.fill("08:30");
      f.refuse("The configuration folder is read-only.");
      await save.click();
      await expect(bar.getByRole("alert")).toContainText("The configuration folder is read-only.");
      await expect(bar).toBeInViewport({ ratio: 1 });
      await expect(id).toHaveValue("north_paddock");
      await expect(time).toHaveValue("08:30");
      expect(f.writes).toHaveLength(0);
      await readable(page);
      await page.screenshot({ path: test.info().outputPath(`editor-refused-${width}-dark.png`) });
      // Pressed again, it is stored once, under the new name.
      await save.click();
      await expect.poll(() => f.writes.length).toBe(1);
      const paddocks = f.writes[0].sources.filter((s: any) => /paddock/.test(s.id));
      expect(paddocks.map((s: any) => s.id)).toEqual(["north_paddock"]);
      expect(paddocks[0].config.subscriptions[1].resets_at).toBe("08:30");
      await expect(row(page, "Paddock gauge")).toBeVisible();
      expect(f.errors).toEqual([]);
    });

    for (const mode of width === 1440 ? ["dark", "light"] : ["dark"]) test(`pictures of the three views in ${mode}`, async ({ page }) => {
      test.setTimeout(60_000);
      await theme(page, mode);
      await fixture(page);
      for (const [name, settled] of [["devices", ".device-row"], ["services", ".cloud-row"], ["priority", ".data-source-chain"]]) {
        await open(page, `${DEVICES}&view=${name}`);
        await expect(page.locator(settled).first()).toBeVisible();
        await readable(page);
        await shot(page, `${name}-${width}-${mode}`);
      }
    });
  });
}

test("an MQTT controller gets a topic for each zone, without a line of text to write", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1000 });
  const f = await fixture(page);
  await open(page, DEVICES);
  await page.getByRole("button", { name: "Add a device" }).first().click();
  await page.getByRole("dialog", { name: "Add a device" }).getByRole("button", { name: /^Controller/ }).click();
  const form = page.locator(".source-editor");
  await form.getByRole("radio", { name: "DIY board (MQTT)", exact: true }).click();
  await expect(form.getByRole("textbox", { name: "Configuration as text" })).toBeHidden();
  const zones = form.getByRole("region", { name: "Its zones", exact: true });
  await zones.getByRole("button", { name: "+ Add a zone", exact: true }).click();
  const row = zones.getByRole("group").first();
  const topic = row.getByRole("textbox", { name: "Topic that starts and stops it", exact: true });
  await topic.fill("yard/1/set");
  await expect(row).toContainText("Choose a zone, or this is not saved.");
  await row.getByRole("combobox", { name: "Zone", exact: true }).selectOption({ label: "Back Yard" });
  await expect(zones.getByRole("group", { name: "Back Yard", exact: true })).toBeVisible();
  await topic.fill("");
  await expect(row).toContainText("Without this the entry is not saved.");
  await topic.fill("yard/1/set");
  // The field inside the message is asked for once there is a topic to read.
  const field = row.getByRole("textbox", { name: "Field that says on or off (optional)", exact: true });
  await expect(field).toHaveCount(0);
  await row.getByRole("textbox", { name: "Topic it reports its state on (optional)", exact: true }).fill("yard/1");
  await field.fill("state");
  await readable(page);
  await shot(page, "mqtt-zones-1440-dark");
  await form.getByRole("button", { name: "Add controller", exact: true }).click();
  await expect.poll(() => f.writes.length).toBe(1);
  const made = f.writes[0].controllers.find((c: any) => c.kind === "mqtt_command");
  expect(made.config.zone_command_map).toEqual({ back_yard: { topic: "yard/1/set", state_topic: "yard/1", state_json_path: "state" } });
  expect(f.errors).toEqual([]);
});

test("the controller editor says why a save or a bind was refused", async ({ page }) => {
  const f = await fixture(page, [], { kind: "rachio", config: { api_token: "***redacted***", device_id: "device-0001", zone_uuid_map: {} } });
  await page.route(/\/api\/(v1\/)?wizard\/scan_zones$/, (route) => route.fulfill({ json: { zones: [
    { station_id: "zone-a", name: "Front Lawn" }, { station_id: "zone-b", name: "Back Lawn" },
  ] } }));
  await open(page, DEVICES);
  await page.locator("section.panel").filter({ has: page.getByRole("heading", { name: /^Controllers/ }) })
    .getByRole("button", { name: /^Edit/ }).click();
  const reason = page.locator(".source-editor__error");
  await page.getByRole("button", { name: "Scan zones", exact: true }).click();
  const zone = (station: string) => page.getByRole("combobox", { name: `LocalSky zone for controller zone ${station}`, exact: true });
  const bind = page.getByRole("button", { name: "Use these zones", exact: true });
  // Two of the controller's zones on one zone: the table says so itself.
  await zone("zone-a").selectOption("front_yard");
  await zone("zone-b").selectOption("front_yard");
  await bind.click();
  await expect(reason).toContainText("Front Lawn and Back Lawn both have the zone Front Yard.");
  expect(f.writes).toHaveLength(0);
  // The server refuses: the choices are still there.
  await zone("zone-b").selectOption("back_yard");
  f.refuse("The configuration folder is read-only.");
  await bind.click();
  await expect(reason).toContainText("The configuration folder is read-only.");
  await expect(zone("zone-b")).toHaveValue("back_yard");
  await bind.click();
  await expect.poll(() => f.writes.length).toBe(1);
  await expect(reason).toHaveCount(0);
  expect(f.writes[0].zones.back_yard.controller_station).toBe("zone-b");
  // The same for the form's own Save.
  const id = page.getByRole("textbox", { name: "Name", exact: true });
  const save = page.getByRole("button", { name: "Save controller changes", exact: true });
  await id.fill("yard_controller");
  f.refuse("The configuration folder is read-only.");
  await save.click();
  await expect(page.locator(".settings-form-actions__why")).toContainText("The configuration folder is read-only.");
  await expect(id).toHaveValue("yard_controller");
  await save.click();
  await expect.poll(() => f.writes.length).toBe(2);
  expect(f.writes[1].controllers.map((c: any) => c.id)).toEqual(["yard_controller"]);
  expect(f.writes[1].zones.back_yard.controller_id).toBe("yard_controller");
  await expect(id).toHaveCount(0);
  expect(f.errors).toEqual([]);
});

test("with no device yet, the page offers the one thing to do", async ({ page }) => {
  await fixture(page);
  await page.route(/\/api\/(v1\/)?devices$/, (route) => route.fulfill({ json: [] }));
  await open(page, DEVICES);
  await expect(filled(page)).toHaveText(["Add a device"]);
  await filled(page).click();
  await expect(page.getByRole("dialog", { name: "Add a device" })).toBeVisible();
  await expect(page).toHaveURL(/section=devices$/);
});
