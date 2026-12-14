import { test, expect, goLive, expectStill, liveTile, surfaceRow, rowWord, openSessions, openFirstValidation, episodeRows, badges, caption, rings, ringsIn, toasts, startEpisode, completeEpisode, showEpisode, reloadApp, toast, toastLine, pushToast, clearToasts, holdToasts } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { MockBackend } from "../backend";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { SHORT_STEP, EVERY_VERDICT, everyVerdictEpisodes } from "../fixtures";
import { lagUsable } from "../wire-samples";
import type { DeviceLiveState } from "../../app/lib/types";
import { paintOne, contrast, composite, sameColour, dialogContrast } from "./paint";
import { expectOneX, atWidths } from "./geometry";
import { canvasStates, expectDetailMatchesCanvas, expectCanvasMarks } from "./canvas";

test("live, validation", async ({ page }) => {
  // The G3's monitor is held by forward blur this second, the Neon's from tags.
  const { backend, cap } = await goLive(page, {
    devices: [{ ...fx.neon }, { ...fx.g3 }],
    windowSurfaces: (id) => (id === fx.g3.device_id ? [fx.counts(30, 24, 6, 0, 20), fx.counts(30, 0, 30)] : undefined),
  });
  await page.getByRole("button", { name: "Start validation" }).click();
  await settle(page, 1200);
  expect([...(await expectCanvasMarks(page, "recording"))]).toEqual(["ring:pending"]);
  // A tracker active when the episode started keeps its tile action.
  await expect(page.getByRole("button", { name: "Validate G3 lab", exact: true })).toBeVisible();
  await cap.shot("14-live-validation", "Recording with two trackers, a validation episode in progress on the selected one.", page.getByRole("button", { name: /^(Complete|Finish early)/ }), { tabs: true });
  // Validating dots, rings and the gaze-near edge do not move.
  await expectStill(page, "14-live-validation");
  // Each tile reads its own device's bins, both naming the profile's surfaces.
  await expect(rowWord(surfaceRow(liveTile(page, "Neon A"), "Monitor"))).toHaveText("tags");
  await expect(rowWord(surfaceRow(liveTile(page, "G3 lab"), "Monitor"))).toHaveText("forward blur");
  await expect(rowWord(surfaceRow(liveTile(page, "G3 lab"), "Answer sheet"))).toHaveText("not found");
  // Two rows per tile ("forward blur" beside "not found"): count and word share their columns.
  await atWidths(page, async (width) => {
    for (const label of ["Neon A", "G3 lab"]) {
      await expectOneX(liveTile(page, label).locator("[data-surface-tags]"), `${label} tag counts at ${width}`);
      await expectOneX(liveTile(page, label).locator("[data-surface-word]"), `${label} words at ${width}`);
    }
  });

  // Validating is an activity running as expected: the tile line and
  // the pane line are info. The tile line is a word alone (a 6 px dot
  // there sits beside the sky gaze marker, which means something else).
  const validating = page.locator("[data-validating-line]");
  await expect(validating).toHaveCount(2);
  for (const v of await validating.all()) await expect(v).toHaveAttribute("data-tone", "info");
  const tileLine = page.locator("aside [data-device-tile] [data-validating-line]");
  await expect(tileLine).toHaveCount(1);
  const tileOf = page.locator("aside [data-device-tile]", { has: tileLine });
  await expect(tileOf.locator('[data-tone-role="icon"]'), "no toned dot in the validating tile").toHaveCount(0);
  const dots = await tileLine.evaluate((el) =>
    [el, ...Array.from(el.querySelectorAll("*"))].filter((e) => e.tagName.toLowerCase() === "svg" || getComputedStyle(e).backgroundColor !== "rgba(0, 0, 0, 0)").length,
  );
  expect(dots, "the tile's validating line paints no dot").toBe(0);

  // The gate countdown is disabled and carries no tone.
  const finish = page.locator("[data-finish]");
  await expect(finish).toBeDisabled();
  expect(await finish.evaluate((e) => e.hasAttribute("data-tone") || e.hasAttribute("data-tone-role")), "countdown: no tone").toBe(false);
  await page.mouse.move(0, 0);
  const countdownFill = (await paintOne(finish)).bg;
  // Past the cap with points unseen: Finish early, a result with a caveat.
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  await settle(page, 300);
  await expect(finish).toHaveText("Finish early");
  await expect(finish).toHaveAttribute("data-tone", "warn");
  await expect(finish).toHaveAttribute("data-tone-role", "action");
  await expectActionAA(finish, "Finish early");
  expect(sameColour((await paintOne(finish)).bg, countdownFill), "countdown fill unlike Finish early").toBe(false);

  // Cancel: no validating element remains on the tile or the pane.
  await page.getByTitle(/^Discard this episode/).click();
  await settle(page, 300);
  await expect(validating).toHaveCount(0);
  await expect(page.locator('[data-tone="info"]').filter({ hasText: /validating/i })).toHaveCount(0);
});

/** An enabled action button holds 4.5:1 text on its fill, at rest and
 *  hovered. */
async function expectActionAA(btn: Locator, what: string) {
  await btn.page().mouse.move(0, 0);
  const rest = await paintOne(btn);
  expect(contrast(rest.fg, composite(rest.bg, rest.under)), `${what} at rest`).toBeGreaterThanOrEqual(4.5);
  await btn.hover();
  const hover = await paintOne(btn);
  expect(sameColour(hover.bg, rest.bg), `${what}: hover changes the fill`).toBe(false);
  expect(contrast(hover.fg, composite(hover.bg, hover.under)), `${what} hovered`).toBeGreaterThanOrEqual(4.5);
  await btn.page().mouse.move(0, 0);
}

/** The Neon's live state with gaze resting at `mm` on the monitor (the
 *  validation surface, index 0). */
function gazeAt(mm: [number, number]): DeviceLiveState {
  const s = fx.monitorSurface;
  return fx.liveGazeAt([mm[0] / s.width_mm, mm[1] / s.height_mm]);
}
/** A validation target's position on the monitor, in mm. */
function targetMm(label: string): [number, number] {
  const s = fx.monitorSurface;
  const t = s.validation_targets.find((v) => v.label === label)!;
  return [t.x_norm * s.width_mm, t.y_norm * s.height_mm];
}
/** Gaze moves to `mm`: the next poll answers it too; the app names the target there. */
async function moveGaze(page: Page, backend: MockBackend, mm: [number, number]) {
  backend.s.live = () => gazeAt(mm);
  const on = fx.monitorSurface.validation_targets.find((v) => targetMm(v.label).every((c, i) => c === mm[i]));
  backend.progress = { ...backend.progress, gaze_target: on?.label ?? null };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: gazeAt(mm) });
  await settle(page, 300);
}
const gazeNear = (page: Page) => page.locator("[data-gaze-near]");

