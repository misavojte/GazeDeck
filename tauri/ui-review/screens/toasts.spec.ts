import { test, expect, watchMock, open, toast, floatStack, goLive, sessionsTab, startButton, caption, rings, startEpisode, completeEpisode, showEpisode, toastLine, toastRows, pushToast, clearToasts, expectReached, pauseClock, holdToasts, liveTile } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { domPath, settle, tabWalk, withMotion } from "../capture";
import * as fx from "../fixtures";
import { SHORT_STEP } from "../fixtures";
import type { DeviceLiveState, SurfaceLiveState } from "../../app/lib/types";
import { paintOne, contrast, composite } from "./paint";
import type { GazedeckTestHook } from "../../app/lib/shell/test-hook";
import type { Mode } from "../../app/lib/shell/screen";
import { meets, overlayGrid, SLOTTED, H3_SIZES, expectSlotsApart, expectToastsOffLive, expectRingsOnTop, within, expectInView } from "./geometry";

const floated = (page: Page, re: string | RegExp) => page.locator("[data-toast-float] [data-toast]").filter({ hasText: re });

const toastPlace = (page: Page) => page.evaluate(() => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.toastPlace());

function threeSurfaceProfile() {
  const [monitor, paper] = fx.profileReading.surfaces;
  const card = { ...paper, name: "Card", tag_layouts: { "7": paper.tag_layouts["4"], "8": paper.tag_layouts["5"], "9": paper.tag_layouts["6"] } };
  return { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000003", name: "Three surfaces", surfaces: [monitor, paper, card] };
}

/** Link lost, the monitor's pose refused on residual, gaze on the third surface, its pose from forward blur (longest badge). */
function liveEveryNotice(): DeviceLiveState {
  const d = fx.liveDegraded();
  const ok = fx.liveStreaming().surfaces[0];
  return { ...d, surfaces: [d.surfaces[0], d.surfaces[1], { ...ok, pose_valid: true, pose_forward_blur: true }], gaze_surface: 2, gaze_norm: [0.5, 0.5], gaze_mm: [148, 105] };
}

/** Streaming, the last validation target moved to frame point `at`. */
function liveTargetAt(at: [number, number]): DeviceLiveState {
  const s = fx.liveStreaming();
  const m = s.surfaces[0];
  const targets = [...m.surface_overlay!.targets];
  targets[targets.length - 1] = at;
  return { ...s, surfaces: [{ ...m, surface_overlay: { ...m.surface_overlay!, targets } }, s.surfaces[1]] };
}

test("live overlays never overlap: every notice at once", async ({ page }) => {
  const p3 = threeSurfaceProfile();
  const { backend } = await goLive(page, {
    profiles: [p3],
    activeProfileId: p3.id,
    validationResult: { verdict: "points_step_short", warnings: [SHORT_STEP] },
  });
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  backend.s.live = () => liveEveryNotice();
  await backend.emit("device:live_state", { device_id: 1, state: liveEveryNotice() });
  await settle(page, 600);
  await expect(page.getByTestId("pose-caption")).toHaveText("pose: forward blur");
  for (const size of H3_SIZES) {
    await page.setViewportSize(size);
    await settle(page, 250);
    await expectSlotsApart(page, `every notice ${size.width}x${size.height}`, SLOTTED.map(([n]) => n));
  }

  // Second setup: the surface posed, a ring moved under the REC pill.
  for (const size of H3_SIZES) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const [c, pill] = [(await overlayGrid(page).boundingBox())!, (await page.locator("[data-rec-overlay]").boundingBox())!];
    // Canvas to frame: the video is letterboxed (contain, centred).
    const scale = Math.min(c.width / fx.FRAME_W, c.height / fx.FRAME_H);
    const ox = (c.width - fx.FRAME_W * scale) / 2;
    const oy = (c.height - fx.FRAME_H * scale) / 2;
    const at: [number, number] = [(pill.x + pill.width / 2 - c.x - ox) / scale, (pill.y + pill.height / 2 - c.y - oy) / scale];
    backend.s.live = () => liveTargetAt(at);
    await backend.emit("device:live_state", { device_id: 1, state: liveTargetAt(at) });
    await settle(page, 400);
    const where = `ring under the pill ${size.width}x${size.height}`;
    await expect(caption(page), where).toBeVisible();
    const last = (await rings(page).last().boundingBox())!;
    expect(meets(last, pill), `${where}: the moved ring is under the pill`).toBe(true);
    await expectRingsOnTop(page, where);
    await expectSlotsApart(page, where);
  }
});

test("live toasts go to the top bar line, nothing moves", async ({ page }) => {
  await goLive(page);
  await startEpisode(page);
  // The 4 s life runs on the real clock: a loaded host would empty the line before it is measured.
  await holdToasts(page, true);
  const controls: [string, Locator][] = [
    ["Stop recording", page.getByRole("button", { name: /Stop recording/ })],
    ["first device tile", page.locator("aside [data-device-tile]").first()],
    ["Complete", page.getByRole("button", { name: /^(Complete|Finish early)/ })],
    ["Cancel", page.getByRole("button", { name: "Cancel", exact: true })],
  ];
  for (const size of H3_SIZES) {
    await page.setViewportSize(size);
    await settle(page, 250);
    await clearToasts(page);
    await settle(page, 150);
    const at = `${size.width}x${size.height}`;
    const bar = (await page.getByRole("banner").boundingBox())!.height;
    const before = await Promise.all(controls.map(async ([, l]) => (await l.boundingBox())!));
    const pushes: ["info" | "warn", string, boolean][] = [
      ["info", "Neon A: validation started (5 targets)", false],
      ["warn", "Neon A: phone battery at 12%; charge it before the next participant", false],
      ["warn", "Neon A: detection keeping 18 of 30 fps", false],
      ["info", "Neon A: timing measured after 4 s of nodding", false],
      ["warn", "Sticky: the fixation batch refused two recordings", true],
      // Two lines tall: the line must still fit its box and the bar.
      ["info", `Neon A: ${"the scene stream reconnects after a read timeout and the recording keeps running ".repeat(2)}end`, true],
    ];
    for (const [i, [level, message, sticky]] of pushes.entries()) {
      await pushToast(page, level, message, sticky);
      await settle(page, 150);
      await expectToastsOffLive(page, `${at} after toast ${i + 1}`);
      await expect(toastLine(page)).toHaveCount(1);
      await expect(toastLine(page).locator("[data-toast-text]")).toHaveText(message);
      await expect(toastLine(page)).toHaveAttribute("data-level", level);
      await expect(toastLine(page)).toHaveAttribute("data-tone", level === "warn" ? "warn" : "neutral");
      if (i === 0) await expect(toastLine(page).locator("[data-toast-more]")).toHaveCount(0);
      else await expect(toastLine(page).locator("[data-toast-more]")).toContainText(`+${i} more`);
      expect((await page.getByRole("banner").boundingBox())!.height, `${at}: the top bar height`).toBe(bar);
      expect(within((await toastLine(page).boundingBox())!, (await page.getByRole("banner").boundingBox())!), `${at}: the line inside the bar after toast ${i + 1}`).toBe(true);
      expect(await toastLine(page).evaluate((el) => el.scrollHeight - el.clientHeight), `${at}: the line fits its box after toast ${i + 1}`).toBeLessThanOrEqual(0);
    }
    expect((await toastLine(page).locator("[data-toast-text]").boundingBox())!.height, `${at}: the last toast takes two lines`).toBeGreaterThan(20);
    await expect(page.locator("[data-toast-float]")).toHaveCount(0);
    // The worst hidden level rides on "+N more".
    await expect(toastLine(page).locator("[data-toast-more]")).toHaveText("+5 more · 3 warnings");
    await expect(toastLine(page).locator("[data-toast-more]")).toHaveAttribute("data-tone", "warn");
    const after = await Promise.all(controls.map(async ([, l]) => (await l.boundingBox())!));
    for (const [i, [name]] of controls.entries()) {
      expect(Math.abs(after[i].x - before[i].x), `${at}: ${name} x`).toBeLessThanOrEqual(1);
      expect(Math.abs(after[i].y - before[i].y), `${at}: ${name} y`).toBeLessThanOrEqual(1);
    }
  }
});

