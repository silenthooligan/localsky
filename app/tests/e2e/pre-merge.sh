#!/bin/sh
# Pre-merge UI gate: boot the freshly built image on an EMPTY volume, walk
# the first hour with Playwright (the /setup redirect, the wizard's happy
# path with the rules step, a zone edit), then check accessibility, editor
# interactions, override confirmation and controller scan/binding persistence.
#
#   tests/e2e/pre-merge.sh <image>
#
# With PICTURES=1 it compares nothing: it retakes the page pictures of
# smoke.spec.ts on the same instance, fonts and browser the comparison uses,
# and leaves them in smoke.spec.ts-snapshots/. With PICTURES=look it takes the
# pictures of look.spec.ts instead, into look/.
#
# Everything runs through docker so it works the same on the DooD runner
# and on a developer box: the app container and a Playwright container
# share a private network. The Playwright image is Microsoft's, at the
# exact @playwright/test version the lock file installs, or the browsers
# inside it are the wrong revision.
set -eu
IMG="${1:?image}"
# Every docker resource carries the image tag (the build's sha), so two
# gates on one daemon (a main push and a release-candidate branch at the
# same minute, 2026-10-24) cannot remove each other's container or
# network mid-suite. Fixed names did exactly that: exit 137 on one side,
# "network not found" on the other.
RUN_ID=$(printf '%s' "$IMG" | sed 's/.*://' | cut -c1-12)
NET="localsky-e2e-net-$RUN_ID"
APP="localsky-e2e-$RUN_ID"
DEMO="localsky-e2e-demo-$RUN_ID"
DEMO2="localsky-e2e-demo2-$RUN_ID"
PW="localsky-e2e-pw-$RUN_ID"
RADAR="localsky-e2e-radar-$RUN_ID"
E2E_DIR=$(cd "$(dirname "$0")" && pwd)
PW_VERSION=$(sed -n '/"node_modules\/@playwright\/test"/,/}/s/.*"version": *"\([0-9.]*\)".*/\1/p' "$E2E_DIR/package-lock.json" | head -1)
[ -n "$PW_VERSION" ] || { echo "could not read the @playwright/test version from package-lock.json"; exit 1; }
PW_IMG="mcr.microsoft.com/playwright:v${PW_VERSION}-noble"

cleanup() {
  docker rm -f "$APP" >/dev/null 2>&1 || true
  docker rm -f "$DEMO" "$DEMO2" >/dev/null 2>&1 || true
  docker rm -f "$PW" "$RADAR" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
}
fail() {
  echo "PRE-MERGE E2E FAIL: $1"
  docker logs --tail 80 "$APP" 2>&1 || true
  cleanup
  exit 1
}
# A run that is cancelled is killed before it can clean up. Containers of this
# suite that are two hours old and more belong to no run any more, and neither
# does the network that carries their run's id.
leftovers() {
  docker ps -a --filter name=localsky-e2e- --format '{{.RunningFor}}|{{.Names}}' |
    sed -nE 's/^[0-9]+ (hours|days|weeks|months|years)[^|]*\|//p' |
    while read -r old; do
      echo "removing $old, left by a cancelled run"
      docker rm -f "$old" >/dev/null 2>&1 || true
      docker network rm "localsky-e2e-net-${old##*-}" >/dev/null 2>&1 || true
    done
}
leftovers
cleanup
# Bootstrap failures must also remove these isolated fixtures and their network.
trap cleanup EXIT
if ! docker image inspect "$PW_IMG" >/dev/null 2>&1; then
  pulled=0
  for attempt in 1 2 3; do
    if docker pull "$PW_IMG"; then pulled=1; break; fi
    [ "$attempt" = 3 ] || sleep 2
  done
  [ "$pulled" = 1 ] || fail "browser image could not be downloaded after three attempts"
fi
docker network create "$NET" >/dev/null
# The sources of the animated radar, played by fixtures/radar-source.cjs under
# their own names: neither the app nor the browser asks the real ones, so a
# run costs them nothing. The app gets its certificate authority the way an
# operator hands over their own.
docker create --name "$RADAR" --network "$NET" --network-alias api.librewxr.net \
  --network-alias api.rainviewer.com --network-alias tilecache.rainviewer.com \
  "$PW_IMG" node /radar-source.cjs /tls >/dev/null
docker cp "$E2E_DIR/fixtures/radar-source.cjs" "$RADAR:/radar-source.cjs"
docker start "$RADAR" >/dev/null
up=0
for _ in $(seq 1 30); do
  if docker logs "$RADAR" 2>&1 | grep -q 'stand-in ready'; then up=1; break; fi
  sleep 1
