import { test, expect } from "@playwright/test";
import type { Page } from "@playwright/test";
import { PAGES, SETTINGS, open } from "./fixtures/pages";
import visualDemo from "./fixtures/visual-demo.json";
import { LIVE, live } from "./fixtures/live";

// Promises every page keeps, at a desktop and a phone width.
//
// 1. Nothing the app pins to the window covers what the page shows. A bar that
//    is docked to a whole edge may have content scroll beneath it, provided the
//    page can be scrolled so that nothing stays there. Anything else that is
//    fixed or sticky must never sit on a control or on text.
// 2. At most one filled button is visible, so one action reads as the main one:
//    on every page at rest (MAIN says which one, page by page), and in the
//    opened states listed in OPENED. Setup's draft, its scan results and the
//    Home Assistant page get their data from this file, because the demo saves
//    nothing, has no hardware to find and no Home Assistant.
//    One exception: while a restart is owed, the restart notice adds its own
//    filled button to any page. A dialog is judged by itself.
// 3. No page is wider than its window, down to 320 px.
// 4. Every settings page stands in the same frame, on its own route and in the
//    pane of Settings.
//
// Runs against the demo build in pre-merge.sh. To try a style change before a
// build exists, serve the demo with a locally compiled sheet and point BASE_URL
// at that server.

test.use({ serviceWorkers: "block", contextOptions: { reducedMotion: "reduce" } });

// The filled button each page must show at rest: what the user came to do.
// null where nothing on the page outranks the rest, so nothing may be filled.
// A settings form shows its Save with the first change (OPENED).
const MAIN: Record<string, string | string[] | null> = {
  "/": null, // conditions to read
  "/irrigation": "Quick Run",
  "/irrigation/decisions": null, // a record to read
  "/week": null, // a plan to read
  "/zones": "Quick Run",
  "/zones/back_yard": "Run now",
  "/simulator": null, // answers as the sliders move
  "/rules": "+ New rule",
  "/history": null, // a record to read; Print and Download CSV are extras
  "/sensors": "Add a data source",
  "/settings": null, // a list of sections
  "/settings?section=devices": "Add a device",
  "/settings?section=devices&view=services": null, // a list of switches
  "/settings?section=devices&view=priority": null, // a choice is stored at once
  "/settings?section=sensors": null, // one Remove and one zone picker per probe
  "/settings?section=zones": "+ Add zone",
  "/settings?section=home-assistant": "Open the setup guide",
  "/settings?section=location": null,
  "/settings?section=skip-rules": null,
  "/settings?section=engine": null,
  "/settings?section=restrictions": "+ Add restriction",
  "/settings?section=schedules": "+ Add schedule",
  "/settings?section=llm": null,
  "/settings?section=account": "Create owner account", // the demo has no owner yet
  "/settings?section=notifications": null, // the demo has no HTTPS, so no Connect
  "/settings?section=units": null,
  "/settings?section=radar": null,
  "/settings?section=theme": null, // a choice applies at once
  "/settings?section=help": null, // links
  "/settings?section=history": null,
  "/settings?section=advanced": null, // switches, downloads and a raw editor
  "/settings/zones": "+ Add zone",
  "/settings/skip-rules": null,
  "/settings/engine": null,
  "/settings/devices": "Add a device",
  "/settings/location": null,
  "/settings/restrictions": "+ Add restriction",
  "/settings/notifications": null,
  "/setup/welcome": "Next",
  "/setup/location": "Next",
  "/setup/sources": "Next",
  "/setup/controllers": "Next",
  "/setup/zones": "Next",
  "/setup/rules": "Next",
  "/setup/sensors": "Next",
  "/setup/llm": "Next",
  "/setup/notifications": "Next",
  "/setup/account": "Next",
  "/setup/review": "Save and finish",
  "/login": "Create and sign in", // the demo has no owner yet
  "/about": null, // links
  // Every state of the filled button, and the one of an empty page: no page to
  // use but one that shows the parts, so all of its fills are named here.
  "/parts": ["Save", "Add", "Busy", "Disabled", "Add schedule", "Go to Zones"],
};
// The old address of the reading order opens that view.
MAIN["/settings?section=data-sources"] = MAIN["/settings?section=devices&view=priority"];

const json = (page: Page, url: string, body: unknown) =>
  page.route(url, (route) => route.fulfill({ json: body }));
const click = (page: Page, name: string | RegExp) =>
  page.getByRole("button", { name }).first().click();

