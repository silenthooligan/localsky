import { test, expect, Page } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';
import { taken } from './fixtures/settled';

test.use({ serviceWorkers: 'block', contextOptions: { reducedMotion: 'reduce' }, channel: 'chromium', launchOptions: {
  // The isolated CI fixture uses a Docker HTTP hostname. Expose browser push
  // APIs for mocks only; no real permission prompt or subscription is used.
  // Full Chromium honors this flag; the separate headless shell does not.
  args: [
    `--unsafely-treat-insecure-origin-as-secure=${new URL(process.env.BASE_URL ?? 'http://localhost:8091').origin}`,
    ...(process.env.CI ? ['--no-sandbox', '--disable-dev-shm-usage'] : []),
  ],
} });

async function device(page: Page, style = 'field', theme = 'dark', connected = true) {
  await page.addInitScript(({ style, theme, connected }) => {
    localStorage.setItem('style', style); localStorage.setItem('theme', theme);
    Object.defineProperty(Notification, 'permission', { configurable: true, get: () => 'granted' });
    const sub = Object.create(PushSubscription.prototype);
    Object.defineProperties(sub, {
      endpoint: { value: 'https://push.example/this-device' },
      getKey: { value: () => new Uint8Array([1, 2, 3]).buffer },
    });
    const reg = Object.create(ServiceWorkerRegistration.prototype);
    Object.defineProperty(reg, 'pushManager', { value: { getSubscription: async () => connected ? sub : null } });
    Object.defineProperty(ServiceWorkerContainer.prototype, 'ready', { get: () => Promise.resolve(reg) });
  }, { style, theme, connected });
  let saved: any = {
    enabled: true,
    events: ['watering_started', 'watering_finished', 'watering_problem', 'urgent_equipment', 'soil_sensor', 'weather_source', 'configuration'],
    quiet_hours: { enabled: true, start: '22:00', end: '07:00', allow_urgent: true },
    daily_outlook: { enabled: false, time: '09:00' },
  };
  let writes = 0, fail = false;
  await page.route(/\/api\/(v1\/)?push\/status$/, route => route.fulfill({ json: { ready: true, enabled: true, timezone: 'America/New_York' } }));
  await page.route(/\/api\/(v1\/)?push\/preferences(?:\/read)?$/, route => {
    const body = route.request().postDataJSON();
    expect(body.endpoint).toBe('https://push.example/this-device');
    expect(body.keys).toEqual({ p256dh: 'AQID', auth: 'AQID' });
    if (!route.request().url().endsWith('/read')) {
      writes++;
      if (fail) return route.fulfill({ status: 503, json: { error: 'Notification storage is unavailable.' } });
      saved = body.preferences;
    }
    return route.fulfill({ json: { preferences: saved } });
  });
  await page.route(/\/api\/(v1\/)?config$/, route => {
    expect(route.request().method()).toBe('GET');
    return route.fulfill({ json: { notifications: {} } });
  });
  return { saved: () => saved, writes: () => writes, fail: (value: boolean) => { fail = value; } };
}

// The page's one Save, in the page only while something is unsaved.
const saveBar = (page: Page) => page.getByRole('region', { name: 'Unsaved changes' });
const savedToast = (page: Page) => page.locator('.ui-toast-viewport').getByText('Saved. No restart needed.', { exact: true });

async function open(page: Page) {
  await page.goto('/settings/notifications');
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  await expect(page.getByRole('switch', { name: /^Notifications on this device/ })).toHaveAttribute('aria-checked', 'true');
}

test('device settings retain choices, reject quiet-hour summaries and surface failed saves', async ({ page }) => {
  const fixture = await device(page);
  await open(page);
  const bar = saveBar(page);
  const save = bar.getByRole('button', { name: 'Save changes', exact: true });
  await expect(bar).toHaveCount(0);
  await expect(page.getByLabel('Quiet hours start')).toHaveValue('22:00');
  await expect(page.getByRole('switch', { name: /^Urgent alerts during quiet hours/ })).toHaveAttribute('aria-checked', 'true');
  await page.getByRole('switch', { name: /^High wind/ }).click();
  await page.getByRole('switch', { name: /^Daily watering outlook on this device/ }).click();
  await page.getByLabel('Device outlook time').fill('00:00');
  await save.click();
  await expect(bar.getByRole('alert')).toHaveText("This device's choices were not saved: Choose a daily outlook time outside quiet hours.");
  expect(fixture.writes()).toBe(0);
  // The sentence goes with the next change.
  await page.getByLabel('Device outlook time').fill('09:30');
  await expect(bar.getByRole('alert')).toHaveCount(0);
  await expect(bar.getByText('Unsaved changes', { exact: true })).toBeVisible();
  fixture.fail(true);
  await save.press('Enter');
  await expect(bar.getByRole('alert')).toHaveText("This device's choices were not saved: Notification storage is unavailable.");
  // Disabled while it ran, and the keyboard is still on it.
  await expect(save).toBeEnabled();
  await expect(save).toBeFocused();
  fixture.fail(false);
  await save.click();
  await expect(bar).toHaveCount(0);
  await expect(savedToast(page)).toHaveCount(1);
  expect(fixture.saved().events).toContain('wind');
  expect(fixture.saved().daily_outlook).toEqual({ enabled: true, time: '09:30' });
  await page.reload();
  await expect(page.getByRole('switch', { name: /^High wind/ })).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByLabel('Device outlook time')).toHaveValue('09:30');
  await expect(bar).toHaveCount(0);
});

for (const style of ['field', 'slate', 'classic']) for (const theme of ['light', 'dark']) {
  const width = theme === 'light' ? 1440 : (style === 'field' ? 320 : 390);
  test(`device choices are readable and accessible: ${style} ${theme} ${width}px`, async ({ page }) => {
    const errors: string[] = []; page.on('pageerror', e => errors.push(e.message));
    await page.setViewportSize({ width, height: 900 });
    await device(page, style, theme);
    await open(page);
    await page.evaluate(() => document.fonts.ready);
    await page.evaluate(async () => { await Promise.all(document.getAnimations().filter(a => a.effect?.getComputedTiming().endTime !== Infinity).map(a => a.finished.catch(() => {}))); });
    expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)).toBe(false);
    const axe = await new AxeBuilder({ page }).include('.pwa-preferences').withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
    expect(axe.violations.filter(v => ['serious', 'critical'].includes(v.impact ?? ''))).toEqual([]);
    expect(errors).toEqual([]);
    await page.screenshot({ path: `test-results/notifications-${style}-${theme}-${width}.png`, fullPage: true });
  });
}

