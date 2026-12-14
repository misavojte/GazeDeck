// One capture = a screenshot at each width, axe-core's WCAG 2.2 AA findings,
// and (on request) the keyboard tab order, written as `<name>.png` /
// `<name>.json` into the screens folder (`paths.ts`). `teardown.ts` indexes them.

import fs from "node:fs";
import path from "node:path";
import AxeBuilder from "@axe-core/playwright";
import { test, type CDPSession, type Locator, type Page } from "@playwright/test";
import { SCREENS } from "./paths";

export const WIDTHS = [
  { tag: "", width: 1440, height: 900 },
  { tag: "-narrow", width: 1024, height: 700 },
];

export interface TabStop {
  n: number;
  element: string;
  /** The name the browser gives assistive tech (Chromium's accessibility tree), uncut. */
  name: string;
  /** Its accessible description, as the browser computes it. */
  description: string;
  /** `long`: name over `LONG_NAME` characters; `changing`: the same node read again at walk end has another name (wins over `long`). */
  flag?: "long" | "changing";
  /** The node left the document before the walk ended: its name could not be read again, so it is not flagged. */
  gone?: true;
  /** Child indices from `document.documentElement`: a stop's identity. */
  path: string;
  /** What the ring measured: `2px 5.7:1`, or why it fails (`none`, `1px`,
   *  `2.1:1`, `clipped by ...`), or `behind dialog`. */
  ring: string;
  /** Contrast of the ring against what it is painted on; null without a ring. */
  contrast: number | null;
  /** Solid outline, at least 2 px, 3:1 against what it is painted on, not
   *  clipped by a scroller on its containing-block chain. */
  focusVisible: boolean;
  /** Under an open dialog: Tab can no longer reach it, so a walk fails on it. */
  covered: boolean;
}

export interface TabWalk {
  stops: TabStop[];
  /** The walk hit its cap before Tab came back to the first stop. */
  capped: boolean;
}

export interface CaptureRecord {
  name: string;
  what: string;
  /** The locator `shot` asserted on screen and topmost, before the first
   *  width and after the last (`Locator.toString()`). Absent in an older
   *  json: INDEX reads it `not asserted`. */
  subject?: string;
  /** The title of the test that took the shot: teardown refuses two shots of
   *  one test with the same subject. */
  test?: string;
  files: string[];
  axe: { id: string; impact: string | null; help: string; nodes: string[] }[];
  tabOrder?: TabStop[];
  /** The tab walk hit its cap before it came back to its first stop. */
  tabCapped?: boolean;
  consoleErrors: string[];
  /** Repeated rows whose cells do not share columns, per width (`rowOrder`),
   *  at most `ROWS_CAP` per width; empty when clean. */
  rows?: RowEntry[];
  /** Entries over every width, uncapped: what runs are compared on. */
  rowsTotal?: number;
  /** Why the row check threw at a width (`1440: ...`): the screen was not
   *  measured there, which counts as an increase. */
  rowsError?: string;
  /** Running infinite animations (`motionCensus`): `infinite` with no
   *  motion preference (only `[data-wait]` spinners may run), `reduced`
   *  under reduced motion (always 0, or the shot throws). Absent in an older
   *  json: INDEX reads it `not measured`. */
  motion?: { infinite: number; reduced: number };
}

/** One column of repeated rows that does not line up. `x`: the cells' left
 *  edges and right edges both spread over more than 2 px. `number`: a
 *  column of mostly-digit cells with a digit set in a proportional face
 *  (neither monospace nor tabular-nums), so its digits do not stack. */
export interface RowEntry {
  width: number;
  /** DOM path of the rows' container, as `TabStop.path` writes it. */
  container: string;
  /** The container as `tag.class`, for a reader. */
  what: string;
  /** The cell's named grid column, else its index among the row's cells. */
  cell: string;
  kind: "x" | "number";
  /** Left x of the offending cells, one per row that has the cell. */
  xs: number[];
}

/** A container `rowOrder` judged, and its row count. */
export interface RowsMeasured {
  container: string;
  what: string;
  rows: number;
}

export interface RowCheck {
  entries: Omit<RowEntry, "width">[];
  measured: RowsMeasured[];
}

export interface WidthRows {
  width: number;
  entries: RowEntry[];
  error?: string;
}

export const ROWS_CAP = 20;

/** Repeated rows that do not share columns, measured in the page. Self-contained: Playwright sends
 *  it as source.
 *
 *  A row is a visible child with 2 or more visible cells (its element
 *  children in flow), two of them side by side. A container's rows group
 *  by tag, display and class list (sharing at least half of it: one
 *  template); a group of 3 or more that starts at one left x
 *  (2 px) and stacks downwards is judged. A child that is no row (a reason
 *  line under a row) joins no group and breaks none. A cell's key is its
 *  named grid column when it has one, else its index among the row's cells.
 *  A key is misaligned when both its left and its right edges spread over
 *  2 px across the rows that have it (a right-aligned column lines up on
 *  its right edge). A column whose cells are mostly digits is a number
 *  column; it is flagged when a digit in it is set in a proportional face,
 *  judged on the element that holds the digit, not the cell (a column
 *  header such as "p50" is a name, not a number). One entry per
 *  container, key and kind, never one per row. Rows in different
 *  containers that carry one `data-row-group` value form one more group,
 *  judged alike; its container is the first row. */
