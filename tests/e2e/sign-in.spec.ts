import { test, expect, Page } from '@playwright/test';
import { installClock } from './fixtures/fake-clock';
import { pass, still } from './fixtures/settled';

// An installation that requires a sign-in. pre-merge.sh runs this file last on
// the instance the fresh-install walk has set up: the owner account it creates
// closes that instance for every page after it.
//
//   FRESH_INSTALL=1 BASE_URL=http://localhost:18090 npx playwright test sign-in.spec.ts

test.describe.configure({ mode: 'serial' });
test.use({ serviceWorkers: 'block', contextOptions: { reducedMotion: 'reduce' }, viewport: { width: 390, height: 844 } });
test.skip(process.env.FRESH_INSTALL !== '1', 'creates the owner account of the instance it runs on');

const OWNER = { username: 'owner', password: 'only-for-this-test' };

// What an open page asks for by itself, on every page.
const READS = /\/api\/(v1\/)?(live\/stream|irrigation\/quick-run|irrigation\/tuning|location|auth\/session)$/;
const RADAR_CHOICE = 'meta[name="localsky-radar-choice"]';
// Seconds. Longer than two rounds of the poll for a Quick Run, which is every 5.
const TWO_ROUNDS = 11;

function watch(page: Page) {
  const asked: string[] = [], refused: string[] = [];
  const path = (url: string) => new URL(url).pathname;
  page.on('request', r => { if (READS.test(path(r.url()))) asked.push(path(r.url())); });
  page.on('response', r => { if (r.status() === 401) refused.push(path(r.url())); });
  return { asked, refused };
}

const ready = (page: Page) => expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');

test('the sign-in page asks for no reading and offers nothing but the form', async ({ page, request }) => {
  test.setTimeout(60_000);
  // This request has a cookie jar of its own, so the page stays signed out.
  const created = await request.post('/api/v1/auth/setup', { data: OWNER });
  expect(created.status(), await created.text()).toBe(201);

  const { asked, refused } = watch(page);
  await installClock(page);
  const drawn = await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(page).toHaveURL(/\/login$/);
  await ready(page);
  await expect(page.getByRole('heading', { name: 'Sign in', exact: true })).toBeVisible();
  // A regional radar source would tell where the home is.
  await expect(page.locator(RADAR_CHOICE)).toHaveCount(0);
  // The page came in the colors the program gives an installation like this.
  expect(await drawn!.text()).toContain('data-style="field"');
  await expect(page.locator('html')).toHaveAttribute('data-style', 'field');
  await pass(page, TWO_ROUNDS);
  expect(asked).toEqual([]);
  expect(refused).toEqual([]);
  await expect(page.locator('.theme-upgrade, .install-prompt')).toHaveCount(0);
});

test('signing in starts the page; the end of the session stops it and says so', async ({ page }) => {
  test.setTimeout(90_000);
  const { asked } = watch(page);
  await installClock(page);
  const has = (name: string) => () => asked.some(path => path.endsWith(name));
  await page.goto('/login', { waitUntil: 'domcontentloaded' });
  await ready(page);
  await page.locator('input[autocomplete="username"]').fill(OWNER.username);
  await page.locator('input[autocomplete="current-password"]').fill(OWNER.password);
  await page.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(page).not.toHaveURL(/\/login/);
  await ready(page);
  for (const read of ['/live/stream', '/irrigation/quick-run', '/irrigation/tuning']) {
    await expect.poll(has(read), read).toBe(true);
  }
  await expect(page.locator(RADAR_CHOICE)).toHaveCount(1);

  // Setup gave this installation its theme, so a browser it has not seen is
  // not asked to choose one.
  await expect(page.locator('.theme-upgrade, .install-prompt')).toHaveCount(0);
  await expect(page.locator('html')).toHaveAttribute('data-style', 'field');

  // Signed in, the page asks again when its time has come.
  asked.length = 0;
  await pass(page, TWO_ROUNDS);
  expect(asked.filter(path => path.endsWith('/irrigation/quick-run')).length).toBeGreaterThan(1);

  // Signed out elsewhere, while this page stays open.
  expect((await page.request.post('/api/v1/auth/logout')).ok()).toBe(true);
  const banner = page.locator('.health-banner').filter({ hasText: 'You are signed out.' });
  await expect(banner).toBeVisible({ timeout: 15_000 });
  // The round under way ends; after it there is silence.
  await still(async () => asked.length, 200);
  asked.length = 0;
  await pass(page, TWO_ROUNDS);
  expect(asked).toEqual([]);
  await banner.getByRole('button', { name: 'Sign in', exact: true }).click();
  await expect(page).toHaveURL(/\/login$/);
  await expect(page.getByRole('heading', { name: 'Sign in', exact: true })).toBeVisible();
});
