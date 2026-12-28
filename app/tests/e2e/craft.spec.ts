// What moves, and what can be taken back (#221, #183).
import visualDemo from './fixtures/visual-demo.json';
import { test, expect, Page } from '@playwright/test';
import { live, startEmpty } from './fixtures/live';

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
      await startEmpty(page);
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
  await startEmpty(page);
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
  await open(page, '/zones/back_yard');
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
      await startEmpty(page);
      await open(page, path);
      if (path === '/rules') await page.locator('.cond-row--rule').getByRole('button', { name: 'Delete', exact: true }).click();
      else await remove(page, name);
      const said = notice(page, `${name} deleted.`);
      await expect(said).toBeVisible();
      await page.getByRole('link', { name: 'Weather', exact: true }).first().click();
      await expect(page).toHaveURL(/\/$/);
      await said.getByRole('button', { name: 'Undo', exact: true }).click();
      await expect(notice(page, `${name} is back.`)).toBeVisible();
      expect(list(server.config)).toEqual(before);
      expect(errors).toEqual([]);
    });
  }
});

// A source, a Home Assistant bridge and a zone go the same way. A page never
// sees their passwords, so Undo only names what to put back and the server,
// played here, does it.
test.describe('what was removed', () => {
  const reason = 'Weather source connections changed.';
  const stored = () => ({
    deployment: { location: { lat: 51.5, lon: -0.1 } },
    sources: [
      { id: 'gw', kind: 'ecowitt_gw_poll', enabled: true, priority: 90, config: { host: '192.0.2.10', password: '***redacted***' } },
      { id: 'ha_shed', kind: 'ha_passthrough', enabled: true, priority: 40, config: { base_url: 'http://192.0.2.30:8123', bearer_token: '***redacted***', field_map: {} } },
    ],
    field_source_overrides: { wind_mph: 'gw' },
    controllers: [],
    zones: {
      back: { display_name: 'Back lawn', species: 'fescue', area_sqft: 800 },
      front: { display_name: 'Front lawn', species: 'fescue', area_sqft: 1200, soil_probes: [{ sensor_id: 'source:gw:soilmoisture_1' }] },
    },
    untouched: 'kept',
  });
  const names: Record<string, string> = { gw: 'Garden gateway', ha_shed: 'Shed bridge' };

  // A page may still be asking when its test ends.
  test.afterEach(({ page }) => page.unrouteAll({ behavior: 'ignoreErrors' }));

  // `refuse` makes every save fail; a save waits for `hold`.
  const serve = async (page: Page) => {
    const server = { config: stored() as any, kept: [] as any[], asked: [] as any[], refuse: '', hold: Promise.resolve() };
    const irrigation = { ...(visualDemo.responses as Record<string, any>)['/api/irrigation/snapshot'], restart_required: false, restart_reasons: [] };
    await startEmpty(page);
    await page.route('**/api/**', async route => {
      const request = route.request();
      const path = new URL(request.url()).pathname.replace('/api/v1/', '/api/');
      const saved = { saved: 1, restart_required: true, restart_reasons: [reason] };
      if (path === '/api/config' && request.method() === 'PUT') {
        await server.hold;
        if (server.refuse) {
          return route.fulfill({ status: 422, json: { error: 'config_invalid', detail: server.refuse, validation: { errors: [{ code: 'refused', detail: server.refuse }], warnings: [] } } });
        }
        server.kept.unshift(server.config);
        server.config = request.postDataJSON();
        return route.fulfill({ json: saved });
      }
      if (path === '/api/config/put_back') {
        server.asked.push(request.postDataJSON());
        server.config = server.kept.shift();
        return route.fulfill({ json: saved });
      }
      const answers: Record<string, unknown> = {
        '/api/config': server.config,
        '/api/config/source_catalog': { lat: 51.5, lon: -0.1, cloud_sources: [] },
        '/api/devices': server.config.sources.map((s: any) => ({
          id: `source:${s.id}`, source_id: s.id, source_kind: s.kind, name: names[s.id], kind: 'weather_gateway',
          origin: 'native', online: true, enabled: true, children: [],
        })),
        '/api/health': { status: 'ok', sources: [], ha: {
          env_configured: false, reachable: false, hacs_streaming: false, snapshot_source: 'standalone', mqtt_discovery: false,
          passthrough_sources: server.config.sources.filter((s: any) => s.kind === 'ha_passthrough').map((s: any) => [s.id, 0]),
          service_call_controllers: [],
        } },
        '/api/irrigation/snapshot': irrigation,
      };
      if (path === '/api/live/stream') return route.fulfill(live({ irrigation }));
      return path in answers ? route.fulfill({ json: answers[path] }) : route.continue();
    });
    return server;
  };
  const notice = (page: Page, said: string) => page.locator('.ui-toast').filter({ hasText: said });

  const removals = [
    { what: 'a source', path: '/settings?section=devices', list: '.device-row', name: 'Garden gateway', button: 'Remove Garden gateway', asked: { kind: 'source', id: 'gw' } },
    { what: 'a bridge', path: '/settings?section=home-assistant', list: '.ha-card', name: 'ha_shed', button: 'Remove', asked: { kind: 'source', id: 'ha_shed' } },
    { what: 'a zone', path: '/settings?section=zones', list: '.settings-card-list__item', name: 'Front lawn', button: 'Delete zone front', asked: { kind: 'zone', id: 'front' } },
  ];
  type Removal = (typeof removals)[number];
  const row = (page: Page, it: Removal) => page.locator(it.list).filter({ hasText: it.name });
  const remove = async (page: Page, it: Removal) => {
    await expect(row(page, it)).toHaveCount(1);
    await row(page, it).getByRole('button', { name: it.button, exact: true }).click();
  };

  for (const it of removals) {
    test(`${it.what} goes at once and Undo puts it back`, async ({ page }) => {
      const errors = failures(page);
      const server = await serve(page);
      await open(page, it.path);
      let answer = () => {};
      server.hold = new Promise(done => { answer = done; });
      await remove(page, it);
      // Gone, with no question, before the server has answered.
      await expect(row(page, it)).toHaveCount(0);
      await expect(page.getByRole('dialog')).toHaveCount(0);
      expect(server.config).toEqual(stored());
      answer();

      const said = notice(page, `${it.name} removed. Restart LocalSky to finish applying this change.`);
      await expect(said).toBeVisible();
      await expect(page.getByText(reason, { exact: true })).toBeVisible();
      await expect(row(page, it)).toHaveCount(0);
      expect(JSON.stringify(server.config)).not.toContain(`"${it.asked.id}"`);
      expect(server.config.untouched).toBe('kept');

      await said.getByRole('button', { name: 'Undo', exact: true }).click();
      await expect(notice(page, `${it.name} is back.`)).toBeVisible();
      await expect(row(page, it)).toHaveCount(1);
      await expect(page.getByText(reason, { exact: true })).toBeVisible();
      expect(server.asked).toEqual([it.asked]);
      expect(server.config).toEqual(stored());
      expect(errors).toEqual([]);
    });

    test(`${it.what} comes back by itself when the save is refused`, async ({ page }) => {
      const server = await serve(page);
      server.refuse = 'The morning schedule still waters it.';
      await open(page, it.path);
      await remove(page, it);
      await expect(page.locator('.setup-result, .ui-toast--error').filter({ hasText: server.refuse })).toBeVisible();
      await expect(row(page, it)).toHaveCount(1);
      await expect(page.locator('.ui-toast__undo')).toHaveCount(0);
      expect(server.config).toEqual(stored());
    });
  }

  for (const it of [removals[0], removals[2]]) {
    test(`${it.what} comes back from another page`, async ({ page }) => {
      const errors = failures(page);
      const server = await serve(page);
      await open(page, it.path);
      await remove(page, it);
      const said = notice(page, `${it.name} removed.`);
      await expect(said).toBeVisible();
      await page.getByRole('link', { name: 'Weather', exact: true }).first().click();
      await expect(page).toHaveURL(/\/$/);
      await said.getByRole('button', { name: 'Undo', exact: true }).click();
      await expect(notice(page, `${it.name} is back.`)).toBeVisible();
      expect(server.asked).toEqual([it.asked]);
      expect(server.config).toEqual(stored());
      expect(errors).toEqual([]);
    });
  }
});
