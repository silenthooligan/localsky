import { test, expect } from "@playwright/test";
import type { Page } from "@playwright/test";
import { PAGES, open } from "./fixtures/pages";

// On a wide window a row must still read as one row: the value or the switch
// stands near the name it belongs to, on every page.
//
// 1. Two neighbors on one line are never further apart than APART. What is
//    measured is the ink: text, icons and controls, not the boxes around them.
//    HEADINGS are the exception: a title with its buttons at the other end of
//    the line, where nothing else shares the line.
// 2. Every page begins at the same left edge. The titles of Weather and
//    Irrigation stand inside their first card.
//
// 3. On a tablet no text leaves the card or the control it stands in.
//
// 4. A short list of facts above a page's detail is one row where there is
//    room, with its pairs close together. Where there is not, every line holds
//    as many: a fact alone on a line looks forgotten.
//
// A new list of name and value belongs in `row-columns` (style/_mixins.scss),
// which adds columns to a wide window where a plain list only adds distance.

test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });

const APART = 340;
const HEADINGS = [
  ".page-head", ".hist-panel__head-row", ".hist-insights-heading",
  ".panel__header", ".devices-bar", ".zone-detail__head", ".page-header",
  // The two ends of a chart's axis, and the ground a bar runs along.
  ".ui-line-chart__xaxis", ".sparkline-axis", ".wind-bar", ".hist-bar",
];
// Setup and sign-in are one narrow card.
const WALK = PAGES.filter((p) => !/^\/(setup|login|settings\/)/.test(p))
  .concat("/history?view=daily", "/rules?tab=decisions");

const farApart = (page: Page) => page.evaluate(([apart, headings]) => {
  const shown = (e: Element) => {
    const r = e.getBoundingClientRect(), s = getComputedStyle(e);
    return r.width > 0 && r.height > 0 && s.visibility !== "hidden" && +s.opacity > 0.05;
  };
  type Ink = { left: number; right: number; top: number; bottom: number };
  const ink = (e: Element): Ink | null => {
    const at: Ink = { left: 1e9, right: -1, top: 1e9, bottom: -1 };
    const add = (r: DOMRect) => {
      if (r.width < 1 || r.height < 1) return;
      at.left = Math.min(at.left, r.left); at.right = Math.max(at.right, r.right);
      at.top = Math.min(at.top, r.top); at.bottom = Math.max(at.bottom, r.bottom);
    };
    const walk = document.createTreeWalker(e, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    for (let n: Node | null = walk.currentNode; n; n = walk.nextNode()) {
      if (n instanceof Text) {
        if (!n.data.trim() || !n.parentElement || !shown(n.parentElement)) continue;
        const words = document.createRange();
        words.selectNodeContents(n);
        for (const r of words.getClientRects()) add(r);
      } else if (/^(svg|img|input|select|textarea|button|canvas|progress|meter)$/i.test((n as Element).tagName) && shown(n as Element)) {
        add((n as Element).getBoundingClientRect());
      }
    }
    return at.right < 0 ? null : at;
  };
  const found: string[] = [];
  for (const row of document.querySelectorAll("main *")) {
    if (row.children.length < 2 || row.matches(headings) || !shown(row)) continue;
    if (!/flex|grid|table-row/.test(getComputedStyle(row).display)) continue;
    const kids = [...row.children].filter(shown)
      .map((k) => ({ k: k as HTMLElement, at: ink(k) }))
      .filter((x): x is { k: HTMLElement; at: Ink } => !!x.at)
      .sort((a, b) => a.at.left - b.at.left);
    for (let i = 0; i + 1 < kids.length; i++) {
      const [a, b] = [kids[i].at, kids[i + 1].at];
      const line = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) >= 8
        && Math.max(a.bottom - a.top, b.bottom - b.top) <= 120;
      const gap = Math.round(b.left - a.right);
      if (!line || gap <= apart) continue;
      const words = (x: HTMLElement) => x.innerText.trim().replace(/\s+/g, " ").slice(0, 30);
      found.push(`${gap}px .${[...row.classList].join(".") || row.tagName}: "${words(kids[i].k)}" and "${words(kids[i + 1].k)}"`);
    }
  }
  return [...new Set(found)].slice(0, 12);
}, [APART, HEADINGS.join(",")] as const);

for (const width of [1920, 2560]) {
  test(`${width}px: what belongs together stands together, on every page`, async ({ page, baseURL }) => {
    test.setTimeout(180_000);
    await page.setViewportSize({ width, height: 1200 });
    const edges: Record<string, number> = {};
    for (const path of WALK) {
      await open(page, path, baseURL!);
      expect.soft(await farApart(page), `${path} at ${width}px`).toEqual([]);
      // An open section of Settings has a title of its own beside the list's.
      const title = page.locator("main .page-title:visible, main h1:visible").first();
      if (path !== "/" && path !== "/irrigation" && await title.count()) edges[path] = Math.round((await title.boundingBox())!.x);
    }
    expect(Object.keys(edges).length).toBeGreaterThan(20);
    const [first] = Object.values(edges);
    expect(Object.fromEntries(Object.entries(edges).filter(([, x]) => Math.abs(x - first) > 2)), `every title begins at ${first}px`).toEqual({});
  });
}

