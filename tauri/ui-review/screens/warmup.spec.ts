import { test, expect, watchMock, open, toast, floatStack, goLive, expectWaitSpinner, startButton, blockedReason, pauseClock, stopButton, sessionsTab } from "./gui";
import type { Page } from "@playwright/test";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { twoTrackers, neonB } from "../fixtures";
import type { DeviceLink } from "../../app/lib/types";
import { paintOne, contrast } from "./paint";
import type { GazedeckTestHook } from "../../app/lib/shell/test-hook";

test("warm-up", async ({ page }) => {
  const { backend, cap } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await settle(page, 2500);
  // A start in flight names no blocking check.
  await expect(blockedReason(page)).toHaveCount(0);
  await cap.shot("10-warmup", "Pre-flight warm-up waiting for video and gaze from the tracker.", page.getByRole("heading", { name: "Preparing session" }));
  // An indeterminate wait may spin, only in its [data-wait] spinner.
  await expectWaitSpinner(page, "10-warmup");

  // A device still connecting is an activity running as expected:
  // info dot and word, the word >= 4.5:1 on what it is painted on.
  const row = page.locator("[data-warmup-row]", { hasText: "Neon A" });
  const word = row.locator("[data-warmup-word]");
  const dot = row.locator("[data-warmup-dot]");
  await expect(word).toHaveText("Connecting...");
  await expect(word).toHaveAttribute("data-tone", "info");
  // The info word truncates, so its title carries the full text; nothing to check while trackers connect.
  await expect(word).toHaveAttribute("title", "Connecting...");
  await expect(page.locator("[data-warmup-remedy]")).toHaveCount(0);
  await expect(dot).toHaveAttribute("data-tone", "info");
  const wp = await paintOne(word);
  expect(contrast(wp.fg, wp.under), "warm-up word contrast").toBeGreaterThanOrEqual(4.5);
  // A link that failed and is reconnecting is not start-up: the warm-up's
  // link flag is only "streaming or not", so the row reads the link itself
  // and says bad with its word, never a calm "Connecting...".
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  backend.s.warmupLink = lost;
  await backend.emit("device:live_state", { device_id: 1, state: { ...fx.liveConnecting(), link: lost } });
  await settle(page, 300);
  await expect(word).toHaveAttribute("data-tone", "bad");
  await expect(dot).toHaveAttribute("data-tone", "bad");
  await expect(word).toHaveText(/connection lost/);
  const lp = await paintOne(word);
  expect(contrast(lp.fg, lp.under), "warm-up lost-link word contrast").toBeGreaterThanOrEqual(4.5);
  backend.s.warmupLink = { kind: "connecting" };
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveConnecting() });
  await settle(page, 300);
  await expect(word).toHaveAttribute("data-tone", "info");

  // Cancel, then Start again: the first start must have unwound before the
  // second begins (the backend refuses two at once), and the second warms up.
  await page.getByRole("button", { name: /Cancel/ }).click();
  // One toast per Cancel: no recording was made, so it says cancelled.
  await expect(floatStack(page).getByText("Session start cancelled", { exact: true })).toHaveCount(1);
  const start = page.getByRole("button", { name: /Start recording/ });
  // Start is in the card's pinned footer.
  await expect(start.locator("xpath=ancestor::*[@data-pinned-actions]")).toHaveCount(1);
  await expect(start).toBeEnabled({ timeout: 5_000 });
  await start.click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  // Delivered: the row says Ready in ok.
  await backend.emit("device:warmup", fx.warmup(1, true));
  await settle(page, 300);
  await expect(word).toHaveText("Ready");
  await expect(word).toHaveAttribute("data-tone", "ok");
  await expect(dot).toHaveAttribute("data-tone", "ok");
});

// The warm-up lists the trackers the start sent, not discovery's list.
const warmupRows = (page: Page) => page.locator("[data-warmup-row]");
const warmupLabels = async (page: Page) =>
  (await warmupRows(page).locator("[data-warmup-word]").evaluateAll((els) => els.map((e) => e.closest("[data-warmup-row]")!.textContent ?? "")))
    .map((t) => ["Neon A", "G3 lab", "Neon B"].find((l) => t.includes(l)) ?? t);