test('failed preference reads do not expose editable defaults', async ({ page }) => {
  await device(page);
  await page.route(/\/api\/(v1\/)?push\/preferences\/read$/, route => route.fulfill({ status: 503, json: { error: 'Notification storage is unavailable.' } }));
  await page.goto('/settings/notifications');
  await expect(page.locator('.pwa-preferences__error')).toContainText('storage is unavailable');
  await expect(page.getByRole('switch', { name: /^Notifications on this device/ })).toHaveCount(0);
  await expect(saveBar(page)).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Check again', exact: true })).toBeEnabled();
});

test('device and shared switch labels remain distinct on one page', async ({ page }) => {
  await device(page);
  await open(page);
  const shared = page.locator('.notify-shared');
  await expect(shared.getByRole('switch', { name: /^Send push alerts/ })).toHaveAttribute('aria-checked', 'true');
  await shared.locator('.ui-toggle, label').getByText('Daily outlook for ntfy and Slack', { exact: true }).click();
  await expect(shared.getByRole('switch', { name: /^Daily outlook for ntfy and Slack/ })).toHaveAttribute('aria-checked', 'true');
  await expect(page.getByRole('switch', { name: /^Notifications on this device/ })).toHaveAttribute('aria-checked', 'true');
  await shared.getByText('Send push alerts', { exact: true }).click();
  await expect(shared.getByRole('switch', { name: /^Send push alerts/ })).toHaveAttribute('aria-checked', 'false');
  await expect(page.getByRole('switch', { name: /^Quiet hours/ })).toHaveAttribute('aria-checked', 'true');
  const ids = await page.getByRole('switch').evaluateAll(elements => elements.map(e => e.id));
  expect(new Set(ids).size).toBe(ids.length);
  const axe = await new AxeBuilder({ page }).include('.settings-page').withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
  expect(axe.violations.filter(v => ['serious', 'critical'].includes(v.impact ?? ''))).toEqual([]);
});

test('an insecure browser explains the requirement without offering a broken connection action', async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 900 });
  await device(page);
  await page.addInitScript(() => Object.defineProperty(window, 'isSecureContext', { value: false }));
  await page.goto('/settings/notifications');
  await expect(page.getByText('Notifications need a secure address. Open LocalSky by its https address.', { exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Connect this device', exact: true })).toHaveCount(0);
  await expect(page.getByRole('switch', { name: /^Notifications on this device/ })).toHaveCount(0);
  await expect(page.getByRole('switch', { name: /^Send push alerts/ })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)).toBe(false);
});

// What the browser itself decides about notifications from this address, which
// a test can change the way its owner does. Asking gets no answer: the question
// is closed.
async function permission(page: Page, first: NotificationPermission) {
  await page.addInitScript(first => {
    const w = window as any, record = new EventTarget();
    w.__permission = first; w.__asked = 0;
    w.__announce = () => record.dispatchEvent(new Event('change'));
    Object.defineProperty(Notification, 'permission', { configurable: true, get: () => w.__permission });
    Object.defineProperty(Notification, 'requestPermission', { value: async () => { w.__asked++; return w.__permission; } });
    Object.defineProperty(Permissions.prototype, 'query', { value: async () => record });
  }, first);
}
const thisDevice = (page: Page) => page.getByRole('region', { name: "This device's notifications", exact: true });
const steps = (page: Page) => thisDevice(page).locator('.pwa-preferences__steps li');
const BLOCKED = 'This browser is blocking notifications from LocalSky.';

for (const [how, notice] of [
  ['the browser announces it', () => (window as any).__announce()],
  ['somebody comes back to the page', () => window.dispatchEvent(new Event('focus'))],
] as const) test(`a blocked browser says where to allow notifications, and the page notices when ${how}`, async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await device(page);
  await permission(page, 'denied');
  await page.goto('/settings/notifications');
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  const own = thisDevice(page);
  await expect(own.getByText(BLOCKED, { exact: true })).toBeVisible();
  await expect(own.getByText('Blocked', { exact: true })).toBeVisible();
  await expect(steps(page)).toHaveText([
    'Click the icon to the left of the address.',
    'Turn on Notifications, or set them to Allow.',
  ]);
  // Asking would do nothing, so it is not offered.
  await expect(own.getByRole('button', { name: 'Connect this device', exact: true })).toHaveCount(0);
  await expect(own.locator('.notify-test')).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)).toBe(false);
  const axe = await new AxeBuilder({ page }).include('.pwa-preferences').withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
  expect(axe.violations.filter(v => ['serious', 'critical'].includes(v.impact ?? ''))).toEqual([]);
  await own.screenshot({ path: `test-results/notifications-blocked-${how.split(' ')[1]}.png` });

  const choices = page.getByRole('switch', { name: /^Notifications on this device/ });
  await page.evaluate(() => { (window as any).__permission = 'granted'; });
  await page.evaluate(notice);
  await expect(choices).toHaveAttribute('aria-checked', 'true');
  await expect(own.getByText(BLOCKED, { exact: true })).toHaveCount(0);
  await expect(steps(page)).toHaveCount(0);
  // And back: blocked somewhere else while the page is open.
  await page.evaluate(() => { (window as any).__permission = 'denied'; });
  await page.evaluate(notice);
  await expect(own.getByText(BLOCKED, { exact: true })).toBeVisible();
  await expect(choices).toHaveCount(0);
});

test('a closed question says so and can be asked again', async ({ page }) => {
  await device(page, 'field', 'dark', false);
  await permission(page, 'default');
  await page.goto('/settings/notifications');
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  const own = thisDevice(page);
  const connect = own.getByRole('button', { name: 'Connect this device', exact: true });
  await expect(connect).toBeEnabled();
  await expect(steps(page)).toHaveCount(0);
  for (const asked of [1, 2]) {
    await connect.click();
    await expect.poll(() => page.evaluate(() => (window as any).__asked)).toBe(asked);
    await expect(own.getByRole('status')).toContainText("The browser's question was closed without an answer. Press Connect this device and choose Allow this time.");
    await expect(connect).toBeEnabled();
  }
  await expect(steps(page)).toHaveCount(2);
  await expect(own.getByRole('alert')).toHaveCount(0);
});

