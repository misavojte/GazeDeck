import { test, expect, watchMock, open, startButton, mockCallReport } from "./gui";
import { MockBackend, scenario } from "../backend";
import type { Page } from "@playwright/test";
import fs from "node:fs";
import path from "node:path";
import { domPath, measureRows, rowFields, rowOrderOn, WIDTHS } from "../capture";
import { changedCell, rowsCell, subjectCell, subjectProblems } from "../teardown";
import { duplicateTitles } from "../unique-titles";
import { spawnSync } from "node:child_process";
import os from "node:os";
import { SCREENS } from "../paths";
import type { Toast } from "../../app/lib/toasts/toast-queue";
import type { GazedeckTestHook } from "../../app/lib/shell/test-hook";
import { ToastQueue } from "../../app/lib/toasts/toast-queue";

// A shot names what it shows and fails when that is not on screen and
// on top, so a caption is never trusted over a wrong screenshot; a failed
// shot leaves no file of its screen, an earlier run's included.
test("a shot whose subject is missing fails", async ({ page }) => {
  const { backend, cap } = await open(page);
  watchMock(backend);
  const left = (name: string) => fs.readdirSync(SCREENS).filter((f) => f.startsWith(`${name}.`) || f.startsWith(`${name}-`));
  // An earlier run's render of the screen, json without a subject.
  const stale = (name: string) => {
    for (const w of WIDTHS) fs.writeFileSync(path.join(SCREENS, `${name}${w.tag}.png`), "stale");
    fs.writeFileSync(path.join(SCREENS, `${name}.json`), JSON.stringify({ name, what: "stale", files: [], axe: [], consoleErrors: [] }));
  };

  stale("zz-subject-missing");
  await expect(
    cap.shot("zz-subject-missing", "The inspector, on the start screen.", page.getByRole("dialog", { name: "Profile details" })),
  ).rejects.toThrow(/zz-subject-missing.*before capture/);
  expect(left("zz-subject-missing")).toEqual([]);

  // Visible when the shot starts, gone at the narrow width: the check after
  // the last width fails and the pngs already written go.
  await page.evaluate(() => {
    const st = document.createElement("style");
    st.textContent = "@media (max-width: 1100px) { #zz-wide-only { display: none } }";
    const el = document.createElement("div");
    el.id = "zz-wide-only";
    el.textContent = "wide only";
    document.body.append(st, el);
  });
  stale("zz-subject-closed");
  await expect(cap.shot("zz-subject-closed", "A subject a resize hides.", page.locator("#zz-wide-only"))).rejects.toThrow(
    /zz-subject-closed.*after capture/,
  );
  expect(left("zz-subject-closed")).toEqual([]);

  // On screen but under a dialog: the screenshot would show the dialog.
  await page.locator("[data-profile-chip]").click();
  await expect(page.getByRole("dialog", { name: "Study profile picker" })).toBeVisible();
  await expect(cap.shot("zz-subject-covered", "Start, under the manager.", startButton(page))).rejects.toThrow(
    /zz-subject-covered.*before capture.*covered by 1 open dialog/,
  );
  expect(left("zz-subject-covered")).toEqual([]);
});

// A `-g` filter or a mutation run finds a test by title alone.
test("test titles unique across spec files", () => {
  const t = (title: string, file: string) => ({ title, file });
  expect(duplicateTitles([t("a", "screens/x.spec.ts"), t("b", "screens/y.spec.ts"), t("b", "screens/y.spec.ts")])).toEqual([]);
  expect(duplicateTitles([t("a", "screens/y.spec.ts"), t("a", "screens/x.spec.ts"), t("c", "screens/x.spec.ts")])).toEqual([
    'test "a" is defined in screens/x.spec.ts and screens/y.spec.ts: titles must be unique across spec files',
  ]);
});

