import { test, expect } from "@playwright/test";
import type { Page } from "@playwright/test";
import { open } from "./fixtures/pages";
import { animationsOver } from "./fixtures/settled";

// Every form that adds or changes something, at a phone and a desktop width.
// docs/DESIGN.md, "Choices in a form" and "Panels", says why:
//
// 1. A segmented control stands on one line with every option in full. A choice
//    with more or longer options is a select.
// 2. Nothing in a form is boxed again. The page's panel or the side panel is
//    the one surface; the parts of a long form are headings on it.
// 3. Nothing in a form is wider than the form.
// 4. No setting is behind something to open first.
//
// Every kind of weather source and controller has fields of its own, so each is
// chosen once.

test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });

const press = (page: Page, name: string | RegExp) => page.getByRole("button", { name }).first().click();
const addDevice = async (page: Page, choice: RegExp) => {
  await press(page, "Add a device");
  await page.getByRole("dialog", { name: "Add a device" }).getByRole("button", { name: choice }).click();
};

const SHEET = ".sheet--open";
const DEVICE = ".source-editor";
type Editor = { name: string; path: string; form: string; open?: (page: Page) => Promise<void> };
const EDITORS: Editor[] = [
  { name: "a new zone", path: "/settings/zones?add=1", form: SHEET },
  { name: "a zone", path: "/settings/zones?edit=back_yard", form: SHEET },
  { name: "a new schedule", path: "/settings/schedules", form: SHEET, open: (p) => press(p, "+ Add schedule") },
  { name: "a new restriction", path: "/settings/restrictions", form: SHEET, open: (p) => press(p, "+ Add restriction") },
  { name: "a new rule", path: "/rules", form: SHEET, open: (p) => press(p, "+ New rule") },
  { name: "a new zone in the setup guide", path: "/setup/zones", form: SHEET, open: (p) => press(p, /^\+ Add (your first|another) zone$/) },
  { name: "a new device in the setup guide", path: "/setup/sources", form: DEVICE, open: (p) => press(p, "+ Add a weather station") },
  { name: "a new controller in the setup guide", path: "/setup/controllers", form: DEVICE, open: (p) => press(p, "+ Add a controller") },
];

/** Runs in the page: what is wrong with the open form, a line for each. */
function faults(selector: string): string[] {
  const form = [...document.querySelectorAll<HTMLElement>(selector)].find((e) => e.checkVisibility())!;
  const shown = (e: Element) => e.checkVisibility() && e.getBoundingClientRect().width > 1;
  const called = (e: Element) => (e.getAttribute("aria-label") || e.textContent || e.className).trim().slice(0, 60);
  const found: string[] = [];
  for (const group of form.querySelectorAll(".ui-segmented")) {
    if (!shown(group)) continue;
    const options = [...group.querySelectorAll<HTMLElement>('[role="radio"]')];
    if (new Set(options.map((o) => o.offsetTop)).size > 1) found.push(`on several lines: ${called(group)}`);
    for (const o of options) if (o.scrollWidth > o.clientWidth + 1) found.push(`cut off: ${called(o)}`);
  }
  // A box is a border all around or a shadow. A field's own frame is the
  // control itself, so the walk starts at what holds a control's field.
  const boxes = new Set<Element>();
  for (const field of form.querySelectorAll(".ui-form-field, .ui-toggle")) {
    for (let e = field.parentElement; shown(field) && e && e !== form; e = e.parentElement) {
      const s = getComputedStyle(e);
      const sides = [s.borderTopWidth, s.borderRightWidth, s.borderBottomWidth, s.borderLeftWidth];
      if (sides.every((w) => parseFloat(w) > 0) || s.boxShadow !== "none") boxes.add(e);
    }
  }
  // The side panel's own surface is inside the element that is opened.
  for (const box of boxes) if (!box.matches(".sheet__panel, [role='dialog']")) found.push(`a box in the form: ${box.className}`);
  const edge = form.getBoundingClientRect();
  for (const e of form.querySelectorAll("input, select, textarea, button, .ui-segmented")) {
    const r = e.getBoundingClientRect();
    if (shown(e) && (r.left < edge.left - 1 || r.right > edge.right + 1)) found.push(`wider than the form: ${called(e)}`);
  }
  for (const e of form.querySelectorAll("details:not(.help-hint)")) if (shown(e)) found.push(`closed section: ${called(e)}`);
  return found;
}

for (const width of [390, 1440]) {
  test.describe(`at ${width}px`, () => {
    test.use({ viewport: { width, height: 1000 } });

    for (const editor of EDITORS) {
      test(`the form for ${editor.name} is one calm surface`, async ({ page, baseURL }) => {
        await open(page, editor.path, baseURL!);
        await editor.open?.(page);
        await expect(page.locator(editor.form).locator(".ui-form-field").first()).toBeVisible();
        await animationsOver(page);
        expect(await page.evaluate(faults, editor.form)).toEqual([]);
        await page.screenshot({ path: test.info().outputPath("form.png"), fullPage: true });
      });
    }

    for (const [what, choice] of [["weather source", /^Weather source/], ["controller", /^Controller/]] as const) {
      test(`every kind of ${what} has a calm form`, async ({ page, baseURL }) => {
        test.setTimeout(120_000);
        await open(page, "/settings?section=devices", baseURL!);
        await addDevice(page, choice);
        const kinds = page.locator(`${DEVICE} .source-kind-tile`);
        await expect(kinds.first()).toBeVisible();
        for (const kind of await kinds.all()) {
          const name = (await kind.innerText()).split("\n")[0];
          await kind.click();
          await expect(kind).toHaveAttribute("aria-checked", "true");
          expect.soft(await page.evaluate(faults, DEVICE), name).toEqual([]);
        }
      });
    }

    test("the parts of a rule only somebody needs keep to the same surface", async ({ page, baseURL }) => {
      await open(page, "/rules", baseURL!);
      await press(page, "+ New rule");
      const form = page.locator(SHEET);
      await form.getByRole("button", { name: "Add a condition", exact: true }).click();
      await form.getByLabel("What happens", { exact: true }).selectOption("adjust");
      await form.getByLabel("Zones", { exact: true }).selectOption("zones");
      await expect(form.getByRole("group", { name: "Zones of this rule" }).getByRole("checkbox").first()).toBeVisible();
      expect(await page.evaluate(faults, SHEET)).toEqual([]);
    });
  });
}
