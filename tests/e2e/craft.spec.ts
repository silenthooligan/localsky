// What moves, and what can be taken back (#221, #183).
import { test, expect, Page } from '@playwright/test';

test.use({ serviceWorkers: 'block' });

const failures = (page: Page) => {
  const seen: string[] = [];
  page.on('pageerror', error => seen.push(error.message));
  return seen;
};
const open = async (page: Page, path: string) => {
  await page.goto(path, { waitUntil: 'domcontentloaded' });
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
};
const compare = (metric: string, value: number) => ({ compare: { metric, op: 'gt', value } });

test.describe('a deleted rule', () => {
  const rules = () => [
    { id: 'wind', name: 'Wind guard', enabled: true, scope: 'all_zones', condition: compare('wind_now_mph', 12), action: 'skip' },
    { id: 'nested', name: 'Nested rule', enabled: false, scope: 'all_zones', condition: { not: compare('zone_soil_pct', 70) }, action: { adjust_multiplier: { factor: 1.25 } } },
    { id: 'cold', name: 'Cold mornings', enabled: true, scope: 'all_zones', condition: compare('temp_now_f', 45), action: 'extend' },
  ];

  for (const motion of ['no-preference', 'reduce'] as const) {
    test(`goes at once and Undo puts all of it back in its place (${motion})`, async ({ page }) => {
      await page.emulateMedia({ reducedMotion: motion });
      const errors = failures(page);
      let config: any = { conditions: { rules: rules() }, untouched: 'kept' };
      await page.route(/\/api\/(v1\/)?config$/, async route => {
        if (route.request().method() !== 'PUT') return route.fulfill({ json: config });
        config = route.request().postDataJSON();
        return route.fulfill({ json: { ok: true } });
      });
      await open(page, '/rules');
      const names = page.locator('.cond-row--rule .cond-row__name');
      await expect(names).toHaveText(['Wind guard', 'Nested rule', 'Cold mornings']);

      await page.locator('.cond-row--rule').filter({ hasText: 'Nested rule' }).getByRole('button', { name: 'Delete', exact: true }).click();
      await expect(page.getByRole('dialog')).toHaveCount(0);
      await expect(names).toHaveText(['Wind guard', 'Cold mornings']);
      expect(config.conditions.rules.map((r: any) => r.id)).toEqual(['wind', 'cold']);

      const notice = page.locator('.ui-toast').filter({ hasText: 'Nested rule deleted.' });
      await notice.getByRole('button', { name: 'Undo', exact: true }).click();
      await expect(notice).toHaveCount(0);
      await expect(names).toHaveText(['Wind guard', 'Nested rule', 'Cold mornings']);
      expect(config.conditions.rules).toEqual(rules());
      expect(config.untouched).toBe('kept');
      await expect(page.locator('html')).not.toHaveAttribute('data-transition');
      expect(errors).toEqual([]);
    });
  }
});

test('a notice with Undo stays while the pointer is on it', async ({ page }) => {
  let config: any = { conditions: { rules: [{ id: 'wind', name: 'Wind guard', enabled: true, scope: 'all_zones', condition: compare('wind_now_mph', 12), action: 'skip' }] } };
  await page.route(/\/api\/(v1\/)?config$/, async route => {
    if (route.request().method() !== 'PUT') return route.fulfill({ json: config });
    config = route.request().postDataJSON();
    return route.fulfill({ json: { ok: true } });
  });
  await open(page, '/rules');
  await page.clock.install();
  await page.getByRole('button', { name: 'Delete', exact: true }).click();
  const notice = page.locator('.ui-toast').filter({ hasText: 'Wind guard deleted.' });
  await notice.hover();
  await page.clock.runFor(20_000);
  await expect(notice).toBeVisible();
  await page.mouse.move(5, 5);
  await page.clock.runFor(3_000);
  await expect(notice).toHaveCount(0);
});

test('a long server answer can be scrolled with the keyboard, a short one is no stop', async ({ page }) => {
  let error = 'Controller request failed';
  await page.route('**/api/irrigation/action', route => route.fulfill({ status: 502, json: { error } }));
  await open(page, '/zones');
  await page.locator('a[href*="/zones/"]').first().click();
  const run = page.getByRole('button', { name: 'Run now', exact: true });
  await run.click();
  const short = page.locator('.ui-toast--error .ui-toast__msg');
  await expect(short).toHaveCount(1);
  await expect(short).not.toHaveAttribute('tabindex');
  await page.getByRole('button', { name: 'Dismiss', exact: true }).click();

  error = 'The controller does not know this zone. '.repeat(24);
  await run.click();
  const long = page.locator('.ui-toast--error .ui-toast__msg');
  await expect(long).toHaveAttribute('tabindex', '0');
  await expect(long).toHaveAttribute('role', 'group');
  await long.focus();
  await page.keyboard.press('End');
  await expect.poll(() => long.evaluate(e => e.scrollTop)).toBeGreaterThan(0);
});

test('the chosen option is marked by one marker that lands on it', async ({ page }) => {
  await open(page, '/settings/devices');
  const group = page.locator('.ui-segmented').first();
  const off = () => group.evaluate(e => {
    if (!CSS.supports('anchor-scope: --chosen')) return 0;
    const marker = getComputedStyle(e, '::before');
    const chosen = e.querySelector<HTMLElement>('.ui-segmented__option--active')!;
    return Math.abs(parseFloat(marker.left) - chosen.offsetLeft) + Math.abs(parseFloat(marker.width) - chosen.offsetWidth);
  });
  await expect.poll(off).toBeLessThan(2);
  await group.getByRole('radio').nth(1).click();
  await expect(group.getByRole('radio').nth(1)).toHaveAttribute('aria-checked', 'true');
  await expect.poll(off).toBeLessThan(2);
});

