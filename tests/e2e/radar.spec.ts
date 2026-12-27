import { test, expect, type Page } from "@playwright/test";
import { installClock } from "./fixtures/fake-clock";
import { drawn, still } from "./fixtures/settled";

test.use({ serviceWorkers: "block" });

test("the base map follows every theme without recoloring weather overlays", async ({ page }) => {
  await page.goto("/", { waitUntil: "domcontentloaded" });
  const base = page.locator(".radar-basemap");
  await expect(base.locator("img.leaflet-tile").first()).toBeAttached();
  const filter = () => base.evaluate(element => getComputedStyle(element).filter);
  for (const theme of ["dark", "light", "hc", "auto"]) {
    await page.evaluate(value => document.documentElement.setAttribute("data-theme", value), theme);
    await page.emulateMedia({ colorScheme: "dark" });
    if (theme === "light") await expect.poll(filter).toBe("none");
    else await expect.poll(filter).not.toBe("none");
    const otherPanes = await page.locator("#radar-map .leaflet-pane:not(.radar-basemap)").evaluateAll(elements => elements.map(element => getComputedStyle(element).filter));
    expect(otherPanes.every(value => value === "none")).toBe(true);
    if (theme === "auto") {
      await page.emulateMedia({ colorScheme: "light" });
      await expect.poll(filter).toBe("none");
      await page.emulateMedia({ colorScheme: "dark" });
      await expect.poll(filter).not.toBe("none");
    }
  }
  await page.evaluate(() => document.documentElement.setAttribute("data-theme", "dark"));
  await page.locator(".radar-map-shell").screenshot({ path: "test-results/radar-dark.png" });
  await page.evaluate(() => document.documentElement.setAttribute("data-theme", "light"));
  await page.locator(".radar-map-shell").screenshot({ path: "test-results/radar-light.png" });
});

// What the user sees, read from a picture of the map. Every other radar test
// reads the page structure (which tiles are attached, complete, at what
// opacity), and the structure was right all the while the base map was
// painted over every radar frame.
test("rain is painted over the base map in the dark and the light theme", async ({ page }) => {
  test.setTimeout(60_000);
  const tile = (base64: string) => ({ contentType: "image/png", body: Buffer.from(base64, "base64") });
  // The radar picture is solid magenta and the base map solid gray, 64 x 64
  // pixels each (a 2 x 2 tile stretched to 512 fades toward its edges). The
  // regional imagery is transparent, so it mixes no color of its own in.
  const magenta = tile("iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAAY0lEQVR42u3QAQEAMAgDoN3+nfceChF4TZvDJscJECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgIANPlO4A33qz6MrAAAAAElFTkSuQmCC");
  const gray = tile("iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAAZElEQVR42u3QAQEAMAgDIH3yNdceFyLQSaYOe3WcAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAj4wQKzVAL/SdKFhgAAAABJRU5ErkJggg==");
  const clear = tile("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAC0lEQVR42mNgQAcAABIAAeRVjecAAAAASUVORK5CYII=");
  await page.route("https://api.librewxr.net/**", route => route.fulfill({ status: 403, body: "Denied" }));
  await page.route("https://api.rainviewer.com/public/weather-maps.json", route => route.fulfill({ json: {
    host: "https://tilecache.rainviewer.com", radar: { past: [{ time: Math.floor(Date.now() / 1000), path: "/v2/radar/solid" }], nowcast: [] },
  } }));
  await page.route("https://tilecache.rainviewer.com/**", route => route.fulfill(magenta));
  await page.route("https://tile.openstreetmap.org/**", route => route.fulfill(gray));
  await page.route("https://mesonet.agron.iastate.edu/**", route => route.fulfill(clear));
  await page.route("https://nowcoast.noaa.gov/**", route => route.fulfill(clear));
  await openRadar(page);
  const map = page.locator("#radar-map");
  // The whole base map is in and has finished fading in: on the old order a
  // picture taken while it was still filling could show rain through the gaps.
  await expect.poll(() => map.evaluate(element => {
    const tiles = Array.from(element.querySelectorAll<HTMLImageElement>(".radar-basemap img.leaflet-tile"));
    return tiles.length > 0 && tiles.every(image => image.classList.contains("leaflet-tile-loaded") && getComputedStyle(image).opacity === "1");
  }), { message: "every base map tile is loaded and fully faded in" }).toBe(true);
  await expect.poll(() => map.evaluate(element => Array.from(element.querySelectorAll<HTMLElement>(".leaflet-layer.radar-frame"))
    .filter(layer => parseFloat(layer.style.opacity || "1") > 0)
    .flatMap(layer => Array.from(layer.querySelectorAll<HTMLImageElement>("img.leaflet-tile")))
    .filter(image => image.complete && image.naturalWidth > 1).length), { message: "the frame on screen has drawn tiles" }).toBeGreaterThan(0);
  for (const theme of ["dark", "light"]) {
    await page.evaluate(value => document.documentElement.setAttribute("data-theme", value), theme);
    await expect.poll(async () => rainShare(page, await map.screenshot()), {
      message: `the radar color shows across the map in the ${theme} theme`,
    }).toBeGreaterThan(0.8);
  }
});

// The share of 25 sample points, spread over the middle of a picture of the
// map, that carry the radar tile's magenta: red and blue well above green.
// The base map's gray has the three equal, whatever the theme does to it.
async function rainShare(page: Page, picture: Buffer): Promise<number> {
  return page.evaluate(async base64 => {
    const image = new Image();
    image.src = "data:image/png;base64," + base64;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext("2d")!;
    context.drawImage(image, 0, 0);
    let rain = 0;
    for (let row = 1; row <= 5; row++) {
      for (let column = 1; column <= 5; column++) {
        const [red, green, blue] = context.getImageData(
          Math.floor(canvas.width * (0.2 + 0.1 * column)), Math.floor(canvas.height * (0.2 + 0.1 * row)), 1, 1,
        ).data;
        if (red - green > 40 && blue - green > 40) rain++;
      }
    }
    return rain / 25;
  }, picture.toString("base64"));
}

test("a denied preferred radar falls back with truthful attribution", async ({ page }) => {
  await page.route("https://api.librewxr.net/**", route => route.fulfill({ status: 403, body: "Denied" }));
  await page.route("https://api.rainviewer.com/public/weather-maps.json", route => route.fulfill({ json: {
    host: "https://tilecache.rainviewer.com", radar: { past: [{ time: Math.floor(Date.now() / 1000), path: "/v2/radar/test-frame" }] },
  } }));
  await page.route("https://tilecache.rainviewer.com/**", route => route.fulfill({
    contentType: "image/png",
    body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64"),
  }));
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await expect(page.locator("#radar-time")).toHaveAttribute("data-provider", "rainviewer");
  await expect(page.locator("#radar-time")).toContainText("via RainViewer.com");
  // The geographic base map is independent of radar. Its former CARTO URL
  // returns an access-error image with HTTP 200 on an install without a key.
  const baseTile = page.locator("img.leaflet-tile[src^='https://tile.openstreetmap.org/']").first();
  await expect(baseTile).toBeAttached();
  await expect(baseTile).toHaveAttribute("referrerpolicy", "strict-origin-when-cross-origin");
  await expect(page.locator(".leaflet-control-attribution a[href='https://www.openstreetmap.org/copyright']")).toBeVisible();
  await expect(page.locator("img.leaflet-tile[src*='cartocdn']")).toHaveCount(0);
  await expect(page.locator("img.leaflet-tile[src*='mesonet.agron.iastate.edu']").first()).toBeAttached();
});

test("unavailable animated radar is reported while regional imagery remains", async ({ page }) => {
  await page.route("https://api.librewxr.net/**", route => route.fulfill({ status: 403, body: "Denied" }));
  await page.route("https://api.rainviewer.com/**", route => route.fulfill({ json: { radar: { past: [] } } }));
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await expect(page.locator("#radar-time")).toHaveText("Radar unavailable");
  await expect(page.locator("img.leaflet-tile[src*='mesonet.agron.iastate.edu']").first()).toBeAttached();
});

