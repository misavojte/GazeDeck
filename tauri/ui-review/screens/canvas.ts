// The validation canvas and accuracy plot: ring and chip states, the detail
// view that must agree with them, and the plot rules.

import { expect, rings } from "./gui";
import type { Page } from "@playwright/test";
import { TARGET_TONE } from "../../app/lib/validation/episode-verdict";
import type { TargetScore } from "../../app/lib/types";
import { paints, contrast, composite } from "./paint";

type CanvasStates = Map<string, { ring: string; chip: string | null }>;

/** Canvas marks: each validation ring and accuracy
 *  chip carries the tone its state maps to, an unreliable ring is dashed,
 *  and its text holds 4.5:1 on its fill composited over the scene: the
 *  fixture frame's lightest grey (the monitor, 205) and, stricter, white. */
// The $lib table: the chip carries its target's state, the ring adds
// pending while an episode records.
const CHIP_TONE: Record<string, string> = TARGET_TONE;

const RING_TONE: Record<string, string> = { pending: "info", ...TARGET_TONE };

/** The validation plot as rendered, every element's box keyed by its
 *  target label (client px). */
export interface PlotEl { x: number; y: number; w: number; h: number; cx: number; cy: number; state: string | null; capped: boolean; fill: string; stroke: string; text: string; baseline: number | null }

export interface PlotGeometry {
  svg: PlotEl;
  surface: PlotEl;
  dots: Record<string, PlotEl>;
  vectors: Record<string, PlotEl>;
  rings: Record<string, PlotEl>;
  markers: Record<string, PlotEl>;
  labels: Record<string, PlotEl>;
  texts: Record<string, PlotEl>;
  html: string;
}

export async function plotGeometry(page: Page): Promise<PlotGeometry> {
  return page.getByTestId("vd-plot").evaluate((svg) => {
    // Class-set inks compute as oklch: one rgb form so specs compare strings.
    const g = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const rgb = (c: string) => {
      if (c === "none" || c.startsWith("url")) return c;
      g.clearRect(0, 0, 1, 1);
      g.fillStyle = c;
      g.fillRect(0, 0, 1, 1);
      const [r, gr, b, a] = g.getImageData(0, 0, 1, 1).data;
      return a === 0 ? "rgba(0, 0, 0, 0)" : `rgb(${r}, ${gr}, ${b})`;
    };
    const el = (e: Element) => {
      const r = e.getBoundingClientRect();
      const cs = getComputedStyle(e);
      // A text's anchor point in client px: font-independent, unlike its box (descent varies by host font).
      const baseline = e instanceof SVGTextElement
        ? new DOMPoint(e.x.baseVal[0].value, e.y.baseVal[0].value).matrixTransform(e.getScreenCTM()!).y
        : null;
      return {
        x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2,
        state: e.getAttribute("data-state"), capped: e.hasAttribute("data-capped"),
        fill: rgb(cs.fill), stroke: rgb(cs.stroke), text: (e.textContent ?? "").trim(), baseline,
      };
    };
    const all = (id: string) =>
      Object.fromEntries(Array.from(svg.querySelectorAll(`[data-testid="${id}"]`)).map((e) => [e.getAttribute("data-label")!, el(e)]));
    return {
      svg: el(svg), surface: el(svg.querySelector('[data-testid="vd-surface"]')!),
      dots: all("vd-dot"), vectors: all("vd-vector"), rings: all("vd-ring"), markers: all("vd-marker"),
      labels: all("vd-label"), texts: all("vd-acc-text"), html: svg.outerHTML,
    };
  });
}

/** Every drawn glyph's box inside the svg box: none clipped. */
export function expectGlyphsInside(g: PlotGeometry, what: string) {
  for (const [kind, els] of Object.entries({ dot: g.dots, ring: g.rings, marker: g.markers, label: g.labels, text: g.texts })) {
    for (const [l, b] of Object.entries(els)) {
      const inside = b.x >= g.svg.x - 0.5 && b.y >= g.svg.y - 0.5 && b.x + b.w <= g.svg.x + g.svg.w + 0.5 && b.y + b.h <= g.svg.y + g.svg.h + 0.5;
      expect(inside, `${what}: ${kind} ${l} inside the plot`).toBe(true);
    }
  }
}

export const hasDirection = (t: TargetScore) =>
  t.matched_fixation &&
  [t.acc_deg, t.acc_x_deg, t.acc_y_deg].every((v) => typeof v === "number" && Number.isFinite(v)) &&
  !(Math.hypot(t.acc_x_deg!, t.acc_y_deg!) === 0 && t.acc_deg! > 0);

/** Per target label, the canvas ring's state and its accuracy chip's (null
 *  when no chip shows). */