function rowOrderIn(pathOf: (n: Element) => string): RowCheck {
  const desc = (n: Element) => {
    const classes = typeof n.className === "string" ? n.className.trim().split(/\s+/).filter(Boolean) : [];
    return `${n.tagName.toLowerCase()}${classes.length ? `.${classes.slice(0, 3).join(".")}` : ""}`;
  };
  const shown = (el: Element) => {
    if (el.closest("svg")) return false;
    const s = getComputedStyle(el);
    if (s.display === "none" || s.visibility === "hidden" || s.position === "absolute" || s.position === "fixed") return false;
    const r = el.getBoundingClientRect();
    return r.width > 1 && r.height > 1;
  };
  const cellsOf = (row: Element) => Array.from(row.children).filter(shown);
  const isRow = (row: Element) => {
    const cells = cellsOf(row).map((c) => c.getBoundingClientRect());
    if (cells.length < 2) return false;
    for (let i = 0; i < cells.length; i++) {
      for (let j = i + 1; j < cells.length; j++) {
        const a = cells[i];
        const b = cells[j];
        const sameLine = a.top < b.bottom - 1 && b.top < a.bottom - 1;
        const apart = a.right <= b.left + 1 || b.right <= a.left + 1;
        if (sameLine && apart) return true;
      }
    }
    return false;
  };
  const MONO = /monospace|mono\b|consolas|courier|menlo/i;
  const digitShare = (t: string) => {
    const chars = t.replace(/\s+/g, "");
    if (!chars || !/\d/.test(chars)) return 0;
    return (chars.match(/[0-9.,:°%\-−/]/g) ?? []).length / chars.length;
  };
  /** A digit of the cell set in a proportional face: the style of the
   *  element holding the digit text, so a cell that wraps its number in a
   *  `font-mono` span is tabular. */
  const proportional = (cell: Element) => {
    const walk = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      if (!/\d/.test(n.textContent ?? "") || !n.parentElement) continue;
      const s = getComputedStyle(n.parentElement);
      if (!MONO.test(s.fontFamily) && !s.fontVariantNumeric.includes("tabular-nums")) return true;
    }
    return false;
  };
  const spread = (xs: number[]) => Math.max(...xs) - Math.min(...xs);
  const classesOf = (el: Element) => new Set(typeof el.className === "string" ? el.className.trim().split(/\s+/).filter(Boolean) : []);
  /** Rows of one template share at least half of their classes (a selected
   *  row adds a few); a header, an axis and a legend under one chart do not. */
  const alike = (a: Set<string>, b: Set<string>) => {
    if (a.size === 0 && b.size === 0) return true;
    const shared = [...a].filter((c) => b.has(c)).length;
    return shared * 2 >= Math.max(a.size, b.size);
  };

  const entries: RowCheck["entries"] = [];
  const measured: RowsMeasured[] = [];
  // Declared before use: the page gets this function's source only, so judge must live inside it.
  function judge(rows: Element[], container: Element) {
    if (rows.length < 3) return;
    const boxes = rows.map((r) => r.getBoundingClientRect());
    if (boxes.some((b) => Math.abs(b.left - boxes[0].left) > 2)) return;
    if (boxes.some((b, i) => i > 0 && b.top <= boxes[i - 1].top)) return;
    const where = { container: pathOf(container), what: desc(container) };
    measured.push({ ...where, rows: rows.length });
    const columns = new Map<string, Element[]>();
    for (const row of rows) {
      cellsOf(row).forEach((cell, i) => {
        const named = getComputedStyle(cell).gridColumnStart;
        const key = named && named !== "auto" ? named : String(i);
        columns.set(key, [...(columns.get(key) ?? []), cell]);
      });
    }
    for (const [cell, cells] of columns) {
      const rects = cells.map((c) => c.getBoundingClientRect());
      if (cells.length > 1 && spread(rects.map((r) => r.left)) > 2 && spread(rects.map((r) => r.right)) > 2) {
        entries.push({ ...where, cell, kind: "x", xs: rects.map((r) => Math.round(r.left)) });
      }
      // A column header ("p50") names the column; it holds no magnitude.
      const numeric = cells.filter((c) => !c.matches("th, [role='columnheader']") && digitShare(c.textContent ?? "") >= 0.6);
      if (numeric.length * 2 > cells.length && numeric.some(proportional)) {
        entries.push({ ...where, cell, kind: "number", xs: numeric.map((c) => Math.round(c.getBoundingClientRect().left)) });
      }
    }
  }
  for (const container of Array.from(document.body.querySelectorAll("*"))) {
    if (container.children.length < 3 || !shown(container)) continue;
    const groups: Element[][] = [];
    for (const child of Array.from(container.children)) {
      if (!shown(child) || !isRow(child)) continue;
      const display = getComputedStyle(child).display;
      const group = groups.find(
        (g) => g[0].tagName === child.tagName && getComputedStyle(g[0]).display === display && alike(classesOf(g[0]), classesOf(child)),
      );
      if (group) group.push(child);
      else groups.push([child]);
    }
    for (const rows of groups) judge(rows, container);
  }
  // Opted-in rows across containers (an opened detail line per table row), document order.
  const named = new Map<string, Element[]>();
  for (const row of Array.from(document.body.querySelectorAll("[data-row-group]"))) {
    if (!shown(row) || !isRow(row)) continue;
    const name = row.getAttribute("data-row-group") ?? "";
    named.set(name, [...(named.get(name) ?? []), row]);
  }
  for (const rows of named.values()) judge(rows, rows[0]);
  return { entries, measured };
}

/** The row check at one width; a throw becomes the width's `error`, so the
 *  PNG and json are still written. `check` is replaceable for a spec. */
