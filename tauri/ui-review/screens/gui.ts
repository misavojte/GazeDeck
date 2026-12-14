// The GUI under test, shared by every spec in this folder: open it against
// the mock backend, drive it, find its parts. Its `test` runs the mock's
// unknown-command check after every test (an auto fixture), so a spec takes
// `test` and `expect` from here, never from @playwright/test (eslint.config.js).
// Add a test when a new screen or state appears, in the spec of its screen
// group; name it for the screen, not the change.

import { test as base, expect, type Locator, type Page, type TestInfo } from "@playwright/test";
import { install, MockBackend, scenario, type Scenario } from "../backend";
import { Capturer, domPath, motionCensus, motionProblems, settle, STILL_STYLE_ID, type TabWalk } from "../capture";
import * as fx from "../fixtures";
import type { GazedeckTestHook } from "../../app/lib/shell/test-hook";

let current: MockBackend | null = null;

/** The mock whose unknown commands the test's check reads. `open` does not
 *  set it: a test that opens twice picks the backend to check. */
export function watchMock(b: MockBackend): MockBackend {
  current = b;
  return b;
}

/** The mock `watchMock` last named in this test. */
export function watchedMock(): MockBackend {
  if (!current) throw new Error("watchedMock before watchMock");
  return current;
}

/** Status ticks the shell polls each second: kept out of the call window so
 *  they never push out the call under test. */
const STATUS_POLLS = new Set(["get_system_status", "get_free_disk_space", "get_live_state"]);
const REPORT_CALLS = 40;
const REPORT_ARGS = 80;

/** What the mock received, for a test that ended other than expected (null
 *  otherwise): the verify summary copies it under the failed title, so a red
 *  test is debugged without logging injected into specs or backend.ts. */
export function mockCallReport(info: Pick<TestInfo, "title" | "status" | "expectedStatus">, b: MockBackend): string | null {
  if (info.status === info.expectedStatus) return null;
  const kept = b.calls.filter((c) => !STATUS_POLLS.has(c.cmd));
  const shown = kept.slice(-REPORT_CALLS);
  const polls = b.calls.length - kept.length;
  const short = (args: Record<string, any>) => {
    const s = JSON.stringify(args ?? {}).slice(1, -1);
    return s.length > REPORT_ARGS ? `${s.slice(0, REPORT_ARGS)}...` : s;
  };
  return [
    `UI-MOCK-CALLS ${info.title}`,
    `mock calls, last ${shown.length} of ${kept.length}, oldest first (no reply = sent, not answered):`,
    ...shown.map((c) => `${c.cmd}(${short(c.args)})${c.answered ? "" : " no reply"}`),
    ...(polls ? [`+${polls} status polls`] : []),
    ...(b.held.size ? [`still held: ${[...b.held].join(", ")}`] : []),
    "UI-MOCK-CALLS END",
  ].join("\n");
}

/** Playwright's test with the mock check: after every test, in every spec
 *  file. A fixture, not a top-level afterEach: a worker loads this module
 *  once, so a hook here would register only in the first file it runs.
 *  A test ending other than expected also prints `mockCallReport`. */
