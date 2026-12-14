import { test, expect, watchMock, open, goLive, liveTile, managerRow, episodeRows, startEpisode, completeEpisode, showEpisode, openSessions, runDone } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { selectionCensus, selectionLook, SELECTION_RGB, settle, type SelectionLook } from "../capture";
import * as fx from "../fixtures";
import { threeStudies, twoTrackers } from "../fixtures";
import { paintOne, contrast, composite } from "./paint";

// One selection look. A pressed, current or selected item computes
// the SELECTED ring (2 px, slate-700) and nothing else; an activity toggle
// (a running segment) is an action fill instead. `selectionCensus` checks
// every shot both ways; these tests walk the states no shot holds.
const lookOf = (loc: Locator): Promise<SelectionLook> => loc.evaluate(selectionLook);
const nearBytes = (a: number[], b: number[]) => [0, 1, 2].every((i) => Math.abs(a[i] - b[i]) <= 2);
/** The ring layer itself, to compare one site's ring with another's. */
const ringLayer = (l: SelectionLook) =>
  l.layers.find((x) => !x.inset && x.lengths.join(",") === "0,0,0,2" && x.rgba[3] === 1 && nearBytes(x.rgba, SELECTION_RGB));
/** OKLCH chroma of sRGB bytes (Ottosson's OKLab): the slate family stays
 *  at or under 0.05, every tone hue is well above it. */