export async function measureRows(
  page: Page,
  width: number,
  check: (page: Page) => Promise<RowCheck> = rowOrderOn,
): Promise<WidthRows> {
  try {
    const r = await check(page);
    return { width, entries: r.entries.map((e) => ({ width, ...e })) };
  } catch (e) {
    return { width, entries: [], error: `${width}: ${String(e).slice(0, 200)}` };
  }
}

/** The record's `rows` (capped per width), `rowsTotal` (uncapped) and
 *  `rowsError` from each width's check. */
export function rowFields(perWidth: WidthRows[]): Pick<CaptureRecord, "rows" | "rowsTotal" | "rowsError"> {
  const errors = perWidth.filter((w) => w.error).map((w) => w.error!);
  return {
    rows: perWidth.flatMap((w) => w.entries.slice(0, ROWS_CAP)),
    rowsTotal: perWidth.reduce((n, w) => n + w.entries.length, 0),
    ...(errors.length ? { rowsError: errors.join("; ") } : {}),
  };
}

/** Wait, then until no Web Animation is running. Svelte transitions run
 *  through that API, out of reach of the harness's no-motion CSS, and a
 *  capture taken mid-fade differs from run to run. */
export async function settle(page: Page, ms = 400) {
  await page.waitForTimeout(ms);
  await page
    .waitForFunction(() => document.getAnimations().every((a) => a.playState !== "running"), null, { timeout: 5000 })
    .catch(() => {});
}

/** The id of the no-motion style `open()` injects for deterministic
 *  screenshots. The motion census disables it while it counts: under it no
 *  CSS animation exists, so a count would always read 0. */
export const STILL_STYLE_ID = "ui-review-still";

/** One running infinite animation: where (`TabStop.path` form), what, and
 *  whether it turns inside a `[data-wait]` spinner. */
export interface MotionEntry {
  path: string;
  what: string;
  wait: boolean;
}

/** Infinite animations running under each emulated preference, and every
 *  `[data-wait]` that is not a bare spinner. */
export interface MotionCensus {
  infinite: MotionEntry[];
  reduced: MotionEntry[];
  waitProblems: string[];
}

/** Runs in the page (self-contained): every running animation that never
 *  ends, and every `[data-wait]` breaking the spinner rule (no text, at most
 *  64 x 64 CSS px, not inside another `[data-wait]`, no HTML descendant: the
 *  mark sits on the spinner itself, not on a wrapper). */
function runningInfinite(pathOf: (n: Element) => string): { running: MotionEntry[]; waitProblems: WaitProblem[] } {
  const desc = (n: Element) => {
    const cls = (n.getAttribute("class") ?? "").trim().split(/\s+/).filter(Boolean);
    const anim = cls.find((c) => /animate|signal|spin|ping|pulse/.test(c)) ?? cls[0];
    return `${n.tagName.toLowerCase()}${anim ? `.${anim}` : ""}`;
  };
  const running: MotionEntry[] = [];
  for (const a of document.getAnimations()) {
    const effect = a.effect as KeyframeEffect | null;
    if (!effect || effect.getTiming().iterations !== Infinity || a.playState !== "running") continue;
    const t = effect.target;
    if (!t) continue;
    // Allowed only on the spinner itself: the target is the `[data-wait]`
    // element or lies in its <svg>, never in a card or halo marked around it.
    const marked = t.closest("[data-wait]");
    running.push({ path: pathOf(t), what: desc(t), wait: marked !== null && marked === (t.closest("svg") ?? t) });
  }
  const waitProblems: WaitProblem[] = [];
  for (const el of Array.from(document.querySelectorAll("[data-wait]"))) {
    const path = pathOf(el);
    const at = `${desc(el)} at ${path}`;
    const add = (kind: string, msg: string) => waitProblems.push({ kind, path, msg });
    if ((el.textContent ?? "").trim()) add("text", `[data-wait] holds text: ${at}`);
    const r = el.getBoundingClientRect();
    if (r.width > 64 || r.height > 64) add("size", `[data-wait] is ${Math.round(r.width)} x ${Math.round(r.height)} px, over 64 x 64: ${at}`);
    if (el.parentElement?.closest("[data-wait]")) add("nested", `[data-wait] nested in another: ${at}`);
    if (Array.from(el.querySelectorAll("*")).some((d) => d instanceof HTMLElement)) {
      add("html", `[data-wait] is not the spinner itself (holds an HTML element): ${at}`);
    }
  }
  return { running, waitProblems };
}

/** Runs `fn` with the injected no-motion style disabled, so CSS animations
 *  and transitions exist; restores reduced motion and the style after, so a
 *  later `settle` or tab walk sees a still page again. */
export async function withMotion<T>(page: Page, fn: () => Promise<T>): Promise<T> {
  const still = (on: boolean) =>
    page.evaluate(
      ([id, off]) => {
        const s = document.getElementById(id) as HTMLStyleElement | null;
        if (s) s.disabled = off;
      },
      [STILL_STYLE_ID, !on] as const,
    );
  await still(false);
  try {
    return await fn();
  } finally {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await still(true);
  }
}

/** One `[data-wait]` rule broken: `kind` + `path` name it in either pass (a
 *  spinning box's size, so its message, differs between passes). */
interface WaitProblem {
  kind: string;
  path: string;
  msg: string;
}

/** Counts running infinite animations under reduced motion, then under
 *  no preference (after 150 ms, not `settle`: a spinner never settles).
 *  `[data-wait]` problems of both passes: a spinner may mount under one only. */
