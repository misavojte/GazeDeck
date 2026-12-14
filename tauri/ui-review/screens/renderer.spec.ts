import { test, expect, goLive, liveTile } from "./gui";
import type { Page } from "@playwright/test";
import * as fx from "../fixtures";
import { decodePng, AA_NOISE, type Pixels } from "../png";
import type { DeviceLiveState } from "../../app/lib/types";

// The live canvas draws through `FrameRenderer` (WebGL2), the one renderer every webview runs. These read its pixels:
// the rest of the suite only reads the DOM around it.

const canvasShot = async (page: Page): Promise<Pixels> =>
  decodePng(await page.locator("[data-live-canvas]").screenshot());

/** Pixels within AA_NOISE of `rgb` on every channel. */
function countRgb(px: Pixels, [r, g, b]: readonly [number, number, number]): number {
  let n = 0;
  for (let i = 0; i < px.width * px.height; i++) {
    const o = i * px.channels;
    if (Math.abs(px.data[o] - r) <= AA_NOISE && Math.abs(px.data[o + 1] - g) <= AA_NOISE && Math.abs(px.data[o + 2] - b) <= AA_NOISE) n++;
  }
  return n;
}

/** Share of pixels that are the mock scene video: neutral gray, `sceneFrame` writes 70/76 (backend.ts). */
function grayShare(px: Pixels): number {
  let n = 0;
  for (let i = 0; i < px.width * px.height; i++) {
    const o = i * px.channels;
    const r = px.data[o], g = px.data[o + 1], b = px.data[o + 2];
    if (Math.abs(r - g) <= 2 && Math.abs(g - b) <= 2 && r >= 62 && r <= 84) n++;
  }
  return n / (px.width * px.height);
}

// LiveCanvas.svelte overlay colours (0-1 floats there).
const GREEN = [52, 211, 153] as const; // accepted surface outline
const ROSE = [239, 68, 68] as const; // gaze crosshair
const YELLOW = [251, 191, 36] as const; // forward-blur outline

/** One-surface study, no detected tags: tag quads and digits share the accepted green, so green comes only from the
 *  surface outline. */
const oneSurface = (blur: boolean): DeviceLiveState => {
  const s = { ...fx.liveOneSurface(), detected_tags: [] };
  return blur ? { ...s, surfaces: [{ ...s.surfaces[0], pose_forward_blur: true }] } : s;
};

test("live canvas draws scene video and outline colours", async ({ page }) => {
  let blur = false;
  await goLive(page, {
    activeProfileId: fx.profilePilot.id,
    live: () => oneSurface(blur),
    windowSurfaces: () => [fx.counts(30, 29, 0)],
  });
  const shot = await canvasShot(page);
  const gray = grayShare(shot);
  expect(gray, `scene video gray share ${gray.toFixed(3)} (black video shader draws none)`).toBeGreaterThanOrEqual(0.25);
  const green = countRgb(shot, GREEN);
  expect(green, `accepted outline green px: ${green}`).toBeGreaterThanOrEqual(20);
  const rose = countRgb(shot, ROSE);
  expect(rose, `gaze crosshair rose px: ${rose}`).toBeGreaterThanOrEqual(10);
  expect(countRgb(shot, YELLOW), "no yellow before forward blur").toBeLessThan(20);

  blur = true;
  await expect.poll(async () => countRgb(await canvasShot(page), YELLOW), "forward-blur outline yellow px").toBeGreaterThanOrEqual(20);
});

test("no WebGL2: live view says so, not a black box", async ({ page }) => {
  await page.addInitScript(() => {
    const get = HTMLCanvasElement.prototype.getContext;
    // @ts-expect-error overload set narrowed to one signature here
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, id: string, opts?: unknown) {
      return id === "webgl2" ? null : get.call(this, id, opts);
    };
  });
  await goLive(page, {
    activeProfileId: fx.profilePilot.id,
    live: () => fx.liveOneSurface(),
    windowSurfaces: () => [fx.counts(30, 29, 0)],
  });
  const notice = page.getByTestId("live-renderer-error");
  await expect(notice).toBeVisible();
  await expect(notice).toHaveText(/Live view unavailable/);
  // The rest of the live screen still works.
  await expect(liveTile(page, "Neon A")).toBeVisible();
});

test("live view remount frees WebGL context", async ({ page }) => {
  // Keep every context reachable: GC would otherwise free a leaked one and hide the leak. Each unmounted one must
  // then be lost by `destroy()`.
  await page.addInitScript(() => {
    const made: WebGL2RenderingContext[] = [];
    (window as unknown as { __gl: WebGL2RenderingContext[] }).__gl = made;
    const get = HTMLCanvasElement.prototype.getContext;
    // @ts-expect-error overload set narrowed to one signature here
    HTMLCanvasElement.prototype.getContext = function (this: HTMLCanvasElement, id: string, opts?: unknown) {
      const c = get.call(this, id, opts);
      if (id === "webgl2" && c && !made.includes(c as WebGL2RenderingContext)) made.push(c as WebGL2RenderingContext);
      return c;
    };
  });
  // Broadcast-only: Stop returns to Start (no saved summary), so each cycle unmounts and remounts the live canvas.
  const bcast = fx.broadcastOnlyProfile;
  await goLive(page, { profiles: [bcast], activeProfileId: bcast.id, live: () => fx.liveStreaming() });
  const canvas = page.locator("[data-live-canvas]");
  const stop = page.getByRole("button", { name: /Stop broadcast/ });
  const start = page.getByRole("button", { name: /Start broadcast/ });
  for (let i = 0; i < 3; i++) {
    await stop.click();
    await expect(canvas).toHaveCount(0);
    await start.click();
    await expect(canvas).toBeVisible({ timeout: 20_000 });
  }
  // Polled: the mounted canvas makes its context one animation frame after it shows. A leaked context is never
  // lost later, so a leak keeps the count above 1 and the poll times out.
  const live = () => page.evaluate(() =>
    (window as unknown as { __gl: WebGL2RenderingContext[] }).__gl.filter((c) => !c.isContextLost()).length);
  await expect.poll(live, "WebGL2 contexts still held after 3 remounts (only the mounted canvas's may be)").toBe(1);
  await expect.poll(async () => grayShare(await canvasShot(page)), "scene video after 3 remounts").toBeGreaterThanOrEqual(0.25);
});