// RainViewer's public tile host allows 300 requests in a burst and 500 in 60
// seconds for one address, counts a refused request too, and answers the
// rest with HTTP 429. A map that asks for every animation frame at once on
// each view change runs through that in a few zooms, and the layer goes
// blank with no word to the user.
test("the radar loop stays within the provider's request limit", async ({ page }) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1920, height: 1080 });
  const now = Math.floor(Date.now() / 1000);
  const past = Array.from({ length: 13 }, (_, i) => ({ time: now - (12 - i) * 600, path: `/v2/radar/frame-${i}` }));
  const stamps: number[] = [];
  let served = 0;
  let refused = 0;
  await page.route("https://api.librewxr.net/**", route => route.fulfill({ status: 403, body: "Denied" }));
  await page.route("https://api.rainviewer.com/public/weather-maps.json", route => route.fulfill({ json: {
    host: "https://tilecache.rainviewer.com", radar: { past, nowcast: [] },
  } }));
  await page.route("https://tilecache.rainviewer.com/**", route => {
    const at = Date.now();
    stamps.push(at);
    const inWindow = stamps.filter(stamp => at - stamp < 60_000).length;
    const inBurst = stamps.filter(stamp => at - stamp < 10_000).length;
    if (inWindow > 500 || inBurst > 300) {
      refused += 1;
      return route.fulfill({ status: 429, contentType: "text/plain", headers: { "retry-after": "10" }, body: "Burst limit exceeded\n" });
    }
    served += 1;
    return route.fulfill({
      contentType: "image/png",
      headers: { "cache-control": "max-age=172800" },
      body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR42mPwWvx/AQgzwBgAWQYKMdOpsacAAAAASUVORK5CYII=", "base64"),
    });
  });
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await expect(page.locator("#radar-time")).toHaveAttribute("data-provider", "rainviewer");
  // Four zoom-outs in a few seconds, the way someone looks for the rain.
  for (let step = 0; step < 4; step += 1) await zoom(page, "out", () => stamps.length);
  // The loop plays the frames that have arrived, and more arrive as the
  // budget frees: the time under the map moves on to a second frame.
  const firstLabel = (await page.locator("#radar-time").textContent()) ?? "";
  await expect.poll(async () => (await page.locator("#radar-time").textContent()) ?? "", {
    message: "the loop advances through loaded frames",
    timeout: 20_000,
    intervals: [250],
  }).not.toBe(firstLabel);
  // The timeline marks the frame on screen and the frames that have arrived.
  await expect(page.locator(".radar-timeline .radar-timeline__seg")).toHaveCount(13);
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-current")).toHaveCount(1);
  // Frames come back as the request budget frees, so the count is waited
  // for. Read once, it could catch the moment after a zoom let the loop go
  // and before the second frame was back (seen on a busy runner).
  await expect.poll(() => page.locator(".radar-timeline .radar-timeline__seg.is-ready").count(), {
    message: "more than one frame of the loop has arrived",
    timeout: 20_000,
    intervals: [250],
  }).toBeGreaterThan(1);
  const shown = await page.evaluate(() => {
    const layers = Array.from(document.querySelectorAll<HTMLElement>("#radar-map .leaflet-tile-pane .leaflet-layer"))
      .filter(layer => parseFloat(layer.style.opacity || "1") > 0);
    const tiles = layers.flatMap(layer => Array.from(layer.querySelectorAll<HTMLImageElement>("img.leaflet-tile")));
    return {
      drawn: tiles.filter(tile => tile.src.startsWith("https://tilecache.rainviewer.com/") && tile.complete && tile.naturalWidth > 1).length,
      blank: tiles.filter(tile => tile.src.startsWith("data:image/png")).length,
    };
  });
  await page.locator(".radar-panel").screenshot({ path: "test-results/radar-request-limit.png" });
  expect(refused, `the tile host refused ${refused} of ${served + refused} requests`).toBe(0);
  expect(shown.blank, "no tile of the visible frame is a blank stand-in").toBe(0);
  expect(shown.drawn, "the visible frame is drawn").toBeGreaterThan(0);
});

// A stand-in for RainViewer: a catalog of 13 frames and a tile host that
// keeps the provider's rule (300 requests in 10 seconds, 500 in 60, a
// refused request counted too). `refuseAll` refuses everything, `refuseOnly`
// refuses the tiles whose address matches, `refuseFirstTiles` refuses that
// many tile positions (the first ones asked for) in every frame, `hang`
// leaves those positions without any answer, `delayMs` holds each answer
// back. `open` counts the requests being answered right now, and `aheadMs` is
// how far a test has moved the page's clock: the rule counts by that clock.
type RadarTileHost = {
  served: number; refused: number; open: number; refuseAll: boolean; refuseOnly: RegExp | null;
  refuseFirstTiles: number; deadTiles: string[]; hang: boolean; delayMs: number; aheadMs: number;
};
async function radarTileHost(page: Page): Promise<RadarTileHost> {
  const host: RadarTileHost = {
    served: 0, refused: 0, open: 0, refuseAll: false, refuseOnly: null, refuseFirstTiles: 0, deadTiles: [], hang: false, delayMs: 0, aheadMs: 0,
  };
  const now = Math.floor(Date.now() / 1000);
  const past = Array.from({ length: 13 }, (_, i) => ({ time: now - (12 - i) * 600, path: `/v2/radar/frame-${i}` }));
  const stamps: number[] = [];
  await page.route("https://api.librewxr.net/**", route => route.fulfill({ status: 403, body: "Denied" }));
  await page.route("https://api.rainviewer.com/public/weather-maps.json", route => route.fulfill({ json: {
    host: "https://tilecache.rainviewer.com", radar: { past, nowcast: [] },
  } }));
  await page.route("https://tilecache.rainviewer.com/**", async route => {
    const at = Date.now() + host.aheadMs;
    stamps.push(at);
    const inWindow = stamps.filter(stamp => at - stamp < 60_000).length;
    const inBurst = stamps.filter(stamp => at - stamp < 10_000).length;
    const url = route.request().url();
    // The tile position: what follows the frame's own path.
    const position = url.slice(url.indexOf("/512/"));
    if (host.deadTiles.length < host.refuseFirstTiles && !host.deadTiles.includes(position)) host.deadTiles.push(position);
    const refuse = host.refuseAll || (host.refuseOnly?.test(url) ?? false) || host.deadTiles.includes(position)
      || inWindow > 500 || inBurst > 300;
    host.open += 1;
    if (host.delayMs) await new Promise(resolve => setTimeout(resolve, host.delayMs));
    // No answer at all: the request stays open until the page gives it up.
    if (host.hang && host.deadTiles.includes(position)) return;
    try {
      if (refuse) {
        host.refused += 1;
        await route.fulfill({ status: 429, contentType: "text/plain", headers: { "retry-after": "10" }, body: "Burst limit exceeded\n" });
      } else {
        host.served += 1;
        await route.fulfill({
          contentType: "image/png",
          body: Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR42mPwWvx/AQgzwBgAWQYKMdOpsacAAAAASUVORK5CYII=", "base64"),
        });
      }
    } catch {
      // The page cancelled this tile (a zoom, or the frame left the map).
    } finally {
      host.open -= 1;
    }
  });
  return host;
}

// The map stands, every radar tile on it has its answer, and the loop asks for
// no more at once. It goes on from a timer after each answer, so three looks in
// a row have to agree. Tiles that never get an answer (`hang`) do not count.
async function answered(page: Page, host: RadarTileHost) {
  let quiet = 0;
  await expect.poll(async () => {
    const waiting = await page.evaluate(dead => {
      const tiles = Array.from(document.querySelectorAll<HTMLImageElement>("#radar-map .radar-frame img.leaflet-tile"));
      return document.querySelector("#radar-map .leaflet-zoom-anim") !== null
        || tiles.some(tile => !tile.complete && !dead.some(position => tile.src.endsWith(position)));
    }, host.hang ? host.deadTiles : []);
    quiet = waiting ? 0 : quiet + 1;
    return quiet;
  }, { message: "every radar tile on the map has its answer", intervals: [30] }).toBeGreaterThanOrEqual(3);
}

// Moves the page's clock past the shortest pause of the loop, or by `ms`, and
// waits until everything the loop then asked for is answered.
async function stepClock(page: Page, host: RadarTileHost, ms = 13_000) {
  host.aheadMs += ms;
  await page.clock.fastForward(ms);
  await answered(page, host);
}

// One press of a zoom button, up to where the loop has asked for all it may ask
// for now. A zoom asks when it starts; the rest of the loop follows a quarter of
// a second after the map has arrived, which takes a quarter as well (radar.js).
async function zoom(page: Page, way: "in" | "out", asked: () => number) {
  await page.locator(`#radar-map .leaflet-control-zoom-${way}`).click();
  await still(async () => { await drawn(page); return asked(); }, 300);
}

async function openRadar(page: Page) {
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await expect(page.locator("#radar-time")).toHaveAttribute("data-provider", "rainviewer");
}

test("the notice of failing tiles stays inside the page on a phone and inside its card on a wide screen", async ({ page }) => {
  test.setTimeout(60_000);
  const host = await radarTileHost(page);
  host.refuseOnly = /\/frame-[0-4]\//;
  for (const width of [320, 390, 1440]) {
    await page.setViewportSize({ width, height: 844 });
    await openRadar(page);
    const line = page.locator("#radar-time");
    await expect(line).toContainText("some radar tiles did not load, trying again", { timeout: 30_000 });
    const fit = await page.evaluate(() => {
      const row = document.querySelector(".radar-controls")!.getBoundingClientRect();
      const leaves = (id: string) => {
        const box = document.getElementById(id)!.getBoundingClientRect();
        return box.left < row.left - 0.5 || box.right > row.right + 0.5;
      };
      return {
        pageWider: document.documentElement.scrollWidth > window.innerWidth,
        lineLeavesRow: leaves("radar-time"),
        attributionLeavesRow: leaves("radar-attributions"),
      };
    });
    expect(fit, `at ${width}px`).toEqual({ pageWider: false, lineLeavesRow: false, attributionLeavesRow: false });
  }
});