// The demo refuses to save, and Setup holds Next back until a step is saved and
// a location is known. Keep the draft here instead, with a location in it.
const saveableDraft = async (page: Page) => {
  let draft: { config: { deployment: Record<string, unknown> } } | undefined;
  await page.route("**/api/wizard/draft", async (route) => {
    if (route.request().method() === "PUT") {
      draft = route.request().postDataJSON();
      return route.fulfill({ status: 204 });
    }
    if (!draft) {
      draft = await (await route.fetch()).json();
      Object.assign(draft!.config.deployment, { location: { lat: 40, lon: -100, elevation_m: null }, timezone: "America/Chicago" });
    }
    return route.fulfill({ json: draft });
  });
};
// The demo never owes a restart, so its answer is given here.
const oweRestart = async (page: Page) => {
  const snapshot = { ...(visualDemo.responses as Record<string, object>)["/api/irrigation/snapshot"],
    restart_required: true, restart_reasons: ["Controller settings changed."] };
  await page.route(/\/api\/(v1\/)?irrigation\/snapshot$/, (route) => route.fulfill({ json: snapshot }));
  await page.route(LIVE, (route) => route.fulfill(live({ irrigation: snapshot })));
};
const widerThanWindow = (page: Page) => page.evaluate(() => document.documentElement.scrollWidth - innerWidth);

// Homes the demo does not have: two gateways and a controller on the network...
const SCAN = {
  tempest: { detected: true, hub_serial: "HB-00000001" },
  ecowitt: [
    { model: "GW2000", ip: "192.0.2.10", suggested_host: "192.0.2.10", soil_channels: 4 },
    { model: "GW1200", ip: "192.0.2.11", suggested_host: "192.0.2.11", soil_channels: 0 },
  ],
  opensprinkler: [
    { ip: "192.0.2.20", port: 8080, firmware: 221 },
    { ip: "192.0.2.21", port: 8080, firmware: 221 },
  ],
};
// ...and a Home Assistant in each state its page tells apart.
const homeAssistant = (ha: Record<string, unknown>) => async (page: Page) => {
  await json(page, "**/api/v1/health", { status: "ok", ha: {
    env_configured: true, reachable: true, hacs_streaming: false, snapshot_source: "standalone",
    mqtt_discovery: false, passthrough_sources: [["ha_garden", 3], ["ha_shed", 0]],
    service_call_controllers: [], ...ha,
  } });
};
const addDevice = async (page: Page, choice: RegExp) => {
  await click(page, "Add a device");
  await page.getByRole("dialog", { name: "Add a device" }).getByRole("button", { name: choice }).click();
};
// Settings pages whose Save waits for a change, and a change to each.
const CHANGES: Record<string, (page: Page) => Promise<void>> = {
  "location": (p) => p.getByLabel("Name", { exact: true }).fill("unsaved"),
  "skip-rules": (p) => p.getByLabel("Heat advisory dry days", { exact: true }).fill("9"),
  "engine": (p) => p.getByRole("switch", { name: /^Interleave cycles/ }).click(),
  "llm": (p) => p.getByRole("combobox", { name: "Provider", exact: true }).selectOption("ollama"),
  "notifications": (p) => p.getByRole("textbox", { name: "Topic", exact: true }).fill("unsaved"),
  "units": (p) => p.getByRole("radiogroup", { name: "Household unit system" }).getByRole("radio", { name: "Metric", exact: true }).click(),
  "radar": (p) => p.getByRole("switch", { name: /^Wind flow/ }).click(),
  "history": (p) => p.getByLabel("Sensor readings (days)", { exact: true }).fill("91"),
};
const haCards = async (page: Page) => { await expect(page.locator(".ha-card").first()).toBeVisible(); };