test('a connected device can send itself a test', async ({ page }) => {
  const fixture = await device(page);
  const sent: any[] = [];
  let answer: Answer = { status: 200, json: { ok: true } };
  await page.route(/\/api\/v1\/push\/test$/, route => {
    expect(route.request().method()).toBe('POST');
    sent.push(route.request().postDataJSON());
    return route.fulfill(answer);
  });
  await open(page);
  const own = thisDevice(page);
  const button = testButton(own);
  const status = own.locator('.notify-test').getByRole('status');
  await expect(button).toBeEnabled();
  await button.dblclick();
  await expect(status).toHaveText('Sent. Look for "LocalSky test" in this device\'s notifications.');
  // To this browser's own subscription, once, and nothing was saved.
  expect(sent).toEqual([{ endpoint: 'https://push.example/this-device', keys: { p256dh: 'AQID', auth: 'AQID' } }]);
  expect(fixture.writes()).toBe(0);
  await expect(page.locator('.settings-page .btn--primary')).toHaveCount(0);
  await own.locator('.panel').first().screenshot({ path: 'test-results/notifications-device-test.png' });

  const gone = 'This device is not connected any more. Press Disconnect, then connect it again.';
  answer = { status: 404, json: { error: 'device_not_connected', detail: gone } };
  await button.click();
  await expect(status).toHaveText(gone);
  await expect(button).toBeEnabled();
});

// The shared channels: "Send test notification", the ntfy access token and the
// address checks. Every request is answered here, so nothing leaves the browser.
type Answer = { status: number; json: unknown };
const SENT = 'Sent. Look for "LocalSky test" in ntfy.';
const REFUSED: Answer = { status: 502, json: {
  error: 'notification_test_failed', channel: 'ntfy',
  detail: 'ntfy refused the access token. Enter a token that may write to this topic.',
  diagnostic: { failure: { code: 'LS_HTTP_401', http_status: 401 } },
} };

async function channels(page: Page, notifications: any, width = 1280) {
  await page.setViewportSize({ width, height: 900 });
  const own = await device(page);
  let stored = notifications;
  const saves: any[] = [];
  let refused: Answer | undefined;
  await page.route(/\/api\/(v1\/)?config$/, route => {
    if (route.request().method() === 'GET') return route.fulfill({ json: { notifications: stored } });
    if (refused) return route.fulfill(refused);
    const next = route.request().postDataJSON().notifications;
    saves.push(next);
    stored = next;
    return route.fulfill({ json: { restart_required: false } });
  });
  const sent: any[] = [];
  let answer: Answer = { status: 200, json: { ok: true, channel: 'ntfy' } };
  let gate: Promise<void> = Promise.resolve();
  await page.route(/\/api\/v1\/notifications\/test$/, async route => {
    expect(route.request().method()).toBe('POST');
    sent.push(route.request().postDataJSON());
    await gate;
    return route.fulfill(answer);
  });
  await open(page);
  const shared = page.locator('.notify-shared');
  // A control of the form: Playwright reads a fieldset as enabled always.
  await expect(shared.getByRole('switch', { name: /^Send push alerts/ })).toBeEnabled();
  const bar = saveBar(page);
  await expect(bar).toHaveCount(0);
  const panel = (title: string) => shared.locator('.panel').filter({ has: page.getByRole('heading', { name: title, exact: true }) });
  return {
    shared, bar, save: bar.getByRole('button', { name: 'Save changes', exact: true }), sent, saves, ntfy: panel('ntfy'), slack: panel('Slack'),
    discard: bar.getByRole('button', { name: 'Discard', exact: true }), mqtt: panel('Home Assistant over MQTT'),
    device: own,
    // What a save of the shared channels gets instead of an answer.
    refuse: (next?: Answer) => { refused = next; },
    answer: (next: Answer) => { answer = next; },
    // Hold the next answers until the returned function runs.
    hold: () => { let release = () => {}; gate = new Promise(done => { release = done; }); return release; },
  };
}

const testButton = (panel: ReturnType<Page['locator']>) => panel.locator('.notify-test button');

async function shot(page: Page, panel: ReturnType<Page['locator']>, name: string) {
  expect(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth)).toBe(false);
  // The demo banner, the tab bar and the feedback pill are fixed on top of the page.
  await panel.screenshot({ path: `test-results/channel-test-${name}.png`,
    style: 'html::after, .mobile-tab-bar, .ui-save-bar, .beta-fb__pill { visibility: hidden !important; }' });
}

const savedNtfy = { ntfy: { base_url: 'https://ntfy.example', topic: 'lawn', auth_token: '***redacted***' } };

test('a test notification sends once, keeps the button in place and says where to look', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  const button = testButton(f.ntfy);
  await expect(button).toBeEnabled();
  const before = await button.boundingBox();
  const release = f.hold();
  await button.dblclick();
  await expect(button).toBeDisabled();
  await expect(button).toHaveText(/Sending\.\.\./);
  await expect(button.getByText('Sending...', { exact: true })).toBeVisible();
  expect((await button.boundingBox())!.width).toBeCloseTo(before!.width, 0);
  await shot(page, f.ntfy, 'sending');
  release();
  await expect(f.ntfy.getByRole('status')).toHaveText(SENT);
  await expect(button).toBeEnabled();
  expect(f.sent).toEqual([{ channel: 'ntfy', ntfy: savedNtfy.ntfy }]);
  expect(f.saves).toEqual([]);
  // The result sits directly below the button it belongs to.
  const result = (await f.ntfy.locator('.notify-test__result').boundingBox())!;
  const after = (await button.boundingBox())!;
  expect(result.y).toBeGreaterThanOrEqual(after.y + after.height);
  expect(result.y - after.y - after.height).toBeLessThan(32);
  // Nothing is unsaved, so nothing on the page is filled.
  await expect(page.locator('.settings-page .btn--primary')).toHaveCount(0);
  await shot(page, f.ntfy, 'success');
  await shot(page, f.shared, 'section');
  // The result describes the values it was sent with.
  await f.ntfy.getByLabel('Topic', { exact: true }).fill('garden');
  await expect(f.ntfy.locator('.notify-test__result')).toHaveCount(0);
  await expect(page.locator('.settings-page .btn--primary')).toHaveText(['Save changes']);
});

