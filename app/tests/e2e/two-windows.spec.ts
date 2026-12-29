import { test, expect, Page } from "@playwright/test";
import type { Route } from "@playwright/test";
import { taken } from "./fixtures/settled";

// Two people, or two windows, with the settings open. The settings are kept in
// the test: like the server, it names a revision with every copy it hands out
// and refuses a save that was made from an older one.
test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });
test.afterEach(({ page }) => page.unrouteAll({ behavior: "ignoreErrors" }));

const REVISION = "x-localsky-config-revision";
const REFUSED = "Settings were changed somewhere else, so this was not saved.";

function kept<T>(config: T) {
  let revision = 1;
  let meanwhile: ((config: T) => T) | undefined;
  const server = {
    config,
    saves: [] as T[],
    refused: 0,
    // Somebody else saves while the page's next save is on its way.
    whileSaving: (change: (config: T) => T) => { meanwhile = change; },
    answer: (route: Route, more: object): Promise<void> =>
      route.fulfill({ status: 200, headers: { [REVISION]: `r${revision}` }, ...more }),
    save: (route: Route, next: T, more: () => object): Promise<void> => {
      if (meanwhile) {
        server.config = meanwhile(structuredClone(server.config));
        meanwhile = undefined;
        revision++;
      }
      if (route.request().headers()[REVISION] !== `r${revision}`) {
        server.refused++;
        return server.answer(route, { status: 409, json: { error: "config_changed", detail: REFUSED } });
      }
      server.config = next;
      server.saves.push(next);
      revision++;
      return server.answer(route, more());
    },
  };
  return server;
}

async function settings(page: Page, config: any) {
  const server = kept(config);
  await page.route(/\/api\/(v1\/)?config$/, (route) => route.request().method() === "PUT"
    ? server.save(route, route.request().postDataJSON(), () => ({
      json: { saved: 1, restart_required: false, restart_reasons: [], config: server.config },
    }))
    : server.answer(route, { json: server.config }));
  return server;
}

async function open(page: Page, path: string) {
  await page.goto(path, { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
}

const bar = (page: Page) => page.getByRole("region", { name: "Unsaved changes" });
const press = (page: Page, name: string) => bar(page).getByRole("button", { name, exact: true }).click();
const YARD = { deployment: { location: { lat: 40, lon: -100, elevation_m: 700 }, timezone: "America/Chicago", display_name: "Example garden" } };

test("a refused save keeps what was typed and offers the current settings", async ({ page }) => {
  const server = await settings(page, structuredClone(YARD));
  await open(page, "/settings/location");
  const name = page.getByLabel("Name", { exact: true });
  const zone = page.getByLabel("Timezone", { exact: true });
  await expect(name).toHaveValue("Example garden");
  await name.fill("My garden");
  server.whileSaving((c) => {
    Object.assign(c.deployment, { display_name: "Their garden", timezone: "Europe/London" });
    return c;
  });
  await press(page, "Save changes");
  await expect(bar(page).getByRole("alert")).toHaveText(`${REFUSED} What you typed is still here.`);
  await expect(name).toHaveValue("My garden");
  await expect(zone).toHaveValue("America/Chicago");
  expect(server.refused).toBe(1);
  expect(server.saves).toEqual([]);
  expect(server.config.deployment.display_name).toBe("Their garden");
  await page.screenshot({ path: "test-results/two-windows-form.png" });

  // The current ones come in under it, and nothing is saved by that.
  await press(page, "Load the current settings");
  await expect(zone).toHaveValue("Europe/London");
  await expect(name).toHaveValue("My garden");
  await expect(bar(page).getByText("Unsaved changes", { exact: true })).toBeVisible();
  expect(server.saves).toEqual([]);

  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.config.deployment).toMatchObject({ display_name: "My garden", timezone: "Europe/London" });

  // The page goes on from what was stored, so the next save works too.
  await name.fill("Front garden");
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.config.deployment).toMatchObject({ display_name: "Front garden", timezone: "Europe/London" });
  expect(server.saves).toHaveLength(2);
  expect(server.refused).toBe(1);
});

test("changes to two different settings both stay, and nobody is asked", async ({ page }) => {
  const server = await settings(page, structuredClone(YARD));
  await open(page, "/settings/location");
  const name = page.getByLabel("Name", { exact: true });
  await expect(name).toHaveValue("Example garden");
  await name.fill("My garden");
  server.whileSaving((c) => {
    c.deployment.timezone = "Europe/London";
    return c;
  });
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.refused).toBe(1);
  expect(server.config.deployment).toMatchObject({ display_name: "My garden", timezone: "Europe/London" });
  await expect(page.getByLabel("Timezone", { exact: true })).toHaveValue("Europe/London");
});