test("live toast line lists and dismisses", async ({ page }) => {
  // Waits out real toast timeouts (4 s, 6 s) on top of a session start.
  test.setTimeout(240_000);
  await page.setViewportSize({ width: 1024, height: 700 });
  await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  await clearToasts(page);
  const long = `Neon A: ${"the scene stream reconnects after a read timeout and the recording keeps running ".repeat(2)}end`;
  const messages = Array.from({ length: 7 }, (_, i) => `Message ${i + 1}: ${i % 2 ? "warn" : "info"} toast`).concat([long]);
  for (const [i, m] of messages.entries()) await pushToast(page, i % 2 ? "warn" : "info", m, true);
  await settle(page, 200);
  // The newest, at most two lines tall, its full text in the title.
  const text = toastLine(page).locator("[data-toast-text]");
  expect((await text.boundingBox())!.height, "two lines at most").toBeLessThanOrEqual(28.5);
  // The line button itself does not overflow, and sits inside the 44 px bar.
  expect(await toastLine(page).evaluate((el) => el.scrollHeight - el.clientHeight), "the line fits its box").toBeLessThanOrEqual(0);
  expect(within((await toastLine(page).boundingBox())!, (await page.getByRole("banner").boundingBox())!), "the line inside the bar").toBe(true);
  await expect(toastLine(page)).toHaveAttribute("title", long);
  await expect(toastLine(page).locator("[data-toast-more]")).toBeVisible();

  // The list: all eight, newest first.
  await toastLine(page).click();
  await expect(toastRows(page)).toHaveCount(8);
  const texts = async () => (await toastRows(page).allTextContents()).map((s) => s.trim());
  expect(await texts()).toEqual([...messages].reverse());
  // A toast arriving while the list is open moves no row.
  const third = (await toastRows(page).nth(2).boundingBox())!;
  await pushToast(page, "warn", "Arrived while open", true);
  await settle(page, 150);
  expect((await toastRows(page).nth(2).boundingBox())!.y).toBe(third.y);
  await toastRows(page).nth(2).click();
  await expect(toastRows(page)).toHaveCount(7);
  expect(await texts()).toEqual([...messages].reverse().filter((_, i) => i !== 2));
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);
  await expect(toastLine(page)).toBeFocused();
  await toastLine(page).click();
  await expect(page.locator("[data-toast-list]")).toHaveCount(1);
  const c = (await overlayGrid(page).boundingBox())!;
  // Outside: the canvas's left edge (the list hangs from the bar's right).
  await page.mouse.click(c.x + 20, c.y + c.height / 2);
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);

  // Expiry pauses while the list is open.
  await pushToast(page, "info", "Short-lived");
  await toastLine(page).click();
  await page.waitForTimeout(4500);
  await expect(toastRows(page).filter({ hasText: "Short-lived" })).toHaveCount(1);
  await page.keyboard.press("Escape");
  // Escape leaves keyboard focus on the line and the pointer rests on it:
  // both hold expiry too; off both, it runs out.
  await page.mouse.move(c.x + 20, c.y + c.height / 2);
  await page.keyboard.press("Shift+Tab");
  await expect(toast(page, "Short-lived")).toHaveCount(0, { timeout: 6_000 });

  // Closed list: the aside works as before.
  const g3 = page.locator("aside [data-device-tile]").nth(1);
  const neon = page.locator("aside [data-device-tile]").first();
  await g3.click();
  await expect(g3).toHaveAttribute("aria-pressed", "true");
  await neon.click();
  await expect(neon).toHaveAttribute("aria-pressed", "true");
  const stop = page.getByRole("button", { name: /Stop recording/ });
  await expectInView(page, stop, "Stop recording under eight toasts");
  await stop.click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
});

test("toasts float top-right off the live screen", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  const vp = page.viewportSize()!;
  const expectTopRight = async (re: string, where: string) => {
    const t = floated(page, re);
    await expect(t, where).toHaveCount(1);
    const b = (await t.boundingBox())!;
    expect(vp.width - (b.x + b.width), `${where}: at the right edge`).toBeLessThanOrEqual(32);
    expect(b.y, `${where}: at the top`).toBeLessThanOrEqual(120);
    await t.click();
    await expect(t, `${where}: a click dismisses it`).toHaveCount(0);
  };
  await pushToast(page, "info", "On the start screen");
  await expectTopRight("On the start screen", "start screen");
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  await pushToast(page, "warn", "During warm-up");
  await expectTopRight("During warm-up", "warm-up");
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expectTopRight("Session start cancelled", "cancel path");
  await sessionsTab(page).click();
  await settle(page, 400);
  await pushToast(page, "info", "On Sessions");
  await expectTopRight("On Sessions", "Sessions");
  await expect(page.locator("[data-toast-line]")).toHaveCount(0);
});

test("a link-loss line has its home in banner and row, no toast", async ({ page }) => {
  const { backend } = await goLive(page);
  backend.s.live = () => fx.liveDegraded();
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveDegraded() });
  await backend.emit("device:log", { device_id: 1, level: "WARN", message: "video stream ended: RTSP read timed out (attempt 2)", topic: "link" });
  const reason = "reconnecting video (attempt 2): RTSP read timed out";
  await expect(page.getByTestId("link-lost-banner")).toContainText(`Neon A: ${reason}`);
  const row = liveTile(page, "Neon A").locator("[data-link-word]");
  await expect(row).toHaveAttribute("title", `connection lost: ${reason}`);
  await expect(row.locator("[data-link-word-text]")).toHaveText("connection lost");
  await expect(row).toHaveAttribute("data-tone", "bad");
  await settle(page, 600);
  // One-shot count: a retrying toHaveCount(0) passes once a 4 s WARN toast expires. Live shows the toast as a line, not a tile.
  expect(await page.getByText(/stream ended/).count()).toBe(0);
});

test("a fatal link failure has its home in banner and row, no toast", async ({ page }) => {
  const { backend } = await goLive(page);
  const failed = fx.liveStreaming({ kind: "failed", stream: "video", error: "no H.264 decoder", gaze_flowing: false });
  backend.s.live = () => failed;
  await backend.emit("device:live_state", { device_id: 1, state: failed });
  await backend.emit("device:log", { device_id: 1, level: "ERROR", message: "video stream failed: no H.264 decoder; not retrying (fatal)", topic: "link" });
  const banner = page.getByTestId("link-lost-banner");
  const row = liveTile(page, "Neon A").locator("[data-link-word]");
  for (const wait of [0, 1500]) {
    await settle(page, wait);
    await expect(banner).toContainText("Neon A: video failed: no H.264 decoder");
    await expect(banner).not.toContainText("resumes when data returns");
    await expect(row).toHaveAttribute("title", "connection lost: video failed: no H.264 decoder");
    await expect(row.locator("[data-link-word-text]")).toHaveText("connection lost");
    await expect(row).toHaveAttribute("data-tone", "bad");
    await expect(page.getByText(/not retrying/)).toHaveCount(0);
  }
});

test("one device:log is one toast", async ({ page }) => {
  // The shell registers the one listener: one WARN, one toast, on the
  // start screen and again after a screen change.
  const { backend } = await open(page);
  watchMock(backend);
  await backend.emit("device:log", { device_id: 1, level: "WARN", message: "probe on start", topic: "general" });
  await expect(toast(page, "probe on start")).toHaveCount(1);
  await settle(page, 300);
  await expect(toast(page, "probe on start")).toHaveCount(1);
  await startButton(page).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await backend.emit("device:log", { device_id: 1, level: "WARN", message: "probe on live", topic: "general" });
  await expect(toast(page, "probe on live")).toHaveCount(1);
  await settle(page, 300);
  await expect(toast(page, "probe on live")).toHaveCount(1);
});