test('an untrusted certificate explains the fix and links to the guide', async ({ page }) => {
  const f = await channels(page, savedNtfy, 390);
  f.answer({ status: 502, json: {
    error: 'notification_test_failed', channel: 'ntfy',
    detail: "The server's certificate is not signed by an authority this LocalSky trusts. If you run your own authority, mount its root certificate and set LOCALSKY_EXTRA_CA_CERTS.",
    diagnostic: { failure: { code: 'LS_TLS_CERTIFICATE', tls_reason: 'unknown_issuer' } },
  } });
  await testButton(f.ntfy).click();
  const status = f.ntfy.getByRole('status');
  await expect(status).toContainText('LOCALSKY_EXTRA_CA_CERTS');
  await expect(status).toContainText('LS_TLS_CERTIFICATE (unknown_issuer)');
  await expect(status.getByRole('link')).toHaveAttribute('href', /\/docs\/notifications#your-own-certificate-authority$/);
  const axe = await new AxeBuilder({ page }).include('.notify-shared').withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
  expect(axe.violations.filter(v => ['serious', 'critical'].includes(v.impact ?? ''))).toEqual([]);
  await shot(page, f.ntfy, 'untrusted-certificate-390');
});

test('a refused token and an unreachable LocalSky read as different failures', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  f.answer(REFUSED);
  await testButton(f.ntfy).click();
  const status = f.ntfy.getByRole('status');
  await expect(status).toContainText('ntfy refused the access token.');
  await expect(status).toContainText('LS_HTTP_401');
  await expect(status.getByRole('link')).toHaveCount(0);
  await shot(page, f.ntfy, 'refused-token');
  await page.route(/\/api\/v1\/notifications\/test$/, route => route.abort());
  await testButton(f.ntfy).click();
  await expect(status).toContainText('could not reach LocalSky');
  await expect(testButton(f.ntfy)).toBeEnabled();
});

test('the test buttons say what they are waiting for', async ({ page }) => {
  const f = await channels(page, {}, 390);
  await expect(testButton(f.ntfy)).toBeDisabled();
  await expect(f.ntfy.getByText('Enter a base URL and a topic to send a test.', { exact: true })).toBeVisible();
  await expect(testButton(f.slack)).toBeDisabled();
  await expect(f.slack.getByText('Enter a webhook URL to send a test.', { exact: true })).toBeVisible();
  await shot(page, f.ntfy, 'disabled-390');
  const url = f.ntfy.getByLabel('Base URL', { exact: true });
  await f.ntfy.getByLabel('Topic', { exact: true }).fill('lawn');
  await url.fill('ntfy.example');
  // Judged when the field loses focus, not while the user types.
  await expect(f.ntfy.getByRole('alert')).toHaveCount(0);
  await url.blur();
  await expect(f.ntfy.getByRole('alert')).toContainText('starting with http:// or https://');
  await expect(url).toHaveAttribute('aria-invalid', 'true');
  await expect(testButton(f.ntfy)).toBeDisabled();
  await shot(page, f.ntfy, 'address-error-390');
  await f.save.click();
  await expect(f.bar.getByText('The shared channels were not saved: Correct the address marked above.', { exact: true })).toBeVisible();
  expect(f.saves).toEqual([]);
  await url.fill('https://ntfy.example');
  await expect(f.ntfy.getByRole('alert')).toHaveCount(0);
  await expect(testButton(f.ntfy)).toBeEnabled();
  expect(f.sent).toEqual([]);
});

test('a saved ntfy token is kept, replaced and removed', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  const token = f.ntfy.getByLabel('Access token (optional)', { exact: true });
  const topic = f.ntfy.getByLabel('Topic', { exact: true });
  const hint = f.ntfy.getByText('A token is saved. Type a new one to replace it.', { exact: true });
  await expect(token).toHaveValue('');
  await expect(token).toHaveAttribute('type', 'password');
  await expect(hint).toBeVisible();
  await shot(page, f.ntfy, 'token-saved');
  await topic.fill('garden');
  await f.save.click();
  await expect.poll(() => f.saves.length).toBe(1);
  expect(f.saves[0].ntfy.auth_token).toBe('***redacted***');
  await expect(f.bar).toHaveCount(0);
  // Discard puts back what was saved last, not what the page loaded with.
  await topic.fill('patio');
  await expect(f.bar).toContainText('Unsaved changes');
  await f.bar.getByRole('button', { name: 'Discard', exact: true }).click();
  await expect(topic).toHaveValue('garden');
  await expect(f.bar).toHaveCount(0);

  await token.fill('tk_example-replacement');
  await expect(hint).toHaveCount(0);
  await testButton(f.ntfy).click();
  await expect(f.ntfy.getByRole('status')).toHaveText(SENT);
  expect(f.sent[0].ntfy.auth_token).toBe('tk_example-replacement');
  await f.save.click();
  await expect.poll(() => f.saves.length).toBe(2);
  expect(f.saves[1].ntfy.auth_token).toBe('tk_example-replacement');
  await expect(token).toHaveValue('');
  await expect(hint).toBeVisible();

  await f.ntfy.getByRole('button', { name: 'Remove token', exact: true }).click();
  await expect(f.ntfy.getByText('The saved token is removed when you save.', { exact: true })).toBeVisible();
  await expect(f.ntfy.getByRole('button', { name: 'Keep token', exact: true })).toBeVisible();
  await shot(page, f.ntfy, 'token-removing');
  expect(f.saves.length).toBe(2);
  await f.save.click();
  await expect.poll(() => f.saves.length).toBe(3);
  expect(f.saves[2].ntfy.auth_token).toBeNull();
  await expect(f.ntfy.getByRole('button', { name: 'Remove token', exact: true })).toHaveCount(0);
  await expect(f.ntfy.getByRole('button', { name: 'Keep token', exact: true })).toHaveCount(0);
});