interface Edge {
  what: string;
  width: number;
  style: string;
  rgba: number[];
}
/** The border sides, outline and box-shadow colours an element paints. */
function edgesOf(el: Element): { edges: Edge[]; shadows: number[][] } {
  const c = document.createElement("canvas");
  c.width = c.height = 1;
  const ctx = c.getContext("2d", { willReadFrequently: true })!;
  const rgba = (css: string): number[] => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "rgba(0, 0, 0, 0)";
    ctx.fillStyle = css;
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0], d[1], d[2], d[3] / 255];
  };
  const cs = getComputedStyle(el);
  const edges: Edge[] = [];
  for (const side of ["top", "right", "bottom", "left"]) {
    const width = parseFloat(cs.getPropertyValue(`border-${side}-width`));
    const style = cs.getPropertyValue(`border-${side}-style`);
    if (width > 0 && style !== "none" && style !== "hidden") edges.push({ what: `border-${side}`, width, style, rgba: rgba(cs.getPropertyValue(`border-${side}-color`)) });
  }
  const ow = parseFloat(cs.outlineWidth);
  if (ow > 0 && cs.outlineStyle !== "none") edges.push({ what: "outline", width: ow, style: cs.outlineStyle, rgba: rgba(cs.outlineColor) });
  const shadows = cs.boxShadow === "none" ? [] : (cs.boxShadow.match(/(rgba?|oklch|oklab|lab|lch|hsla?|hwb|color)\([^)]*\)|#[0-9a-f]{3,8}\b/gi) ?? []).map(rgba);
  return { edges, shadows };
}

/** The gaze-near cue is one still achromatic edge that holds 3:1 on a
 *  light and on a dark frame, and survives forced colours. */
async function expectGazeNearEdge(page: Page, what: string) {
  const { edges, shadows } = await gazeNear(page).evaluate(edgesOf);
  const painted = [...edges.map((e) => ({ what: e.what, rgba: e.rgba })), ...shadows.map((rgba) => ({ what: "box-shadow", rgba }))].filter((p) => p.rgba[3] > 0);
  expect(painted.length, `${what}: the cue paints an edge`).toBeGreaterThan(0);
  expect(
    painted.filter((p) => !(p.rgba[0] === p.rgba[1] && p.rgba[1] === p.rgba[2])).map((p) => `${p.what} ${p.rgba.join(",")}`),
    `${what}: every painted colour is achromatic`,
  ).toEqual([]);
  const wide = edges.filter((e) => e.width >= 1 && e.rgba[3] > 0);
  for (const frame of [[255, 255, 255, 1], [0, 0, 0, 1]]) {
    const best = Math.max(0, ...wide.map((e) => contrast(composite(e.rgba, frame), frame)));
    expect(best, `${what}: an edge of at least 1 px holds 3:1 on rgb(${frame.slice(0, 3).join(",")})`).toBeGreaterThanOrEqual(3);
  }
  await page.emulateMedia({ forcedColors: "active" });
  try {
    const forced = await gazeNear(page).evaluate(edgesOf);
    expect(forced.edges.filter((e) => e.width >= 1).length, `${what}: a border or outline of at least 1 px under forced colours`).toBeGreaterThan(0);
  } finally {
    await page.emulateMedia({ forcedColors: "none" });
  }
}

// The cue follows the gaze, still, and leaves the target ring its tone.
test("live, validation: gaze on a target", async ({ page }) => {
  const { backend, cap } = await goLive(page);
  await startEpisode(page);
  await moveGaze(page, backend, targetMm("TL"));
  await expect(gazeNear(page), "gaze rests on one target").toHaveCount(1);
  await expect(page.getByTestId("gaze-readout"), "H132: no readout under the fixated ring").toHaveCount(0);
  await cap.shot("14b-live-validation-gaze", "Validation episode recording, gaze resting on the top-left target: the still gaze-near edge.", gazeNear(page));
  const ring = gazeNear(page).locator("xpath=..").getByTestId("validation-ring");
  await expect(ring).toHaveText("TL");
  await expect(ring, "the target keeps its own tone while pending").toHaveAttribute("data-tone", "info");
  await expectGazeNearEdge(page, "gaze on TL");
  await expectStill(page, "gaze on a target");
  await moveGaze(page, backend, [-400, -400]);
  await expect(gazeNear(page), "gaze off every target").toHaveCount(0);
});

// Rings carry the match; the readout would sit under the fixated ring or the chips.
test("no gaze readout while validation rings show", async ({ page }) => {
  const { backend } = await goLive(page);
  const readout = page.getByTestId("gaze-readout");
  const shape = /^\(\d\.\d{3}, \d\.\d{3}\) · \d+, \d+ mm$/;
  await expect(readout, "1: outside validation").toBeVisible();
  await expect(readout).toHaveText(shape);
  await startEpisode(page);
  await moveGaze(page, backend, targetMm("TL"));
  await expect(rings(page).first(), "2: rings drawn").toBeVisible();
  await expect(gazeNear(page)).toHaveCount(1);
  await expect(readout, "2: recording").toHaveCount(0);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  await expect(rings(page), "3: cancelled").toHaveCount(0);
  await expect(readout, "3: readout returns").toBeVisible();
  await startEpisode(page);
  await completeEpisode(page, backend);
  // 4: Complete leaves the canvas to the task; tile and row carry the verdict.
  await expect(rings(page), "4: no verdict rings").toHaveCount(0);
  await expect(caption(page), "4: no caption").toHaveCount(0);
  await expect(readout, "4: readout").toBeVisible();
  await expect(readout).toHaveText(shape);
  await expect(episodeRows(page).first(), "4: row not pressed").toHaveAttribute("aria-pressed", "false");
  await expect(badges(liveTile(page, "Neon A")), "4: tile badge").toHaveCount(1);
  await expect(badges(episodeRows(page).first()), "4: row badge").toHaveCount(1);
  await showEpisode(page);
  expect(await rings(page).count(), "5: verdict rings on demand").toBeGreaterThanOrEqual(1);
  await expect(readout, "5: verdict").toHaveCount(0);
  await showEpisode(page);
  await expect(rings(page), "5: deselected").toHaveCount(0);
  await expect(readout, "5: readout returns").toBeVisible();
  await expect(readout).toHaveText(shape);
  // 6: verdict selected, validation surface out of view: no ring, so the readout stays.
  await showEpisode(page);
  await expect(rings(page).first(), "6: verdict rings back").toBeVisible();
  // Participant turns to the answer sheet: it holds the pose, the monitor is out of view.
  const [monitor, notInView] = fx.liveStreaming().surfaces;
  const sheet = { ...monitor, surface_overlay: monitor.surface_overlay && { ...monitor.surface_overlay, targets: [] } };
  const away: DeviceLiveState = { ...fx.liveGazeAt([0.43, 0.38]), surfaces: [notInView, sheet], gaze_surface: 1 };
  backend.s.live = () => away;
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: away });
  // The last posed frame is held 500 ms; the next frame after that shows no pose.
  await page.clock.setFixedTime(new Date((await page.evaluate(() => Date.now())) + 1_000));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: away });
  await settle(page, 300);
  await expect(rings(page), "6: no pose, no ring").toHaveCount(0);
  await expect(readout, "6: readout shown").toBeVisible();
});