test("one always-mounted status region announces every toast across screens", async ({ page }) => {
  // Waits out real toast timeouts (4 s, 6 s) on top of a session start.
  test.setTimeout(240_000);
  const announcer = page.locator("[data-toast-announcer]");
  const said = (re: string) => announcer.locator("p").filter({ hasText: re });
  const { backend } = await open(page);
  watchMock(backend);
  await expect(announcer).toHaveCount(1);
  await expect(announcer).toHaveAttribute("role", "status");
  await expect(announcer).toHaveAttribute("aria-live", "polite");
  await expect(announcer.locator("p")).toHaveCount(0);
  await pushToast(page, "info", "Start screen toast");
  await expect(said("Start screen toast")).toHaveCount(1);
  await floatStack(page).getByText("Start screen toast").click();
  await expect(said("Start screen toast"), "a dismissed toast leaves the region").toHaveCount(0);

  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 600);
  await expect(announcer).toHaveCount(1);
  await showScreen(page, "analysis");
  await settle(page, 400);
  await expect(announcer).toHaveCount(1);
  // The switch to live and a toast in one tick.
  await page.evaluate(() => {
    const s = (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest;
    s.showScreen("recorder");
    s.pushToast("info", "Same tick as live");
  });
  await expect(said("Same tick as live")).toHaveCount(1);
  await settle(page, 400);
  await expect(announcer).toHaveCount(1);
  await pushToast(page, "warn", "Live toast");
  await expect(said("Live toast")).toHaveCount(1);
  await expect(said("Live toast"), "an expired toast leaves the region").toHaveCount(0, { timeout: 6_000 });
  // No toast box sits inside a live region (the line, list and float carry none).
  await expect(page.locator("[aria-live] [data-toast], [role=status] [data-toast]")).toHaveCount(0);
});

test("live pose caption: badges only, clear of the pill", async ({ page }) => {
  const [monitor, paper] = fx.profileReading.surfaces;
  const twin = { ...monitor, tag_layouts: { "20": monitor.tag_layouts["0"], "21": monitor.tag_layouts["1"] }, validation_targets: [] };
  const p = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000004", name: "Two monitors", surfaces: [monitor, twin, paper] };
  await page.setViewportSize({ width: 1024, height: 700 });
  const { backend } = await goLive(page, { profiles: [p], activeProfileId: p.id, writeFailures: 1240 });
  const cap = page.getByTestId("pose-caption");
  const ok = fx.liveStreaming().surfaces[0];
  const gazeOn = async (si: number | null) => {
    const st: DeviceLiveState = { ...fx.liveStreaming(), surfaces: [ok, ok, ok], gaze_surface: si };
    backend.s.live = () => st;
    await backend.emit("device:live_state", { device_id: 1, state: st });
    await settle(page, 300);
  };
  // Which surface gaze is on: the tile's dot alone (one fact, one site); the caption states no surface.
  const rows = liveTile(page, "Neon A").locator("[data-surface-row]");
  for (const si of [0, 1, 2, null] as const) {
    await gazeOn(si);
    for (const word of ["Gaze", "Monitor", "Answer sheet", "surface", "mm"]) await expect(cap, `gaze ${si}: no "${word}"`).not.toContainText(word);
    await expect(cap).toHaveText("");
    for (let i = 0; i < 3; i++) await expect(rows.nth(i).locator("[data-gaze-marker]"), `gaze ${si}: dot on row ${i + 1}`).toHaveCount(i === si ? 1 : 0);
  }
  const tracked: DeviceLiveState = { ...fx.liveStreaming(), surfaces: [{ ...ok, pose_tracked: true, pose_forward_blur: false }, ok, ok], gaze_surface: 0 };
  backend.s.live = () => tracked;
  await backend.emit("device:live_state", { device_id: 1, state: tracked });
  await settle(page, 300);
  await expect(cap).toHaveText("pose: one tag");
  await expect(page.locator("[data-write-failures]")).toBeVisible();
  expect(await cap.evaluate((el) => el.scrollWidth - el.clientWidth), "caption not clipped").toBeLessThanOrEqual(0);
  const [cb, pb, canvas] = [(await cap.boundingBox())!, (await page.locator("[data-rec-overlay]").boundingBox())!, (await overlayGrid(page).boundingBox())!];
  expect(meets(cb, pb), "caption clear of the REC pill").toBe(false);
  expect(within(cb, canvas), "caption inside the canvas").toBe(true);
  const badge = (await cap.getByText("pose: one tag").boundingBox())!;
  expect(Math.abs(canvas.x + canvas.width - (badge.x + badge.width) - 12), "badge on the 12 px inset").toBeLessThanOrEqual(1);

  // One surface: no size, no name, gaze on or off.
  const one = await page.context().newPage();
  const { backend: b1 } = await goLive(one, { activeProfileId: fx.profilePilot.id, live: () => fx.liveOneSurface() });
  const cap1 = one.getByTestId("pose-caption");
  const name = fx.profilePilot.surfaces[0].name;
  for (const si of [0, null] as const) {
    const st: DeviceLiveState = { ...fx.liveOneSurface(), gaze_surface: si };
    b1.s.live = () => st;
    await b1.emit("device:live_state", { device_id: 1, state: st });
    await settle(one, 300);
    await expect(cap1, `one surface, gaze ${si}: no size`).not.toContainText("mm");
    await expect(cap1, `one surface, gaze ${si}: no name`).not.toContainText(name);
  }
  await one.close();
});

type Box = { x: number; y: number; width: number; height: number };
type FramePt = [number, number];

/** Frame px -> page px through the live canvas: `object-fit: contain` of FRAME_W x FRAME_H into the measured overlay
 *  rect. Re-derived here, not imported: an independent oracle for where the canvas draws an outline. */
async function frameMap(page: Page) {
  const c = (await overlayGrid(page).boundingBox())!;
  const ta = fx.FRAME_W / fx.FRAME_H;
  const w = ta > c.width / c.height ? c.width : c.height * ta;
  const k = w / fx.FRAME_W;
  const ox = c.x + (c.width - w) / 2;
  const oy = c.y + (c.height - fx.FRAME_H * k) / 2;
  return {
    c, k,
    css: ([u, v]: FramePt): FramePt => [ox + u * k, oy + v * k],
    /** Page px -> frame px. */
    u: (x: number) => (x - ox) / k,
    v: (y: number) => (y - oy) / k,
  };
}

const bboxOf = (pts: FramePt[], css: (p: FramePt) => FramePt): Box => {
  const xs = pts.map((p) => css(p)[0]), ys = pts.map((p) => css(p)[1]);
  return { x: Math.min(...xs), y: Math.min(...ys), width: Math.max(...xs) - Math.min(...xs), height: Math.max(...ys) - Math.min(...ys) };
};
const outlineBox = (s: SurfaceLiveState, css: (p: FramePt) => FramePt) => bboxOf(s.surface_overlay!.outline.filter((p): p is FramePt => p !== null), css);

/** The registered monitor's overlay (outline, expected tags) scaled about its top-left to (sx, sy) and moved so that
 *  top-left sits at frame (x0, y0). */
function placed(s: SurfaceLiveState, x0: number, y0: number, sx: number, sy = sx): SurfaceLiveState {
  const ov = s.surface_overlay!;
  const pts = ov.outline.filter((p): p is FramePt => p !== null);
  const [mx, my] = [Math.min(...pts.map((p) => p[0])), Math.min(...pts.map((p) => p[1]))];
  const f = (p: FramePt): FramePt => [x0 + (p[0] - mx) * sx, y0 + (p[1] - my) * sy];
  return {
    ...s,
    surface_overlay: {
      ...ov,
      outline: ov.outline.map((p) => p && f(p)),
      expected_tags: ov.expected_tags.map((t) => ({ ...t, corners: t.corners.map((p) => p && f(p)) as typeof t.corners })),
    },
  };
}