for (const width of [1280, 390]) {
  test(`redirects, running tests and a loaded authority explain themselves at ${width}px`, async ({ page }) => {
    const f = await channels(page, savedNtfy, width);
    const status = f.ntfy.getByRole('status');
    // No result moves the page sideways, however long it is.
    const place = async () => {
      const [panel, button] = [(await f.ntfy.boundingBox())!, (await testButton(f.ntfy).boundingBox())!];
      return [panel.x, panel.width, button.x, button.width].map(Math.round);
    };
    const before = await place();
    const failed = (detail: string, failure: object): Answer => ({ status: 502, json: {
      error: 'notification_test_failed', channel: 'ntfy', detail, diagnostic: { failure },
    } });
    f.answer(failed('ntfy.example:80 sent LocalSky on to another address, and a test does not follow. Enter https://ntfy.example as the base URL, then test again.',
      { code: 'LS_HTTP_REDIRECT', http_status: 308 }));
    await testButton(f.ntfy).click();
    await expect(status).toContainText('Enter https://ntfy.example as the base URL');
    await expect(status).toContainText('LS_HTTP_REDIRECT');
    expect(await place()).toEqual(before);
    await shot(page, f.ntfy, `redirect-${width}`);

    const running = 'A test is already on its way. Wait for its result, then send another.';
    f.answer({ status: 429, json: { error: 'notification_test_running', channel: 'ntfy', detail: running } });
    await testButton(f.ntfy).click();
    await expect(status).toHaveText(running);
    // Nothing failed, so it does not look like a failure.
    await expect(f.ntfy.locator('.setup-result--err')).toHaveCount(0);
    await expect(testButton(f.ntfy)).toBeEnabled();
    expect(await place()).toEqual(before);
    await shot(page, f.ntfy, `running-${width}`);

    f.answer(failed("The server's certificate is not signed by an authority this LocalSky trusts, although /certs/my-ca.pem is loaded (1 certificate). Check that the file holds the authority that issued the server's certificate, and that the server sends its intermediate certificates.",
      { code: 'LS_TLS_CERTIFICATE', tls_reason: 'unknown_issuer' }));
    await testButton(f.ntfy).click();
    await expect(status).toContainText('/certs/my-ca.pem is loaded (1 certificate)');
    await expect(status.getByRole('link')).toBeVisible();
    expect(await place()).toEqual(before);
    await shot(page, f.ntfy, `loaded-authority-${width}`);
  });

  test(`a saved token does not follow a changed address at ${width}px`, async ({ page }) => {
    const f = await channels(page, savedNtfy, width);
    const url = f.ntfy.getByLabel('Base URL', { exact: true });
    const token = f.ntfy.getByLabel('Access token (optional)', { exact: true });
    const kept = f.ntfy.getByText('A token is saved. Type a new one to replace it.', { exact: true });
    const going = f.ntfy.getByText('The saved token is removed when you save, because the address changed. Enter it again for the new server.', { exact: true });
    const gone = f.ntfy.getByText('The saved token was removed because the address changed. Enter it again for the new server.', { exact: true });

    const before = (await f.ntfy.boundingBox())!.width;
    await url.fill('https://new.example');
    await expect(going).toBeVisible();
    expect((await f.ntfy.boundingBox())!.width).toBeCloseTo(before, 0);
    await expect(f.ntfy.getByRole('button', { name: 'Remove token', exact: true })).toHaveCount(0);
    await shot(page, f.ntfy, `token-moved-${width}`);
    // The old address, with or without a slash at the end, still has its token.
    await url.fill('https://ntfy.example/');
    await expect(kept).toBeVisible();
    await f.ntfy.getByLabel('Topic', { exact: true }).fill('garden');
    await f.save.click();
    await expect.poll(() => f.saves.length).toBe(1);
    expect(f.saves[0].ntfy).toEqual({ base_url: 'https://ntfy.example/', topic: 'garden', auth_token: '***redacted***' });
    await expect(f.bar).toHaveCount(0);

    // A test carries what a save would store.
    await url.fill('https://new.example');
    await testButton(f.ntfy).click();
    await expect(f.ntfy.getByRole('status')).toHaveText(SENT);
    expect(f.sent).toEqual([{ channel: 'ntfy', ntfy: { base_url: 'https://new.example', topic: 'garden', auth_token: null } }]);
    await f.save.click();
    await expect.poll(() => f.saves.length).toBe(2);
    expect(f.saves[1].ntfy).toEqual({ base_url: 'https://new.example', topic: 'garden', auth_token: null });
    await expect(gone).toBeVisible();
    await shot(page, f.ntfy, `token-gone-${width}`);

    await token.fill('tk_example-new-server');
    await expect(gone).toHaveCount(0);
    await f.save.click();
    await expect.poll(() => f.saves.length).toBe(3);
    expect(f.saves[2].ntfy.auth_token).toBe('tk_example-new-server');
    await expect(kept).toBeVisible();
    // A new address with its own token needs no warning.
    await url.fill('https://third.example');
    await token.fill('tk_example-third');
    await f.save.click();
    await expect.poll(() => f.saves.length).toBe(4);
    expect(f.saves[3].ntfy).toEqual({ base_url: 'https://third.example', topic: 'garden', auth_token: 'tk_example-third' });
    await expect(kept).toBeVisible();
  });

  test(`setup decides about a saved token when the step is left at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await page.addInitScript(() => { localStorage.setItem('style', 'field'); localStorage.setItem('theme', 'dark'); });
    let draft = await (await page.request.get('/api/wizard/draft')).json();
    draft.license_accepted = true;
    const broker = { host: 'broker.example', port: 8883, tls: true, username: 'sky', password: '***redacted***',
      discovery_prefix: 'homeassistant', publish_enabled: true, subscribe_enabled: false };
    draft.config.notifications = { ...draft.config.notifications, ntfy: savedNtfy.ntfy, mqtt: broker };
    let puts = 0;
    await page.route('**/api/**', async route => {
      const path = new URL(route.request().url()).pathname.replace('/api/v1/', '/api/');
      if (path === '/api/wizard/draft') {
        if (route.request().method() === 'PUT') { draft = route.request().postDataJSON(); puts++; }
        return route.fulfill({ json: draft });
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
    const stored = () => draft.config.notifications.ntfy;
    await page.goto('/setup/notifications');
    await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
    const url = page.getByLabel('ntfy topic URL', { exact: true });
    const slack = page.getByLabel('Incoming webhook URL', { exact: true });
    const line = page.getByText(/^The saved access token is removed when you leave this step, because the address changed\./);
    await expect(url).toHaveValue('https://ntfy.example/lawn');
    await expect(line).toHaveCount(0);

    // Another topic on the same server is saved at once and keeps the token.
    await url.fill('https://ntfy.example/garden');
    await expect.poll(() => stored().topic).toBe('garden');
    expect(stored().auth_token).toBe('***redacted***');

    // Emptied and typed again, key by key: the entry waits as it is, also
    // when another field is saved meanwhile.
    await url.fill('');
    await url.pressSequentially('https://new.example/lawn');
    await expect(line).toBeVisible();
    const before = puts;
    await slack.fill('https://hooks.slack.example/services/T0/B0/hook');
    await expect.poll(() => puts).toBeGreaterThan(before);
    expect(stored()).toEqual({ base_url: 'https://ntfy.example', topic: 'garden', auth_token: '***redacted***' });
    const panel = page.locator('.panel').filter({ has: page.getByRole('heading', { name: 'ntfy', exact: true }) }).last();
    await shot(page, panel, `setup-token-moved-${width}`);

    // The old address takes it all back.
    await url.fill('https://ntfy.example/garden');
    await expect(line).toHaveCount(0);

    // Another broker starts without the saved one's login; the saved name,
    // typed back, brings it back.
    const host = page.getByLabel('MQTT broker host', { exact: true });
    await host.fill('broker.exampl');
    await expect.poll(() => draft.config.notifications.mqtt).toMatchObject({ host: 'broker.exampl', port: 8883, tls: true, password: null });
    await host.pressSequentially('e');
    await expect.poll(() => draft.config.notifications.mqtt).toEqual(broker);

    // Left with the new address: saved without the token.
    await url.fill('https://new.example/lawn');
    await page.getByRole('link', { name: 'Next', exact: true }).click();
    await expect(page).toHaveURL(/\/setup\/account$/);
    await expect.poll(() => stored()).toEqual({ base_url: 'https://new.example', topic: 'lawn', auth_token: null });
    await page.getByRole('link', { name: 'Back', exact: true }).click();
    await expect(url).toHaveValue('https://new.example/lawn');
    await expect(line).toHaveCount(0);
  });
}

// While the page is open, another window saves a new server with its token and
// another topic. One field was typed here, so the save is refused and the
// current settings are loaded under what was typed.
async function newServerMeanwhile(page: Page, field: string, typed: string) {
  const f = await channels(page, savedNtfy);
  const theirs = { base_url: 'https://new.example', topic: 'pool', auth_token: '***redacted***' };
  await page.route(/\/api\/(v1\/)?config$/, route => route.request().method() === 'GET'
    ? route.fulfill({ json: { notifications: { ntfy: theirs } } })
    : route.fallback());
  await f.ntfy.getByLabel(field, { exact: true }).fill(typed);
  await f.save.click();
  await expect(f.bar.getByRole('alert')).toHaveText('The shared channels were not saved: They were changed somewhere else. What you typed is still here.');
  expect(f.saves).toEqual([]);
  await f.bar.getByRole('button', { name: 'Load the current settings', exact: true }).click();
  await expect(f.ntfy.getByLabel(field, { exact: true })).toHaveValue(typed);
  return f;
}
const tokenGoes = 'The saved token is removed when you save, because the address changed. Enter it again for the new server.';

test('a topic typed over a new server goes to the new server with its token', async ({ page }) => {
  const f = await newServerMeanwhile(page, 'Topic', 'garden');
  await expect(f.ntfy.getByLabel('Base URL', { exact: true })).toHaveValue('https://new.example');
  await expect(f.ntfy.getByText('A token is saved. Type a new one to replace it.', { exact: true })).toBeVisible();
  await expect(f.ntfy.getByText(tokenGoes, { exact: true })).toHaveCount(0);
  await f.save.click();
  await expect(f.bar).toHaveCount(0);
  expect(f.saves.map(s => s.ntfy)).toEqual([{ base_url: 'https://new.example', topic: 'garden', auth_token: '***redacted***' }]);
});

test('an address typed over a new server does not get the token of that server', async ({ page }) => {
  const f = await newServerMeanwhile(page, 'Base URL', 'https://mine.example');
  await expect(f.ntfy.getByLabel('Topic', { exact: true })).toHaveValue('pool');
  await expect(f.ntfy.getByText(tokenGoes, { exact: true })).toBeVisible();
  await f.save.click();
  await expect(f.bar).toHaveCount(0);
  expect(f.saves.map(s => s.ntfy)).toEqual([{ base_url: 'https://mine.example', topic: 'pool', auth_token: null }]);
});

test('Slack is tested with the keyboard alone and focus stays on the button', async ({ page }) => {
  const f = await channels(page, { slack: { webhook_url: '***redacted***' } }, 390);
  f.answer({ status: 200, json: { ok: true, channel: 'slack' } });
  const button = testButton(f.slack);
  await f.slack.getByLabel('Incoming webhook URL', { exact: true }).focus();
  await page.keyboard.press('Tab');
  await expect(button).toBeFocused();
  // Let the scroll that Tab started come to rest before measuring it.
  const atRest = () => page.evaluate(async () => {
    let last = -1;
    while (last !== window.scrollY) { last = window.scrollY; await new Promise(done => setTimeout(done, 200)); }
    return last;
  });
  const scroll = await atRest();
  await page.keyboard.press('Enter');
  await expect(f.slack.getByRole('status')).toHaveText('Sent. Look for "LocalSky test" in Slack.');
  await expect(button).toBeFocused();
  expect(await atRest()).toBe(scroll);
  expect(f.sent).toEqual([{ channel: 'slack', slack: { webhook_url: '***redacted***' } }]);
  await shot(page, f.slack, 'slack-keyboard-390');
});

const highWind = (page: Page) => page.getByRole('switch', { name: /^High wind/ });

test('one Save covers this device and the shared channels', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  const topic = f.ntfy.getByLabel('Topic', { exact: true });
  // This device alone.
  await highWind(page).click();
  await expect(f.bar).toBeInViewport({ ratio: 1 });
  await f.save.click();
  await expect(f.bar).toHaveCount(0);
  expect(f.device.writes()).toBe(1);
  expect(f.device.saved().events).toContain('wind');
  expect(f.saves).toEqual([]);
  // Both, with one word about it.
  await page.reload();
  await expect(topic).toHaveValue('lawn');
  await highWind(page).click();
  await topic.fill('garden');
  await f.save.click();
  await expect(f.bar).toHaveCount(0);
  await expect(savedToast(page)).toHaveCount(1);
  expect(f.device.writes()).toBe(2);
  expect(f.device.saved().events).not.toContain('wind');
  expect(f.saves.map(s => s.ntfy.topic)).toEqual(['garden']);
  // The shared channels alone.
  await topic.fill('patio');
  await f.save.click();
  await expect.poll(() => f.saves.length).toBe(2);
  await expect(f.bar).toHaveCount(0);
  expect(f.device.writes()).toBe(2);
});

test('a save that half fails names the part and sends only that part again', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  const topic = f.ntfy.getByLabel('Topic', { exact: true });
  const why = f.bar.getByRole('alert');
  await highWind(page).click();
  await topic.fill('garden');
  f.refuse({ status: 500, json: { error: 'config_write_failed', detail: 'The disk is full.' } });
  await f.save.click();
  await expect(why).toHaveText(/^This device's choices were saved\. The shared channels were not: .*The disk is full\./);
  await expect(savedToast(page)).toHaveCount(0);
  expect(f.device.writes()).toBe(1);
  await expect(topic).toHaveValue('garden');
  f.refuse();
  await f.save.click();
  await expect(f.bar).toHaveCount(0);
  expect(f.device.writes()).toBe(1);
  expect(f.saves.length).toBe(1);

  await highWind(page).click();
  await topic.fill('patio');
  f.device.fail(true);
  await f.save.click();
  await expect(why).toHaveText("The shared channels were saved. This device's choices were not: Notification storage is unavailable.");
  expect(f.saves.length).toBe(2);
  f.device.fail(false);
  await f.save.click();
  await expect(f.bar).toHaveCount(0);
  expect(f.saves.length).toBe(2);
  expect(f.device.writes()).toBe(3);

  // An address to correct holds back only the part it is in.
  await highWind(page).click();
  await f.ntfy.getByLabel('Base URL', { exact: true }).fill('ntfy.example');
  await f.save.click();
  await expect(why).toHaveText("This device's choices were saved. The shared channels were not: Correct the address marked above.");
  expect(f.saves.length).toBe(2);
  // Undone by hand: nothing is unsaved, and the page does not say otherwise.
  await f.ntfy.getByLabel('Base URL', { exact: true }).fill('https://ntfy.example');
  await expect(f.bar).toHaveCount(0);
  await expect(page.getByText(/were not/)).toHaveCount(0);
});

test('Discard puts back both parts, a token and an address, also after a failed save', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  const topic = f.ntfy.getByLabel('Topic', { exact: true });
  const url = f.ntfy.getByLabel('Base URL', { exact: true });
  const token = f.ntfy.getByLabel('Access token (optional)', { exact: true });
  const kept = f.ntfy.getByText('A token is saved. Type a new one to replace it.', { exact: true });
  const remove = f.ntfy.getByRole('button', { name: 'Remove token', exact: true });
  const quiet = page.getByLabel('Quiet hours start');
  const discard = async () => {
    await f.discard.click();
    await expect(f.bar).toHaveCount(0);
    await expect(page.getByText(/not saved|were not/)).toHaveCount(0);
  };
  await highWind(page).click();
  await quiet.fill('21:15');
  await topic.fill('garden');
  await discard();
  await expect(highWind(page)).toHaveAttribute('aria-checked', 'false');
  await expect(quiet).toHaveValue('22:00');
  await expect(topic).toHaveValue('lawn');

  // After the server refused it.
  f.refuse({ status: 500, json: { error: 'config_write_failed', detail: 'The disk is full.' } });
  await topic.fill('garden');
  await f.save.click();
  await expect(f.bar.getByRole('alert')).toBeVisible();
  await discard();
  await expect(topic).toHaveValue('lawn');
  f.refuse();

  await token.fill('tk_example-typed');
  await expect(kept).toHaveCount(0);
  await discard();
  await expect(token).toHaveValue('');
  await expect(kept).toBeVisible();

  await remove.click();
  await expect(f.bar).toBeVisible();
  await discard();
  await expect(remove).toBeVisible();
  await expect(kept).toBeVisible();

  await url.fill('new.example');
  await f.save.click();
  await expect(f.ntfy.getByRole('alert')).toBeVisible();
  await discard();
  await expect(url).toHaveValue('https://ntfy.example');
  await expect(f.ntfy.getByRole('alert')).toHaveCount(0);
  await expect(kept).toBeVisible();
  expect(f.saves).toEqual([]);
  expect(f.device.writes()).toBe(0);
});

for (const [width, height, short] of [[1440, 900, false], [390, 844, false], [1440, 900, true]] as const) {
  test(`the save bar does not cover the field being edited at ${width}px${short ? ', on a short page' : ''}`, async ({ page }) => {
    const f = await channels(page, savedNtfy, width);
    // This device takes no room at all.
    if (short) await page.addStyleTag({ content: '.pwa-preferences { display: none; }' });
    await page.setViewportSize({ width, height });
    const topic = f.ntfy.getByLabel('Topic', { exact: true });
    const bottom = async () => { const b = (await topic.boundingBox())!; return b.y + b.height; };
    // The lowest part of the window ends above the phone's own bar.
    const foot = async () => width === 390
      ? (await page.locator('.mobile-tab-bar').boundingBox())!.y : page.viewportSize()!.height;
    await topic.focus();
    // Bring the field there. Where the page is too short for that, the window
    // gets lower until its foot meets the field, so the height of This device
    // does not decide whether this test can start.
    await expect.poll(async () => {
      await page.evaluate(by => scrollBy({ top: by, behavior: 'instant' }), await bottom() - await foot() + 6);
      const above = await foot() - await bottom();
      if (above >= 20) await page.setViewportSize({ width, height: Math.floor(page.viewportSize()!.height - above + 6) });
      return above;
    }).toBeLessThan(20);
    expect(await foot() - await bottom()).toBeGreaterThan(0);
    await expect(f.bar).toHaveCount(0);
    await page.keyboard.type('x');
    await expect(f.bar).toBeInViewport({ ratio: 1 });
    await expect.poll(async () => await bottom() - (await f.bar.boundingBox())!.y).toBeLessThanOrEqual(0);
    await expect(topic).toBeFocused();
    await expect(topic).toHaveValue(/x/);
  });
}

test('the keyboard goes back to the last edited control when the save bar leaves', async ({ page }) => {
  const f = await channels(page, savedNtfy);
  const topic = f.ntfy.getByLabel('Topic', { exact: true });
  await topic.fill('garden');
  await f.discard.press('Enter');
  await expect(f.bar).toHaveCount(0);
  await expect(topic).toBeFocused();
  await page.keyboard.type('x');
  await f.save.press('Enter');
  await expect(f.bar).toHaveCount(0);
  await expect(topic).toBeFocused();
  // This control leaves with the token it removed, so the heading takes over.
  await f.ntfy.getByRole('button', { name: 'Remove token', exact: true }).press('Enter');
  await f.save.press('Enter');
  await expect(f.bar).toHaveCount(0);
  await expect(page.getByRole('heading', { level: 1, name: 'Notifications', exact: true })).toBeFocused();
});

test('leaving Notifications before an answer arrives leaves a working app', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', e => errors.push(e.message));
  await page.setViewportSize({ width: 390, height: 844 });
  await device(page);
  const config = /\/api\/(v1\/)?config$/;
  let method = 'GET', release = () => {}, held = 0;
  let gate: Promise<void> = Promise.resolve();
  const hold = (what: string) => { method = what; gate = new Promise<void>(done => { release = done; }); };
  await page.route(config, async route => {
    if (route.request().method() === method) { held++; await gate; }
    return route.fulfill({ json: route.request().method() === 'GET' ? { notifications: savedNtfy } : { restart_required: false } });
  });
  const leave = async () => {
    await page.evaluate(() => { (window as any).__same = true; });
    await page.locator('.settings-page__back').click();
    await expect(page).toHaveURL(/\/settings$/);
    await expect(page.getByRole('heading', { level: 1, name: 'Settings', exact: true })).toBeVisible();
    await expect(page.locator('.notify-shared')).toHaveCount(0);
  };
  const answer = async () => {
    const done = page.waitForResponse(config);
    release();
    await taken(page, done);
    expect(errors).toEqual([]);
  };
  const back = async () => {
    await page.locator('.settings-row').filter({ hasText: 'Notifications' }).click();
    await expect(page.getByLabel('Topic', { exact: true })).toHaveValue('lawn');
    // The app was never reloaded.
    expect(await page.evaluate(() => (window as any).__same)).toBe(true);
  };

  hold('GET');
  await page.goto('/settings/notifications');
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  await expect.poll(() => held).toBeGreaterThan(0);
  await leave();
  await answer();
  await back();

  held = 0;
  hold('PUT');
  await page.getByLabel('Topic', { exact: true }).fill('garden');
  await highWind(page).click();
  await saveBar(page).getByRole('button', { name: 'Save changes', exact: true }).click();
  await expect.poll(() => held).toBe(1);
  await leave();
  await answer();
  await back();
  expect(errors).toEqual([]);
});

test('a login filled into the broker fields is not taken for an edit', async ({ page }) => {
  const f = await channels(page, { ...savedNtfy, mqtt: { host: 'broker.example' } });
  const user = f.mqtt.getByLabel('Username', { exact: true });
  const password = f.mqtt.getByLabel('Password', { exact: true });
  await expect(user).toHaveAttribute('autocomplete', 'off');
  await expect(password).toHaveAttribute('autocomplete', 'new-password');
  // As an extension does it: the value, then the events by script.
  const filled = (field: typeof user, value: string) => field.evaluate((e: HTMLInputElement, value) => {
    e.value = value;
    for (const type of ['input', 'change']) e.dispatchEvent(new Event(type, { bubbles: true }));
  }, value);
  for (const field of [user, password, f.ntfy.getByLabel('Access token (optional)', { exact: true })]) {
    await filled(field, 'owner-login');
    await expect(field).toHaveValue('');
  }
  await filled(f.ntfy.getByLabel('Topic', { exact: true }), 'owner-login');
  await expect(f.ntfy.getByLabel('Topic', { exact: true })).toHaveValue('lawn');
  await expect(f.bar).toHaveCount(0);
  await f.ntfy.getByLabel('Topic', { exact: true }).fill('garden');
  await f.save.click();
  await expect.poll(() => f.saves.length).toBe(1);
  // Only what the person typed is sent, so an untouched login is not in it at all.
  expect(f.saves[0].mqtt.host).toBe('broker.example');
  expect([f.saves[0].mqtt.username ?? null, f.saves[0].mqtt.password ?? null]).toEqual([null, null]);
  expect(f.saves[0].ntfy).toEqual({ base_url: 'https://ntfy.example', topic: 'garden', auth_token: '***redacted***' });
  await expect(f.bar).toHaveCount(0);
  // Asked for, in a field the person is in, it is theirs. So is typing.
  await user.click();
  await filled(user, 'broker-user');
  await expect(user).toHaveValue('broker-user');
  await expect(f.bar).toBeVisible();
  await password.pressSequentially('broker-pass');
  await f.save.click();
  await expect.poll(() => f.saves.length).toBe(2);
  expect(f.saves[1].mqtt).toMatchObject({ username: 'broker-user', password: 'broker-pass' });
});

test('Connect is the one filled button until something is unsaved', async ({ page }) => {
  await device(page, 'field', 'dark', false);
  await page.goto('/settings/notifications');
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  const connect = page.getByRole('button', { name: 'Connect this device', exact: true });
  const filled = page.locator('.settings-page .btn--primary');
  await expect(connect).toBeEnabled();
  await expect(filled).toHaveText(['Connect this device']);
  await page.getByLabel('Topic', { exact: true }).fill('garden');
  await expect(saveBar(page)).toBeVisible();
  await expect(filled).toHaveText(['Save changes']);
  await expect(connect).toBeEnabled();
  await saveBar(page).getByRole('button', { name: 'Discard', exact: true }).click();
  await expect(filled).toHaveText(['Connect this device']);
});