// States a tap away from a page at rest. `main` is the filled button the state
// must keep; null where nothing on the page is the main thing to do. `behind`
// is the page's own button that a side panel makes step back (the one that
// opened it, or Setup's Next): it must be there, and nothing on the page behind
// the panel may be filled.
type Opened = { name: string; path: string; main: string | null; behind?: string; before?: (page: Page) => Promise<void>; open: (page: Page) => Promise<void> };
const OPENED: Opened[] = [
  { name: "Rule Lab with a new rule open", path: "/rules", main: "Save rule", behind: "+ New rule",
    open: async (p) => { await click(p, "+ New rule"); await expect(p.locator(".cond-editor__fields")).toBeVisible(); } },
  { name: "Settings Zones with a zone open", path: "/settings?section=zones", main: "+ Add zone",
    open: async (p) => { await p.locator(".settings-card__header").first().click(); await expect(p.locator(".settings-card.is-expanded .settings-card__actions")).toBeVisible(); } },
  { name: "Settings Zones with the zone form open", path: "/settings?section=zones", main: "Add zone", behind: "+ Add zone",
    open: async (p) => { await click(p, "+ Add zone"); await expect(p.getByRole("dialog")).toBeVisible(); } },
  ...Object.entries(CHANGES).map(([key, change]) => ({ name: `Settings ${key} with a change to save`,
    path: `/settings?section=${key}`, main: "Save changes",
    open: async (p: Page) => { await change(p); await expect(p.locator(".ui-save-bar")).toBeVisible(); } })),
  { name: "Restrictions with the form open", path: "/settings?section=restrictions", main: "Add restriction", behind: "+ Add restriction",
    open: async (p) => { await click(p, "+ Add restriction"); await expect(p.locator("#restriction-form-panel")).toBeVisible(); } },
  { name: "Schedules with the form open", path: "/settings?section=schedules", main: "Add schedule", behind: "+ Add schedule",
    open: async (p) => { await click(p, "+ Add schedule"); await expect(p.locator("#schedule-form-panel")).toBeVisible(); } },
  { name: "Devices with the source form open", path: "/settings?section=devices", main: "Add source",
    open: async (p) => { await addDevice(p, /^Weather source/); await expect(p.locator(".source-kind-tile").first()).toBeVisible(); } },
  { name: "Devices with the controller form open", path: "/settings?section=devices", main: "Add controller",
    open: async (p) => { await addDevice(p, /^Controller/); await expect(p.locator("#controller-form-panel")).toBeVisible(); } },
  { name: "Devices with the ways to add one open", path: "/settings?section=devices", main: null,
    open: async (p) => { await click(p, "Add a device"); await expect(p.getByRole("dialog", { name: "Add a device" })).toBeVisible(); } },
  { name: "Weather services with a key field open", path: "/settings?section=devices&view=services", main: "Save key and turn on",
    open: async (p) => { await click(p, "Add key for Pirate Weather"); await expect(p.getByRole("button", { name: "Save key and turn on" })).toBeVisible(); } },
  { name: "Sensors with the source form open", path: "/sensors", main: "Add source",
    open: async (p) => { await click(p, "Add a data source"); await expect(p.locator(".sensors-detail__editor")).toBeVisible(); } },
  { name: "Setup, station form open", path: "/setup/sources", main: "Add source",
    open: async (p) => { await click(p, "+ Add a weather station"); await expect(p.locator(".source-kind-tile").first()).toBeVisible(); } },
  { name: "Setup, controller form open", path: "/setup/controllers", main: "Add controller",
    open: async (p) => { await click(p, "+ Add a controller"); await expect(p.locator("#controller-form-panel")).toBeVisible(); } },
  { name: "Setup, zone form open", path: "/setup/zones", main: "Add zone", behind: "Next",
    before: saveableDraft,
    open: async (p) => { await click(p, /^\+ Add (your first|another) zone$/); await expect(p.getByRole("dialog", { name: "Zone details" })).toBeVisible(); } },
  { name: "Setup, stations found by the scan", path: "/setup/sources", main: "Next",
    before: (p) => json(p, "**/api/wizard/discover", SCAN),
    open: async (p) => { await click(p, "Scan my network"); await expect(p.locator(".scan-row")).toHaveCount(3); } },
  { name: "Setup, controllers found by the scan", path: "/setup/controllers", main: "Next",
    before: (p) => json(p, "**/api/wizard/discover", SCAN),
    open: async (p) => { await click(p, "Scan my network"); await expect(p.locator(".scan-row")).toHaveCount(2); } },
  { name: "Home Assistant, paired but not streaming", path: "/settings?section=home-assistant", main: "Open the setup guide",
    before: homeAssistant({}), open: haCards },
  { name: "Home Assistant, mirroring its watering", path: "/settings?section=home-assistant", main: "Open the setup guide",
    before: homeAssistant({ snapshot_source: "home_assistant" }), open: haCards },
  { name: "Home Assistant, streaming and mirroring", path: "/settings?section=home-assistant", main: "Switch to LocalSky's own readings",
    before: homeAssistant({ hacs_streaming: true, snapshot_source: "home_assistant" }), open: haCards },
  { name: "Home Assistant, streaming", path: "/settings?section=home-assistant", main: null,
    before: homeAssistant({ hacs_streaming: true }), open: haCards },
];

