// A control blocked by a state the operator must learn stays reachable by Tab, does nothing, and carries its
// reason as its accessible description; once the state ends one click acts.
import { test, expect, open, goLive, watchMock, openSessions, recordFromSessions, sessionsTab, runDone, startEpisode, liveTile, dialog } from "./gui";
import { paints, paintOne, contrast, composite } from "./paint";
import type { DeviceLink } from "../../app/lib/types";
import type { Locator, Page } from "@playwright/test";
import type { MockBackend } from "../backend";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { twoTrackers } from "../fixtures";

const LOCK = "Waits until the session stops: it would slow live tracking.";
const IN_FLIGHT = "Another validation action is still running. Validate once it has finished.";

const cursor = (loc: Locator) => loc.evaluate((e) => getComputedStyle(e).cursor);
/** `scale` too: Tailwind 4 scales through it, not `transform`. */
const pressLook = (loc: Locator) =>
  loc.evaluate((e) => {
    const cs = getComputedStyle(e);
    // `none` and `1` paint alike.
    const scale = cs.scale === "none" ? "1" : cs.scale.replace(/^1 1$/, "1");
    return { transform: cs.transform, scale, bg: cs.backgroundColor };
  });

/** Reachable by Tab, inert to Enter, Space and a click, described by `reason`. `cmd`: the call it would send. */
async function expectBlocked(page: Page, backend: MockBackend, loc: Locator, reason: string | RegExp, cmd: string | null, what: string) {
  await loc.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(loc, `${what}: a Tab stop`).toBeFocused();
  await expect(loc, what).toBeDisabled();
  await expect(loc, what).toHaveAccessibleDescription(reason);
  expect(await cursor(loc), `${what}: cursor`).toBe("not-allowed");
  const calls = cmd ? backend.count(cmd) : 0;
  const dialogs = await dialog(page).count();
  let chosen = 0;
  const onChooser = () => chosen++;
  page.on("filechooser", onChooser);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Space");
  await loc.click({ force: true });
  await settle(page, 300);
  page.off("filechooser", onChooser);
  if (cmd) expect(backend.count(cmd), `${what}: no ${cmd}`).toBe(calls);
  expect(await dialog(page).count(), `${what}: no dialog`).toBe(dialogs);
  expect(chosen, `${what}: no file picker`).toBe(0);
}

/** Enabled again, normal cursor. */
async function expectFree(loc: Locator, what: string) {
  await expect(loc, what).toBeEnabled({ timeout: 10_000 });
  expect(await cursor(loc), `${what}: cursor`).not.toBe("not-allowed");
}

