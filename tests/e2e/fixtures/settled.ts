import { expect } from "@playwright/test";
import type { Page, Response } from "@playwright/test";

// What a test waits for instead of a fixed time. A fixed time is too long on a
// quick machine and too short on a busy one.

/** The browser has drawn two frames. What the page knew before the call (a key,
 *  a scroll, an answer) is on the screen by then, and whoever watches the
 *  scroll position has been told. */
export const drawn = (page: Page) => page.evaluate(() =>
  new Promise<void>((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));

/** The page has the whole answer, and has drawn what it makes of it. Ask for
 *  the answer before what brings it: `const info = page.waitForResponse(...)`. */
export async function taken(page: Page, answer: Promise<Response>) {
  await (await answer).finished();
  await drawn(page);
}

/** Reads until three readings in a row, `apart` ms from each other, say the
 *  same, and gives that back. */
export async function still<T>(read: () => Promise<T>, apart = 100): Promise<T> {
  let last: T | undefined, before: string | undefined, same = 0;
  await expect.poll(async () => {
    last = await read();
    const now = JSON.stringify(last);
    same = now === before ? same + 1 : 1;
    before = now;
    return same;
  }, { message: "it holds still", intervals: [apart] }).toBeGreaterThanOrEqual(3);
  return last as T;
}

/** Every animation and transition that has an end is over. */
export const animationsOver = (page: Page) => page.waitForFunction(() =>
  document.getAnimations().every((a) =>
    a.playState !== "running" || a.effect?.getComputedTiming().endTime === Infinity));

/** The page has come to rest: nothing stands in for what is still loading,
 *  the app gets no more answers, the page keeps its height and nothing moves.
 *  The radar map goes on loading tiles, which nobody waits for. */
export async function atRest(page: Page) {
  await expect(page.locator(".ui-skel")).toHaveCount(0);
  await still(() => page.evaluate(() => [
    document.documentElement.scrollHeight,
    performance.getEntriesByType("resource").filter((r) => new URL(r.name).pathname.includes("/api/")).length,
  ]), 200);
  await animationsOver(page);
}

/** Lets `seconds` pass on the page's own clock, one after the other, so what
 *  the page does on a timer happens now. After each the page gets a moment for
 *  what it asked. The page needs `installClock` before it opens. */
export async function pass(page: Page, seconds: number) {
  for (let second = 0; second < seconds; second += 1) {
    await page.clock.runFor(1_000);
    await drawn(page);
  }
}
