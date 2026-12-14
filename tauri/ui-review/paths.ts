import { fileURLToPath } from "node:url";
import path from "node:path";

const ROOT = path.resolve(fileURLToPath(new URL(".", import.meta.url)), "../..");

/** Where this run writes: `tauri/ui-review/out/screens/` (gitignored), or
 *  `UI_REVIEW_SCREENS` (relative to the repo root) so one run does
 *  not overwrite the screens another run is reading. */
export const SCREENS = path.resolve(ROOT, process.env.UI_REVIEW_SCREENS ?? "tauri/ui-review/out/screens");
/** The baseline render made before a change (`UI_REVIEW_BASE`, relative to the repo root). INDEX.md
 *  marks a screen changed against this, not against the previous run, so a
 *  filtered `-g` run compares like with like. */
export const BASE = path.resolve(ROOT, process.env.UI_REVIEW_BASE ?? "tauri/ui-review/out/screens-base");
export const SHIM = fileURLToPath(new URL("./shim.js", import.meta.url));
/** The real CLI, built by `setup.ts`: the mock answers `check_profile` through it, so the harness copies no rule. */
export const GAZEDECK_CLI = path.resolve(
  process.env.CARGO_TARGET_DIR ?? path.join(ROOT, "target"),
  "debug",
  process.platform === "win32" ? "gazedeck.exe" : "gazedeck",
);
export const REPO_ROOT = ROOT;