/** Blocked look holds under the pointer: no hover darkening, no press scale. */
async function expectNoFeedback(page: Page, loc: Locator, what: string) {
  await page.mouse.move(0, 0);
  const rest = await pressLook(loc);
  const box = (await loc.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await settle(page, 100);
  expect(await pressLook(loc), `${what}: hover`).toEqual(rest);
  await page.mouse.down();
  expect(await pressLook(loc), `${what}: held down`).toEqual(rest);
  await page.mouse.up();
  await page.mouse.move(0, 0);
}

/** What a blocked control paints: fill, border, shadow, transform and the colour of each visible text inside. */
const blockedLook = (loc: Locator) =>
  loc.evaluate((e) => {
    const cs = getComputedStyle(e);
    const texts = [e, ...Array.from(e.querySelectorAll("*"))].filter(
      (n) => n.getClientRects().length > 0 && Array.from(n.childNodes).some((c) => c.nodeType === Node.TEXT_NODE && (c.textContent ?? "").trim()),
    );
    return {
      bg: cs.backgroundColor,
      border: cs.borderTopColor,
      shadow: cs.boxShadow,
      transform: cs.transform,
      scale: cs.scale === "none" ? "1" : cs.scale.replace(/^1 1$/, "1"),
      opacity: cs.opacity,
      text: [...new Set(texts.map((n) => getComputedStyle(n).color))],
    };
  });
type Look = Awaited<ReturnType<typeof blockedLook>>;

/** The blocked look at rest, under the pointer and held down (all equal), each text at 4.5:1 or more. */
async function readBlockedLook(page: Page, loc: Locator, what: string): Promise<Look> {
  await expect(loc, what).toBeDisabled();
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await page.mouse.move(0, 0);
  await settle(page, 250);
  const rest = await blockedLook(loc);
  const box = (await loc.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await settle(page, 250);
  expect(await blockedLook(loc), `${what}: hover`).toEqual(rest);
  await page.mouse.down();
  await settle(page, 100);
  expect(await blockedLook(loc), `${what}: held down`).toEqual(rest);
  await page.mouse.up();
  await page.mouse.move(0, 0);
  for (const p of [await paintOne(loc), ...(await paints(loc.locator("*")))].filter((p) => p?.text)) {
    expect(contrast(p.fg, composite(p.bg, p.under)), `${what}: "${p.text}" contrast`).toBeGreaterThanOrEqual(4.5);
  }
  return rest;
}

const chip = (page: Page) => page.locator("[data-profile-chip]");
const panelStart = (page: Page) => page.locator("aside").getByRole("button", { name: /^Start validation/ });
const tileAction = (page: Page, label: string) => page.getByRole("button", { name: `Validate ${label}`, exact: true });

// Every blocked control reads alike (one fill, label, border; no shadow) and readable, children included.
test("blocked controls share one readable look", async ({ page }) => {
  const { backend } = await open(page, { ...twoTrackers(), recordings: [...fx.recordings(fx.profileReading, 2), ...fx.orphanRecordings()] });
  watchMock(backend);
  const looks: [string, Look][] = [];
  const read = async (loc: Locator, what: string) => looks.push([what, await readBlockedLook(page, loc, what)]);
  const name = page.locator("#session-id-input");
  await name.fill("");
  await settle(page);
  await read(page.getByRole("button", { name: /Start recording/ }), "page Start, offline");
  await name.fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);
  await read(chip(page), "profile chip");
  await startEpisode(page);
  await read(page.locator("[data-finish]"), "Complete in its gate");
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  backend.held.add("validation_complete");
  await page.locator("[data-finish]").click();
  await expect.poll(() => backend.count("validation_complete")).toBe(1);
  await read(tileAction(page, "G3 lab"), "tile action");
  await liveTile(page, "G3 lab").click();
  await read(panelStart(page), "panel start");
  backend.release("validation_complete");

  await read(sessionsTab(page), "Analyse, session running");
  // Reports computing after Stop: the export waits in the blocked look too.
  backend.s.computeDelayMs = 40_000;
  // The profile's reports went stale meanwhile (new thresholds), so the run after Stop has work.
  const mock = backend as unknown as { thresholdsChanged: Set<string>; computedFixations: Set<string> };
  mock.thresholdsChanged.add(fx.profileReading.id);
  mock.computedFixations.clear();
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(sessionsTab(page)).not.toHaveAttribute("aria-disabled", "true", { timeout: 20_000 });
  await sessionsTab(page).click();
  await page.getByRole("checkbox", { name: "Select all recordings" }).check();
  await read(page.locator("[data-export-button]"), "Export, reports computing");
  backend.s.computeDelayMs = 0;
  // Page Start while busy: a cancelled start whose `end_session` is still out returns to ready before Start frees.
  await page.locator('[data-mode="record"]').click();
  await page.getByRole("button", { name: /Start New Session/ }).click();
  await name.fill("P16");
  await settle(page);
  backend.held.add("start_session");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Cancel/ }).click();
  backend.s.startSessionRefusal = "cancelled";
  backend.release("start_session");
  // The unwinding start reads Cancelling, never that it starts.
  // The warm-up card (its Cancel also pinned, also 'Cancelling…') fades out over the start card first.
  await expect(page.locator("[data-warmup-row]")).toHaveCount(0);
  const busy = page.locator("[data-pinned-actions]").getByRole("button", { name: "Cancelling…" });
  await expect(page.getByRole("button", { name: /Starting recording|Connecting to trackers|Waiting for gaze/ })).toHaveCount(0);
  await expect(busy).toBeVisible();
  await read(busy, "page Start, session busy");
  backend.release("end_session");
  await expect(page.getByRole("button", { name: /Start recording/ })).toBeVisible({ timeout: 5_000 });

  const [first, look] = looks[0];
  for (const [what, l] of looks) {
    expect({ ...l, text: [...new Set(l.text)] }, `${what} vs ${first}`).toEqual({ ...look, text: [look.text[0]] });
  }
});