for (const width of [1440, 390]) {
  test(`the block under the map does not move when the time line gets its first text, at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 844 });
    await radarTileHost(page);
    // The frame list waits here; the answer itself is the tile host's.
    let release = () => {};
    const held = new Promise<void>(resolve => { release = resolve; });
    await page.route("https://api.rainviewer.com/public/weather-maps.json", async route => {
      await held;
      await route.fallback();
    });
    const asked = page.waitForRequest("https://api.rainviewer.com/public/weather-maps.json");
    await page.goto("/", { waitUntil: "domcontentloaded" });
    await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
    await page.evaluate(() => document.fonts.ready);
    await expect(page.locator("#radar-map")).toHaveClass(/leaflet-container/);
    await asked;
    const heights = () => page.evaluate(() => ({
      block: document.querySelector<HTMLElement>(".radar-controls")!.offsetHeight,
      page: document.documentElement.scrollHeight,
    }));
    // The rest of the page is in: the height has held still for a second.
    let last = -1;
    await expect.poll(async () => {
      const now = (await heights()).page;
      const still = now === last;
      last = now;
      return still;
    }, { intervals: [1000] }).toBe(true);
    const line = page.locator("#radar-time");
    await expect(line).toHaveText("");
    const before = await heights();
    release();
    await expect(line).not.toHaveText("");
    expect(await heights()).toEqual(before);
  });
}

test("a late answer about the install leaves the map as it was set up", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await radarTileHost(page);
  // The map is usually there first. Its page must not be drawn again when the
  // answer only confirms the place: the map would lose what Leaflet set up on
  // it, lie over the controls below, and not move under a finger.
  let release = () => {};
  const held = new Promise<void>(resolve => { release = resolve; });
  await page.route("**/api/v1/info", async route => { await held; await route.continue(); });
  await openRadar(page);
  const map = page.locator("#radar-map");
  await expect(map).toHaveClass(/leaflet-container/);
  // The page writes on <html> what the answer says, also when it says the same.
  await page.evaluate(() => {
    const told = new Promise<void>(done => new MutationObserver(() => done())
      .observe(document.documentElement, { attributeFilter: ["data-demo"] }));
    Object.assign(window, { __told: told });
  });
  release();
  await page.evaluate(() => (window as unknown as { __told: Promise<void> }).__told);
  await drawn(page);
  await expect(map).toHaveClass(/leaflet-container/);
  await expect(map).toHaveCSS("touch-action", "none");
  await page.locator("#radar-play").click({ timeout: 5_000 });
  await expect(page.locator("#radar-play")).toHaveText("\u25b6 play");
});

test("zooming out and straight back keeps the radar loop", async ({ page }) => {
  test.setTimeout(90_000);
  // A phone-size map needs only a few tiles a frame, so every frame stays
  // on the map through a zoom: the case where a cancelled zoom shows.
  await page.setViewportSize({ width: 390, height: 844 });
  const host = await radarTileHost(page);
  host.delayMs = 900;
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  await expect(ready).toHaveCount(13, { timeout: 30_000 });
  // The second zoom cancels the tiles the first one asked for before they
  // arrive, and needs none of its own: no frame may wait for them.
  const at = (await page.locator("#radar-map .radar-frame img.leaflet-tile").first().getAttribute("src"))!;
  const outer = `/512/${Number(at.match(/\/512\/(\d+)\//)![1]) - 1}/`;
  const wentOut = page.waitForRequest(request => request.url().includes(outer));
  await page.evaluate(() => {
    const out = document.querySelector<HTMLElement>("#radar-map .leaflet-control-zoom-out");
    const back = document.querySelector<HTMLElement>("#radar-map .leaflet-control-zoom-in");
    out?.click();
    window.setTimeout(() => back?.click(), 400);
  });
  await wentOut;
  await expect(page.locator(`#radar-map .radar-frame img.leaflet-tile[src*="${outer}"]`)).toHaveCount(0);
  await answered(page, host);
  await expect(ready).toHaveCount(13, { timeout: 15_000 });
  await expect(page.locator("#radar-time")).not.toContainText("did not load");
  expect(host.refused, "nothing was refused").toBe(0);
});

test("a refused radar frame is drawn again once the source recovers", async ({ page }) => {
  test.setTimeout(90_000);
  const pageErrors: string[] = [];
  page.on("pageerror", error => pageErrors.push(error.message));
  const host = await radarTileHost(page);
  host.refuseAll = true;
  await openRadar(page);
  const time = page.locator("#radar-time");
  await expect(time).toContainText("some radar tiles did not load, trying again", { timeout: 10_000 });
  // The source answers again, and a pan during the pause uncovers new
  // tiles (the drag is wider than one tile). Those load; the refused ones
  // must still be asked for again.
  host.refuseAll = false;
  const paneAt = () => page.evaluate(() => {
    const pane = document.querySelector<HTMLElement>("#radar-map .leaflet-map-pane");
    return pane ? new DOMMatrixReadOnly(getComputedStyle(pane).transform).m41 : 0;
  });
  const before = await paneAt();
  const box = (await page.locator("#radar-map").boundingBox())!;
  // The map can be taller than the window: drag near its top, three times.
  const dragY = box.y + Math.min(220, box.height / 2);
  for (let drag = 0; drag < 3; drag += 1) {
    await page.mouse.move(box.x + box.width * 0.85, dragY);
    await page.mouse.down();
    await page.mouse.move(box.x + box.width * 0.15, dragY, { steps: 10 });
    await page.mouse.up();
  }
  expect(Math.abs((await paneAt()) - before), "the drags moved the map by more than one tile").toBeGreaterThan(512);
  await expect(time).not.toContainText("did not load", { timeout: 40_000 });
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 20_000 });
  const frames = await page.evaluate(() => {
    const tiles = Array.from(document.querySelectorAll<HTMLImageElement>("#radar-map .radar-frame img.leaflet-tile"));
    return {
      drawn: tiles.filter(tile => tile.src.startsWith("https://tilecache.rainviewer.com/") && tile.complete && tile.naturalWidth > 1).length,
      blank: tiles.filter(tile => tile.src.startsWith("data:image/png")).length,
    };
  });
  expect(frames.blank, "no radar frame keeps a blank stand-in tile").toBe(0);
  expect(frames.drawn, "the radar frames are drawn").toBeGreaterThan(0);
  expect(pageErrors, "no uncaught error while frames failed and came back").toEqual([]);
});

test("one refused radar frame leaves the rest of the loop alone", async ({ page }) => {
  test.setTimeout(90_000);
  const pageErrors: string[] = [];
  page.on("pageerror", error => pageErrors.push(error.message));
  const host = await radarTileHost(page);
  host.refuseOnly = /\/frame-3\//;
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  await expect(page.locator("#radar-time")).toContainText("some radar tiles did not load, trying again", { timeout: 30_000 });
  expect(pageErrors, "no uncaught error when one frame is refused").toEqual([]);
  host.refuseOnly = null;
  await expect(ready).toHaveCount(13, { timeout: 60_000 });
  await expect(page.locator("#radar-time")).not.toContainText("did not load");
  expect(pageErrors, "no uncaught error once the frame came back").toEqual([]);
});

test("a tile that never loads leaves a gap, not a stalled loop", async ({ page }) => {
  test.setTimeout(90_000);
  const pageErrors: string[] = [];
  page.on("pageerror", error => pageErrors.push(error.message));
  const host = await radarTileHost(page);
  host.refuseFirstTiles = 1;
  await openRadar(page);
  const time = page.locator("#radar-time");
  // One tile position fails in every frame, for good. The loop still
  // arrives, with that hole, and the line under the map says so.
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 60_000 });
  await expect(time).toContainText("some radar tiles did not load");
  const firstLabel = (await time.textContent()) ?? "";
  await expect.poll(async () => (await time.textContent()) ?? "", {
    message: "the loop plays with the gap",
    timeout: 20_000,
    intervals: [250],
  }).not.toBe(firstLabel);
  expect(pageErrors, "no uncaught error").toEqual([]);
});

test("a frame the source no longer has does not hold back the others", async ({ page }) => {
  test.setTimeout(90_000);
  const host = await radarTileHost(page);
  host.refuseOnly = /\/frame-3\//;
  await openRadar(page);
  // Frame 3 fails every time. It is tried a second time right after the
  // first pause of the whole loop (12 seconds), and from then on it waits
  // on a retry time of its own: the other twelve arrive without a second
  // pause. Pausing the loop for it each time would take over a minute.
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(12, { timeout: 25_000 });
  await expect(page.locator("#radar-time")).toContainText("some radar tiles did not load, trying again");
});

test("a frame the source no longer has keeps to its own retry time", async ({ page }) => {
  test.setTimeout(90_000);
  // The page's clock is moved ahead by hand, so its long waits take no time.
  await installClock(page);
  let frame3 = 0;
  page.on("request", request => { if (request.url().includes("/v2/radar/frame-3/")) frame3 += 1; });
  const host = await radarTileHost(page);
  host.refuseOnly = /\/frame-3\//;
  await openRadar(page);
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(12, { timeout: 25_000 });
  // Frame 3 has failed twice by now and waits 30 seconds, then 60, then
  // 120 for a try of its own. Step over the first two waits.
  for (const wait of [31_000, 61_000]) {
    const before = frame3;
    await stepClock(page, host, wait);
    await expect.poll(() => frame3, { message: "frame 3 is tried again when its wait is over" }).toBeGreaterThan(before);
    await answered(page, host);
  }
  // Every other frame is in, so nothing draws beside frame 3 any more.
  // It still fails alone: the next try is 120 seconds away, and the loop
  // is not paused for it. A loop-wide pause would try it again after 12
  // seconds, and again 24 seconds later.
  const tries = frame3;
  for (const wait of [13_000, 25_000]) await stepClock(page, host, wait);
  expect(frame3, "frame 3 is not tried again before its own retry time").toBe(tries);
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(12);
});

test("frames that play with a gap show that the source answers, so a dead frame beside them fails alone", async ({ page }) => {
  test.setTimeout(120_000);
  await installClock(page);
  // A phone-size map: few tiles, so the stand-in's own limits, which count
  // in real time, stay out of it.
  await page.setViewportSize({ width: 390, height: 844 });
  const host = await radarTileHost(page);
  // One tile position fails in every frame, so no frame ever draws whole, and
  // of frame 3 nothing comes at all.
  host.refuseFirstTiles = 1;
  host.refuseOnly = /\/frame-3\//;
  let position = "";
  let draws = 0;
  page.on("request", request => {
    const at = request.url().match(/\/frame-3(\/512\/.*)$/)?.[1];
    if (!at) return;
    position ||= at;
    if (at === position) draws += 1;
  });
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  for (let step = 0; step < 20 && (await ready.count()) < 12; step += 1) await stepClock(page, host);
  await expect(ready).toHaveCount(12);
  // The next quarter of an hour. Failing alone, frame 3 is tried after 30
  // seconds, then 60, 120, 240 and 300, wherever it stood when the count
  // began. Taken for a source that is down, it would stop the whole loop for
  // a minute at most each time and be tried three times as often.
  const before = draws;
  for (let step = 0; step < 70; step += 1) await stepClock(page, host);
  expect(draws, "frame 3 is tried").toBeGreaterThan(before);
  expect(draws - before, "how often frame 3 was tried").toBeLessThanOrEqual(8);
});