/** Profile: monitor, a second surface also named Monitor, the answer sheet (never in view here). */
async function twoMonitors(page: Page) {
  const [monitor, paper] = fx.profileReading.surfaces;
  const twin = { ...monitor, tag_layouts: { "20": monitor.tag_layouts["0"], "21": monitor.tag_layouts["1"] }, validation_targets: [] };
  const p = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000004", name: "Two monitors", surfaces: [monitor, twin, paper] };
  await page.setViewportSize({ width: 1024, height: 700 });
  const o = await goLive(page, { profiles: [p], activeProfileId: p.id });
  const ok = fx.liveStreaming().surfaces[0];
  const off = fx.liveStreaming().surfaces[1];
  const push = async (mon: SurfaceLiveState, twinSl: SurfaceLiveState) => {
    const st: DeviceLiveState = { ...fx.liveStreaming(), surfaces: [mon, twinSl, off] };
    o.backend.s.live = () => st;
    await o.backend.emit("device:live_state", { device_id: 1, state: st });
    await settle(page, 300);
  };
  return { ...o, ok, off, push };
}

const surfaceLabel = (page: Page, n: number) => page.locator("[data-surface-label]").filter({ hasText: `(surface ${n})` });

// Each surface named outside its outline, never on the first tag's id.
test("surface names sit outside their outline", async ({ page }) => {
  const { cap, ok, off, push } = await twoMonitors(page);
  const m = await frameMap(page);
  const labels = page.locator("[data-surface-label]");
  const box = async (n: number) => (await surfaceLabel(page, n).boundingBox())!;
  const monBox = outlineBox(ok, m.css);
  const monMaxV = Math.max(...ok.surface_overlay!.outline.filter((p): p is FramePt => p !== null).map((p) => p[1]));

  // a: the twin small, right of the monitor, its top 60 frame px above the frame: no room above, so below.
  const twinA = placed(ok, 1290, -60, 0.4);
  await push(ok, twinA);
  expect(m.css([0, -60])[1] - m.c.y, "twin outline top within 20 px of the canvas top").toBeLessThan(20);
  await expect(labels).toHaveCount(2);
  await expect(surfaceLabel(page, 1)).toHaveText("Monitor (surface 1)");
  await expect(surfaceLabel(page, 2)).toHaveText("Monitor (surface 2)");
  const outlines = [monBox, outlineBox(twinA, m.css)];
  for (const n of [1, 2]) {
    const b = await box(n);
    expect(within(b, m.c), `label ${n} inside the canvas`).toBe(true);
    for (const [i, o] of outlines.entries()) expect(meets(b, o), `label ${n} clear of outline ${i + 1}`).toBe(false);
  }
  expect((await box(2)).y, "twin label below its outline").toBeGreaterThanOrEqual(outlines[1].y + outlines[1].height - 0.5);
  // Legible over any frame.
  for (const n of [1, 2]) {
    const p = await paintOne(surfaceLabel(page, n));
    for (const grey of [205, 255]) {
      expect(contrast(p.fg, composite(p.bg, [grey, grey, grey, 1])), `label ${n} over grey ${grey}`).toBeGreaterThanOrEqual(4.5);
    }
  }

  // b: the twin as an answer sheet under the monitor, 8 px apart: above would sit on the monitor.
  const twinB = placed(ok, 400, monMaxV + 8 / m.k, 0.3);
  await push(ok, twinB);
  const bb = await box(2);
  expect(meets(bb, monBox), "twin label clear of the monitor").toBe(false);
  expect(meets(bb, outlineBox(twinB, m.css)), "twin label clear of its own outline").toBe(false);
  expect(within(bb, m.c), "twin label inside the canvas").toBe(true);

  // c: the twin entering from the right edge: the label right-clamped, whole.
  const twinC = placed(ok, m.u(m.c.x + m.c.width - 50), 100, 0.3);
  await push(ok, twinC);
  const bc = await box(2);
  expect(bc.x + bc.width, "twin label right edge inside the canvas").toBeLessThanOrEqual(m.c.x + m.c.width + 0.5);
  await expect(surfaceLabel(page, 2)).toHaveText("Monitor (surface 2)");
  expect(await surfaceLabel(page, 2).evaluate((el) => el.scrollWidth - el.clientWidth), "twin label text not cut").toBeLessThanOrEqual(0);

  // d: the monitor past the canvas top and bottom: its label inside, clear of the first tag.
  const top = m.v(m.c.y) - 20, bottom = m.v(m.c.y + m.c.height) + 20;
  const span = monMaxV - Math.min(...ok.surface_overlay!.outline.filter((p): p is FramePt => p !== null).map((p) => p[1]));
  const monD = placed(ok, 100, top, 0.5, (bottom - top) / span);
  await push(monD, twinC);
  const bd = await box(1);
  expect(within(bd, outlineBox(monD, m.css)), "monitor label inside its outline").toBe(true);
  expect(within(bd, m.c), "monitor label inside the canvas").toBe(true);
  expect(meets(bd, bboxOf(monD.surface_overlay!.expected_tags[0].corners.filter((p): p is FramePt => p !== null), m.css)), "monitor label clear of the first tag").toBe(false);

  // An outline whose every point the lens model refused draws nothing and names nothing.
  const refused = { ...ok, surface_overlay: { ...ok.surface_overlay!, outline: ok.surface_overlay!.outline.map(() => null) } };
  await push(ok, refused);
  await expect(labels).toHaveCount(1);
  await expect(labels.filter({ hasText: "Monitor (surface 2)" })).toHaveCount(0);
  await push(ok, off);
  await expect(labels).toHaveCount(1);

  await push(ok, twinA);
  await expect(labels).toHaveCount(2);
  await cap.shot("11e-live-surface-names", "Two surfaces named Monitor: each name outside its outline (the second, at the frame top, below it); the answer sheet out of view has none.", overlayGrid(page));
});

// Head jitter near the canvas top does not flip the label every frame.
test("surface label keeps its side under jitter", async ({ page }) => {
  const { ok, push } = await twoMonitors(page);
  const m = await frameMap(page);
  for (const [y, side] of [[24, "above"], [16, "above"], [8, "below"], [24, "below"], [36, "above"]] as const) {
    const twin = placed(ok, 1290, m.v(m.c.y + y), 0.3);
    await push(ok, twin);
    const o = outlineBox(twin, m.css);
    const b = (await surfaceLabel(page, 2).boundingBox())!;
    expect(b.y + b.height / 2 < o.y + o.height / 2 ? "above" : "below", `twin top ${y} px below the canvas top`).toBe(side);
  }
});

// The pose-refused panel names surfaces as the caption does.
test("refused surfaces named like the caption", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (msg) => {
    if (msg.type() === "error") errors.push(msg.text());
  });
  const [monitor] = fx.profileReading.surfaces;
  const twin = { ...monitor, tag_layouts: { "20": monitor.tag_layouts["0"], "21": monitor.tag_layouts["1"] }, validation_targets: [] };
  const p = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000005", name: "Monitors only", surfaces: [monitor, twin] };
  await page.setViewportSize({ width: 1024, height: 700 });
  const { backend } = await goLive(page, { profiles: [p], activeProfileId: p.id });
  const show = async (st: DeviceLiveState) => {
    backend.s.live = () => st;
    await backend.emit("device:live_state", { device_id: 1, state: st });
    await settle(page, 400);
  };
  const refused = fx.liveDegraded().surfaces[0];
  await show({ ...fx.liveStreaming(), surfaces: [refused, refused], gaze_surface: null, gaze_norm: null });
  const panel = page.getByTestId("pose-refused-panel");
  await panel.getByText(/what to check/).click();
  const lines = panel.locator("details .font-mono");
  await expect(lines).toHaveCount(2);
  await expect(lines.nth(0)).toContainText("Monitor (surface 1)");
  await expect(lines.nth(1)).toContainText("Monitor (surface 2)");

  // A live state longer than the profile (stale after an edit): the canvas keeps drawing.
  const ok = fx.liveStreaming().surfaces[0];
  const gazeLabel = page.getByText(/^\(0\.\d{3}, 0\.\d{3}\)/);
  await show({ ...fx.liveStreaming(), surfaces: [ok, ok, ok] });
  await expect(gazeLabel).toBeVisible();
  const before = (await gazeLabel.boundingBox())!;
  await show({ ...fx.liveStreaming(), surfaces: [ok, ok, ok], gaze_raw_norm: [0.3, 0.6] });
  const after = (await gazeLabel.boundingBox())!;
  expect(Math.hypot(after.x - before.x, after.y - before.y), "gaze label moved: the canvas is not frozen").toBeGreaterThan(20);
  // Svelte reports a repeated each key as an error naming it: two lines keyed alike would show here.
  expect(errors.filter((e) => e.includes("each_key_duplicate")), "no duplicate each key").toEqual([]);
  expect(errors, "page and console errors").toEqual([]);
});