export async function motionCensus(page: Page): Promise<MotionCensus> {
  const pass = () => page.evaluate(`(${runningInfinite})(${domPathIn})`) as Promise<ReturnType<typeof runningInfinite>>;
  return withMotion(page, async () => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    const reduced = await pass();
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await page.waitForTimeout(150);
    const free = await pass();
    const seen = new Map<string, string>();
    for (const p of [...free.waitProblems, ...reduced.waitProblems]) {
      const key = `${p.kind} ${p.path}`;
      if (!seen.has(key)) seen.set(key, p.msg);
    }
    return { infinite: free.running, reduced: reduced.running, waitProblems: [...seen.values()] };
  });
}

/** The motion policy: nothing runs
 *  forever under reduced motion; otherwise only a `[data-wait]` spinner of
 *  an indeterminate wait does, and each `[data-wait]` is a bare spinner. */
export function motionProblems(m: MotionCensus): string[] {
  return [
    ...m.reduced.map((e) => `infinite animation under reduced motion: ${e.what} at ${e.path}`),
    ...m.infinite.filter((e) => !e.wait).map((e) => `infinite animation outside a [data-wait] spinner: ${e.what} at ${e.path}`),
    ...m.waitProblems,
  ];
}

/** How one element paints selection: what `selectionCensus` and the spec's
 *  `selection has one look` read. Colours are sRGB bytes plus alpha. */
export interface SelectionLook {
  /** A box-shadow layer that is the selection ring (see `selectionLook`). */
  ring: boolean;
  /** Every box-shadow layer: colour, lengths, inset. */
  layers: { rgba: number[]; lengths: number[]; inset: boolean }[];
  fill: number[];
  border: number[];
  text: number[];
  accent: number[];
  outlineStyle: string;
  outlineWidth: number;
  outlineOffset: number;
  /** Tag, data-testid and text, to name the element in a failure. */
  what: string;
}

/** Tailwind 4 slate-700 (`oklch(37.2% 0.044 257.287)`) in sRGB bytes: the
 *  one selection colour (`SELECTED` in app/lib/tone.ts). A literal, not an
 *  import, so the census is an oracle independent of tone.ts. */
export const SELECTION_RGB = [49, 65, 88];

/** Reads `el`'s selection paint. In the page, self-contained (Playwright
 *  sends it as source). The ring is a box-shadow layer with spread 2 px,
 *  no blur or offset, not inset, alpha 1, colour SELECTION_RGB +-2 (the
 *  bytes are repeated here: a page function cannot import). */
export function selectionLook(el: Element): SelectionLook {
  const expected = [49, 65, 88];
  const w = window as unknown as { __selCtx?: CanvasRenderingContext2D };
  if (!w.__selCtx) {
    const c = document.createElement("canvas");
    c.width = c.height = 1;
    w.__selCtx = c.getContext("2d", { willReadFrequently: true })!;
  }
  const ctx = w.__selCtx;
  // Any CSS colour (Tailwind 4 computes oklch and color-mix) to sRGB bytes.
  const rgba = (css: string): number[] => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "rgba(0, 0, 0, 0)";
    ctx.fillStyle = css;
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0], d[1], d[2], Math.round((d[3] / 255) * 100) / 100];
  };
  // Split on commas outside parentheses: layers, then tokens.
  const split = (s: string, sep: RegExp) => {
    const out: string[] = [];
    let depth = 0;
    let cur = "";
    for (const ch of s) {
      if (ch === "(") depth++;
      if (ch === ")") depth--;
      if (depth === 0 && sep.test(ch)) {
        if (cur.trim()) out.push(cur.trim());
        cur = "";
      } else cur += ch;
    }
    if (cur.trim()) out.push(cur.trim());
    return out;
  };
  const cs = getComputedStyle(el);
  const shadow = cs.boxShadow;
  const layers = shadow === "none" ? [] : split(shadow, /,/).map((layer) => {
    const tokens = split(layer, /\s/);
    const lengths: number[] = [];
    let colour = "currentcolor";
    let inset = false;
    for (const t of tokens) {
      if (t === "inset") inset = true;
      else if (/^-?[\d.]+(px)?$/.test(t)) lengths.push(parseFloat(t));
      else colour = t;
    }
    return { rgba: rgba(colour === "currentcolor" ? cs.color : colour), lengths, inset };
  });
  const ring = layers.some((l) =>
    !l.inset &&
    l.lengths.length === 4 && l.lengths[0] === 0 && l.lengths[1] === 0 && l.lengths[2] === 0 && l.lengths[3] === 2 &&
    l.rgba[3] === 1 &&
    [0, 1, 2].every((i) => Math.abs(l.rgba[i] - expected[i]) <= 2),
  );
  const testid = el.getAttribute("data-testid");
  const text = (el.textContent ?? "").replace(/\s+/g, " ").trim().slice(0, 40);
  return {
    ring,
    layers,
    fill: rgba(cs.backgroundColor),
    border: rgba(cs.borderTopColor),
    text: rgba(cs.color),
    accent: rgba(cs.accentColor === "auto" ? "rgba(0, 0, 0, 0)" : cs.accentColor),
    outlineStyle: cs.outlineStyle,
    outlineWidth: parseFloat(cs.outlineWidth) || 0,
    outlineOffset: parseFloat(cs.outlineOffset) || 0,
    what: `${el.tagName.toLowerCase()}${testid ? `[data-testid=${testid}]` : ""} "${text}"`,
  };
}

