import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { LIVE, live } from "./fixtures/live";
import { animationsOver, drawn } from "./fixtures/settled";
import { foreignType, schemeFollowsTheme } from "./fixtures/theme";

// Every browser on an iPhone is WebKit. This short list runs on that engine
// alone (the project "webkit" in playwright.config.ts), with an iPhone's screen
// and touch: what a household does there first. All else is tested in Chromium.
//
// Runs on the demo data, except the sign-in: pre-merge.sh runs that one by its
// name on the installation it has set up.
//
//   npx playwright test webkit.spec.ts

test.use({ serviceWorkers: "block" });

const hydrated = (page: Page) => expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
const fits = async (page: Page) =>
  expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), "page overflow").toBeLessThanOrEqual(0);

const errors: string[] = [];
test.beforeEach(({ page, browserName }) => {
  expect(browserName).toBe("webkit");
  errors.length = 0;
  page.on("pageerror", error => errors.push(error.message));
});
test.afterEach(async ({ page }) => {
  expect(errors).toEqual([]);
  await page.unrouteAll({ behavior: "ignoreErrors" });
});

/** Loads another page. WebKit reports each request that the page before had
 *  open as an error of that page ("due to access control checks"). */
async function leaveFor(page: Page, path: string) {
  expect(errors).toEqual([]);
  await page.goto(path, { waitUntil: "domcontentloaded" });
  errors.length = 0;
}

test("Weather has its readings before the program is there, and keeps them", async ({ page }) => {
  const readings = async () => {
    await expect(page.locator(".panel.humidity .big-number")).toContainText(/\d/);
    await expect(page.locator(".uv-number")).toHaveText(/\d/);
    await expect(page.locator(".home-watering-verdict")).toHaveText(/\S/);
    await expect(page.locator(".home-watering-verdict")).not.toContainText("Checking");
  };
  await page.route("**/pkg/*.wasm", route => route.abort());
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await readings();
  await expect(page.locator("html")).not.toHaveAttribute("data-hydrated", "true");
  await page.unroute("**/pkg/*.wasm");
  // What the page says about its missing program is not what is tested here.
  errors.length = 0;

  const stream = page.waitForResponse(LIVE);
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  expect((await stream).ok()).toBe(true);
  await readings();
  await fits(page);
  // The other pages are one tap away.
  await page.getByRole("navigation", { name: "Primary mobile" }).getByRole("link", { name: /^Irrigation/ }).tap();
  await expect(page).toHaveURL(/\/irrigation$/);
  await expect(page.locator(".next-run-headline")).toHaveText(/\S/);
});