test("line toasts survive leaving live; Sessions while recording floats them", async ({ page }) => {
  // Waits out real toast timeouts (4 s, 6 s) on top of a session start.
  test.setTimeout(240_000);
  await goLive(page);
  await clearToasts(page);
  expect(await toastPlace(page)).toBe("line");
  // Off live while recording (the test hook: the GUI itself keeps live in view): the line goes, toasts float.
  await showScreen(page, "analysis");
  await settle(page, 400);
  expect(await toastPlace(page)).toBe("float");
  await pushToast(page, "info", "Pushed on Sessions", true);
  await expect(floated(page, "Pushed on Sessions")).toHaveCount(1);
  await expect(page.locator("[data-toast-line]")).toHaveCount(0);
  await showScreen(page, "recorder");
  await settle(page, 400);
  expect(await toastPlace(page)).toBe("line");
  await expect(toastLine(page)).toContainText("Pushed on Sessions");
  await expect(page.locator("[data-toast-float]")).toHaveCount(0);
  await clearToasts(page);

  // Stop with one info and one sticky warn in the line.
  await pushToast(page, "warn", "Sticky warning", true);
  await pushToast(page, "info", "Plain info");
  await expect(toastLine(page)).toContainText("Plain info");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  // Pushed in the screen's fade-out, while the live canvas is still mounted.
  await page.evaluate(
    () =>
      new Promise<void>((done) => {
        const s = (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest;
        const tick = () => {
          if (s.runScreen() === "live") return void requestAnimationFrame(tick);
          s.pushToast("info", "Pushed in the fade");
          done();
        };
        tick();
      }),
  );
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await settle(page, 300);
  expect(await toastPlace(page)).toBe("float");
  await expect(page.locator("[data-toast-line]")).toHaveCount(0);
  for (const m of ["Sticky warning", "Plain info", "Pushed in the fade"]) {
    await expect(toast(page, m), `${m}: once`).toHaveCount(1);
    await expect(floated(page, m), `${m}: floats`).toHaveCount(1);
  }
  await toast(page, "Plain info").click();
  await expect(toast(page, "Plain info")).toHaveCount(0);
  // Off the stack: the tile moving up under the pointer holds expiry.
  await page.mouse.move(300, 650);
  await expect(toast(page, "Pushed in the fade")).toHaveCount(0, { timeout: 6_000 });
  await expect(toast(page, "Sticky warning"), "the sticky one outlives the timeout").toHaveCount(1);
  await toast(page, "Sticky warning").click();
  await expect(toast(page, "Sticky warning")).toHaveCount(0);
});

// One tile, three places.
test("toast tiles share one look per level", async ({ page }) => {
  await goLive(page);
  await clearToasts(page);
  const look = (loc: Locator) =>
    loc.evaluate((el) => {
      const c = getComputedStyle(el);
      return { background: c.backgroundColor, border: c.borderTopColor, color: c.color };
    });
  const levels = ["info", "warn", "error"] as const;
  // Float: off live while recording (test hook). A new float tile slides in.
  await showScreen(page, "analysis");
  await settle(page, 400);
  const floatLook: Record<string, unknown> = {};
  for (const l of levels) {
    const t = floated(page, `Tile ${l}`);
    // The still style (no CSS motion in captures) lifted for the push.
    const slide = await withMotion(page, async () => {
      await pushToast(page, l, `Tile ${l}`, true);
      return t.evaluate((el) => getComputedStyle(el).animationName);
    });
    expect(slide, `${l}: a new float tile slides in`).not.toBe("none");
    floatLook[l] = await look(t);
  }
  // Line: back on live, each level the newest in turn.
  await showScreen(page, "recorder");
  await settle(page, 400);
  await clearToasts(page);
  for (const l of levels) {
    await pushToast(page, l, `Line ${l}`, true);
    await expect(toastLine(page)).toHaveAttribute("data-level", l);
    expect(await look(toastLine(page)), `${l}: line as float`).toEqual(floatLook[l]);
  }
  // List rows.
  await toastLine(page).click();
  for (const l of levels) expect(await look(toastRows(page).filter({ hasText: `Line ${l}` })), `${l}: row as float`).toEqual(floatLook[l]);
});

test("live toast list closes when keyboard focus leaves it", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  await goLive(page);
  await clearToasts(page);
  for (const m of ["First", "Second", "Third"]) await pushToast(page, "warn", `${m} message`, true);
  await settle(page, 200);
  const focused = () => domPath(page.locator(":focus"));
  // Closed list: where Tab goes from the line button.
  await toastLine(page).focus();
  await page.keyboard.press("Tab");
  const next = await focused();
  // Open it from the keyboard.
  await toastLine(page).focus();
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-toast-list]")).toHaveCount(1);
  await expect(toastLine(page)).toHaveAttribute("aria-expanded", "true");
  // Enter dismisses a row: the list stays open, focus stays in it.
  await page.keyboard.press("Tab");
  await expect(toastRows(page).first()).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(toastRows(page)).toHaveCount(2);
  await expect(page.locator("[data-toast-list]")).toHaveCount(1);
  await expect(page.locator("[data-toast-list] :focus")).toHaveCount(1);
  // Tab past the last row: closed, focus where it went with the list closed.
  await page.keyboard.press("Tab");
  await expect(toastRows(page).last()).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);
  await expect(toastLine(page)).toHaveAttribute("aria-expanded", "false");
  expect(await focused()).toBe(next);
});

// The stacked notices keep the surface's tags in view.
test("live notices leave the surface tags in view", async ({ page }) => {
  const { backend } = await goLive(page);
  const st = fx.liveDegraded();
  backend.s.live = () => st;
  await backend.emit("device:live_state", { device_id: 1, state: st });
  await settle(page, 600);
  const notices = [page.getByTestId("link-lost-banner"), page.getByTestId("pose-refused-panel")];
  for (const size of H3_SIZES) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const at = `${size.width}x${size.height}`;
    for (const n of notices) await expect(n, `${at}: both notices shown`).toBeVisible();
    const c = (await overlayGrid(page).boundingBox())!;
    // Frame to canvas: the letterbox mapping of `live overlays never overlap`.
    const scale = Math.min(c.width / fx.FRAME_W, c.height / fx.FRAME_H);
    const ox = (c.width - fx.FRAME_W * scale) / 2;
    const oy = (c.height - fx.FRAME_H * scale) / 2;
    for (const tag of st.detected_tags) {
      const xs = tag.corners.map((p) => c.x + ox + p[0] * scale);
      const ys = tag.corners.map((p) => c.y + oy + p[1] * scale);
      const box = { x: Math.min(...xs), y: Math.min(...ys), width: Math.max(...xs) - Math.min(...xs), height: Math.max(...ys) - Math.min(...ys) };
      for (const n of notices) {
        const nb = (await n.boundingBox())!;
        expect(meets(nb, box), `${at}: a notice ${JSON.stringify(nb)} over tag ${tag.tag_id} ${JSON.stringify(box)}`).toBe(false);
      }
    }
  }
  // The remedy: closed, a tab stop with a passing ring on the rose panel, Enter opens it.
  await page.setViewportSize(H3_SIZES[1]);
  await settle(page, 250);
  const details = page.locator("[data-remedy]");
  const summary = details.locator("summary");
  expect(await details.evaluate((el) => (el as HTMLDetailsElement).open), "the remedy starts closed").toBe(false);
  const walk = await tabWalk(page);
  await expectReached(walk, summary, "pose-refused What to check");
  await summary.focus();
  await page.keyboard.press("Enter");
  expect(await details.evaluate((el) => (el as HTMLDetailsElement).open), "Enter opens the remedy").toBe(true);
  await expect(details).toContainText("tag positions against the printed surface");
});