// A row shown before a retry must not come back when the retry completes.
test("retry does not bring back earlier episode rings", async ({ page }) => {
  const { backend } = await goLive(page);
  const readout = page.getByTestId("gaze-readout");
  backend.s.validationResult = { verdict: "none_matched", warnings: [] };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  expect(await rings(page).count(), "episode 1 shown").toBeGreaterThanOrEqual(1);
  await expect(caption(page), "episode 1 caption").toHaveCount(1);
  backend.s.validationResult = { verdict: "all_matched", warnings: [] };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(episodeRows(page)).toHaveCount(2);
  await expect(rings(page), "no rings").toHaveCount(0);
  await expect(caption(page), "no caption").toHaveCount(0);
  await expect(page.getByTestId("validation-acc-chip"), "no chips").toHaveCount(0);
  await expect(readout, "readout").toBeVisible();
  await expect(page.locator('[data-testid="episode-row"][aria-pressed="true"]'), "no row pressed").toHaveCount(0);
});

// During the nodding step the gaze-near edge and the dashed nod ring
// both show on the nod target, apart, and neither moves.
test("live, validation: nodding step with gaze on the nod target", async ({ page }) => {
  const { backend, cap } = await goLive(page);
  await startEpisode(page);
  // The app says the nodding step is due: the next live state starts it.
  backend.progress = { nod_due: true, nod_due_in_s: 0 };
  await moveGaze(page, backend, targetMm("C"));
  await expect(page.getByText("hold · nod")).toBeVisible();
  const nodRing = page.locator("[data-nod-ring]");
  await expect(nodRing).toBeVisible();
  await expect(gazeNear(page)).toBeVisible();
  await expect(page.getByTestId("gaze-readout"), "H132: no readout under the nod ring").toHaveCount(0);
  await cap.shot("14c-live-validation-nod", "Validation nodding step, gaze on the nod target: dashed nod ring outside the gaze-near edge.", page.getByText("hold · nod"));
  const [a, b] = [(await nodRing.boundingBox())!, (await gazeNear(page).boundingBox())!];
  expect(a.width - b.width, "nod ring and gaze-near edge differ by at least 4 px in width").toBeGreaterThanOrEqual(4);
  // One of the ring's two edges holds 3:1 on any frame brightness (the ring rides scene video) and on the pixel beside it.
  const { edges } = await nodRing.evaluate(edgesOf);
  const dash = edges.find((e) => e.what === "border-top")!;
  const line = edges.find((e) => e.what === "outline")!;
  expect(dash.style, "the ring stays dashed").toBe("dashed");
  expect(line?.style, "a solid outline edge").toBe("solid");
  const best = (bg: number[]) => Math.max(contrast(composite(dash.rgba, bg), bg), contrast(composite(line.rgba, bg), bg));
  for (let i = 0; i < 16; i++) {
    const v = Math.round((i * 255) / 15);
    expect(best([v, v, v, 1]), `nod ring on grey ${v}`).toBeGreaterThanOrEqual(3);
  }
  const beside = await pixelAt(page, a.x - line.width - 2, a.y + a.height / 2);
  expect(best(beside), `nod ring on the painted pixel beside it rgb(${beside.slice(0, 3).join(",")})`).toBeGreaterThanOrEqual(3);
  const label = await paintOne(page.getByText("hold · nod"));
  expect(contrast(label.fg, composite(label.bg, label.under)), "hold · nod label text").toBeGreaterThanOrEqual(4.5);
  await expectStill(page, "nodding step");
});

/** The screen's colour at page point (x, y), read from a 1 px screenshot. */
async function pixelAt(page: Page, x: number, y: number): Promise<number[]> {
  const png = await page.screenshot({ clip: { x: Math.round(x), y: Math.round(y), width: 1, height: 1 } });
  return page.evaluate(async (b64) => {
    const img = new Image();
    img.src = `data:image/png;base64,${b64}`;
    await img.decode();
    const c = document.createElement("canvas");
    c.width = c.height = 1;
    const ctx = c.getContext("2d")!;
    ctx.drawImage(img, 0, 0);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0], d[1], d[2], 1];
  }, png.toString("base64"));
}

// Steps enter the polite status line, per-second ticks never; a restarted episode is announced again.
test("validation steps announce through the status line", async ({ page }) => {
  const { backend } = await goLive(page);
  const line = page.locator("[data-status-line]");
  await line.evaluate((el) => {
    const w = window as unknown as { said: string[] };
    w.said = [];
    new MutationObserver(() => w.said.push(el.textContent ?? "")).observe(el, { childList: true, characterData: true, subtree: true });
  });
  await startEpisode(page);
  await expect(line).toHaveText("Validation 1: points step, look at each point.");
  let now = await page.evaluate(() => Date.now());
  for (let i = 0; i < 3; i++) {
    await page.clock.setFixedTime(new Date((now += 1000)));
    await moveGaze(page, backend, targetMm("TL"));
  }
  await expect(line, "the points step's seconds stay out").toHaveText("Validation 1: points step, look at each point.");
  await page.clock.setFixedTime(new Date((now += 25_000)));
  backend.progress = { nod_due: true, nod_due_in_s: 0 };
  await moveGaze(page, backend, targetMm("C"));
  await expect(page.getByText("hold · nod")).toBeVisible();
  await expect(line).toHaveText("Validation 1: nodding step, shake the head as if saying no.");
  // The nod poll's 1 Hz score ('Timing: N s', 'good k of 2') stays out.
  await expect(page.getByText(/Timing: \d+ s/)).toBeVisible({ timeout: 5_000 });
  await settle(page, 2200);
  await expect(line).toHaveText("Validation 1: nodding step, shake the head as if saying no.");
  // Cancel, then restart at once: a new text, so it is read again.
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(line).toHaveText("");
  await startEpisode(page);
  await expect(line).toHaveText("Validation 2: points step, look at each point.");
  // Measured: said once, then the episode completes itself.
  await page.clock.setFixedTime(new Date((now += 25_000)));
  backend.progress = { nod_due: true, nod_due_in_s: 0 };
  await moveGaze(page, backend, targetMm("C"));
  backend.s.nodMeasured = true;
  await expect.poll(() => page.evaluate(() => (window as unknown as { said: string[] }).said)).toContain("Validation 2: timing measured, completing.");
  const said = await page.evaluate(() => (window as unknown as { said: string[] }).said);
  expect(said.filter((t) => /points step/.test(t)), "each episode's points step announced").toEqual([
    "Validation 1: points step, look at each point.",
    "Validation 2: points step, look at each point.",
  ]);
  expect(said.filter((t) => /Timing:|good \d of 2|\d+ s/.test(t)), "no per-second text").toEqual([]);
});

