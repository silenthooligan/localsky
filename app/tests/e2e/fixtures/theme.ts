import { expect } from "@playwright/test";
import type { Page } from "@playwright/test";

/** What the browser draws itself (the list of a select, a time picker, the
 *  scrollbars) goes by the page's `color-scheme`: dark in a dark theme, light
 *  in a light one, whatever the device prefers. */
export async function schemeFollowsTheme(page: Page) {
  for (const [theme, device, kind] of [
    ["dark", "light", "dark"],
    ["light", "dark", "light"],
    ["hc", "light", "dark"],
    ["auto", "light", "light"],
    ["auto", "dark", "dark"],
  ]) {
    await page.emulateMedia({ colorScheme: device as "light" | "dark" });
    for (const style of ["field", "slate", "classic"]) {
      const said = await page.evaluate(([theme, style]) => {
        const root = document.documentElement;
        // Dark is the theme without a name (src/app.rs).
        if (theme === "dark") root.removeAttribute("data-theme");
        else root.setAttribute("data-theme", theme);
        root.setAttribute("data-style", style);
        return [root, document.querySelector("select")!].map((e) => getComputedStyle(e).colorScheme);
      }, [theme, style]);
      expect(said, `${style}, ${theme}, on a ${device} device`).toEqual([kind, kind]);
    }
  }
}

/** The buttons and form fields of the page that are not in a typeface of the
 *  app. The map draws its own controls. */
export const foreignType = (page: Page) => page.evaluate(() => {
  const first = (family: string) => family.split(",")[0].replace(/["']/g, "").trim();
  const root = getComputedStyle(document.documentElement);
  const own = ["--font-sans", "--font-mono", "--font-editorial"].map((name) => first(root.getPropertyValue(name)));
  return [...new Set([...document.querySelectorAll("button, input, select, textarea")]
    .filter((e) => !e.closest(".leaflet-container"))
    .map((e) => [e, first(getComputedStyle(e).fontFamily)] as const)
    .filter(([, family]) => !own.includes(family))
    .map(([e, family]) => `${e.tagName.toLowerCase()}.${e.className} ${family}`))];
});