// Analysis is offline work: blocked while a session runs, with the reason, free again after Stop.
test("Analyse is blocked while a session runs", async ({ page }) => {
  watchMock((await open(page)).backend);
  const analyse = page.locator('[data-mode="analyse"]');
  await expect(analyse).not.toHaveAttribute("aria-disabled", "true");
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await expect(analyse).toHaveAttribute("aria-disabled", "true");
  await expect(analyse).toHaveAccessibleDescription("Waits until the session stops: it would slow live tracking.");
  await analyse.click({ force: true });
  await settle(page, 300);
  await expect(page.getByRole("button", { name: /Stop recording/ }), "still live").toBeVisible();
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await expect(analyse).not.toHaveAttribute("aria-disabled", "true");
  await analyse.click();
  await expect(page.locator('[data-screen="analysis"]')).toBeVisible();
});

// Expiry on the real queue, on the page clock (`open` with an
// installed clock; `pauseClock`, then time moves only by `runFor`).

/** A toast still in the queue (the announcer lists every toast, also one
 *  behind the line's "+N more"). */
const queued = (page: Page, m: string) => page.locator("[data-toast-announcer] > p").filter({ hasText: m });

/** Off every toast, on both screens. */
const away = (page: Page) => page.mouse.move(300, 650);

async function center(l: Locator): Promise<[number, number]> {
  const b = (await l.boundingBox())!;
  return [b.x + b.width / 2, b.y + b.height / 2];
}

const pointAt = async (page: Page, l: Locator) => page.mouse.move(...(await center(l)));
const clickAt = async (page: Page, l: Locator) => page.mouse.click(...(await center(l)));

/** `m` is in the queue `shown` ms on, and gone `gone` ms after that. */
async function expires(page: Page, m: string, shown: number, gone = 200) {
  await page.clock.runFor(shown);
  await expect(queued(page, m), `${m}: shown ${shown} ms on`).toHaveCount(1);
  await page.clock.runFor(gone);
  await expect(queued(page, m), `${m}: gone ${shown + gone} ms on`).toHaveCount(0);
}

/** Keyboard focus on `l` (:focus-visible): out of it and back by keys. */
async function keyFocus(page: Page, l: Locator) {
  await l.focus();
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  await expect(l).toBeFocused();
  expect(await l.evaluate((e) => e.matches(":focus-visible")), "keyboard focus shows").toBe(true);
}

const showScreen = (page: Page, s: Mode) =>
  page.evaluate((to) => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.showScreen(to), s);

/** From the start screen of an installed clock to live, clock paused. */
async function startLive(page: Page) {
  await page.clock.resume();
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
}

test("error toasts stay until dismissed, warn and info expire", async ({ page }) => {
  test.setTimeout(120_000);
  const { backend } = await open(page, { stuckInWarmup: true }, { clock: "install" });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
  // Warm-up (float): a device ERROR, a GUI error pushed non-sticky, a WARN, an info.
  await backend.emit("device:log", { device_id: 0, level: "ERROR", message: "Warm-up device error", topic: "general" });
  await pushToast(page, "error", "Warm-up GUI error");
  await backend.emit("device:log", { device_id: 0, level: "WARN", message: "Warm-up device warning", topic: "general" });
  await pushToast(page, "info", "Warm-up info");
  await page.clock.runFor(3900);
  for (const m of ["Warm-up device warning", "Warm-up info"]) await expect(queued(page, m), `${m} at 3.9 s`).toHaveCount(1);
  await page.clock.runFor(200);
  for (const m of ["Warm-up device warning", "Warm-up info"]) await expect(queued(page, m), `${m} gone at 4.1 s`).toHaveCount(0);
  await page.clock.runFor(60_000);
  await expect(floated(page, "Warm-up device error"), "device error after 60 s").toHaveCount(1);
  await expect(floated(page, "Warm-up GUI error"), "GUI error after 60 s").toHaveCount(1);
  await clickAt(page, floated(page, "Warm-up GUI error"));
  await expect(queued(page, "Warm-up GUI error"), "one click dismisses it").toHaveCount(0);
  await expect(floated(page, "Warm-up device error"), "and only it").toHaveCount(1);
  await clickAt(page, floated(page, "Warm-up device error"));
  await expect(queued(page, "Warm-up device error")).toHaveCount(0);

  // Live (line): the same; the errors are dismissed from the line's list.
  await page.clock.resume();
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect(startButton(page)).toBeEnabled({ timeout: 5_000 });
  backend.s.stuckInWarmup = false;
  await startLive(page);
  await backend.emit("device:log", { device_id: 1, level: "ERROR", message: "Live device error", topic: "general" });
  await pushToast(page, "error", "Live GUI error");
  await backend.emit("device:log", { device_id: 1, level: "WARN", message: "Live device warning", topic: "general" });
  await pushToast(page, "info", "Live info");
  await page.clock.runFor(3900);
  for (const m of ["Live device warning", "Live info"]) await expect(queued(page, m), `${m} at 3.9 s`).toHaveCount(1);
  await page.clock.runFor(200);
  for (const m of ["Live device warning", "Live info"]) await expect(queued(page, m), `${m} gone at 4.1 s`).toHaveCount(0);
  await page.clock.runFor(60_000);
  await expect(toastLine(page)).toContainText("Live GUI error");
  await expect(queued(page, "Live device error"), "device error after 60 s").toHaveCount(1);
  await clickAt(page, toastLine(page));
  await expect(toastRows(page)).toHaveCount(2);
  await clickAt(page, toastRows(page).filter({ hasText: "Live device error" }));
  await expect(queued(page, "Live device error"), "one click dismisses it").toHaveCount(0);
  await expect(queued(page, "Live GUI error"), "and only it").toHaveCount(1);
  await expect(toastRows(page), "list stays open on the last row").toHaveCount(1);
  await clickAt(page, toastRows(page).filter({ hasText: "Live GUI error" }));
  await expect(queued(page, "Live GUI error"), "one click dismisses the GUI error too").toHaveCount(0);
});

test("toast expiry pauses under the pointer, resumes with the time left", async ({ page }) => {
  test.setTimeout(120_000);
  watchMock((await open(page, {}, { clock: "install" })).backend);
  const hovered = async (tile: Locator) => {
    // First at 0 s, pointer over it from 2 s to 12 s, second at 5 s.
    await pushToast(page, "warn", "First warning");
    await page.clock.runFor(2000);
    await pointAt(page, tile);
    await page.clock.runFor(3000);
    await pushToast(page, "warn", "Second warning");
    await page.clock.runFor(7000);
    await expect(queued(page, "First warning"), "first at 12 s, hovered").toHaveCount(1);
    await expect(queued(page, "Second warning"), "second at 12 s, hovered").toHaveCount(1);
    await away(page);
    // First had 2 s left: a full 4 s banked on the hold would show it at 14.1 s.
    await expires(page, "First warning", 1900);
    // Second had all 4 s: gone 4 s after the pointer left.
    await expires(page, "Second warning", 1700);
  };
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
  await hovered(floated(page, "First warning"));
  await startLive(page);
  await hovered(toastLine(page));
});

test("toast expires on the real browser timers", async ({ page }) => {
  // No fake clock (its timers accept any `this`): the queue's wrappers reach the browser's own setTimeout.
  watchMock((await open(page)).backend);
  await clearToasts(page);
  await away(page);
  await pushToast(page, "info", "Real timer toast");
  await expect(queued(page, "Real timer toast")).toHaveCount(1);
  await expect(queued(page, "Real timer toast"), "expired after its 4 s").toHaveCount(0, { timeout: 10_000 });
});

test("ui-review hook holds toast expiry until released", async ({ page }) => {
  test.setTimeout(60_000);
  watchMock((await open(page, {}, { clock: "install" })).backend);
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
  await holdToasts(page, true);
  await pushToast(page, "warn", "Held warning");
  await page.clock.runFor(60_000);
  await expect(queued(page, "Held warning"), "held 60 s").toHaveCount(1);
  await holdToasts(page, false);
  await expires(page, "Held warning", 3900);
});