test("warm-up lists the trackers the start waits for", async ({ page }) => {
  const { backend } = await open(page, { ...twoTrackers(), stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  await settle(page, 600);
  expect(await warmupLabels(page)).toEqual(["Neon A", "G3 lab"]);
  // Discovery finds Neon B and loses G3 lab meanwhile: the rows do not follow.
  const neon = backend.s.devices[0];
  backend.s.devices = [neon, { ...neonB() }];
  await settle(page, 2500);
  expect(await warmupLabels(page)).toEqual(["Neon A", "G3 lab"]);
  // The dropped G3 lab's link fails: its row says so, never a calm "Connecting...".
  const g3Word = warmupRows(page).filter({ hasText: "G3 lab" }).locator("[data-warmup-word]");
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  backend.s.warmupLink = lost;
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: { ...fx.liveConnecting(), link: lost } });
  await settle(page, 300);
  await expect(g3Word).toHaveAttribute("data-tone", "bad");
  await expect(g3Word).not.toHaveText("Connecting...");
  backend.s.warmupLink = { kind: "connecting" };
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: fx.liveConnecting() });
  // Ready over the started set: Neon B, never started, does not hold it back.
  await backend.emit("device:warmup", fx.warmup(fx.neon.device_id, true));
  await settle(page, 300);
  await expect(page.getByRole("heading", { name: "Preparing session" })).toBeVisible();
  await expect(page.locator("[data-status-line]")).toHaveText(/^1 of 2 trackers ready/);
  await backend.emit("device:warmup", fx.warmup(fx.g3.device_id, true));
  await settle(page, 300);
  await expect(page.getByRole("heading", { name: "Trackers ready" })).toBeVisible();
  // Cancel, Start again: only the trackers this start sent.
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  await startButton(page).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  await settle(page, 600);
  expect(await warmupLabels(page)).toEqual(["Neon A", "Neon B"]);
});

test("warm-up after a failed start lists only the next start's trackers", async ({ page }) => {
  const { backend } = await open(page, { ...twoTrackers(), startSessionRefusal: "G3 lab: no gaze within 30 s: ui-review mock" });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(toast(page, /Session start failed/).first()).toBeVisible({ timeout: 5_000 });
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  // The failed start's trackers are no warm-up rows once it is over.
  const warmupIds = () =>
    page.evaluate(() => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.warmupDeviceIds());
  expect(await warmupIds()).toEqual([]);
  // G3 lab ages out of discovery; the next start sends Neon A alone.
  backend.s.devices = [backend.s.devices[0]];
  backend.s.stuckInWarmup = true;
  await settle(page, 2500);
  await startButton(page).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  await settle(page, 600);
  expect(await warmupLabels(page)).toEqual(["Neon A"]);
});

