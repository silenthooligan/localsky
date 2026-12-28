# LocalSky UI smoke tests (Playwright)

The Rust CI proves the WASM UI **compiles**. These tests prove it **renders**:
they load the five pages a real user lives in, assert each shows content and a
nav (so it did not hydrate blank or fall through to NotFound), fail on any
uncaught console error or WASM panic, and compare a picture of each page with the
one kept here, so visual regressions are caught instead of silently shipped.

Pages covered: `/` (weather home), `/irrigation`, `/zones`, `/history`,
`/settings`, and `/parts`, the page of every shared part, with what opens over it.

## Run it

Point at any LocalSky instance running with `LOCALSKY_DEMO=1` (deterministic
synthetic data, so screenshots are stable). Default target is a local demo
container on `:8091`.

```bash
cd tests/e2e
npm install
npm run install-browsers          # one-time: chromium, webkit + deps

# against a local demo container (docker run -e LOCALSKY_DEMO=1 -p 8091:8091 ...)
npm test

# against the live post-deploy canary
BASE_URL=https://demo.localsky.io npm test

# refresh screenshot baselines after an intentional UI change
npm test -- --update-snapshots
```

The pictures are in `smoke.spec.ts-snapshots/`. They are taken on recorded data and a
clock that stands still (`fixtures/fixed.ts`), with the fonts of the build machine, and
50 pixels of one may differ. Retake them on that machine, never on another:
`PICTURES=1 sh pre-merge.sh <image>`.

`look.spec.ts` compares nothing. It takes pictures for somebody to look at, of pages
and of what opens over them, in both themes and at two widths, into `look/`:
`PICTURES=look sh pre-merge.sh <image>`.

## WebKit

Every browser on an iPhone is WebKit. `webkit.spec.ts` is a short list for that
engine: Weather, the Quick Run sheet, Settings, Notifications, the first step of
setup, and the sign-in. The project `webkit` in `playwright.config.ts` runs it
with an iPhone's screen and touch, and runs nothing else; the project `chromium`
runs all other files. The version of the engine comes with `@playwright/test`,
as Chromium's does, and the browser image of the pre-merge gate has both.

```sh
npx playwright test webkit.spec.ts
```

## Waiting

A test waits for a state, not for a fixed time. `fixtures/settled.ts` has what
to wait for: an answer the page has taken, a value that holds still, animations that
are over, a page at rest. What the page does on a timer happens on a clock the
test moves (`installClock` and `pass`).

## How it fits CI

The operator's CI runs this suite as a **post-deploy canary** against the demo
instance (which tracks prod on `:latest`), on a schedule and on demand. It is not a pre-merge gate because that would need a full Rust build in
CI; the canary catches "the last deploy broke a page" within minutes, which is
the failure this is meant to stop.

## The pre-merge gate (fresh install, wizard, zone edit, axe)

`fresh-install.spec.ts` and `axe.spec.ts` run in the build workflow against the
freshly built image booted on an EMPTY volume (`tests/e2e/pre-merge.sh <image>`,
which needs only docker). The first walks the /setup redirect, the wizard's
happy path including the watering-rules step, and a zone edit from settings;
the second runs axe-core (WCAG 2.x A/AA) on the five pages of the install the
wizard just configured and fails on any violation. `fresh-install.spec.ts` is
skipped unless `FRESH_INSTALL=1`, so the daily demo canary never runs it.

The sources of the animated radar (LibreWXR and RainViewer) are played by
`fixtures/radar-source.cjs`, in a container that carries their host names inside
the test network, so a run costs them nothing. The app under test and the
browser ask the addresses they always ask; the app trusts the stand-in through
`LOCALSKY_EXTRA_CA_CERTS`. The base map and the regional layers still come from
their own servers.

To run them by hand against a local build:

```sh
# an empty data dir, hashed assets like the image
mkdir -p /tmp/e2e-data
CONFIG_PATH=/tmp/e2e-data/localsky.toml HISTORY_DB_PATH=/tmp/e2e-data/irrigation.db LEPTOS_SITE_ADDR=127.0.0.1:18090 LEPTOS_SITE_ROOT=target/site LEPTOS_HASH_FILES=true ./target/release/localsky &
cd tests/e2e
FRESH_INSTALL=1 BASE_URL=http://127.0.0.1:18090 npx playwright test fresh-install.spec.ts
BASE_URL=http://127.0.0.1:18090 npx playwright test axe.spec.ts
```

The specs wait for `html[data-hydrated="true"]`, which the app sets once the
WASM has attached its handlers; typing before that goes into a page nobody is
listening to.

The fixed visual suite freezes external image artwork and waits for application
content independently of third-party tile network idle. Radar checks retain their
own layer and tile assertions. Intent tests cover overnight session grouping and
keyboard access to the restore picker; all writes in those tests are intercepted.

The fixed visual suite covers desktop and phone layouts with the same synthetic
inputs. It also checks page width, all mobile navigation hit targets, and text
containment inside zone summary tiles. Review actual captures before changing
any baseline; the private capture helper removes only its copied references so
small differences cannot leave an older screenshot masquerading as a fresh one.