// Runs in the page. The text of everything a person can press that is filled:
// a button, a link, a label, a summary or an input, whose surface is neither one
// of the card and button surfaces nor one of the tints in QUIET, whatever its
// class or color. A new filled class, or a chosen option that is filled instead
// of outlined, counts like the rest. A new tint has to be added to QUIET on
// purpose. The surface is the element's own background, or a part of it that
// covers half of it: a child, its ::before or ::after, or an inset shadow. A see
// through color counts from a quarter up; the tints of a chosen row are 18
// percent and less. An open dialog covers the page, so it is judged alone;
// `behind` judges the page under it instead.
// QUIET is good for the theme the suite pins (Field Green, Dark), where the
// other surface tokens resolve to these colors. Another theme may need more.
const QUIET = [
  "var(--elev-0)", "var(--elev-1)", "var(--elev-2)", "var(--elev-3)", "var(--input-bg)",
  "color-mix(in oklab, var(--accent) 18%, var(--elev-1))", // chosen (mixin `selected`)
  "color-mix(in oklab, var(--accent-warn) 18%, var(--elev-1))", // chosen Skip
  "color-mix(in oklab, var(--accent) 12%, var(--elev-1))", // the open tab, phone
  "color-mix(in oklab, var(--accent-danger) 6%, var(--elev-1))", // danger variant
];
function filled({ quiet, behind }: { quiet: string[]; behind: boolean }): string[] {
  const dialog = [...document.querySelectorAll('[role="dialog"][aria-modal="true"]')]
    .find((e) => e.checkVisibility({ opacityProperty: true, visibilityProperty: true }));
  const probe = document.body.appendChild(document.createElement("i"));
  const calm = new Set(quiet.map((value) => {
    probe.style.cssText = `background:${value}`;
    return getComputedStyle(probe).backgroundColor;
  }));
  probe.remove();
  const dot = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
  const fills = (color: string) => {
    if (calm.has(color)) return false;
    dot.clearRect(0, 0, 1, 1);
    dot.fillStyle = color;
    dot.fillRect(0, 0, 1, 1);
    return dot.getImageData(0, 0, 1, 1).data[3] > 63;
  };
  const surface = (s: CSSStyleDeclaration) => s.backgroundImage !== "none" || fills(s.backgroundColor);
  // An inset shadow fills what its hole leaves: the box less the box moved by
  // the shadow's offset and shrunk by its spread.
  const shadowFills = (s: CSSStyleDeclaration, w: number, h: number) => s.boxShadow.split(/,(?![^(]*\))/).some((layer) => {
    if (!/\binset\b/.test(layer)) return false;
    const [x, y, , spread] = (layer.match(/-?[\d.]+px/g) ?? []).map(parseFloat);
    const hole = Math.max(0, w - 2 * spread - Math.max(0, Math.abs(x) - spread)) * Math.max(0, h - 2 * spread - Math.max(0, Math.abs(y) - spread));
    return hole < (w * h) / 2 && fills(layer.replace(/\binset\b|-?[\d.]+px/g, "").trim());
  });
  const PRESSED = 'a, button, summary, label, [role="button"], input[type="submit"], input[type="button"], input[type="reset"]';
  return [...(behind ? document : dialog ?? document).querySelectorAll<HTMLElement>(PRESSED)].filter((e) => {
    if (behind && dialog?.contains(e)) return false;
    // Stop all zones is the emergency panel's own control, solid on purpose
    // (docs/DESIGN.md). A switch shows its state, it is not an action.
    if (e.matches('.stop-all-btn, [role="switch"]')) return false;
    // What is transparent or hidden is not on the screen.
    const box = e.getBoundingClientRect();
    if (!e.checkVisibility({ opacityProperty: true, visibilityProperty: true }) || box.width <= 1) return false;
    const s = getComputedStyle(e);
    if (surface(s) || shadowFills(s, box.width, box.height)) return true;
    const half = (w: number, h: number) => Math.min(w, box.width) * Math.min(h, box.height) * 2 >= box.width * box.height;
    return [e, ...e.querySelectorAll("*")].some((part) => {
      // A button inside a label or a summary is judged as itself, and the small
      // picture of a theme on its card is no surface of the card.
      if (part.closest(PRESSED) !== e || part.closest(".theme-style-preview")) return false;
      if (part !== e && part.checkVisibility({ opacityProperty: true, visibilityProperty: true })) {
        const r = part.getBoundingClientRect(), its = getComputedStyle(part);
        if (half(r.width, r.height) && (surface(its) || shadowFills(its, r.width, r.height))) return true;
      }
      return ["::before", "::after"].some((pseudo) => {
        const its = getComputedStyle(part, pseudo);
        return !["none", "normal"].includes(its.content) && half(parseFloat(its.width) || 0, parseFloat(its.height) || 0) && surface(its);
      });
    });
  }).map((e) => (e instanceof HTMLInputElement ? e.value : e.textContent ?? "").trim());
}
const filledOn = (page: Page, behind = false) => page.evaluate(filled, { quiet: QUIET, behind });