test('a theme opens from its card and leaves nothing behind', async ({ page }) => {
  const errors = failures(page);
  await open(page, '/settings/theme');
  await page.locator('.theme-card').filter({ hasText: 'Slate' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-style', 'slate');
  await page.locator('.theme-card').filter({ hasText: 'High contrast' }).click();
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'hc');
  await expect(page.locator('html')).not.toHaveAttribute('data-transition');
  expect(await page.evaluate(() => [localStorage.getItem('style'), localStorage.getItem('theme')])).toEqual(['slate', 'hc']);
  expect(errors).toEqual([]);
});

// A restriction and a schedule are deleted like a rule: at once, with Undo.
test.describe('a deleted settings row', () => {
  const stored = () => ({
    deployment: { address_parity: 'odd' },
    engine: { watering_restrictions: [
      { id: 'noon', name: 'No midday watering', enabled: true, effective: { kind: 'all_year' }, forbidden_hour_start: 10, forbidden_hour_end: 16 },
      { id: 'two_days', name: 'Two days a week', enabled: true, effective: { kind: 'all_year' }, allowed_weekdays: [3, 6] },
    ] },
    manual_schedules: [
      { id: 'dawn', name: 'Dawn', zone_slug: 'lawn', enabled: true, weekdays: [1], start_hour: 5, start_minute: 0, duration_minutes: 20, mode: 'override' },
      { id: 'dusk', name: 'Dusk', zone_slug: 'lawn', enabled: true, weekdays: [4], start_hour: 19, start_minute: 30, duration_minutes: 10, mode: 'override' },
    ],
    untouched: 'kept',
  });
  // The page saves to this copy. `refuse` makes the next save fail.
  const serve = async (page: Page) => {
    const server = { config: stored() as any, refuse: false };
    await page.route(/\/api\/(v1\/)?config$/, async route => {
      if (route.request().method() !== 'PUT') return route.fulfill({ json: server.config });
      if (server.refuse) return route.fulfill({ status: 500, json: { error: 'store', detail: 'The disk is full.' } });
      server.config = route.request().postDataJSON();
      return route.fulfill({ json: { ok: true } });
    });
    return server;
  };
  const cards = (page: Page) => page.locator('.settings-card-list__item');
  const remove = (page: Page, name: string) =>
    cards(page).filter({ hasText: name }).getByRole('button', { name: /^Delete / }).click();
  const notice = (page: Page, said: string) => page.locator('.ui-toast').filter({ hasText: said });

  for (const [path, first, second] of [
    ['/settings/restrictions', 'No midday watering', 'Two days a week'],
    ['/settings/schedules', 'Dawn', 'Dusk'],
  ] as const) {
    test(`${path}: goes at once and Undo puts it back in its place`, async ({ page }) => {
      const errors = failures(page);
      const server = await serve(page);
      await open(page, path);
      await expect(cards(page)).toHaveCount(2);
      await remove(page, first);
      await expect(cards(page)).toHaveCount(1);
      await expect(page.getByRole('dialog')).toHaveCount(0);
      const said = notice(page, `${first} deleted.`);
      await said.getByRole('button', { name: 'Undo', exact: true }).click();
      await expect(notice(page, `${first} is back.`)).toBeVisible();
      await expect(cards(page).nth(0)).toContainText(first);
      await expect(cards(page).nth(1)).toContainText(second);
      expect(server.config).toEqual(stored());
      expect(errors).toEqual([]);
    });
  }

  test('a refused save puts the row back and says why', async ({ page }) => {
    const server = await serve(page);
    await open(page, '/settings/schedules');
    await expect(cards(page)).toHaveCount(2);
    server.refuse = true;
    await remove(page, 'Dawn');
    await expect(page.locator('.setup-result')).toContainText('The disk is full.');
    await expect(cards(page).nth(0)).toContainText('Dawn');
    await expect(cards(page)).toHaveCount(2);
    await expect(page.locator('.ui-toast__undo')).toHaveCount(0);
  });

  // The notice outlives the page it came from.
  for (const [path, name, list] of [
    ['/settings/schedules', 'Dawn', (c: any) => c.manual_schedules],
    ['/rules', 'Wind guard', (c: any) => c.conditions.rules],
  ] as const) {
    test(`${path}: Undo still works from another page`, async ({ page }) => {
      const errors = failures(page);
      const server = await serve(page);
      server.config.conditions = { rules: [{ id: 'wind', name: 'Wind guard', enabled: true, scope: 'all_zones', condition: compare('wind_now_mph', 12), action: 'skip' }] };
      const before = structuredClone(list(server.config));
      await open(page, path);
      if (path === '/rules') await page.locator('.cond-row--rule').getByRole('button', { name: 'Delete', exact: true }).click();
      else await remove(page, name);
      const said = notice(page, `${name} deleted.`);
      await expect(said).toBeVisible();
      await page.getByRole('navigation').getByRole('link', { name: 'Weather', exact: true }).first().click();
      await expect(page).toHaveURL(/\/$/);
      await said.getByRole('button', { name: 'Undo', exact: true }).click();
      await expect(notice(page, `${name} is back.`)).toBeVisible();
      expect(list(server.config)).toEqual(before);
      expect(errors).toEqual([]);
    });
  }
});
