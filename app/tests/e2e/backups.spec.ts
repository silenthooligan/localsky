import { test, expect } from "@playwright/test";
import type { Page } from "@playwright/test";
import { startEmpty } from "./fixtures/live";

// Settings, Advanced, Backup and restore: whether LocalSky makes backups, when,
// how many it keeps and what became of the last one are on the page together,
// with nothing to open first. The server's answers come from here, so nothing
// is stored and no backup is made.

test.use({ serviceWorkers: "block", timezoneId: "UTC", contextOptions: { reducedMotion: "reduce" } });

// The household is five hours behind the browser of whoever is looking.
const MADE = 1766728800; // 2025-12-26 01:00 in New York
const STATUS = {
  enabled: true, hour: 1, timezone: "America/New_York", every_hours: null, keep: 3, set_by: [] as string[],
  folder: "/data/backups", folder_problem: null as null | string, tried_epoch: MADE as null | number,
  last: { file: "localsky-auto-backup-20251226-010000.tar.gz", made_epoch: MADE, bytes: 38_400_000 } as null | object,
  failure: null as null | { at_epoch: number; reason: string },
  before_update: {
    file: "localsky-before-update-M0028.db", made_epoch: MADE - 86_400, bytes: 61_000_000,
    update_finished: true, checked: true,
  },
  before_update_failure: null,
};

async function openBackups(page: Page, status: Partial<typeof STATUS> = {}) {
  let config: any = {
    schema_version: 2, untouched: "preserve",
    persistence: { retention_days: 90, runs_retention_days: 0, backup: { enabled: true, hour: 1, keep: 3 } },
  };
  const files: string[] = [];
  await startEmpty(page);
  await page.route(/\/api\/(v1\/)?config$/, (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: config });
    config = route.request().postDataJSON();
    return route.fulfill({ json: { saved: 1, restart_required: false, restart_reasons: [] } });
  });
  await page.route("**/api/v1/config/raw*", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ contentType: "text/plain", body: "schema_version = 2\n" });
    files.push(route.request().postData() ?? "");
    return route.fulfill({ json: { saved: 1 } });
  });
  await page.route("**/api/v1/backup/status", (route) => route.fulfill({ json: { ...STATUS, ...status } }));
  await page.goto("/settings/advanced", { waitUntil: "domcontentloaded" });
  await expect(page.locator("html")).toHaveAttribute("data-hydrated", "true");
  const part = page.locator("#backup");
  return {
    part, files, stored: () => config,
    nightly: part.getByRole("switch", { name: /^Make a backup every night/ }),
    time: part.getByLabel("Time", { exact: true }),
    keep: part.getByLabel("How many to keep", { exact: true }),
    download: part.getByRole("link", { name: "Download the last backup", exact: true }),
    fact: (name: string) => part.locator(".facts dt", { hasText: name }).locator("xpath=following-sibling::dd[1]"),
  };
}