test("toast expiry pauses on keyboard focus, not on a mouse-focused line", async ({ page }) => {
  test.setTimeout(120_000);
  watchMock((await open(page, {}, { clock: "install" })).backend);
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
  // Float: 3 s left when focus arrives, focused 10 s, Shift+Tab away.
  await pushToast(page, "warn", "Float warning");
  await page.clock.runFor(1000);
  await keyFocus(page, floated(page, "Float warning"));
  await page.clock.runFor(10_000);
  await expect(queued(page, "Float warning"), "focused 10 s").toHaveCount(1);
  await page.keyboard.press("Shift+Tab");
  await expires(page, "Float warning", 2900);

  // Hover and focus hold apart.
  await pushToast(page, "error", "Focused error");
  const focused = floated(page, "Focused error");
  await keyFocus(page, focused);
  await pushToast(page, "warn", "Bystander warning");
  await pointAt(page, focused);
  await away(page);
  await page.clock.runFor(4100);
  await expect(queued(page, "Bystander warning"), "pointer in and out of a focused tile: still paused").toHaveCount(1);
  await expect(focused, "focus stays on the tile").toBeFocused();
  await pointAt(page, focused);
  await page.keyboard.press("Shift+Tab");
  await expect(focused).not.toBeFocused();
  await page.clock.runFor(10_000);
  await expect(queued(page, "Bystander warning"), "focus gone, pointer still on the tile: still paused").toHaveCount(1);
  await away(page);
  await expires(page, "Bystander warning", 3900);
  await clickAt(page, focused);
  await away(page);

  // Line: Tab onto it.
  await startLive(page);
  await pushToast(page, "warn", "Line warning");
  await page.clock.runFor(1000);
  await keyFocus(page, toastLine(page));
  await page.clock.runFor(10_000);
  await expect(queued(page, "Line warning"), "line focused 10 s").toHaveCount(1);
  await page.keyboard.press("Shift+Tab");
  await expires(page, "Line warning", 2900);

  // Escape closes the list: focus back on the line, still paused.
  await pushToast(page, "warn", "Escape warning");
  await page.clock.runFor(1000);
  await keyFocus(page, toastLine(page));
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-toast-list]")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);
  await expect(toastLine(page)).toBeFocused();
  expect(await toastLine(page).evaluate((e) => e.matches(":focus-visible")), "Escape leaves keyboard focus").toBe(true);
  await page.clock.runFor(10_000);
  await expect(queued(page, "Escape warning"), "after Escape: still paused").toHaveCount(1);
  await page.keyboard.press("Shift+Tab");
  await expires(page, "Escape warning", 2900);

  // A mouse click opens and closes the list: focus on the line, no pause.
  await pushToast(page, "warn", "Clicked warning");
  await clickAt(page, toastLine(page));
  await expect(page.locator("[data-toast-list]")).toHaveCount(1);
  await page.clock.runFor(5000);
  await clickAt(page, toastLine(page));
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);
  await expect(toastLine(page), "mouse close leaves focus on the line").toBeFocused();
  await away(page);
  await expires(page, "Clicked warning", 3900);
});

test("toast hold released when its tile or line goes away", async ({ page }) => {
  test.setTimeout(120_000);
  watchMock((await open(page, {}, { clock: "install" })).backend);
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
  // (a) Float: A clicked away under the pointer (no pointerleave). A is
  // long and clicked low, so B, moving up, is not under the pointer.
  const long = "A: " + "the scene stream reconnects after a read timeout ".repeat(3);
  await pushToast(page, "warn", long);
  await page.clock.runFor(1000);
  await pushToast(page, "warn", "B warning");
  await page.clock.runFor(1000);
  const a = (await floated(page, "A: ").boundingBox())!;
  await page.mouse.move(a.x + a.width / 2, a.y + a.height - 4);
  await page.clock.runFor(1000);
  await page.mouse.down();
  await page.mouse.up();
  await expect(queued(page, "A: ")).toHaveCount(0);
  // B: pushed at 1 s, held 2 s to 3 s: 3 s left at the release.
  await expires(page, "B warning", 2900);
  await away(page);

  // (b) Live: the pointer rests on the line, the screen leaves live.
  await startLive(page);
  await pushToast(page, "warn", "Line left");
  await page.clock.runFor(1000);
  await pointAt(page, toastLine(page));
  await page.clock.runFor(1000);
  await showScreen(page, "analysis");
  await expect(page.locator("[data-toast-line]")).toHaveCount(0);
  await expect(floated(page, "Line left"), "the toast floats").toHaveCount(1);
  await expires(page, "Line left", 2900);
  await showScreen(page, "recorder");
  await away(page);

  // (c) Live: list opened by click, closed at 5 s, pointer on the line until 15 s.
  await pushToast(page, "warn", "List closed");
  await clickAt(page, toastLine(page));
  await expect(page.locator("[data-toast-list]")).toHaveCount(1);
  await page.clock.runFor(5000);
  await clickAt(page, toastLine(page));
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);
  await page.clock.runFor(10_000);
  await expect(queued(page, "List closed"), "pointer still on the line at 15 s").toHaveCount(1);
  await away(page);
  await expires(page, "List closed", 3900);
});

test("keyboard dismiss of a float error keeps focus and releases the hold", async ({ page }) => {
  watchMock((await open(page, {}, { clock: "install" })).backend);
  await clearToasts(page);
  await away(page);
  await pauseClock(page);
  for (const m of ["Error one", "Error two", "Error three"]) await pushToast(page, "error", m);
  await keyFocus(page, floated(page, "Error two"));
  await page.keyboard.press("Enter");
  await expect(queued(page, "Error two")).toHaveCount(0);
  await expect(floatStack(page).locator("[data-toast]")).toHaveCount(2);
  await expect(floated(page, "Error three"), "focus on the tile that took its place").toBeFocused();
  await page.keyboard.press("Enter");
  await expect(floated(page, "Error one"), "focus on the last tile left").toBeFocused();
  await page.keyboard.press("Enter");
  await expect(floatStack(page).locator("[data-toast]")).toHaveCount(0);
  expect(await page.evaluate(() => document.activeElement !== document.body), "focus not on the page body").toBe(true);
  await expect(page.locator('[data-profile-chip]')).toBeFocused();
  await pushToast(page, "warn", "After the errors");
  await expires(page, "After the errors", 3900);
});

test("twelve sticky errors stay reachable and leave the controls usable", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  watchMock((await open(page)).backend);
  await clearToasts(page);
  await away(page);
  // A status read failing on every refresh: one tile.
  for (let i = 0; i < 3; i++) await pushToast(page, "error", "Could not read analysis status: drive gone");
  await expect(floated(page, "Could not read analysis status")).toHaveCount(1);
  await clearToasts(page);
  // Real errors carry a backend reason: three lines a tile, more than fit.
  const errors = Array.from({ length: 12 }, (_, i) => `Error ${i + 1}: export failed, the drive did not answer the write request in time and the folder may be gone`);
  const inView = async (m: string) => {
    const b = (await floated(page, m).boundingBox())!;
    return b.y >= 0 && b.y + b.height <= 700 && b.x >= 0 && b.x + b.width <= 1024;
  };
  for (const m of errors) {
    await pushToast(page, "error", m);
    expect(await inView(m), `${m.slice(0, 8)}: newest inside 1024x700 without scrolling`).toBe(true);
  }
  const tiles = floatStack(page).locator("[data-toast]");
  await expect(tiles).toHaveCount(12);
  const s = await floatStack(page).evaluate((e) => ({ bottom: e.getBoundingClientRect().bottom, over: e.scrollHeight > e.clientHeight }));
  expect(s.over, "the pile outgrows the window: the stack scrolls").toBe(true);
  expect(s.bottom, "stack bounded by the window").toBeLessThanOrEqual(700);
  expect(await inView(errors[0]), "oldest scrolled out at first").toBe(false);
  const c = (await floated(page, errors[11]).boundingBox())!;
  await page.mouse.move(c.x + c.width / 2, c.y + c.height / 2);
  await page.mouse.wheel(0, -5000);
  await expect.poll(() => inView(errors[0]), "wheel over a tile scrolls to the oldest").toBe(true);
  await away(page);
  await page.locator("#session-id-input").click({ trial: true });
  await startButton(page).click({ trial: true });
  await page.locator("#session-id-input").fill("P15");
  for (let n = 12; n > 0; n--) {
    await tiles.first().click();
    await expect(tiles, "one click, one tile").toHaveCount(n - 1);
  }
  // Live, 1440x900: the line and its list.
  await page.setViewportSize({ width: 1440, height: 900 });
  await startButton(page).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);
  await clearToasts(page);
  for (const m of errors) await pushToast(page, "error", m);
  await expect(toastLine(page)).toContainText("Error 12: export failed");
  await expect(toastLine(page).locator("[data-toast-more]")).toHaveText("+11 more · 11 errors");
  await toastLine(page).click();
  await expect(toastRows(page)).toHaveCount(12);
  expect((await toastRows(page).allTextContents()).map((t) => t.trim())).toEqual([...errors].reverse());
  for (let n = 12; n > 0; n--) {
    await toastRows(page).first().click();
    await expect(queued(page, "export failed"), "one click, one row").toHaveCount(n - 1);
  }
  await expect(page.locator("[data-toast-list]")).toHaveCount(0);
});

