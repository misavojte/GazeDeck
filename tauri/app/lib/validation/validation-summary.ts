// Wording of the validation summary; every judgement is the backend's (`offline::validation_summary`).

import type { NewestEpisode, ValidationSummary } from "../types";
import { verdictTitle, verdictWord } from "./episode-verdict";

/** Devices no nod corrected; `null` when no device completed an episode. */
export function untimedDevices(v: ValidationSummary | null): string[] | null {
  if (!v || !v.devices.some((d) => d.completed > 0)) return null;
  return v.devices.filter((d) => d.timed_lag_ms === null).map((d) => d.device);
}

export function unsettledWord(n: NewestEpisode): string {
  return n.state === "not_saved" ? "not saved" : "unreadable";
}

function deviceLine(d: ValidationSummary["devices"][number]): string {
  const n = d.newest;
  if (!n) return `${d.device}: no validation`;
  const word = n.state === "scored" && n.verdict ? `${verdictWord(n.verdict)} ${n.matched}/${n.total}` : unsettledWord(n);
  return `${d.device}: newest ${word}, ${d.usable} of ${d.completed} usable`;
}

/** Hover title of a row's validation link: every device's newest and the worst one. How far the recording is trusted is the listing's `quality`. */
export function validationTitle(vs: ValidationSummary): string {
  const unread = vs.unreadable.length;
  const w = vs.worst;
  const worst = w && w.state === "scored" && w.verdict ? w : null;
  const lines = [
    `${vs.episode_count} validation episode${vs.episode_count === 1 ? "" : "s"} across ${vs.device_count} device${vs.device_count === 1 ? "" : "s"}.`,
    ...vs.devices.map(deviceLine),
  ];
  if (worst?.verdict) lines.push(`Worst newest: ${verdictTitle(worst.verdict, worst.matched, worst.total)}.`);
  if (vs.episode_count > 0) lines.push("Click for per-target accuracy.");
  if (unread > 0) lines.push("", `${unread} validation file${unread === 1 ? "" : "s"} could not be shown:`, ...vs.unreadable);
  return lines.join("\n");
}