test("a loop that came in with a gap waits out the shortest pause when the source refuses it", async ({ page }) => {
  test.setTimeout(120_000);
  await installClock(page);
  // A phone-size map: a zoom fits the request budget, so every frame stays on
  // the map and asks for its new tiles itself.
  await page.setViewportSize({ width: 390, height: 844 });
  const host = await radarTileHost(page);
  host.refuseFirstTiles = 1;
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  for (let step = 0; step < 20 && (await ready.count()) < 13; step += 1) await stepClock(page, host);
  await expect(ready).toHaveCount(13);
  // The frames are drawn again to see whether their gap has filled. They play
  // on with it, and with that the pauses of the first minute are forgotten.
  for (let step = 0; step < 3; step += 1) await stepClock(page, host);
  host.refuseAll = true;
  await page.locator("#radar-map .leaflet-control-zoom-out").click();
  await expect(ready).toHaveCount(0);
  // Every frame has had its refusal once nothing more is asked for.
  const total = () => host.served + host.refused;
  let asked = -1;
  await expect.poll(() => {
    const quiet = host.open === 0 && total() === asked;
    asked = total();
    return quiet;
  }, { intervals: [700] }).toBe(true);
  // The page's clock also runs by itself, so this looks only a moment: the
  // second pause in a row would end after 24 seconds.
  await page.clock.fastForward(13_000);
  await expect.poll(total, { message: "the loop is asked for again after 12 seconds", timeout: 4_000 }).toBeGreaterThan(asked);
});

test("a refusal of everything after a zoom is one shared pause, not thirteen frames failing alone", async ({ page }) => {
  test.setTimeout(90_000);
  await installClock(page);
  // A phone-size map: a zoom fits the request budget, so every frame
  // stays on the map and asks for its new tiles itself.
  await page.setViewportSize({ width: 390, height: 844 });
  const host = await radarTileHost(page);
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  await expect(ready).toHaveCount(13, { timeout: 30_000 });
  host.refuseAll = true;
  await page.locator("#radar-map .leaflet-control-zoom-out").click();
  await expect(ready).toHaveCount(0);
  await answered(page, host);
  // The source refuses everything for about two minutes. The frames
  // fail together, so they share the pauses of the whole loop (12, 24,
  // 48, then 60 seconds). None of them is failing alone, which would
  // send each off on a wait of its own of up to five minutes.
  for (const wait of [13_000, 31_000, 61_000]) await stepClock(page, host, wait);
  host.refuseAll = false;
  // The source is back. The longest shared pause is 60 seconds, so the
  // loop is whole again a little after that.
  for (let step = 0; step < 6 && (await ready.count()) < 13; step += 1) await stepClock(page, host);
  await expect(ready).toHaveCount(13);
  await expect(page.locator("#radar-time")).not.toContainText("did not load");
});

test("a gap in the frame on screen is tried again while the loop is paused", async ({ page }) => {
  test.setTimeout(120_000);
  await installClock(page);
  const host = await radarTileHost(page);
  host.refuseFirstTiles = 1;
  await openRadar(page);
  const time = page.locator("#radar-time");
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 60_000 });
  await expect(time).toContainText("some radar tiles did not load");
  // The viewer stops the loop on a frame with a hole, and the source
  // gets the missing tile back.
  await page.locator("#radar-play").click();
  host.refuseFirstTiles = 0;
  host.deadTiles.length = 0;
  // A frame with a hole is drawn again 30 seconds after it was accepted.
  // With the loop stopped, that includes the frame on screen: the holes
  // fill and the notice goes.
  await page.clock.fastForward(31_000);
  await expect(time).not.toContainText("did not load", { timeout: 20_000 });
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(13);
});

test("a tile that never answers leaves a gap, not a stalled loop", async ({ page }) => {
  test.setTimeout(120_000);
  await installClock(page);
  const host = await radarTileHost(page);
  host.refuseFirstTiles = 1;
  host.hang = true;
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  // One tile position gets no answer in any frame. A frame gives such a
  // tile 15 seconds, then counts it as failed where it is. Each step
  // here lets the frames in flight run into that limit.
  let most = 0;
  for (let step = 0; step < 14 && most < 9; step += 1) {
    await stepClock(page, host, 16_000);
    most = Math.max(most, await ready.count());
  }
  // Not all thirteen at once: a frame with a hole is drawn again from
  // time to time to see whether the hole has filled, and with a tile
  // that never answers each of those draws takes its 15 seconds.
  expect(most, "most of the loop plays, with the hole").toBeGreaterThanOrEqual(9);
  await expect(page.locator("#radar-time")).toContainText("some radar tiles did not load");
});

test("a run of frames the source no longer has does not block the ones behind it", async ({ page }) => {
  test.setTimeout(90_000);
  // The page's clock is moved ahead by hand, so the pauses take no time.
  await installClock(page);
  const host = await radarTileHost(page);
  host.refuseOnly = /\/frame-[0-4]\//;
  await openRadar(page);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  // The five oldest frames fail every time. Frames not yet tried load
  // before failed ones are tried again, so the eight behind them arrive.
  // Up to three pauses of the whole loop run first (12, 24 and 48
  // seconds); each step here is a little longer than the first of them.
  for (let step = 0; step < 14 && (await ready.count()) < 8; step += 1) await stepClock(page, host);
  await expect(ready).toHaveCount(8);
  await expect(page.locator("#radar-time")).toContainText("some radar tiles did not load, trying again");
});

test("two tiles that never load on a small map still leave a playing loop", async ({ page }) => {
  test.setTimeout(90_000);
  await page.setViewportSize({ width: 390, height: 844 });
  const host = await radarTileHost(page);
  host.refuseFirstTiles = 2;
  await openRadar(page);
  const time = page.locator("#radar-time");
  // A phone-size map has only a few tiles a frame. With two of them gone
  // for good, the frames still arrive, with those holes.
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 60_000 });
  await expect(time).toContainText("some radar tiles did not load");
  expect(host.deadTiles.length, "two tile positions were refused throughout").toBe(2);
  const firstLabel = (await time.textContent()) ?? "";
  await expect.poll(async () => (await time.textContent()) ?? "", {
    message: "the loop plays with the gaps",
    timeout: 20_000,
    intervals: [250],
  }).not.toBe(firstLabel);
});

