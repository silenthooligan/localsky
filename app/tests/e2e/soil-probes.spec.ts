import { test, expect } from "@playwright/test";

test.use({ serviceWorkers: "block" });

for (const width of [1280, 390]) {
  test(`multiple soil probes persist aggregation, exclusion and timeout at ${width}px`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width, height: 900 });
    const ids = [1, 2, 3, 4].map(n => `source:fixture:soilmoisture${n}`);
    let stored: any = {
      schema_version: 3,
      deployment: { location: { lat: 51.5, lon: -0.1 }, units: "imperial" },
      sources: [], controllers: [{
        id: "fixture-controller", kind: "opensprinkler_direct", default: true, enabled: true,
        config: { host: "192.0.2.1", port: 80, password_md5: "fixture" },
      }],
      zones: { bed: {
        display_name: "Planter boxes", area_sqft: 100, species: "tall_fescue",
        soil_texture: "loam", sprinkler_type: "drip", controller_id: "fixture-controller",
        controller_station: "1", soil_sensor_id: ids[0],
        target_min_pct_soil: 30, saturation_pct_soil: 70,
      } },
    };
    const writes: any[] = [];
    const errors: string[] = [];
    page.on("pageerror", error => errors.push(error.message));
    await page.route("**/api/**", async route => {
      const request = route.request();
      const path = new URL(request.url()).pathname.replace("/api/v1/", "/api/");
      if (path === "/api/config") {
        if (request.method() === "PUT") {
          stored = request.postDataJSON();
          writes.push(stored);
          return route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
        }
        return route.fulfill({ json: stored });
      }
      if (path === "/api/sensors/soil") return route.fulfill({ json: ids.map((id, n) => ({
        id, label: `Probe ${n+1}`, current_pct: [74, 40, 36, 29][n], source: "fixture",
      })) });
      if (!["GET", "HEAD"].includes(request.method())) return route.fulfill({ status: 409, json: { error: "Unexpected fixture write" } });
      return route.continue();
    });
    const probes = () => page.getByRole("region", { name: "Soil probes", exact: true }).locator(".form-row");
    const probe = (n: number) => probes().nth(n - 1);
    const openEditor = async () => {
      await page.goto("/settings/zones?edit=bed", { waitUntil: "domcontentloaded" });
      await page.waitForFunction(() => document.documentElement.dataset.hydrated === "true");
      await expect(page.getByRole("textbox", { name: "Name", exact: true })).toHaveValue("Planter boxes");
      // The probes are on the form, with nothing to open first.
      await expect(page.getByRole("region", { name: "Soil probes", exact: true }).locator(".form-row").first()).toBeVisible();
    };
    await openEditor();
    await expect(probes()).toHaveCount(1);
    for (const id of ids.slice(1)) await page.getByRole("combobox", { name: "Add a probe", exact: true }).selectOption(id);
    await expect(probes()).toHaveCount(4);
    await page.getByRole("combobox", { name: "Several probes count as", exact: true }).selectOption("minimum");
    await probe(1).getByRole("switch", { name: "Counts for this zone" }).click();
    await probe(2).getByRole("combobox", { name: "A reading counts for", exact: true }).selectOption("900");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(true);
    await page.screenshot({ path: testInfo.outputPath(`soil-probes-${width}.png`), fullPage: true });
    await page.getByRole("button", { name: "Save zone changes", exact: true }).click();
    await expect.poll(() => writes.length).toBe(1);
    const zone = stored.zones.bed;
    expect(zone.soil_sensor_id).toBeNull();
    expect(zone.soil_aggregation).toBe("minimum");
    expect(zone.soil_probes.map((p: any) => p.sensor_id)).toEqual(ids);
    expect(zone.soil_probes[0].excluded_from_decisions).toBe(true);
    expect(zone.soil_probes[1].stale_after_s).toBe(900);
    await openEditor();
    await expect(probes()).toHaveCount(4);
    await expect(probe(1).getByRole("switch", { name: "Counts for this zone" })).toHaveAttribute("aria-checked", "false");
    await expect(page.getByRole("combobox", { name: "Several probes count as", exact: true })).toHaveValue("minimum");
    await expect(probe(2).getByRole("combobox", { name: "A reading counts for", exact: true })).toHaveValue("900");
    expect(errors).toEqual([]);
  });
}