test("an elevation typed over a moved place goes to the new place", async ({ page }) => {
  const server = await settings(page, structuredClone(YARD));
  await open(page, "/settings/location");
  const field = (name: string) => page.getByLabel(name, { exact: true });
  await expect(field("Elevation (m)")).toHaveValue("700");
  await field("Elevation (m)").fill("720");
  server.whileSaving((c) => {
    c.deployment.location = { lat: 45, lon: -90, elevation_m: 300 };
    return c;
  });
  await press(page, "Save changes");
  await expect(bar(page).getByRole("alert")).toHaveText(`${REFUSED} What you typed is still here.`);
  await press(page, "Load the current settings");
  await expect(field("Latitude")).toHaveValue("45");
  await expect(field("Longitude")).toHaveValue("-90");
  await expect(field("Elevation (m)")).toHaveValue("720");
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.config.deployment.location).toEqual({ lat: 45, lon: -90, elevation_m: 720 });
});

// The demo keeps its file to itself, so this is an installation.
async function installation(page: Page) {
  await page.route(/\/api\/(v1\/)?info$/, async (route) => {
    const response = await route.fetch();
    return route.fulfill({ json: { ...await response.json(), demo: false } });
  });
}

test("the raw file is not saved over a newer one, and Undo brings the typed text back", async ({ page }) => {
  const server = kept("schema_version = 4\n");
  await page.route(/\/api\/v1\/config\/raw(\?.*)?$/, (route) => route.request().method() === "PUT"
    ? server.save(route, route.request().postData() ?? "", () => ({ json: { ok: true } }))
    : server.answer(route, { contentType: "text/plain", body: server.config }));
  await installation(page);
  await open(page, "/settings");
  await expect(page.locator("html")).not.toHaveAttribute("data-demo", "true");
  await page.locator(".settings-shell__list").getByRole("button", { name: /^Advanced/ }).click();
  const file = page.locator(".raw-toml-textarea");
  await expect(file).toHaveValue("schema_version = 4\n");

  const typed = "schema_version = 4\n# mine\n";
  await file.fill(typed);
  server.whileSaving(() => "schema_version = 4\n# theirs\n");
  await press(page, "Save changes");
  await expect(bar(page).getByRole("alert")).toHaveText(`${REFUSED} What you typed is still here.`);
  await expect(file).toHaveValue(typed);
  expect(server.saves).toEqual([]);

  await press(page, "Load the current settings");
  await expect(file).toHaveValue("schema_version = 4\n# theirs\n");
  await page.locator(".ui-toast").filter({ hasText: "in place of what you typed" })
    .getByRole("button", { name: "Undo", exact: true }).click();
  await expect(file).toHaveValue(typed);
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.saves).toEqual([typed]);
});

test("the file and the backup settings above it are saved with what somebody else chose", async ({ page }) => {
  const server = await settings(page, {
    file: "schema_version = 4\n",
    persistence: { retention_days: 90, backup: { enabled: true, hour: 1, keep: 3 } },
  });
  const files: string[] = [];
  await page.route(/\/api\/v1\/config\/raw(\?.*)?$/, (route) => {
    if (route.request().method() !== "PUT") return server.answer(route, { contentType: "text/plain", body: server.config.file });
    const file = route.request().postData() ?? "";
    files.push(file);
    return server.save(route, { ...server.config, file }, () => ({ json: { ok: true } }));
  });
  await installation(page);
  await open(page, "/settings");
  await page.locator(".settings-shell__list").getByRole("button", { name: /^Advanced/ }).click();
  const part = page.locator("#backup");
  const time = part.getByLabel("Time", { exact: true });
  const keep = part.getByLabel("How many to keep", { exact: true });
  const file = page.locator(".raw-toml-textarea");
  await expect(time).toHaveValue("1");
  await expect(file).toHaveValue("schema_version = 4\n");
  const theirs = (change: object) => server.whileSaving((c) => {
    Object.assign(c.persistence.backup, change);
    c.file += "# theirs\n";
    return c;
  });

  // Two different fields: both stay, and the file is read again.
  await time.selectOption("4");
  theirs({ keep: 7 });
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.config.persistence.backup).toEqual({ enabled: true, hour: 4, keep: 7 });
  await expect(keep).toHaveValue("7");
  await expect(file).toHaveValue("schema_version = 4\n# theirs\n");
  expect(files, "the file is not written for it").toEqual([]);

  // The same field: the choice here waits for a word.
  await time.selectOption("5");
  theirs({ hour: 2 });
  await press(page, "Save changes");
  await expect(bar(page).getByRole("alert")).toHaveText(`${REFUSED} What you typed is still here.`);
  await press(page, "Load the current settings");
  await expect(time).toHaveValue("5");
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(server.config.persistence.backup).toEqual({ enabled: true, hour: 5, keep: 7 });

  // Both parts at once: the file first, and the choice over it.
  await expect(file).toHaveValue("schema_version = 4\n# theirs\n# theirs\n");
  await file.fill("schema_version = 4\n# mine\n");
  await keep.selectOption("2");
  await press(page, "Save changes");
  await expect(bar(page)).toHaveCount(0);
  expect(files).toEqual(["schema_version = 4\n# mine\n"]);
  expect(server.config).toMatchObject({ file: files[0], persistence: { backup: { enabled: true, hour: 5, keep: 2 } } });
  await expect(file).toHaveValue(files[0]);
});