// A start that fails 30 s later must have said why while warming up. A link line's reason is on the
// device's warm-up row (bad, wrapped, never clipped), not a toast; other device lines toast by level.
test("a failing warm-up stream says why on its row, no toast", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByText("Preparing session")).toBeVisible();

  const error = "stream task panicked: boom after RTSP read timed out on 192.168.1.40:8086";
  const link: DeviceLink = { kind: "reconnecting", stream: "gaze", attempt: 2, error, gaze_flowing: false };
  backend.s.warmupLink = link;
  await backend.emit("device:live_state", { device_id: 0, state: { ...fx.liveConnecting(), link } });
  for (const attempt of [1, 2]) {
    await backend.emit("device:log", { device_id: 0, level: "WARN", message: `gaze stream ended: ${error} (attempt ${attempt})`, topic: "link" });
  }
  await backend.emit("device:log", { device_id: 0, level: "INFO", message: "hello from the tracker", topic: "general" });
  await backend.emit("device:log", { device_id: 0, level: "WARN", message: "phone battery at 12%", topic: "general" });
  const word = page.locator("[data-warmup-row]").first().locator("[data-warmup-word]");
  await expect(word).toHaveText(`connection lost: reconnecting gaze (attempt 2): ${error}`);
  await expect(word).toHaveAttribute("data-tone", "bad");
  // The bad word wraps, its full text painted: no title repeating it.
  await expect(word).not.toHaveAttribute("title");
  // What to check, the live banner's words, directly under the rows, never in the pinned footer.
  const remedy = page.locator("[data-warmup-remedy]");
  await expect(remedy).toHaveText("Check the tracker and the Wi-Fi.");
  const lastRow = (await page.locator("[data-warmup-row]").last().boundingBox())!;
  const remedyBox = (await remedy.boundingBox())!;
  expect(remedyBox.y - (lastRow.y + lastRow.height), "remedy directly under the last row").toBeLessThanOrEqual(16);
  expect(remedyBox.y, "remedy below the last row").toBeGreaterThanOrEqual(lastRow.y + lastRow.height);
  await expect(remedy.locator("xpath=ancestor::*[@data-pinned-actions]")).toHaveCount(0);
  expect(await word.evaluate((el) => el.scrollWidth <= el.clientWidth), "the reason is painted, not clipped").toBe(true);
  const name = page.locator("[data-warmup-row]").first().locator("[data-warmup-name]");
  expect(await name.evaluate((el) => el.scrollWidth <= el.clientWidth), "the wrapped reason leaves the device name whole").toBe(true);
  const toasts = floatStack(page);
  await expect(toasts.getByRole("button", { name: "phone battery at 12%" })).toHaveAttribute("data-level", "warn");
  await expect(toasts).not.toContainText("stream ended");
  await expect(toasts).not.toContainText("hello from the tracker");
  await expect(page.getByText("Preparing session")).toBeVisible();

  // Cancel with a toast still up: back to the ready screen, and Start again.
  await expect(toasts.getByRole("button", { name: "phone battery at 12%" })).toBeVisible();
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect(toasts.getByText("Session start cancelled", { exact: true })).toHaveCount(1);
  const start = page.getByRole("button", { name: /Start recording/ });
  await expect(start).toBeEnabled({ timeout: 5_000 });
  await start.click();
  await expect(page.getByText("Preparing session")).toBeVisible();

  // The remedy follows the row's red: silent keeps it, failed alone drops it, and a row still reading info drops it.
  const remedyAgain = page.locator("[data-warmup-remedy]");
  const showLink = async (l: DeviceLink) => {
    backend.s.warmupLink = l;
    await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: { ...fx.liveConnecting(), link: l } });
    await settle(page, 300);
  };
  await showLink({ kind: "silent", seconds: 6 });
  await expect(remedyAgain).toHaveText("Check the tracker and the Wi-Fi.");
  await showLink({ kind: "failed", stream: "gaze", error, gaze_flowing: false });
  await expect(word).toHaveAttribute("data-tone", "bad");
  await expect(remedyAgain).toHaveCount(0);
  await showLink({ kind: "silent", seconds: 6 });
  await backend.emit("device:warmup", { ...fx.warmup(fx.neon.device_id, false), link: true });
  await settle(page, 300);
  await expect(word).toHaveText("Waiting for video...");
  await expect(remedyAgain).toHaveCount(0);
});

// A cancelled start leaves no folder, so a Cancel that gets a folder
// back from `end_session` crossed a start that had just published. It says
// the recording was kept and names it, reloads the list, and is the only
// toast: the start's own catch says no 'cancelled' before it.
test("cancel after the recording opened names the kept recording", async ({ page }) => {
  const { backend } = await open(page, { startReplyDelayMs: 3000 }, { clock: "install" });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  // No button says the start goes on while the cancelled start unwinds.
  await page.evaluate(() => {
    const w = window as unknown as { startWords: string[] };
    w.startWords = [];
    const look = () => {
      for (const b of Array.from(document.querySelectorAll("button"))) {
        const t = b.textContent ?? "";
        if (/Starting recording|Starting broadcast|Connecting to trackers|Waiting for gaze and video/.test(t)) w.startWords.push(t.trim());
      }
    };
    new MutationObserver(look).observe(document.body, { childList: true, characterData: true, subtree: true });
  });
  // The tracker is ready at once ('Trackers ready'); the reply is in flight.
  await page.getByRole("button", { name: /Cancel/ }).click();

  const toasts = floatStack(page);
  await expect(toasts.getByText(/already started; it was stopped and kept: .*P15/)).toHaveCount(1);
  // Start stays busy until the start has unwound and the Cancel returned.
  await expect(startButton(page)).toBeEnabled({ timeout: 6_000 });
  await expect(toasts.getByText(/Session start cancelled|already started/)).toHaveCount(1);
  const end = backend.calls.findIndex((c) => c.cmd === "end_session");
  expect(end).toBeGreaterThanOrEqual(0);
  expect(backend.calls.slice(end + 1).some((c) => c.cmd === "get_recorded_sessions")).toBe(true);
  expect(await page.evaluate(() => (window as unknown as { startWords: string[] }).startWords), "no start word after Cancel").toEqual([]);
  // The kept folder stays named past a non-sticky toast's 4 s, until dismissed.
  const kept = toasts.getByRole("button", { name: /already started; it was stopped and kept/ });
  await pauseClock(page);
  await page.clock.runFor(6500);
  await expect(kept, "kept-recording toast 6 s on").toHaveCount(1);
  await kept.click();
  await expect(kept).toHaveCount(0);
});