for (const width of [1280, 390]) {
  test(`a removed Home Assistant probe leaves the lists and comes back at ${width}px`, async ({ page }, testInfo) => {
    await page.setViewportSize({ width, height: 900 });
    const id = "ha:sensor.old_planter_soil_moisture";
    let stored: any = {
      schema_version: 3,
      deployment: { location: { lat: 51.5, lon: -0.1 }, units: "imperial" },
      sources: [], controllers: [], zones: {}, ui: { hidden_soil_probes: [] },
    };
    const writes: any[] = [];
    const removes: any[] = [];
    const undone: any[] = [];
    const errors: string[] = [];
    page.on("pageerror", error => errors.push(error.message));
    const inventory = () => {
      const listed = !stored.ui.hidden_soil_probes.includes(id);
      return {
        gateways: listed ? [{ source_id: "home_assistant", label: "Home Assistant", kind: "home_assistant", online: true, soil_count: 1 }] : [],
        soil: listed ? [{
          id, channel_label: "Old planter soil moisture (HA)", source_id: "home_assistant",
          source_label: "Home Assistant", source_kind: "home_assistant", moisture_pct: 31, age_s: 60,
        }] : [],
        flow: [],
      };
    };
    await page.route("**/api/**", async route => {
      const request = route.request();
      const path = new URL(request.url()).pathname.replace("/api/v1/", "/api/");
      if (path === "/api/config") {
        if (request.method() === "PUT") {
          stored = request.postDataJSON();
          writes.push(stored);
          return route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
        }
        return route.fulfill({ json: stored });
      }
      if (path === "/api/sensors/inventory") return route.fulfill({ json: inventory() });
      if (path === "/api/sensors/soil/remove" && request.method() === "POST") {
        removes.push(request.postDataJSON());
        stored.ui.hidden_soil_probes.push(id);
        return route.fulfill({ json: { zones_unbound: 0, gateway: "skipped", detail: "" } });
      }
      if (path === "/api/config/put_back" && request.method() === "POST") {
        undone.push(request.postDataJSON());
        stored.ui.hidden_soil_probes = [];
        return route.fulfill({ json: { saved: 2, restart_required: false, restart_reasons: [] } });
      }
      if (!["GET", "HEAD"].includes(request.method())) return route.fulfill({ status: 409, json: { error: "Unexpected fixture write" } });
      return route.continue();
    });
    await page.goto("/settings/sensors", { waitUntil: "domcontentloaded" });
    await page.waitForFunction(() => document.documentElement.dataset.hydrated === "true");
    const probe = page.getByText("Old planter soil moisture (HA)", { exact: true });
    await expect(probe).toBeVisible();
    await expect(page.locator(".quiet-list__row")).toHaveCount(0);

    // It goes at once, without a question.
    const remove = page.getByRole("button", { name: "Remove probe", exact: true });
    const row = page.locator(".quiet-list__row");
    await remove.click();
    await expect(page.getByText("Old planter soil moisture (HA) removed.", { exact: true })).toBeVisible();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    expect(removes).toEqual([{ probe_id: id, also_gateway: true }]);
    await expect(probe).toHaveCount(0);
    await expect(row).toHaveCount(1);

    // Undo puts it back where it was.
    await page.getByRole("button", { name: "Undo", exact: true }).click();
    await expect(page.getByText("Old planter soil moisture (HA) is back.", { exact: true })).toBeVisible();
    expect(undone).toEqual([{ kind: "probe", id }]);
    await expect(probe).toBeVisible();
    await expect(row).toHaveCount(0);

    // Removed again and left: it is offered back under Removed probes.
    await remove.click();
    await expect(probe).toHaveCount(0);
    await expect(row).toHaveCount(1);
    await expect(row).toContainText("sensor.old_planter_soil_moisture (Home Assistant)");
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth + 1)).toBe(true);
    await page.screenshot({ path: testInfo.outputPath(`removed-probes-${width}.png`), fullPage: true });

    await page.getByRole("button", { name: "Show sensor.old_planter_soil_moisture (Home Assistant) again", exact: true }).click();
    await expect.poll(() => writes.length).toBe(1);
    expect(stored.ui.hidden_soil_probes).toEqual([]);
    await expect(probe).toBeVisible();
    await expect(row).toHaveCount(0);

    // Gone from the list on the server since the page was loaded: it says so
    // and saves nothing.
    await remove.click();
    await expect(row).toHaveCount(1);
    stored.ui.hidden_soil_probes = [];
    await row.getByRole("button").click();
    await expect(page.getByText("This probe is not among the removed ones any more.")).toBeVisible();
    await expect(row).toHaveCount(0);
    expect(writes).toHaveLength(1);
    expect(errors).toEqual([]);
  });
}
