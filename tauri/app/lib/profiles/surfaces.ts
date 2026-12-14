// A study's surfaces as the GUI words and lays them out; their rules are the app's (`check_profile`).

import type { DeviceLiveState, PoseBinOut, PoseReject, StudyProfile, Surface, SurfaceLiveState, SurfacePoseCounts } from "../types";
import type { Tone } from "../tone";

/** Index of the surface that carries the validation targets, or -1. */
export function validationSurfaceIndex(surfaces: Surface[]): number {
  return surfaces.findIndex((s) => (s.validation_targets?.length ?? 0) > 0);
}

export function validationSurface(p: StudyProfile | null | undefined): Surface | null {
  if (!p) return null;
  const i = validationSurfaceIndex(p.surfaces);
  return i >= 0 ? p.surfaces[i] : null;
}

/** `the surface "Left monitor"` (so "Surface 1" reads well too); `fallback` when unnamed. */
export function surfaceInSentence(name: string | null | undefined, fallback = "the surface"): string {
  const n = name?.trim();
  return n ? `the surface "${n}"` : fallback;
}

/** Where a generator for surface `index` starts so a printed tag belongs to one surface: above every other surface's ids. */
export function nextFreeTagId(surfaces: Surface[], index: number): number {
  let max = -1;
  surfaces.forEach((s, i) => {
    if (i === index) return;
    for (const id of Object.keys(s.tag_layouts)) max = Math.max(max, Number(id));
  });
  return max + 1;
}

/** Copies the previous surface's size (identical monitors are common); no tags, no targets. */
export function newSurface(surfaces: Surface[]): Surface {
  const last = surfaces[surfaces.length - 1];
  let n = surfaces.length + 1;
  while (surfaces.some((s) => s.name === `Surface ${n}`)) n++;
  return {
    name: `Surface ${n}`,
    width_mm: last?.width_mm ?? 297,
    height_mm: last?.height_mm ?? 210,
    tag_layouts: {},
    validation_targets: [],
    validation_accuracy_threshold_deg: null,
  };
}

/** "297×210 mm" for one, "2 surfaces" for several. */
export function surfacesLabel(p: StudyProfile): string {
  if (p.surfaces.length === 1) {
    const s = p.surfaces[0];
    return `${s.width_mm}×${s.height_mm} mm`;
  }
  return `${p.surfaces.length} surfaces`;
}

export function totalTags(p: StudyProfile): number {
  return p.surfaces.reduce((n, s) => n + Object.keys(s.tag_layouts).length, 0);
}

/** Surface for single-valued readouts: gaze surface, else first registered, else first. */
export function liveSurface(ls: DeviceLiveState | undefined | null): SurfaceLiveState | undefined {
  const all = ls?.surfaces ?? [];
  if (ls?.gaze_surface != null && all[ls.gaze_surface]) return all[ls.gaze_surface];
  return all.find((s) => s.pose_valid) ?? all[0];
}

/** A share of the second's judged frames in a row's micro-bar. */
export interface PoseBarPart {
  pct: number;
  /** Same rule as the row word, so share and word never disagree. */
  tone: Tone;
}

/** Every word a live surface row reads; the tile's word track is sized by all of them. */
export const SURFACE_WORDS = ["tags", "one tag", "forward blur", "not found", "refused", "no video"] as const;
export type SurfaceWord = (typeof SURFACE_WORDS)[number];

/** One surface row of a live device tile. */
export interface SurfaceRow {
  name: string;
  /** Detected tags on the newest frame that belong to this surface. */
  tags: number;
  word: SurfaceWord;
  tone: Tone;
  /** Shares of the last second's frames; `null` when the word comes from the newest frame alone. */
  bar: PoseBarPart[] | null;
  /** Counts, or what the newest frame showed. */
  title: string;
  /** Visible refusal text: the newest second's (bad) while it is `refused`, else how many seconds of the window were
   *  (neutral); `null` when no second in the window was refused. Held across the window so the slot does not toggle. */
  reason: string | null;
  reasonTone: Tone;
  /** The newest gaze sample landed on this surface. */
  gaze: boolean;
}

/** Why the newest frame's pose was refused; `null` when simply not found or accepted. */
export function refusalReason(r: PoseReject | null | undefined): string | null {
  switch (r?.kind) {
    case "high_residual":
      return r.reproj_err_px == null
        ? "the fit could not be checked"
        : `residual ${r.reproj_err_px.toFixed(1)} px over the ${r.max_reproj_err_px.toFixed(1)} px limit`;
    case "underdetermined_fit":
      return `${r.pose_tag_count} tag${r.pose_tag_count === 1 ? "" : "s"}, needs ${r.min_pose_tags}`;
    case "out_of_order":
      return "frame arrived out of order";
    default:
      return null;
  }
}

/** `not found` is neutral while another surface of the device is in view (looking at one of several is normal), else bad. */
function toneOf(word: SurfaceWord, siblingInView: boolean): Tone {
  switch (word) {
    case "tags":
      return "ok";
    case "one tag":
      return "info";
    case "forward blur":
      return "warn";
    case "refused":
      return "bad";
    case "not found":
      return siblingInView ? "neutral" : "bad";
    case "no video":
      return "neutral";
  }
}

