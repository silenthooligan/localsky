import { test, expect, Page } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
import { startEmpty } from './fixtures/live';
import { drawn, taken } from './fixtures/settled';

test.use({ serviceWorkers: 'block', contextOptions: { reducedMotion: 'reduce' } });

test.describe('mobile More navigation', () => {
  test.use({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });

  for (const motion of ['no-preference', 'reduce'] as const) {
    test(`About opens at the top after a long page (${motion})`, async ({ page }) => {
      const errors: string[] = [];
      page.on('pageerror', error => errors.push(error.message));
      await page.emulateMedia({ reducedMotion: motion });
      await appearance(page, 'field');
      await ready(page, '/');
      await expect(page.locator('#radar-map')).toHaveClass(/leaflet-container/);
      await page.evaluate(() => window.scrollTo({ top: document.documentElement.scrollHeight, behavior: 'instant' }));
      const previousScroll = await page.evaluate(() => scrollY);
      expect(previousScroll).toBeGreaterThan(100);
      const more = page.getByRole('button', { name: 'More', exact: true });
      const menu = page.getByRole('dialog', { name: 'More destinations' });

      // Dismissal stays on the current page and returns keyboard focus.
      await more.tap();
      await expect(menu.getByRole('button', { name: 'Close', exact: true })).toBeFocused();
      await page.keyboard.press('Escape');
      await expect(more).toBeFocused();
      expect(await page.evaluate(() => scrollY)).toBe(previousScroll);

      await more.tap();
      await menu.getByRole('link', { name: 'About', exact: true }).tap();
      await expect(page).toHaveURL(/\/about$/);
      await expect(page.getByRole('heading', { level: 1, name: 'About', exact: true })).toBeVisible();
      await expect(page.locator('#main-content')).toBeFocused();
      // Normal motion used to leave the shorter About page at its bottom;
      // reduced motion also let focus scroll past the top brand bar.
      await expect.poll(() => page.evaluate(() => scrollY)).toBeLessThanOrEqual(1);
      await expect(menu).not.toBeVisible();
      expect(await page.evaluate(() => scrollY)).toBeLessThanOrEqual(1);
      // Flush resize notifications from the removed Weather map before
      // checking errors, then confirm a return visit gets a working map.
      await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
      expect(errors).toEqual([]);
      await page.goBack();
      await expect(page.locator('#radar-map')).toHaveClass(/leaflet-container/);
      expect(errors).toEqual([]);
    });
  }
});

async function ready(page: Page, path: string) {
  // Not the load event: on Weather it waits for map tiles from hosts on
  // the internet, and a slow one runs the test out of time. The page's own
  // ready mark is what the tests need.
  await page.goto(path, { waitUntil: 'domcontentloaded' });
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  await page.evaluate(() => document.fonts.ready);
}
async function appearance(page: Page, style: string, theme = 'light') {
  await page.addInitScript(({ style, theme }) => {
    if (!localStorage.getItem('style')) localStorage.setItem('style', style);
    if (!localStorage.getItem('theme')) localStorage.setItem('theme', theme);
  }, { style, theme });
}
async function info(page: Page, configured: boolean, demo = false) {
  await page.route(/\/api\/(v1\/)?info$/, async route => {
    const response = await route.fetch();
    await route.fulfill({ json: { ...await response.json(), demo, location_configured: configured } });
  });
}
async function readable(page: Page, include = '#main-content') {
  // Hydration applies the stored palette. Measure its settled colors, not
  // an intermediate frame of the dark-to-light surface transition.
  await page.evaluate(async () => {
    await Promise.all(document.getAnimations()
      .filter(a => a.effect?.getComputedTiming().endTime !== Infinity)
      .map(a => a.finished.catch(() => {})));
  });
  expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), 'horizontal overflow').toBe(false);
  const axe = await new AxeBuilder({ page }).include(include).withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
  expect(axe.violations.filter(v => ['serious', 'critical'].includes(v.impact ?? ''))).toEqual([]);
}

for (const width of [390, 1440]) test(`daily outlook is opt-in and saves without losing channel credentials at ${width}px`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await appearance(page, 'field', width === 390 ? 'dark' : 'light');
  await info(page, true);
  let saved: any = {
    notifications: {
      mqtt: { host: 'mqtt.example', port: 1883, username: '', password: '', discovery_prefix: 'ha', publish_enabled: true, subscribe_enabled: true },
      ntfy: { base_url: 'https://ntfy.example', topic: 'garden', auth_token: 'retained-fixture-token' },
      slack: null, web_push: null,
    },
  };
  let writes = 0;
  await page.route(/\/api\/(v1\/)?config$/, async route => {
    if (route.request().method() === 'PUT') {
      saved = route.request().postDataJSON();
      writes++;
      return route.fulfill({ json: { ok: true, restart_required: false, restart_reasons: [] } });
    }
    return route.fulfill({ json: saved });
  });
  await ready(page, '/settings/notifications');
  const toggle = page.getByRole('switch', { name: /^Daily outlook for ntfy and Slack/ });
  await expect(toggle).toHaveAttribute('aria-checked', 'false');
  const input = page.locator('input[type="time"]');
  await expect(input).toHaveValue('09:00');
  await expect(input).toBeDisabled();
  await toggle.click();
  await expect(input).toBeEnabled();
  await input.fill('10:30');
  const encrypted = page.getByRole('switch', { name: /^Encrypted connection/ });
  await expect(encrypted).toHaveAttribute('aria-checked', 'false');
  await encrypted.click();
  await page.getByRole('button', { name: 'Save changes', exact: true }).click();
  await expect.poll(() => writes).toBe(1);
  expect(saved.notifications.daily_outlook).toEqual({ enabled: true, time: '10:30' });
  expect(saved.notifications.ntfy.auth_token).toBe('retained-fixture-token');
  expect(saved.notifications.mqtt.subscribe_enabled).toBe(true);
  expect(saved.notifications.mqtt.tls).toBe(true);
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  await expect(toggle).toHaveAttribute('aria-checked', 'true');
  await expect(encrypted).toHaveAttribute('aria-checked', 'true');
  await expect(input).toHaveValue('10:30');
  await readable(page);
  await toggle.click();
  await page.getByRole('button', { name: 'Save changes', exact: true }).click();
  await expect.poll(() => writes).toBe(2);
  expect(saved.notifications.daily_outlook).toEqual({ enabled: false, time: '10:30' });
});

