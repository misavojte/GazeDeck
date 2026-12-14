// Folds every `<name>.json` into the screens folder's `INDEX.md`, the one file a
// reviewer reads first: what each screenshot shows, its axe findings, its
// tab order.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import type { CaptureRecord } from "./capture";
import { VAGUE_SUBJECT } from "./capture";
import { BASE, SCREENS } from "./paths";
import { decodePng, pixelDiff } from "./png";

/** The INDEX.md `misaligned rows` cell: the uncapped count, or `check failed`
 *  when the row check threw at a width (the screen was not measured). */
export function rowsCell(r: Pick<CaptureRecord, "rows" | "rowsTotal" | "rowsError">): string {
  if (r.rowsError) return "check failed";
  return String(r.rowsTotal ?? r.rows?.length ?? 0);
}

/** Tab stops whose name is flagged (`long`, `changing`); gone stops are not; `not walked` without a walk. */
export function flaggedCell(r: Pick<CaptureRecord, "tabOrder">): string {
  return r.tabOrder ? String(r.tabOrder.filter((t) => t.flag && !t.gone).length) : "not walked";
}

/** The INDEX.md `spinning` cell: infinite animations running with no
 *  motion preference (only `[data-wait]` spinners may), or `not measured`. */
function motionCell(r: Pick<CaptureRecord, "motion">): string {
  return r.motion ? String(r.motion.infinite) : "not measured";
}

/** The INDEX.md `subject` cell: the asserted locator as code, a `|` escaped
 *  so a regex alternation in it does not split the row; a json written
 *  before shots asserted a subject reads `not asserted`. */
export function subjectCell(r: Pick<CaptureRecord, "subject">): string {
  if (!r.subject) return "not asserted";
  return `\`${r.subject.replace(/`/g, "'").replace(/\|/g, "\\|")}\``;
}

/** Why the subjects fail the subject rule, one line each: a subject that is the
 *  whole page, or two shots of one test on the same subject (the second
 *  would pass on the first one's screen). Records without `test` predate
 *  the rule and are not judged. The key relies on titles unique across
 *  spec files (unique-titles.ts). */
export function subjectProblems(recs: Pick<CaptureRecord, "name" | "subject" | "test">[]): string[] {
  const out: string[] = [];
  const seen = new Map<string, string>();
  for (const r of recs) {
    if (!r.subject || !r.test) continue;
    if (VAGUE_SUBJECT.test(r.subject)) out.push(`${r.name}: subject ${r.subject} is the whole page`);
    const key = JSON.stringify([r.test, r.subject]);
    const other = seen.get(key);
    if (other) out.push(`${other} and ${r.name} (test "${r.test}") share the subject ${r.subject}`);
    else seen.set(key, r.name);
  }
  return out;
}

/** The INDEX.md `changed` cell from each PNG's change (`part`, null when
 *  unchanged): `no`; `**yes** <part>` for a one-PNG screen; else each changed
 *  `<file> <part>`, joined `; `. Without a baseline every screen is `**yes**`. */
export function changedCell(parts: { file: string; part: string | null }[], noBase: boolean): string {
  if (noBase) return "**yes**";
  const hit = parts.filter((p) => p.part !== null);
  if (!hit.length) return "no";
  if (parts.length === 1) return `**yes** ${hit[0].part}`;
  return `**yes** ${hit.map((p) => `${p.file} ${p.part}`).join("; ")}`;
}