// The reporter's failed status is what fails the run: a Playwright run on two
// files sharing a title, neither taking a screenshot.
test("reporter fails a run holding a duplicate title", () => {
  test.setTimeout(120_000);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "gazedeck-titles-"));
  try {
    const ui = test.info().project.testDir;
    const pw = path.join(ui, "../node_modules/@playwright/test");
    const reporter = path.join(ui, "unique-titles.ts");
    fs.writeFileSync(
      path.join(dir, "playwright.config.ts"),
      `export default { testDir: ".", workers: 1, reporter: [["list"], [${JSON.stringify(reporter)}]] };\n`,
    );
    for (const f of ["a.spec.ts", "b.spec.ts"]) {
      fs.writeFileSync(path.join(dir, f), `import { test } from ${JSON.stringify(pw)};\ntest("same title", () => {});\n`);
    }
    // The child is a run of its own, not a worker of this one.
    const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !/^(TEST_|PW_|PLAYWRIGHT_(?!BROWSERS_PATH))/.test(k)));
    const r = spawnSync(process.execPath, [path.join(pw, "cli.js"), "test", "--config", path.join(dir, "playwright.config.ts")], {
      cwd: dir,
      env,
      encoding: "utf8",
      timeout: 100_000,
    });
    expect(r.stdout, r.stderr).toMatch(/2 passed/);
    expect(r.status, r.stdout + r.stderr).not.toBe(0);
    expect(r.stderr).toContain('test "same title" is defined in a.spec.ts and b.spec.ts: titles must be unique across spec files');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

// What teardown does with the subjects: two shots of one test on one
// subject, or the whole page as a subject, fail the run; INDEX escapes a `|`
// and reads an older json without a subject as not asserted.
test("screen subjects are told apart in INDEX", () => {
  const rec = (name: string, test: string | undefined, subject: string | undefined) => ({ name, test, subject });
  expect(subjectProblems([rec("11-live", "live", "a"), rec("12-live-telemetry", "live", "b"), rec("13-x", "other", "a")])).toEqual([]);
  expect(subjectProblems([rec("11-live", "live", "a"), rec("12-live-telemetry", "live", "a")])).toEqual([
    '11-live and 12-live-telemetry (test "live") share the subject a',
  ]);
  for (const page of ["locator('main')", "locator('body')", "getByRole('main')"]) {
    expect(subjectProblems([rec("01-x", "t", page)]), page).toEqual([`01-x: subject ${page} is the whole page`]);
  }
  // Older records carry neither field and are not judged.
  expect(subjectProblems([rec("07-a", undefined, undefined), rec("08-b", undefined, undefined)])).toEqual([]);
  expect(subjectCell({})).toBe("not asserted");
  expect(subjectCell({ subject: "getByRole('button', { name: /^(Complete|Finish early)/ })" })).toBe(
    "`getByRole('button', { name: /^(Complete\\|Finish early)/ })`",
  );
});

// The `changed` cell says how much moved and where, so a session judges
// drift from the summary line instead of a diff tool of its own.
test("INDEX changed cell: pixel count and box per changed file", () => {
  const one = (part: string | null) => changedCell([{ file: "14-live-validation.png", part }], false);
  expect(one(null)).toBe("no");
  expect(one("8 px at 612,301 4x2")).toBe("**yes** 8 px at 612,301 4x2");
  expect(one("new")).toBe("**yes** new");
  expect(one("size 1440x900 -> 1440x880")).toBe("**yes** size 1440x900 -> 1440x880");
  expect(one("decode failed")).toBe("**yes** decode failed");
  const two = [
    { file: "14c.png", part: "3 px at 1,2 1x3" },
    { file: "14c-narrow.png", part: null },
    { file: "14c-wide.png", part: "new" },
  ];
  expect(changedCell(two, false)).toBe("**yes** 14c.png 3 px at 1,2 1x3; 14c-wide.png new");
  expect(changedCell([{ file: "a.png", part: null }, { file: "b.png", part: null }], false)).toBe("no");
  expect(changedCell([], true)).toBe("**yes**");
  expect(changedCell([{ file: "a.png", part: null }], true)).toBe("**yes**");
});