test('setup keeps the MQTT settings its Notifications step does not show', async ({ page }) => {
  test.setTimeout(60_000);
  const broker = { host: 'broker.example', port: 8883, tls: true, username: 'sky', password: '***redacted***',
    discovery_prefix: 'garden', publish_enabled: true, subscribe_enabled: true };
  const seed = await (await page.request.get('/api/wizard/draft')).json();
  let draft: any;
  let applied: any;
  await page.route('**/api/**', async route => {
    const path = new URL(route.request().url()).pathname.replace('/api/v1/', '/api/');
    if (path === '/api/wizard/draft') {
      if (route.request().method() === 'PUT') draft = route.request().postDataJSON();
      return route.fulfill({ json: draft });
    }
    if (path === '/api/wizard/apply') {
      applied = structuredClone(draft.config.notifications.mqtt);
      // An answer that holds the step, so the page does not leave.
      return route.fulfill({ json: { saved: 1, restart_required: true, restart_reasons: ['the broker connection is made at start'] } });
    }
    if (path === '/api/wizard/state') return route.fulfill({ json: { config_present: false, draft_present: true } });
    if (path === '/api/auth/status') return route.fulfill({ json: { setup_complete: false, authenticated: false } });
    if (path === '/api/info') {
      const response = await route.fetch();
      return route.fulfill({ json: { ...await response.json(), demo: false } });
    }
    if (route.request().method() !== 'GET') return route.fulfill({ status: 403, json: {} });
    return route.continue();
  });
  const host = page.getByLabel('MQTT broker host', { exact: true });
  const removed = page.getByText(/^The saved login is removed, because the broker changed\./);
  // Open the step with the saved broker, do something there, pass it and finish.
  const finish = async (act: () => Promise<void>) => {
    draft = structuredClone(seed);
    draft.license_accepted = true;
    draft.config.notifications = { ...draft.config.notifications, mqtt: structuredClone(broker) };
    applied = undefined;
    await ready(page, '/setup/notifications');
    await expect(host).toHaveValue('broker.example');
    await expect(removed).toHaveCount(0);
    await act();
    await page.getByRole('link', { name: 'Next', exact: true }).click();
    await expect(page).toHaveURL(/\/setup\/account$/);
    await ready(page, '/setup/review');
    await expect(page.locator('.review-row').first()).toBeVisible();
    await page.getByRole('button', { name: 'Save and finish', exact: true }).click();
    await expect(page.getByText('Restart required to apply.', { exact: true })).toBeVisible();
    return applied;
  };
  expect(await finish(async () => {})).toEqual(broker);
  // Another host: a login never follows a changed address, and the step says so.
  expect(await finish(async () => {
    await host.fill('new.example');
    await expect(removed).toBeVisible();
    await expect.poll(() => draft.config.notifications.mqtt.host).toBe('new.example');
  })).toEqual({ ...broker, host: 'new.example', username: null, password: null });
  expect(await finish(async () => {
    await page.getByRole('switch', { name: /^Publish sensors to MQTT/ }).click();
    await expect.poll(() => draft.config.notifications.mqtt).toBeNull();
  })).toBeNull();
});

for (const width of [390, 1440]) {
  test(`rain decision history stays out of the current irrigation status at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await appearance(page, 'field');
    const line = 'Recent rain prompted skip decisions on 3 days in the last 30.';
    await page.route(/\/api\/(v1\/)?irrigation\/tuning(?:\?.*)?$/, route => route.fulfill({ json: {
      generated_epoch: 1, window_days: 30, zones: [],
      scorecard: { window_days: 30, scored_days: null, confirmed_days: null, min_scored_days: 3,
        line: '', reactive_days: 3, reactive_line: line },
    } }));
    await ready(page, '/irrigation');
    await expect(page.locator('.tuning-strip')).toHaveCount(0);
    await expect(page.getByText(line, { exact: true })).toHaveCount(0);
    await ready(page, '/history');
    await page.locator('.hist-forecast-review > summary').click();
    const summary = page.getByRole('region', { name: 'Rain skip decisions', exact: true });
    await expect(summary).toContainText(line);
    await expect(summary).toContainText('rule recommendations, not completed runs');
    await readable(page, '.hist-forecast-review');
  });
}

for (const [theme, choice] of [['light', 'classic'], ['dark', 'field'], ['auto', 'classic'], ['hc', 'field']]) {
  test(`upgrade preserves ${theme} while choosing ${choice}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 900 });
    await page.addInitScript(t => { if (!localStorage.getItem('theme')) localStorage.setItem('theme', t); }, theme);
    await info(page, true);
    const writes: string[] = [];
    page.on('request', r => { if (r.url().includes('/api/') && r.method() !== 'GET') writes.push(r.url()); });
    await ready(page, '/');
    await expect(page.getByRole('region', { name: 'Make yourself at home' })).toBeVisible();
    await expect(page.locator('html')).toHaveAttribute('data-style', 'classic');
    await readable(page, '.theme-upgrade');
    await page.getByRole('button', { name: choice === 'classic' ? /Keep Classic Blue/ : /Use Field Green/ }).click();
    await expect(page.locator('.theme-upgrade')).toHaveCount(0);
    expect(await page.evaluate(() => localStorage.getItem('style'))).toBe(choice);
    expect(await page.evaluate(() => localStorage.getItem('theme'))).toBe(theme);
    await ready(page, '/');
    await expect(page.locator('html')).toHaveAttribute('data-style', choice);
    await expect(page.locator('.theme-upgrade')).toHaveCount(0);
    expect(writes).toEqual([]);
  });
}