/** The selection census, in the page. `look` is `selectionLook`, passed as
 *  source. Direction 1: each rendered element with aria-pressed,
 *  aria-current ("true" or "step") or aria-selected "true" computes the ring, unless it is an
 *  activity toggle (`data-tone-role="action"` with a `data-tone`).
 *  Direction 2: each rendered element computing the ring carries one of
 *  those states (a canvas and the :focus-visible element exempt). Only
 *  elements without client rects are skipped: one behind a modal backdrop
 *  is still measured, so a covered mis-styled row cannot escape.
 *  Segmented choice (track `[data-segmented]`, `SEGMENT` in tone.ts): its segments skip direction 1; each group has
 *  exactly one chosen segment, white fill and a visible raise (non-inset shadow layer with alpha > 0 and a length > 0:
 *  Tailwind 4's transparent placeholder layers do not count), no ring; an unchosen segment is not white. */
function selectionCensusIn(look: (el: Element) => SelectionLook): string[] {
  const problems: string[] = [];
  const STATE = '[aria-pressed="true"],[aria-current="true"],[aria-current="step"],[aria-selected="true"]';
  for (const el of Array.from(document.querySelectorAll(STATE))) {
    if (el.getClientRects().length === 0) continue;
    if (el.getAttribute("data-tone-role") === "action" && el.hasAttribute("data-tone")) continue;
    if (el.closest("[data-segmented]")) continue;
    const l = look(el);
    if (!l.ring) problems.push(`selected without the SELECTED ring: ${l.what}`);
  }
  const CHOSEN = '[aria-pressed="true"],[aria-current="page"],[aria-current="true"]';
  for (const group of Array.from(document.querySelectorAll("[data-segmented]"))) {
    if (group.getClientRects().length === 0) continue;
    const segments = Array.from(group.querySelectorAll("button"));
    const chosen = segments.filter((s) => s.matches(CHOSEN));
    const name = look(group).what;
    if (chosen.length !== 1) problems.push(`segmented choice with ${chosen.length} chosen segments, not 1: ${name}`);
    for (const s of segments) {
      const l = look(s);
      if (l.ring) problems.push(`SELECTED ring on a segment (a chosen segment is raised): ${l.what}`);
      if (!chosen.includes(s)) {
        if (l.fill.join(",") === "255,255,255,1") problems.push(`unchosen segment white, as the chosen one: ${l.what}`);
        continue;
      }
      const white = l.fill.join(",") === "255,255,255,1";
      const raised = l.layers.some((x) => !x.inset && x.rgba[3] > 0 && x.lengths.some((v) => v > 0));
      if (!white || !raised) problems.push(`chosen segment not white and raised (fill ${l.fill.join(",")}, raised ${raised}): ${l.what}`);
    }
  }
  for (const el of Array.from(document.querySelectorAll("body *"))) {
    if (el.matches(STATE) || el.tagName === "CANVAS" || el.matches(":focus-visible")) continue;
    if (el.getClientRects().length === 0) continue;
    const shadow = getComputedStyle(el).boxShadow;
    if (shadow === "none" || !/\b2px\b/.test(shadow)) continue;
    const l = look(el);
    if (l.ring) problems.push(`SELECTED ring on an element that is not pressed, current or selected: ${l.what}`);
  }
  return problems;
}

/** Runs `selectionCensusIn` on the page (rules: `SELECTED` and `SEGMENT` in tone.ts). */
export async function selectionCensus(page: Page): Promise<string[]> {
  return page.evaluate(`(${selectionCensusIn.toString()})(${selectionLook.toString()})`) as Promise<string[]>;
}

/** The focused element, measured where the browser paints its ring. Runs in
 *  the page, so it is self-contained: Playwright sends it as source. Its name
 *  is the browser's (`axOfFocus`), not computed here. */