/** The Neon's head turned `deg` about the camera's y axis (yaw) or x axis
 *  (pitch) from the start pose, gaze on `mm`. */
function headAt(mm: [number, number], axis: "yaw" | "pitch", deg: number): DeviceLiveState {
  const s = gazeAt(mm);
  const th = (deg * Math.PI) / 180;
  const rvec: [number, number, number] = axis === "yaw" ? [0, th, 0] : [th, 0, 0];
  return { ...s, surfaces: s.surfaces!.map((x, i) => (i === 0 ? { ...x, rvec } : x)) };
}
/** One live tick at wall time `t`; the next poll answers it too. */
async function tickAt(page: Page, backend: MockBackend, t: number, state: DeviceLiveState) {
  await page.clock.setFixedTime(new Date(t));
  backend.s.live = () => state;
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state });
}

// Every point looked at and every nod and shake seen, so
// the finish button is Complete in ok, 4.5:1 at rest and hovered; after it
// no validating element remains.
test("live, validation: everything seen, Complete", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  let t = await page.evaluate(() => Date.now());
  // The app ticks every point, the centre last: nodding is due.
  backend.progress = { points_seen: ["TL", "TR", "BR", "BL", "C"], nod_due: true, nod_due_in_s: 0 };
  await tickAt(page, backend, (t += 400), headAt(targetMm("C"), "yaw", 0));
  await expect(page.getByText("hold · nod")).toBeVisible();
  // Every shake and nod seen.
  backend.progress = { ...backend.progress, shakes: 3, nods: 3 };
  await tickAt(page, backend, (t += 40), headAt(targetMm("C"), "pitch", 0));
  await settle(page, 300);
  const finish = page.locator("[data-finish]");
  await expect(finish).toHaveText("Complete");
  await expect(finish).toHaveAttribute("data-tone", "ok");
  await expect(finish).toHaveAttribute("data-tone-role", "action");
  await expectActionAA(finish, "Complete");
  const validating = page.locator("[data-validating-line]");
  await expect(validating).toHaveCount(2);
  await finish.click();
  await settle(page, 300);
  await expect(validating).toHaveCount(0);
  await expect(page.locator('[data-tone="info"]').filter({ hasText: /validating/i })).toHaveCount(0);
});

// The full-screen surface-lost warning does not pulse.
test("live, validation: surface lost", async ({ page }) => {
  const { backend, cap } = await goLive(page);
  await startEpisode(page);
  // Past the pose grace, the validation surface without a pose.
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 2_000));
  backend.progress = { nod_due_in_s: 18 };
  backend.s.live = () => fx.liveNothingJudged();
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveNothingJudged() });
  await settle(page, 300);
  const heading = page.getByRole("heading", { name: "Surface not detected: validation is recording data loss" });
  // The warning covers the whole canvas and is topmost over
  // the overlay grid (notice column, REC pill, pose caption).
  const warn = page.getByTestId("pose-lost-warning");
  const [wb, gb] = [(await warn.boundingBox())!, (await page.locator("[data-live-overlays]").boundingBox())!];
  for (const k of ["x", "y", "width", "height"] as const) expect(Math.abs(wb[k] - gb[k]), `warning ${k} is the canvas's`).toBeLessThanOrEqual(1);
  for (const slot of ['[data-slot="notices"]', "[data-rec-overlay]", '[data-testid="pose-caption"]', "[data-live-overlays]"]) {
    const top = await page.locator(slot).evaluate((el) => {
      const r = el.getBoundingClientRect();
      const hit = document.elementFromPoint(r.x + r.width / 2, r.y + Math.min(r.height / 2, 8));
      return !!hit?.closest('[data-testid="pose-lost-warning"]');
    });
    expect(top, `the warning is over ${slot}`).toBe(true);
  }
  await cap.shot("14d-live-validation-surface-lost", "Validation episode recording while the validation surface is not detected: full-screen data-loss warning.", heading);
  await expectStill(page, "surface lost");
});

test("every verdict has its own word", async ({ page }) => {
  const { cap } = await openSessions(page, { validationEpisodes: everyVerdictEpisodes });
  await openFirstValidation(page);
  await settle(page);
  const all = badges(page.getByRole("dialog"));
  await expect(all).toHaveCount(EVERY_VERDICT.length);
  const words: string[] = [];
  for (const [k, [verdict, matched, tone]] of EVERY_VERDICT.entries()) {
    const b = all.nth(k);
    const text = ((await b.textContent()) ?? "").replace(/\s+/g, " ").trim();
    expect(text.startsWith(`${matched}/5 · `), `${verdict}: "${text}"`).toBe(true);
    const word = text.slice(`${matched}/5 · `.length);
    expect(word.length, `${verdict} has a word`).toBeGreaterThan(0);
    words.push(word);
    await expect(b, verdict).toHaveAttribute("data-tone", tone);
  }
  expect(new Set(words).size, `words: ${words.join(", ")}`).toBe(EVERY_VERDICT.length);
  expect(await dialogContrast(page)).toEqual([]);
  await settle(page, 300);
  await cap.shot("23b-validation-verdicts", "Recorded episode list with one episode per verdict: each badge reads its fraction and its own word.", page.getByRole("dialog", { name: "Validation episodes" }));
  // One fail verdict opened: its verdict line and tiles pass contrast too.
  await page.getByTitle("Open this episode's full detail").nth(6).click();
  await settle(page);
  await expect(page.getByTestId("episode-verdict")).toContainText("unusable");
  expect(await dialogContrast(page)).toEqual([]);
});

// The cue is the episode device's gaze: another tracker's gaze is not that episode's, even with its own running.
test("live, validation: gaze-near cue only on the episode's tracker", async ({ page }) => {
  const { backend } = await goLive(page, fx.twoTrackers());
  await startEpisode(page);
  await liveTile(page, "G3 lab").click();
  await settle(page, 300);
  await startEpisode(page);
  backend.progressOf.set(fx.g3.device_id, { gaze_target: null });
  await moveGaze(page, backend, targetMm("TL"));
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: gazeAt(targetMm("TL")) });
  await settle(page, 300);
  await expect(rings(page), "G3 canvas draws its targets").not.toHaveCount(0);
  await expect(gazeNear(page), "G3 selected: the Neon's gaze target is not its cue").toHaveCount(0);
  await liveTile(page, "Neon A").click();
  await settle(page, 300);
  await expect(gazeNear(page), "Neon A selected: its own cue").toHaveCount(1);
});