// The queue on a fake clock, no page.
test("toast queue pauses expiry while held", () => {
  let now = 0;
  let nextHandle = 0;
  const due = new Map<number, { at: number; fn: () => void }>();
  const clock = {
    now: () => now,
    setTimeout: (fn: () => void, ms: number) => {
      due.set(++nextHandle, { at: now + ms, fn });
      return nextHandle;
    },
    clearTimeout: (h: unknown) => void due.delete(h as number),
  };
  /** Runs every timer due by `to`, in order, then sets the clock to `to`. */
  const advance = (to: number) => {
    for (;;) {
      const hit = [...due].filter(([, d]) => d.at <= to).sort((a, b) => a[1].at - b[1].at)[0];
      if (!hit) break;
      now = hit[1].at;
      due.delete(hit[0]);
      hit[1].fn();
    }
    now = to;
  };
  const seen: Toast[][] = [];
  const q = new ToastQueue(clock, (t) => seen.push(t));
  const has = (id: number) => (seen.at(-1) ?? []).some((t) => t.id === id);

  const info = q.push("info", "held info");
  advance(1000);
  q.hold("a", true);
  advance(5000);
  q.hold("a", true); // the same holder again keeps the remaining 3 s
  q.hold("b", true);
  advance(7000);
  q.hold("a", false);
  advance(10_000);
  expect(has(info), "held from 1 s to 10 s, one of two holders released at 7 s: still there").toBe(true);
  q.hold("a", false); // released twice: still held by b
  advance(10_000);
  q.hold("b", false);
  advance(12_990);
  expect(has(info), "released at 10 s: there at 12.99 s").toBe(true);
  advance(13_000);
  expect(has(info), "released at 10 s: gone at 13 s").toBe(false);

  const error = q.push("error", "an error");
  advance(13_000 + 61_000);
  expect(has(error), "error outlives 60 s").toBe(true);
  const again = q.push("error", "an error");
  expect((seen.at(-1) ?? []).filter((t) => t.message === "an error").length, "same error twice: one toast").toBe(1);
  expect(has(again), "the repeat is the one shown").toBe(true);
  q.push("error", "another error");
  expect((seen.at(-1) ?? []).length, "a different error is its own toast").toBe(2);
  for (const t of seen.at(-1) ?? []) q.dismiss(t.id);

  const sticky = q.push("warn", "sticky", true);
  advance(13_000 + 61_000 + 61_000);
  expect(has(sticky), "sticky outlives 60 s").toBe(true);
  q.dismiss(sticky);

  const gone = q.push("warn", "dismissed while held");
  q.hold("a", true);
  q.dismiss(gone);
  const changes = seen.length;
  q.hold("a", false);
  advance(200_000);
  expect(seen.length, "a toast dismissed while held never fires later").toBe(changes);
  expect(due.size, "no timer left").toBe(0);
  for (let i = 1; i < seen.length; i++) expect(seen[i], `change ${i}: a new array`).not.toBe(seen[i - 1]);
});

// The DEV build's one test global.
test("dev build exposes only the narrow test hook", async ({ page }) => {
  watchMock((await open(page)).backend);
  const g = await page.evaluate(() => {
    const all = globalThis as unknown as Record<string, unknown>;
    return {
      globals: Object.keys(all).filter((k) => k.startsWith("__gazedeck")),
      keys: Object.keys((all.__gazedeckTest ?? {}) as object).sort(),
    };
  });
  expect(g.globals).toEqual(["__gazedeckTest"]);
  expect(g.keys).toEqual(["clearToasts", "holdToasts", "pushToast", "runScreen", "showScreen", "startValidation", "toastPlace", "warmupDeviceIds"]);
  // It drives the live stores across three features, never a snapshot
  // taken at install: a toast pushed now is cleared, the shell's screen moves,
  // and the recorder's screen is read as it is.
  const hook = (fn: (h: GazedeckTestHook) => unknown) => page.evaluate(`(${fn.toString()})(globalThis.__gazedeckTest)`);
  await hook((h) => h.pushToast("info", "hook probe", true));
  await expect(page.locator("[data-toast]").filter({ hasText: "hook probe" })).toHaveCount(1);
  await hook((h) => h.clearToasts());
  await expect(page.locator("[data-toast]").filter({ hasText: "hook probe" })).toHaveCount(0);
  await hook((h) => h.showScreen("analysis"));
  await expect(startButton(page)).toHaveCount(0);
  // Compared inside the hook so a renamed run screen fails the type check, not only the run.
  expect(await hook((h) => h.runScreen() === "ready")).toBe(true);
});