test('upgrade dismissal defers the choice; explicit preferences and fresh/demo installs stay respected', async ({ page }) => {
  await info(page, true);
  await ready(page, '/');
  await page.getByRole('button', { name: 'Decide later' }).click();
  await expect(page.locator('.theme-upgrade')).toHaveCount(0);
  expect(await page.evaluate(() => localStorage.getItem('style'))).toBeNull();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'classic');
  await ready(page, '/');
  await expect(page.locator('.theme-upgrade')).toBeVisible();
  // A previously selected style is an explicit choice, even if made in 0.9.4.
  for (const style of ['slate', 'field', 'classic']) {
    await page.evaluate(s => localStorage.setItem('style', s), style);
    await ready(page, '/');
    await expect(page.locator('html')).toHaveAttribute('data-style', style);
    await expect(page.locator('.theme-upgrade')).toHaveCount(0);
  }
  await page.evaluate(() => localStorage.removeItem('style'));
  await info(page, false);
  await ready(page, '/settings/theme');
  await expect.poll(() => page.evaluate(() => localStorage.getItem('style'))).toBe('field');
  await expect(page.locator('.theme-upgrade')).toHaveCount(0);
  await page.evaluate(() => localStorage.removeItem('style'));
  await info(page, true, true);
  await ready(page, '/');
  await expect(page.locator('html')).toHaveAttribute('data-style', 'field');
  await expect(page.locator('.theme-upgrade')).toHaveCount(0);
});

// The browser says that the page can be installed. Before the program runs, a
// script in the page keeps the event, so the moment does not matter.
const installable = (page: Page) => page.evaluate(() => { window.dispatchEvent(new Event('beforeinstallprompt', { cancelable: true })); });
const offers = (page: Page) => ({
  theme: page.getByRole('region', { name: 'Make yourself at home', exact: true }),
  install: page.getByRole('region', { name: 'Install LocalSky', exact: true }),
});
/** Opens a page and waits until it knows what it may offer. */
async function settled(page: Page, path: string) {
  const known = page.waitForResponse(/\/api\/(v1\/)?info$/);
  await ready(page, path);
  await taken(page, known);
  await installable(page);
  await drawn(page);
}
/** How far below the readings of Weather an offer starts. */
const belowReadings = (page: Page, offer: string) => page.evaluate(offer =>
  document.querySelector(offer)!.getBoundingClientRect().top
    - document.querySelector('.weather-grid')!.getBoundingClientRect().bottom, offer);

for (const width of [390, 1440]) test(`offers stand after the readings of Weather, one in a visit, at ${width}px`, async ({ page }) => {
  await page.setViewportSize({ width, height: 844 });
  // Not the first visit of this browser.
  await page.addInitScript(() => localStorage.setItem('install_prompt_first_visit', '1'));
  await info(page, true);
  const { theme, install } = offers(page);
  for (const path of ['/login', '/history', '/settings/notifications']) {
    await settled(page, path);
    await expect(theme.or(install), path).toHaveCount(0);
  }
  await settled(page, '/');
  await expect(theme).toBeVisible();
  await expect(install).toHaveCount(0);
  await expect.poll(() => belowReadings(page, '.theme-upgrade')).toBeGreaterThanOrEqual(0);
  // The answer does not bring the next question.
  await page.getByRole('button', { name: /Use Field Green/ }).click();
  await expect(theme).toHaveCount(0);
  await expect(install).toHaveCount(0);

  await settled(page, '/');
  await expect(theme).toHaveCount(0);
  await expect(install).toBeVisible();
  await expect.poll(() => belowReadings(page, '.install-prompt')).toBeGreaterThanOrEqual(0);
  await readable(page, '.install-prompt');
  await install.getByRole('button', { name: 'No thanks', exact: true }).click();
  await expect(install).toHaveCount(0);
  await settled(page, '/');
  await expect(theme.or(install)).toHaveCount(0);
});

test('a first visit is not asked to install', async ({ page }) => {
  await appearance(page, 'field');
  await info(page, true);
  await settled(page, '/');
  await expect(offers(page).install).toHaveCount(0);
  // Noted, so a later visit is not the first one.
  expect(Number(await page.evaluate(() => localStorage.getItem('install_prompt_first_visit')))).toBeGreaterThan(1_700_000_000);
});

test('blocked browser storage does not break the upgrade choice', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, 'localStorage', { get() { throw new DOMException('Blocked', 'SecurityError'); } });
  });
  const errors: string[] = []; page.on('pageerror', e => errors.push(e.message));
  await info(page, true);
  await ready(page, '/');
  await page.getByRole('button', { name: /Use Field Green/ }).click();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'field');
  await expect(page.locator('.theme-upgrade')).toHaveCount(0);
  expect(errors).toEqual([]);
});

const compare = (metric: string, value: number) => ({ compare: { metric, op: 'gt', value } });
function configFixture() {
  return {
    untouched: 'preserve', engine: { skip_rules: { disabled_rules: [] as string[] } },
    conditions: { rules: [
      { id: 'wind', name: 'Wind guard', enabled: true, scope: 'all_zones', condition: compare('wind_now_mph', 12), action: 'skip' },
      { id: 'nested', name: 'Nested rule', enabled: false, scope: 'all_zones', condition: { not: compare('zone_soil_pct', 70) }, action: 'skip' },
    ] as any[] },
  };
}