/** The live state with the link silent for `seconds`. */
const silentFor = (seconds: number): DeviceLiveState => ({ ...fx.liveStreaming(), link: { kind: "silent", seconds } });

// A lost link interrupts once, in the root alert region; per-second words stay out of it.
test("link loss is announced as an alert, once", async ({ page }) => {
  const { backend } = await goLive(page);
  const alert = page.locator("[data-alert-line]");
  await expect(alert).toHaveCount(1);
  await expect(alert).toHaveAttribute("role", "alert");
  await expect(alert).toHaveText("");
  backend.s.live = () => silentFor(3);
  await backend.emit("device:live_state", { device_id: 1, state: silentFor(3) });
  const said = "Connection lost: no gaze is being recorded from Neon A";
  await expect(alert).toHaveText(said);
  // The banner headline is the alert.
  const head = page.getByTestId("link-lost-banner").locator("div").first();
  await expect(head).toHaveText(said);
  await expect(page.getByTestId("link-lost-banner")).toContainText("The recording keeps running and resumes when data returns.");
  await alert.evaluate((el) => {
    const w = window as unknown as { alerts: number };
    w.alerts = 0;
    new MutationObserver(() => w.alerts++).observe(el, { childList: true, characterData: true, subtree: true });
  });
  for (const s of [4, 5, 6]) {
    backend.s.live = () => silentFor(s);
    await backend.emit("device:live_state", { device_id: 1, state: silentFor(s) });
    await expect(page.getByTestId("link-lost-banner")).toContainText(`no data for ${s} s`);
    await settle(page, 1100);
  }
  expect(await page.evaluate(() => (window as unknown as { alerts: number }).alerts), "silent ticks change nothing").toBe(0);
  await expect(alert).toHaveText(said);
  await expect(page.locator("[data-toast-announcer]"), "not also polite").not.toContainText("Connection lost");
  backend.s.live = () => fx.liveStreaming();
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  await expect(alert).toHaveText("");
});

test("link loss is announced as an alert, once, broadcast-only", async ({ page }) => {
  const bcast = fx.broadcastOnlyProfile;
  const { backend } = await goLive(page, { profiles: [bcast], activeProfileId: bcast.id });
  backend.s.live = () => silentFor(3);
  await backend.emit("device:live_state", { device_id: 1, state: silentFor(3) });
  await expect(page.locator("[data-alert-line]")).toHaveText("Connection lost: no gaze is being received from Neon A");
});

/** Count of distinct texts the alert region takes from now on. */
async function watchAlert(alert: Locator) {
  await alert.evaluate((el) => {
    const w = window as unknown as { alertTexts: string[] };
    w.alertTexts = [];
    new MutationObserver(() => {
      const t = el.textContent ?? "";
      if (w.alertTexts.at(-1) !== t) w.alertTexts.push(t);
    }).observe(el, { childList: true, characterData: true, subtree: true });
  });
}
const alertTexts = (page: Page) => page.evaluate(() => (window as unknown as { alertTexts: string[] }).alertTexts);

const videoLost = (gaze_flowing: boolean): DeviceLiveState => ({
  ...fx.liveStreaming(),
  link: { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing },
});

// Only video lost, gaze still arrives: the banner must not claim the recording stopped.
test("video-only loss says gaze is still recorded", async ({ page }) => {
  const { backend } = await goLive(page);
  const alert = page.locator("[data-alert-line]");
  const banner = page.getByTestId("link-lost-banner");
  backend.s.live = () => videoLost(true);
  await backend.emit("device:live_state", { device_id: 1, state: videoLost(true) });
  const said = "Video lost: gaze still recorded from Neon A, not mapped onto surfaces";
  await expect(alert).toHaveText(said);
  await expect(banner.locator("div").first()).toHaveText(said);
  await expect(banner).toContainText("Check the tracker and the Wi-Fi. Mapping onto surfaces resumes when video returns.");
  for (const wrong of ["no gaze", "no data", "resumes when data returns"]) await expect(banner).not.toContainText(wrong);
  await watchAlert(alert);
  backend.s.live = () => videoLost(false);
  await backend.emit("device:live_state", { device_id: 1, state: videoLost(false) });
  const lost = "Connection lost: no gaze is being recorded from Neon A";
  await expect(alert).toHaveText(lost);
  await expect(banner.locator("div").first()).toHaveText(lost);
  await settle(page, 1100);
  expect(await alertTexts(page), "announced once").toEqual([lost]);
});

// Each tracker under its own headline; the real data loss leads.
test("mixed loss names each tracker under its own headline", async ({ page }) => {
  const b = fx.neonB();
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, b] });
  const gazeLost: DeviceLiveState = {
    ...fx.liveStreaming(),
    link: { kind: "reconnecting", stream: "gaze", attempt: 3, error: "read timed out", gaze_flowing: false },
  };
  const state = (id: number) => (id === fx.neon.device_id ? videoLost(true) : gazeLost);
  backend.s.live = state;
  for (const id of [fx.neon.device_id, b.device_id]) await backend.emit("device:live_state", { device_id: id, state: state(id) });
  const noGaze = "Connection lost: no gaze is being recorded from Neon B";
  const videoOnly = "Video lost: gaze still recorded from Neon A, not mapped onto surfaces";
  const banner = page.getByTestId("link-lost-banner");
  const heads = banner.locator("[data-lost-headline]");
  await expect(heads).toHaveText([noGaze, videoOnly]);
  await expect(heads.first()).not.toContainText("Neon A");
  await expect(heads.nth(1)).not.toContainText("Neon B");
  await expect(banner.locator("div").first()).toHaveText(noGaze);
  await expect(page.locator("[data-alert-line]")).toHaveText(`${noGaze}. ${videoOnly}`);
  await expect(banner).toContainText("resumes when data returns");
  const rows = banner.locator("[data-lost-row]");
  await expect(rows.filter({ hasText: "Neon A:" })).toContainText("video");
  await expect(rows.filter({ hasText: "Neon B:" })).toContainText("gaze");
});

// A failed link keeps its lost row but promises no recovery, as on the warm-up card.
test("a failed link shows no recovery line", async ({ page }) => {
  const { backend } = await goLive(page);
  const failed = fx.liveStreaming({ kind: "failed", stream: "gaze", error: "device refused the stream", gaze_flowing: false });
  backend.s.live = () => failed;
  await backend.emit("device:live_state", { device_id: 1, state: failed });
  const banner = page.getByTestId("link-lost-banner");
  await expect(banner.locator("[data-lost-row]")).toHaveText("Neon A: gaze failed: device refused the stream");
  await expect(banner).not.toContainText("Check the tracker and the Wi-Fi.");
  await expect(banner).not.toContainText("resumes when");
});