// Runs in the page. Returns one line per pinned element and thing it covers.
function covered(): Promise<string[]> {
  const visible = (e: Element) => {
    const r = e.getBoundingClientRect();
    return r.width > 1 && r.height > 1 && e.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  };
  const name = (e: Element) => e.tagName.toLowerCase()
    + (typeof e.className === "string" && e.className ? "." + e.className.trim().split(/\s+/)[0] : "");
  const pinned = [...document.querySelectorAll("body *")].filter((e) => {
    const p = getComputedStyle(e).position;
    // A toast answers the last action, sits above everything on purpose and
    // leaves by itself or at a tap, so it is not part of a page at rest.
    return (p === "fixed" || p === "sticky") && visible(e) && !e.matches(".ui-toast-viewport");
  });
  // The demo and dry-run notices are generated content on <html>, so they have
  // no element to measure: read their height from the computed style.
  const root = document.documentElement;
  const banners = ["::before", "::after"].flatMap((pseudo) => {
    const s = getComputedStyle(root, pseudo);
    if (s.content === "none" || s.position !== "fixed") return [];
    const top = parseFloat(s.top) || 0;
    const px = (v: string) => parseFloat(v) || 0;
    const box = s.boxSizing === "border-box" ? 0 : px(s.paddingTop) + px(s.paddingBottom);
    return [{ name: "html" + pseudo, top, bottom: top + px(s.height) + box }];
  });
  type Box = { left: number; right: number; top: number; bottom: number };
  type Shown = { box: Box; what: string; el: Element };
  // What is left of a box inside every scrolling or clipping ancestor: a line
  // scrolled out of its own box is not on the screen, so nothing covers it.
  const clip = (box: Box, from: Element): Box | null => {
    let { left, right, top, bottom } = box;
    for (let e: Element | null = from; e && e !== document.body; e = e.parentElement) {
      const s = getComputedStyle(e), r = e.getBoundingClientRect();
      if (s.overflowX !== "visible") { left = Math.max(left, r.left); right = Math.min(right, r.right); }
      if (s.overflowY !== "visible") { top = Math.max(top, r.top); bottom = Math.min(bottom, r.bottom); }
      if (s.position === "fixed") break;
    }
    return right > left && bottom > top ? { left, right, top, bottom } : null;
  };
  const shown = (): Shown[] => {
    const out: Shown[] = [];
    const roots = [...document.querySelectorAll(".page, .sidebar, .mobile-app-bar, .mobile-tab-bar")];
    for (const e of roots.flatMap((r) => [...r.querySelectorAll("a, button, input, select, textarea, summary")]))
      if (visible(e)) {
        const box = clip(e.getBoundingClientRect(), e);
        if (box) out.push({ box, what: name(e) + " " + (e.textContent ?? "").trim().slice(0, 30), el: e });
      }
    const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    while (walk.nextNode()) {
      const node = walk.currentNode, el = node.parentElement;
      if (!el || !node.textContent?.trim() || !visible(el)) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const rect of range.getClientRects()) {
        const box = clip(rect, el);
        if (box) out.push({ box, what: `"${node.textContent.trim().slice(0, 40)}"`, el });
      }
    }
    return out;
  };
  const overlaps = (a: Box, b: Box) =>
    Math.min(a.right, b.right) - Math.max(a.left, b.left) > 2 && Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 2;
  const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));

  return (async () => {
    const found = new Set<string>();
    const end = Math.max(0, root.scrollHeight - innerHeight);
    const stops = new Set([0, end]);
    // Every third of a screen, for the first twelve screens: a log repeats itself.
    for (let y = 0; y < Math.min(end, 12 * innerHeight); y += Math.round(innerHeight / 3)) stops.add(y);
    for (const stop of [...stops].sort((a, b) => a - b)) {
      // The last stop is the end as it is now: a late panel may have moved it.
      scrollTo({ top: stop === end ? root.scrollHeight : stop, behavior: "instant" });
      await frame();
      const y = Math.round(scrollY);
      const atEnd = y + innerHeight >= root.scrollHeight - 1;
      const things = shown();
      for (const bar of pinned) {
        if (!visible(bar)) continue;
        const f = bar.getBoundingClientRect();
        // What is pinned inside a bar (the phone's switches) goes with it.
        const wide = pinned.some((p) => {
          const r = p.getBoundingClientRect();
          return r.width >= innerWidth - 1 && r.top <= f.top + 1 && r.bottom >= f.bottom - 1;
        });
        // A bar across the whole top or bottom edge: judge it where the page
        // starts and ends, the places a reader cannot scroll away from.
        if (wide && f.top <= innerHeight / 2 && y > 0) continue;
        if (wide && f.top > innerHeight / 2 && !atEnd) continue;
        for (const t of things) {
          if (bar.contains(t.el) || t.el.contains(bar) || !overlaps(t.box, f)) continue;
          const x = (Math.max(t.box.left, f.left) + Math.min(t.box.right, f.right)) / 2;
          const at = (Math.max(t.box.top, f.top) + Math.min(t.box.bottom, f.bottom)) / 2;
          const top = document.elementFromPoint(x, at);
          if (top && bar.contains(top)) found.add(`${name(bar)} covers ${t.what} (scrolled ${y})`);
        }
      }
      for (const b of banners) {
        const f = { left: 0, right: innerWidth, top: b.top, bottom: b.bottom };
        for (const t of things) {
          // Page content may pass beneath the notice; what is pinned may not
          // stay beneath it, and nothing may start there. A pinned column is
          // held while its edge sits at its own offset, whatever its height;
          // once its grid ends it scrolls away with the page.
          const chrome = pinned.some((p) => p.contains(t.el) && (getComputedStyle(p).position === "fixed"
            || Math.abs(p.getBoundingClientRect().top - parseFloat(getComputedStyle(p).top)) < 1));
          if ((y === 0 || chrome) && overlaps(t.box, f)) found.add(`${b.name} covers ${t.what} (scrolled ${y})`);
        }
      }
    }
    scrollTo({ top: 0, behavior: "instant" });
    return [...found];
  })();
}