export async function canvasStates(page: Page): Promise<CanvasStates> {
  const out: CanvasStates = new Map();
  for (const r of await rings(page).all()) {
    const label = (await r.getAttribute("data-label"))!;
    const chip = page.locator(`[data-testid="validation-acc-chip"][data-label="${label}"]`);
    out.set(label, { ring: (await r.getAttribute("data-state"))!, chip: (await chip.count()) ? await chip.getAttribute("data-state") : null });
  }
  return out;
}

/** The open detail's rows and dots read the state the canvas drew for each
 *  target (one per-target rule). Returns the row states seen. */
export async function expectDetailMatchesCanvas(page: Page, canvas: CanvasStates, where: string): Promise<Set<string>> {
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByTestId("vd-row"), `${where}: one row per ring`).toHaveCount(canvas.size);
  const seen = new Set<string>();
  for (const [label, c] of canvas) {
    const row = await dialog.locator(`[data-testid="vd-row"][data-label="${label}"]`).getAttribute("data-state");
    expect(row, `${where}: ${label} row vs ring`).toBe(c.ring);
    if (c.chip !== null) expect(c.chip, `${where}: ${label} chip vs ring`).toBe(c.ring);
    const dot = dialog.locator(`[data-testid="vd-dot"][data-label="${label}"]`);
    if (await dot.count()) expect(await dot.getAttribute("data-state"), `${where}: ${label} dot vs ring`).toBe(c.ring);
    seen.add(row!);
  }
  return seen;
}

export async function expectCanvasMarks(page: Page, where: string): Promise<Set<string>> {
  const marks = await paints(page.locator('[data-testid="validation-ring"], [data-testid="validation-acc-chip"]'));
  expect(marks.length, `${where}: canvas marks shown`).toBeGreaterThan(0);
  const seen = new Set<string>();
  for (const m of marks) {
    const map = m.role === "ring" ? RING_TONE : CHIP_TONE;
    const what = `${where}: ${m.role} ${m.state}`;
    expect(m.role === "ring" || m.role === "caption", `${what}: role`).toBe(true);
    expect(m.tone, `${what}: tone`).toBe(map[m.state ?? ""]);
    if (m.role === "ring") expect(m.borderStyle, `${what}: border`).toBe(m.state === "unreliable" ? "dashed" : "solid");
    for (const grey of [205, 255]) {
      const fill = composite(m.bg, [grey, grey, grey, 1]);
      expect(contrast(m.fg, fill), `${what}: text on its fill over grey ${grey}`).toBeGreaterThanOrEqual(4.5);
    }
    seen.add(`${m.role}:${m.state}`);
  }
  return seen;
}

/** Per dot, against the fixture's own numbers:
 *  length from acc_deg at one deg scale (capped dots past the cap, all at
 *  one length), direction from the per-axis angles, inside the ring iff
 *  acc_deg <= threshold, and the dot's state is that rule's. */
export async function expectPlotRules(page: Page, targets: TargetScore[], thr: number): Promise<PlotGeometry> {
  const g = await plotGeometry(page);
  const cappedLen: number[] = [];
  for (const t of targets) {
    const dot = g.dots[t.label];
    if (!hasDirection(t)) {
      expect(dot, `${t.label}: no dot without a direction`).toBeUndefined();
      continue;
    }
    const acc = t.acc_deg!;
    const c = g.markers[t.label];
    const ringR = g.rings[t.label].w / 2;
    const dx = dot.cx - c.cx;
    const dy = dot.cy - c.cy;
    const dist = Math.hypot(dx, dy);
    const want = acc / thr;
    if (dot.capped) {
      expect(want, `${t.label}: capped only past the cap`).toBeGreaterThan(dist / ringR);
      cappedLen.push(dist);
    } else {
      expect(Math.abs(dist / ringR - want), `${t.label}: distance / ring vs acc / threshold`).toBeLessThanOrEqual(0.02 * want);
    }
    const angle = (Math.atan2(dy, dx) * 180) / Math.PI;
    const wantAngle = (Math.atan2(t.acc_y_deg!, t.acc_x_deg!) * 180) / Math.PI;
    const off = Math.abs(((angle - wantAngle + 540) % 360) - 180);
    expect(off, `${t.label}: direction from the per-axis angles`).toBeLessThanOrEqual(2);
    expect(dist <= ringR, `${t.label}: inside the ring iff acc <= threshold`).toBe(acc <= thr);
    expect(dot.state, `${t.label}: state`).toBe(acc <= thr ? "pass" : "warn");
  }
  for (const l of cappedLen) expect(Math.abs(l - cappedLen[0]), "capped dots share one length").toBeLessThanOrEqual(0.01 * cappedLen[0]);
  return g;
}
