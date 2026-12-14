import type { OutdatedCause } from "./types";
/** `–` for missing; one decimal below 10 ms, else whole ms. Not `TelemetryStrip`'s `fmt` (fixed decimals, other units). */
export function fmtMs(v: number | null | undefined, d = 1): string {
  return v == null ? "–" : v < 10 ? v.toFixed(d) : Math.round(v).toString();
}

/** `YYYY-MM-DD HH:MM` in local time, from an ISO/RFC 3339 string: fixed width, so a column of them aligns, and the
 *  shape of a listed recording's `started_label`. */
export function fmtDateTime(isoStr: string): string {
  const d = new Date(isoStr);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** Fixations *inside* their surface (at least half their samples within its extent), shown beside every total (a total also counts far-off ones).
 *  `null`, `current` false: report predates the count (re-run adds it); `current` true: no surface size. */
export function fmtInside(inside: number | null | undefined, current: boolean): string {
  if (inside != null) return `${inside.toLocaleString()} inside their surface`;
  return current ? "none counted inside: no surface size recorded" : "inside count needs a re-run";
}

/** First 12 hex digits, `-dirty` kept. */
export function shortCommit(commit: string): string {
  const dirty = commit.endsWith("-dirty");
  const sha = dirty ? commit.slice(0, -"-dirty".length) : commit;
  return sha.slice(0, 12) + (dirty ? "-dirty" : "");
}

/** One phrase per Rust cause: a new cause fails `npm run check` here. Same words as `OutdatedCause::phrase` (app/src/offline/outdated_cause.rs), display text only; Rust `outdated_phrase_matches_gui_wording` and Playwright `sessions incomplete recordings` pin one literal. */
const CAUSE_NAME: Record<OutdatedCause, (analysis: string) => string> = {
  rules: (a) => `GazeDeck's ${a} rules changed`,
  settings: () => "the classifier settings changed",
  files: (a) => `a ${a} output file is missing`,
  closed: () => "the recording's end may have changed (it closed later)",
};

/** `outdated_causes` as one phrase ("GazeDeck's fixation rules changed and the classifier settings changed"); `null` when none. `analysis`: "fixation" or "latency". */
export function outdatedPhrase(causes: readonly OutdatedCause[], analysis: string): string | null {
  const names = causes.map((c) => CAUSE_NAME[c](analysis));
  if (names.length === 0) return null;
  if (names.length === 1) return names[0];
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}


/** Seconds as the shortest readable span: `25 s`, `4 min`, `1 h 05 min`. */
export function fmtSpan(sec: number): string {
  const s = Math.max(0, Math.round(sec));
  if (s < 120) return `${s} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  return `${Math.floor(m / 60)} h ${String(m % 60).padStart(2, "0")} min`;
}

/** "Validation N" as shown: the backend's number, or "(unnumbered)" when the journal does not pair the episode (analysis gives it no number). */
export function fmtEpisodeNumber(n: number | null): string {
  return n === null ? "(unnumbered)" : `#${n}`;
}