export default function teardown() {
  if (!fs.existsSync(SCREENS)) return;
  const recs: CaptureRecord[] = fs
    .readdirSync(SCREENS)
    .filter((f) => f.endsWith(".json") && !f.endsWith("hashes.json"))
    .map((f) => JSON.parse(fs.readFileSync(path.join(SCREENS, f), "utf8")))
    .sort((a, b) => a.name.localeCompare(b.name));

  // A screen is "changed" when any of its PNGs differs from the baseline
  // render in the baseline folder beyond anti-aliasing noise (`AA_NOISE`).
  // Inputs are pinned (fixed clock, fixtures, no CSS motion); the compositor's
  // rounded-corner AA is not, so equal hashes are the fast path only.
  const basePath = path.join(BASE, "hashes.json");
  const base: Record<string, string> = fs.existsSync(basePath) ? JSON.parse(fs.readFileSync(basePath, "utf8")) : {};
  const hashes: Record<string, string> = {};
  for (const f of fs.readdirSync(SCREENS).filter((f) => f.endsWith(".png"))) {
    hashes[f] = crypto.createHash("sha256").update(fs.readFileSync(path.join(SCREENS, f))).digest("hex");
  }
  fs.writeFileSync(path.join(SCREENS, "hashes.json"), JSON.stringify(hashes, null, 2));
  const noBase = Object.keys(base).length === 0;
  const diffOf = (f: string): string | null => {
    if (base[f] === hashes[f]) return null;
    const was = path.join(BASE, f);
    if (!fs.existsSync(was)) return "new";
    try {
      const d = pixelDiff(decodePng(fs.readFileSync(was)), decodePng(fs.readFileSync(path.join(SCREENS, f))));
      return d === null ? null : "size" in d ? `size ${d.size}` : `${d.px} px at ${d.x},${d.y} ${d.w}x${d.h}`;
    } catch {
      return "decode failed";
    }
  };
  const cells = new Map(recs.map((r) => [r, changedCell(noBase ? [] : r.files.map((file) => ({ file, part: diffOf(file) })), noBase)]));
  const changed = (r: CaptureRecord) => cells.get(r) !== "no";

  const out: string[] = [
    "# UI review screens",
    "",
    `Generated ${new Date().toISOString()} by \`npm run ui:review\` (tauri/ui-review/). Real GUI code, mocked backend (fixtures in \`tauri/ui-review/fixtures.ts\`), Edge at 1440x900 and 1024x700 (\`-narrow\`). Read PNGs with the Read tool.`,
    "",
    "Limits: the scene video is a synthetic grey frame; light theme only (the app has no dark theme); timings and toasts are as of the capture instant.",
    "",
    noBase
      ? "No baseline render to compare with: every screen is marked changed."
      : `Changed against the baseline render: ${recs.filter(changed).length} of ${recs.length}. A new screen counts as changed. Open unchanged screens only when a finding needs them.`,
    "",
    "| screen | changed | shows | subject | axe violations | misaligned rows | spinning | flagged names | console errors |",
    "|--------|---------|-------|---------|----------------|-----------------|----------|---------------|----------------|",
  ];
  for (const r of recs) {
    out.push(`| \`${r.files[0]}\` | ${cells.get(r)} | ${r.what} | ${subjectCell(r)} | ${r.axe.length} | ${rowsCell(r)} | ${motionCell(r)} | ${flaggedCell(r)} | ${r.consoleErrors.length} |`);
  }
  for (const r of recs) {
    out.push("", `## ${r.name}`, "", r.what, "", `Files: ${r.files.map((f) => `\`${f}\``).join(", ")}`);
    if (r.axe.length) {
      out.push("", "Axe (WCAG 2.2 AA):", "");
      for (const v of r.axe) out.push(`- **${v.id}** (${v.impact}): ${v.help}. Nodes: ${v.nodes.map((n) => `\`${n}\``).join(", ")}`);
    }
    if (r.rowsError || r.rows?.length) {
      out.push("", "Misaligned rows (repeated rows whose cells do not share a column, or a digit column in a proportional face):", "");
      if (r.rowsError) out.push(`- check failed: ${r.rowsError}`);
      for (const e of r.rows ?? []) out.push(`- ${e.width} px, \`${e.container}\` (${e.what}), cell \`${e.cell}\`, ${e.kind}: x ${e.xs.join(", ")}`);
      if ((r.rowsTotal ?? 0) > (r.rows?.length ?? 0)) out.push(`- (${r.rowsTotal} in all; ${r.rows?.length ?? 0} listed)`);
    }
    if (r.tabOrder) {
      out.push(
        "",
        "Tab order from document start (focus ring = solid outline, width, contrast against what it is painted on; `**no**` when under 2 px, under 3:1 or clipped; `behind dialog (H1)` is not judged):",
        "",
        "| # | element | name (as assistive tech hears it) | flag | focus ring |",
        "|---|---------|-----------------------------------|------|------------|",
      );
      for (const t of r.tabOrder) {
        const ring = t.covered || t.focusVisible ? t.ring : `**no** ${t.ring}`;
        out.push(`| ${t.n} | ${t.element} | ${t.name.replace(/\|/g, "/")} | ${t.gone ? "gone" : (t.flag ?? "")} | ${ring} |`);
      }
      if (r.tabCapped) out.push("", `(stopped at ${r.tabOrder.length}: Tab did not come back to the first stop)`);
    }
    if (r.consoleErrors.length) {
      out.push("", "Console errors:", "");
      for (const e of r.consoleErrors) out.push(`- \`${e.replace(/`/g, "'")}\``);
    }
  }
  fs.writeFileSync(path.join(SCREENS, "INDEX.md"), out.join("\n") + "\n");
  // After INDEX.md: the run fails, and the reader still sees which screens.
  const bad = subjectProblems(recs);
  if (bad.length) throw new Error(`screen subjects (U62):\n${bad.join("\n")}`);
}