function measureFocusIn(pathOf: (n: Element) => string) {
  const el = document.activeElement as HTMLElement | null;
  if (!el || el === document.body || el === document.documentElement) return null;

  const desc = (n: Element) => {
    const classes = typeof n.className === "string" ? n.className.trim().split(/\s+/).filter(Boolean) : [];
    const cls = classes.find((c) => /overflow|scroll/.test(c)) ?? classes[0];
    return `${n.tagName.toLowerCase()}${n.id ? `#${n.id}` : ""}${cls ? `.${cls}` : ""}`;
  };

  // Any CSS colour (Tailwind 4 writes oklch and color-mix) to sRGB bytes.
  const w = window as unknown as { __focusCtx?: CanvasRenderingContext2D };
  if (!w.__focusCtx) {
    const c = document.createElement("canvas");
    c.width = c.height = 1;
    w.__focusCtx = c.getContext("2d", { willReadFrequently: true })!;
  }
  const ctx = w.__focusCtx;
  const rgba = (css: string): number[] => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "rgba(0, 0, 0, 0)";
    ctx.fillStyle = css;
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0], d[1], d[2], d[3] / 255];
  };
  const over = (top: number[], under: number[]) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
  const lum = (c: number[]) => {
    const f = (v: number) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
    return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
  };
  /** What is painted under a point of `from`: its fill and its ancestors',
   *  composited down to the first opaque one (white canvas below all). */
  const paintedUnder = (from: Element | null) => {
    const layers: number[][] = [];
    for (let n = from; n; n = n.parentElement) {
      const c = rgba(getComputedStyle(n).backgroundColor);
      if (c[3] > 0) layers.push(c);
      if (c[3] >= 1) break;
    }
    return layers.reduceRight((acc, c) => over(c, acc), [255, 255, 255, 1]);
  };

  const cs = getComputedStyle(el);
  const base = { element: `${el.tagName.toLowerCase()}${el.id ? `#${el.id}` : ""}`, path: pathOf(el) };

  // Under a later overlay? Uncovered, the topmost element at the stop's
  // centre is the stop, its content, or (pointer-events: none) its parent.
  const r = el.getBoundingClientRect();
  const cx = Math.min(Math.max(r.left + r.width / 2, 0), innerWidth - 1);
  const cy = Math.min(Math.max(r.top + r.height / 2, 0), innerHeight - 1);
  const top = document.elementFromPoint(cx, cy);
  if (top && top !== el && !el.contains(top) && !top.contains(el)) {
    let dialog = false;
    for (let n: Element | null = top; n && !dialog; n = n.parentElement) {
      dialog = n.tagName === "DIALOG";
    }
    if (dialog) return { ...base, ring: "behind dialog", contrast: null, focusVisible: false, covered: true };
    return { ...base, ring: `covered by ${desc(top)}`, contrast: null, focusVisible: false, covered: false };
  }

  const width = parseFloat(cs.outlineWidth) || 0;
  if (cs.outlineStyle === "none" || width === 0) return { ...base, ring: "none", contrast: null, focusVisible: false, covered: false };
  const offset = parseFloat(cs.outlineOffset) || 0;
  const inset = offset + width <= 0;
  // An outset ring paints on what is behind the element, an inset one on its own fill.
  const bg = paintedUnder(inset ? el : el.parentElement);
  const ringC = over(rgba(cs.outlineColor), bg);
  const l1 = lum(ringC);
  const l2 = lum(bg);
  const contrast = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);

  // Clipped? Every overflow ancestor on the containing-block chain: a fixed
  // or absolute box escapes the scrollers between it and its containing
  // block (a dialog's backdrop is fixed, mounted inside two scrollers).
  const grow = Math.max(0, offset + width);
  const box = { l: r.left - grow, t: r.top - grow, r: r.right + grow, b: r.bottom + grow };
  const makesBlock = (s: CSSStyleDeclaration) =>
    s.transform !== "none" || s.filter !== "none" || s.perspective !== "none" ||
    (s.backdropFilter ?? "none") !== "none" || /paint|layout|strict|content/.test(s.contain) ||
    /transform|filter|perspective/.test(s.willChange);
  let pos = cs.position;
  let clippedBy = "";
  for (let a = el.parentElement; a && !clippedBy; a = a.parentElement) {
    const as = getComputedStyle(a);
    const isBlock = pos === "fixed" ? makesBlock(as) : pos === "absolute" ? as.position !== "static" || makesBlock(as) : true;
    if (!isBlock) continue;
    pos = as.position;
    if (a === document.documentElement || a === document.body) continue;
    const ar = a.getBoundingClientRect();
    const cl = ar.left + a.clientLeft;
    const ct = ar.top + a.clientTop;
    const x = as.overflowX !== "visible" && (box.l < cl - 0.5 || box.r > cl + a.clientWidth + 0.5);
    const y = as.overflowY !== "visible" && (box.t < ct - 0.5 || box.b > ct + a.clientHeight + 0.5);
    if (x || y) clippedBy = desc(a);
  }

  const solid = cs.outlineStyle === "solid";
  let ring = `${solid ? "" : `${cs.outlineStyle} `}${width}px ${contrast.toFixed(1)}:1${inset ? " inset" : ""}`;
  // An inset ring on a filled control (a brand button) paints on that fill.
  if (inset && contrast < 3 && rgba(cs.backgroundColor)[3] > 0) ring += ` on the fill of ${desc(el)}: set --focus-ring on it`;
  if (clippedBy) ring += `, ${desc(el)} clipped by ${clippedBy}`;
  const focusVisible = solid && width >= 2 && contrast >= 3 && !clippedBy;
  return { ...base, ring, contrast: Math.round(contrast * 100) / 100, focusVisible, covered: false };
}

/** Walk the page with Tab from document start until Tab returns to the
 *  first stop. Focus leaving the page for the browser chrome is not a stop. */
/** The ring of whatever has focus now, measured as a tab walk measures a
 *  stop (null on the body): for stops a walk from document start cannot
 *  keep open, such as a list that closes when focus leaves it. */
export async function focusStop(page: Page): Promise<Omit<TabStop, "n"> | null> {
  const s = await measureFocusOn(page);
  if (!s) return null;
  const cdp = await page.context().newCDPSession(page);
  try {
    const { name, description } = await axOfFocus(cdp);
    return { ...s, name, description, ...(name.length > LONG_NAME ? { flag: "long" as const } : {}) };
  } finally {
    await releaseAx(cdp);
  }
}

/** A stop named longer than this is flagged `long`: a screen reader user hears all of it on every visit. */
const LONG_NAME = 60;
const AX_GROUP = "ui-review-tab-walk";

/** The browser's accessible name and description of a node (the order
 *  assistive tech gets: aria-labelledby, aria-label, label, content, title). */
async function axOf(cdp: CDPSession, objectId: string): Promise<{ name: string; description: string }> {
  const { nodes } = await cdp.send("Accessibility.getPartialAXTree", { objectId, fetchRelatives: false });
  const text = (v?: { value?: unknown }) => String(v?.value ?? "").replace(/\s+/g, " ").trim();
  return { name: text(nodes[0]?.name), description: text(nodes[0]?.description) };
}