test("a failed or cancelled validation leaves no verdict", async ({ page }) => {
  const { backend } = await goLive(page, { validationCompleteRejects: true });
  await startEpisode(page);
  // The gaze-near edge goes with the episode, failed or cancelled.
  await moveGaze(page, backend, targetMm("TL"));
  await expect(gazeNear(page), "gaze on a target while recording").toHaveCount(1);
  await completeEpisode(page, backend);
  await expect(toasts(page).filter({ hasText: "Validation complete failed" })).toHaveCount(1);
  // No episode completed, so nothing is judged on the canvas.
  await expect(rings(page)).toHaveCount(0);
  await expect(page.getByTestId("validation-acc-chip")).toHaveCount(0);
  await moveGaze(page, backend, targetMm("TL"));
  await expect(gazeNear(page), "no gaze-near edge after a failed episode").toHaveCount(0);
  await expect(badges(page)).toHaveCount(0);
  await expect(episodeRows(page)).toHaveCount(0);
  // The backend ended the episode when it failed (`validation_complete`
  // drains the capture before scoring), so the device is out of flight and
  // a new episode is the way on (no episode stuck in flight in the GUI).
  await expect(page.getByRole("button", { name: /^(Complete|Finish early)$/ })).toHaveCount(0);
  backend.s.validationCompleteRejects = false;
  // An absent toast must not pass by expiring before the check.
  await holdToasts(page, true);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await expect(episodeRows(page)).toHaveCount(1);
  await expect(badges(liveTile(page, "Neon A"))).toHaveCount(1);
  await expect(badges(episodeRows(page))).toHaveCount(1);
  // It passed: no toast, no caption, its rings read pass, nothing to disclose.
  await expect(toasts(page).filter({ hasText: /Timing checked/ }), "usable timing raises no toast").toHaveCount(0);
  await holdToasts(page, false);
  await expect(caption(page)).toHaveCount(0);
  await expect(ringsIn(page, "pass")).not.toHaveCount(0);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expect(page.getByTestId("episode-warnings")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await settle(page);
  // A failed second episode is captioned until a new one records. One
  // target missed: after the cancel it reads fail, the rest unreliable.
  backend.s.validationResult = { verdict: "points_step_short", warnings: [SHORT_STEP], device: fx.deviceMetrics("Neon A", false) };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await expect(caption(page)).toBeVisible();
  await startEpisode(page);
  await expect(caption(page)).toHaveCount(0);
  // Cancel: no badge, record or caption of its own.
  await moveGaze(page, backend, targetMm("TL"));
  await expect(gazeNear(page), "gaze on a target before the cancel").toHaveCount(1);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  await expect(gazeNear(page), "no gaze-near edge after a cancel").toHaveCount(0);
  await expect(toasts(page).filter({ hasText: "validation episode cancelled" })).toHaveCount(1);
  await expect(episodeRows(page)).toHaveCount(2);
  await expect(badges(liveTile(page, "Neon A"))).toHaveCount(1);
  await expect(badges(episodeRows(page))).toHaveCount(2);
  // After the cancel its row shows the last completed episode under
  // the one rule, and its detail agrees with them.
  await expect(rings(page), "a start cleared the shown row").toHaveCount(0);
  await showEpisode(page);
  await expect(ringsIn(page, "pending")).toHaveCount(0);
  await expect(ringsIn(page, "unreliable")).toHaveCount(4);
  await expect(ringsIn(page, "fail")).toHaveCount(1);
  const canvas = await canvasStates(page);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expectDetailMatchesCanvas(page, canvas, "after cancel");
});

test("each device's episode keeps its own warnings", async ({ page }) => {
  const journal = "Journal write failed: ui-review mock";
  const { backend } = await goLive(page, {
    devices: [{ ...fx.neon }, { ...fx.g3 }],
    validationResult: { verdict: "points_step_short", warnings: [journal, SHORT_STEP] },
  });
  await startEpisode(page);
  await completeEpisode(page, backend);
  // The second device passes with nothing to say.
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: { ...fx.deviceMetrics("G3 lab", true), device_id: fx.g3.device_id } };
  await liveTile(page, "G3 lab").click();
  await settle(page);
  await startEpisode(page);
  await completeEpisode(page, backend, fx.g3.device_id);
  await showEpisode(page);
  await expect(badges(liveTile(page, "G3 lab"))).toContainText("passed");
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expect(page.getByTestId("episode-warnings")).toHaveCount(0);
  await expect(page.getByRole("dialog")).not.toContainText(SHORT_STEP);
  await page.keyboard.press("Escape");
  await settle(page);
  await liveTile(page, "Neon A").click();
  await settle(page);
  await episodeRows(page).first().click();
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expect(page.getByTestId("episode-warnings")).toContainText("Warnings at completion (1)");
  await expect(page.getByTestId("episode-verdict-sentence")).toHaveText(SHORT_STEP);
});

// The verdict caption never covers the link-loss banner.
test("the verdict caption stacks under the link-loss banner", async ({ page }) => {
  const { backend } = await goLive(page, {
    devices: [{ ...fx.neon }, { ...fx.g3 }],
    validationResult: { verdict: "points_step_short", warnings: [SHORT_STEP] },
  });
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  const silent = fx.liveStreaming({ kind: "silent", seconds: 6 });
  backend.s.live = (id) => (id === fx.g3.device_id ? silent : fx.liveStreaming());
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: silent });
  await settle(page, 600);
  for (const size of [{ width: 1440, height: 900 }, { width: 1024, height: 700 }]) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const banner = await page.getByTestId("link-lost-banner").boundingBox();
    const box = await caption(page).boundingBox();
    expect(banner && box, "banner and caption both shown").toBeTruthy();
    const apart =
      box!.y >= banner!.y + banner!.height || box!.y + box!.height <= banner!.y ||
      box!.x >= banner!.x + banner!.width || box!.x + box!.width <= banner!.x;
    expect(apart, `${size.width}x${size.height}: caption clear of the banner`).toBe(true);
  }
  // The link-lost banner dot does not pulse.
  await expectStill(page, "link-loss banner");
});

// ── Named overlay slots on the live canvas, live toasts in a top-bar line ──

// No timing text says "continue" after a fail.
test("timing never says continue unless the episode passed", async () => {
  const { lagView } = await import("../../app/lib/validation/scene-timing");
  const statuses = ["good", "fair", "imprecise", "out_of_range", "no_head_motion", "no_still_gaze", "unavailable"] as const;
  const lag = fx.deviceMetrics("Neon A", true).lag!;
  for (const status of statuses) {
    const v = lagView({ ...lag, status }, lagUsable[status], -22, "Monitor", false);
    for (const t of [v.chip ?? "", v.sentence, v.detail ?? ""]) expect(t, `${status}: ${t}`).not.toMatch(/continue/i);
  }
  expect(lagView({ ...lag, status: "good" }, true, -22, "Monitor", true).sentence).toBe("Timing checked: OK, continue.");
  expect(lagView({ ...lag, status: "fair" }, true, -22, "Monitor", false).sentence).toBe(
    "Timing checked: OK. A slower, longer nod next time makes it more precise.",
  );
  // Sentence follows lag_usable too, so chip and sentence never disagree.
  for (const status of ["good", "fair"] as const) {
    const v = lagView({ ...lag, status }, false, -22, "Monitor", true);
    expect([v.chip, v.sentence], status).toEqual(["Run again", "Timing not measured. Run validation again."]);
  }
});