/** Text whose end lies outside the nearest box a person can see. */
const outside = (page: Page) => page.evaluate(() => {
  const found = new Set<string>();
  const box = (e: Element) => {
    const s = getComputedStyle(e);
    return parseFloat(s.borderRightWidth) > 0 || s.backgroundColor !== "rgba(0, 0, 0, 0)";
  };
  const walk = document.createTreeWalker(document.querySelector("main")!, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const text = walk.currentNode as Text, at = text.parentElement!;
    if (!text.data.trim() || at.closest(".help-hint__body, svg, select, .sr-only, .visually-hidden")) continue;
    if (getComputedStyle(at).visibility === "hidden") continue;
    const words = document.createRange();
    words.selectNodeContents(text);
    const { right, width } = words.getBoundingClientRect();
    if (width < 2) continue;
    for (let e: Element | null = at; e && e !== document.body; e = e.parentElement) {
      if (/auto|scroll/.test(getComputedStyle(e).overflowX) && e.scrollWidth > e.clientWidth) break;
      // A label for a screen reader alone, drawn one pixel wide.
      if (e.getBoundingClientRect().width < 3) break;
      if (!box(e)) continue;
      const over = Math.round(right - e.getBoundingClientRect().right);
      if (over > 1) found.add(`"${text.data.trim().slice(0, 30)}" ${over}px out of .${[...e.classList].join(".")}`);
      break;
    }
  }
  const over = document.documentElement.scrollWidth - innerWidth;
  if (over > 0) found.add(`the page is ${over}px too wide`);
  return [...found].slice(0, 12);
});

for (const width of [768, 1024]) {
  test(`${width}px: no text leaves its card, on every page`, async ({ page, baseURL }) => {
    test.setTimeout(180_000);
    await page.setViewportSize({ width, height: 1024 });
    for (const path of WALK) {
      await open(page, path, baseURL!);
      expect.soft(await outside(page), `${path} at ${width}px`).toEqual([]);
    }
  });
}

const FACTS = [
  { path: "/zones", list: ".zones-kpis", phone: [2, 2, 2] },
  { path: "/zones", list: ".zone-detail__stats", phone: null },
  { path: "/zones/back_yard", list: ".zone-detail__stats", phone: [2, 2] },
  { path: "/settings", list: ".settings-overview__stats", phone: null },
];

/** How a list of facts stands: pairs per line, and the widest gaps in its ink. */
const standing = (page: Page, list: string) => page.locator(list).evaluateAll((all) => {
  const ink = (e: Element) => {
    const words = document.createRange();
    words.selectNodeContents(e);
    return words.getBoundingClientRect();
  };
  const seen = all.find((e) => e.getClientRects().length);
  if (!seen) return null;
  const pairs = [...seen.children].map((pair) => {
    const name = ink(pair.querySelector("dt")!), value = ink(pair.querySelector("dd")!);
    return { top: pair.getBoundingClientRect().top, left: name.left, right: value.right, apart: value.left - name.right };
  });
  const lines: (typeof pairs)[] = [];
  for (const pair of pairs) {
    const line = lines.find(([first]) => Math.abs(first.top - pair.top) < 4);
    if (line) line.push(pair); else lines.push([pair]);
  }
  const between = lines.flatMap((line) => line.slice(1).map((pair, i) => pair.left - line[i].right));
  return {
    facts: pairs.length,
    lines: lines.map((line) => line.length),
    between: Math.round(Math.max(0, ...between)),
    apart: Math.round(Math.max(...pairs.map((pair) => pair.apart))),
  };
});

for (const width of [1280, 1920, 2560]) {
  test(`${width}px: a short list of facts is one row, close together`, async ({ page, baseURL }) => {
    test.setTimeout(60_000);
    await page.setViewportSize({ width, height: 1200 });
    for (const { path, list } of FACTS) {
      await open(page, path, baseURL!);
      const seen = await standing(page, list);
      expect(seen, `${list} on ${path}`).not.toBeNull();
      expect.soft(seen!.lines, `${list} on ${path}`).toEqual([seen!.facts]);
      expect.soft(seen!.between, `from a value to the next name, ${list} on ${path}`).toBeLessThanOrEqual(40);
      expect.soft(seen!.apart, `from a name to its value, ${list} on ${path}`).toBeLessThanOrEqual(16);
    }
  });
}

test("on a phone the facts stand two and two", async ({ page, baseURL }) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 390, height: 844 });
  for (const { path, list, phone } of FACTS) {
    await open(page, path, baseURL!);
    const seen = await standing(page, list);
    // The open zone and the overview belong to the wide window.
    if (!phone) { expect.soft(seen, `${list} on ${path}`).toBeNull(); continue; }
    expect.soft(seen?.lines, `${list} on ${path}`).toEqual(phone);
    expect.soft(seen?.apart, `from a name to its value, ${list} on ${path}`).toBeLessThanOrEqual(16);
  }
});

for (const width of [768, 1024, 1101, 1440]) {
  test(`${width}px: no fact is left alone on a line`, async ({ page, baseURL }) => {
    test.setTimeout(60_000);
    await page.setViewportSize({ width, height: 1024 });
    for (const { path, list } of [...FACTS, { path: "/history", list: ".hist-kpis" }]) {
      await open(page, path, baseURL!);
      const seen = await standing(page, list);
      // Settings has its overview beside the list, where there is room for both.
      if (!seen && path === "/settings" && width < 1024) continue;
      expect(seen, `${list} on ${path}`).not.toBeNull();
      expect.soft(new Set(seen!.lines).size, `${list} on ${path}: ${seen!.lines.join(" + ")}`).toBe(1);
    }
  });
}