for (const [name, width, height] of [["desktop", 1440, 900], ["phone", 390, 844]] as const) {
  test.describe(`backups at ${name} width`, () => {
    test.use({ viewport: { width, height } });

    test("the switch, the fields and the last result are in view together", async ({ page }, info) => {
      const { part, nightly, time, keep, download, fact } = await openBackups(page);
      await expect(nightly).toHaveAttribute("aria-checked", "true");
      await expect(time).toHaveValue("1");
      await expect(keep).toHaveValue("3");
      await expect(fact("Last backup")).toHaveText(/^Dec 26, (01:00|1:00 AM), 38 MB\s*Download$/);
      await expect(download).toHaveAttribute("href", "/api/v1/backup/last");
      await expect(download).toHaveAttribute("download", "");
      await expect(fact("Folder")).toHaveText("/data/backups");
      await expect(fact("Before the last update")).toHaveText(/^Dec 25, (01:00|1:00 AM), 61 MB\s*File: localsky-before-update-M0028\.db$/);
      await expect(part.locator(".facts dt", { hasText: "Last problem" })).toHaveCount(0);
      expect(await part.locator("details").count(), "nothing to open").toBe(0);

      await nightly.evaluate((e) => e.scrollIntoView({ block: "center", behavior: "instant" }));
      for (const seen of [nightly, time, keep, fact("Last backup"), download]) await expect(seen).toBeInViewport({ ratio: 1 });
      await part.screenshot({ path: info.outputPath(`backups-${name}.png`) });
      expect(await page.evaluate(() => document.documentElement.scrollWidth), "no wider than the window").toBeLessThanOrEqual(width);
    });

    test("a change is saved with the page's one Save, and Discard takes it back", async ({ page }) => {
      const { nightly, time, keep, files, stored } = await openBackups(page);
      const bar = page.getByRole("region", { name: "Unsaved changes" });
      await expect(nightly).toBeVisible();
      await expect(bar).toHaveCount(0);

      await time.selectOption("4");
      await keep.selectOption("7");
      await nightly.click();
      await expect(bar).toBeInViewport({ ratio: 1 });
      await bar.getByRole("button", { name: "Discard", exact: true }).click();
      await expect(bar).toHaveCount(0);
      await expect(time).toHaveValue("1");
      await expect(keep).toHaveValue("3");
      await expect(nightly).toHaveAttribute("aria-checked", "true");

      await time.selectOption("4");
      await nightly.click();
      await bar.getByRole("button", { name: "Save changes", exact: true }).click();
      await expect(bar).toHaveCount(0);
      expect(stored()).toEqual({
        schema_version: 2, untouched: "preserve",
        persistence: { retention_days: 90, runs_retention_days: 0, backup: { enabled: false, hour: 4, keep: 3 } },
      });
      expect(files, "the configuration file is not written for it").toEqual([]);
      await expect(time).toHaveValue("4");
      await expect(nightly).toHaveAttribute("aria-checked", "false");
    });

    test("why there is no backup stands on the page", async ({ page }) => {
      const reason = "There is not enough room on the disk: 180 MB must be free in /data, and it has 50 MB.";
      const { nightly, fact } = await openBackups(page, { failure: { at_epoch: MADE + 86_400, reason } });
      await expect(fact("Last problem")).toHaveText(new RegExp(`^Dec 27, .*\\. ${reason.replaceAll(".", "\\.")}$`));
      await expect(fact("Last backup")).toContainText("Dec 26, ");
      // The switch and the reason fit on one screen, also on a phone.
      await fact("Last problem").evaluate((e) => e.scrollIntoView({ block: "end", behavior: "instant" }));
      for (const seen of [nightly, fact("Last backup"), fact("Last problem")]) await expect(seen).toBeInViewport({ ratio: 1 });
    });
  });
}

test("what the environment decides is shown in place of the fields", async ({ page }) => {
  const { part, nightly, time, keep, fact } = await openBackups(page, {
    every_hours: 24 as any, keep: 7, set_by: ["LOCALSKY_AUTO_BACKUP_HOURS"],
  });
  await expect(part).toContainText("LOCALSKY_AUTO_BACKUP_HOURS");
  await expect(fact("Automatic backups")).toHaveText("Every 24 hours");
  await expect(fact("Kept")).toHaveText("7");
  for (const field of [nightly, time, keep]) await expect(field).toHaveCount(0);
});

test("a number of backups set by the environment leaves the switch and the time", async ({ page }) => {
  const { part, nightly, time, keep } = await openBackups(page, { keep: 2, set_by: ["LOCALSKY_BACKUP_KEEP"] });
  await expect(nightly).toBeVisible();
  await expect(time).toBeVisible();
  await expect(keep).toHaveCount(0);
  await expect(part).toContainText("2 are kept: this installation sets it with LOCALSKY_BACKUP_KEEP.");
});

test("no backup yet and a folder that is away are told apart", async ({ page }) => {
  const none = await openBackups(page, { last: null, tried_epoch: null });
  await expect(none.fact("Last backup")).toHaveText("None yet. The first one is made about ten minutes after LocalSky starts.");
  await expect(none.download).toHaveCount(0);
  const away = await openBackups(page, { last: null, folder_problem: "The folder is not there." });
  await expect(away.fact("Last backup")).toHaveText(/^-\s*The folder is not there\.$/);
  await expect(away.download).toHaveCount(0);
});

test("the copy from before an update that did not finish is named", async ({ page }) => {
  const file = "localsky-before-update-M0028.db.new";
  const { fact } = await openBackups(page, {
    before_update: { file, made_epoch: MADE, bytes: 61_000_000, update_finished: false, checked: true },
  });
  await expect(fact("Before the last update")).toHaveText(/The update did not finish\. File: localsky-before-update-M0028\.db\.new$/);
});