test("nod line counts to the app good_needed", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  backend.s.nodProgress = { good_needed: 3, good_in_a_row: 1 };
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  const line = page.getByText(/Timing: \d+ s/);
  await expect(line).toContainText("good 1 of 3", { timeout: 5_000 });
  await expect(line).toHaveAttribute("title", /good 3 times in a row/);
  backend.s.nodProgress = { good_needed: 3, good_in_a_row: 0 };
  await expect(line).toContainText("keep nodding", { timeout: 5_000 });
  // The mock never answers measured below the count it needs, as Rust cannot.
  backend.s.nodMeasured = true;
  const measured = (await backend.handle("validation_nod_progress", { episodeId: "ep-live" })) as { good_in_a_row: number; good_needed: number; measured: boolean };
  expect([measured.good_in_a_row, measured.good_needed, measured.measured]).toEqual([3, 3, true]);
});

test("timing chip follows lag_usable: live", async ({ page }) => {
  const lag = fx.deviceMetrics("Neon A", true).lag!;
  const device = (status: "good" | "fair") => ({ ...fx.deviceMetrics("Neon A", true), lag: { ...lag, status } });
  const { backend } = await goLive(page, { validationResult: { verdict: "all_matched", warnings: [], device: device("fair"), lag_usable: false } });
  const chips = page.getByTestId("timing-chip");
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(chips.filter({ hasText: "Run again" })).toHaveCount(1);
  await expect(chips.filter({ hasText: "Timing OK" })).toHaveCount(0);
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: device("good"), lag_usable: true };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(page.getByTestId("episode-row")).toHaveCount(2);
  await expect(chips.filter({ hasText: "Timing OK" })).toHaveCount(0);
  await expect(chips.filter({ hasText: "Run again" })).toHaveCount(1);
  await expect(chips).toHaveCount(1);
});

// The live chip is a status word for warn or rerun only; good lag leaves the verdict badge alone.
test("live timing chip only when it says something", async ({ page }) => {
  const { lagView } = await import("../../app/lib/validation/scene-timing");
  const lag = fx.deviceMetrics("Neon A", true).lag!;
  expect(lagView({ ...lag, status: "good" }, true, -22, "Monitor", true).chip, "good: no chip").toBeNull();
  expect(lagView({ ...lag, status: "fair" }, true, -22, "Monitor", true).chip).toBe("Nod slower");
  expect(lagView(null, false, null, "Monitor", true).chip, "no lag score: no chip, the sentence says it").toBeNull();
  expect(lagView({ ...lag, status: "fair" }, false, -22, "Monitor", true).chip).toBe("Run again");
  const device = (status: "good" | "fair") => ({ ...fx.deviceMetrics("Neon A", true), lag: { ...lag, status } });
  const { backend } = await goLive(page, { validationResult: { verdict: "all_matched", warnings: [], device: device("good"), lag_usable: true } });
  const rows = page.getByTestId("episode-row");
  const chips = page.getByTestId("timing-chip");
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(rows).toHaveCount(1);
  await expect(rows.first().getByTestId("verdict-badge")).toHaveCount(1);
  await expect(chips, "good usable lag: verdict badge only").toHaveCount(0);
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: device("fair"), lag_usable: true };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(rows).toHaveCount(2);
  await expect(chips).toHaveCount(1);
  await expect(chips).toHaveText("Nod slower");
  await expect(chips).toHaveAttribute("data-tone", "warn");
  await expect(chips).toHaveAttribute("data-tone-role", "badge");
  await expect(chips).toHaveAttribute("title", /^Timing checked: OK.*more precise/);
  expect(await chips.getAttribute("title")).toBe(lagView({ ...lag, status: "fair" }, true, -22, "Monitor", true).sentence);
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: device("fair"), lag_usable: false };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(rows).toHaveCount(3);
  const again = chips.filter({ hasText: "Run again" });
  await expect(again).toHaveCount(1);
  await expect(again).toHaveAttribute("data-tone", "neutral");
  await expect(again).toHaveAttribute("title", /^Timing not measured/);
  await expect(chips.filter({ hasText: "Timing OK" })).toHaveCount(0);
  // No lag score: no chip.
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: { ...fx.deviceMetrics("Neon A", true), lag: null }, lag_usable: false };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(rows).toHaveCount(4);
  await expect(chips).toHaveCount(2);
  await expect(chips.filter({ hasText: "Not timed" })).toHaveCount(0);
});

// "Timing corrected" is emerald only beside "Validated.": one predicate for word, data-tone and colour.
test("device tile timing line follows the verdict", async ({ page }) => {
  const { backend } = await goLive(page, { validationResult: { verdict: "points_step_short", warnings: [SHORT_STEP] } });
  const line = liveTile(page, "Neon A").locator('[id$="-val"]');
  const chroma = async () => {
    await page.mouse.move(0, 0);
    const fg = (await paintOne(line)).fg.slice(0, 3);
    return Math.max(...fg) - Math.min(...fg);
  };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(line).toContainText("Timing corrected");
  await expect(line).not.toHaveText(/^Validated\./);
  await expect(line).toHaveAttribute("data-tone", "neutral");
  expect(await chroma(), "failed verdict: slate line").toBeLessThan(40);
  backend.s.validationResult = { verdict: "all_matched", warnings: [] };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(line).toHaveText(/^Validated\. Timing corrected/);
  await expect(line).toHaveAttribute("data-tone", "ok");
  expect(await chroma(), "passed: emerald line").toBeGreaterThan(40);
});

// A blocked Start validation takes its look from the blocked state alone.
test("blocked Start validation carries no tone", async ({ page }) => {
  const { backend } = await goLive(page);
  const start = page.locator("aside").getByRole("button", { name: /^Start validation/ });
  await expect(start).toHaveClass(/bg-emerald-700/);
  await expect(start).toHaveAttribute("data-tone", "ok");
  const streaming = backend.s.live;
  backend.s.live = (id) => (id === fx.neon.device_id ? fx.liveDegraded() : streaming(id));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveDegraded() });
  await settle(page, 300);
  await expect(start).toHaveAttribute("aria-disabled", "true");
  await expect(start).not.toHaveClass(/bg-emerald-700/);
  await expect(start).not.toHaveAttribute("data-tone", /.*/);
  backend.s.live = streaming;
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: streaming(fx.neon.device_id) });
  await settle(page, 300);
  await expect(start).toHaveClass(/bg-emerald-700/);
});