/** The focused node, held in `AX_GROUP` (a handle survives DOM shifts, a path does not), with its name. */
async function axOfFocus(cdp: CDPSession): Promise<{ objectId?: string; name: string; description: string }> {
  const { result } = await cdp.send("Runtime.evaluate", { expression: "document.activeElement", objectGroup: AX_GROUP });
  if (!result.objectId) return { name: "", description: "" };
  return { objectId: result.objectId, ...(await axOf(cdp, result.objectId)) };
}

async function releaseAx(cdp: CDPSession) {
  await cdp.send("Runtime.releaseObjectGroup", { objectGroup: AX_GROUP }).catch(() => {});
  await cdp.detach().catch(() => {});
}

/** Each stop's held node read again: detached = `gone` (no flag); another name = `changing`. */
async function rereadNames(cdp: CDPSession, stops: TabStop[], held: (string | undefined)[]) {
  for (const [i, s] of stops.entries()) {
    const objectId = held[i];
    if (!objectId) continue;
    const { result } = await cdp.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: "function () { return this.isConnected; }",
      returnByValue: true,
    });
    if (result.value !== true) {
      s.gone = true;
      delete s.flag;
      continue;
    }
    if ((await axOf(cdp, objectId)).name !== s.name) s.flag = "changing";
  }
}

const measureFocusOn = (page: Page) =>
  page.evaluate(`(${measureFocusIn})(${domPathIn})`) as Promise<ReturnType<typeof measureFocusIn>>;

export async function tabWalk(page: Page, max = 150): Promise<TabWalk> {
  const walk = await walkFromStart(page, max);
  // Leave the page as the test set it up: focus scrolls every scroller it
  // passes, and a later capture in the same test would show that instead.
  await page.evaluate(() => {
    // Focus is not given back: a focus() after keyboard use paints the ring
    // on a control the test had clicked.
    const w = window as unknown as { __walkScroll?: [Element, number, number][] };
    for (const [el, top, left] of w.__walkScroll ?? []) el.scrollTo({ top, left, behavior: "instant" });
    (document.activeElement as HTMLElement | null)?.blur();
  });
  return walk;
}

async function walkFromStart(page: Page, max: number): Promise<TabWalk> {
  // Document start, whatever was focused: blur() alone leaves the sequential
  // focus start at the blurred element. A temporary stop at the top of
  // <body>, focused and Tabbed past, then removed, is the start.
  await page.evaluate(() => {
    const w = window as unknown as { __walkScroll?: [Element, number, number][] };
    w.__walkScroll = [document.scrollingElement!, ...Array.from(document.querySelectorAll("*"))]
      .filter((el) => el.scrollHeight > el.clientHeight || el.scrollWidth > el.clientWidth)
      .map((el) => [el, el.scrollTop, el.scrollLeft]);
    const s = document.createElement("span");
    s.tabIndex = 0;
    s.id = "__tab-walk-start";
    document.body.prepend(s);
    s.focus();
  });
  const cdp = await page.context().newCDPSession(page);
  try {
    const stops: TabStop[] = [];
    const held: (string | undefined)[] = [];
    let first = "";
    let outside = 0;
    let capped = true;
    for (let n = 1; n <= max; n++) {
      await page.keyboard.press("Tab");
      if (n === 1) await page.evaluate(() => document.getElementById("__tab-walk-start")?.remove());
      const s = await measureFocusOn(page);
      if (!s) {
        if (++outside > 3) {
          capped = false;
          break;
        }
        continue;
      }
      outside = 0;
      if (s.path === first) {
        capped = false;
        break;
      }
      if (!first) first = s.path;
      const { objectId, name, description } = await axOfFocus(cdp);
      held.push(objectId);
      stops.push({ n: stops.length + 1, ...s, name, description, ...(name.length > LONG_NAME ? { flag: "long" as const } : {}) });
    }
    // Before `tabWalk` restores scroll and blurs: content shown on focus is still there.
    await rereadNames(cdp, stops, held);
    return { stops, capped };
  } finally {
    await releaseAx(cdp);
  }
}

/** The DOM path of the element a locator names, as `TabStop.path` writes it. */
export async function domPath(loc: Locator): Promise<string> {
  // A string evaluates, never runs with the element: install the routine, then call it.
  await loc.page().evaluate(`window.__uiPath = ${domPathIn}`);
  return loc.evaluate((n) => (window as unknown as { __uiPath: (n: Element) => string }).__uiPath(n));
}

/** Child indices from `document.documentElement`: the one path routine every
 *  census and `domPath` run in the page (composed as source), so a stop, a row
 *  container and a spinner are named alike. */
function domPathIn(n: Element): string {
  const out: number[] = [];
  for (let c: Element = n; c !== document.documentElement && c.parentElement; c = c.parentElement) {
    out.unshift(Array.prototype.indexOf.call(c.parentElement.children, c));
  }
  return out.join("/");
}

/** `rowOrderIn` on the page, with the shared path routine. */
export function rowOrderOn(page: Page): Promise<RowCheck> {
  return page.evaluate(`(${rowOrderIn})(${domPathIn})`) as Promise<RowCheck>;
}

/** When `assertSubject` runs: before the first screenshot, or after the
 *  last width (a resize must not have closed or covered the subject). */
export type ShotPhase = "before capture" | "after capture";

/** What a subject may never be: it would tell no screen from another. */
export const VAGUE_SUBJECT = /^(locator\('(main|body|html)'\)|getByRole\('main'\))$/;

