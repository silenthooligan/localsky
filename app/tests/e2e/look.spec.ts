import { test, expect } from "@playwright/test";
import type { Page } from "@playwright/test";
import { fixedScreen, openFixed } from "./fixtures/fixed";
import { animationsOver, atRest } from "./fixtures/settled";

// Pictures for somebody to look at. Nothing is compared, and the suite does not
// run this file: page-pictures.yml does, with "look" switched on. It builds the
// branch or any commit, so a change can be shown before and after, each from a
// real build and on the same data. The pictures land in look/.

const PAGES = [
  { name: "weather", path: "/" },
  { name: "irrigation", path: "/irrigation" },
  { name: "zones", path: "/zones" },
  { name: "zone", path: "/zones/back_yard" },
  { name: "week", path: "/week" },
  { name: "decisions", path: "/irrigation/decisions" },
  { name: "history", path: "/history" },
  { name: "sensors", path: "/sensors" },
  { name: "rules", path: "/rules" },
  { name: "simulator", path: "/simulator" },
  { name: "about", path: "/about" },
  { name: "settings", path: "/settings" },
  { name: "devices", path: "/settings?section=devices" },
  { name: "notifications", path: "/settings?section=notifications" },
  { name: "setup", path: "/setup/location" },
  { name: "setup-zones", path: "/setup/zones" },
];
const button = (name: RegExp) => (page: Page) => page.getByRole("button", { name }).first();
const OPENED = [
  // Opens by its address.
  { name: "zone-editor", path: "/settings/zones?edit=back_yard" },
  { name: "quick-run", path: "/zones", press: button(/Quick Run/) },
  // As an installation answers that has no controller to run.
  { name: "quick-run-unavailable", path: "/zones", press: button(/Quick Run/), quickRun: false },
  { name: "add-device", path: "/settings?section=devices", press: button(/Add a device/) },
  // A question that a side panel asks.
  { name: "schedule-question", path: "/settings?section=schedules", press: button(/Add schedule/),
    ask: (page: Page) => page.getByRole("switch", { name: "Water even in freezing or windy weather" }) },
];

// Tall windows for the pages, so that one picture shows most of one.
const TALL = [
  { name: "desktop", width: 1280, height: 1300 },
  { name: "phone", width: 390, height: 1500 },
];
const WINDOW = [
  { name: "desktop", width: 1280, height: 720 },
  { name: "phone", width: 390, height: 844 },
];

for (const theme of ["dark", "light"]) {
  for (const screen of TALL) {
    test.describe(`${theme}, ${screen.name}`, () => {
      test.use(fixedScreen(screen));
      for (const p of PAGES) {
        test(p.name, async ({ page }) => {
          await page.addInitScript((t) => localStorage.setItem("theme", t), theme);
          await openFixed(page, p.path, true);
          await atRest(page);
          await page.screenshot({ path: `look/${p.name}-${theme}-${screen.name}.png`, animations: "disabled" });
        });
      }
    });
  }
  for (const screen of WINDOW) {
    test.describe(`${theme}, ${screen.name}, opened`, () => {
      test.use(fixedScreen(screen));
      for (const o of OPENED) {
        test(o.name, async ({ page }) => {
          await page.addInitScript((t) => localStorage.setItem("theme", t), theme);
          const answered = o.quickRun === false;
          await openFixed(page, o.path, true, answered ? {
            "/api/irrigation/quick-run": { available: false, reason: "No controller is ready for Quick Run.", run: null, zones: [] },
          } : {});
          await atRest(page);
          await o.press?.(page).click();
          if (o.ask) await o.ask(page).click();
          await expect(page.locator(".sheet--open")).toHaveCount(o.ask ? 2 : 1);
          await page.mouse.move(0, 0);
          await animationsOver(page);
          await page.screenshot({ path: `look/${o.name}-${theme}-${screen.name}.png`, animations: "disabled" });
        });
      }
    });
  }
}
