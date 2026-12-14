// Reporter failing a run whose collected tests hold one title in two spec
// files: a `-g` filter and a mutation run find a test by its title
// alone. Works from the run's own tests, so a test without a screenshot,
// or one that never runs, counts too.
import path from "node:path";
import type { FullResult, Reporter, Suite } from "@playwright/test/reporter";

/** One line per title defined in more than one file; files sorted, `/`-separated. */
export function duplicateTitles(tests: { title: string; file: string }[]): string[] {
  const filesOf = new Map<string, Set<string>>();
  for (const t of tests) filesOf.set(t.title, (filesOf.get(t.title) ?? new Set()).add(t.file));
  const out: string[] = [];
  for (const [title, files] of filesOf) {
    if (files.size > 1) out.push(`test "${title}" is defined in ${[...files].sort().join(" and ")}: titles must be unique across spec files`);
  }
  return out.sort();
}

export default class UniqueTitles implements Reporter {
  private problems: string[] = [];

  onBegin(_config: unknown, suite: Suite): void {
    this.problems = duplicateTitles(
      suite.allTests().map((t) => ({
        title: t.title,
        file: path.relative(t.parent.project()?.testDir ?? "", t.location.file).replace(/\\/g, "/"),
      })),
    );
  }

  async onEnd(): Promise<{ status?: FullResult["status"] } | undefined> {
    if (!this.problems.length) return undefined;
    for (const p of this.problems) process.stderr.write(`${p}\n`);
    return { status: "failed" };
  }
}
