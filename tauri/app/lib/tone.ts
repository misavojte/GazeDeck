// The one status-colour vocabulary: domain modules return a `Tone`, this file alone decides its look.
// A site writes `data-tone` and `data-tone-role` beside the class so ui-review checks one colour per tone and role.
// Every class is a literal (Tailwind scans source; templated names are never emitted).
// ui-review does not import this file: its computed-colour checks are an independent oracle.

import type { Toast } from "./toasts/toast-queue";

/** ok = works; info = activity running as expected (connecting, waiting, validating, recording) or partial but fine;
 *  warn = usable with a caveat; bad = broken, act now; neutral = no judgement.
 *  ok has no panel form (`tile.ok` and `frame.ok` look neutral): a fine fact must not outweigh a failed verdict.
 *  ok shows as text, icon, well or `badge` (verdict and quality words). */
export type Tone = "ok" | "info" | "warn" | "bad" | "neutral";

/** Value of `data-tone-role`. */
export type ToneRole = "tile" | "badge" | "text" | "strong" | "icon" | "well" | "frame" | "ring" | "caption" | "action" | "field" | "ink" | "fill";

/** Filled tile (panel) on a light surface; the site adds `border`. Text >= 4.5:1 on its fill. ok = neutral look. */
const tile: Record<Tone, string> = {
  ok: "bg-slate-50 text-slate-700 border-slate-200",
  info: "bg-sky-50 text-sky-800 border-sky-200",
  warn: "bg-amber-50 text-amber-800 border-amber-200",
  bad: "bg-rose-50 text-rose-800 border-rose-200",
  neutral: "bg-slate-50 text-slate-700 border-slate-200",
};

/** Status chip colours, only through `badgeClass`. Text >= 4.5:1 on its fill. ok only for verdict and quality words. */
const badge: Record<Tone, string> = {
  ok: "bg-emerald-50 text-emerald-800 border-emerald-200",
  info: "bg-sky-50 text-sky-800 border-sky-200",
  warn: "bg-amber-50 text-amber-800 border-amber-200",
  bad: "bg-rose-50 text-rose-800 border-rose-200",
  neutral: "bg-slate-50 text-slate-700 border-slate-200",
};

/** Status chip shape: one size, padding, weight, line height and display for every chip, so chips of one tone never read as different rank.
 *  `lg` only for the saved summary's headline word. The site adds layout only (track, margin, nowrap). */
export const BADGE: Readonly<Record<"sm" | "lg", string>> = {
  sm: "inline-block rounded border px-1.5 py-px text-[11px] font-medium leading-4",
  lg: "inline-block rounded border px-2.5 py-0.5 text-lg font-medium leading-7",
};

/** Shape and colour of a status chip in one call. */
export function badgeClass(tone: Tone, size: "sm" | "lg" = "sm"): string {
  return `${BADGE[size]} ${badge[tone]}`;
}

/** Status word or line on white or a tone's lightest fill. */
const text: Record<Tone, string> = {
  ok: "text-emerald-700",
  info: "text-sky-700",
  warn: "text-amber-700",
  bad: "text-rose-700",
  neutral: "text-slate-600",
};

/** A verdict sentence. */
const strong: Record<Tone, string> = {
  ok: "text-emerald-800",
  info: "text-sky-800",
  warn: "text-amber-800",
  bad: "text-rose-800",
  neutral: "text-slate-800",
};

/** Glyph beside tile text (3:1 non-text contrast). */
const icon: Record<Tone, string> = {
  ok: "text-emerald-600",
  info: "text-sky-600",
  warn: "text-amber-600",
  bad: "text-rose-600",
  neutral: "text-slate-500",
};

/** Round icon well. */
const well: Record<Tone, string> = {
  ok: "bg-emerald-100 text-emerald-700",
  info: "bg-sky-100 text-sky-700",
  warn: "bg-amber-100 text-amber-700",
  bad: "bg-rose-100 text-rose-700",
  neutral: "bg-slate-100 text-slate-700",
};

/** White card (device tile) with the tone in the border only: a tinted fill drops the meta text to 4.4:1 (below AA).
 *  The site adds `border`; `SELECTED` goes on top, never replaces it. */