test("coming back to the page during a retry pause says why the radar is empty", async ({ page }) => {
  test.setTimeout(120_000);
  const host = await radarTileHost(page);
  host.refuseAll = true;
  await openRadar(page);
  const time = page.locator("#radar-time");
  await expect(time).toContainText("some radar tiles did not load, trying again", { timeout: 10_000 });
  // A second refusal, after the first pause of 12 seconds: the pause that
  // follows is a long one.
  await answered(page, host);
  const first = host.refused;
  await expect.poll(() => host.refused, { message: "the loop is asked for again", timeout: 20_000 }).toBeGreaterThan(first);
  await answered(page, host);
  await page.locator(".sidebar a[href='/irrigation']").first().click();
  await expect(page).toHaveURL(/\/irrigation$/);
  host.refuseAll = false;
  await page.locator(".sidebar a[href='/']:not(.sidebar-brand)").first().click();
  await expect(time).toHaveAttribute("data-provider", "rainviewer");
  // The new map waits out the pause it inherited, and says so meanwhile.
  await expect(time).toContainText("some radar tiles did not load, trying again", { timeout: 3_000 });
  await expect(page.locator(".radar-timeline .radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 60_000 });
  await expect(time).not.toContainText("did not load");
});

test("the notice about failed tiles stays while they are tried again", async ({ page }) => {
  test.setTimeout(60_000);
  // One tile is refused twice, and the second answer waits until the other
  // frames of the loop are in.
  let dead = "";
  let asked = 0;
  let answer = () => {};
  const others = new Promise<void>(resolve => { answer = resolve; });
  await localRadar(page, { past: () => [35, 25, 15, 5] });
  await page.route(`**${LOCAL}/tiles/**`, async route => {
    dead ||= route.request().url();
    if (route.request().url() !== dead) return route.fallback();
    if (++asked === 2) await others;
    await route.fulfill({ status: 404, json: { error: "no tile" } });
  });
  await openRadar(page);
  const notice = "some radar tiles did not load, trying again";
  await expect(page.locator("#radar-time")).toContainText(notice, { timeout: 15_000 });
  await page.evaluate(() => {
    const line = document.getElementById("radar-time")!;
    const said: string[] = (window as any).said = [];
    new MutationObserver(() => said.push(line.textContent!)).observe(line, { childList: true, characterData: true, subtree: true });
  });
  // After the pause: the tile is asked for again, and the others load beside it.
  await expect.poll(() => asked, { timeout: 20_000 }).toBe(2);
  const ready = page.locator(".radar-timeline .radar-timeline__seg.is-ready");
  await expect(ready).toHaveCount(3, { timeout: 15_000 });
  answer();
  await expect(ready, "it plays with the hole").toHaveCount(4, { timeout: 15_000 });
  const said = await page.evaluate(() => (window as any).said as string[]);
  expect(said.length).toBeGreaterThan(0);
  expect(said.filter(text => !text.includes(notice))).toEqual([]);
});

test("switching the radar layer off takes the retry notice with it, and on brings it back", async ({ page }) => {
  test.setTimeout(60_000);
  const host = await radarTileHost(page);
  host.refuseAll = true;
  await openRadar(page);
  const time = page.locator("#radar-time");
  await expect(time).toContainText("some radar tiles did not load, trying again", { timeout: 10_000 });
  await page.locator(".radar-layers-btn").click();
  const radarSwitch = page.locator("#radar-layers-drawer").getByRole("switch", { name: "Radar + nowcast" });
  await expect(radarSwitch).toHaveAttribute("aria-checked", "true");
  await radarSwitch.click();
  await expect(radarSwitch).toHaveAttribute("aria-checked", "false");
  await expect(time).not.toContainText("did not load", { timeout: 3_000 });
  // Switched on again while the pause still runs: nothing can be shown
  // yet, and the line says why.
  await radarSwitch.click();
  await expect(radarSwitch).toHaveAttribute("aria-checked", "true");
  await expect(time).toContainText("some radar tiles did not load, trying again", { timeout: 3_000 });
});

test("the request budget survives leaving the page and coming back", async ({ page }) => {
  test.setTimeout(60_000);
  await page.setViewportSize({ width: 1920, height: 1080 });
  const host = await radarTileHost(page);
  await openRadar(page);
  const asked = () => host.served + host.refused;
  for (let step = 0; step < 3; step += 1) await zoom(page, "out", asked);
  // A route change builds a new map. The provider still counts what the
  // old one asked for, so the new one must count it too.
  await page.locator(".sidebar a[href='/irrigation']").first().click();
  await expect(page).toHaveURL(/\/irrigation$/);
  await page.locator(".sidebar a[href='/']:not(.sidebar-brand)").first().click();
  await expect(page.locator("#radar-time")).toHaveAttribute("data-provider", "rainviewer");
  for (let step = 0; step < 2; step += 1) await zoom(page, "in", asked);
  expect(host.refused, `the tile host refused ${host.refused} of ${host.served + host.refused} requests`).toBe(0);
});

// The model has no value for some points of the 8 x 8 grid. `grid` holds
// the value of every point, null where there is none.
const gridOf = (fill: number, missing: (column: number, row: number) => boolean, instead: number | null) =>
  Array.from({ length: 64 }, (_, i) => (missing(i % 8, Math.floor(i / 8)) ? instead : fill));
const middleBlock = (column: number, row: number) => column >= 2 && column <= 5 && row >= 2 && row <= 5;
const FORECAST_GAP = "the forecast has no data for part of this view";
const WIND_GAP = "the wind has no data for part of this view";

// Opens the map with one empty radar frame, a gray base map and nothing
// else that draws, then switches one layer on.
async function openWithLayer(page: Page, layer: string) {
  test.setTimeout(60_000);
  const tile = (base64: string) => ({ contentType: "image/png", body: Buffer.from(base64, "base64") });
  const clear = tile("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAC0lEQVR42mNgQAcAABIAAeRVjecAAAAASUVORK5CYII=");
  const gray = tile("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR42mPwWvx/AQgzwBgAWQYKMdOpsacAAAAASUVORK5CYII=");
  await page.route("https://api.librewxr.net/**", route => route.fulfill({ status: 403, body: "Denied" }));
  await page.route("https://api.rainviewer.com/public/weather-maps.json", route => route.fulfill({ json: {
    host: "https://tilecache.rainviewer.com", radar: { past: [{ time: Math.floor(Date.now() / 1000), path: "/v2/radar/empty" }], nowcast: [] },
  } }));
  for (const host of ["tilecache.rainviewer.com", "mesonet.agron.iastate.edu", "nowcoast.noaa.gov"]) {
    await page.route(`https://${host}/**`, route => route.fulfill(clear));
  }
  await page.route("https://tile.openstreetmap.org/**", route => route.fulfill(gray));
  await page.route("https://api.weather.gov/**", route => route.fulfill({ json: { type: "FeatureCollection", features: [] } }));
  await openRadar(page);
  await toggleLayer(page, layer);
}

async function toggleLayer(page: Page, layer: string) {
  await page.locator(".radar-layers-btn").click();
  const drawer = page.locator("#radar-layers-drawer");
  const toggle = drawer.getByRole("switch", { name: layer, exact: true });
  const before = await toggle.getAttribute("aria-checked");
  await toggle.click();
  await expect(toggle).not.toHaveAttribute("aria-checked", before!);
  await page.keyboard.press("Escape");
  await expect(drawer).toBeHidden();
}

// Shows the forecast for the given grid and stops the loop on one of its frames.
async function openForecast(page: Page, values: (number | null)[]) {
  await page.route("**/api/v1/radar/precip?**", route => {
    const [west, south, east, north] = new URL(route.request().url()).searchParams.get("bbox")!.split(",").map(Number);
    const now = Math.floor(Date.now() / 1000);
    return route.fulfill({ json: {
      bounds: { north, south, west, east }, rows: 8, cols: 8, interval_min: 15, max_mm: 10,
      frames: Array.from({ length: 8 }, (_, i) => ({ time: now + (i + 1) * 900, lead_min: (i + 1) * 15, values })),
    } });
  });
  await openWithLayer(page, "Forecast");
  const time = page.locator("#radar-time");
  await expect(time).toContainText("m forecast)");
  await page.locator("#radar-play").click();
  await expect(page.locator("#radar-play")).toContainText("play");
  await expect(time).toContainText("m forecast)");
}

// Whether the map carries the red of heavy forecast rain at each of the
// given places, in grid steps from the north-west corner (0 to 7).
async function heavyRainAt(page: Page, places: number[][]): Promise<boolean[]> {
  const picture = await page.locator("#radar-map").screenshot();
  return page.evaluate(async ({ base64, places }) => {
    const image = new Image();
    image.src = "data:image/png;base64," + base64;
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    const context = canvas.getContext("2d")!;
    context.drawImage(image, 0, 0);
    return places.map(([column, row]) => {
      const [red, green, blue] = context.getImageData(
        Math.round(canvas.width * column / 7), Math.round(canvas.height * row / 7), 1, 1,
      ).data;
      return red - green > 60 && red - blue > 60;
    });
  }, { base64: picture.toString("base64"), places });
}

const insideBlock = [[2.3, 2.3], [4.7, 2.3], [2.3, 4.7], [4.7, 4.7], [2.6, 3.5], [4.4, 3.5]];
const aroundBlock = [[1.8, 3], [1.8, 4], [5.2, 3], [5.2, 4], [3, 1.8], [4, 1.8], [3, 5.2], [4, 5.2]];

test("one forecast point without a value does not thin the rain around it", async ({ page }) => {
  await openForecast(page, gridOf(10, (column, row) => column === 3 && row === 3, null));
  await expect.poll(() => heavyRainAt(page, [[3, 3], [2.8, 3], [3.2, 3], [3, 2.8], [3, 3.2], [1.5, 1.5]]), {
    message: "rain is painted at the missing point and around it",
  }).toEqual(Array(6).fill(true));
  await expect(page.locator("#radar-time")).toContainText(FORECAST_GAP);
});

test("a block of forecast points without a value is a gap with a notice", async ({ page }) => {
  await openForecast(page, gridOf(10, middleBlock, null));
  await expect.poll(() => heavyRainAt(page, aroundBlock), { message: "the rain around the gap is painted in full" })
    .toEqual(aroundBlock.map(() => true));
  expect(await heavyRainAt(page, insideBlock), "the gap is clear").toEqual(insideBlock.map(() => false));
  const time = page.locator("#radar-time");
  await expect(time).toContainText(FORECAST_GAP);
  await page.locator("section.radar-panel").screenshot({ path: test.info().outputPath("forecast-gap.png") });
  await toggleLayer(page, "Forecast");
  await expect(time).not.toContainText(FORECAST_GAP);
});

test("a dry block in the forecast is clear and carries no notice", async ({ page }) => {
  await openForecast(page, gridOf(10, middleBlock, 0));
  await expect.poll(() => heavyRainAt(page, [[1, 1], [6, 1], [1, 6], [1, 3.5]]), { message: "the rain is painted" })
    .toEqual(Array(4).fill(true));
  expect(await heavyRainAt(page, insideBlock), "the dry block is clear").toEqual(insideBlock.map(() => false));
  await expect(page.locator("#radar-time")).not.toContainText("no data");
});

test("wind points without a value are a gap with a notice", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", error => errors.push(String(error)));
  page.on("console", message => {
    const text = message.text();
    if (text.includes("Windy Error") || (message.type() === "error" && !text.startsWith("Failed to load resource"))) errors.push(text);
  });
  await page.route("**/api/v1/radar/windgrid?**", route => {
    const [west, south, east, north] = new URL(route.request().url()).searchParams.get("bbox")!.split(",").map(Number);
    const record = (parameterNumber: number, data: (number | null)[]) => ({
      header: {
        parameterCategory: 2, parameterNumber, nx: 8, ny: 8, lo1: west, la1: north, lo2: east, la2: south,
        dx: (east - west) / 7, dy: (north - south) / 7, refTime: new Date().toISOString(), forecastTime: 0,
      },
      data,
    });
    return route.fulfill({ json: [record(2, gridOf(10, middleBlock, null)), record(3, gridOf(0, middleBlock, null))] });
  });
  await openWithLayer(page, "Wind");
  const time = page.locator("#radar-time");
  await expect(time).toContainText(WIND_GAP);
  // The share of drawn pixels in a part of the particle canvas, given in
  // grid steps. The cells beside the block have a corner without a value.
  const drawn = (left: number, right: number, top: number, bottom: number) => page.locator("canvas.velocity-overlay").evaluate(
    (element, [left, right, top, bottom]) => {
      const canvas = element as HTMLCanvasElement;
      const x = canvas.width / 7, y = canvas.height / 7;
      const { data } = canvas.getContext("2d")!.getImageData(left * x, top * y, (right - left) * x, (bottom - top) * y);
      let count = 0;
      for (let i = 3; i < data.length; i += 4) if (data[i] > 0) count++;
      return count / (data.length / 4);
    }, [left, right, top, bottom]);
  await expect.poll(() => drawn(0, 7, 0, 0.9), { message: "particles flow where there is wind" }).toBeGreaterThan(0.02);
  expect(await drawn(1.3, 5.7, 1.3, 5.7), "no particle is drawn in the gap").toBe(0);
  await toggleLayer(page, "Wind");
  await expect(time).not.toContainText(WIND_GAP);
  expect(errors).toEqual([]);
});

// ---- Tiles kept on the server ---------------------------------------------
//
// The browser suite runs against the demo, which keeps no tiles. These tests
// hand the page the attribute an ordinary install renders (and the tag in the
// head from which a map built after a navigation takes it) and answer the two
// local routes themselves.
const LOCAL = "/api/v1/radar";
type LocalRadar = { lists: string[]; tiles: string[]; provider: string[] };
async function localRadar(page: Page, answer: {
  // The ages of the observed and the forecast frames in minutes, oldest first.
  past?: () => number[];
  nowcast?: () => number[];
  list?: (id: string) => { status: number; host?: string; headers?: Record<string, string> };
  tile?: (url: string, nth: number) => { status: number; headers?: Record<string, string> };
  prefix?: string;
} = {}): Promise<LocalRadar> {
  const prefix = answer.prefix ?? LOCAL;
  const seen: LocalRadar = { lists: [], tiles: [], provider: [] };
  const png = (base64: string) => ({ contentType: "image/png", body: Buffer.from(base64, "base64") });
  const magenta = png("iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAAY0lEQVR42u3QAQEAMAgDoN3+nfceChF4TZvDJscJECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgAABAgQIECBAgIANPlO4A33qz6MrAAAAAElFTkSuQmCC");
  const gray = png("iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAAZElEQVR42u3QAQEAMAgDIH3yNdceFyLQSaYOe3WcAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAj4wQKzVAL/SdKFhgAAAABJRU5ErkJggg==");
  const clear = png("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAC0lEQVR42mNgQAcAABIAAeRVjecAAAAASUVORK5CYII=");
  const frames = (ages: number[], name: string) => ages.map((age, i) => ({ time: Math.floor(Date.now() / 1000) - age * 60, path: `/v2/radar/${name}-${i}` }));
  const radar = () => ({
    past: frames(answer.past?.() ?? Array.from({ length: 13 }, (_, i) => (12 - i) * 10), "frame"),
    nowcast: frames(answer.nowcast?.() ?? [], "forecast"),
  });
  // LibreWXR is down everywhere: the loop is RainViewer's.
  await page.route("https://api.librewxr.net/**", route => { seen.provider.push(route.request().url()); return route.fulfill({ status: 403, body: "Denied" }); });
  await page.route("https://api.rainviewer.com/**", route => { seen.provider.push(route.request().url()); return route.fulfill({ json: { host: "https://tilecache.rainviewer.com", radar: radar() } }); });
  await page.route("https://tilecache.rainviewer.com/**", route => { seen.provider.push(route.request().url()); return route.fulfill(magenta); });
  await page.route("https://tile.openstreetmap.org/**", route => route.fulfill(gray));
  await page.route("https://mesonet.agron.iastate.edu/**", route => route.fulfill(clear));
  await page.route("https://nowcoast.noaa.gov/**", route => route.fulfill(clear));
  await page.route(`**${prefix}/frames/*`, route => {
    const id = route.request().url().split("/").pop()!;
    seen.lists.push(id);
    const { status, host, headers } = answer.list?.(id) ?? { status: id === "rainviewer" ? 200 : 502 };
    if (status !== 200) return route.fulfill({ status, headers, json: { error: "unavailable" } });
    return route.fulfill({ headers, json: { host: host ?? `${prefix}/tiles/${id}`, radar: radar() } });
  });
  await page.route(`**${prefix}/tiles/**`, async route => {
    const url = route.request().url();
    seen.tiles.push(url);
    const { status, headers } = answer.tile?.(url, seen.tiles.length) ?? { status: 200 };
    try {
      if (status === 200) await route.fulfill({ ...magenta, headers: { "x-localsky-tile": "hit", ...headers } });
      else await route.fulfill({ status, headers, json: { error: "no tile" } });
    } catch { /* The page gave this tile up. */ }
  });
  // As the page is parsed, before any script of the app runs. Later the app
  // builds the map itself, from the tag alone.
  await page.addInitScript(prefix => {
    new MutationObserver(() => {
      if (document.readyState !== "loading") return;
      if (document.head && !document.querySelector("meta[name='localsky-radar-tiles']")) {
        const meta = document.createElement("meta");
        meta.name = "localsky-radar-tiles";
        meta.content = prefix;
        document.head.prepend(meta);
      }
      const map = document.getElementById("radar-map");
      if (map && !map.dataset.radarTiles) map.dataset.radarTiles = prefix;
    }).observe(document, { childList: true, subtree: true });
  }, prefix);
  return seen;
}

// The rain covers the map: the picture, not the page structure.
async function expectRain(page: Page) {
  const map = page.locator("#radar-map");
  await expect.poll(async () => rainShare(page, await map.screenshot()), {
    message: "the radar color shows across the map", timeout: 20_000,
  }).toBeGreaterThan(0.8);
}

test("with tiles kept on the server the loop comes from it and no source is asked", async ({ page }) => {
  test.setTimeout(60_000);
  // LibreWXR answers here too, so nothing at all goes to a source.
  const seen = await localRadar(page, { list: () => ({ status: 200 }), prefix: "/api/hassio_ingress/abc/api/v1/radar" });
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  await expect(page.locator("#radar-time")).toHaveAttribute("data-provider", "librewxr");
  await expectRain(page);
  // The whole loop arrives, and a zoom asks here again.
  await expect(page.locator(".radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 20_000 });
  const before = seen.tiles.length;
  await page.locator("#radar-map .leaflet-control-zoom-out").click();
  await expect.poll(() => seen.tiles.length).toBeGreaterThan(before);
  await expect(page.locator(".radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 20_000 });
  await expectRain(page);
  expect(seen.provider, "no request goes to a source").toEqual([]);
  expect(seen.lists).toEqual(["librewxr"]);
  expect(seen.tiles.every(url => /\/api\/hassio_ingress\/abc\/api\/v1\/radar\/tiles\/librewxr\/v2\/radar\/frame-\d+\/512\/\d\/\d+\/\d+\/2\/1_1\.png$/.test(url))).toBe(true);
});

test("without the server's frame list the loop comes from the source, and nothing says so", async ({ page }) => {
  test.setTimeout(60_000);
  const seen = await localRadar(page, { list: () => ({ status: 500 }) });
  await openRadar(page);
  await expectRain(page);
  expect(seen.tiles).toEqual([]);
  expect(seen.provider.some(url => url.startsWith("https://tilecache.rainviewer.com/"))).toBe(true);
  await expect(page.locator("#radar-time")).not.toContainText("did not load");
});

for (const status of [401, 403]) {
  test(`a browser the server refuses with ${status} gets the loop from the source, and nothing says so`, async ({ page }) => {
    test.setTimeout(60_000);
    const seen = await localRadar(page, { list: () => ({ status }) });
    await openRadar(page);
    await expectRain(page);
    expect(seen.lists).toContain("rainviewer");
    expect(seen.tiles).toEqual([]);
    await expect(page.locator("#radar-time")).not.toContainText("did not load");
    await expect(page.locator("#radar-time")).not.toContainText("unavailable");
  });
}

test("the loop comes back to the server some minutes after its frame list failed", async ({ page }) => {
  test.setTimeout(60_000);
  await installClock(page);
  let broken = true;
  const seen = await localRadar(page, { list: id => ({ status: broken || id !== "rainviewer" ? 502 : 200 }) });
  await openRadar(page);
  await expect.poll(() => seen.provider.some(url => url.startsWith("https://tilecache.rainviewer.com/"))).toBe(true);
  const asked = () => seen.lists.filter(id => id === "rainviewer").length;
  expect(asked()).toBe(1);
  broken = false;
  // The map asks for a new list every five minutes. Until ten have passed it
  // leaves the server alone.
  await page.clock.fastForward("06:00");
  await expect.poll(() => seen.provider.filter(url => url.includes("api.rainviewer.com")).length).toBe(2);
  expect(asked()).toBe(1);
  expect(seen.tiles).toEqual([]);
  await page.clock.fastForward("05:00");
  await expect.poll(asked, { message: "the server is asked again" }).toBe(2);
  await expect.poll(() => seen.tiles.length, { message: "and the tiles come from it" }).toBeGreaterThan(0);
  const direct = seen.provider.filter(url => url.includes("tilecache")).length;
  await page.clock.runFor(5_000);
  await expect.poll(() => page.locator("#radar-map img.leaflet-tile[src^='blob:']").count()).toBeGreaterThan(0);
  expect(seen.provider.filter(url => url.includes("tilecache")).length, "no tile comes from the source any more").toBe(direct);
  await expect(page.locator("#radar-time")).not.toContainText("did not load");
});

test("a server that keeps no pictures any more sends an open map to the source at once", async ({ page }) => {
  test.setTimeout(60_000);
  // Its folder stops taking pictures after the third one.
  let off = false;
  const gone = { status: 404, headers: { "x-localsky-tile": "off" } };
  const seen = await localRadar(page, {
    list: id => (id !== "rainviewer" ? { status: 502 } : off ? gone : { status: 200 }),
    tile: (_url, nth) => { off = nth > 3; return off ? gone : { status: 200 }; },
  });
  await openRadar(page);
  await expect.poll(() => seen.provider.some(url => url.startsWith("https://tilecache.rainviewer.com/"))).toBe(true);
  await expectRain(page);
  await expect(page.locator("#radar-time")).not.toContainText("did not load");
  const local = seen.tiles.length;
  await expect(page.locator(".radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 20_000 });
  expect(seen.tiles.length, "the server is left alone").toBe(local);
});

// ---- How old the loop is ---------------------------------------------------

test("the newest frame is called now for twenty minutes and by its age after that", async ({ page }) => {
  await installClock(page);
  await localRadar(page, { past: () => [18] });
  await openRadar(page);
  const line = page.locator("#radar-time");
  await expect(line).toContainText("(now)");
  // The page stays open. No list is due in these three minutes.
  await page.clock.fastForward("03:00");
  await expect(line).toContainText("(21 min ago)");
  await page.clock.fastForward("40:00");
  await expect(line).toContainText("(1 h ago)");
  // The source answers. It has nothing newer, and nothing says it is down.
  await expect(line).toHaveText(/via RainViewer\.com$/);
});

for (const width of [1440, 390]) {
  test(`a source that stopped answering is named beside the age of its last picture, and nothing moves for it, at ${width}px`, async ({ page }) => {
    test.setTimeout(60_000);
    await installClock(page);
    await page.setViewportSize({ width, height: 900 });
    let silent = true;
    // A piece of the picture is missing as well: that notice has its reason
    // too, and there is room for one.
    let dead = "";
    await localRadar(page, {
      past: () => [silent ? 150 : 5],
      list: id => (id === "rainviewer" ? { status: 200, headers: silent ? { "x-localsky-source": "silent" } : {} } : { status: 502 }),
      tile: url => { dead ||= url; return { status: url === dead ? 404 : 200 }; },
    });
    let send = () => {};
    const held = new Promise<void>(resolve => { send = resolve; });
    await page.route(`**${LOCAL}/frames/*`, async route => { await held; await route.fallback(); });
    await page.goto("/", { waitUntil: "domcontentloaded" });
    await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
    await expect(page.locator("#radar-map")).toHaveClass(/leaflet-container/);
    await page.evaluate(() => document.fonts.ready);
    const line = page.locator("#radar-time");
    const height = () => page.locator(".radar-controls").evaluate((el: HTMLElement) => el.offsetHeight);
    await expect(line).toBeEmpty();
    const first = await height();
    send();
    await expect(line).toHaveText(/ \(2 h ago\) · via RainViewer\.com · the radar source is not answering$/);
    expect(await height(), "the line has its longest text").toBe(first);
    await page.locator(".radar-panel").screenshot({ path: test.info().outputPath(`radar-silent-${width}.png`) });
    // It answers again: the age goes, and the other notice has its place back.
    silent = false;
    await page.clock.fastForward("05:00");
    await expect(line).toHaveText(/ \(now\) · via RainViewer\.com · some radar tiles did not load, trying again$/);
    expect(await height()).toBe(first);
  });
}

test("a source that goes silent under an open map leaves the loop on it, with its age", async ({ page }) => {
  await installClock(page);
  await radarTileHost(page);
  let down = false;
  let asked = 0;
  await page.route("https://api.rainviewer.com/public/weather-maps.json", route => {
    asked += 1;
    if (down) return route.fulfill({ status: 503, body: "" });
    return route.fulfill({ json: { host: "https://tilecache.rainviewer.com", radar: {
      past: [{ time: Math.floor(Date.now() / 1000) - 600, path: "/v2/radar/frame-0" }], nowcast: [],
    } } });
  });
  await openRadar(page);
  const line = page.locator("#radar-time");
  await expect(line).toHaveText(/ \(now\) · via RainViewer\.com$/);
  down = true;
  // The next list does not come. The picture is a quarter of an hour old.
  const noted = page.waitForEvent("console", message => message.text().startsWith("Radar providers unavailable"));
  await page.clock.fastForward("05:00");
  await expect.poll(() => asked).toBe(2);
  await noted;
  await expect(line).toHaveText(/ \(now\) · via RainViewer\.com$/);
  await page.clock.fastForward("06:00");
  await expect(line).toHaveText(/ \(21 min ago\) · via RainViewer\.com · the radar source is not answering$/);
});

test("a forecast frame whose time is past is not called minutes ahead", async ({ page }) => {
  await localRadar(page, { past: () => [150], nowcast: () => [140] });
  await openRadar(page);
  await toggleLayer(page, "Forecast");
  await expect(page.locator("#radar-time")).toContainText("(forecast)");
});

test("a frame list that points elsewhere is not followed", async ({ page }) => {
  const seen = await localRadar(page, { list: () => ({ status: 200, host: "//evil.example/tiles" }) });
  await openRadar(page);
  await expect.poll(() => seen.provider.some(url => url.startsWith("https://tilecache.rainviewer.com/"))).toBe(true);
  expect(seen.tiles).toEqual([]);
});

test("three broken tiles in a row send the loop to the source, also after leaving the page", async ({ page }) => {
  test.setTimeout(60_000);
  const seen = await localRadar(page, { tile: () => ({ status: 502 }) });
  await openRadar(page);
  await expectRain(page);
  const local = seen.tiles.length;
  expect(local).toBeGreaterThanOrEqual(3);
  // The map is built again on the way back to the page: still the source.
  await page.locator(".sidebar a[href='/irrigation']").first().click();
  await expect(page.locator("#radar-map")).toHaveCount(0);
  await page.locator(".sidebar a[href='/']:not(.sidebar-brand)").first().click();
  await expect(page.locator("#radar-map")).toBeVisible();
  await expect.poll(() => page.locator("#radar-map img.leaflet-tile[src^='https://tilecache.rainviewer.com/']").count()).toBeGreaterThan(0);
  expect(seen.tiles.length).toBe(local);
});

test("a busy server pauses the loop for as long as it says and keeps it local", async ({ page }) => {
  test.setTimeout(60_000);
  await installClock(page);
  // Ten tiles, then the budget is spent for 30 seconds.
  let open = false;
  const seen = await localRadar(page, {
    tile: (_url, nth) => nth <= 10 || open
      ? { status: 200, headers: { "x-localsky-tile": "miss" } }
      : { status: 429, headers: { "retry-after": "30" } },
  });
  await openRadar(page);
  const line = page.locator("#radar-time");
  await expect(line).toContainText("some radar tiles did not load");
  const paused = seen.tiles.length;
  await page.clock.runFor(20_000);
  expect(seen.tiles.length, "nothing is asked during the pause").toBe(paused);
  open = true;
  await page.clock.runFor(12_000);
  await expect.poll(() => seen.tiles.length).toBeGreaterThan(paused);
  expect(seen.provider.filter(url => url.includes("tilecache"))).toEqual([]);
});

// A home near Sydney: RainViewer leads, and behind it stands the source this
// server draws from the Bureau's pictures.
async function australianHome(page: Page) {
  const animated = (id: string, label: string, url: string, attribution: string, attributionUrl: string) =>
    ({ id, label, kind: "rainviewer", coverage: id, coverageLabel: "", url, attribution, attributionUrl, crossfade: false });
  await page.addInitScript(providers => {
    new MutationObserver(() => {
      const map = document.getElementById("radar-map");
      if (document.readyState === "loading" && map) map.dataset.radarProviders = providers;
    }).observe(document, { childList: true, subtree: true });
  }, JSON.stringify([
    animated("rainviewer", "RainViewer (global composite)", "https://api.rainviewer.com/public/weather-maps.json",
      "Weather data by RainViewer", "https://www.rainviewer.com/"),
    animated("bom", "Bureau of Meteorology (Australia)", `${LOCAL}/frames/bom`, "Bureau of Meteorology", "https://www.bom.gov.au/"),
  ]));
}

async function expectBureau(page: Page) {
  const line = page.locator("#radar-time");
  await expect(line).toHaveAttribute("data-provider", "bom");
  await expect(line).toHaveText(/ \u00b7 via Bureau of Meteorology$/);
  await expectRain(page);
  await expect(page.locator("#radar-map .leaflet-control-attribution").getByRole("link", { name: "Bureau of Meteorology", exact: true }))
    .toHaveAttribute("href", "https://www.bom.gov.au/");
  await expect(page.locator(".radar-timeline__seg.is-ready")).toHaveCount(13, { timeout: 20_000 });
}

test("in Australia the Bureau's radar takes over while RainViewer keeps refusing its tiles, and hands back later", async ({ page }) => {
  test.setTimeout(90_000);
  await installClock(page);
  let refusing = true;
  const seen = await localRadar(page, {
    list: () => ({ status: 200 }),
    tile: url => (refusing && url.includes("/rainviewer/") ? { status: 429, headers: { "retry-after": "10" } } : { status: 200 }),
  });
  await australianHome(page);
  await openRadar(page);
  const line = page.locator("#radar-time");
  await expect(line).toContainText("some radar tiles did not load");
  // One refusal is a pause. The next one hands the map over.
  expect(seen.lists).toEqual(["rainviewer"]);
  await page.clock.runFor(11_000);
  await expectBureau(page);
  expect(seen.lists).toEqual(["rainviewer", "bom"]);
  // It stays there, and no source is asked by the browser itself.
  await page.clock.fastForward("05:00");
  await expect.poll(() => seen.lists.length).toBe(3);
  expect(seen.lists[2]).toBe("bom");
  // Half an hour on, RainViewer is tried first again.
  refusing = false;
  await page.clock.fastForward("30:00");
  await expect(line).toHaveAttribute("data-provider", "rainviewer");
  await expectRain(page);
  expect(seen.provider).toEqual([]);
});

test("in Australia the Bureau's radar plays when RainViewer does not answer, and when its last loop has grown old", async ({ page }) => {
  test.setTimeout(90_000);
  let silent = false;
  const seen = await localRadar(page, {
    list: id => (id === "bom" ? { status: 200 }
      : silent ? { status: 200, headers: { "x-localsky-source": "silent" } } : { status: 502 }),
  });
  await page.route("https://api.rainviewer.com/**", route => route.fulfill({ status: 503, body: "" }));
  // The kept list of a source that is down: two and a half hours old.
  await page.route(`**${LOCAL}/frames/rainviewer`, route => (silent ? route.fulfill({
    headers: { "x-localsky-source": "silent" },
    json: { host: `${LOCAL}/tiles/rainviewer`, radar: { past: [{ time: Math.floor(Date.now() / 1000) - 9000, path: "/v2/radar/old" }], nowcast: [] } },
  }) : route.fallback()));
  await australianHome(page);
  for (silent of [false, true]) {
    await page.goto("/", { waitUntil: "domcontentloaded" });
    await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
    await expectBureau(page);
  }
  expect(seen.tiles.every(url => url.includes("/tiles/bom/"))).toBe(true);
});

test("without kept pictures the Bureau's radar is not asked for", async ({ page }) => {
  const asked: string[] = [];
  page.on("request", request => { if (request.url().includes("/radar/frames/")) asked.push(request.url()); });
  await page.route("https://api.rainviewer.com/**", route => route.fulfill({ status: 503, body: "" }));
  await australianHome(page);
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("#radar-time")).toHaveText("Radar unavailable");
  expect(asked).toEqual([]);
});

test("the demo keeps no radar tiles", async ({ page }) => {
  await page.goto("/", { waitUntil: "domcontentloaded" });
  await expect(page.locator("#radar-map")).toBeAttached();
  await expect(page.locator("[data-radar-tiles], meta[name='localsky-radar-tiles']")).toHaveCount(0);
  for (const path of ["frames/librewxr", "frames/bom", "tiles/librewxr/v2/radar/1/512/1/0/0/2/1_1.png"]) {
    expect((await page.request.get(`/api/v1/radar/${path}`)).status(), path).toBe(404);
  }
  expect((await (await page.request.get("/api/v1/radar/tiles")).json()).kept_bytes).toBeNull();
  // Nothing is kept, so there is no size to report, not a size of 0.
  const metrics = await (await page.request.get("/metrics")).text();
  expect(metrics).toContain("localsky_radar_tiles_total");
  expect(metrics).not.toContain("localsky_radar_tile_cache_bytes");
});

test("the credits read as the sources ask and link to them", async ({ page }) => {
  await localRadar(page);
  await openRadar(page);
  for (const place of ["#radar-map .leaflet-control-attribution", "#radar-attributions"]) {
    const credit = page.locator(place).getByRole("link", { name: "Weather data by RainViewer", exact: true });
    await expect(credit).toHaveAttribute("href", "https://www.rainviewer.com/");
  }
  await expect(page.locator("#radar-attributions").getByRole("link", { name: "Weather data via LibreWXR (librewxr.net)", exact: true }))
    .toHaveAttribute("href", "https://librewxr.net/");
  await page.goto("/settings/radar");
  const sources = page.locator(".radar-settings__list");
  await expect(sources.getByRole("link", { name: "Weather data by RainViewer", exact: true })).toHaveAttribute("href", "https://www.rainviewer.com/");
  await expect(sources.getByRole("link", { name: "Weather data via LibreWXR (librewxr.net)", exact: true })).toHaveAttribute("href", "https://librewxr.net/");
});

for (const width of [1440, 390]) {
  test(`the block under the map keeps its height from first paint on, at ${width}px`, async ({ page }) => {
    test.setTimeout(60_000);
    await page.setViewportSize({ width, height: 900 });
    await localRadar(page, { list: () => ({ status: 500 }) });
    // The frame list waits, and every tile after it is refused.
    let send = () => {};
    const held = new Promise<void>(resolve => { send = resolve; });
    await page.route("https://api.rainviewer.com/**", async route => { await held; await route.fallback(); });
    await page.route("https://tilecache.rainviewer.com/**", route => route.fulfill({ status: 429, body: "" }));
    await page.goto("/", { waitUntil: "domcontentloaded" });
    const block = page.locator(".radar-controls");
    const credits = page.locator("#radar-attributions");
    const time = page.locator("#radar-time");
    // In whole pixels: the box of an element that has moved carries rounding
    // noise far behind the decimal point.
    const height = () => block.evaluate((el: HTMLElement) => el.offsetHeight);
    await page.evaluate(() => document.fonts.ready);
    const first = { height: await height(), credits: await credits.innerHTML() };
    await expect(time).toBeEmpty();

    await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
    await expect(page.locator("#radar-map")).toHaveClass(/leaflet-container/);
    expect(await credits.innerHTML(), "the browser keeps the server's credits").toBe(first.credits);
    expect(await height(), "the map is built").toBe(first.height);
    send();
    await expect(time).toContainText("via RainViewer.com");
    expect(await height(), "the time line has its first text").toBe(first.height);
    await expect(time).toContainText("some radar tiles did not load, trying again");
    expect(await height(), "a notice joined the time line").toBe(first.height);
    expect(await credits.innerHTML()).toBe(first.credits);
  });
}

// A frame's text is longer or shorter than the one before it: "(now)", the lead
// time of a forecast. A phone, a narrow card beside the readings and a wide one.
for (const width of [360, 1280, 1440]) {
  test(`the row under the map keeps its height from frame to frame, at ${width}px`, async ({ page }) => {
    test.setTimeout(60_000);
    await page.setViewportSize({ width, height: 900 });
    let fails = false;
    let dead = "";
    await localRadar(page, {
      past: () => [15, 5],
      nowcast: () => [-5, -115],
      tile: url => { if (fails) dead ||= url; return { status: url === dead ? 404 : 200 }; },
    });
    // The height for each text of one loop, by its mark.
    const loop = () => page.evaluate(() => new Promise<Record<string, number>>(done => {
      const line = document.getElementById("radar-time")!;
      const row = document.querySelector<HTMLElement>(".radar-controls")!;
      const heights: Record<string, number> = {};
      const look = () => {
        heights[/\(.*?\)/.exec(line.textContent!)?.[0] ?? "a frame before now"] = row.offsetHeight;
        if (Object.keys(heights).length < 4) return;
        watch.disconnect();
        done(heights);
      };
      const watch = new MutationObserver(look);
      watch.observe(line, { childList: true, characterData: true, subtree: true });
    }));
    const line = page.locator("#radar-time");
    for (const notice of [/via RainViewer\.com$/, /via RainViewer\.com · some radar tiles did not load, trying again$/]) {
      await openRadar(page);
      await page.evaluate(() => document.fonts.ready);
      // The choice of layers is kept, so the second time it is on.
      if (!fails) await toggleLayer(page, "Forecast");
      await expect(line).toHaveText(notice, { timeout: 15_000 });
      const heights = await loop();
      expect(Object.keys(heights).length).toBe(4);
      expect(new Set(Object.values(heights)).size, JSON.stringify(heights)).toBe(1);
      fails = true;
    }
  });
}

for (const width of [1440, 390]) {
  test(`Settings, Radar shows the switch for kept pictures where the server can keep them, at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    const name = "Keep radar pictures on this server";
    // The demo cannot, so it has no switch.
    await page.goto("/settings/radar");
    await expect(page.getByRole("switch", { name: /^Wind flow/ })).toBeVisible();
    await expect(page.getByText(name)).toHaveCount(0);

    let kept = 38 * 1024 * 1024;
    let saved: unknown = null;
    await page.route("**/api/v1/radar/tiles", route => route.fulfill({ json: { keep: true, kept_bytes: kept } }));
    await page.route(/\/api(\/v1)?\/config$/, async route => {
      if (route.request().method() !== "PUT") return route.fallback();
      saved = route.request().postDataJSON().ui.radar.keep_tiles;
      kept = 0;
      await route.fulfill({ json: { version: 1 } });
    });
    await page.reload();
    const toggle = page.getByRole("switch", { name });
    await expect(toggle).toHaveAttribute("aria-checked", "true");
    await expect(page.getByText("38 MB kept", { exact: true })).toBeVisible();
    const wider = await page.evaluate(() => document.documentElement.scrollWidth > document.documentElement.clientWidth);
    expect(wider, "the page does not scroll sideways").toBe(false);
    await page.locator("main").first().screenshot({ path: test.info().outputPath(`settings-radar-${width}.png`) });
    await toggle.click();
    await expect(page.getByText("38 MB kept", { exact: true })).toHaveCount(0);
    await page.getByRole("button", { name: "Save changes", exact: true }).click();
    await expect.poll(() => saved).toBe(false);
  });
}
