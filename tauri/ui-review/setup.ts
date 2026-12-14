import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { REPO_ROOT, SCREENS } from "./paths";

/** Keeps what is there: a filtered `-g` run rewrites only its own screens and
 *  INDEX.md still lists the rest. For a clean render (removed tests),
 *  delete the folder first. */
export default function setup() {
  fs.mkdirSync(SCREENS, { recursive: true });
  // `check_profile` runs the real `gazedeck profile check`; a failed build stops the run here, loudly.
  execFileSync("cargo", ["build", "-p", "gazedeck-app", "--bin", "gazedeck"], { cwd: REPO_ROOT, stdio: "inherit" });
}
