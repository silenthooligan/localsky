import { test, expect, Page } from "@playwright/test";
import { fixedScreen, openFixed, SCREENS, stay, watchErrors } from "./fixtures/fixed";
import { animationsOver, taken } from "./fixtures/settled";

// The five pages a real user lives in. If any of these renders blank, throws a
// hydration/panic error in the console, or 404s, that is a regression the
// "cargo leptos build" compile gate cannot see. This suite is that missing net.
const PAGES = [
  { name: "weather-home", path: "/" },
  { name: "irrigation", path: "/irrigation" },
  { name: "zones", path: "/zones" },
  { name: "history", path: "/history" },
  { name: "settings", path: "/settings" },
] as const;

for (const p of PAGES) {
  test(`${p.name} (${p.path}) renders without errors`, async ({ page }) => {
    const { errors } = watchErrors(page);
    // Every page asks which installation it is on, as soon as the program runs.
    const info = page.waitForResponse(/\/api\/(v1\/)?info$/);

    const resp = await page.goto(p.path, { waitUntil: "domcontentloaded" });

    // The HTML document itself must load 2xx (SSR shell).
    expect(resp, `no response for ${p.path}`).not.toBeNull();
    expect(resp!.status(), `HTTP status for ${p.path}`).toBeLessThan(400);

    // The app root must actually contain rendered content, not an empty shell
    // (the classic "compiles but hydrates blank" failure).
    const body = page.locator("body");
    await expect(body).toBeVisible();
    const text = (await body.innerText()).trim();
    expect(text.length, `visible text on ${p.path}`).toBeGreaterThan(0);

    // The persistent primary navigation is present on every real page but
    // absent on the NotFound fallback, so this doubles as a "not 404" check.
    // Desktop renders it as the "Primary navigation" sidebar (an aside
    // landmark, not <nav>); mobile renders the "Primary mobile" tab bar and
    // hides the sidebar, so assert whichever landmark the viewport shows.
    // A bare locator("nav") resolved to the CSS-hidden mobile bar on the
    // 1280px viewport and could never pass.
    await expect(
      page
        .locator('[aria-label="Primary navigation"], [aria-label="Primary mobile"]')
        .filter({ visible: true })
        .first(),
      `primary navigation missing on ${p.path} (routed to NotFound?)`,
    ).toBeVisible();

    // The program runs and has its first answer, so a panic has shown by now.
    await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
    await taken(page, info);

    expect(
      errors,
      `console/page errors on ${p.path}:\n${errors.join("\n")}`,
    ).toEqual([]);
  });

}

// How many pixels of a picture may differ. Measured on 26 December 2026: three runs of
// one commit took each of the 30 pictures, and no two of a picture differ by a single
// pixel as this comparison counts them. So 50 is the margin alone, about one letter of
// small text, for every picture. It only goes down.
const MAY_DIFFER = 50;

// The live render tests above exercise the candidate's actual API. Visual
// comparisons use a separate, fixed demo scenario: the demo feeder's clock,
// weather cycle, asynchronously seeded history, and host fonts otherwise move
// thousands of pixels between identical builds. Review expected/actual/diff
// images before deliberately replacing a baseline; a failure is not permission
// to accept it. The Rust demo regression checks the producer's Today/slot parity.

for (const screen of SCREENS) {
test.describe("fixed demo visuals " + screen.name, () => {
  test.use(fixedScreen(screen));

  for (const p of PAGES) {
    test(`${p.name} (${p.path}) matches its visual baseline`, async ({ page }) => {
      const { errors, unexpected } = await openFixed(page, p.path);

      if (p.name === "irrigation") {
        const hero = page.locator(".next-run-hero");
        await expect(hero.locator(".irrigation-overview__today")).toBeVisible();
        // This fixed scenario has unconfirmed controller state. A recorded
        // morning cannot mask that current status, while tomorrow stays a projection.
        await expect(hero.locator(".next-run-headline")).toHaveText("Checking valves");
        await expect(hero.locator(".irrigation-overview__tomorrow > strong")).toHaveText("Not watering");
        await expect(page.locator(".water-plan")).toHaveCount(0);
        // The hero must keep its decision and reason inside the card across
        // desktop and phone layouts. This catches the real clip
        // independently of the screenshot's page-wide pixel allowance.
        const clipped = await hero.evaluate((card) => {
          const bounds = card.getBoundingClientRect();
          return [...card.querySelectorAll(".next-run-headline, .next-run-tag, .irrigation-overview__tomorrow p")]
            .filter((element) => {
              const range = document.createRange();
              range.selectNodeContents(element);
              return [...range.getClientRects()].some((rect) =>
                rect.left < bounds.left || rect.right > bounds.right
                || rect.top < bounds.top || rect.bottom > bounds.bottom);
            }).map((element) => element.textContent);
        });
        expect(clipped, "hero text clipped by its card").toEqual([]);
      }

      const layout = await page.evaluate(() => {
        const outside = [...document.querySelectorAll(".mobile-tab-bar > *")]
          .filter(e => { const r = e.getBoundingClientRect(); return r.width > 0 && (r.left < 0 || r.right > innerWidth + 1); })
          .map(e => e.textContent);
        const clippedStats = [...document.querySelectorAll(".zones-kpis > div")]
          .filter(tile => {
            const bounds = tile.getBoundingClientRect();
            return [...tile.querySelectorAll("dt,dd")]
              .some(e => { const range = document.createRange(); range.selectNodeContents(e);
                return [...range.getClientRects()].some(r => r.left < bounds.left || r.right > bounds.right); });
          }).map(e => e.textContent);
        return { pageOverflow: document.documentElement.scrollWidth > innerWidth, outside, clippedStats };
      });
      expect(layout).toEqual({ pageOverflow: false, outside: [], clippedStats: [] });
      const truncated = await page.locator('.home-watering-verdict > span, .runlog-row__zone').evaluateAll(elements =>
        elements.filter(e => e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).overflow === 'hidden').map(e => e.textContent));
      expect(truncated, "watering reasons and zone names must remain readable").toEqual([]);

      expect(unexpected, "unhandled visual fixture requests").toEqual([]);
      expect(errors, `console/page errors on ${p.path}`).toEqual([]);
      await page.screenshot({ path: test.info().outputPath(`${screen.name}-${p.name}-review.png`), animations: "disabled" });
      await expect(page).toHaveScreenshot((screen.name === "phone" ? "phone-" : "") + `${p.name}.png`, {
        maxDiffPixels: MAY_DIFFER,
        animations: "disabled",
      });
      expect(unexpected, "unhandled visual fixture requests").toEqual([]);
      expect(errors, `console/page errors on ${p.path}`).toEqual([]);
    });
  }
});
}

