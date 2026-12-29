import { test, expect } from "@playwright/test";
import { startEmpty } from "./fixtures/live";

// An ESPHome device as a controller, in the real interface: chosen in the
// picker, its fields in view, its zones listed, and a zone bound to one of
// them. Everything the flow reads or changes is answered here; the adapter has
// its own test against a real node (tests/esphome_node.rs).

// The app registers a service worker; route interception must see every fetch.
test.use({ serviceWorkers: "block" });

const KEY = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const FOUND = [
  { station_id: "switch.front_lawn", name: "Front Lawn" },
  { station_id: "valve.garden_beds", name: "Garden Beds" },
];

test("an ESPHome device is added with its address and key, and lists its zones", async ({
  page,
}) => {
  let stored: any = { schema_version: 2, sources: [], controllers: [], zones: {} };
  let asked: any = null;
  const unexpected: string[] = [];

  await startEmpty(page);
  await page.route("**/api/**", async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace("/api/v1/", "/api/");
    if (path === "/api/config" && req.method() === "PUT") {
      stored = req.postDataJSON();
      await route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
    } else if (path === "/api/config") {
      await route.fulfill({ json: stored });
    } else if (path === "/api/devices") {
      await route.fulfill({ json: stored.controllers.map((c: any) => ({
        id: `controller:${c.id}`, source_id: c.id, name: c.id,
        kind: "irrigation_controller", origin: "native", online: true,
        enabled: true, children: [],
      })) });
    } else if (path === "/api/wizard/scan_zones") {
      asked = req.postDataJSON();
      await route.fulfill({ json: { zones: FOUND } });
    } else if (!["GET", "HEAD"].includes(req.method())) {
      unexpected.push(`${req.method()} ${path}`);
      await route.fulfill({ status: 409, json: { error: "Unexpected fixture write" } });
    } else {
      await route.continue();
    }
  });

  await page.goto("/settings?section=devices", { waitUntil: "networkidle" });
  await page.getByRole("link", { name: "Add a device", exact: true }).click();
  await page.getByRole("dialog", { name: "Add a device" }).getByRole("button", { name: /^Controller/ }).click();
  await page.getByRole("radio", { name: "ESPHome device", exact: true }).click();

  // The three fields are in view, each with its hint.
  const field = (label: string) =>
    page.locator(`.ui-form-field:has(label:text-is("${label}"))`);
  await expect(field("Address").locator("input")).toBeVisible();
  await expect(field("Encryption key").locator("input")).toHaveAttribute("type", "password");
  await expect(field("Encryption key")).toContainText("under api, encryption, key");
  await expect(field("Port").locator("input")).toHaveValue("6053");

  await page.getByRole("textbox", { name: "Name", exact: true }).fill("garden_board");
  await field("Address").locator("input").fill("192.0.2.60");
  await field("Encryption key").locator("input").fill(KEY);

  // The scan asks the device with what is in the form, before it is saved.
  await page.getByRole("button", { name: "Scan zones", exact: true }).click();
  await expect(page.getByText("Front Lawn")).toBeVisible();
  await expect(page.getByText("valve.garden_beds")).toBeVisible();
  expect(asked.controller.kind).toBe("esphome_native");
  expect(asked.controller.config.host).toBe("192.0.2.60");

  await page.getByRole("button", { name: "Add controller", exact: true }).click();
  await expect(page.getByText(/Saved\./)).toBeVisible();
  const saved = stored.controllers.find((c: any) => c.id === "garden_board");
  expect(saved.kind).toBe("esphome_native");
  expect(saved.config).toMatchObject({ host: "192.0.2.60", port: 6053, encryption_key: KEY });
  expect(unexpected).toEqual([]);
});

test("a zone is bound to a switch the ESPHome device reported", async ({ page }) => {
  let stored: any = {
    schema_version: 1,
    deployment: { display_name: "Home", location: { lat: 28.5, lon: -81.4 } },
    sources: [],
    controllers: [{
      id: "garden_board", default: true, enabled: true, kind: "esphome_native",
      config: {
        host: "192.0.2.60", port: 6053, encryption_key: "***redacted***",
        zone_entity_map: {},
      },
    }],
    zones: {
      front_yard: {
        display_name: "Front Yard", area_sqft: 1000.0, species: "st_augustine",
        soil_texture: "sandy_loam", sprinkler_type: "rotor",
        controller_id: "garden_board", controller_station: "",
      },
    },
  };
  await page.route("**/api/config", async (route) => {
    const req = route.request();
    if (req.method() === "PUT") {
      stored = req.postDataJSON();
      await route.fulfill({ json: { ok: true, restart_required: false } });
    } else {
      await route.fulfill({ json: stored });
    }
  });
  await page.route("**/api/v1/wizard/scan_zones", (route) =>
    route.fulfill({ json: { zones: FOUND } }));

  await page.goto("/settings/zones?edit=front_yard", { waitUntil: "networkidle" });
  await expect(page.getByText("No station", { exact: true }).first()).toBeVisible();

  const station = page.locator('.ui-form-field:has(label:text-is("Controller station"))');
  await station.locator("input").click();
  await station.locator("select").selectOption("switch.front_lawn");
  await expect(station.locator("input")).toHaveValue("switch.front_lawn");
  await page.getByRole("button", { name: "Save zone changes" }).click();
  await expect(page.getByText(/Saved\./)).toBeVisible();
  expect(stored.zones.front_yard.controller_station).toBe("switch.front_lawn");
  expect(stored.zones.front_yard.controller_zone_name).toBe("Front Lawn");

  await page.reload({ waitUntil: "networkidle" });
  await expect(page.getByText("No station", { exact: true })).toHaveCount(0);
});