const frame: Record<Tone, string> = {
  ok: "bg-white border-slate-200 hover:border-slate-300",
  info: "bg-white border-sky-300",
  warn: "bg-white border-amber-300",
  bad: "bg-white border-rose-300",
  neutral: "bg-white border-slate-200 hover:border-slate-300",
};

/** Marker on the scene video (validation target): white text on a 95 % fill, >= 4.5:1 over any frame. The site adds `border-2`. */
const ring: Record<Tone, string> = {
  ok: "bg-emerald-700/95 text-white border-emerald-300 shadow-emerald-950/60",
  info: "bg-sky-700/95 text-white border-sky-300 shadow-sky-950/60",
  warn: "bg-amber-700/95 text-white border-amber-300 shadow-amber-950/60",
  bad: "bg-rose-700/95 text-white border-rose-300 shadow-rose-950/60",
  neutral: "bg-slate-600/95 text-white border-slate-300 shadow-slate-950/60",
};

/** Label or notice panel on the scene video (accuracy chip, pose chip, lost-link banner). Text >= 4.5:1 on its fill
 *  over grey 205 and white. The site adds `border`. */
const caption: Record<Tone, string> = {
  ok: "bg-emerald-950/90 border-emerald-500/50 text-emerald-300",
  info: "bg-sky-950/90 border-sky-500/50 text-sky-300",
  warn: "bg-amber-950/90 border-amber-500/50 text-amber-300",
  bad: "bg-rose-950/90 border-rose-500/50 text-rose-300",
  neutral: "bg-slate-900/90 border-slate-500/50 text-slate-300",
};

/** Solid button whose fill says what pressing means. Text >= 4.5:1 at rest and hovered. A disabled button takes no tone. */
const action: Record<Tone, string> = {
  ok: "bg-emerald-700 hover:bg-emerald-800 text-white",
  info: "bg-sky-700 hover:bg-sky-800 text-white",
  warn: "bg-amber-500 hover:bg-amber-600 text-slate-900",
  bad: "bg-rose-700 hover:bg-rose-800 text-white",
  neutral: "bg-slate-700 hover:bg-slate-800 text-white",
};

/** Input whose border says its value's state (invalid, edited and unsaved, plain): >= 3:1 on white (WCAG 1.4.11).
 *  The site adds `border`. */
const field: Record<Tone, string> = {
  ok: "bg-white text-slate-800 border-emerald-600",
  info: "bg-white text-slate-800 border-sky-600",
  warn: "bg-white text-slate-800 border-amber-500",
  bad: "bg-white text-slate-800 border-rose-600",
  neutral: "bg-white text-slate-800 border-slate-300",
};

/** Solid status fill of a small mark with no text (a micro-bar share). */
const fill: Record<Tone, string> = {
  ok: "bg-emerald-500",
  info: "bg-sky-500",
  warn: "bg-amber-500",
  bad: "bg-rose-500",
  neutral: "bg-slate-400",
};

/** Status word or mark on a dark panel (telemetry strip, slate-950): >= 7:1. */
const ink: Record<Tone, string> = {
  ok: "text-emerald-400",
  info: "text-sky-400",
  warn: "text-amber-400",
  bad: "text-rose-400",
  neutral: "text-slate-400",
};

// No badge: a chip takes shape and colour together, via `badgeClass`.
export const TONE: Readonly<Record<Exclude<ToneRole, "badge">, Record<Tone, string>>> = {
  tile,
  text,
  strong,
  icon,
  well,
  frame,
  ring,
  caption,
  action,
  field,
  ink,
  fill,
};

/** Gaze readout beside the crosshair: the crosshair's hue, not a status. */
export const GAZE_INK = "text-red-400";

/** Recording dot, always beside a word (WCAG 1.4.1). Not a status tone: the site writes `data-rec`, never `data-tone`.
 *  Brand red (app chrome); a separate red would be indistinguishable from it. */
export const REC = "inline-block shrink-0 rounded-full w-2 h-2 bg-brand";