// Every shared part in its states (/parts, src/components/parts.rs), so a part
// that drifts is seen before the pages that use it are.
const OVER_THE_PAGE = [
  { name: "side-panel", press: ["Open a side panel"], shows: (page: Page) => page.getByRole("dialog", { name: "A side panel" }) },
  { name: "side-panel-question", press: ["Open a side panel", "Remove"], shows: (page: Page) => page.getByRole("dialog", { name: "Remove it?" }) },
  { name: "question", press: ["Ask before deleting"], shows: (page: Page) => page.getByRole("dialog", { name: "Delete the zone?" }) },
  { name: "notices", press: ["Not saved", "Show the notices"], shows: (page: Page) => page.getByText("It did not work, and this says why.") },
  { name: "save-bar", press: ["Not saved"], shows: (page: Page) => page.getByRole("button", { name: "Save changes", exact: true }) },
] as const;
/** Presses each in turn: a button, or a state of the save bar. */
const pressEach = async (page: Page, names: readonly string[]) => {
  for (const name of names) {
    await page.getByRole("button", { name, exact: true }).or(page.getByRole("radio", { name, exact: true })).click();
  }
};
for (const screen of SCREENS) {
  for (const theme of ["dark", "light"]) {
    test.describe(`every shared part, ${theme}, ${screen.name}`, () => {
      test.use(fixedScreen(screen));

      const open = async (page: Page) => {
        await page.addInitScript((t) => localStorage.setItem("theme", t), theme);
        const seen = await openFixed(page, "/parts");
        await expect(page.getByRole("heading", { level: 1 })).toHaveText("Parts");
        // The frame around every page is in the pictures of the pages.
        await page.addStyleTag({ content: `.sidebar, .page-header, .mobile-app-bar, .mobile-tab-bar { visibility: hidden; }` });
        expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), "wider than the window").toBeLessThanOrEqual(0);
        return seen;
      };
      const compare = async (page: Page, part: string, fullPage: boolean) => {
        await expect(page).toHaveScreenshot(`parts-${part}${theme}-${screen.name}.png`,
          { maxDiffPixels: MAY_DIFFER, animations: "disabled", fullPage });
      };

      test("the page of parts matches its visual baseline", async ({ page }) => {
        const { errors, unexpected } = await open(page);
        await compare(page, "", true);
        expect(unexpected, "unhandled visual fixture requests").toEqual([]);
        expect(errors, "console/page errors on /parts").toEqual([]);
      });

      for (const over of OVER_THE_PAGE) {
        test(`${over.name} matches its visual baseline`, async ({ page }) => {
          const { errors } = await open(page);
          await stay(page);
          await pressEach(page, over.press);
          await expect(over.shows(page)).toBeVisible();
          await page.mouse.move(0, 0);
          await animationsOver(page);
          await compare(page, `${over.name}-`, false);
          expect(errors, `console/page errors with the ${over.name} open`).toEqual([]);
        });
      }
    });
  }
}

// Saving, and what it says, happen at the foot of the window at the same time.
for (const screen of [...SCREENS, { name: "small phone", width: 320, height: 640 }]) {
  test.describe(`notices and the save bar, ${screen.name}`, () => {
    test.use(fixedScreen(screen));

    test("the notices come up above the save bar", async ({ page }) => {
      await openFixed(page, "/parts");
      await stay(page);
      await pressEach(page, ["Not saved", "Show the notices"]);
      await expect(page.getByText("It did not work, and this says why.")).toBeVisible();
      const standing = () => page.evaluate(() => {
        const bar = document.querySelector(".ui-save-bar")!, at = bar.getBoundingClientRect();
        const notices = [...document.querySelectorAll(".ui-toast")].map((n) => n.getBoundingClientRect());
        return {
          notices: notices.length,
          over: notices.filter((n) => n.bottom > at.top && n.top < at.bottom && n.right > at.left && n.left < at.right).length,
          cutOff: notices.filter((n) => n.top < 0).length,
          outOfReach: [...bar.querySelectorAll("button")].filter((button) => {
            const b = button.getBoundingClientRect();
            return !button.contains(document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2));
          }).map((button) => button.textContent),
        };
      });
      // While the form goes on, and at the end of the page, where the bar has
      // its own place, higher up.
      // Four at once are more than the smallest phone has room for. The bar wins.
      const cutOff = screen.name === "small phone" ? expect.any(Number) : 0;
      for (const to of ["top", "end"]) {
        await page.evaluate((to) => window.scrollTo(0, to === "top" ? 0 : document.documentElement.scrollHeight), to);
        await animationsOver(page);
        await expect.poll(standing, `at the ${to} of the page`)
          .toEqual({ notices: 4, over: 0, cutOff, outOfReach: [] });
      }
    });
  });
}
