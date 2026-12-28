import { test, expect } from "@playwright/test";
import type { Locator, Page } from "@playwright/test";
import { PAGES, open } from "./fixtures/pages";

// What a page offers is on the page.
//
// 1. No closed section holds a control or a link that looks like a button. A
//    section may stay closed over an explanation, the evidence behind a
//    decision, or one day of a log; never over a setting, an action or a row
//    somebody has to find.
// 2. Every section that opens, open or closed at the moment, is the shared one
//    (ui/disclosure.rs): a row at least 44 px tall with its chevron inside the
//    window.
// 3. Settings, Notifications shows every channel at rest, and unsaved changes
//    keep Save and Discard in the window without covering the page.
//
// Runs against the demo build in pre-merge.sh.
//
// What it does not see: each page is looked at once, at rest. So nothing behind
// a click (a form, a sheet, the History daily log, the zone form opened from
// Settings), nothing the demo has no data for (the days of a watering plan, the
// sessions of a run log, technical details of an error), and no section hidden
// by other means than <details> or a settings card, such as a class, the hidden
// attribute or a "Show more" button. Plain text links are not counted.

test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });

// Not judged, each with its reason.
const EXEMPT = [
  ".help-hint", // the small "?" beside a title: a tooltip with one link to the guide
];

type Section = { name: string; shared: boolean; controls: string[] };

// Runs in the page: every section that opens, and the controls it keeps shut away.
function sectionsThatOpen(exempt: string[]): Section[] {
  const control = 'input:not([type="hidden"]), select, textarea, button, a.btn, [role="switch"], [role="button"]';
  const say = (e: Element) => (e.getAttribute("aria-label") ?? e.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 60);
  const list = (e: Element) => [...e.querySelectorAll(control)].map((c) => `${c.tagName.toLowerCase()} ${say(c)}`.trim());
  return [
    ...[...document.querySelectorAll("details")].filter((d) => !exempt.some((sel) => d.matches(sel))).map((d) => ({
      name: say(d.querySelector("summary") ?? d), shared: d.classList.contains("ui-disclosure"), controls: d.open ? [] : list(d),
    })),
    ...[...document.querySelectorAll(".settings-card:not(.is-expanded)")].map((c) => ({
      name: say(c.querySelector(".settings-card__title") ?? c), shared: true,
      controls: list(c.querySelector(".settings-card__body")!),
    })),
  ];
}

// Runs in the page: the shared rows that are too low, or cut off at the right.
function badRows(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".ui-disclosure > summary")].filter((s) => s.checkVisibility()).flatMap((s) => {
    const box = s.getBoundingClientRect(), chevron = getComputedStyle(s, "::after");
    const right = box.right - parseFloat(getComputedStyle(s).paddingRight);
    const wrong = [
      box.height < 44 && `${box.height} px tall`,
      (chevron.content === "none" || !(parseFloat(chevron.width) > 4)) && "no chevron",
      (right > innerWidth || s.scrollWidth > s.clientWidth) && "its chevron is outside the window",
    ].filter(Boolean);
    return wrong.map((w) => `${(s.textContent ?? "").trim().slice(0, 40)}: ${w}`);
  });
}

const SCREENS = [
  { name: "desktop", width: 1440, height: 900 },
  { name: "phone", width: 390, height: 844 },
];