test.describe("blocked controls: reachable, inert, reason as description", () => {
  test("start and live screen", async ({ page }) => {
    const { backend } = await open(page, twoTrackers());
    watchMock(backend);
    // Page Start, blocked by an empty name.
    const name = page.locator("#session-id-input");
    await name.fill("");
    await settle(page);
    const start = page.getByRole("button", { name: /Start recording/ });
    await expectBlocked(page, backend, start, "Cannot start: enter a session name", "start_session", "page Start");
    await name.fill("P15");
    await expectFree(start, "page Start");
    await start.click();
    await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
    await settle(page, 1500);
    expect(backend.count("start_session")).toBe(1);

    // Profile chip during the session.
    await expectBlocked(page, backend, chip(page), "The profile cannot change while a session runs.", null, "profile chip");

    // Complete while the points step gates it.
    await startEpisode(page);
    const complete = page.locator("[data-finish]");
    await expectBlocked(page, backend, complete, /The nodding step starts when every point is ticked/, "validation_complete", "Complete in gate");
    const now = await page.evaluate(() => Date.now());
    await page.clock.setFixedTime(new Date(now + 25_000));
    backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
    await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
    await expectFree(complete, "Complete after gate");
    backend.held.add("validation_complete");
    await complete.click();
    await expect.poll(() => backend.count("validation_complete")).toBe(1);

    // Tile action while that Complete is in flight.
    const action = tileAction(page, "G3 lab");
    await expectBlocked(page, backend, action, IN_FLIGHT, "validation_start", "tile action");
    await expectNoFeedback(page, action, "tile action");
    backend.release("validation_complete");
    await expectFree(action, "tile action");
    await action.click();
    await settle(page, 300);
    expect(backend.calls.filter((c) => c.cmd === "validation_start").map((c) => c.args.deviceId)).toEqual([fx.neon.device_id, fx.g3.device_id]);
    await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
    await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
    await settle(page, 300);

    // Panel start while Stop is in flight.
    backend.held.add("end_session");
    await page.getByRole("button", { name: /Stop recording/ }).click();
    await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
    await expectBlocked(page, backend, panelStart(page), "The session is stopping. Validation cannot start now.", "validation_start", "panel start");
    await expectNoFeedback(page, panelStart(page), "panel start");
    backend.release("end_session");
    await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });

    // The chip opens the manager once the session ended.
    await page.keyboard.press("Escape");
    await settle(page, 300);
    await expectFree(chip(page), "profile chip");
    await chip(page).click();
    await expect(dialog(page)).toBeVisible();
  });

  // The panel start blocked by an action in flight and by a lost link, then free: one click starts.
  test("panel start: action in flight and lost link", async ({ page }) => {
    const { backend } = await goLive(page, twoTrackers());
    const start = panelStart(page);
    await startEpisode(page);
    const now = await page.evaluate(() => Date.now());
    await page.clock.setFixedTime(new Date(now + 25_000));
    backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
    await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
    backend.held.add("validation_complete");
    await page.locator("[data-finish]").click();
    await expect.poll(() => backend.count("validation_complete")).toBe(1);
    await liveTile(page, "G3 lab").click();
    await expectBlocked(page, backend, start, IN_FLIGHT, "validation_start", "panel start, action in flight");
    backend.release("validation_complete");
    await expectFree(start, "panel start after the action");
    let n = backend.count("validation_start");
    await start.click();
    await expect.poll(() => backend.count("validation_start")).toBe(n + 1);
    await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
    await settle(page, 300);

    const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
    const streaming = backend.s.live;
    backend.s.live = (id) => (id === fx.g3.device_id ? { ...streaming(id), link: lost } : streaming(id));
    await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: backend.s.live(fx.g3.device_id) });
    await expectBlocked(page, backend, start, "This tracker's connection is lost. Start validation once it is back.", "validation_start", "panel start, link lost");
    backend.s.live = streaming;
    await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: streaming(fx.g3.device_id) });
    await expectFree(start, "panel start, link back");
    n = backend.count("validation_start");
    await start.click();
    await expect.poll(() => backend.count("validation_start")).toBe(n + 1);
  });

  test("sessions screen", async ({ page }) => {
    const { backend } = await openSessions(page, { recordings: [...fx.recordings(fx.profileReading, 2), ...fx.orphanRecordings()] });
    await recordFromSessions(page);
    // During a session the analysis does not open; the study cannot change.
    await expectBlocked(page, backend, sessionsTab(page), LOCK, null, "Analyse");
    await expect(page.getByRole("button", { name: /Stop recording/ }), "Analyse left the live screen in place").toBeVisible();
    await expectBlocked(page, backend, chip(page), "The profile cannot change while a session runs.", null, "profile chip, live");

    await page.getByRole("button", { name: /Stop recording/ }).click();
    await expect(sessionsTab(page)).not.toHaveAttribute("aria-disabled", "true", { timeout: 20_000 });
    await sessionsTab(page).click();
    const restore = page.getByTestId("orphan-line").filter({ hasText: "Reading, lab 2" }).getByRole("button", { name: "Restore profile" });

    // Reports compute on their own after Stop; the exports wait for them.
    await runDone(page);
    await page.getByRole("checkbox", { name: "Select all recordings" }).check();
    const study = page.locator('[data-export-button="gazeplotter"]');
    await expectFree(study, "Export for GazePlotter");
    await study.click();
    await expect.poll(() => backend.count("export_study_for_gazeplotter")).toBe(1);
    await page.locator('[data-export="gazemapper"]').click();
    const exportBtn = page.locator('[data-export-button="gazemapper"]');
    await expectFree(exportBtn, "Export for gazeMapper");
    await exportBtn.click();
    await expect.poll(() => backend.count("export_recordings_for_gazemapper")).toBeGreaterThan(0);
    await expect(page.getByTestId("gazemapper-result")).toBeVisible({ timeout: 10_000 });
    await expectFree(restore, "Restore profile");
    await restore.click();
    await expect.poll(() => backend.count("restore_profile_from_recording")).toBe(1);
  });
});