// Runs in the page: how a settings page stands, with what is out of place.
function frame() {
  const page = document.querySelector<HTMLElement>(".settings-page")!;
  const shown = (sel: string) => [...page.querySelectorAll<HTMLElement>(sel)]
    .filter((e) => e.checkVisibility() && e.getBoundingClientRect().width > 1 && !e.closest(".sheet"));
  const own = page.getBoundingClientRect();
  const off = (a: number, b: number) => Math.abs(a - b) > 1;
  const name = (e: Element) => (e.querySelector("h1, h2, h3") ?? e).textContent!.trim().slice(0, 40);
  const panels = shown(".panel");
  return {
    left: Math.round(own.left), width: Math.round(own.width),
    back: shown(".settings-page__back").map((e) => e.textContent!.trim()),
    titles: shown("h1").length,
    sentences: shown(".settings-page__header .settings-page__subtitle").map((e) => /^[^.]+\.$/.test(e.textContent!.trim())),
    notOnTheLeftEdge: shown(":scope > *").filter((e) => off(e.getBoundingClientRect().left, own.left)).map(name),
    notAsWideAsThePage: panels.filter((p) => off(p.getBoundingClientRect().right, own.right)).map(name),
    insideAnotherPanel: panels.filter((p) => p.parentElement!.closest(".panel")).map(name),
  };
}

