import { test, expect, APIRequestContext, Page } from "@playwright/test";

// The first hour, against an EMPTY volume. This suite assumes the target is
// a LocalSky with no localsky.toml yet (the pre-merge job boots the freshly
// built image on a tmpfs /data). It is sequential by design: one install, set
// up for weather only, then given a yard to water, then edited, in order.
//
//   FRESH_INSTALL=1 BASE_URL=http://localhost:18090 npx playwright test fresh-install.spec.ts
//
// Skipped without FRESH_INSTALL=1 so the daily canary against the demo
// (which has a config) never runs it.

test.describe.configure({ mode: "serial" });

const fresh = process.env.FRESH_INSTALL === "1";

// The app sets data-hydrated on <html> once the WASM has attached its
// handlers; typing before that goes into a page nobody is listening to.
async function hydrated(page: Page) {
  await page.waitForFunction(() => document.documentElement.dataset.hydrated === "true", null, {
    timeout: 30_000,
  });
}

async function open(page: Page, path: string) {
  await page.goto(path, { waitUntil: "networkidle" });
  await hydrated(page);
}

async function next(page: Page) {
  await page.getByRole("link", { name: "Next", exact: true }).click();
  await hydrated(page);
}

test.skip(!fresh, "needs an empty-volume instance (FRESH_INSTALL=1)");

test("an unconfigured install sends the front door to /setup", async ({ page, request }) => {
  const head = await request.get("/", { maxRedirects: 0 });
  expect(head.status()).toBe(302);
  expect(head.headers()["location"]).toBe("/setup");
  const health = await (await request.get("/api/v1/health")).json();
  expect(health.config_present).toBe(false);
  expect(health.location_configured).toBe(false);
  await page.goto("/");
  await expect(page).toHaveURL(/\/setup/);
});

const step = (page: Page) => page.locator(".setup-progress__count");
const service = (page: Page, kind: string) => page.locator(`[data-provider="${kind}"] .ui-toggle__switch`);
const started = async (request: APIRequestContext): Promise<number> =>
  (await (await request.get("/api/v1/info")).json()).started_ms;