// The card says the Cancel is under way and ignores a second one.
test("cancel shows Cancelling until the start unwinds", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("heading", { name: "Preparing session" })).toBeVisible();
  backend.held.add("end_session");
  const cancel = page.getByRole("button", { name: /Cancel/ });
  await cancel.click();
  await expect(page.getByRole("heading", { level: 1, name: "Cancelling…" })).toBeVisible();
  await expect(cancel).toHaveText("Cancelling…");
  await expect(cancel).toHaveAttribute("aria-disabled", "true");
  await expect(page.locator("[data-status-line]")).toHaveText("Cancelling…");
  // aria-disabled stays clickable: force past Playwright's enabled check.
  await cancel.click({ force: true });
  await page.keyboard.press("Escape");
  await settle(page, 300);
  backend.release("end_session");
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  expect(backend.calls.filter((c) => c.cmd === "end_session"), "one end_session for two Cancels and an Esc").toHaveLength(1);
  // Nothing published, so the cancel toast only; no resumed screen's words.
  await expect(floatStack(page).getByText("Session start cancelled", { exact: true })).toHaveCount(1);
  // One read, no retry: toHaveCount(0) would wait out a 4 s warn toast.
  expect(await floatStack(page).getByText(/window reloaded|already started|Start did not complete/).count()).toBe(0);
  await expect(stopButton(page)).toHaveCount(0);
  await expect(page.getByText("Cancelling…")).toHaveCount(0);
  await expect(page.locator("[data-status-line]")).toHaveText("");
});

// Esc alone, with no click first, cancels as Cancel does while the card has its pinned footer.
test("Esc cancels the start from warm-up", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("heading", { name: "Preparing session" })).toBeVisible();
  backend.held.add("end_session");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("heading", { level: 1, name: "Cancelling…" })).toBeVisible();
  backend.release("end_session");
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  expect(backend.calls.filter((c) => c.cmd === "end_session"), "one end_session for one Esc").toHaveLength(1);
});

// A failed Cancel still releases the card and Start once the start unwound.
test("cancel whose end_session fails releases Cancelling", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true, endSessionRejectsOnce: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("heading", { name: "Preparing session" })).toBeVisible();
  await page.getByRole("button", { name: /Cancel/ }).click();
  const failed = floatStack(page).getByRole("button", { name: /Cancel failed/ });
  await expect(failed).toHaveCount(1);
  await expect(failed).toHaveAttribute("data-level", "error");
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  await expect(page.getByText("Cancelling…")).toHaveCount(0);
  await expect(page.locator("[data-status-line]")).toHaveText("");
  // Errors are sticky: still there after a non-sticky life.
  await settle(page, 4500);
  await expect(failed).toHaveCount(1);
});

// The warm-up's polite line counts ready trackers and names a failing link by one word.
test("status line: warm-up announces ready trackers", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  const line = page.locator("[data-status-line]");
  await expect(line).toHaveText("");
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(line).toHaveText("0 of 1 tracker ready");
  // A silent link held for several ticks: one word, the text does not change.
  const silent = (seconds: number): DeviceLink => ({ kind: "silent", seconds });
  backend.s.warmupLink = silent(3);
  await backend.emit("device:live_state", { device_id: 1, state: { ...fx.liveConnecting(), link: silent(3) } });
  await expect(line).toHaveText("0 of 1 tracker ready; Neon A: lost");
  await line.evaluate((el) => {
    const w = window as unknown as { changes: number };
    w.changes = 0;
    new MutationObserver(() => w.changes++).observe(el, { childList: true, characterData: true, subtree: true });
  });
  for (const s of [4, 5, 6]) {
    backend.s.warmupLink = silent(s);
    await backend.emit("device:live_state", { device_id: 1, state: { ...fx.liveConnecting(), link: silent(s) } });
    await expect(page.locator("[data-warmup-word]")).toHaveText(new RegExp(`no data for ${s} s`));
    await settle(page, 1100);
  }
  expect(await page.evaluate(() => (window as unknown as { changes: number }).changes), "silent ticks change nothing").toBe(0);
  await expect(line).toHaveText("0 of 1 tracker ready; Neon A: lost");
  // All ready, recording.
  backend.s.warmupLink = { kind: "streaming" };
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  await backend.emit("device:warmup", fx.warmup(1, true));
  await expect(line).toHaveText("Trackers ready. Starting recording.");
  // Cancel empties it.
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  await expect(line).toHaveText("");
  // Warm-up to live: the line holds the live screen's text or nothing, never warm-up text.
  backend.s.stuckInWarmup = false;
  await startButton(page).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 10_000 });
  await settle(page, 600);
  await expect(line).not.toHaveText(/trackers? ready/i);
});

