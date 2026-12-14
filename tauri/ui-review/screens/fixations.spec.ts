import { test, expect, openSessions, sessionRow, disclosure, runDone, expandAll } from "./gui";
import AxeBuilder from "@axe-core/playwright";
import type { Page } from "@playwright/test";
import { FIXATIONS_UNREADABLE } from "../backend";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { GAZE_B_RGB } from "../fixtures";
import { chroma, composite, contrast, cvdDistance, lightness, paintOne, paints, parseRgb } from "./paint";

/** Keeps what Copy tables writes, so the test can read the copied text back. */
async function stubClipboard(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as { __copied: string[] };
    w.__copied = [];
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: async (t: string) => void w.__copied.push(t) },
    });
  });
}

/** The delivery dialog's house rules: no contrast failure, no em dash in
 *  its text, titles or labels. */
async function deliveryDialogRules(page: Page) {
  const axe = await new AxeBuilder({ page }).include("dialog").withRules(["color-contrast"]).analyze();
  expect(axe.violations.flatMap((v) => v.nodes.map((n) => n.target.join(" ")))).toEqual([]);
  const text = await page.getByRole("dialog").evaluate((el) =>
    [
      (el as HTMLElement).innerText,
      ...Array.from(el.querySelectorAll("[title],[aria-label]")).flatMap((e) => [e.getAttribute("title"), e.getAttribute("aria-label")]),
    ].join(" "),
  );
  expect(text).not.toContain(String.fromCharCode(0x2014));
}

const openDelivery = async (page: Page) => {
  await runDone(page);
  await expandAll(page);
  await page.locator('[data-detail="latency"]').first().click();
  await settle(page);
  return page.getByRole("dialog");
};


test("sessions, delivery stats from older rules", async ({ page }) => {
  // A report that states no revision or build reads as older
  // rules, still shows its numbers, and says it updates by itself.
  // Its fixations fail, so the app's run skips the recording and its latency report stays older.
  const target = fx.recordings(fx.profileReading, 14)[fx.RULES_OUTDATED_DELIVERY - 1];
  const { cap } = await openSessions(page, { deliveryDetail: fx.deliveryDetailNoProvenance, fixationsRejects: { [target.path]: FIXATIONS_UNREADABLE } });
  await runDone(page);
  const row = sessionRow(page, target.label);
  await disclosure(row).click();
  await row.locator('[data-detail="latency"]').click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("latency rules changed");
  await expect(dialog).toContainText("They update when no session runs.");
  await expect(dialog.getByText("Mean by stage (ms)")).toBeVisible();
  await expect(dialog.locator("[data-report-provenance]")).toContainText("build not recorded");
  await expect(dialog.locator("[data-report-provenance]")).toContainText("rules revision not recorded");
  await cap.shot("22b-delivery-stats-rules-outdated", "Delivery latency from a schema 3 report: the numbers, a notice that GazeDeck's latency rules changed, build and revision not recorded.", dialog.getByText(/latency rules changed/));
});