test("weather only: from the empty page to the dashboard, on a phone", async ({ page, request }, info) => {
  test.setTimeout(120_000);
  const shot = (name: string) => page.screenshot({ path: info.outputPath(`${name}.png`), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "/");
  await expect(page).toHaveURL(/\/setup/);

  // One question, and both answers show how far it is.
  await expect(page.getByRole("radio", { name: /^Weather and watering/ })).toBeChecked();
  await expect(step(page)).toHaveText("Step 1 of 11");
  await page.getByRole("radio", { name: /^Weather only/ }).check();
  await expect(step(page)).toHaveText("Step 1 of 6");
  // The answer is in the draft: "Save and finish later" keeps it.
  await expect.poll(async () => (await (await request.get("/api/v1/wizard/draft")).json()).weather_only).toBe(true);
  await open(page, "/setup");
  await expect(page.getByRole("radio", { name: /^Weather only/ })).toBeChecked();
  await expect(step(page)).toHaveText("Step 1 of 6");
  await shot("1-welcome");
  await next(page);

  // Location: Next stands in its place and says what it waits for. Both typed
  // coordinates must reach the saved draft before it opens.
  await expect(page).toHaveURL(/\/setup\/location/);
  await expect(page.getByRole("button", { name: "Next", exact: true })).toBeDisabled();
  await expect(page.getByText("Pick your place first", { exact: true })).toBeVisible();
  await shot("2-location");
  const lat = page.getByPlaceholder("e.g. 40.7128");
  const lon = page.getByPlaceholder("e.g. -74.0060");
  await lat.fill("29.65");
  await lat.blur();
  await lon.fill("-82.32");
  await lon.blur();
  await expect(page.getByRole("link", { name: "Next", exact: true })).toBeVisible({ timeout: 15_000 });
  await expect(page.getByText("Pick your place first", { exact: true })).toHaveCount(0);
  const placed = await (await request.get("/api/v1/wizard/draft")).json();
  expect(placed.config.deployment.location.lat).toBeCloseTo(29.65, 6);
  expect(placed.config.deployment.location.lon).toBeCloseTo(-82.32, 6);
  await next(page);

  // Weather: what is free at this place is on, and nothing else is listed
  // with a switch. One is turned off here and has to stay off.
  await expect(page).toHaveURL(/\/setup\/sources/);
  for (const kind of ["open_meteo", "nws", "noaa_mrms"]) {
    await expect(service(page, kind), kind).toHaveAttribute("aria-checked", "true");
  }
  await expect(page.locator('[data-provider="met_norway"]')).toHaveCount(0);
  await expect(page.getByText("Pick your place first")).toHaveCount(0);
  await shot("3-weather");
  await service(page, "noaa_mrms").click();
  await expect.poll(async () => (await (await request.get("/api/v1/wizard/draft")).json())
    .config.sources.find((s: any) => s.kind === "noaa_mrms").enabled).toBe(false);
  await next(page);

  // No controllers, zones, rules, probes or advisor on the way.
  for (const [at, name] of ["notifications", "account"].entries()) {
    await expect(page).toHaveURL(new RegExp(`/setup/${name}`));
    await expect(step(page)).toHaveText(`Step ${at + 4} of 6`);
    await shot(`${at + 4}-${name}`);
    await next(page);
  }

  await expect(page).toHaveURL(/\/setup\/review/);
  const review = page.locator(".review-table");
  await expect(review).toContainText("Open-Meteo, National Weather Service");
  await expect(review).not.toContainText("NOAA radar rain");
  await expect(review).not.toContainText(/zones|controllers/i);
  await expect(page.getByText(/A backup of your previous settings/)).toHaveCount(0);
  await expect(page.getByText("Save and finish later")).toHaveCount(0);
  await shot("6-review");

  // The one button left does the rest: save, start again, open the dashboard.
  const before = await started(request);
  const starting = page.getByText("Starting LocalSky with your settings", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Save and finish", exact: true }).click();
  await starting;
  await expect(page).not.toHaveURL(/\/setup/, { timeout: 60_000 });
  await hydrated(page);
  await expect(page.locator(".weather-grid")).toBeVisible();
  expect(await started(request)).toBeGreaterThan(before);
  await expect(page.locator(".health-banner", { hasText: "Restart required to apply." })).toHaveCount(0);
  // The colors setup was in, and no question about the ones from before.
  await expect(page.locator("html")).toHaveAttribute("data-style", "field");
  await expect(page.locator(".theme-upgrade")).toHaveCount(0);
  const welcome = page.locator(".welcome-card");
  await expect(welcome).toContainText("Setup is done.");
  await expect(welcome).not.toContainText(/watering|zone/i);
  await shot("7-dashboard");

  const facts = await (await request.get("/api/v1/info")).json();
  expect(facts).toMatchObject({ location_configured: true, has_irrigation: false, default_style: "field" });
  const cfg = await (await request.get("/api/v1/config")).json();
  const on = Object.fromEntries(cfg.sources.map((s: any) => [s.kind, s.enabled]));
  expect(on).toEqual({ open_meteo: true, nws: true, noaa_mrms: false });
  expect(cfg.deployment.timezone).toBe("America/New_York");
  expect(cfg.deployment.units).toBe("imperial");
});

test("watering added later works without a restart", async ({ page, request }) => {
  test.setTimeout(120_000);
  await open(page, "/setup");
  await page.getByRole("button", { name: "Edit current setup", exact: true }).click();
  // Somebody with weather alone is asked again what LocalSky should do.
  await expect(page).toHaveURL(/\/setup\/welcome/);
  await expect(page.getByRole("radio", { name: /^Weather only/ })).toBeChecked();
  await page.getByRole("radio", { name: /^Weather and watering/ }).check();
  await expect(step(page)).toHaveText("Step 1 of 11");
  await next(page);

  await expect(page.getByPlaceholder("e.g. 40.7128")).toHaveValue("29.65");
  await next(page);
  await expect(page).toHaveURL(/\/setup\/sources/);
  await expect(service(page, "nws")).toHaveAttribute("aria-checked", "true");
  await expect(service(page, "noaa_mrms")).toHaveAttribute("aria-checked", "false");
  await next(page);

  // Controller: no hardware, simulate.
  await expect(page).toHaveURL(/\/setup\/controllers/);
  await page.getByRole("button", { name: /simulate/i }).click();
  await expect(page.locator(".setup-shell .cond-row__name").filter({ hasText: /^simulated$/ })).toBeVisible();
  await next(page);

  // Zones: one zone on the simulated controller.
  await expect(page).toHaveURL(/\/setup\/zones/);
  await expect(page.getByRole("radio", { name: "Not sure", exact: true })).toBeChecked();
  await page.getByRole("button", { name: /Add your first zone/ }).click();
  await page.getByPlaceholder("Back Yard").fill("Front Lawn");
  await page.getByRole("button", { name: "Add zone", exact: true }).click();
  await expect(page.getByText("Front Lawn")).toBeVisible();
  await next(page);

  // Rules: the two-days-a-week starter.
  await expect(page).toHaveURL(/\/setup\/rules/);
  await page.getByRole("combobox", { name: "Watering rule", exact: true }).selectOption("two_days");
  await next(page);

  // The optional steps: nothing to add.
  for (const name of ["sensors", "llm", "notifications", "account"]) {
    await expect(page).toHaveURL(new RegExp(`/setup/${name}`));
    await next(page);
  }

  await expect(page).toHaveURL(/\/setup\/review/);
  await expect(page.getByText("Front Lawn")).toBeVisible();
  await expect(page.getByText(/Two days a week/)).toBeVisible();
  await expect(page.getByText(/A backup of your previous settings is kept/)).toBeVisible();
  await expect(page.getByText("LocalSky waters a zone when its soil has dried out.", { exact: true })).toBeVisible();
  // The running process takes the controller and the zone over with the save, so
  // nobody is asked anything and the dashboard opens.
  const before = await started(request);
  await page.getByRole("button", { name: "Save and finish", exact: true }).click();
  await expect(page).not.toHaveURL(/\/setup/, { timeout: 60_000 });
  await hydrated(page);
  expect(await started(request)).toBe(before);
  await expect(page.locator(".health-banner", { hasText: "Restart required to apply." })).toHaveCount(0);
  const live = async () => (await request.get("/api/v1/irrigation/snapshot")).json();
  // The zone is there, and no saved change holds watering.
  await expect.poll(async () => {
    const now = await live();
    return [now.zones.map((z: any) => z.slug), now.restart_required, now.changes_waiting ?? []];
  }, { timeout: 30_000 }).toEqual([["front_lawn"], false, []]);
  // It waters, on the controller that came with the save, and it stops.
  const act = async (data: object) => {
    const answer = await request.post("/api/v1/irrigation/action", { data });
    expect(answer.status(), await answer.text()).toBe(200);
    expect((await answer.json()).dispatched).toBe("controller:simulated");
  };
  const waters = async () => (await live()).zones[0].running;
  await act({ kind: "run", zone: "front_lawn", seconds: 120 });
  await expect.poll(waters, { timeout: 30_000 }).toBe(true);
  await act({ kind: "stop", zone: "front_lawn" });
  await expect.poll(waters, { timeout: 30_000 }).toBe(false);

  // The config exists, and says what the wizard was told.
  const health = await (await request.get("/api/v1/health")).json();
  expect(health.config_present).toBe(true);
  expect(health.location_configured).toBe(true);
  const cfg = await (await request.get("/api/v1/config")).json();
  expect(cfg.deployment.location.lat).toBeCloseTo(29.65, 6);
  expect(cfg.deployment.location.lon).toBeCloseTo(-82.32, 6);
  expect(cfg.deployment.timezone).toBe("America/New_York");
  expect(cfg.deployment.units).toBe("imperial");
  expect(Object.keys(cfg.zones)).toContain("front_lawn");
  expect(cfg.engine.watering_restrictions.some((r: any) => r.allowed_weekdays?.length === 2)).toBe(true);
  expect(cfg.sources.find((s: any) => s.kind === "noaa_mrms").enabled).toBe(false);

  // And the front door is the dashboard.
  const head = await request.get("/", { maxRedirects: 0 });
  expect(head.status()).toBe(200);
});

test("a zone edit from settings persists", async ({ page, request }) => {
  test.setTimeout(60_000);
  await open(page, "/settings/zones");
  // The zone card is collapsed; its header opens the actions.
  await page.getByRole("button", { name: /Front Lawn/, expanded: false }).first().click();
  await page.getByRole("button", { name: "Edit zone front_lawn" }).click();
  // Editing opens the drawer now, not a form spliced into the list under
  // the card. The title names the zone so it is clear what is being edited
  // once the form is no longer physically attached to its row.
  const drawer = page.locator(".sheet--drawer");
  await expect(drawer).toHaveClass(/sheet--open/);
  await expect(drawer.getByText("Editing Front Lawn")).toBeVisible();
  const name = page.getByPlaceholder("Back Yard");
  await expect(name).toHaveValue("Front Lawn");
  await name.fill("Front Lawn (edited)");
  await page.getByRole("button", { name: "Save zone changes", exact: true }).click();
  await expect(page.locator(".settings-card__title", { hasText: "Front Lawn (edited)" })).toBeVisible({
    timeout: 15_000,
  });
  const cfg = await (await request.get("/api/v1/config")).json();
  expect(cfg.zones.front_lawn.display_name).toBe("Front Lawn (edited)");
});

test("a rule changed on the page that brought it is kept, and no other rule is touched", async ({ page, request }) => {
  test.setTimeout(90_000);
  const compare = (metric: string, op: string, value: number) => ({ compare: { metric, op, value } });
  const stored = async () => (await (await request.get("/api/v1/config")).json()).conditions?.rules ?? [];
  const store = async (rules: unknown[]) => {
    const config = await (await request.get("/api/v1/config")).json();
    config.conditions = { ...config.conditions, rules };
    const saved = await request.put("/api/v1/config", { data: config });
    expect(saved.ok(), await saved.text()).toBe(true);
  };
  const names = page.locator(".cond-row--rule .cond-row__name");
  const wind = page.locator(".cond-row--rule").filter({ hasText: "Wind guard" });
  const original = await stored();
  await store([
    { id: "wind", name: "Wind guard", enabled: true, scope: "all_zones", condition: { all: [compare("wind_now_mph", "gt", 12)] }, action: "skip" },
    { id: "nested", name: "Nested rule", enabled: false, scope: { zones: ["front_lawn"] }, condition: { not: compare("zone_soil_pct", "gte", 70.5) }, action: { adjust_multiplier: { factor: 1.25 } } },
    { id: "cold", name: "Cold mornings", enabled: true, scope: "all_zones", condition: compare("temp_now_f", "lt", 45), action: "extend" },
  ]);
  try {
    const before = await stored();
    expect(before).toHaveLength(3);
    // The server leaves the rows out of a page when it is slow to read them.
    await expect(async () => {
      const response = await page.goto("/rules", { waitUntil: "domcontentloaded" });
      expect(await response!.text(), "the page brings its rules").toContain("Cold mornings");
    }).toPass({ timeout: 30_000 });
    await hydrated(page);
    await expect(names).toHaveText(["Wind guard", "Nested rule", "Cold mornings"]);
    await expect(wind.locator(".cond-row__sum")).toHaveText("Skip when the wind is above 12 mph.");

    await wind.getByRole("button", { name: "Edit", exact: true }).click();
    const editor = page.locator(".cond-editor");
    await editor.getByRole("spinbutton", { name: "Limit", exact: true }).fill("18");
    await editor.getByRole("button", { name: "Save rule", exact: true }).click();
    await expect(editor).toBeHidden({ timeout: 15_000 });

    await page.reload({ waitUntil: "domcontentloaded" });
    await hydrated(page);
    await expect(names).toHaveText(["Wind guard", "Nested rule", "Cold mornings"]);
    await expect(wind.locator(".cond-row__sum")).toHaveText("Skip when the wind is above 18 mph.");
    const [changed, ...others] = await stored();
    expect(changed).toEqual({ ...before[0], condition: { all: [compare("wind_now_mph", "gt", 18)] } });
    expect(others).toEqual(before.slice(1));
  } finally {
    await store(original);
  }
});

test("an ordinary install hands the map its own radar pictures, and stops when the owner says so", async ({ request }) => {
  // The browser suite's other server is the demo, which keeps no pictures.
  const marks = async () => {
    const html = await (await request.get("/")).text();
    const map = html.slice(html.indexOf('id="radar-map"'), html.indexOf('id="radar-play"'));
    const head = html.slice(0, html.indexOf("</head>"));
    expect(map, "the page has the map").toContain("data-radar-providers");
    return {
      map: map.match(/data-radar-tiles="([^"]*)"/)?.[1] ?? null,
      head: head.match(/<meta name="localsky-radar-tiles" content="([^"]*)"/)?.[1] ?? null,
    };
  };
  const keep = async (on: boolean) => {
    const config = await (await request.get("/api/v1/config")).json();
    config.ui.radar.keep_tiles = on;
    const saved = await request.put("/api/v1/config", { data: config });
    expect(saved.ok(), await saved.text()).toBe(true);
  };
  expect(await marks()).toEqual({ map: "/api/v1/radar", head: "/api/v1/radar" });
  await keep(false);
  try {
    expect(await marks()).toEqual({ map: null, head: null });
  } finally {
    await keep(true);
  }
  expect(await marks()).toEqual({ map: "/api/v1/radar", head: "/api/v1/radar" });
});