test("status line: warm-up announces ready trackers, broadcast-only", async ({ page }) => {
  const bcast = fx.broadcastOnlyProfile;
  const { backend } = await open(page, { stuckInWarmup: true, profiles: [bcast], activeProfileId: bcast.id });
  watchMock(backend);
  await page.getByRole("button", { name: /Start broadcast/ }).click();
  backend.s.warmupLink = { kind: "streaming" };
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  await backend.emit("device:warmup", fx.warmup(1, true));
  await expect(page.locator("[data-status-line]")).toHaveText("Trackers ready. Starting broadcast.");
});

// A broadcast-only profile has no session to name: the name field gives way to one notice, and pre-flight
// carries no "not recording" tile (the notice already says it).
test("start screen, broadcast-only: no session name, no recording tile, one notice", async ({ page }) => {
  const bcast = fx.broadcastOnlyProfile;
  const { backend, cap } = await open(page, { profiles: [bcast], activeProfileId: bcast.id });
  watchMock(backend);
  await expect(page.getByTestId("not-recording-start")).toContainText("GazeDeck saves nothing");
  await expect(page.locator("#session-id-input")).toHaveCount(0);
  await expect(page.locator("[data-check-passes]")).toBeVisible();
  await expect(page.locator('[data-check="recording"], [data-check="name"], [data-check="disk"], [data-check-pass="disk"]')).toHaveCount(0);
  const start = page.getByRole("button", { name: /Start broadcast/ });
  await expect(start).toBeEnabled();
  await expect(start).not.toContainText("Enter");
  // With no name field, Start takes focus, so Enter still starts; once ready it keeps it.
  await expect(start).toHaveAttribute("data-tone", "ok");
  await expect(start).toBeFocused();
  expect(await start.evaluate((el) => el.matches(":focus-visible")), "Start shows its focus ring on open").toBe(true);
  // Mode chosen by the profile: info, not warn.
  await expect(page.getByTestId("not-recording-start")).toHaveAttribute("data-tone", "info");
  // The notice and Start broadcast carry the fact; the chip names only the profile.
  await expect(page.locator("[data-profile-chip]")).not.toContainText("not recording");
  await cap.shot("03b-ready-broadcast", "Start screen, broadcast-only profile: a notice in place of the session name, Start broadcast focused, no Enter hint.", page.getByTestId("not-recording-start"), { tabs: true });
  // A later readiness reply leaves focus where the operator put it.
  await start.focus();
  await page.keyboard.press("Tab");
  await expect(start).not.toBeFocused();
  // The tracker drops (Start blocks) and comes back (Start ready): each reply re-renders Start.
  const devs = backend.s.devices;
  backend.s.devices = devs.map((d) => ({ ...d, reachable: false, unreachable_for_s: 12 }));
  await expect(start).not.toHaveAttribute("data-tone", "ok", { timeout: 5_000 });
  await settle(page, 300);
  await expect(start, "a blocking readiness reply took focus back to Start").not.toBeFocused();
  backend.s.devices = devs;
  await expect(start).toHaveAttribute("data-tone", "ok", { timeout: 5_000 });
  await settle(page, 300);
  await expect(start, "a readiness reply took focus back to Start").not.toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(start).toBeFocused();
  await page.keyboard.press("Enter");
  await expect.poll(() => backend.count("start_session")).toBe(1);
  await expect(stopButton(page)).toHaveText(/Stop broadcast/, { timeout: 20_000 });
  await settle(page, 1500);
  await expect(page.getByTestId("not-recording")).toHaveAttribute("data-tone", "info");
  await expect(page.locator("[data-profile-chip]")).not.toContainText("not recording");
  await cap.shot("11f-live-broadcast", "Live, broadcast-only profile: 'Not recording.' notice above the tracker tiles, Stop reads Stop broadcast.", page.getByTestId("not-recording"), { tabs: true });
  // Back on Start after a mouse Stop: Start holds focus with its ring.
  await stopButton(page).click();
  await expect(start).toHaveAttribute("data-tone", "ok", { timeout: 10_000 });
  await expect(start).toBeFocused();
  expect(await start.evaluate((el) => el.matches(":focus-visible")), "Start shows its focus ring after Stop").toBe(true);
  // Analyse says the profile saves nothing, never that recordings will come.
  await sessionsTab(page).click();
  const empty = page.getByTestId("study-empty");
  await expect(empty).toContainText("broadcasts gaze and saves nothing");
  await expect(empty).not.toContainText("yet");
});

