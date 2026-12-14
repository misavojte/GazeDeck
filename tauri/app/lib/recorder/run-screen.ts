// Plain .ts (no runes, no $lib): the ui-review compiler reads it through test-hook.ts.

/** The recorder's own screen: start, warm-up, live, saved summary. */
export type RunScreen = "ready" | "preparing" | "live" | "saved";