test("an ordinary install has no page of the shared parts", async ({ page }) => {
  const answer = await page.goto("/parts", { waitUntil: "networkidle" });
  expect(answer!.status()).toBe(404);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Page not found");
});

test("re-entering setup explicitly chooses current settings, a saved draft, or a blank draft", async ({page,request})=>{
  test.setTimeout(90_000);
  const config=await (await request.get('/api/v1/config')).json();
  expect((await (await request.get('/api/wizard/state')).json()).draft_present).toBe(false);
  const writes:string[]=[];
  page.on('request',r=>{if(r.method()!=='GET' && new URL(r.url()).pathname.includes('/wizard/')) writes.push(r.method());});
  await open(page,'/setup');
  await expect(page.getByRole('button',{name:'Edit current setup',exact:true})).toBeVisible();
  await expect(page.getByRole('button',{name:'Resume saved draft',exact:true})).toHaveCount(0);
  expect(writes).toEqual([]);
  expect((await (await request.get('/api/wizard/state')).json()).draft_present).toBe(false);

  await page.getByRole('button',{name:'Edit current setup',exact:true}).click();
  await expect(page.getByPlaceholder('e.g. 40.7128')).toHaveValue(String(config.deployment.location.lat));
  const seeded=await (await request.get('/api/wizard/draft')).json();
  expect(seeded.config).toEqual(config);
  await page.getByPlaceholder('e.g. 40.7128').fill('30.25');
  await page.getByPlaceholder('e.g. 40.7128').blur();
  await expect.poll(async()=> (await (await request.get('/api/wizard/draft')).json()).config.deployment.location.lat).toBe(30.25);

  await open(page,'/setup');
  await expect(page.getByRole('button',{name:'Resume saved draft',exact:true})).toBeVisible();
  await page.getByRole('button',{name:'Resume saved draft',exact:true}).click();
  await expect(page.getByPlaceholder('e.g. 40.7128')).toHaveValue('30.25');
  await expect(page.locator('.setup-live-intro')).toContainText('Your saved draft is loaded');
  await page.getByRole('combobox',{name:'Jump to step',exact:true}).selectOption('zones');
  await expect(page.locator('.setup-zone-list')).toContainText('Front Lawn (edited)');
  await expect(page.getByRole('button',{name:'Edit current setup',exact:true})).toHaveCount(0);

  await open(page,'/setup');
  await page.getByRole('button',{name:'Edit current setup',exact:true}).click();
  await expect(page.getByPlaceholder('e.g. 40.7128')).toHaveValue(String(config.deployment.location.lat));
  await expect(page.locator('.setup-live-intro')).toContainText('Your current settings are loaded');
  await open(page,'/setup');
  await page.getByRole('button',{name:'Create blank draft',exact:true}).click();
  await expect(page.locator('.setup-hero')).toBeVisible();
  await expect(page.locator('.setup-live-intro')).toContainText("You're editing a blank draft");
  await expect.poll(async()=> (await (await request.get('/api/wizard/draft')).json()).license_accepted).toBe(true);
  const blank=await (await request.get('/api/wizard/draft')).json();
  expect(blank.config.controllers).toEqual([]);
  expect(blank.config.zones).toEqual({});
  expect(await (await request.get('/api/v1/config')).json()).toEqual(config);
  expect((await request.delete('/api/wizard/draft')).ok()).toBe(true);
});