export const test = base.extend<{ mockCheck: void }>({
  mockCheck: [
    async ({}, use, testInfo) => {
      await use();
      current?.stop();
      const report = current && mockCallReport(testInfo, current);
      if (report) process.stdout.write(report + "\n");
      const unknown = current ? [...current.unknown] : [];
      current = null;
      expect(unknown, "commands the mock backend does not answer; add them to backend.ts").toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };

/** How `open` sets the page clock. `fixed` (default): Date.now pinned,
 *  timers on real time, for screenshots. `install`: fake timers and Date.now
 *  flowing together from FIXED_NOW, so a test that needs elapsed time (a
 *  toast's time left) pauses it with `pauseClock` and moves it by `runFor`
 *  (a pinned Date.now banks a full timeout on every hold). */
export interface OpenOptions {
  clock?: "fixed" | "install";
  /** Free-disk reads wait for `backend.releaseDisk()` from the first one; `open` then returns before boot ends. */
  holdDisk?: boolean;
  /** Commands whose replies wait for `backend.release(cmd)` from launch on. */
  held?: string[];
}

export async function open(page: Page, over: Partial<Scenario> = {}, opts: OpenOptions = {}) {
  const backend = new MockBackend(page, scenario(over));
  backend.holdDisk = !!opts.holdDisk;
  for (const cmd of opts.held ?? []) backend.held.add(cmd);
  await install(page, backend);
  const cap = new Capturer(page);
  // Determinism, so a screenshot changes only when the UI does: one fixed
  // wall clock (elapsed timers read 00:00:00), no CSS motion. The style has
  // an id: the motion census (`shot`, `expectStill`) lifts it while it counts.
  if (opts.clock === "install") await page.clock.install({ time: fx.FIXED_NOW });
  else await page.clock.setFixedTime(fx.FIXED_NOW);
  await page.addInitScript((id) => {
    addEventListener("DOMContentLoaded", () => {
      const st = document.createElement("style");
      st.id = id;
      st.textContent = "*,*::before,*::after{animation:none!important;transition:none!important;caret-color:transparent!important}";
      document.head.appendChild(st);
    });
  }, STILL_STYLE_ID);
  await page.goto("/");
  // Wait for the shell itself, not for the splash to be absent: before the
  // app mounts there is no splash either, and Vite may still reload the page.
  await page.waitForLoadState("networkidle");
  if (opts.holdDisk) return { backend, cap };
  await expect(page.getByRole("banner")).toBeVisible({ timeout: 15_000 });
  await settle(page, 600);
  return { backend, cap };
}

/** A shown toast box matching `re`: the float stack, the top-bar line or
 *  its list. A toast behind the line's "+N more" is in none. */
export const toast = (page: Page, re: string | RegExp) => page.locator("[data-toast]").filter({ hasText: re });

/** The float stack off the live screen (start, warm-up, Sessions). */
export const floatStack = (page: Page) => page.locator("[data-toast-float]");

/** Stops the clock of `open(..., { clock: "install" })` a moment on from
 *  now; from here time moves only by `page.clock.runFor`. Never `settle`
 *  after it: its animation wait polls on the paused frame clock. */
export async function pauseClock(page: Page) {
  const now = await page.evaluate(() => Date.now());
  await page.clock.pauseAt(now + 100);
}

export async function goLive(page: Page, over: Partial<Scenario> = {}, opts: OpenOptions = {}) {
  const o = await open(page, over, opts);
  watchMock(o.backend);
  // A profile that records nothing has no name field and starts a broadcast.
  const name = page.locator("#session-id-input");
  if (await name.count()) await name.fill("P15");
  await page.getByRole("button", { name: /Start (recording|broadcast)/ }).click();
  await expect(page.getByRole("button", { name: /Stop (recording|broadcast)/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);
  return o;
}

/** Nothing runs forever on this screen, spinners included (the
 *  recording screens are still). Lifts the no-motion style for the count. */
export async function expectStill(page: Page, what: string) {
  const m = await motionCensus(page);
  expect(m.infinite.map((e) => `${e.what} at ${e.path}`), `${what}: infinite animations with no motion preference`).toEqual([]);
  expect(m.reduced.map((e) => `${e.what} at ${e.path}`), `${what}: infinite animations under reduced motion`).toEqual([]);
}

/** A spinner turns here, and only inside its `[data-wait]` marker; reduced
 *  motion stops it. */
export async function expectWaitSpinner(page: Page, what: string) {
  const m = await motionCensus(page);
  expect(motionProblems(m), `${what}: motion policy`).toEqual([]);
  expect(m.infinite.filter((e) => e.wait).length, `${what}: a [data-wait] spinner turns with no motion preference`).toBeGreaterThan(0);
}

/** The header's Analyse mode: the table of the active profile's recordings. */
export const sessionsTab = (page: Page) => page.locator('[data-mode="analyse"]');

export const startButton = (page: Page) => page.getByRole("button", { name: /Start recording/ });

/** The line under a blocked Start. */
export const blockedReason = (page: Page) => page.getByText(/^Cannot start:/);

/** A live device tile, by the tracker's label: its frame, a selector button
 *  only while more than one tracker is active, a plain box otherwise. */
export const liveTile = (page: Page, label: string) => page.locator("aside [data-device-tile]", { hasText: label });

/** One surface row inside a live tile, by the surface's name. */
export const surfaceRow = (tile: Locator, name: string) => tile.locator("[data-surface-row]", { hasText: name });

/** The word a surface row reads. */
export const rowWord = (row: Locator) => row.locator("[data-surface-word]");

/** A profile's row in the manager dialog: the entry holding its activate
 *  button (`data-testid="profile-row"`, aria-current) and, as siblings, its
 *  Export, Duplicate and View details. Scope a row action to its row,
 *  by the name the row shows: a page-wide `name: "View details"` matches
 *  every row's. */
export const managerRow = (page: Page, profile: string) =>
  page.getByRole("dialog", { name: "Study profile picker" }).locator("[data-profile-entry]").filter({ has: page.getByTitle(profile, { exact: true }) });

export async function switchTo(page: Page, name: string) {
  // The header's profile chip opens the manager on every screen.
  await page.getByRole("banner").getByRole("button").first().click();
  await settle(page);
  await page.getByRole("dialog").getByText(name, { exact: true }).click();
  await settle(page, 600);
}

export async function openSessions(page: Page, over: Partial<Scenario> = {}, opts: OpenOptions = {}) {
  return showSessions(page, await open(page, over, opts));
}

/** The Analyse tab of an opened GUI, once it shows the backend's session list. */
export async function showSessions<O extends { backend: MockBackend }>(page: Page, o: O) {
  watchMock(o.backend);
  await sessionsTab(page).click();
  const view = page.locator('[data-screen="analysis"]');
  await expect(view).toBeVisible();
  // Count of the listed recordings equals the fixture's, from whichever load rendered it: study-empty shows before any answer, and an answer counted in node may not be rendered yet.
  await expect(view).toHaveAttribute("data-recordings", String(o.backend.s.recordings.length), { timeout: 10_000 });
  await settle(page);
  return o;
}

/** The Analyse table's row of the recording labelled `label`. */
export const sessionRow = (page: Page, label: string | null) =>
  page.locator("[data-session-row]").filter({ has: page.getByText(label ?? "", { exact: true }) });

export const sessionRows = (page: Page) => page.locator("[data-session-row]");

/** A row's detail disclosure button. */
export const disclosure = (row: Locator) => row.locator("[data-disclosure]");

/** Every row's fixations cell has left Waiting and Computing: the app's run over the table has ended. */
export async function runDone(page: Page) {
  await expect(page.locator('[data-fixations="waiting"], [data-fixations="computing"]')).toHaveCount(0, { timeout: 30_000 });
}

/** The Thresholds dialog, opened from the toolbar. */
export async function openThresholds(page: Page) {
  await page.locator('[data-action="thresholds"]').click();
  await settle(page, 300);
  return page.getByRole("dialog", { name: "Fixation thresholds" });
}

/** From the Analyse view (or Start): start a recording as P15. */
export async function recordFromSessions(page: Page) {
  // From Analyse one click back to Start; already on Start, none.
  const go = page.locator('[data-mode="record"]');
  if (await go.count()) await go.click();
  await settle(page, 300);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);
}

/** The line under Stop naming devices without a usable validation. */
export const noValidationLine = (page: Page) => page.getByTestId("stop-no-validation");

export const episodeRows = (page: Page) => page.getByTestId("episode-row");

export const badges = (scope: Page | Locator) => scope.getByTestId("verdict-badge");

export const caption = (page: Page) => page.getByTestId("verdict-caption");

export const rings = (page: Page) => page.getByTestId("validation-ring");

export const ringsIn = (page: Page, state: string) => page.locator(`[data-testid="validation-ring"][data-state="${state}"]`);

export const toasts = (page: Page) => page.locator("[data-toast-announcer] > p");

/** Start an episode on the selected device. */
export async function startEpisode(page: Page) {
  await page.getByRole("button", { name: "Start validation" }).click();
  await settle(page);
}

/** The app says the nodding step is due on the next live state; then Complete. */
export async function completeEpisode(page: Page, backend: MockBackend, deviceId = 1) {
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: deviceId, state: fx.liveStreaming() });
  await page.getByRole("button", { name: /^(Complete|Finish early)$/ }).click();
  await settle(page, 300);
}

/** Complete leaves the canvas to the task: the operator clicks a row (default the newest) to see its per-target results. */
export async function showEpisode(page: Page, n?: number) {
  await (n === undefined ? episodeRows(page).last() : episodeRows(page).nth(n)).click();
  await settle(page, 300);
}

export const toastLine = (page: Page) => page.locator('[data-toast-place="line"]');

export const toastRows = (page: Page) => page.locator('[data-toast-place="list"]');

/** Pushes a toast through the store's queue (the DEV test hook). */
export async function pushToast(page: Page, level: "info" | "warn" | "error", message: string, sticky = false) {
  await page.evaluate(
    ([l, m, s]) => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.pushToast(l, m, s),
    [level, message, sticky] as const,
  );
}

/** Pauses toast expiry until released: a shot of a timed toast must not depend on machine speed. */
export async function holdToasts(page: Page, on: boolean) {
  await page.evaluate((o) => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.holdToasts(o), on);
}

export async function clearToasts(page: Page) {
  await page.evaluate(() => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.clearToasts());
}

export const dialog = (page: Page) => page.getByRole("dialog");

/** The walk's stop for the element a locator names, if Tab reached it. */
export async function stopOf(walk: TabWalk, loc: Locator) {
  const p = await domPath(loc);
  return walk.stops.find((s) => s.path === p);
}

/** A control the walk must reach, with a passing ring. */
export async function expectReached(walk: TabWalk, loc: Locator, what: string) {
  const s = await stopOf(walk, loc);
  expect(s, `${what}: not a tab stop`).toBeTruthy();
  expect(s!.focusVisible, `${what}: ${s!.ring}`).toBe(true);
  return s!;
}


/** The text of a live tile and every title inside it, for the wording rules. */
async function tileTexts(tile: Locator): Promise<string> {
  return tile.evaluate((el) =>
    [el.textContent ?? "", ...Array.from(el.querySelectorAll("[title]")).map((e) => e.getAttribute("title") ?? "")].join("\n"),
  );
}

/** Tokens no tile text or title may hold: internal names, pose jargon, an em dash. */
export const BANNED_TILE_TOKENS = ["\u2014", "pose_reject", "high_residual", "underdetermined", "rejected_no_pose", "accepted_tracked", "6DoF", "3DoF", "ESM", "NaN", "undefined"];

export async function expectPlainTile(tile: Locator, where: string) {
  const text = await tileTexts(tile);
  for (const t of BANNED_TILE_TOKENS) expect(text.includes(t), `${where}: tile text holds "${t}"`).toBe(false);
}


/** F5 in the WebView: the page reloads, the mock backend (Node side) keeps its state, as the real backend does. */
export async function reloadApp(page: Page) {
  await page.reload();
  await page.waitForLoadState("networkidle");
  await expect(page.getByRole("banner")).toBeVisible({ timeout: 15_000 });
}

export const stopButton = (page: Page) => page.getByRole("button", { name: /Stop (recording|broadcast)/ });

/** Opens every row's detail and the first validation list it offers. */
export async function openFirstValidation(page: Page) {
  await expandAll(page);
  await page.locator('[data-detail="validation"]').first().click();
}

/** Opens every row's detail that is not open yet. */
export async function expandAll(page: Page) {
  const all = page.locator("[data-disclosure]");
  const n = await all.count();
  for (let i = 0; i < n; i++) {
    const d = all.nth(i);
    if ((await d.getAttribute("aria-expanded")) !== "true") await d.click();
  }
}
