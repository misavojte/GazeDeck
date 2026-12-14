// The app's readers' output over a catalogue of recordings (app/tests/dto-samples/*.json, blessed by
// app's dto_samples golden test; ts_export's key checks hold them to types.ts), read as the GUI's wire types.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { DeliveryDetail, RecordedSessionInfo, SessionAnalysisStatus, StudyProfile, ValidationEpisodeSummary, ValidationSummary } from "../app/lib/types";

export const SAMPLE_ROOT = "C:\\Users\\operator\\Documents\\GazeDeck\\recordings";

/** `<ROOT>/a/b` becomes `SAMPLE_ROOT\a\b`. */
function rooted(v: unknown): unknown {
  if (typeof v === "string") return v.startsWith("<ROOT>") ? SAMPLE_ROOT + v.slice(6).replaceAll("/", "\\") : v;
  if (Array.isArray(v)) return v.map(rooted);
  if (v && typeof v === "object") return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, rooted(x)]));
  return v;
}

function cases<T>(file: string): Record<string, T> {
  const path = fileURLToPath(new URL(`../../app/tests/dto-samples/${file}.json`, import.meta.url));
  return rooted(JSON.parse(readFileSync(path, "utf8"))) as Record<string, T>;
}

export const profiles = cases<StudyProfile>("profiles");
export const recordings = cases<RecordedSessionInfo>("recordings");
/** The analysed cases (p01..) as `recorded_sessions` lists them: validation and quality. */
export const listed = cases<RecordedSessionInfo>("listed");
export const analysis = cases<SessionAnalysisStatus>("analysis");
export const validation_episodes = cases<ValidationEpisodeSummary[]>("validation_episodes");
export const validation_summary = cases<ValidationSummary>("validation_summary");
export const delivery_detail = cases<DeliveryDetail>("delivery_detail");
/** Rust `outdated_phrase` of every cause, per analysis (`fixation`, `latency`). */
export const outdated_phrase = cases<string>("outdated_phrase");
