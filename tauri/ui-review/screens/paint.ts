// Colour of GUI parts as painted: computed fills and inks, contrast, and axe
// colour contrast inside a dialog. Shared by the screen groups that judge colour.

import AxeBuilder from "@axe-core/playwright";
import type { Locator, Page } from "@playwright/test";

/** What the browser paints for one toned element, colours resolved to sRGB
 *  bytes plus alpha (Tailwind 4 writes oklch). */
export interface Paint {
  tone: string | null;
  role: string | null;
  state: string | null;
  site: string;
  /** The element's own text nodes, trimmed. */
  text: string;
  bg: number[];
  /** What is painted under the element (ancestors composited on white). */
  under: number[];
  fg: number[];
  /** Border colour where one is drawn (top width > 0), else null. */
  border: number[] | null;
  borderStyle: string;
  /** The box-shadow layer of a selection ring (no offset, no blur, spread
   *  > 0, opaque colour), else null. */
  ring: { rgb: number[]; spread: number } | null;
  outline: { style: string; width: number; offset: number; rgb: number[] };
}

/** Self-contained: Playwright ships this function's source into the page. */
function paintOf(els: Element[]): Paint[] {
  const w = window as unknown as { __toneCtx?: CanvasRenderingContext2D };
  if (!w.__toneCtx) {
    const c = document.createElement("canvas");
    c.width = c.height = 1;
    w.__toneCtx = c.getContext("2d", { willReadFrequently: true })!;
  }
  const ctx = w.__toneCtx;
  const rgba = (css: string): number[] => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "rgba(0, 0, 0, 0)";
    ctx.fillStyle = css;
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0], d[1], d[2], Math.round((d[3] / 255) * 100) / 100];
  };
  const over = (top: number[], under: number[]) => [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
  const paintedUnder = (from: Element | null) => {
    const layers: number[][] = [];
    for (let n = from; n; n = n.parentElement) {
      const c = rgba(getComputedStyle(n).backgroundColor);
      if (c[3] > 0) layers.push(c);
      if (c[3] >= 1) break;
    }
    return layers.reduceRight((acc, c) => over(c, acc), [255, 255, 255, 1]);
  };
  /** Top-level comma split: colours hold commas inside parentheses. */
  const layersOf = (v: string) => {
    const out: string[] = [];
    let depth = 0;
    let cur = "";
    for (const ch of v) {
      if (ch === "(") depth++;
      if (ch === ")") depth--;
      if (ch === "," && depth === 0) {
        out.push(cur.trim());
        cur = "";
      } else cur += ch;
    }
    if (cur.trim()) out.push(cur.trim());
    return out;
  };
  const ringOf = (shadow: string) => {
    if (shadow === "none") return null;
    for (const l of layersOf(shadow)) {
      if (/\binset\b/.test(l)) continue;
      const lengths = l.match(/-?[\d.]+px/g) ?? [];
      if (lengths.length !== 4) continue;
      const [x, y, blur, spread] = lengths.map(parseFloat);
      if (x !== 0 || y !== 0 || blur !== 0 || spread <= 0) continue;
      const rgb = rgba(l.replace(/-?[\d.]+px/g, "").trim());
      if (rgb[3] < 1) continue;
      return { rgb, spread };
    }
    return null;
  };
  const siteOf = (el: Element) => {
    // A Notice panel and its own glyph. A toned element nested in a
    // Notice's text keeps its own site, so a failure names it.
    if (el.hasAttribute("data-notice") || el.parentElement?.hasAttribute("data-notice")) return "notice";
    if (el.closest("[data-check], [data-check-passes]")) return "preflight";
    if (el.hasAttribute("data-level")) return "toast";
    if (el.hasAttribute("data-surface-word")) return "surface row";
    if (el.hasAttribute("data-quality")) return "quality word";
    if (el.closest('[data-testid^="tile-"]')) return "detail tile";
    const id = el.getAttribute("data-testid") ?? "";
    if (id) return id;
    return el.closest("aside") ? "device tile" : "other";
  };
  return els
    .filter((el) => el.getClientRects().length > 0)
    .map((el) => {
      const cs = getComputedStyle(el);
      return {
        tone: el.getAttribute("data-tone"),
        role: el.getAttribute("data-tone-role"),
        state: el.getAttribute("data-state"),
        site: siteOf(el),
        text: Array.from(el.childNodes)
          .filter((n) => n.nodeType === Node.TEXT_NODE)
          .map((n) => n.textContent ?? "")
          .join("")
          .replace(/\s+/g, " ")
          .trim(),
        bg: rgba(cs.backgroundColor),
        under: paintedUnder(el.parentElement),
        fg: rgba(cs.color),
        border: parseFloat(cs.borderTopWidth) > 0 ? rgba(cs.borderTopColor) : null,
        borderStyle: cs.borderTopStyle,
        ring: ringOf(cs.boxShadow),
        outline: {
          style: cs.outlineStyle,
          width: parseFloat(cs.outlineWidth),
          offset: parseFloat(cs.outlineOffset),
          rgb: rgba(cs.outlineColor),
        },
      };
    });
}