// Stop shows the folder `end_session` closed, never the last polled one.
// A Stop that closes nothing never shows a saved summary with an empty folder.
test("stop with no recording open shows no folder", async ({ page }) => {
  await goLive(page, { stopFindsNoRecording: true });
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(toast(page, "No recording was open, so nothing was saved.")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await expect(page.getByTitle("Open the session folder")).toHaveCount(0);
  await expect(page.locator("[data-saved-quality]")).toHaveCount(0);
  await expect(page.locator("[data-saved-well][data-tone=ok]")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Start recording/ })).toBeVisible();
});

/** Records from now on whether a Stop button is ever in the DOM, however briefly. */
async function watchStop(page: Page) {
  await page.evaluate(() => {
    const w = window as unknown as { stopSeen: boolean };
    w.stopSeen = false;
    const look = () => {
      if (Array.from(document.querySelectorAll("button")).some((b) => /Stop (recording|broadcast)/.test(b.textContent ?? ""))) w.stopSeen = true;
    };
    new MutationObserver(look).observe(document.body, { childList: true, characterData: true, subtree: true });
  });
}
const stopSeen = (page: Page) => page.evaluate(() => (window as unknown as { stopSeen: boolean }).stopSeen);

/** Start, Cancel, the Cancel's close held; then the start publishes and replies: it throws back to the start screen and a
 *  status poll reads the recording still open before the close is released. */
async function cancelCrossingPublish(page: Page) {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("heading", { name: "Preparing session" })).toBeVisible();
  await watchStop(page);
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect.poll(() => backend.count("end_session")).toBe(1);
  backend.publishStart();
  // The reply landed: the start threw back to the start screen, its button busy ('Cancelling…') under the held close.
  await expect(page.locator("#session-id-input")).toBeVisible({ timeout: 6_000 });
  await expect(startButton(page)).toHaveCount(0);
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status"), { timeout: 4_000 }).toBeGreaterThanOrEqual(polls + 2);
  expect(backend.recordingOpen, "the held close has not closed it").toBe(true);
  return backend;
}

// The resume after a failed Start reads status sent after the Cancel's close, never one from before it.
test("cancel crossing a publish with a slow end_session never shows live", async ({ page }) => {
  const backend = await cancelCrossingPublish(page);
  backend.release("end_session");
  const toasts = floatStack(page);
  await expect(toasts.getByText(/already started; it was stopped and kept: .*P15/)).toHaveCount(1);
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status"), { timeout: 4_000 }).toBeGreaterThanOrEqual(polls + 2);
  expect(await stopSeen(page), "never a live screen").toBe(false);
  expect(await toasts.getByText(/window reloaded|Start did not complete|Session start cancelled/).count()).toBe(0);
  await expect(startButton(page)).toBeVisible();
});

// A failed fresh read leaves the poll's reply from the hold applied; no resume on it.
test("cancel crossing a publish whose fresh status read fails stays on start screen", async ({ page }) => {
  const backend = await cancelCrossingPublish(page);
  backend.statusReadsFail = true;
  backend.release("end_session");
  const toasts = floatStack(page);
  await expect(toasts.getByText(/already started; it was stopped and kept: .*P15/)).toHaveCount(1);
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  expect(await stopSeen(page), "no resume on a reply from before the close").toBe(false);
  backend.statusReadsFail = false;
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status"), { timeout: 4_000 }).toBeGreaterThanOrEqual(polls + 2);
  expect(await stopSeen(page), "the next poll repaints idle").toBe(false);
  await expect(page.getByRole("heading", { name: "Recording" })).toHaveCount(0);
  expect(await toasts.getByText(/window reloaded|Start did not complete/).count()).toBe(0);
  await expect(startButton(page)).toBeVisible();
});

