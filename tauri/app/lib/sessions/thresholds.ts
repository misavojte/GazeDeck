// The five I2MC thresholds an operator may tune, with the words the GUI shows for them.

export type TunableKey = "merge_dist_deg" | "max_disp_deg" | "merge_gap_ms" | "min_dur_ms" | "threshold_n_std";

export const FIELDS: { key: TunableKey; label: string; hint: string }[] = [
  { key: "merge_dist_deg", label: "Merge distance", hint: "°" },
  { key: "max_disp_deg", label: "Interpolation gate", hint: "°" },
  { key: "merge_gap_ms", label: "Merge gap", hint: "ms" },
  { key: "min_dur_ms", label: "Min fixation duration", hint: "ms" },
  { key: "threshold_n_std", label: "Cutoff", hint: "SD" },
];

/** An empty or non-numeric input binds null: that counts as modified. */
export function isFieldModified(val: unknown, target: number): boolean {
  if (val === null || val === undefined || val === "") return true;
  const n = Number(val);
  return Number.isNaN(n) || Math.abs(n - target) > 1e-6;
}
