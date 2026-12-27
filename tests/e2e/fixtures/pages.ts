import { expect } from "@playwright/test";
import type { Page } from "@playwright/test";

// The routes that calm.spec.ts and in-view.spec.ts both walk, and how to open
// one: hydrated, fonts in, and the height at rest.

export const SETTINGS = [
  "devices", "sensors", "zones", "home-assistant", "location", "skip-rules",
  "engine", "restrictions", "schedules", "llm", "account", "notifications",
  "units", "radar", "theme", "help", "history", "advanced",
];
// The bare routes the app itself links to; each is the pane's page on its own.
const LINKED = ["zones", "skip-rules", "engine", "devices", "location", "restrictions", "notifications"];
const SETUP = [
  "welcome", "location", "sources", "controllers", "zones", "rules", "sensors",
  "llm", "notifications", "account", "review",
];
export const PAGES = [
  "/", "/irrigation", "/irrigation/decisions", "/week", "/zones",
  "/zones/back_yard", "/simulator", "/rules", "/history", "/sensors",
  "/settings", ...SETTINGS.map((s) => `/settings?section=${s}`),
  "/settings?section=devices&view=services", "/settings?section=devices&view=priority",
  "/settings?section=data-sources", ...LINKED.map((s) => `/settings/${s}`),
  ...SETUP.map((s) => `/setup/${s}`), "/login", "/about",
  "/parts", // every shared part; in no menu, and only the demo has it
];

export async function open(page: Page, path: string, base: string) {
  // Map tiles are external artwork; the map's controls and credits are ours.
  await page.route("**/*", (route) => {
    const own = new URL(route.request().url()).origin === new URL(base).origin;
    return own || route.request().resourceType() !== "image" ? route.fallback() : route.abort();
  });
  await page.goto(path, { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await page.evaluate(() => document.fonts.ready);
  // Panels that load after hydration change the page's height; wait until the
  // height holds still rather than for a fixed time.
  await page.waitForFunction(() => {
    const w = window as unknown as { __calm?: { h: number; n: number } };
    const h = document.documentElement.scrollHeight;
    const seen = (w.__calm ??= { h, n: 0 });
    if (seen.h === h) seen.n += 1; else { seen.h = h; seen.n = 0; }
    return seen.n >= 6;
  }, undefined, { polling: 100 });
}