/** The one look of a selected item: 2 px ring at offset 0, hugging the border so a tone frame stays visible.
 *  The ring colour is no tone's hue, >= 3:1 on white. The focus outline (app.css) is separate: a focused selected item shows both.
 *  Pressed/current/selected items use this and nothing else, except a chosen segment (`SEGMENT`); an "is running" toggle
 *  is an activity (`TONE.action`, `data-tone-role="action"`). ui-review `selectionCensus` checks both ways. */
export const SELECTED = "ring-2 ring-slate-700";

/** Segmented choice: 2-4 exclusive options in one control (header mode, export target). Chosen = raised white segment,
 *  never SELECTED (a ring there outweighs the toolbar's actions). The track writes `data-segmented`; the census checks
 *  one chosen per group. */
export const SEGMENT = {
  track: "inline-flex items-center gap-0.5 p-0.5 rounded-lg bg-slate-100 border border-slate-200/80",
  item: "px-3 py-1 rounded-md text-xs font-medium transition-colors whitespace-nowrap",
  on: "bg-white text-slate-900 shadow-xs",
  off: "text-slate-600 hover:text-slate-900",
};

/** Gaze rests on this validation target (matcher's rule). Still: status never animates. Achromatic because every hue
 *  is taken, so the target ring keeps its own tone inside it. White border plus black outline holds >= 3:1 on light
 *  and dark frames; border/outline, not box-shadow, so it survives forced-colors. Placed at `-m-1`, inside the nod ring (`-m-4`). */
export const GAZE_NEAR = "border-2 border-white outline-2 outline-solid outline-black";

/** The nod target's ring and label. Ring rides scene video of any brightness: dark violet dash (>= 3:1 on frames of
 *  luminance >= 0.24) plus a 1 px white outline (>= 3:1 up to 0.30), so one edge always holds 3:1. Dashed violet at
 *  `-m-4` keeps it apart from GAZE_NEAR's solid white/black at `-m-1`. */
export const NOD = {
  ring: "border-2 border-dashed border-violet-900 outline-1 outline-solid outline-white",
  label: "text-white bg-violet-700",
} as const;

/** Exhaustive: a new level fails svelte-check until it has a tone. */
export const LEVEL_TONE: Readonly<Record<Toast["level"], Tone>> = { error: "bad", warn: "warn", info: "neutral" };

/** Chart inks are hex: SVG fill/stroke and inline swatches take no class role. Two sets that must never meet:
 *  CHART_STATUS paints an outcome's verdict (ok green, warn amber, bad rose/red/orange) and the category greys and hues
 *  of outcomes beside them; CHART_STAGE names a category only (a latency stage, a measured line), so no stage may read
 *  as a verdict. ui-review 'telemetry strip: stage colours are no status colour' checks, after blending at the drawn
 *  opacity over slate-950: stage vs verdict inks and status words worst-case OKLab dE x100 >= 8 (normal and Machado
 *  2009 protan, deutan, tritan), vs the other inks >= 5; 'sessions, delivery stats' checks stages pairwise >= 8,
 *  >= 3:1 on slate-950, >= 1.5:1 on white (transit, the longest band, >= 3:1). */
export const CHART_STATUS = {
  ok: "#34d399",
  noEstimate: "#64748b",
  noPose: "#fb7185",
  warn: "#fbbf24",
  lead: "#a78bfa",
  oneTag: "#38bdf8",
  superseded: "#475569",
  residual: "#e11d48",
  fewTags: "#ea580c",
  outOfOrder: "#94a3b8",
  skipped: "#7f1d1d",
  gate: "#f43f5e",
} as const;

/** Stages alternate in lightness along each path, so neighbouring bands part by lightness as well as hue. */
export const CHART_STAGE = {
  transit: "#9078ff",
  gazeB: "#9421bc",
  queue: "#685589",
  decode: "#ae80c3",
  mailbox: "#7440f8",
  detect: "#a0b6d3",
  handoff: "#935fba",
  /** Near-white: the one ink apart from every band it is drawn over (with a dark casing) and every status ink. */
  poseAge: "#f7ffc9",
  maxResidual: "#67e8f9",
  hostTotalMax: "#e2e8f0",
  frameBudget: "#94a3b8",
} as const;
