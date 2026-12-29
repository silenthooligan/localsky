import { test, expect } from "@playwright/test";
import { startEmpty } from "./fixtures/live";

// Issue #8 regression, end to end in the real UI: add a Rachio controller in
// Settings, scan its zones, and verify the scan RESULT lands where the user
// can act on it and survives saving from Devices and a reload. The original
// defect: the scan reported "Found 7" while the JSON never changed and the
// save persisted an empty map.
//
// Two things the scan produces, and this spec checks both:
//   1. the controller's zone_uuid_map, still filled and still read at
//      dispatch as the fallback that keeps a pre-picker config watering;
//   2. the bind table, which is what the user is actually shown now.
// Binding a zone through that table needs a SAVED controller, so the bind
// half is covered separately (zone-bind.spec.ts); this spec stays on the
// add-then-save path the issue described.
//
// Interaction-only (no screenshot baselines). All API traffic the flow
// mutates is stubbed with page.route so the spec runs against the read-only
// demo instance: the scan endpoint answers a canned 7-zone Rachio response
// (example uuids), the config PUT is captured in-memory, and the config GET
// serves the captured save back after reload. What is REAL here is the
// entire client: picker, form, scan merge, textarea sync, commit, save
// payload, and the editor re-seed after reload.

// The app registers a service worker; route interception must see every
// fetch, so keep workers out of this context.
test.use({ serviceWorkers: "block" });

const SCAN_ZONES = [
  { station_id: "1f00aa00-0000-4000-8000-000000000001", name: "Front Lawn" },
  { station_id: "1f00aa00-0000-4000-8000-000000000002", name: "Back Lawn" },
  { station_id: "1f00aa00-0000-4000-8000-000000000003", name: "Side Beds" },
  { station_id: "1f00aa00-0000-4000-8000-000000000004", name: "Garden" },
  { station_id: "1f00aa00-0000-4000-8000-000000000005", name: "Driveway Strip" },
  { station_id: "1f00aa00-0000-4000-8000-000000000006", name: "Back Fence" },
  { station_id: "1f00aa00-0000-4000-8000-000000000007", name: "Front Trees" },
];

test("Rachio scan fills zone_uuid_map, saves, and persists across reload", async ({
  page,
}) => {
  // In-memory "server": GET /api/config serves what the last PUT saved.
  let storedConfig: any = { schema_version: 2, sources: [], controllers: [], zones: {} };
  let putBody: any = null;
  let saveCount = 0;
  const unexpectedWrites: string[] = [];

  await startEmpty(page);
  await page.route("**/api/**", async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace("/api/v1/", "/api/");
    if (path === "/api/config" && req.method() === "PUT") {
      putBody = req.postDataJSON();
      storedConfig = putBody;
      saveCount += 1;
      await route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
    } else if (path === "/api/config" && req.method() === "GET") {
      await route.fulfill({ json: storedConfig });
    } else if (path === "/api/devices" && req.method() === "GET") {
      await route.fulfill({ json: storedConfig.controllers.map((c: any) => ({
        id: `controller:${c.id}`, source_id: c.id, name: c.id,
        kind: "irrigation_controller", origin: "native", online: true,
        enabled: true, children: [],
      })) });
    } else if (path === "/api/wizard/scan_zones" && req.method() === "POST") {
      await route.fulfill({ json: { zones: SCAN_ZONES } });
    } else if (!["GET", "HEAD"].includes(req.method())) {
      unexpectedWrites.push(`${req.method()} ${path}`);
      await route.fulfill({ status: 409, json: { error: "Unexpected fixture write" } });
    } else {
      await route.continue();
    }
  });

  await page.goto("/settings?section=devices", { waitUntil: "networkidle" });

  // With no device yet the empty state is the way in: its link opens the same
  // choices as the button does. Then pick the Rachio kind.
  await page.getByRole("link", { name: "Add a device", exact: true }).click();
  await page.getByRole("dialog", { name: "Add a device" }).getByRole("button", { name: /^Controller/ }).click();
  await page.getByRole("radio", { name: "Rachio", exact: true }).click();

  // Identity + connection fields. The token is the single password input;
  // the device id is the labeled text field of the Rachio connection form.
  await page.getByRole("textbox", { name: "Name", exact: true }).fill("rachio_main");
  await page.locator('input[type="password"]').fill("example-api-token");
  await page
    .locator('.ui-form-field:has(label:text-is("Device ID")) input')
    .fill("device-0001");

  // Scan. The bug: this used to only set a message; the JSON never changed.
  await page.getByRole("button", { name: "Scan zones", exact: true }).click();
  await expect(page.getByText("Found 7 zones. Save to keep them.")).toBeVisible();

  // Follow-through: the scan results land on screen as a table of the
  // controller's own zones with their ids, instead of a wall of JSON. While
  // ADDING there is nothing to bind to yet, so the table says so rather than
  // offering a dropdown that could not write anything.
  await expect(page.getByRole("heading", { name: "Its zones", exact: true })).toBeVisible();
  await expect(page.getByText("Front Lawn")).toBeVisible();
  await expect(
    page.getByText("1f00aa00-0000-4000-8000-000000000001"),
  ).toBeVisible();
  await expect(page.getByText(/Save this controller first/)).toBeVisible();

  // The stored text belongs to Nerd mode, and the map is filled in it.
  const textarea = page.getByRole("textbox", { name: "Configuration as text", exact: true });
  await expect(textarea).toHaveCount(0);
  await page.evaluate(() => { document.documentElement.dataset.nerd = "true"; });
  await expect(textarea).toBeVisible();
  await expect(textarea).toHaveValue(/zone_uuid_map/);
  await expect(textarea).toHaveValue(/"front_lawn": "1f00aa00-0000-4000-8000-000000000001"/);
  await expect(textarea).toHaveValue(/"front_trees": "1f00aa00-0000-4000-8000-000000000007"/);

  // Devices persists immediately: one Add action must write the scanned map.
  expect(saveCount).toBe(0);
  await page.getByRole("button", { name: "Add controller", exact: true }).click();
  await expect(page.getByText(/Saved\./)).toBeVisible();
  expect(saveCount).toBe(1);

  // The persisted PUT body carries the full 7-entry map.
  expect(putBody).not.toBeNull();
  const saved = putBody.controllers.find((c: any) => c.id === "rachio_main");
  expect(saved).toBeTruthy();
  expect(saved.kind).toBe("rachio");
  expect(Object.keys(saved.config.zone_uuid_map)).toHaveLength(7);
  expect(saved.config.zone_uuid_map.side_beds).toBe(
    "1f00aa00-0000-4000-8000-000000000003",
  );

  // Reload: the page refetches the (captured) config; editing the entry
  // shows the persisted map in the stored text.
  await page.reload({ waitUntil: "networkidle" });
  await page.getByRole("button", { name: "Edit rachio_main", exact: true }).click();
  await page.evaluate(() => { document.documentElement.dataset.nerd = "true"; });
  const reopened = page.getByRole("textbox", { name: "Configuration as text", exact: true });
  await expect(reopened).toBeVisible();
  await expect(reopened).toHaveValue(/zone_uuid_map/);
  await expect(reopened).toHaveValue(/"garden": "1f00aa00-0000-4000-8000-000000000004"/);
  await expect(reopened).toHaveValue(/"back_fence": "1f00aa00-0000-4000-8000-000000000006"/);
  expect(saveCount).toBe(1);
  expect(unexpectedWrites).toEqual([]);
});