test("sessions, delivery stats", async ({ page }) => {
  await stubClipboard(page);
  const { backend, cap } = await openSessions(page);
  let dialog = await openDelivery(page);
  await cap.shot("22-delivery-stats", "Delivery latency for one recording: mean bars by stage, then mean and percentiles.", dialog.getByText("Mean by stage (ms)"));
  // A current report: no outdated notice; the build that computed it, shortened.
  await expect(dialog).not.toContainText("changed");
  await expect(dialog.locator("[data-report-provenance]")).toContainText(`build ${fx.BUILD_COMMIT.slice(0, 12)}`);
  await expect(dialog.locator("[data-report-provenance]")).toContainText("rules revision 1");

  // The bars say they are means, and the pose bar's sum reads back from
  // the table: transit mean plus host total mean.
  await expect(dialog.getByText("Mean by stage (ms)")).toBeVisible();
  const tables = dialog.getByRole("table");
  await expect(tables).toHaveCount(2);
  for (const t of await tables.all()) await expect(t.getByRole("columnheader", { name: "mean", exact: true })).toBeVisible();
  const row = (name: string) => dialog.getByRole("row").filter({ has: page.getByRole("rowheader", { name, exact: true }) });
  await expect(row("pose · transit").getByRole("cell").first()).toHaveText("44");
  const host = row("pose · host total");
  await expect(host.getByRole("cell").first()).toHaveText("15");
  const hint = (await host.getAttribute("title")) ?? "";
  for (const w of ["queue", "decode", "mailbox", "detect", "handoff", "transit is not in it"]) expect(hint).toContain(w);
  await expect(dialog.locator('[data-bar-total="pose"]')).toHaveText("59 ms");

  // One legend for both bars; gaze B is not the pose queue's colour.
  await expect(dialog.getByRole("list", { name: "Stages" }).getByRole("listitem")).toHaveText([
    "transit", "B in GazeDeck", "queue", "decode", "mailbox", "detect", "handoff",
  ]);
  const band = (label: string) =>
    dialog.locator(`[data-band="${label}"]`).first().evaluate((el) => getComputedStyle(el).backgroundColor);
  expect(await band("B in GazeDeck")).toBe(GAZE_B_RGB);
  expect(await band("queue")).not.toBe(GAZE_B_RGB);
  // One ink per stage: legend swatch and band equal the fixture pin (the strip's spec pins its swatches to the same).
  const stages = dialog.getByRole("list", { name: "Stages" });
  const ground = (await paintOne(stages)).under;
  const stageInks: { name: string; rgb: number[] }[] = [];
  for (const [label, rgb] of Object.entries(fx.STAGE_RGB)) {
    const swatch = await stages.getByRole("listitem").filter({ hasText: new RegExp(`^${label}$`) }).locator("i").evaluate((el) => getComputedStyle(el).backgroundColor);
    expect(swatch, `legend ${label}`).toBe(rgb);
    expect(await band(label), `band ${label}`).toBe(rgb);
    stageInks.push({ name: label, rgb: parseRgb(rgb) });
  }
  // Separable by every viewer, visible on white; transit, the longest band, at 3:1.
  stageInks.forEach((a, i) => {
    for (const b of stageInks.slice(i + 1)) {
      const d = cvdDistance(a.rgb, b.rgb);
      expect(d, `${a.name} vs ${b.name}: worst-case dE ${d.toFixed(1)}`).toBeGreaterThanOrEqual(8);
    }
    expect(contrast(a.rgb, ground), `${a.name} on the modal`).toBeGreaterThanOrEqual(a.name === "transit" ? 3 : 1.5);
  });
  // Neighbours along each path also step in lightness, so a 2 px sliver still parts from the band beside it.
  const L = (name: string) => lightness(stageInks.find((s) => s.name === name)!.rgb);
  for (const path of [["transit", "B in GazeDeck"], ["transit", "queue", "decode", "mailbox", "detect", "handoff"]]) {
    for (let i = 1; i < path.length; i++) expect(Math.abs(L(path[i]) - L(path[i - 1])), `${path[i - 1]} to ${path[i]} lightness step`).toBeGreaterThanOrEqual(0.1);
  }
  await deliveryDialogRules(page);

  await dialog.getByRole("button", { name: "Copy tables" }).click();
  await expect(dialog.getByRole("button", { name: "Copied" })).toBeVisible();
  const lines = (await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied.at(-1) ?? "")).split("\n");
  expect(lines[0]).toBe(["source", "segment", "n", "mean_ms", "p50_ms", "p95_ms", "p99_ms", "min_ms", "max_ms"].join("\t"));
  expect(lines.some((l) => l.startsWith("Neon A\tpose · host total\t"))).toBe(true);

  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  const cut = await dialog.getByRole("rowheader").evaluateAll((els) =>
    els.filter((e) => e.scrollWidth > e.clientWidth).map((e) => e.textContent),
  );
  expect(cut).toEqual([]);

  // Tone carries meaning only: headings untoned; each clock word and the load error in its tone, readable, and no
  // stage ink near it. Four reports between them show every word.
  const words: { text: string; tone: string | null; rgb: number[] }[] = [];
  const collect = async () => {
    for (const h of await paints(dialog.locator("h3"))) expect(chroma(composite(h.fg, h.under)), `heading ${h.text} chroma`).toBeLessThan(0.05);
    for (const p of await paints(dialog.locator("[data-tone-role=text]"))) words.push({ text: p.text, tone: p.tone, rgb: composite(p.fg, p.under) });
  };
  await collect();
  for (const next of [{ deliveryDetail: fx.deliveryDetailHostClock }, { deliveryDetail: fx.deliveryDetailOld }, { deliveryDetailRejects: "delivery.report.json unreadable: ui-review mock" }]) {
    await page.keyboard.press("Escape");
    Object.assign(backend.s, next);
    dialog = await openDelivery(page);
    await collect();
  }
  const toneOf = Object.fromEntries(words.map((w) => [w.text, w.tone]));
  expect(toneOf).toMatchObject({ "two-way probe": "ok", "host clock": "ok", "Sender Reports · A low": "warn", "own clock": "warn", "delivery.report.json unreadable: ui-review mock": "bad" });
  for (const tone of ["ok", "warn"]) expect(new Set(words.filter((w) => w.tone === tone).map((w) => w.rgb.join())).size, `${tone} words share one colour`).toBe(1);
  const toneRgb = ["ok", "warn", "bad"].map((t) => words.find((w) => w.tone === t)!.rgb.join());
  expect(new Set(toneRgb).size, "ok, warn, bad words paint three different colours").toBe(3);
  for (const w of words) {
    expect(contrast(w.rgb, [255, 255, 255, 1]), `${w.text} on white`).toBeGreaterThanOrEqual(4.5);
    for (const s of stageInks) {
      const d = cvdDistance(w.rgb, s.rgb);
      expect(d, `${w.text} vs stage ${s.name}: worst-case dE ${d.toFixed(1)}`).toBeGreaterThanOrEqual(8);
    }
  }
});