for (const screen of SCREENS) {
  test.describe(`in view at ${screen.name} width`, () => {
    test.use({ viewport: { width: screen.width, height: screen.height } });

    for (const path of PAGES) {
      test(`${path} keeps its controls out of closed sections`, async ({ page, baseURL }) => {
        await open(page, path, baseURL!);
        const sections = await page.evaluate(sectionsThatOpen, EXEMPT);
        expect(sections.filter((s) => s.controls.length), "closed sections that hold a control").toEqual([]);
        expect(sections.filter((s) => !s.shared), "sections that open and are not the shared one").toEqual([]);
        expect(await page.evaluate(badRows), "rows that open").toEqual([]);
      });
    }

    test("Notifications shows every channel without a click", async ({ page, baseURL }) => {
      await open(page, "/settings/notifications", baseURL!);
      for (const field of shared(page).map((f) => f.field)) await expect(field).toBeVisible();
      await expect(page.getByRole("region", { name: "Unsaved changes" })).toHaveCount(0);
      await expect(page.getByRole("button", { name: "Save changes", exact: true })).toHaveCount(0);
    });

    test("Notifications offers Save and Discard while a shared field has changed", async ({ page, baseURL }) => {
      test.setTimeout(60_000);
      await open(page, "/settings/notifications", baseURL!);
      const bar = page.getByRole("region", { name: "Unsaved changes" });
      for (const { field, type } of shared(page)) {
        const value = () => (type === undefined ? field.getAttribute("aria-checked") : field.inputValue());
        await expect(field).toBeEnabled();
        const before = await value();
        if (type === undefined) await field.click(); else await field.fill(type);
        await expect(bar).toBeInViewport({ ratio: 1 });
        expect(await value()).not.toBe(before);
        await bar.getByRole("button", { name: "Discard", exact: true }).click();
        await expect(bar).toHaveCount(0);
        expect(await value()).toBe(before);
      }
    });

    test("the save bar never covers the last control of the page", async ({ page, baseURL }) => {
      await open(page, "/settings/notifications", baseURL!);
      await page.getByRole("textbox", { name: "Topic", exact: true }).fill("unsaved");
      const bar = page.getByRole("region", { name: "Unsaved changes" });
      await expect(bar).toBeInViewport({ ratio: 1 });
      // Above the phone's own bar, which stays usable.
      if (screen.name === "phone") {
        const [own, tabs] = [(await bar.boundingBox())!, (await page.locator(".mobile-tab-bar").boundingBox())!];
        expect(own.y + own.height).toBeLessThanOrEqual(tabs.y);
      }
      await page.screenshot({ path: test.info().outputPath("save-bar.png") });
      for (const name of ["last on the page", "last of the form"]) {
        const at = await page.evaluate(async (which) => {
          const root = document.querySelector(which === "last on the page" ? ".page" : ".settings-page")!;
          const last = [...root.querySelectorAll<HTMLElement>("a[href], button:not(:disabled), input:not(:disabled), select")]
            .filter((e) => !e.closest(".ui-save-bar") && e.checkVisibility({ visibilityProperty: true, opacityProperty: true })).at(-1)!;
          scrollTo({ top: document.documentElement.scrollHeight, behavior: "instant" });
          await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
          (window as any).__hit = "";
          last.addEventListener("click", (e) => { e.preventDefault(); e.stopImmediatePropagation(); (window as any).__hit = "hit"; }, { capture: true, once: true });
          const r = last.getBoundingClientRect();
          return { x: r.left + r.width / 2, y: r.top + r.height / 2, bottom: r.bottom, window: innerHeight };
        }, name);
        expect(at.bottom, `${name}: inside the window`).toBeLessThanOrEqual(at.window);
        await page.mouse.click(at.x, at.y);
        expect(await page.evaluate(() => (window as any).__hit), `${name}: the click reached it`).toBe("hit");
      }
      await expect(bar).toBeVisible();
    });
  });
}

// One field of each shared channel; `type` is what to type, a switch has none.
function shared(page: Page): { field: Locator; type?: string }[] {
  return [
    { field: page.getByRole("switch", { name: /^Send push alerts/ }) },
    { field: page.getByRole("textbox", { name: "Topic", exact: true }), type: "garden-test" },
    { field: page.getByRole("textbox", { name: "Incoming webhook URL", exact: true }), type: "https://hooks.slack.example/services/T0/B0/hook" },
    { field: page.getByRole("textbox", { name: "Broker host", exact: true }), type: "broker.example" },
    { field: page.getByRole("switch", { name: /^Publish discovery/ }) },
    { field: page.getByRole("switch", { name: /^Daily outlook for ntfy and Slack/ }) },
  ];
}