/** One second's frame counts for one surface, split by word; the word = largest count, first of a tie (the better word). */
function binShares(c: SurfacePoseCounts) {
  const tracked = c.accepted_tracked;
  const blur = c.accepted_forward_blur;
  const fromTags = Math.max(0, c.accepted - tracked - blur);
  const none = c.rejected_no_pose;
  const refused = Math.max(0, c.judged - c.accepted - none);
  const ranked: [SurfaceWord, number][] = [
    ["tags", fromTags],
    ["one tag", tracked],
    ["forward blur", blur],
    ["not found", none],
    ["refused", refused],
  ];
  const word = ranked.reduce((best, r) => (r[1] > best[1] ? r : best))[0];
  return { fromTags, tracked, blur, none, refused, word };
}

/** One row per surface of `profile`, in profile order (= `live.surfaces` and bin `surfaces`).
 *  The word comes from the newest one-second pose bin of `bins` (no frame-rate flicker); with no judged
 *  frame there it falls back to the newest frame's snapshot, else `no video`. `bins` = the window the
 *  strip draws, ascending: a refused second anywhere in it keeps the reason line. */
export function surfaceRows(
  profile: StudyProfile | null | undefined,
  live: DeviceLiveState | null | undefined,
  bins: PoseBinOut[],
): SurfaceRow[] {
  const bin = bins.length > 0 ? bins[bins.length - 1] : null;
  const snaps = live?.surfaces ?? [];
  // The live profile is locked, so its count is the study's; without it, what the device reports.
  const n = profile?.surfaces.length || Math.max(snaps.length, bin?.surfaces?.length ?? 0, 1);
  const detected = live?.detected_tags ?? [];
  type Draft = Omit<SurfaceRow, "tone" | "reasonTone" | "bar"> & { bar: { word: SurfaceWord; pct: number }[] | null };
  const drafts: Draft[] = [];
  const held: boolean[] = [];
  // Refused frames count: tags were seen, so the head points at the study. From counts, not the dominant word:
  // a head turn mid-second splits both surfaces near half and half. Bins hold no per-frame union, so equal
  // counts on two surfaces may hide frames that saw neither: over-reads in view, the safer side.
  const inView: boolean[] = [];
  for (let i = 0; i < n; i++) {
    const surface = profile?.surfaces[i];
    const name = surface?.name?.trim() || `Surface ${i + 1}`;
    const layouts = surface?.tag_layouts ?? {};
    // `tag_layouts` keys are strings (JSON).
    const tags = detected.filter((t) => String(t.tag_id) in layouts).length;
    const gaze = live?.gaze_surface === i;
    const snap = snaps[i];
    const latestReason = snap?.pose_valid ? null : refusalReason(snap?.pose_reject);
    const sentence = surfaceInSentence(name);
    // Both branches below fall back to it, so a second without a judged frame does not drop the slot.
    const refusedSeconds = bins.filter((b) => {
      const s = b.surfaces?.[i];
      return s !== undefined && s.judged > 0 && binShares(s).word === "refused";
    }).length;
    const heldReason = refusedSeconds > 0 ? `refused in ${refusedSeconds} of the last ${bins.length} s` : null;
    const c = bin?.surfaces?.[i];
    if (c && c.judged > 0) {
      const { fromTags, tracked, blur, none, refused, word } = binShares(c);
      // Shares of this surface's judged frames this second (superseded frames have no verdict).
      const pct = (k: number) => (k / c.judged) * 100;
      const bar = (
        [
          { word: "tags", pct: pct(fromTags) },
          { word: "one tag", pct: pct(tracked) },
          { word: "forward blur", pct: pct(blur) },
          { word: "not found", pct: pct(none) },
          { word: "refused", pct: pct(refused) },
        ] as const
      ).filter((p) => p.pct > 0);
      inView.push(c.judged - c.rejected_no_pose > 0);
      // Word and counts are this second's; a quoted reason is the newest frame's (they can differ).
      const reason =
        word !== "refused"
          ? heldReason
          : latestReason
            ? `latest frame: ${latestReason}`
            : `refused on ${refused} of ${c.judged} frames`;
      held.push(word !== "refused");
      const title =
        `Last second, ${sentence}: ${fromTags} of ${c.judged} frames from tags, ${tracked} from one tag, ` +
        `${blur} from forward blur, ${none} not found, ${refused} refused.` +
        (latestReason ? ` Latest frame: ${latestReason}.` : "");
      drafts.push({ name, tags, gaze, word, bar: [...bar], title, reason });
      continue;
    }
    let word: SurfaceWord;
    let title: string;
    if (snap?.pose_valid) {
      word = snap.pose_forward_blur ? "forward blur" : snap.pose_tracked ? "one tag" : "tags";
      const how = { tags: "registered from its tags", "one tag": "held from one tag", "forward blur": "fitted by forward blur" }[word];
      title = `Newest frame: ${sentence} ${how}.`;
    } else if (latestReason) {
      word = "refused";
      title = `Newest frame: ${sentence} was refused, ${latestReason}.`;
    } else if (snap?.pose_reject?.kind === "no_pose") {
      word = "not found";
      title = `Newest frame: ${sentence} was not found, ${tags} of its tags seen.`;
    } else {
      word = "no video";
      title = `No video frame judged yet for ${sentence}.`;
    }
    const own = word === "refused" ? latestReason : null;
    drafts.push({ name, tags, gaze, word, bar: null, title, reason: own ?? heldReason });
    held.push(own === null);
    inView.push(word !== "not found" && word !== "no video");
  }
  return drafts.map((d, i) => {
    const siblingInView = inView.some((v, j) => j !== i && v);
    return {
      ...d,
      tone: toneOf(d.word, siblingInView),
      bar: d.bar?.map((p) => ({ pct: p.pct, tone: toneOf(p.word, siblingInView) })) ?? null,
      reasonTone: held[i] ? "neutral" : "bad",
    };
  });
}