export const paints = (scope: Locator) => scope.evaluateAll(paintOf);

export const paintOne = async (loc: Locator) => (await loc.evaluateAll(paintOf))[0];

/** Product of computed opacity from `loc` up its ancestors: what the eye gets, 0 hidden, 1 shown. */
export const opacityProduct = (loc: Locator): Promise<number> =>
  loc.evaluate((el) => {
    let o = 1;
    for (let e: Element | null = el; e; e = e.parentElement) o *= Number(getComputedStyle(e).opacity);
    return o;
  });

function luminance(c: number[]): number {
  const f = (v: number) => ((v /= 255) <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
  return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]);
}

export function contrast(a: number[], b: number[]): number {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

export function composite(top: number[], under: number[]): number[] {
  return [0, 1, 2].map((i) => top[i] * top[3] + under[i] * (1 - top[3])).concat(1);
}

export const sameColour = (a: number[] | null, b: number[] | null) => JSON.stringify(a) === JSON.stringify(b);

/** axe colour contrast inside the open dialog. */
export async function dialogContrast(page: Page): Promise<string[]> {
  const axe = await new AxeBuilder({ page }).include("dialog").withRules(["color-contrast"]).analyze();
  return axe.violations.flatMap((v) => v.nodes.map((n) => n.target.join(" ")));
}

/** "rgb(r, g, b)" / "rgba(r, g, b, a)" as computed by the browser, to sRGB bytes plus alpha. */
export function parseRgb(css: string): number[] {
  const m = css.match(/rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)/);
  if (!m) throw new Error(`not an rgb() colour: ${css}`);
  return [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]];
}

const toLinear = (c: number[]) => c.slice(0, 3).map((v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));

function oklab([r, g, b]: number[]): number[] {
  const [l, m, s] = [
    0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b,
    0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b,
    0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b,
  ].map(Math.cbrt);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

/** Machado, Oliveira and Fernandes 2009, severity 1, on linear sRGB; identity first (normal vision). */
const VISION: number[][][] = [
  [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
  [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]],
  [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.01182, 0.04294, 0.968881]],
  [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.3039]],
];

/** Worst-case OKLab distance x100 between two opaque colours over normal, protan, deutan and tritan vision. */
export function cvdDistance(a: number[], b: number[]): number {
  const [la, lb] = [toLinear(a), toLinear(b)];
  const seen = (M: number[][], c: number[]) => oklab(M.map((row) => Math.min(1, Math.max(0, row[0] * c[0] + row[1] * c[1] + row[2] * c[2]))));
  return Math.min(
    ...VISION.map((M) => {
      const [x, y] = [seen(M, la), seen(M, lb)];
      return 100 * Math.hypot(x[0] - y[0], x[1] - y[1], x[2] - y[2]);
    }),
  );
}

/** OKLab lightness and OKLCH chroma of an opaque colour. */
export function lightness(c: number[]): number {
  return oklab(toLinear(c))[0];
}
export function chroma(c: number[]): number {
  const [, a, b] = oklab(toLinear(c));
  return Math.hypot(a, b);
}
