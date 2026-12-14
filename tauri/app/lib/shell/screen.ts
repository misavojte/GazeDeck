// Plain .ts (no runes, no $lib): the ui-review compiler reads it through test-hook.ts.
import type { RunScreen } from "../recorder/run-screen";

/** The top-bar switch: Record or Analyse & export. */
export type Mode = "recorder" | "analysis";

/** One key per screen (`+page.svelte`). */
export type Screen = RunScreen | "analysis" | "landing" | "no-profile";