test('rule loading failures retry; failed/slow saves preserve state and prevent duplicate submissions', async ({ page }) => {
  await appearance(page, 'field');
  await startEmpty(page);
  let config = configFixture(), failLoad = true, failSave = true;
  let release: (() => void) | undefined;
  const writes: any[] = [];
  await page.route(/\/api\/(v1\/)?config$/, async route => {
    if (route.request().method() === 'PUT') {
      writes.push(route.request().postDataJSON());
      await new Promise<void>(resolve => { release = resolve; });
      if (failSave) return route.fulfill({ status: 503, json: { error: 'Save unavailable' } });
      config = writes.at(-1);
      return route.fulfill({ json: { ok: true } });
    }
    return route.fulfill(failLoad ? { status: 503, json: { error: 'Unavailable' } } : { json: config });
  });
  await ready(page, '/rules');
  await expect(page.getByRole('button', { name: '+ New rule' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Reload rules', exact: true })).toBeVisible();
  failLoad = false;
  await page.getByRole('button', { name: 'Reload rules', exact: true }).click();
  await page.getByRole('button', { name: 'Reload your rules', exact: true }).click();
  const wind = page.getByRole('switch', { name: 'Too windy now rule', exact: true });
  await expect(wind).toHaveAttribute('aria-checked', 'true');
  await wind.click();
  await page.getByRole('button', { name: 'Turn off rule', exact: true }).click();
  await expect.poll(() => writes.length).toBe(1);
  await expect(wind).toBeDisabled();
  await expect(wind).toHaveAttribute('aria-checked', 'true');
  release!();
  await expect(page.getByRole('alert').filter({ hasText: 'Could not confirm the rule change' })).toBeVisible();
  await expect(wind).toBeEnabled();
  await expect(wind).toHaveAttribute('aria-checked', 'true');
  // Current fields are fetched again before saving, not overwritten by stale UI.
  config.untouched = 'changed elsewhere'; failSave = false;
  await wind.click();
  await page.getByRole('button', { name: 'Turn off rule', exact: true }).click();
  await expect.poll(() => writes.length).toBe(2); release!();
  await expect(wind).toHaveAttribute('aria-checked', 'false');
  expect(config.untouched).toBe('changed elsewhere');
  expect(config.conditions.rules).toHaveLength(2);
  await wind.click(); await expect.poll(() => writes.length).toBe(3); release!();
  await expect(wind).toHaveAttribute('aria-checked', 'true');
});

test('custom editor keeps template operands, unknown evidence, failed edits and concurrent changes', async ({ page }) => {
  test.setTimeout(60_000);
  await appearance(page, 'slate');
  await startEmpty(page);
  let config = configFixture(), failSave = true;
  const writes: any[] = [];
  await page.route(/\/api\/(v1\/)?config$/, async route => {
    if (route.request().method() === 'PUT') {
      writes.push(route.request().postDataJSON());
      if (failSave) return route.fulfill({ status: 503, json: { error: 'Save unavailable' } });
      config = writes.at(-1); return route.fulfill({ json: { ok: true } });
    }
    return route.fulfill({ json: config });
  });
  await ready(page, '/rules');
  const nested = page.locator('.cond-row').filter({ hasText: 'Nested rule' });
  await expect(nested.getByRole('button', { name: 'Edit', exact: true })).toBeDisabled();
  await expect(nested).toContainText('configuration file');
  await page.locator('.cond-row').filter({ hasText: 'Wind guard' }).getByRole('button', { name: 'Edit', exact: true }).click();
  const editor = page.locator('.cond-editor');
  await expect(editor.getByLabel('Measurement', { exact: true })).toHaveValue('wind_now_mph');
  await expect(editor.getByLabel('Limit', { exact: true })).toHaveValue('12');
  await editor.getByLabel('Name', { exact: true }).fill('Edited wind guard');
  await editor.getByLabel('Limit', { exact: true }).fill('-1'); // Known true wind test.
  await editor.getByRole('button', { name: 'Add a condition', exact: true }).click();
  await editor.getByLabel('Measurement', { exact: true }).nth(1).selectOption('zone_soil_pct');
  await expect(editor.locator('.cond-editor__preview')).toContainText('Not known right now');
  await editor.getByLabel('How the conditions count', { exact: true }).selectOption('any');
  await expect(editor.locator('.cond-editor__preview')).toHaveText('True right now, so the rule would act.');
  await editor.getByLabel('How the conditions count', { exact: true }).selectOption('all');
  await editor.getByLabel('Limit', { exact: true }).first().fill('100000');
  await expect(editor.locator('.cond-editor__preview')).toHaveText('Not true right now, so the rule would do nothing.');
  await editor.getByRole('button', { name: 'Save rule' }).click();
  await expect(editor.getByRole('alert')).toContainText('not confirmed saved');
  await expect(editor.getByLabel('Name', { exact: true })).toHaveValue('Edited wind guard');
  expect(config.conditions.rules[0].name).toBe('Wind guard');
  await readable(page, '.cond-editor');
  // The editor must not overwrite a changed list with its old index.
  config.conditions.rules.reverse(); failSave = false;
  await editor.getByRole('button', { name: 'Save rule' }).click();
  await expect(editor.getByRole('alert')).toContainText('Rules changed elsewhere');
  expect(writes).toHaveLength(1);
  await editor.getByRole('button', { name: 'Cancel' }).click();
  await ready(page, '/rules');
  await page.locator('.cond-row').filter({ hasText: 'Wind guard' }).getByRole('button', { name: 'Edit', exact: true }).click();
  await editor.getByLabel('Name', { exact: true }).fill('Saved wind guard');
  await editor.getByRole('button', { name: 'Save rule' }).click();
  await expect(editor).toBeHidden();
  expect(config.conditions.rules.find(r => r.id === 'wind').name).toBe('Saved wind guard');
  expect(config.conditions.rules.find(r => r.id === 'nested').condition).toEqual({ not: compare('zone_soil_pct', 70) });
  await page.getByText('Example rules', { exact: true }).click();
  await page.locator('.rule-template').filter({ hasText: 'Skip cold mornings' }).getByRole('button', { name: 'Add', exact: true }).click();
  const template = page.locator('.cond-row').filter({ hasText: 'Skip cold mornings' });
  await template.getByRole('button', { name: 'Edit', exact: true }).click();
  await expect(editor.getByLabel('Measurement', { exact: true })).toHaveValue('temp_now_f');
  await expect(editor.getByLabel('Limit', { exact: true })).toHaveValue('45');
});

const trace = {
  verdict: 'skip', reason: 'Wind is above the limit', degraded: false,
  rules: [
    { id: 'freeze_now', label: 'Freeze risk now', category: 'weather', detail: 'Above freezing', outcome: 'passed', verdict: null },
    { id: 'rain_now', label: 'Currently raining', category: 'weather', detail: 'disabled by operator', outcome: 'skipped', verdict: null },
    { id: 'soil_frost', label: 'Soil frost', category: 'soil', detail: 'No soil thermometer', outcome: 'skipped', verdict: null },
    { id: 'wind_now', label: 'Wind too high now', category: 'weather', detail: 'Over the wind limit', outcome: 'fired', verdict: 'skip' },
    { id: 'heat', label: 'Heat boost', category: 'heat', detail: 'An earlier rule decided', outcome: 'not_reached', verdict: null },
    { id: 'rain', label: 'Rain prediction', category: 'weather', detail: 'Rain predicted', outcome: 'fired', verdict: 'skip', overridden_by: 'soil_model', overridden_detail: 'The soil balance already accounts for this rain' },
  ],
};
async function decisions(page: Page) {
  await page.route(/\/api\/(v1\/)?irrigation\/decisions\?days=30$/, route => route.fulfill({ json: {
    from_epoch: 1788000000, to_epoch: 1790000000,
    decisions: [{ epoch: 1789000000, verdict: 'skip', reason: trace.reason, trace }],
  } }));
}

test('decision path preserves unknown evidence, historical wording and the actual deciding rule', async ({ page }) => {
  await appearance(page, 'field');
  await startEmpty(page);
  await page.setViewportSize({ width: 320, height: 900 });
  let selected: any = {
    verdict: 'skip', reason: 'Rain forecast unavailable; watering held', degraded: true,
    rules: [{ id: 'planning_forecast', label: 'Watering-plan rain availability', category: 'safety',
      detail: 'Rain forecast unavailable; watering held', outcome: 'fired', verdict: 'skip' }],
  };
  await page.route(/\/api\/(v1\/)?irrigation\/decisions\?days=30$/, route => route.fulfill({ json: {
    from_epoch: 0, to_epoch: 1790000000,
    decisions: [{ epoch: 1789000000, verdict: selected.verdict, reason: selected.reason, trace: selected }],
  } }));
  async function openRecord() {
    await ready(page, '/rules?tab=decisions');
    await page.locator('.rulelab-history__item').nth(1).click();
  }
  await openRecord();
  await expect(page.locator('.rulelab-verdict__reason')).toHaveText('Rain forecast unavailable; watering skipped');
  await expect(page.locator('.rule-row__detail')).toHaveText('Rain forecast unavailable; watering skipped');
  await expect(page.locator('.rulelab-unchecked')).toHaveCount(0);
  await readable(page);
  selected = { verdict: 'run', reason: 'Soil needs water', degraded: false, rules: [
    { id: 'rain', label: 'Rain prediction', category: 'weather', detail: 'Rain expected', outcome: 'fired', verdict: 'skip',
      overridden_by: 'soil_model', overridden_detail: 'Soil balance already accounts for this rain' },
    { id: 'soil_floor', label: 'Soil water balance', category: 'soil', detail: 'Soil needs water', outcome: 'fired', verdict: 'run' },
  ] };
  await openRecord();
  await expect(page.locator('.rulelab-verdict__pill')).toHaveText('Watering allowed');
  await expect(page.locator('.rulelab-verdict__source')).toHaveText('Check 2 · Soil too dry');
  await expect(page.locator('.rule-row__badge')).toHaveText(['Overridden', 'Decided']);
  selected = { verdict: 'unknown', reason: '', degraded: false, rules: [] };
  await openRecord();
  await expect(page.locator('.rulelab-verdict__pill')).toHaveText('Decision unavailable');
  await expect(page.locator('.rulelab-verdict__reason')).toHaveText('No reason was recorded.');
});

for (const style of ['field', 'slate', 'classic']) for (const theme of ['light', 'dark']) for (const width of [390, 1440]) {
  test(`${style} ${theme} at ${width}px: History, rules, settings and feedback stay readable`, async ({ page }) => {
    test.setTimeout(120_000);
    await appearance(page, style, theme);
    await page.setViewportSize({ width, height: 900 });
    const errors: string[] = []; page.on('pageerror', e => errors.push(e.message));
    await decisions(page);
    await page.route(/\/api\/(v1\/)?config$/, route => route.fulfill({ json: configFixture() }));
    for (const path of ['/history', '/rules?tab=decisions', '/rules', '/settings/theme']) {
      // Rule Lab comes with the server's rules; these are the test's own.
      if (path.startsWith('/rules')) await startEmpty(page);
      await ready(page, path);
      if (path === '/history') {
        const daily = page.getByRole('radio', { name: 'Daily log', exact: true });
        const runs = page.getByRole('radio', { name: 'Run log', exact: true });
        const title = page.locator('.hist-panel__title').first();
        expect(await daily.evaluate(e => getComputedStyle(e).color)).not.toBe(await runs.evaluate(e => getComputedStyle(e).color));
        await daily.click(); await expect(title).toHaveText('Daily log');
        // One stop for Tab, and the arrow keys choose.
        await expect(daily).toBeFocused(); await page.keyboard.press('ArrowRight');
        await expect(runs).toBeFocused(); await expect(runs).toHaveAttribute('aria-checked', 'true');
        await expect(title).toHaveText('Run log');
        await page.goBack(); await expect(daily).toHaveAttribute('aria-checked', 'true');
        await expect(title).toHaveText('Daily log');
      }
      if (path.includes('tab=decisions')) {
        await page.locator('.rulelab-history__item').nth(1).click();
        await expect(page.locator('.rulelab-verdict__eyebrow')).toContainText('Recorded decision');
        await expect(page.locator('.rulelab-verdict__pill')).toHaveText('Watering skipped');
        await expect(page.locator('.rulelab-verdict__source')).toHaveText('Check 4 · Too windy now');
        await expect(page.locator('.rule-row__badge:visible')).toHaveText(['Clear', 'Off', 'Not applicable', 'Decided', 'Overridden']);
        await expect(page.locator('.rule-row.is-muted')).not.toBeVisible();
        const unchecked = page.locator('.rulelab-unchecked summary');
        await expect(unchecked).toHaveText('Not checked · 1 check');
        await unchecked.focus(); await page.keyboard.press('Enter');
        await expect(page.locator('.rule-row.is-muted')).toBeVisible();
        await expect(page.locator('.rule-row.is-muted')).toHaveAttribute('value', '5');
        await expect(page.locator('.rule-row.is-overridden')).toHaveAttribute('value', '6');
        expect(await page.locator('.rule-row.is-muted').evaluate(e => getComputedStyle(e).opacity)).toBe('1');
      }
      if (path === '/rules') await expect(page.locator('.gate-row')).not.toHaveCount(0);
      await readable(page);
      await page.screenshot({ path: test.info().outputPath(`${style}-${theme}-${width}-${path.replace(/\W+/g, '-')}.png`), fullPage: true });
    }
    const feedback = page.getByRole('button', { name: 'Feedback', exact: true });
    await feedback.click();
    const dialog = page.getByRole('dialog', { name: 'Send feedback', exact: true });
    await expect(dialog).toBeVisible();
    await dialog.getByLabel('Your feedback').fill('Keyboard review; do not send.');
    await readable(page, '#beta-fb-sheet');
    await page.keyboard.press('Escape');
    await expect(dialog).not.toBeVisible();
    await expect(feedback).toBeFocused();
    expect(errors).toEqual([]);
  });
}

test('recorded-decision failures are distinct from empty history and can retry', async ({ page }) => {
  await appearance(page, 'field');
  await startEmpty(page);
  let failed = true;
  await page.route(/\/api\/(v1\/)?irrigation\/decisions\?days=30$/, route => route.fulfill(failed
    ? { status: 503, json: { error: 'Unavailable' } }
    : { json: { from_epoch: 0, to_epoch: 1, decisions: [] } }));
  await ready(page, '/rules?tab=decisions');
  await expect(page.locator('.rulelab-history').getByRole('alert')).toContainText('Recorded decisions could not be loaded');
  failed = false;
  await page.getByRole('button', { name: 'Retry decisions' }).click();
  await expect(page.getByText('No recorded decisions in the last 30 days.')).toBeVisible();
  await expect(page.locator('.rulelab-history').getByRole('alert')).toHaveCount(0);
});

test('Classic Blue follows system appearance and retains the high-contrast palette', async ({ page }) => {
  test.setTimeout(60_000);
  await appearance(page, 'classic', 'auto');
  await page.setViewportSize({ width: 320, height: 900 });
  await page.emulateMedia({ colorScheme: 'light' });
  await ready(page, '/settings/theme');
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#f6f9ff');
  await page.emulateMedia({ colorScheme: 'dark' });
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#0e121b');
  await page.getByRole('combobox', { name: 'Display mode', exact: true }).selectOption('hc');
  await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', /^#000(?:000)?$/);
  await readable(page);
  await ready(page, '/history');
  await readable(page);
  await expect(page.locator('html')).toHaveAttribute('data-style', 'classic');
  await expect(page.getByRole('combobox', { name: 'Display mode', exact: true })).toHaveValue('hc');
});

for (const style of ['field', 'slate', 'classic']) for (const theme of ['light', 'dark']) {
  test(`${style} ${theme}: populated devices, zone badges, simulator and empty rules are accessible`, async ({ page }) => {
    test.setTimeout(90_000);
    await appearance(page, style, theme);
    await page.setViewportSize({ width: theme === 'light' ? 390 : 1440, height: 900 });
    const snapshot = await (await page.request.get('/api/v1/irrigation/snapshot')).json();
    await ready(page, `/zones/${snapshot.zones[0].slug}`);
    await expect(page.locator('.zone-detail__status')).toBeVisible();
    await readable(page);
    await ready(page, '/sensors');
    await expect(page.locator('.sensor-row.is-active')).toBeVisible();
    await readable(page);
    for (const [view, settled] of [['devices', '.device-row'], ['services', '.cloud-row'], ['priority', '.data-source-chain__nature']]) {
      await ready(page, `/settings?section=devices&view=${view}`);
      await expect(page.locator(settled).first()).toBeVisible();
      await readable(page);
    }
    await ready(page, '/simulator');
    await expect(page.locator('.sim-verdict')).toBeVisible();
    await expect(page.getByRole('spinbutton', { name: 'Humidity now', exact: true })).toBeVisible();
    await readable(page);
    await page.route(/\/api\/(v1\/)?config$/, route => route.fulfill({ json: { conditions: { rules: [] } } }));
    await startEmpty(page);
    await ready(page, '/rules');
    await expect(page.getByText('No rules of your own yet. Add one, or start from an example below.')).toBeVisible();
    await readable(page);
  });
}

test('simulator rejects stale responses and provides retry after failure', async ({ page }) => {
  await appearance(page, 'field');
  let releaseOld: (() => void) | undefined, fail = false;
  let oldFinished: (() => void) | undefined;
  const finished = new Promise<void>(resolve => { oldFinished = resolve; });
  await page.route(/\/api\/(v1\/)?irrigation\/simulate$/, async route => {
    const wind = route.request().postDataJSON().wind_now_mph;
    if (wind === 12) await new Promise<void>(resolve => { releaseOld = resolve; });
    if (fail) return route.fulfill({ status: 503, json: { error: 'Scenario unavailable' } });
    const baseline = { verdict: 'run', reason: 'Baseline', rules: [] };
    await route.fulfill({ json: { baseline, hypothetical: { ...baseline, verdict: 'skip', reason: `Scenario ${wind}` } } });
    if (wind === 12) oldFinished!();
  });
  await ready(page, '/simulator');
  await expect(page.locator('.sim-verdict')).toBeVisible();
  const wind = page.getByRole('spinbutton', { name: 'Wind now (mph)', exact: true });
  await wind.fill('12');
  await expect.poll(() => Boolean(releaseOld)).toBe(true);
  await expect(page.locator('.sim-result')).toHaveAttribute('aria-busy', 'true');
  await expect(page.locator('.sim-verdict')).toHaveCount(0);
  // While it waits, the page says what to do next.
  await expect(page.locator('.sim-result').getByText('Adjust the inputs to compare with current conditions.', { exact: true })).toBeVisible();
  await wind.fill('13');
  await expect(page.locator('.sim-verdict__reason')).toHaveText('Scenario 13');
  const late = page.waitForResponse(r => /\/simulate$/.test(r.url()) && r.request().postDataJSON().wind_now_mph === 12);
  releaseOld!(); await finished;
  await taken(page, late);
  await expect(page.locator('.sim-verdict__reason')).toHaveText('Scenario 13');
  fail = true; await wind.fill('14');
  await expect(page.locator('.sim-result').getByRole('alert')).toContainText('Simulation unavailable');
  await expect(page.locator('.sim-verdict')).toHaveCount(0);
  fail = false;
  await page.getByRole('button', { name: 'Retry simulation', exact: true }).click();
  await expect(page.locator('.sim-verdict__reason')).toHaveText('Scenario 14');
  await expect(page.locator('.sim-result').getByRole('alert')).toHaveCount(0);
  await expect(wind).toHaveValue('14');
});

// Settings, Radar: two lists built from the shared switch. "When the map opens" lists only the
// sources the map offers, so no switch on the page does nothing.
for (const width of [390, 1440]) test(`Settings, Radar is two lists of switches at ${width}px`, async ({ page }) => {
  await page.setViewportSize({ width, height: 900 });
  await ready(page, '/settings/radar');
  const start = page.locator('section.panel').filter({ has: page.getByRole('heading', { name: 'When the map opens', exact: true }) });
  const sources = page.locator('section.panel').filter({ has: page.getByRole('heading', { name: 'Radar sources', exact: true }) });
  const mode = sources.getByRole('radiogroup', { name: 'Which radar sources the map offers' });
  // The lists are there once the settings have loaded; Save is there once one of them has changed.
  const bar = page.getByRole('region', { name: 'Unsaved changes' });
  await expect(start.getByRole('switch').first()).toBeVisible();
  await expect(bar).toHaveCount(0);
  // The old page's pill cloud and status card are gone.
  await expect(page.locator('.radar-settings__chip, .toggle-pill, .ha-hero')).toHaveCount(0);

  // Recommended: plain rows, no control. Custom: a switch per source.
  await mode.getByRole('radio', { name: 'Recommended', exact: true }).click();
  await expect(sources.getByRole('switch')).toHaveCount(0);
  await expect(sources.locator('.radar-settings__source').first()).toBeVisible();
  await mode.getByRole('radio', { name: 'Custom', exact: true }).click();
  await expect(sources.getByRole('heading', { name: 'Recommended for your location', exact: true })).toBeVisible();
  const offered = sources.getByRole('switch', { checked: true });
  const layers = start.getByRole('list', { name: 'Radar layers' }).getByRole('switch');
  const before = await offered.count();
  // The demo's location has both animated sources (LibreWXR, then RainViewer) and two more.
  expect(before).toBeGreaterThan(2);
  // The map animates one source and keeps a second as its backup, which has no layer: no switch for it.
  await expect(start.getByRole('switch', { name: /LibreWXR/ })).toHaveCount(1);
  await expect(start.getByRole('switch', { name: /RainViewer/ })).toHaveCount(0);
  await expect(layers).toHaveCount(before - 1);

  // A switch flips.
  const first = layers.first();
  const was = await first.getAttribute('aria-checked');
  await first.click();
  await expect(first).toHaveAttribute('aria-checked', was === 'true' ? 'false' : 'true');
  // With LibreWXR off, RainViewer is the animated source and takes its place.
  await sources.getByRole('switch', { name: /LibreWXR/ }).click();
  await expect(start.getByRole('switch', { name: /RainViewer/ })).toHaveCount(1);
  await expect(start.getByRole('switch', { name: /LibreWXR/ })).toHaveCount(0);
  await expect(layers).toHaveCount(before - 1);
  // A source switched off leaves "When the map opens".
  await sources.getByRole('switch', { name: /RainViewer/ }).click();
  await expect(layers).toHaveCount(before - 2);

  // An empty custom list cannot be saved, and the page says why.
  for (let left = before - 2; left > 0; left--) await offered.first().click();
  await expect(sources.getByRole('alert')).toContainText('Switch on at least one source');
  await expect(start.getByText('No radar source is switched on under Radar sources.')).toBeVisible();
  await expect(layers).toHaveCount(0);
  await bar.getByRole('button', { name: 'Save changes', exact: true }).click();
  await expect(bar.getByRole('alert')).toHaveText('Switch on at least one source, or choose Recommended.');
  await sources.getByRole('switch').first().click();
  await expect(sources.getByRole('alert')).toHaveCount(0);
  await expect(bar.getByRole('alert')).toHaveCount(0);
  // Discard puts the page back as it came.
  await bar.getByRole('button', { name: 'Discard', exact: true }).click();
  await expect(bar).toHaveCount(0);
  await expect(first).toHaveAttribute('aria-checked', was!);
  await mode.getByRole('radio', { name: 'Custom', exact: true }).click();

  await readable(page);
  await page.screenshot({ path: test.info().outputPath(`radar-settings-${width}.png`), fullPage: true });
});

// Both lists are stored in the catalog's order, whatever order the switches were pressed in, and
// Recommended is stored as an empty list of sources. The rest of the document goes back as it came.
test('Settings, Radar saves its two lists in catalog order and nothing else', async ({ page }) => {
  let saved: any = {
    deployment: { name: 'Test yard', location: { lat: 39.8, lon: -98.6 } },
    sources: [{ id: 'forecast', kind: 'open_meteo', enabled: true, config: { include_radar: true } }],
    zones: [{ slug: 'front', name: 'Front' }],
    ui: { units: 'metric', radar: { providers: ['rainviewer', 'dwd_de'], default_layers: ['wind', 'nexrad_iem', 'librewxr'], keep_tiles: false } },
  };
  const before = structuredClone(saved);
  const stored = (providers: string[], default_layers: string[]) =>
    ({ ...before, ui: { ...before.ui, radar: { ...before.ui.radar, providers, default_layers } } });
  let writes = 0;
  await page.route(/\/api\/(v1\/)?config$/, async route => {
    if (route.request().method() === 'PUT') {
      saved = route.request().postDataJSON();
      writes++;
      return route.fulfill({ json: { ok: true, restart_required: false, restart_reasons: [] } });
    }
    return route.fulfill({ json: saved });
  });
  await ready(page, '/settings/radar');
  const start = page.locator('section.panel').filter({ has: page.getByRole('heading', { name: 'When the map opens', exact: true }) });
  const sources = page.locator('section.panel').filter({ has: page.getByRole('heading', { name: 'Radar sources', exact: true }) });
  const mode = sources.getByRole('radiogroup', { name: 'Which radar sources the map offers' });
  const save = page.getByRole('button', { name: 'Save changes', exact: true });
  await expect(mode.getByRole('radio', { name: 'Custom', exact: true })).toHaveAttribute('aria-checked', 'true');
  // A switch flipped there and back is no change.
  for (const there of [1, 0]) {
    await start.getByRole('switch', { name: /^Wind flow/ }).click();
    await expect(save).toHaveCount(there);
  }

  // Recommended: the chosen list is emptied.
  await mode.getByRole('radio', { name: 'Recommended', exact: true }).click();
  await start.getByRole('switch', { name: /nowCOAST/ }).click();
  await save.click();
  await expect.poll(() => writes).toBe(1);
  await expect(save).toHaveCount(0);
  expect(saved).toEqual(stored([], ['librewxr', 'nexrad_iem', 'nowcoast', 'wind']));

  // Custom, from the settings as they are stored now: the menu starts from the recommended four.
  await page.reload();
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  await expect(mode.getByRole('radio', { name: 'Recommended', exact: true })).toHaveAttribute('aria-checked', 'true');
  await mode.getByRole('radio', { name: 'Custom', exact: true }).click();
  await expect(sources.getByRole('switch', { checked: true })).toHaveCount(4);
  for (const name of [/FMI Radar Composite/, /DWD Niederschlagsradar/, /RainViewer/, /IEM NEXRAD/, /RainViewer/]) {
    await sources.getByRole('switch', { name }).click();
  }
  for (const name of [/^Lightning strikes/, /^Precipitation forecast/, /^Wind flow/]) {
    await start.getByRole('switch', { name }).click();
  }
  await save.click();
  await expect.poll(() => writes).toBe(2);
  // A layer whose source is no longer offered keeps its place for the day the source comes back.
  expect(saved).toEqual(stored(
    ['librewxr', 'rainviewer', 'nowcoast', 'dwd_de', 'fmi_fi'],
    ['librewxr', 'nexrad_iem', 'nowcoast', 'precip_forecast', 'lightning_tempest'],
  ));

  // The map this visit opens next offers what was saved, without a reload.
  await expect(save).toHaveCount(0);
  await page.locator(".sidebar a[href='/']:not(.sidebar-brand)").first().click();
  const map = page.locator('#radar-map');
  await expect(map).toHaveAttribute('data-default-layers', 'librewxr,nexrad_iem,nowcoast,precip_forecast,lightning_tempest');
  const offered = await map.evaluate(el => JSON.parse(el.dataset.radarProviders!).map((source: { id: string }) => source.id));
  expect(offered).toEqual(['librewxr', 'rainviewer', 'nowcoast', 'dwd_de', 'fmi_fi']);
});

// A switch is flipped where it stands: the lists are drawn again, the page does not move.
for (const width of [390, 1440]) test(`Settings, Radar stays where it is when a switch flips at ${width}px`, async ({ page }) => {
  await page.setViewportSize({ width, height: 600 });
  await ready(page, '/settings/radar');
  const start = page.locator('section.panel').filter({ has: page.getByRole('heading', { name: 'When the map opens', exact: true }) });
  const sources = page.locator('section.panel').filter({ has: page.getByRole('heading', { name: 'Radar sources', exact: true }) });
  await sources.getByRole('radio', { name: 'Custom', exact: true }).click();
  // A typeface that arrives between the two measurements would move the page by itself.
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  // RainViewer is LibreWXR's backup here and has no layer of its own, so no row comes or goes.
  await expect(sources.getByRole('switch', { name: /LibreWXR/ })).toHaveAttribute('aria-checked', 'true');
  for (const flip of [
    start.getByRole('switch', { name: /^Wind flow/ }),
    sources.getByRole('switch', { name: /RainViewer/ }),
  ]) {
    await flip.evaluate(el => el.scrollIntoView({ block: 'center', behavior: 'instant' }));
    const at = await page.evaluate(() => scrollY);
    expect(at).toBeGreaterThan(0);
    const was = await flip.getAttribute('aria-checked');
    await flip.click();
    await expect(flip).toHaveAttribute('aria-checked', was === 'true' ? 'false' : 'true');
    await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
    expect(await page.evaluate(() => scrollY)).toBe(at);
  }
});