done
[ "$up" = 1 ] || { docker logs "$RADAR" 2>&1 || true; fail "the radar stand-in did not start"; }
docker create --name "$APP" --network "$NET" \
  --tmpfs /data \
  -e LEPTOS_SITE_ADDR=0.0.0.0:8090 \
  -e HISTORY_DB_PATH=/data/irrigation.db \
  -e LOCALSKY_EXTRA_CA_CERTS=/ca.crt \
  "$IMG" >/dev/null
docker cp "$RADAR:/tls/ca.crt" - | docker cp - "$APP:/"
docker start "$APP" >/dev/null
up=0
for _ in $(seq 1 45); do
  if docker exec "$APP" curl -fsS --max-time 4 http://127.0.0.1:8090/api/v1/info >/dev/null 2>&1; then up=1; break; fi
  sleep 2
done
[ "$up" = 1 ] || fail "image never served /api/v1/info within 90s"
docker exec "$APP" curl -fsS --max-time 10 http://127.0.0.1:8090/api/v1/radar/frames/librewxr | grep -q '/v2/radar/stand-in-' \
  || fail "the app did not get its radar frames from the stand-in"

# Visuals target the same newly built image with a separate synthetic dataset.
# The public demo can intentionally remain on an approved older image. Two of
# them, one for each half of the demo files.
for demo in "$DEMO" "$DEMO2"; do
  docker run -d --name "$demo" --network "$NET" --tmpfs /data \
    -e LEPTOS_SITE_ADDR=0.0.0.0:8090 -e LOCALSKY_DEMO=1 \
    -e HISTORY_DB_PATH=/data/irrigation.db "$IMG" >/dev/null
done
for demo in "$DEMO" "$DEMO2"; do
  up=0
  for _ in $(seq 1 45); do
    if docker exec "$demo" curl -fsS --max-time 4 http://127.0.0.1:8090/api/v1/info >/dev/null 2>&1; then up=1; break; fi
    sleep 2
  done
  [ "$up" = 1 ] || fail "synthetic image never served /api/v1/info within 90s"
done