test("Irrigation opens the Quick Run sheet by touch and closes it", async ({ page }) => {
  const writes: string[] = [];
  page.on("request", request => { if (request.method() !== "GET") writes.push(`${request.method()} ${request.url()}`); });
  // The demo's controller has no Quick Run.
  const zones = [["front", "Front lawn"], ["back", "Back yard"], ["side", "Side yard and the long garden border"], ["beds", "Flower beds"]]
    .map(([zone, name]) => ({ zone, name, max_seconds: 1800 }));
  await page.route(/\/api\/(v1\/)?irrigation\/quick-run$/, route => route.request().method() === "GET"
    ? route.fulfill({ json: { available: true, zones, run: null, reason: null } }) : route.abort());
  await page.goto("/irrigation", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  await expect(page.locator(".next-run-headline")).toHaveText(/\S/);
  await fits(page);
  const button = page.locator(".quick-run-entry").getByRole("button", { name: "Quick Run", exact: true });
  await button.tap();
  const sheet = page.getByRole("dialog", { name: "Quick Run", exact: true });
  await expect(sheet).toBeVisible();
  await animationsOver(page);
  // All of it is on the screen, and a zone can be chosen in it.
  const box = (await sheet.boundingBox())!;
  const screen = page.viewportSize()!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(screen.width + 1);
  expect(box.y + box.height).toBeLessThanOrEqual(screen.height + 1);
  const start = sheet.getByRole("button", { name: "Start Quick Run", exact: true });
  await expect(start).toBeDisabled();
  await sheet.getByRole("button", { name: "Select all", exact: true }).tap();
  await expect(start).toBeEnabled();
  await expect(start).toBeInViewport();
  await sheet.getByRole("button", { name: "Close", exact: true }).tap();
  await expect(sheet).not.toBeVisible();
  // The page answers again.
  await button.tap();
  await expect(sheet).toBeVisible();
  expect(writes).toEqual([]);
});

test("Settings finds a page, opens it and goes back", async ({ page }) => {
  await page.goto("/settings", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  await expect(page.getByRole("heading", { level: 1, name: "Settings", exact: true })).toBeVisible();
  await fits(page);
  const rows = page.locator(".settings-row");
  const all = await rows.count();
  expect(all).toBeGreaterThan(5);
  await page.getByRole("searchbox", { name: "Find a setting" }).fill("retention");
  await page.getByRole("link", { name: "History retention", exact: false }).tap();
  await expect(page.getByRole("heading", { name: "History retention", exact: true })).toBeVisible();
  await fits(page);
  await page.goBack();
  await expect(page.getByRole("heading", { level: 1, name: "Settings", exact: true })).toBeVisible();
  await expect(rows).toHaveCount(all);
});

// WebKit draws the list of a select itself: white, under the app's near-white
// words, as long as the page does not say that it is dark.
test("menus follow the theme, and form fields are in the app's typeface", async ({ page }) => {
  await page.goto("/settings/theme", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  expect(await foreignType(page), "Settings, Theme").toEqual([]);
  await schemeFollowsTheme(page);
  for (const [path, field] of [["/history", ".runlog-tools__month"], ["/irrigation", ".rain-delay__custom"]]) {
    await leaveFor(page, path);
    await hydrated(page);
    await expect(page.locator(field)).toBeAttached();
    expect(await foreignType(page), path).toEqual([]);
  }
});

// A browser on an iPhone has no push alerts for a page; an app on the home
// screen does. Playwright's WebKit has none either. The page is asked for under
// a name with a certificate and under one without, whatever the server under
// test has, because that is what its advice goes by.
for (const [scheme, advice] of [
  ["https", "On an iPhone or iPad, notifications need LocalSky on the home screen."],
  ["http", "Notifications need a secure address. Open LocalSky by its https address."],
]) test(`Notifications says what an iPhone needs, over ${scheme}`, async ({ page, baseURL }) => {
  const name = `${scheme}://localsky.test`;
  await page.route(url => url.origin === name, async route => {
    const url = route.request().url().replace(name, new URL(baseURL!).origin);
    // The stream has no end, so it cannot be fetched and handed on.
    if (LIVE.test(url)) return route.fulfill(live({}));
    return route.fulfill({ response: await route.fetch({ url }) });
  });
  await page.goto(`${name}/settings/notifications`, { waitUntil: "domcontentloaded" });
  await hydrated(page);
  expect(await page.evaluate(() => isSecureContext)).toBe(scheme === "https");
  expect(await page.evaluate(() => "PushManager" in window)).toBe(false);
  const device = page.getByRole("region", { name: "This device's notifications" });
  const connect = device.getByRole("button", { name: "Connect this device", exact: true });
  const again = device.getByRole("button", { name: "Check again", exact: true });
  await expect(device.locator(".pwa-preferences__state")).toContainText(advice);
  await expect(connect).toHaveCount(0);
  await expect(device.getByRole("button", { name: "Disconnect", exact: true })).toHaveCount(0);
  await fits(page);
  // Asked again, it says the same and is not stuck.
  await again.tap();
  await drawn(page);
  await expect(device.locator(".pwa-preferences__state")).toContainText(advice);
  await expect(again).toBeEnabled();
  await expect(connect).toHaveCount(0);
});

test("the setup wizard starts with its first question", async ({ page }) => {
  // The answer goes into a draft on the server; this one stays in the browser.
  let draft = await (await page.request.get("/api/v1/wizard/draft")).json();
  await page.route(/\/api\/(v1\/)?wizard\/draft$/, route => {
    if (route.request().method() === "PUT") draft = route.request().postDataJSON();
    return route.fulfill({ json: draft });
  });
  await page.goto("/setup", { waitUntil: "domcontentloaded" });
  await hydrated(page);
  const step = page.locator(".setup-progress__count");
  await expect(step).toHaveText("Step 1 of 11");
  await expect(page.getByRole("radio", { name: /^Weather and watering/ })).toBeChecked();
  await fits(page);
  await page.getByRole("radio", { name: /^Weather only/ }).tap();
  await expect(step).toHaveText("Step 1 of 6");
  await expect(page.getByRole("link", { name: "Next", exact: true })).toBeVisible();
});

test("the sign-in form opens the page and keeps the session", async ({ page, request }) => {
  test.skip(process.env.FRESH_INSTALL !== "1", "creates the owner account of the instance it runs on");
  // The same account as in sign-in.spec.ts, whichever file comes first.
  const owner = { username: "owner", password: "only-for-this-test" };
  const created = await request.post("/api/v1/auth/setup", { data: owner });
  expect([201, 409], await created.text()).toContain(created.status());

  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page).toHaveURL(/\/login$/);
  await hydrated(page);
  await fits(page);
  const button = page.getByRole("button", { name: "Sign in", exact: true });
  await page.locator('input[autocomplete="username"]').fill(owner.username);
  await page.locator('input[autocomplete="current-password"]').fill("not this one");
  await button.tap();
  await expect(page.getByRole("alert").filter({ hasText: "Invalid username or password." })).toBeVisible();
  await expect(page).toHaveURL(/\/login$/);
  await page.locator('input[autocomplete="current-password"]').fill(owner.password);
  await button.tap();
  await expect(page).not.toHaveURL(/\/login/);
  await hydrated(page);
  // The browser keeps the session over a new load.
  await leaveFor(page, "/settings");
  await expect(page).toHaveURL(/\/settings$/);
  await expect(page.getByRole("heading", { level: 1, name: "Settings", exact: true })).toBeVisible();
});