// A Cancel whose close failed still ends the recording (as `stop_recording`); the start
// screen names the kept folder with its footer error, never a live screen over stopped devices.
test("cancel crossing a publish whose end_session fails names the kept folder", async ({ page }) => {
  const { backend } = await open(page, { startReplyDelayMs: 3000, endSessionRejectsOnce: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await watchStop(page);
  await startButton(page).click();
  await page.getByRole("button", { name: /Cancel/ }).click();
  const kept = toast(page, /did not close cleanly/);
  await expect(kept).toHaveCount(1, { timeout: 8_000 });
  await expect(kept).toHaveAttribute("data-level", "error");
  await expect(kept).toContainText("footer.json could not be written");
  await expect(kept).toContainText(/Its folder is kept: .*P15/);
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  expect(backend.recordingOpen, "the failed close ended it").toBe(false);
  expect(backend.s.devices.every((d) => !d.active), "every device stopped").toBe(true);
  expect(await stopSeen(page), "never a live screen").toBe(false);
  expect(await toast(page, /window reloaded|Start did not complete|nothing was saved/).count()).toBe(0);
  expect(backend.count("end_session")).toBe(1);
});

const chip = (page: Page) => page.locator("[data-profile-chip]");
const LOCK_REASON = "The profile cannot change while a session runs.";

// A failed status read right after the start must not open the chip over the live screen; Stop frees it.
test("start whose first live status read fails keeps the profile chip locked", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  backend.held.add("start_session");
  await startButton(page).click();
  await expect.poll(() => backend.count("start_session")).toBe(1);
  // The mock answers unlocked while start_session is held: a reply asked before the app began starting.
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status"), { timeout: 4_000 }).toBeGreaterThanOrEqual(polls + 2);
  await expect(chip(page), "locked after an unlocked mid-start reply").toHaveAttribute("aria-disabled", "true");
  backend.statusReadsFail = true;
  backend.release("start_session");
  await expect(stopButton(page)).toBeVisible({ timeout: 10_000 });
  // >= 1.5 s with every read failing: locked throughout.
  for (let i = 0; i < 6; i++) {
    await expect(chip(page)).toHaveAttribute("aria-disabled", "true");
    await expect(chip(page)).toHaveAccessibleDescription(LOCK_REASON);
    await settle(page, 300);
  }
  await chip(page).click({ force: true });
  await expect(page.getByRole("dialog")).toHaveCount(0);
  // Stop with reads still failing; they recover once end_session answered.
  backend.held.add("end_session");
  await stopButton(page).click();
  await expect.poll(() => backend.count("end_session")).toBe(1);
  await expect(chip(page)).toHaveAttribute("aria-disabled", "true");
  backend.release("end_session");
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  backend.statusReadsFail = false;
  await expect(chip(page)).not.toHaveAttribute("aria-disabled", "true", { timeout: 5_000 });
});

// A locked poll mid-start hands the lock to the app's answer; a Cancel then never opens the chip before the close.
test("cancel after a locked poll keeps the profile chip locked until the close", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("heading", { name: "Preparing session" })).toBeVisible();
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status"), { timeout: 4_000 }).toBeGreaterThanOrEqual(polls + 2);
  await expect(chip(page)).toHaveAttribute("aria-disabled", "true");
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect.poll(() => backend.count("end_session")).toBe(1);
  await settle(page, 1500);
  await expect(chip(page), "locked while the close is held").toHaveAttribute("aria-disabled", "true");
  backend.release("end_session");
  await expect(chip(page)).not.toHaveAttribute("aria-disabled", "true", { timeout: 10_000 });
});

// A failed stream does not recover on its own: its row reads lost, no "what to check" line (the live banner agrees).
test("a failed warm-up link shows no remedy line", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  const link: DeviceLink = { kind: "failed", stream: "gaze", error: "device refused the stream", gaze_flowing: false };
  backend.s.warmupLink = link;
  await backend.emit("device:live_state", { device_id: 0, state: { ...fx.liveConnecting(), link } });
  const word = page.locator("[data-warmup-row]").first().locator("[data-warmup-word]");
  await expect(word).toHaveText("connection lost: gaze failed: device refused the stream");
  await expect(word).toHaveAttribute("data-tone", "bad");
  await expect(page.locator("[data-warmup-remedy]")).toHaveCount(0);
});