# A test file that no part below names would never run, and nothing would say so.
for spec in "$E2E_DIR"/*.spec.ts; do
  grep -q " $(basename "$spec")" "$E2E_DIR/pre-merge.sh" || fail "$(basename "$spec") is in none of the lists in pre-merge.sh"
done

# Four parts side by side, each to its end: one run shows every failure.
# Within a part the files run one by one. The
# first part has an order: the fresh-install walk configures the instance,
# then axe runs on the configured pages, and sign-in comes last, because it
# creates the owner account that closes the instance (separate invocations,
# because Playwright orders files by name). The next two have an instance of
# their own and take about the same time; put a new file where the shorter one
# is. The last is the short list on WebKit, the engine of an iPhone, which
# only reads and shares the first demo. The browser image brings that engine
# with the others. Its sign-in needs the closed instance of the first part. The
# specs are COPIED into the Playwright container rather than bind-mounted:
# on the docker-outside-of-docker runner the checkout lives inside the
# job container, and a bind mount would resolve on the host, where it
# does not exist (the same reason the smoke step curls from inside the
# app container). The report is copied back out for the upload step.
# --ipc=host for chromium's shared memory.
# The stock browser image does not include the DejaVu families selected by
# the visual fixture. Install and verify them before comparing baselines.
docker rm -f "$PW" >/dev/null 2>&1 || true
docker create --name "$PW" --network "$NET" --ipc=host -w /e2e \
  -e CI=true -e FRESH_INSTALL=1 -e BASE_URL="http://${APP}:8090" \
  -e DEMO_BASE_URL="http://${DEMO}:8090" -e DEMO2_BASE_URL="http://${DEMO2}:8090" \
  -e RADAR_STAND_IN=1 -e PICTURES="${PICTURES:-}" \
  "$PW_IMG" sh -c 'apt-get update -qq \
    && apt-get install -y -qq --no-install-recommends fonts-dejavu-core >/dev/null \
    && test "$(fc-match -f "%{family}" "DejaVu Sans")" = "DejaVu Sans" \
    && test "$(fc-match -f "%{family}" "DejaVu Sans Mono")" = "DejaVu Sans Mono" \
    && npm ci --no-audit --no-fund >/dev/null || exit 1
    if [ "$PICTURES" = 1 ]; then
      export BASE_URL="$DEMO_BASE_URL"
      exec npx playwright test smoke.spec.ts --reporter=list --retries=0 --forbid-only --update-snapshots=all
    fi
    if [ "$PICTURES" = look ]; then
      export BASE_URL="$DEMO_BASE_URL"
      exec npx playwright test look.spec.ts --reporter=list --retries=0 --forbid-only
    fi
    # run <name of its results> <spec> ...
    run() {
      out=$1; shift
      npx playwright test "$@" --output="test-results/$out" --reporter=list --retries=0 --forbid-only --update-snapshots=none
    }
    (
      run fresh-install fresh-install.spec.ts || exit 1
      part=0
      run install axe.spec.ts editor-drawer.spec.ts intent-safety.spec.ts forecast-tracks.spec.ts rachio-scan.spec.ts zone-bind.spec.ts esphome.spec.ts soil-probes.spec.ts rain-reset.spec.ts backups.spec.ts || part=1
      run sign-in sign-in.spec.ts || part=1
      run webkit-sign-in webkit.spec.ts --grep "sign-in form" || part=1
      exit $part
    ) >/tmp/install.log 2>&1 & install=$!
    (
      export BASE_URL="$DEMO_BASE_URL"
      run demo first-paint.spec.ts first-rows.spec.ts smoke.spec.ts radar.spec.ts stable-ux.spec.ts calm.spec.ts first-pages.spec.ts craft.spec.ts units-everywhere.spec.ts
    ) >/tmp/demo.log 2>&1 & demo=$!
    (
      export BASE_URL="$DEMO2_BASE_URL"
      run demo2 every-page.spec.ts demo.spec.ts devices.spec.ts visual-system.spec.ts setup-layout.spec.ts location-search.spec.ts notification-settings.spec.ts quick-run.spec.ts watering-controls.spec.ts feedback.spec.ts in-view.spec.ts history-pages.spec.ts wide-rows.spec.ts zone-detail.spec.ts two-windows.spec.ts editors.spec.ts
    ) >/tmp/demo2.log 2>&1 & demo2=$!
    (
      export BASE_URL="$DEMO_BASE_URL"
      run webkit webkit.spec.ts --grep-invert "sign-in form"
    ) >/tmp/webkit.log 2>&1 & webkit=$!
    status=0
    wait $install || status=1
    cat /tmp/install.log
    wait $demo || status=1
    cat /tmp/demo.log
    wait $demo2 || status=1
    cat /tmp/demo2.log
    wait $webkit || status=1
    cat /tmp/webkit.log
    exit $status' >/dev/null
for f in package.json package-lock.json playwright.config.ts "$E2E_DIR"/*.spec.ts; do
  case "$f" in /*) src="$f" ;; *) src="$E2E_DIR/$f" ;; esac
  docker cp "$src" "$PW:/e2e/$(basename "$src")"
done
docker cp "$E2E_DIR/fixtures" "$PW:/e2e/fixtures"
docker cp "$E2E_DIR/smoke.spec.ts-snapshots" "$PW:/e2e/smoke.spec.ts-snapshots"
status=0
docker start -a "$PW" || status=$?
rm -rf "$E2E_DIR/playwright-report" "$E2E_DIR/test-results"
docker cp "$PW:/e2e/playwright-report" "$E2E_DIR/playwright-report" >/dev/null 2>&1 || true
docker cp "$PW:/e2e/test-results" "$E2E_DIR/test-results" >/dev/null 2>&1 || true
if [ "${PICTURES:-}" = 1 ] && [ "$status" = 0 ]; then
  docker cp "$PW:/e2e/smoke.spec.ts-snapshots/." "$E2E_DIR/smoke.spec.ts-snapshots/" || status=$?
fi
if [ "${PICTURES:-}" = look ]; then
  # Also after a failure: the pictures that were taken can be looked at.
  docker cp "$PW:/e2e/look" "$E2E_DIR/" || status=$?
fi
docker rm -f "$PW" >/dev/null 2>&1 || true
# What each failed page held, as text in the log. The report has the pictures.
if [ "$status" != 0 ]; then
  find "$E2E_DIR/test-results" -name error-context.md | sort | while read -r page; do
    echo "=== ${page#"$E2E_DIR"/test-results/}"
    head -c 6000 "$page"
    echo
  done
fi
[ "$status" = 0 ] || fail "playwright reported failures (exit $status)"
if [ -n "${PICTURES:-}" ]; then
  echo "PAGE PICTURES TAKEN: nothing was compared"
  exit 0
fi
echo "PRE-MERGE E2E OK: persisted wizard, accessibility, interactions, actual render and fixed visual baselines"
cleanup