test("mock lag_usable follows the forced device lag", async ({ page }) => {
  const { backend } = await goLive(page);
  const lag = fx.deviceMetrics("Neon A", true).lag!;
  for (const [status, usable] of [["imprecise", false], ["fair", true]] as const) {
    const device = { ...fx.deviceMetrics("Neon A", true), lag: { ...lag, status } };
    backend.s.validationResult = { verdict: "all_matched", warnings: [], device };
    const res = (await backend.handle("validation_complete", { episodeId: "ep-mock" })) as { lag_usable: boolean };
    expect(res.lag_usable, status).toBe(usable);
  }
});

// One focus ring for every control (`app.css` :focus-visible), measured
// on a tab walk from document start. A stop passes with a solid outline
// of at least 2 px, 3:1 against what it is painted on, not clipped by a
// scroller on its containing-block chain. An open dialog traps Tab, so a stop
// behind it is a failure.

test("live episode list shows backend numbers", async ({ page }) => {
  // The backend numbered the first #2 (an earlier episode's scoring failed) and could not journal the second.
  const { backend } = await goLive(page, {
    completeNumbers: [2, null],
    validationResult: { verdict: "some_unmatched", warnings: [], device: fx.deviceMetrics("Neon A", false) },
  });
  const tile = liveTile(page, "Neon A");
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await expect(episodeRows(page)).toHaveCount(1);
  await expect(episodeRows(page).first()).toContainText("#2");
  await expect(tile).toContainText("validation #2");
  await expect(page.getByText("validation #2", { exact: true }).last()).toBeVisible();
  await expect(page.getByRole("button", { name: /full detail/ })).toContainText("Episode #2");
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expect(page.getByRole("dialog", { name: "Validation detail" }).getByRole("heading", { name: "Validation #2" })).toBeVisible();
  await page.keyboard.press("Escape");
  await settle(page);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await expect(episodeRows(page)).toHaveCount(2);
  await expect(episodeRows(page).last()).toContainText("(unnumbered)");
  await expect(tile).toContainText("validation (unnumbered)");
  await expect(page.getByText("validation (unnumbered)", { exact: true })).toHaveCount(2);
  await expect(page.getByRole("button", { name: /full detail/ })).toContainText("Episode (unnumbered)");
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expect(page.getByRole("dialog", { name: "Validation detail" }).getByRole("heading", { name: "Validation (unnumbered)" })).toBeVisible();
  await expect(page.getByText(/#1(?!\d)|#null/)).toHaveCount(0);
});

test("live usable status survives number gap", async ({ page }) => {
  // Journal numbers 1 and 3 (#2's scoring failed), the backend count at 2; then a complete with no journal row.
  const { backend } = await goLive(page, { completeNumbers: [1, 3, null] });
  const usable = liveTile(page, "Neon A").locator("[data-usable]");
  for (const n of ["#1", "#3", "(unnumbered)"]) {
    await startEpisode(page);
    await completeEpisode(page, backend);
    await settle(page, 1200);
    await expect(usable).toContainText(`validation ${n}`);
    await expect(usable, `after ${n}`).toHaveAttribute("data-usable", "true");
  }
});

// An episode in flight when the window reloaded lost its points and nod state; the GUI cancels it, never scores it blind.
test("reload mid-validation cancels the orphaned episode", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  await reloadApp(page);
  await expect(toast(page, "Neon A: validation cancelled when the window reloaded; start it again")).toBeVisible({ timeout: 3000 });
  const cancels = backend.calls.filter((c) => c.cmd === "validation_cancel");
  expect(cancels.map((c) => c.args.episodeId)).toEqual(["ep-live"]);
  expect(String(cancels[0].args.reason)).toMatch(/reloaded/);
  await startEpisode(page);
  expect(backend.count("validation_start"), "a new episode starts").toBe(2);
  await expect(page.locator("[data-validating-line]").first()).toBeVisible();
});

// Complete awaits the status read only; a hung free-disk read never holds the verdict.
test("Complete shows the verdict while the free-disk read hangs", async ({ page }) => {
  const { backend } = await goLive(page);
  backend.s.freeDiskHangsAfter = backend.count("get_free_disk_space");
  await page.waitForTimeout(1500);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(page.locator("[data-status-line]")).toHaveText(/^Validation 1: complete/, { timeout: 3000 });
  await expect(episodeRows(page)).toHaveCount(1);
  await expect(page.locator("[data-validating-line]")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Start validation" })).toBeEnabled();
  // The Stop line updated: the device now has a usable validation.
  await expect(page.getByTestId("stop-no-validation")).toHaveCount(0);
  await expect(page.getByTestId("stop-cancels-validation")).toHaveCount(0);
});

/** The Neon's live state as the app sends it, progress from `backend.progress`. */
async function emitLive(page: Page, backend: MockBackend) {
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  await settle(page, 300);
}

// The GUI holds no cap; nodding starts on the app's `nod_due`, not on the GUI's clock. When the app says it is
// due: `session::episode_progress_tests::nod_due_on_all_points_or_cap`.
test("live, validation: nodding step starts when the app says it is due", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 60_000));
  backend.progress = { nod_due: false, nod_due_in_s: 5 };
  await emitLive(page, backend);
  await expect(page.locator('[data-step="nod"] [data-nod-counters]')).toBeVisible();
  await expect(page.getByText("hold · nod"), "a minute in, the app says not yet").toHaveCount(0);
  backend.progress = { nod_due: true, nod_due_in_s: 0 };
  await emitLive(page, backend);
  await expect(page.getByText("hold · nod")).toBeVisible();
});

test("live, validation: complete gate counts down from the app's nod_due_in_s", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  backend.progress = { nod_due: false, nod_due_in_s: 7 };
  await emitLive(page, backend);
  const finish = page.locator("[data-finish]");
  await expect(finish).toHaveText("Complete (7s)");
  await expect(finish).toBeDisabled();
});

test("live, validation: app progress drives ticks, counters and hint", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  backend.progress = { points_seen: ["TL", "TR"] };
  await emitLive(page, backend);
  await expect(page.getByTitle("point TL looked at")).toBeVisible();
  await expect(page.getByTitle("point TR looked at")).toBeVisible();
  await expect(page.getByTitle("point C not looked at yet")).toBeVisible();
  backend.progress = { points_seen: ["TL", "TR"], nod_due: true, nod_due_in_s: 0, shakes: 2, nods: 1, hint: "slower" };
  await emitLive(page, backend);
  await expect(page.locator('[data-nod-counter="No"]')).toHaveAttribute("title", "No: 2 of 3 head movements seen");
  await expect(page.locator('[data-nod-counter="Yes"]')).toHaveAttribute("title", "Yes: 1 of 3 head movements seen");
  await expect(page.locator('[data-nod-counter="No"] [data-tone=ok]')).toHaveCount(2);
  await expect(page.locator('[data-nod-counter="Yes"] [data-tone=ok]')).toHaveCount(1);
  await expect(page.getByText("Slower, please")).toBeVisible();
});

