// Where GUI parts sit: boxes, columns, in-view and overflow checks, and the
// window widths a layout is checked at. Shared by the screen groups that judge layout.

import { expect, rings } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { rowOrderOn, settle, WIDTHS, type RowCheck } from "../capture";

export const meets = (a: Box, b: Box) => a.x < b.x + b.width - 0.5 && b.x < a.x + a.width - 0.5 && a.y < b.y + b.height - 0.5 && b.y < a.y + a.height - 0.5;

/** The scrolling card body around `field` (nearest ancestor with overflow-y auto). */
export const scrollBody = (field: Locator) =>
  field.evaluateHandle((el) => {
    let s = el.parentElement;
    while (s && getComputedStyle(s).overflowY !== "auto") s = s.parentElement;
    return s!;
  });

export const overlayGrid = (page: Page) => page.locator("[data-live-overlays]");

/** The overlays that must never cover each other (the gaze label follows the
 *  gaze and is not one of them). */
export const SLOTTED: [string, (page: Page) => Locator][] = [
  ["link banner", (p) => p.getByTestId("link-lost-banner")],
  ["pose-refused panel", (p) => p.getByTestId("pose-refused-panel")],
  ["verdict caption", (p) => p.getByTestId("verdict-caption")],
  ["REC pill", (p) => p.locator("[data-rec-overlay]")],
  ["pose caption", (p) => p.getByTestId("pose-caption")],
];

export type Loc = ReturnType<Page["locator"]>;

export const leftsOf = (loc: Locator) => loc.evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().left * 10) / 10));

/** Box of the element's text (glyphs), not of the element: where alignment and insets show. */
export const textBox = (l: Locator) =>
  l.evaluate((el) => {
    const r = document.createRange();
    r.selectNodeContents(el);
    const b = r.getBoundingClientRect();
    return { left: b.left, right: b.right, top: b.top, bottom: b.bottom };
  });

const rightsOf = (loc: Locator) => loc.evaluateAll((els) => els.map((e) => Math.round(e.getBoundingClientRect().right * 10) / 10));

export const H3_SIZES = [{ width: 1440, height: 900 }, { width: 1024, height: 700 }] as const;

/** Every shown slotted overlay is inside the canvas and clear of the others;
 *  `need` names the ones this state must show. */
export async function expectSlotsApart(page: Page, where: string, need: string[] = []) {
  const canvas = (await overlayGrid(page).boundingBox())!;
  const shown: [string, Box][] = [];
  for (const [name, loc] of SLOTTED) {
    const l = loc(page);
    // An empty slot (pose caption without a badge) has no box: not shown, nothing to overlap.
    const b = (await l.count()) === 0 ? null : await l.boundingBox();
    if (!b || b.width === 0 || b.height === 0) {
      expect(need, `${where}: ${name} shown`).not.toContain(name);
      continue;
    }
    expect(within(b, canvas), `${where}: ${name} inside the canvas`).toBe(true);
    shown.push([name, b]);
  }
  for (let i = 0; i < shown.length; i++)
    for (let j = i + 1; j < shown.length; j++)
      expect(meets(shown[i][1], shown[j][1]), `${where}: ${shown[i][0]} clear of ${shown[j][0]}`).toBe(false);
}

/** No toast box (line, list, float) covers the canvas or the aside. */
export async function expectToastsOffLive(page: Page, where: string) {
  const canvas = (await overlayGrid(page).boundingBox())!;
  const aside = (await page.locator("aside").first().boundingBox())!;
  for (const b of await page.locator("[data-toast]").all()) {
    const box = (await b.boundingBox())!;
    expect(meets(box, canvas), `${where}: a toast over the canvas`).toBe(false);
    expect(meets(box, aside), `${where}: a toast over the aside`).toBe(false);
  }
}

