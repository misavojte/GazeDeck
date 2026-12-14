// Gaze-to-scene-camera lag from the nodding task (`validation::LagScore`):
// one wording for toast, modal and chip title. The chip is a status word for warn or rerun only; the sentence says what to do. Relative imports: ui-review runs this in Node (no `$lib`).
import type { LagScore, LagStatus } from "../types";
import { surfaceInSentence } from "../profiles/surfaces";
import type { Tone } from "../tone";

export interface LagView {
  /** Status word for warn or rerun only ("Nod slower", "Run again"); null for good or unscored lag: the verdict badge and sentence speak. */
  chip: string | null;
  /** good ok, fair warn, not measured neutral. */
  tone: Extract<Tone, "ok" | "warn" | "neutral">;
  /** What to do, for toast and modal. */
  sentence: string;
  /** For a methods section: "+34 ± 3 ms, applied". */
  detail: string | null;
}

/** Usable lag. "continue" only when the episode passed. Status picks precision wording only, never usability. */
function usableText(status: LagStatus, passed: boolean): string {
  const ok = `Timing checked: OK${passed ? ", continue" : ""}.`;
  return status === "fair" ? `${ok} A slower, longer nod next time makes it more precise.` : ok;
}

const NOT_MEASURED = "Timing not measured. Run validation again.";

/** Unusable lag: what to do per status. No nod-only step: measuring again = a new episode. Others: `NOT_MEASURED`. */
const NOT_MEASURED_TEXT: Partial<Record<LagStatus, (surface: string) => string>> = {
  imprecise: () => "Timing not measured. Run validation again; nod a little slower and bigger.",
  out_of_range: () => "Timing could not be measured. Run validation again.",
  no_head_motion: () => "Timing not measured: the head hardly moved. Run validation again; nod a little slower and bigger.",
  no_still_gaze: (s) => `Timing not measured: the head moved, but the eyes did not stay on the middle point of ${s}. Run validation again; keep the eyes on that point while nodding.`,
  unavailable: (s) => `Timing not measured: ${s} was not in view enough. Run validation again, facing it.`,
};

export function fmtLagMs(ms: number): string {
  return `${ms >= 0 ? "+" : "−"}${Math.abs(ms).toFixed(0)} ms`;
}

/** `lagUsable` = backend `lag_usable` (`LagScore::usable`), never re-derived from the status. `episodePassed` = backend `all_matched`; required so no caller says "continue" by omission. */
export function lagView(
  lag: LagScore | null | undefined,
  lagUsable: boolean,
  appliedMs: number | null | undefined,
  surface: string | null | undefined,
  episodePassed: boolean,
): LagView {
  if (!lag) return { chip: null, tone: "neutral", sentence: "Timing was not scored for this episode.", detail: null };
  if (!lagUsable || lag.lag_ms == null) {
    const say = NOT_MEASURED_TEXT[lag.status]?.(surfaceInSentence(surface, "the validation surface")) ?? NOT_MEASURED;
    return { chip: "Run again", tone: "neutral", sentence: say, detail: null };
  }
  const half = lag.ci_low_ms != null && lag.ci_high_ms != null ? (lag.ci_high_ms - lag.ci_low_ms) / 2 : null;
  const pm = half != null ? ` ± ${half.toFixed(0)}` : "";
  const applied = appliedMs != null ? ", corrected in the live gaze" : "";
  return {
    chip: lag.status === "good" ? null : "Nod slower",
    tone: lag.status === "good" ? "ok" : "warn",
    sentence: usableText(lag.status, episodePassed),
    detail: `Gaze-to-scene-camera lag ${fmtLagMs(lag.lag_ms)}${pm}${applied}.`,
  };
}