// The 1 Hz `getLiveState` fallback carries no progress: it must not blank what the event showed.
test("live, validation: poll reply without episode keeps ticks", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  backend.progress = { points_seen: ["TL"], hint: "eyes" };
  await emitLive(page, backend);
  await expect(page.getByTitle("point TL looked at")).toBeVisible();
  await settle(page, 2200);
  await expect(page.getByTitle("point TL looked at"), "ticks survive the poll").toBeVisible();
});

const statusLine = (page: Page) => page.locator("[data-status-line]");
const BATTERY = "Neon A: phone battery at 12%; charge it before the next participant";

test("a passed validation raises no toast; an earlier warning stays newest", async ({ page }) => {
  const { backend } = await goLive(page);
  await clearToasts(page);
  await pushToast(page, "warn", BATTERY, true);
  // Held: an echo toast must not pass the checks by expiring first.
  await holdToasts(page, true);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(badges(liveTile(page, "Neon A"))).toContainText("passed");
  await expect(toasts(page), "only the earlier warning is announced").toHaveCount(1);
  await expect(toasts(page).filter({ hasText: /Timing|complete|started/ })).toHaveCount(0);
  await expect(toastLine(page).locator("[data-toast-text]")).toHaveText(BATTERY);
  await expect(toastLine(page).locator("[data-toast-more]")).toHaveCount(0);
});

test("unscored timing raises one warn toast", async ({ page }) => {
  const { backend } = await goLive(page, {
    validationResult: { verdict: "all_matched", warnings: [], device: { ...fx.deviceMetrics("Neon A", true), lag: null } },
  });
  await clearToasts(page);
  await holdToasts(page, true);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(toastLine(page).locator("[data-toast-text]")).toHaveText("Neon A: Timing was not scored for this episode.");
  await expect(toastLine(page)).toHaveAttribute("data-level", "warn");
  await expect(toastLine(page).locator("[data-toast-more]")).toHaveCount(0);
});

test("timing to run again raises one warn toast", async ({ page }) => {
  const { backend } = await goLive(page, {
    validationResult: { verdict: "all_matched", warnings: [], device: fx.deviceMetrics("Neon A", false) },
  });
  await clearToasts(page);
  await holdToasts(page, true);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(toastLine(page).locator("[data-toast-text]")).toHaveText(
    "Neon A: Timing not measured. Run validation again; nod a little slower and bigger.",
  );
  await expect(toastLine(page)).toHaveAttribute("data-level", "warn");
  await expect(toastLine(page).locator("[data-toast-more]")).toHaveCount(0);
});

test("status line announces the completed episode", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(statusLine(page)).toHaveText("");
  await startEpisode(page);
  await completeEpisode(page, backend);
  // The backend numbers per device and a cancelled episode consumes none: same number as the row.
  await expect(statusLine(page)).toHaveText("Validation 1: complete, 5/5 targets matched.");
  await expect(episodeRows(page)).toHaveCount(1);
  await expect(episodeRows(page).first()).toContainText("1");
  // A verdict that starts with a capital reads lowercase mid-sentence.
  backend.s.validationResult = { verdict: "none_matched", warnings: [] };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(statusLine(page)).toHaveText("Validation 2: complete, no target matched: the episode is unusable.");
});

test("cancel after a completed episode announces no completion", async ({ page }) => {
  const { backend } = await goLive(page);
  await statusLine(page).evaluate((el) => {
    const w = window as unknown as { said: string[] };
    w.said = [];
    new MutationObserver(() => w.said.push(el.textContent ?? "")).observe(el, { childList: true, characterData: true, subtree: true });
  });
  const said = () => page.evaluate(() => (window as unknown as { said: string[] }).said);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(statusLine(page)).toHaveText("Validation 1: complete, 5/5 targets matched.");
  const mark = (await said()).length;
  await startEpisode(page);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  await expect(statusLine(page)).toHaveText("");
  await expect(toasts(page).filter({ hasText: "validation episode cancelled" })).toHaveCount(1);
  expect((await said()).slice(mark).filter((t) => /: complete,/.test(t)), "no completion read after the cancel").toEqual([]);
  // A Complete that fails ends the episode too, and says only the error.
  backend.s.validationCompleteRejects = true;
  const mark2 = (await said()).length;
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(toasts(page).filter({ hasText: "Validation complete failed" })).toHaveCount(1);
  await expect(statusLine(page)).toHaveText("");
  expect((await said()).slice(mark2).filter((t) => /: complete,/.test(t)), "no completion read after the failed Complete").toEqual([]);
});

test("completed episode on non-selected device raises one toast naming it", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  await startEpisode(page);
  // Neon A reaches its nodding step, then G3 lab starts and takes the selection.
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  await settle(page, 300);
  await liveTile(page, "G3 lab").click();
  await settle(page);
  await startEpisode(page);
  await clearToasts(page);
  await holdToasts(page, true);
  backend.s.nodMeasured = true;
  await expect(toasts(page).filter({ hasText: "Validation 1, Neon A: complete, 5/5 targets matched." })).toHaveCount(1, { timeout: 8000 });
  await expect(page.locator("[data-toast]").filter({ hasText: "Validation 1, Neon A: complete, 5/5 targets matched." }).first()).toHaveAttribute("data-level", "info");
  await settle(page, 1500);
  await expect(toasts(page).filter({ hasText: "Validation 1, Neon A: complete" })).toHaveCount(1);
  await expect(statusLine(page)).toContainText("G3 lab");
});

test("completed episode on non-selected device raises one toast naming it, journal row refused", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  backend.s.completeNumbers = [null];
  await startEpisode(page);
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  await settle(page, 300);
  await liveTile(page, "G3 lab").click();
  await settle(page);
  await startEpisode(page);
  await clearToasts(page);
  await holdToasts(page, true);
  backend.s.nodMeasured = true;
  await expect(toasts(page).filter({ hasText: "Neon A: validation complete, 5/5 targets matched." })).toHaveCount(1, { timeout: 8000 });
  await expect(page.locator("[data-toast]").filter({ hasText: "Neon A: validation complete, 5/5 targets matched." }).first()).toHaveAttribute("data-level", "info");
  await expect(toasts(page).filter({ hasText: "Validation, Neon A" })).toHaveCount(0);
});

test("selected device completion names the device on the status line", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  await liveTile(page, "G3 lab").click();
  await settle(page);
  await startEpisode(page);
  await expect(statusLine(page)).toContainText("Validation 1, G3 lab: ");
  await completeEpisode(page, backend, 2);
  await expect(statusLine(page)).toHaveText("Validation 1, G3 lab: complete, 5/5 targets matched.");
});

// A link gone silent mid-episode is a data gap the operator must see.
test("a silent link mid-episode shows the stall line", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  const silent = fx.liveStreaming({ kind: "silent", seconds: 6 });
  backend.s.live = () => silent;
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: silent });
  const line = page.getByText("stopped streaming: the episode has a data gap");
  await expect(line).toContainText(fx.neon.label);
  await expect(line).toHaveAttribute("data-tone", "warn");
});
