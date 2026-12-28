import type { Page } from "@playwright/test";

// The fake clock for a test that moves time by hand. Playwright numbers its fake timers from
// 1e12. The app keeps a timer's id as a 32-bit number, as a browser's ids
// are, so under the fake clock a timer the app cancels stays scheduled and
// later fires into a callback that is gone ("closure invoked recursively or
// after being dropped", thrown out of clock.fastForward). This gives the
// page small ids, as a browser does, and maps them back for the fake clock.
export async function installClock(page: Page) {
  await page.clock.install();
  await page.addInitScript(() => {
    const ids = new Map<number, unknown>();
    let next = 1;
    const pairs: Array<[string, string]> = [
      ["setTimeout", "clearTimeout"], ["setInterval", "clearInterval"],
      ["requestAnimationFrame", "cancelAnimationFrame"], ["requestIdleCallback", "cancelIdleCallback"],
    ];
    const scope = window as unknown as Record<string, (...args: unknown[]) => unknown>;
    for (const [set, clear] of pairs) {
      const setReal = scope[set];
      const clearReal = scope[clear];
      if (typeof setReal !== "function" || typeof clearReal !== "function") continue;
      scope[set] = function (this: unknown, ...args: unknown[]) {
        const id = next;
        next += 1;
        ids.set(id, setReal.apply(this, args));
        return id;
      };
      scope[clear] = function (this: unknown, id: unknown) {
        const real = ids.has(id as number) ? ids.get(id as number) : id;
        ids.delete(id as number);
        return clearReal.call(this, real);
      };
    }
  });
}