test("row check reports misaligned rows and proportional numbers", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  // Synthetic lists, each in its own container, laid out by the app's own CSS
  // (`row-list` / `row` from app.css).
  const ids = await page.evaluate(() => {
    const host = document.createElement("div");
    host.id = "synthetic-rows";
    host.style.cssText = "width: 640px; font: 12px 'Segoe UI', Arial, sans-serif; background: white";
    document.body.prepend(host);
    const make = (id: string, html: string) => {
      const d = document.createElement("div");
      d.id = id;
      d.style.marginBottom = "12px";
      d.innerHTML = html;
      host.appendChild(d);
      return id;
    };
    const flexRow = (name: string, n: string) => `<div style="display:flex;gap:8px"><span>${name}</span><span>${n} tags</span></div>`;
    const tracks = "grid-template-columns: [name] auto [tags] auto [num] auto";
    const gridRow = (name: string, n: string, num = "", numStyle = "") =>
      `<div class="row"><span style="grid-column: name">${name}</span><span style="grid-column: tags; padding-left: 8px">${n} tags</span>${num ? `<span style="grid-column: num; padding-left: 8px; ${numStyle}">${num}</span>` : ""}</div>`;
    const nums = ["1.25", "10.50", "100.75"];
    return {
      flex: make("syn-flex", flexRow("Monitor", "4") + flexRow("Answer sheet", "0") + flexRow("Card", "12")),
      reason: make("syn-reason", flexRow("Monitor", "4") + `<span>refused on 16 of 30 frames</span>` + flexRow("Answer sheet", "0") + flexRow("Card", "12")),
      grid: make(
        "syn-grid",
        `<div class="row-list" style="${tracks}">${gridRow("Monitor", "4")}<span style="grid-column: 1 / -1">refused on 16 of 30 frames</span>${gridRow("Answer sheet", "0")}${gridRow("Card", "12")}</div>`,
      ),
      numProp: make("syn-num", `<div class="row-list" style="${tracks}">${nums.map((v, i) => gridRow(`S${i}`, "1", v, "font-variant-numeric: proportional-nums")).join("")}</div>`),
      numTab: make("syn-tab", `<div class="row-list" style="${tracks}">${nums.map((v, i) => gridRow(`S${i}`, "1", v, "font-variant-numeric: tabular-nums")).join("")}</div>`),
      numNested: make(
        "syn-nested",
        `<div class="row-list" style="${tracks}">${nums.map((v, i) => gridRow(`S${i}`, "1", `<span style="font-variant-numeric: tabular-nums">${v}</span>`)).join("")}</div>`,
      ),
      right: make(
        "syn-right",
        ["0.82", "12.40", "3.10"]
          .map((v, i) => `<div style="display:flex;width:300px"><span>Target ${i}</span><span style="margin-left:auto;font-variant-numeric:tabular-nums">${v}°</span></div>`)
          .join(""),
      ),
      tiles: make(
        "syn-tiles",
        `<div style="display:grid;grid-template-columns:1fr 1fr;gap:8px">${["Tracker reachable", "Disk space", "Profile", "Broadcast port"].map((t) => `<div style="display:flex;gap:6px"><span>o</span><span>${t}</span></div>`).join("")}</div>`,
      ),
      two: make("syn-two", flexRow("Monitor", "4") + flexRow("Answer sheet with a longer name", "0")),
      mixed: make(
        "syn-mixed",
        `<span style="display:flex;gap:8px"><span>validation #2</span><span>3/5</span></span>` +
          `<div style="display:flex;gap:8px"><span>12 tags</span><span>·</span><span>200 Hz</span></div>` +
          `<div style="display:flex;gap:4px"><span>validating</span><span>00:12</span></div>`,
      ),
      // A chart panel: header, axis and legend lines of one tag and display,
      // each its own template (the telemetry strip's shape).
      panel: make(
        "syn-panel",
        `<div class="flex justify-between font-mono text-[10px] mb-1" style="display:flex;justify-content:space-between"><span>gaze sample fate</span><span>200/s</span></div>` +
          `<div class="flex justify-between font-mono text-[8px] text-slate-600 mt-0.5 px-0.5" style="display:flex;justify-content:space-between"><span>-60 s</span><span>-45 s</span><span>-30 s</span><span>now</span></div>` +
          `<div class="flex flex-wrap gap-x-2.5 font-mono text-[9px] text-slate-400 mt-1" style="display:flex;gap:10px"><span>projected</span><span>no estimate</span><span>no pose</span></div>`,
      ),
    };
  });
  const r = await rowOrderOn(page);
  const path = (id: string) => domPath(page.locator(`#${id}`));
  const inner = (id: string) => domPath(page.locator(`#${id} > div`).first());
  const at = (p: string) => r.entries.filter((e) => e.container === p);
  const judged = (p: string) => r.measured.find((m) => m.container === p)?.rows ?? 0;

  // Flex rows with names of different widths: the tag counts misalign.
  const flex = await path(ids.flex);
  expect(at(flex).map((e) => `${e.kind}:${e.cell}`)).toEqual(["x:1"]);
  expect(at(flex)[0].xs.length).toBe(3);
  expect(judged(flex)).toBe(3);
  // A reason line between the rows neither hides them nor joins them.
  const reason = await path(ids.reason);
  expect(at(reason).map((e) => `${e.kind}:${e.cell}`)).toEqual(["x:1"]);
  expect(judged(reason)).toBe(3);
  // The same rows on the primitive, with a full-span reason line: nothing.
  const grid = await inner(ids.grid);
  expect(judged(grid)).toBe(3);
  expect(at(grid)).toEqual([]);
  // A proportional number column: one entry for the column, not one per row.
  const numProp = await inner(ids.numProp);
  expect(at(numProp).map((e) => `${e.kind}:${e.cell}`)).toEqual(["number:num"]);
  expect(at(await inner(ids.numTab))).toEqual([]);
  // Tabular digits set on a span inside the cell count as tabular.
  expect(at(await inner(ids.numNested))).toEqual([]);
  // A right-aligned column lines up on its right edge.
  const right = await path(ids.right);
  expect(judged(right)).toBe(3);
  expect(at(right)).toEqual([]);
  // A two-column tile grid, two rows, and unlike lines: not judged, nothing.
  for (const p of [await inner(ids.tiles), await path(ids.two), await path(ids.mixed), await path(ids.panel)]) {
    expect(judged(p), p).toBe(0);
    expect(at(p), p).toEqual([]);
  }

  // A check that throws is recorded, never lost: the record says so and the
  // INDEX cell reads `check failed`.
  const failed = await measureRows(page, 1440, async () => {
    throw new Error("synthetic failure");
  });
  const rec = rowFields([failed, { width: 1024, entries: [] }]);
  expect(rec.rowsError).toContain("synthetic failure");
  expect(rowsCell(rec)).toBe("check failed");
  // The listed entries stop at the cap; the total does not.
  const many = Array.from({ length: 25 }, (_, i) => ({ width: 1440, container: "1", what: "div", cell: String(i), kind: "x" as const, xs: [0, 9] }));
  const capped = rowFields([{ width: 1440, entries: many }]);
  expect(capped.rows?.length).toBe(20);
  expect(capped.rowsTotal).toBe(25);
  expect(rowsCell(capped)).toBe("25");
});