/** Throws unless `subject` is on screen and nothing covers it: visible, one
 *  element, not `main`/`body`; outside a dialog no dialog is open; inside one
 *  it is the topmost open dialog (a stacked pair paints the later over the earlier). Every app dialog is
 *  `Modal.svelte`'s modal `<dialog>`, so an open dialog covers whatever is
 *  not in it, and focus is inside the last-opened (topmost) one. */
export async function assertSubject(page: Page, name: string, subject: Locator, phase: ShotPhase) {
  const fail = (why: string) => new Error(`${name}, ${phase}: subject ${subject} ${why}`);
  try {
    await subject.waitFor({ state: "visible", timeout: 5000 });
  } catch (e) {
    throw fail(`not on screen (${String(e).split("\n")[0]})`);
  }
  const at = await subject.evaluate((el) => ({
    vague: el === document.body || el === document.documentElement || el.tagName === "MAIN" || el.getAttribute("role") === "main",
    inDialog: el.closest("dialog") !== null,
    topmost: el.closest("dialog") === Array.from(document.querySelectorAll("dialog[open]")).pop(),
  }));
  if (at.vague) throw fail("is the whole page (main or body): name what this screen alone shows");
  const dialogs = await page.getByRole("dialog").count();
  if (!at.inDialog && dialogs > 0) throw fail(`is covered by ${dialogs} open dialog${dialogs === 1 ? "" : "s"}`);
  if (at.inDialog && !at.topmost) throw fail(`is in one of ${dialogs} open dialogs but not the topmost: the later one paints over it`);
  if (dialogs > 0) {
    const focusIn = await page.evaluate(() => {
      const open = Array.from(document.querySelectorAll("dialog[open]"));
      const top = open[open.length - 1];
      return !!top && top.contains(document.activeElement);
    });
    if (!focusIn) throw fail("is shown while focus is outside the topmost open dialog");
  }
}

export class Capturer {
  private consoleErrors: string[] = [];
  /** Names whose every file this run wrote: `shot` deletes old ones first and removes its own on any failure. */
  private shots = new Set<string>();

  constructor(private page: Page) {
    page.on("console", (m) => {
      if (m.type() === "error") this.consoleErrors.push(m.text().slice(0, 300));
    });
    page.on("pageerror", (e) => this.consoleErrors.push(String(e).slice(0, 300)));
  }

  /** Screenshots `name` at every width, with its axe findings and row check,
   *  once `subject` (what this screen alone shows: a dialog by name, or the
   *  state word the caption names) is asserted on screen and topmost. Either
   *  check failing leaves no file of `name` in SCREENS, an earlier run's
   *  included, so INDEX never shows a stale screen as current. */
  async shot(name: string, what: string, subject: Locator, opts: { tabs?: boolean; reveal?: boolean } = {}) {
    const page = this.page;
    const own = [`${name}.json`, ...WIDTHS.map((w) => `${name}${w.tag}.png`)];
    for (const f of own) fs.rmSync(path.join(SCREENS, f), { force: true });
    await assertSubject(page, name, subject, "before capture");
    const files: string[] = [];
    const rows: WidthRows[] = [];
    const original = page.viewportSize()!;
    for (const w of WIDTHS) {
      await page.setViewportSize({ width: w.width, height: w.height });
      // reveal: the subject sits in a scrolling body (a pre-flight row below
      // the fold at 1024x700); scroll it to the middle, clear of the fade,
      // as the operator would before reading it.
      if (opts.reveal) await subject.evaluate((el) => el.scrollIntoView({ block: "center" }));
      await settle(page, 250);
      const file = `${name}${w.tag}.png`;
      await page.screenshot({ path: path.join(SCREENS, file) });
      files.push(file);
      rows.push(await measureRows(page, w.width));
    }
    try {
      await assertSubject(page, name, subject, "after capture");
    } catch (e) {
      for (const f of files) fs.rmSync(path.join(SCREENS, f), { force: true });
      throw e;
    }
    await page.setViewportSize(original);
    await settle(page, 150);

    const motion = await motionCensus(page);
    const still = motionProblems(motion);
    if (still.length) {
      for (const f of files) fs.rmSync(path.join(SCREENS, f), { force: true });
      throw new Error(`${name}: motion policy: ${still.join("; ")}`);
    }
    const selection = await selectionCensus(page);
    if (selection.length) {
      for (const f of files) fs.rmSync(path.join(SCREENS, f), { force: true });
      throw new Error(`${name}: one selection look (SELECTED, app/lib/tone.ts): ${selection.join("; ")}`);
    }

    const axe = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
      .analyze();
    const rec: CaptureRecord = {
      name,
      what,
      subject: String(subject),
      test: test.info().title,
      files,
      axe: axe.violations.map((v) => ({
        id: v.id,
        impact: v.impact ?? null,
        help: v.help,
        nodes: v.nodes.slice(0, 6).map((n) => n.target.join(" ")),
      })),
      consoleErrors: [...this.consoleErrors],
      ...rowFields(rows),
      motion: { infinite: motion.infinite.length, reduced: motion.reduced.length },
    };
    if (opts.tabs) {
      const walk = await tabWalk(page);
      rec.tabOrder = walk.stops;
      rec.tabCapped = walk.capped;
    }
    fs.writeFileSync(path.join(SCREENS, `${name}.json`), JSON.stringify(rec, null, 2));
    this.shots.add(name);
  }

  /** Fails unless `shot(name)` finished in this run, so the reviewer's screen of `name` is current. */
  expectShot(name: string) {
    if (!this.shots.has(name)) throw new Error(`${name}: screen not captured in this run`);
  }
}