for (const screen of [
  { name: "desktop", width: 1280, height: 800 },
  { name: "phone", width: 390, height: 844 },
]) {
  test.describe(`calm at ${screen.name} width`, () => {
    test.use({ viewport: { width: screen.width, height: screen.height } });
    for (const path of PAGES) {
      test(`${path} has no pinned element over its content`, async ({ page, baseURL }) => {
        test.setTimeout(60_000);
        await open(page, path, baseURL!);
        expect(await page.evaluate(covered), "pinned elements covering content").toEqual([]);
      });
      test(`${path} at rest: one filled button at most, the right one`, async ({ page, baseURL }) => {
        expect(MAIN, "every page says which button is the main one").toHaveProperty([path]);
        if (path.startsWith("/setup/")) await saveableDraft(page);
        await open(page, path, baseURL!);
        await expect.poll(() => filledOn(page)).toEqual([MAIN[path] ?? []].flat());
      });
    }
    for (const state of OPENED) {
      test(`${state.name}: one filled button, the right one`, async ({ page, baseURL }, info) => {
        test.setTimeout(60_000);
        await state.before?.(page);
        await open(page, state.path, baseURL!);
        await state.open(page);
        await page.screenshot({ path: info.outputPath("opened.png"), fullPage: true });
        // A tile under the pointer is still on its way to its hover color.
        await expect.poll(() => filledOn(page)).toEqual(state.main === null ? [] : [state.main]);
        if (state.behind) {
          await expect(page.getByText(state.behind, { exact: true })).toBeVisible();
          await expect.poll(() => filledOn(page, true), "filled on the page behind the form").toEqual([]);
        }
        expect(await widerThanWindow(page), "page wider than the window").toBeLessThanOrEqual(0);
        if (screen.name === "phone") {
          await page.setViewportSize({ width: 320, height: screen.height });
          await expect.poll(() => widerThanWindow(page), "page wider than a 320 px window").toBeLessThanOrEqual(0);
        }
      });
    }
    for (const [where, address] of [["on its own route", "/settings/"], ["in the pane of Settings", "/settings?section="]]) {
      test(`every settings page stands in the same frame ${where}`, async ({ page, baseURL }) => {
        test.setTimeout(180_000);
        let first: ReturnType<typeof frame> | undefined;
        for (const key of SETTINGS) {
          await open(page, address + key, baseURL!);
          const seen = await page.evaluate(frame);
          first ??= seen;
          expect.soft(seen, key).toEqual({ left: first.left, width: first.width, back: ["Settings"], titles: 1,
            sentences: [true], notOnTheLeftEdge: [], notAsWideAsThePage: [], insideAnotherPanel: [] });
        }
      });
    }
    test("a side panel starts below the mode notices and marks the chosen days", async ({ page, baseURL }) => {
      await open(page, "/settings?section=schedules", baseURL!);
      await click(page, "+ Add schedule");
      const title = page.getByRole("heading", { name: "Add a schedule" });
      await expect(title).toBeVisible();
      const clear = await page.evaluate(() => parseFloat(getComputedStyle(document.body).paddingTop));
      expect((await title.boundingBox())!.y).toBeGreaterThanOrEqual(clear);
      const day = page.getByRole("button", { name: "Monday", exact: true });
      const look = () => day.evaluate((e) => { const s = getComputedStyle(e); return [s.boxShadow, s.fontWeight]; });
      const plain = await look();
      await day.click();
      const [outline, weight] = await look();
      expect(outline).not.toEqual(plain[0]);
      expect(Number(weight)).toBeGreaterThan(Number(plain[1]));
    });
    // An offer to install must not compete with the page's own actions. The
    // browser fires this event when the app can be installed, and LocalSky
    // offers it on Weather to somebody who has been here before.
    for (const owed of [false, true]) {
      test(`the install prompt adds no filled button${owed ? "; a restart that is owed adds one" : ""}`, async ({ page, baseURL }, info) => {
        if (owed) await oweRestart(page);
        await page.addInitScript(() => localStorage.setItem("install_prompt_first_visit", "1"));
        await open(page, "/", baseURL!);
        await page.evaluate(() => { window.dispatchEvent(new Event("beforeinstallprompt", { cancelable: true })); });
        const install = page.getByRole("region", { name: "Install LocalSky" }).getByRole("button", { name: "Install", exact: true });
        await expect(install).toBeVisible();
        await install.scrollIntoViewIfNeeded();
        if (owed) await expect(page.locator(".health-banner--sticky")).toBeVisible();
        await page.screenshot({ path: info.outputPath("install-prompt.png") });
        await expect.poll(() => filledOn(page)).toEqual(owed ? ["Restart now"] : []);
        for (const width of screen.name === "phone" ? [screen.width, 320] : [screen.width]) {
          await page.setViewportSize({ width, height: screen.height });
          await expect.poll(() => widerThanWindow(page), `page wider than a ${width} px window`).toBeLessThanOrEqual(0);
        }
      });
    }
    test("the restart notice stays clear of the mode notices and the app bar", async ({ page, baseURL }, info) => {
      await oweRestart(page);
      await open(page, "/settings?section=notifications", baseURL!);
      const notice = page.locator(".health-banner--sticky");
      await expect(notice).toBeVisible();
      for (const both of [false, true]) {
        const at = await page.evaluate(async (dry) => {
          if (dry) document.documentElement.dataset.dryRun = "true";
          scrollTo({ top: document.documentElement.scrollHeight / 2, behavior: "instant" });
          await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
          const bar = document.querySelector(".mobile-app-bar")!.getBoundingClientRect();
          const offset = parseFloat(getComputedStyle(document.body).paddingTop);
          return { top: document.querySelector(".health-banner--sticky")!.getBoundingClientRect().top,
            clear: Math.max(offset, bar.height > 0 ? bar.bottom : 0), scrolled: scrollY };
        }, both);
        await page.screenshot({ path: info.outputPath(`restart-notice-${both ? "both" : "one"}.png`) });
        expect(at.scrolled).toBeGreaterThan(0);
        expect(at.top, both ? "with both mode notices" : "with the demo notice").toBeGreaterThanOrEqual(at.clear);
      }
    });
  });
}