/** A hit test at every drawn ring's centre lands on that ring. */
export async function expectRingsOnTop(page: Page, where: string) {
  const n = await rings(page).count();
  expect(n, `${where}: rings drawn`).toBeGreaterThan(0);
  for (let i = 0; i < n; i++) {
    const hit = await rings(page).nth(i).evaluate((ring) => {
      const r = ring.getBoundingClientRect();
      const el = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return el ? ring.contains(el) : false;
    });
    expect(hit, `${where}: ring ${i} reached at its centre`).toBe(true);
  }
}

type Box = { x: number; y: number; width: number; height: number };

export const within = (a: Box, c: Box) => a.x >= c.x - 0.5 && a.y >= c.y - 0.5 && a.x + a.width <= c.x + c.width + 0.5 && a.y + a.height <= c.y + c.height + 0.5;

/** Fully inside the viewport and the topmost element at its centre: what the
 *  operator can see and click without scrolling. */
export async function expectInView(page: Page, loc: Loc, what: string) {
  const vp = page.viewportSize()!;
  const box = await loc.boundingBox();
  expect(box, `${what}: rendered`).not.toBeNull();
  const b = box!;
  const inside = b.x >= 0 && b.y >= 0 && b.x + b.width <= vp.width + 0.5 && b.y + b.height <= vp.height + 0.5;
  expect(inside, `${what}: inside ${vp.width}x${vp.height}, box ${JSON.stringify(b)}`).toBe(true);
  const topmost = await loc.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return !!hit && (hit === el || el.contains(hit));
  });
  expect(topmost, `${what}: not covered at ${vp.width}x${vp.height}`).toBe(true);
}

/** Every element of `loc` starts (or ends) at one x (2 px); at least `min`. */
export async function expectOneX(loc: Locator, what: string, min = 2, edge: "left" | "right" = "left") {
  const xs = edge === "left" ? await leftsOf(loc) : await rightsOf(loc);
  expect(xs.length, `${what}: cells found`).toBeGreaterThanOrEqual(min);
  expect(Math.max(...xs) - Math.min(...xs), `${what}: ${edge} x ${xs.join(", ")}`).toBeLessThanOrEqual(2);
}

/** Nothing in `loc` scrolls sideways: each element's content fits its box. */
export async function expectNoOverflow(loc: Locator, what: string) {
  const over = await loc.evaluateAll((els) => els.map((e) => e.scrollWidth - e.clientWidth).filter((d) => d > 0));
  expect(over, `${what}: scrollWidth over clientWidth`).toEqual([]);
}

/** Run `fn` at each capture width, the viewport restored after. */
export async function atWidths(page: Page, fn: (width: number) => Promise<void>) {
  const original = page.viewportSize()!;
  for (const w of WIDTHS) {
    await page.setViewportSize({ width: w.width, height: w.height });
    await settle(page, 250);
    await fn(w.width);
  }
  await page.setViewportSize(original);
  await settle(page, 150);
}

/** `rowOrder` at each capture width, the viewport restored after. */
export async function rowsAtWidths(page: Page): Promise<{ width: number; check: RowCheck }[]> {
  const original = page.viewportSize()!;
  const out: { width: number; check: RowCheck }[] = [];
  for (const w of WIDTHS) {
    await page.setViewportSize({ width: w.width, height: w.height });
    await settle(page, 250);
    out.push({ width: w.width, check: await rowOrderOn(page) });
  }
  await page.setViewportSize(original);
  await settle(page, 150);
  return out;
}

/** Both window sizes: toasts off the live screen, slots apart, rings on top. */
export async function expectLiveLayout(page: Page, where: string, opts: { rings?: boolean } = {}) {
  for (const size of H3_SIZES) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const at = `${where} ${size.width}x${size.height}`;
    await expectToastsOffLive(page, at);
    await expectSlotsApart(page, at);
    if (opts.rings) await expectRingsOnTop(page, at);
  }
  await page.setViewportSize(H3_SIZES[0]);
  await settle(page, 250);
}