function oklchChroma(c: number[]): number {
  const [r, g, b] = c.slice(0, 3).map((v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return Math.hypot(1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s);
}
/** The census finds nothing on the page as it stands. */
async function expectOneLook(page: Page, where: string) {
  expect(await selectionCensus(page), `${where}: selection census`).toEqual([]);
}
/** Keyboard focus on `loc` (Shift+Tab then Tab, so :focus-visible holds):
 *  the outline shows beside the ring, never on it. */
async function expectFocusBesideRing(page: Page, loc: Locator, what: string) {
  await loc.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(loc, `${what}: Tab reaches it`).toBeFocused();
  expect(await loc.evaluate((el) => el.matches(":focus-visible")), `${what}: focus visible`).toBe(true);
  const l = await lookOf(loc);
  expect(l.ring, `${what}: ring kept while focused`).toBe(true);
  expect(l.outlineStyle, `${what}: outline style`).not.toBe("none");
  expect(l.outlineWidth, `${what}: outline width`).toBeGreaterThanOrEqual(2);
  expect(l.outlineOffset >= 2 || l.outlineOffset + l.outlineWidth <= 0, `${what}: outline (offset ${l.outlineOffset}) not on the 0..2 px ring`).toBe(true);
}

test("selection has one look: live tile, episode rows, detail, mark", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  const tile = liveTile(page, "Neon A");
  await expect(tile).toHaveAttribute("aria-pressed", "true");
  const tileLook = await lookOf(tile);
  expect(tileLook.ring, "selected device tile computes the ring").toBe(true);

  // Two episodes: Complete selects none (the canvas stays the task's); a row click selects exactly one.
  await startEpisode(page);
  await completeEpisode(page, backend);
  await startEpisode(page);
  await completeEpisode(page, backend);
  const rows = episodeRows(page);
  await expect(rows).toHaveCount(2);
  const selected = page.locator('[data-testid="episode-row"][aria-pressed="true"]');
  await expect(selected).toHaveCount(0);
  await expect(rows.first()).toHaveAttribute("title", /full detail/);
  await showEpisode(page, 1);
  await expect(selected).toHaveCount(1);
  const other = page.locator('[data-testid="episode-row"][aria-pressed="false"]');
  await page.mouse.move(0, 0);
  const sel = await lookOf(selected);
  expect(sel.ring, "selected episode row computes the ring").toBe(true);
  expect(ringLayer(sel)!.rgba, "row ring = tile ring").toEqual(ringLayer(tileLook)!.rgba);
  expect(sel.fill, "selected row fill is white").toEqual([255, 255, 255, 1]);
  expect(oklchChroma(sel.border), `selected row border ${sel.border} has no tone hue`).toBeLessThanOrEqual(0.05);
  expect((await lookOf(other)).ring, "unselected row has no ring").toBe(false);
  await expectOneLook(page, "two episodes, one selected");

  // Clicking the selected row again deselects it: no ring, not pressed.
  const at = await selected.evaluate((el) => Array.prototype.indexOf.call(el.parentElement!.children, el));
  const same = rows.nth(at);
  await same.click();
  await expect(same).toHaveAttribute("aria-pressed", "false");
  await page.mouse.move(0, 0);
  expect((await lookOf(same)).ring, "deselected row has no ring").toBe(false);
  await expectOneLook(page, "no episode selected");
  await same.click();
  await expect(same).toHaveAttribute("aria-pressed", "true");

  // 'full detail': a quiet secondary button, slate on white, AA text.
  const detail = page.getByTestId("episode-detail");
  await page.mouse.move(0, 0);
  const d = await lookOf(detail);
  expect(d.fill, "detail button fill is white").toEqual([255, 255, 255, 1]);
  for (const [part, c] of [["border", d.border], ["text", d.text]] as const) {
    expect(oklchChroma(c), `detail button ${part} ${c} is slate (no tone hue)`).toBeLessThanOrEqual(0.05);
  }
  const dp = await paintOne(detail);
  expect(contrast(dp.fg, composite(dp.bg, dp.under)), "detail button text contrast").toBeGreaterThanOrEqual(4.5);
  // It opens the detail; closing it either way keeps the row and refocuses the button.
  for (const how of ["close button", "Escape"] as const) {
    await detail.click();
    const dialog = page.getByRole("dialog", { name: "Validation detail" });
    await expect(dialog).toBeVisible();
    await expectOneLook(page, `detail open (${how})`);
    if (how === "Escape") await page.keyboard.press("Escape");
    else await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await expect(dialog).toHaveCount(0);
    await expect(same, `${how}: same row still pressed`).toHaveAttribute("aria-pressed", "true");
    expect((await lookOf(same)).ring, `${how}: ring kept`).toBe(true);
    await expect(detail, `${how}: focus back on full detail`).toBeFocused();
  }

  // Focus beside the ring: device tile and episode row.
  await expectFocusBesideRing(page, tile, "device tile");
  await expectFocusBesideRing(page, same, "episode row");

  // The operator mark is an instant, not a toggle: never pressed, never a
  // selection; its count is the acknowledgement.
  const mark = page.getByTestId("mark");
  await expect(mark).not.toHaveAttribute("aria-pressed");
  await mark.click();
  await mark.click();
  await expect(page.locator("[data-mark-count]")).toHaveText("· 2");
  await expect(page.getByTestId("mark-row")).toHaveCount(2);
  expect((await lookOf(mark)).ring, "a mark is not a selection").toBe(false);
  await expectOneLook(page, "after two marks");
});

test("selection has one look: profile manager", async ({ page }) => {
  const { backend } = await open(page, threeStudies());
  watchMock(backend);
  const chip = page.getByRole("banner").getByTitle("Switch study");
  const manager = page.getByRole("dialog", { name: "Study profile picker" });
  const rowsOf = () => manager.getByTestId("profile-row");
  const currentRow = () => manager.locator('[aria-current="true"]');
  const openManager = async () => {
    await page.locator("[data-profile-chip]").click();
    await expect(manager).toBeVisible();
    await settle(page);
  };
  /** Exactly one current row, on `name`, with the ring; no other row has it. */
  const expectCurrent = async (name: string, where: string) => {
    await expect(rowsOf(), where).toHaveCount(3);
    await expect(currentRow(), `${where}: one aria-current row`).toHaveCount(1);
    await expect(currentRow().getByTitle(name, { exact: true }), `${where}: on ${name}`).toHaveCount(1);
    await page.mouse.move(0, 0);
    for (let i = 0; i < 3; i++) {
      const r = rowsOf().nth(i);
      const isCur = (await r.getAttribute("aria-current")) === "true";
      expect((await lookOf(r)).ring, `${where}: row ${i} ring iff current`).toBe(isCur);
    }
    await expectOneLook(page, where);
  };

  await openManager();
  await expectCurrent(fx.profileReading.name, "first open");

  // The ring is whole: the first row (scrolled to the top) and the last
  // (scrolled to the bottom), grown by 2 px, lie inside the scroll box, and
  // no other row paints 1 px outside their edges (no divider over the ring).
  for (const [which, edge] of [["first", "top"], ["last", "bottom"]] as const) {
    const problems = await manager.evaluate((dlg, [which, edge]) => {
      const rows = Array.from(dlg.querySelectorAll('[data-testid="profile-row"]'));
      const row = which === "first" ? rows[0] : rows[rows.length - 1];
      let box: HTMLElement | null = row.parentElement;
      while (box && !/(auto|scroll)/.test(getComputedStyle(box).overflowY)) box = box.parentElement;
      if (!box) return ["no scroll box"];
      box.scrollTop = edge === "top" ? 0 : box.scrollHeight;
      const c = box.getBoundingClientRect();
      const left = c.left + box.clientLeft;
      const top = c.top + box.clientTop;
      const inner = { left, top, right: left + box.clientWidth, bottom: top + box.clientHeight };
      const r = row.getBoundingClientRect();
      const out: string[] = [];
      if (r.left - 2 < inner.left - 0.5) out.push(`left ${r.left - 2} < ${inner.left}`);
      if (r.top - 2 < inner.top - 0.5) out.push(`top ${r.top - 2} < ${inner.top}`);
      if (r.right + 2 > inner.right + 0.5) out.push(`right ${r.right + 2} > ${inner.right}`);
      if (r.bottom + 2 > inner.bottom + 0.5) out.push(`bottom ${r.bottom + 2} > ${inner.bottom}`);
      const mx = (r.left + r.right) / 2;
      const my = (r.top + r.bottom) / 2;
      for (const [x, y] of [[mx, r.top - 1], [mx, r.bottom + 1], [r.left - 1, my], [r.right + 1, my]]) {
        const other = document.elementFromPoint(x, y)?.closest('[data-testid="profile-row"]');
        if (other && other !== row) out.push(`another row paints at (${x}, ${y})`);
      }
      return out;
    }, [which, edge] as const);
    expect(problems, `${which} row ring inside the scroll box`).toEqual([]);
  }

  // The brand radio is gone: with nothing focused, no row paints brand red.
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(0, 0);
  const brandHits = await manager.evaluate((dlg) => {
    const c = document.createElement("canvas");
    c.width = c.height = 1;
    const ctx = c.getContext("2d", { willReadFrequently: true })!;
    const rgba = (css: string) => {
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = "rgba(0, 0, 0, 0)";
      ctx.fillStyle = css;
      ctx.fillRect(0, 0, 1, 1);
      return Array.from(ctx.getImageData(0, 0, 1, 1).data);
    };
    const brandCss = getComputedStyle(document.documentElement).getPropertyValue("--color-brand").trim();
    const brand = rgba(brandCss);
    const isBrand = (css: string) => {
      const x = rgba(css);
      return x[3] > 0 && [0, 1, 2].every((i) => Math.abs(x[i] - brand[i]) <= 2);
    };
    const hits: string[] = brandCss ? [] : ["--color-brand not set on :root"];
    for (const row of Array.from(dlg.querySelectorAll('[data-testid="profile-row"]'))) {
      for (const el of [row, ...Array.from(row.querySelectorAll("*"))]) {
        const cs = getComputedStyle(el);
        const shadowColours = cs.boxShadow.match(/(?:rgba?|oklch|oklab|lab|lch|hsla?|color-mix|color)\((?:[^()]|\([^()]*\))*\)|#[0-9a-f]{3,8}\b/gi) ?? [];
        const colours = [cs.color, cs.backgroundColor, cs.borderTopColor, cs.borderRightColor, cs.borderBottomColor, cs.borderLeftColor, ...shadowColours];
        if (colours.some(isBrand)) hits.push(`${el.tagName.toLowerCase()}.${String((el as HTMLElement).className).slice(0, 60)}`);
      }
    }
    return hits;
  });
  expect(brandHits, "no brand colour inside a profile row").toEqual([]);

  // Keyboard focus on the active row: its inset outline, beside the ring.
  await expectFocusBesideRing(page, currentRow(), "active profile row");

  // Activating another row switches (the modal closes); reopened, the mark moved.
  await managerRow(page, fx.profilePilot.name).getByText(fx.profilePilot.name, { exact: true }).click();
  await expect(manager).toHaveCount(0);
  await expect(chip).toContainText(fx.profilePilot.name);
  await openManager();
  await expectCurrent(fx.profilePilot.name, "after switching to the pilot");
  // Activating the active row (the bind retry path) keeps the mark on it.
  await managerRow(page, fx.profilePilot.name).getByText(fx.profilePilot.name, { exact: true }).click();
  await expect(manager).toHaveCount(0);
  await openManager();
  await expectCurrent(fx.profilePilot.name, "after activating the active row");
});

test("selection has one look: editor validation radio", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("[data-profile-chip]").click();
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  await settle(page);
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Next" }) });
  for (let i = 0; i < 3; i++) await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Validation targets" })).toBeVisible();
  await expect(editor.getByRole("radio")).toHaveCount(2);
  const checked = editor.getByRole("radio", { checked: true });
  const accent = (await lookOf(checked)).accent;
  expect(nearBytes(accent, SELECTION_RGB) && accent[3] === 1, `checked radio accent ${accent} is slate-700`).toBe(true);
  // Moving validation still asks first when targets would be lost, then moves.
  const before = await checked.getAttribute("aria-label");
  await editor.getByRole("radio", { checked: false }).click();
  const confirm = editor.locator("[data-notice]").filter({ hasText: /^\s*Move validation to/ });
  await expect(confirm).toBeVisible();
  await confirm.getByRole("button", { name: "Move validation", exact: true }).click();
  await expect(confirm).toHaveCount(0);
  await expect(editor.getByRole("radio", { checked: true })).toHaveCount(1);
  await expect(editor.getByRole("radio", { checked: true })).not.toHaveAttribute("aria-label", before!);
  await expectOneLook(page, "editor validation step");
});

// The wizard's current step and the tag mode switch carry ARIA state and the one look.
test("selection has one look: editor stepper and tag mode switch", async ({ page }) => {
  const { backend, cap } = await open(page);
  watchMock(backend);
  await page.locator("[data-profile-chip]").click();
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  await settle(page);
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Next" }) });
  const current = editor.locator('nav button[aria-current="step"]');
  const stepButtons = editor.locator("nav button[title]");
  const expectStep = async (n: number, where: string) => {
    await settle(page, 300);
    await expect(current, `${where}: one current step`).toHaveCount(1);
    await expect(current).toContainText(String(n));
    await expect(editor.locator("nav button[aria-current]"), `${where}: no other aria-current`).toHaveCount(1);
    const look = await lookOf(current);
    expect(look.ring, `${where}: current step ring`).toBe(true);
    expect(look.fill, `${where}: white fill`).toEqual([255, 255, 255, 1]);
    await expectOneLook(page, where);
  };
  expect(await stepButtons.count()).toBeGreaterThan(2);
  await expectStep(1, "step 1");
  await editor.getByRole("button", { name: "Next" }).click();
  await expectStep(2, "step 2");
  await editor.getByRole("button", { name: "Next" }).click();
  await expectStep(3, "step 3");
  await editor.getByRole("button", { name: "Back", exact: true }).click();
  await expectStep(2, "back to step 2");
  await editor.locator('nav button[title="Tags"]').click();
  await expectStep(3, "visited step 3 clicked");

  // Tag mode switch: segmented choice with the header's look.
  const mode = page.locator('[data-segmented] [data-mode][aria-current="page"]');
  await expect(mode).toHaveCount(1);
  const group = editor.locator("[data-segmented]").first();
  await expect(group).toBeVisible();
  const auto = group.getByRole("button", { name: "Auto generate", exact: true });
  const manual = group.getByRole("button", { name: "Manual", exact: true });
  await settle(page, 300);
  await expect(auto).toHaveAttribute("aria-pressed", "true");
  await expect(manual).toHaveAttribute("aria-pressed", "false");
  const header = await lookOf(mode);
  const autoLook = await lookOf(auto);
  expect(autoLook.ring, "chosen tag mode: no ring").toBe(false);
  expect(autoLook.fill, "chosen fill = header segment's").toEqual(header.fill);
  expect(autoLook.fill).toEqual([255, 255, 255, 1]);
  expect(autoLook.layers, "chosen layers = header segment's").toEqual(header.layers);
  expect((await lookOf(manual)).fill[3], "unchosen unfilled").toBe(0);
  await expectOneLook(page, "tags step, auto");
  await cap.shot("09d-profile-editor-tags", "Profile editor, Tags step: tag mode switch with Auto generate chosen.", editor);
  await expect(editor.getByLabel("ID", { exact: true })).toHaveCount(0);
  await manual.click();
  await settle(page, 300);
  await expect(manual).toHaveAttribute("aria-pressed", "true");
  await expect(auto).toHaveAttribute("aria-pressed", "false");
  expect((await lookOf(manual)).fill, "manual raised").toEqual([255, 255, 255, 1]);
  expect((await lookOf(auto)).fill[3], "auto unfilled").toBe(0);
  await expect(editor.getByLabel("ID", { exact: true }).first()).toBeVisible();
  await expectOneLook(page, "tags step, manual");
});

// A segmented choice (header mode, export target) has one look, the
// raised white segment; the SELECTED ring stays for list and tile items.
test("selection has one look: segmented choice in header and export target", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 2) });
  await runDone(page);
  const mode = page.locator('[data-segmented] [data-mode][aria-current="page"]');
  const chosen = page.locator('[data-segmented] [data-export][aria-pressed="true"]');
  const other = page.locator('[data-segmented] [data-export][aria-pressed="false"]');
  await expect(mode).toHaveCount(1);
  await expect(chosen).toHaveCount(1);
  await settle(page, 300);
  const header = await lookOf(mode);
  const target = await lookOf(chosen);
  expect(target.ring, "chosen export segment has no ring").toBe(false);
  expect(target.fill, "chosen export segment: the header segment's fill").toEqual(header.fill);
  expect(target.fill, "white fill").toEqual([255, 255, 255, 1]);
  expect(target.layers, "chosen export segment: the header segment's shadow").toEqual(header.layers);
  expect(target.layers.some((x) => !x.inset && x.rgba[3] > 0 && x.lengths.some((v) => v > 0)), "visibly raised").toBe(true);
  expect((await lookOf(other)).fill[3], "unchosen segment unfilled").toBe(0);
  // The track is the header's too.
  const track = async (l: typeof mode) => lookOf(l.locator("xpath=ancestor::*[@data-segmented][1]"));
  expect((await track(chosen)).fill, "export track = header track").toEqual((await track(mode)).fill);
  // Choosing moves the look.
  const id = await other.getAttribute("data-export");
  await other.click();
  await settle(page, 300);
  const now = page.locator(`[data-export="${id}"]`);
  await expect(now).toHaveAttribute("aria-pressed", "true");
  expect((await lookOf(now)).fill, "new choice raised").toEqual([255, 255, 255, 1]);
  await expectOneLook(page, "analyse, export target switched");
});