// One run ending stops only the dev server it started, never another run's.
test("each run has its own dev server", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const port = new URL(page.url()).port;
  expect(port, "the run's own port").toBe(process.env.UI_REVIEW_PORT);
  expect(port, "never tauri dev's").not.toBe("1420");
});

// A red test prints what the mock received; status polls stay out of
// the window so the call under test is never pushed out.
test("mock call report lists last calls and replies still owed", async () => {
  const b = new MockBackend({} as Page, scenario());
  const info = (status: "passed" | "failed" | "timedOut", expectedStatus: "passed" | "failed") => ({ title: "zz report", status, expectedStatus });
  expect(mockCallReport(info("passed", "passed"), b)).toBeNull();
  expect(mockCallReport(info("failed", "failed"), b)).toBeNull();
  expect(mockCallReport(info("timedOut", "passed"), b)?.split("\n")[0]).toBe("UI-MOCK-CALLS zz report");

  await b.handle("get_build_commit", { first: true });
  for (let i = 0; i < 43; i++) await b.handle("get_build_commit");
  await b.handle("get_build_commit", { long: "x".repeat(120) });
  b.held.add("start_session");
  void b.handle("start_session", { profile: "p1" });
  const lines = mockCallReport(info("failed", "passed"), b)!.split("\n");
  expect(lines[0]).toBe("UI-MOCK-CALLS zz report");
  expect(lines[1]).toBe("mock calls, last 40 of 46, oldest first (no reply = sent, not answered):");
  expect(lines.some((l) => l.includes('"first":true'))).toBe(false);
  expect(lines).toContain(`get_build_commit("long":"${"x".repeat(72)}...)`);
  expect(lines).toContain("get_build_commit()");
  expect(lines).toContain('start_session("profile":"p1") no reply');
  expect(lines.at(-2)).toBe("still held: start_session");
  expect(lines.at(-1)).toBe("UI-MOCK-CALLS END");

  const polled = new MockBackend({} as Page, scenario());
  // Unknown profile: the reply is a rejection, still an answer.
  await polled.handle("set_active_profile", { id: "p2" }).catch(() => {});
  for (let i = 0; i < 30; i++) {
    await polled.handle("get_system_status");
    await polled.handle("get_free_disk_space");
  }
  const p = mockCallReport(info("failed", "passed"), polled)!.split("\n");
  expect(p).toContain('set_active_profile("id":"p2")');
  expect(p).toContain("+60 status polls");
});
