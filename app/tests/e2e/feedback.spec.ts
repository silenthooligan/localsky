import { readFileSync } from 'node:fs';
import { test, expect, Page } from '@playwright/test';
import AxeBuilder from '@axe-core/playwright';

test.use({ serviceWorkers: 'block', contextOptions: { reducedMotion: 'reduce' } });

/** Opens the sheet on a page, and records what it asks and where it leads. */
async function sheet(page: Page, width = 1440) {
  await page.setViewportSize({ width, height: width < 760 ? 844 : 900 });
  await page.addInitScript(() => {
    localStorage.setItem('style', 'field'); localStorage.setItem('theme', 'dark');
    (window as any).opened = [];
    window.open = (url?: string | URL) => { (window as any).opened.push(String(url)); return null; };
  });
  const asked: string[] = [];
  page.on('request', r => {
    const { pathname } = new URL(r.url());
    if (pathname.startsWith('/api/v1/diagnostics')) asked.push(`${r.method()} ${pathname}`);
  });
  await page.goto('/about', { waitUntil: 'domcontentloaded' });
  await expect(page.locator('html')).toHaveAttribute('data-hydrated', 'true');
  const environment = page.waitForResponse(r => r.url().endsWith('/api/v1/info'));
  await open(page);
  await environment;
  return { asked, dialog: page.getByRole('dialog', { name: 'Send feedback' }) };
}

/** Opens the sheet and waits until it knows whether diagnostics may be read. */
async function open(page: Page) {
  const access = page.waitForResponse(r => r.request().method() === 'HEAD' && r.url().endsWith('/api/v1/diagnostics'));
  await page.locator('.beta-fb__pill').click();
  await access;
}

/** The body of the issue the sheet opened last, and its whole address. */
async function issue(page: Page) {
  const address: string = await page.evaluate(() => (window as any).opened.at(-1));
  return { address, body: new URL(address).searchParams.get('body')! };
}

for (const width of [1440, 390]) {
  test(`the settings summary is the reporter's choice, shown first: ${width}`, async ({ page }, info) => {
    const { asked, dialog } = await sheet(page, width);
    const include = dialog.getByRole('switch', { name: /^Include a settings summary/ });
    const words = dialog.getByLabel('Your feedback');
    const send = dialog.getByRole('button', { name: 'Open on GitHub' });
    const shown = dialog.getByRole('region', { name: 'Settings summary' });

    await expect(include).toHaveAttribute('aria-checked', 'false');
    await expect(shown).toHaveCount(0);
    expect(asked, 'opening the sheet collects nothing').toEqual(['HEAD /api/v1/diagnostics']);
    await words.fill('No radar on the map');
    await page.screenshot({ path: info.outputPath(`feedback-${width}-off.png`) });
    await send.click();
    const without = await issue(page);
    expect(without.body).toMatch(/^- LocalSky: \d+\.\d+\.\d+ \([0-9a-z]{3,7}\)$/m);
    expect(without.body).not.toContain('Settings summary');

    await open(page);
    await expect(include).toHaveAttribute('aria-checked', 'false');
    await include.click();
    await expect(shown).toContainText('- Zones: ');
    expect(asked).toContain('GET /api/v1/diagnostics/summary');
    const text = (await shown.textContent())!;
    expect(text.length).toBeLessThan(2500);
    await words.fill('No radar on the map');
    await page.screenshot({ path: info.outputPath(`feedback-${width}-on.png`) });

    // The text scrolls inside itself, and every button can still be reached.
    expect(await shown.evaluate(el => el.clientHeight < 200 && el.scrollWidth <= el.clientWidth)).toBe(true);
    expect(await dialog.evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    for (const button of [dialog.getByRole('button', { name: 'Download full diagnostics' }), send]) {
      await button.scrollIntoViewIfNeeded();
      await expect(button).toBeInViewport({ ratio: 1 });
    }
    const axe = await new AxeBuilder({ page }).include('#beta-fb-sheet').withTags(['wcag2a', 'wcag2aa', 'wcag21aa']).analyze();
    expect(axe.violations.filter(v => ['serious', 'critical'].includes(v.impact ?? ''))).toEqual([]);

    await send.click();
    const withIt = await issue(page);
    expect(withIt.body).toContain(`**Settings summary** (included by the reporter)\n${text}\n`);

    // A long report stays whole; the sheet shows the summary as it is cut.
    for (const length of [3000, 4000]) {
      await open(page);
      await include.click();
      await expect(shown).toContainText('- Zones: ');
      const report = 'The radar stays empty. '.repeat(200).slice(0, length);
      await words.fill(report);
      if (length === 4000) await expect(shown).toContainText('(cut here');
      const cut = (await shown.textContent())!;
      await send.click();
      const long = await issue(page);
      expect(long.address.length).toBeLessThan(7000);
      expect(long.body.startsWith(report)).toBe(true);
      expect(long.body).toMatch(/^- LocalSky: .+ \([0-9a-z]{3,7}\)$/m);
      expect(long.body).toContain(`(included by the reporter)\n${cut}\n`);
    }
  });

  test(`the diagnostics file is a download: ${width}`, async ({ page }) => {
    const { asked, dialog } = await sheet(page, width);
    const saved = page.waitForEvent('download');
    await dialog.getByRole('button', { name: 'Download full diagnostics' }).click();
    const file = await saved;
    expect(asked).toEqual(['HEAD /api/v1/diagnostics', 'GET /api/v1/diagnostics']);
    expect(file.suggestedFilename()).toMatch(/^localsky-diagnostics-\d{4}-\d\d-\d\d\.json$/);
    const bundle = JSON.parse(readFileSync(await file.path(), 'utf-8'));
    for (const part of ['info', 'health', 'config', 'decision_trace', 'logs']) expect(bundle).toHaveProperty(part);
    expect(await page.evaluate(() => (window as any).opened)).toEqual([]);
  });
}

test('without access to diagnostics the sheet offers neither', async ({ page }) => {
  await page.route(/\/api\/v1\/diagnostics/, route => route.fulfill({ status: 401, json: { error: 'unauthorized' } }));
  const { dialog } = await sheet(page);
  await expect(dialog.getByRole('button', { name: 'Open on GitHub' })).toBeEnabled();
  await expect(dialog.getByRole('switch')).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Download full diagnostics' })).toHaveCount(0);
});

test('a summary that cannot be read switches itself off and says why', async ({ page }) => {
  await page.route(/\/api\/v1\/diagnostics\/summary$/, route => route.fulfill({ status: 500, body: '' }));
  const { dialog } = await sheet(page);
  const include = dialog.getByRole('switch', { name: /^Include a settings summary/ });
  await include.click();
  await expect(dialog.getByRole('alert')).toContainText('could not be read');
  await expect(include).toHaveAttribute('aria-checked', 'false');
  await expect(dialog.getByRole('button', { name: 'Open on GitHub' })).toBeEnabled();
});