// The check itself: each way to draw a filled button that it once passed over
// (lesson L-2026-12-23-11), planted on a page that has none, and what stays quiet.
test("a fill is seen on whatever a person can press and however it is drawn", async ({ page, baseURL }) => {
  await open(page, "/about", baseURL!);
  expect(await filledOn(page)).toEqual([]);
  const planted = (html: string) => page.evaluate((markup) => {
    document.querySelector("#planted")?.remove();
    const box = document.querySelector("main")!.appendChild(document.createElement("div"));
    box.id = "planted";
    box.innerHTML = `<style>#planted .p { display: block; width: 120px; height: 40px; position: relative; }
      #planted .drawn::before { content: ""; position: absolute; inset: 0; background: var(--accent); }</style>${markup}`;
  }, html).then(() => filledOn(page));
  const fill = "background: var(--accent)";
  for (const [what, html] of Object.entries({
    "a label": `<label class="p" style="${fill}">Go</label>`,
    "a summary": `<details><summary class="p" style="${fill}">Go</summary></details>`,
    "an input": `<input class="p" type="button" value="Go" style="${fill}">`,
    "a child": `<button class="p" style="background: none; border: 0; padding: 0"><span class="p" style="${fill}">Go</span></button>`,
    "a drawn child": `<button class="p drawn" style="background: none">Go</button>`,
    "an inset shadow": `<button class="p" style="background: none; box-shadow: inset 0 0 0 20px var(--accent)">Go</button>`,
    "an inset shadow from one side": `<button class="p" style="background: none; box-shadow: inset 120px 0 0 0 var(--accent)">Go</button>`,
    "a tint": `<button class="p" style="background: color-mix(in oklab, var(--accent) 40%, transparent)">Go</button>`,
  })) expect.soft(await planted(html), what).toEqual(["Go"]);
  for (const [what, html] of Object.entries({
    "a chosen option": `<label class="p" style="background: color-mix(in oklab, var(--accent) 18%, var(--elev-1)); box-shadow: inset 0 0 0 1.5px var(--accent)">Go</label>`,
    "a chosen row": `<button class="p" style="background: color-mix(in oklab, var(--accent) 14%, transparent); box-shadow: var(--chosen-edge)">Go</button>`,
    "a small mark": `<button class="p" style="background: none"><i style="display: inline-block; width: 12px; height: 12px; ${fill}"></i>Go</button>`,
  })) expect.soft(await planted(html), what).toEqual([]);
});

test("no page is wider than a 390 or a 320 px window", async ({ page, baseURL }) => {
  test.setTimeout(300_000);
  for (const path of [...new Set([...PAGES, ...SETTINGS.map((s) => `/settings/${s}`)])]) {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, path, baseURL!);
    expect.soft(await widerThanWindow(page), `${path} at 390 px`).toBeLessThanOrEqual(0);
    // The help text of a page's title hangs over the page.
    const help = page.locator(".settings-page__heading .help-hint__trigger");
    if (await help.count()) await help.click();
    await page.setViewportSize({ width: 320, height: 844 });
    await expect.soft.poll(() => widerThanWindow(page), `${path} at 320 px`).toBeLessThanOrEqual(0);
  }
});