test("sessions, delivery stats of an old recording", async ({ page }) => {
  await stubClipboard(page);
  const { backend, cap } = await openSessions(page, { deliveryDetail: fx.deliveryDetailOld });
  let dialog = await openDelivery(page);
  await cap.shot("30-delivery-stats-old", "Delivery latency without pose latency: A from Sender Reports.", dialog.getByText("No pose latency recorded."));
  await expect(dialog.getByText("No pose latency recorded.")).toBeVisible();
  await expect(dialog.getByText("Sender Reports · A low")).toBeVisible();
  await expect(dialog.locator('[data-bar-total="gaze"]')).toHaveCount(1);
  await expect(dialog.locator('[data-bar-total="pose"]')).toHaveCount(0);
  await expect(dialog.getByRole("list", { name: "Stages" }).getByRole("listitem")).toHaveText(["transit", "B in GazeDeck"]);
  await expect(dialog.getByRole("rowheader", { name: /^pose · / })).toHaveCount(0);
  await deliveryDialogRules(page);
  await page.keyboard.press("Escape");

  // A report written before means existed: a dash, never a 0 ms bar.
  backend.s.deliveryDetail = fx.deliveryDetailOldNoMeans;
  dialog = await openDelivery(page);
  await expect(dialog.getByText("holds no means", { exact: false })).toBeVisible();
  await expect(dialog.locator("[data-bar-total]")).toHaveCount(0);
  const means = await dialog.getByRole("row").evaluateAll((rows) =>
    rows.slice(1).map((r) => r.querySelector('[role="cell"]')?.textContent?.trim()),
  );
  expect(means.length).toBeGreaterThan(0);
  expect(new Set(means)).toEqual(new Set(["–"]));
  await deliveryDialogRules(page);
  // Copy tables writes an empty mean_ms cell, not 0.
  await dialog.getByRole("button", { name: "Copy tables" }).click();
  await expect(dialog.getByRole("button", { name: "Copied" })).toBeVisible();
  const copied = (await page.evaluate(() => (window as unknown as { __copied: string[] }).__copied.at(-1) ?? ""))
    .split("\n").slice(1).filter((l) => l.length > 0);
  expect(copied.length).toBeGreaterThan(0);
  for (const l of copied) expect(l.split("\t")[3]).toBe("");
});
