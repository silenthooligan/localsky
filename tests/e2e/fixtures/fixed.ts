import { expect } from "@playwright/test";
import type { ConsoleMessage, Page } from "@playwright/test";
import visualDemo from "./visual-demo.json";
import { liveFrom, startEmpty } from "./live";
import { still } from "./settled";

// How a page is opened for its picture: on recorded data, a clock that stands
// still and fonts of the suite's own. smoke.spec.ts compares the pictures with
// the ones kept here, look.spec.ts takes them for somebody to look at.

export const SCREENS = [
  { name: "desktop", width: 1280, height: 720 },
  { name: "phone", width: 390, height: 844 },
];

export const fixedScreen = (screen: { width: number; height: number }) => ({
  serviceWorkers: "block" as const,
  viewport: { width: screen.width, height: screen.height },
  timezoneId: "America/New_York",
  locale: "en-US",
});

/** A notice leaves by itself after some seconds. From here on it stays. */
export const stay = (page: Page) => page.evaluate(() => {
  const later = window.setTimeout.bind(window);
  window.setTimeout = ((run: () => void, ms?: number) => later(run, (ms ?? 0) > 3_000 ? 600_000 : ms)) as typeof setTimeout;
});

// Console noise that is not a real defect. Keep this list SHORT and specific;
// the whole point is to notice new console errors, so resist broadening it.
const IGNORED_CONSOLE = [
  /favicon\.ico/i,
  /manifest\.json.*(404|Failed to load)/i,
  // Service worker registration can warn on http/localhost; not a page defect.
  /ServiceWorker|service worker/i,
];

function isRealConsoleError(msg: ConsoleMessage): boolean {
  if (msg.type() !== "error") return false;
  const text = msg.text();
  return !IGNORED_CONSOLE.some((re) => re.test(text));
}

// Collect console.error + uncaught page errors (WASM panics surface here as
// "unreachable executed" / a PanicError) for the duration of one navigation.
export function watchErrors(page: Page): { errors: string[] } {
  const errors: string[] = [];
  page.on("console", (msg) => {
    if (isRealConsoleError(msg)) errors.push(`console.error: ${msg.text()}`);
  });
  page.on("pageerror", (err) => {
    errors.push(`pageerror: ${err.message}`);
  });
  return { errors };
}

/** Opens a page on the fixed demo, in the suite's own fonts, and waits until it
 *  holds still. What it returns must be empty at the end. With `ask`, what the
 *  recorded answers leave out is read from the instance itself; `own` answers
 *  take the place of recorded ones. */
export async function openFixed(page: Page, path: string, ask = false, own: Record<string, unknown> = {}) {
  const { errors } = watchErrors(page);
  const unexpected: string[] = [];
  const served = new Set<string>();
  const responses: Record<string, unknown> = { ...visualDemo.responses, ...own };
  await startEmpty(page);
  // Freeze external map artwork for visual comparisons. The radar suite
  // separately checks real tile configuration and layer interactions.
  await page.route("**/*", async route => {
    const request = route.request();
    if (request.resourceType() === "image"
        && new URL(request.url()).origin !== new URL(page.url()).origin) {
      return route.fulfill({ contentType: "image/png",
        body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+j1ioAAAAASUVORK5CYII=", "base64") });
    }
    return route.fallback();
  });
  await page.clock.setFixedTime(new Date(visualDemo.now));
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const key = url.pathname.replace("/api/v1/", "/api/") + url.search;
    if (key === "/api/live/stream") {
      served.add(key);
      return route.fulfill(liveFrom(responses));
    }
    const response = responses[key === "/api/irrigation/history?days=2" ? "/api/irrigation/history?days=30" : key];
    // Every API request is isolated, including writes. Unknown reads fail
    // visibly instead of borrowing changing data from the target instance.
    if (ask && request.method() === "GET" && response === undefined) return route.fallback();
    if (request.method() !== "GET" || response === undefined) {
      unexpected.push(`${request.method()} ${key}`);
      return route.fulfill({ status: 501, json: { error: "Missing visual fixture" } });
    }
    served.add(key);
    return route.fulfill({ json: response });
  });

  const response = await page.goto(path, { waitUntil: "domcontentloaded" });
  expect(response?.ok(), `SSR document for ${path}`).toBe(true);
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await expect(page.locator("html")).toHaveAttribute("data-demo", "true");
  await expect.poll(() => [
    "/api/live/stream", "/api/info", "/api/health", "/api/irrigation/tuning",
  ].every((key) => served.has(key))).toBe(true);
  if (path === "/irrigation" || path === "/zones") {
    await expect.poll(() => served.has("/api/irrigation/quick-run")).toBe(true);
  }

  // CI installs DejaVu. Explicit families avoid selecting an optional Inter,
  // Segoe UI, or system monospace font on another acceptance host.
  await page.addStyleTag({ content: `:root {
    --font-sans: "DM Sans", sans-serif;
    --font-display: "DM Sans", sans-serif;
    --font-mono: "DejaVu Sans Mono", monospace;
  }` });
  await page.evaluate(() => document.fonts.ready);
  // Allow the compositor to repaint fixed translucent navigation after the
  // explicit font swap. Geometry can settle before its cached layer does.
  await still(async () => (await page.screenshot({ animations: "disabled" })).toString("base64"));

  return { errors, unexpected };
}
