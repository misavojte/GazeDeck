import type { EpisodeVerdict, TargetScore } from "../types";
import type { Tone } from "../tone";

/** Hover text of the matched/total chip; the verdict is the backend's (`validation::EpisodeVerdict`). */
export function verdictTitle(verdict: EpisodeVerdict, matched: number, total: number): string {
  switch (verdict) {
    case "all_matched":
      return `${matched}/${total} targets matched`;
    case "accuracy_over_threshold":
      return `${matched}/${total} targets matched, but the median accuracy is above the study's threshold`;
    case "some_unmatched":
      return `${matched}/${total} targets matched: check the unmatched targets`;
    case "beyond_layout_reach":
      return `${matched}/${total} targets matched, but the participant sat beyond this layout's reach: targets may have merged`;
    case "points_step_short":
      return `${matched}/${total} targets matched, but the points step was too short: unreliable`;
    case "points_step_truncated":
      return `${matched}/${total} targets matched, but the episode ran past the capture cap before the nodding step: unreliable`;
    case "none_matched":
      return "No target matched: the episode is unusable";
  }
}

/** Noun of the completion sentence and its head; the null-number branch lowercases it mid-sentence. */
const EPISODE_WORD = "Validation";

/** The "Validation N, device" prefix of the numbered episode sentence: the status line while running and when complete. */
export function validationHead(number: number, device: string | null): string {
  return `${EPISODE_WORD} ${number}${device ? `, ${device}` : ""}`;
}

/** The one sentence for a completed episode, on the status line and in the other-device toast.
 *  A null number (journal row refused) reads `<device>: <lowercased noun> complete, ...`, no stray comma. */
export function completionSentence(
  number: number | null,
  device: string | null,
  verdict: EpisodeVerdict,
  matched: number,
  total: number,
): string {
  const title = verdictTitle(verdict, matched, total);
  const phrase = `${title.charAt(0).toLowerCase()}${title.slice(1)}`;
  if (number === null) return `${device ? `${device}: ${EPISODE_WORD.toLowerCase()}` : EPISODE_WORD} complete, ${phrase}.`;
  return `${validationHead(number, device)}: complete, ${phrase}.`;
}

/** ok: passed; warn: valid but poor accuracy; bad: unusable. */
export function verdictTone(verdict: EpisodeVerdict): Extract<Tone, "ok" | "warn" | "bad"> {
  if (verdict === "all_matched") return "ok";
  if (verdict === "accuracy_over_threshold") return "warn";
  return "bad";
}

/** Badge word; pairwise distinct so fail verdicts never look alike. */
export function verdictWord(verdict: EpisodeVerdict): string {
  switch (verdict) {
    case "all_matched":
      return "passed";
    case "accuracy_over_threshold":
      return "inaccurate";
    case "some_unmatched":
      return "partial";
    case "beyond_layout_reach":
      return "too far";
    case "points_step_short":
      return "too short";
    case "points_step_truncated":
      return "cut off";
    case "none_matched":
      return "unusable";
  }
}

/** One per-target rule for canvas and detail.
 *  unreliable: matched but the episode's matches cannot be read one by one (`matches_trusted`);
 *  fail: no matched fixation or no finite accuracy;
 *  neutral: matched, no threshold;
 *  warn / pass: above / within the threshold. */
export type TargetState = "pass" | "warn" | "fail" | "neutral" | "unreliable";

/** The threshold when finite and positive, else null; a threshold of 0 reads as none. */
export function knownThreshold(thresholdDeg: number | null | undefined): number | null {
  return thresholdDeg != null && Number.isFinite(thresholdDeg) && thresholdDeg > 0 ? thresholdDeg : null;
}

/** Trust (`matches_trusted`) comes first: an untrusted match is unreliable whatever its accuracy. */
export function targetState(
  m: TargetScore | null | undefined,
  thresholdDeg: number | null | undefined,
  matchesTrusted: boolean,
): TargetState {
  if (m?.matched_fixation && !matchesTrusted) return "unreliable";
  if (!m || !m.matched_fixation || m.acc_deg == null || !Number.isFinite(m.acc_deg)) return "fail";
  const t = knownThreshold(thresholdDeg);
  if (t === null) return "neutral";
  return m.acc_deg > t ? "warn" : "pass";
}

export const TARGET_TONE: Record<TargetState, Tone> = {
  pass: "ok",
  warn: "warn",
  fail: "bad",
  neutral: "neutral",
  unreliable: "neutral",
};