test("after a restore, going back starts from the restored settings", async ({ page }) => {
  let revision = "r1";
  const asked: (string | undefined)[] = [];
  const answer = (route: Route, json: object) => route.fulfill({ headers: { [REVISION]: revision }, json });
  await installation(page);
  await page.route("**/api/v1/config/snapshots", (route) => answer(route, {
    snapshots: [{ ts: 1780000000, applied_at_epoch: 1780000000, schema_version: 4, note: null }],
  }));
  await page.route("**/api/v1/backup/restore", (route) => {
    revision = "r2";
    return answer(route, { ok: true, note: "Restart to finish." });
  });
  await page.route("**/api/v1/config/rollback", (route) => {
    asked.push(route.request().headers()[REVISION]);
    return answer(route, { ok: true, restored_ts: 1780000000, restart_required: false, restart_reasons: [] });
  });
  await open(page, "/settings/advanced");
  const back = page.locator(".quiet-list__row").getByRole("button", { name: /^Go back to / });
  await expect(back).toHaveCount(1);

  await page.locator('input[type="file"]').setInputFiles({ name: "example.tar.gz", mimeType: "application/gzip", buffer: Buffer.from("example") });
  const list = page.waitForResponse("**/api/v1/config/snapshots");
  await page.getByRole("dialog", { name: "Restore from this bundle?" }).getByRole("button", { name: "Restore", exact: true }).click();
  await expect(page.getByText("Restore accepted: Restart to finish.", { exact: true })).toBeVisible();
  await taken(page, list);

  await back.click();
  await page.getByRole("dialog", { name: "Go back to this configuration?" }).getByRole("button", { name: "Go back", exact: true }).click();
  await expect.poll(() => asked).toEqual(["r2"]);
});

test("a choice made again while the last one is being saved is the one that stays", async ({ page }) => {
  const server = await settings(page, { deployment: { address_parity: "not_applicable" }, engine: { watering_restrictions: [] } });
  let release = () => {};
  const held = new Promise<void>((done) => { release = done; });
  let sent = 0;
  await page.route(/\/api\/(v1\/)?config$/, async (route) => {
    if (route.request().method() === "PUT" && ++sent === 1) await held;
    return route.fallback();
  });
  await open(page, "/settings/restrictions");
  const choice = (name: string) => page.getByRole("radiogroup", { name: "House number" }).getByRole("radio", { name, exact: true });
  await expect(choice("Does not matter")).toHaveAttribute("aria-checked", "true");
  await expect(page.getByText("No restrictions yet", { exact: false })).toBeVisible();
  await choice("Odd").click();
  await expect.poll(() => sent).toBe(1);
  await choice("Even").click();
  release();
  await expect.poll(() => server.saves.map((c: any) => c.deployment.address_parity)).toEqual(["odd", "even"]);
  await expect(choice("Even")).toHaveAttribute("aria-checked", "true");
  await expect(choice("Odd")).toHaveAttribute("aria-checked", "false");
});

test("a list that saves by itself shows the current rows and can still take what was entered", async ({ page }) => {
  const rule = (id: string, name: string) => ({ id, name, enabled: true, effective: { kind: "all_year" }, forbidden_hour_start: 10, forbidden_hour_end: 16 });
  const server = await settings(page, {
    deployment: { address_parity: "odd" },
    engine: { watering_restrictions: [rule("noon", "Midday"), rule("summer", "Summer")] },
  });
  const names = () => server.config.engine.watering_restrictions.map((r: any) => r.name);
  await open(page, "/settings/restrictions");
  const cards = page.locator(".settings-card-list__item");
  await expect(cards).toHaveCount(2);
  // A screen reader hears what is put into a line that was there before.
  const announced = await page.locator('.settings-page > p[role="status"]').elementHandle();
  expect(await announced!.textContent()).toBe("");
  await cards.first().getByRole("button", { name: "Edit restriction Midday", exact: true }).click();
  await page.locator(".sheet--open").getByLabel("Name", { exact: true }).fill("My hours");
  server.whileSaving((c) => {
    c.engine.watering_restrictions = [{ ...rule("noon", "Their hours"), forbidden_hour_end: 18 }, rule("summer", "Their summer")];
    return c;
  });
  await page.getByRole("button", { name: "Save restriction changes", exact: true }).click();
  await expect(page.getByText(`${REFUSED} The list shows the current ones.`, { exact: true })).toBeVisible();
  expect(await announced!.textContent()).toBe(`${REFUSED} The list shows the current ones.`);
  await expect(cards.first()).toContainText("Their hours");
  expect(server.saves).toEqual([]);
  await page.screenshot({ path: "test-results/two-windows-list.png", fullPage: true });

  const mine = page.getByRole("button", { name: "Save what I entered instead", exact: true });
  await mine.click();
  await expect(cards.first()).toContainText("My hours");
  await expect(mine).toHaveCount(0);
  await expect.poll(names).toEqual(["My hours", "Their summer"]);
  // Only the name was entered here, so their hours stay.
  expect(server.config.engine.watering_restrictions[0]).toMatchObject({ forbidden_hour_start: 10, forbidden_hour_end: 18 });
});
