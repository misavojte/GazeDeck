import { test, expect, watchMock, open, expectPlainTile, toast, holdToasts, goLive, expectStill, expectWaitSpinner, liveTile, surfaceRow, rowWord, startEpisode, completeEpisode, sessionsTab, reloadApp, stopButton, startButton, sessionRow, floatStack } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { MockBackend } from "../backend";
import { selectionLook } from "../capture";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { twoTrackers, NOT_VALIDATED, GAZE_B_RGB, neonB } from "../fixtures";
import type { DeviceLink, DeviceLiveState, GazeBinOut, PoseBinOut } from "../../app/lib/types";
import { expectInView, expectOneX, expectNoOverflow, atWidths, rowsAtWidths, expectLiveLayout } from "./geometry";
import { contrast, composite, paintOne, cvdDistance, parseRgb, chroma, sameColour } from "./paint";
import type { GazedeckTestHook } from "../../app/lib/shell/test-hook";

// Every start entry point names its device and passes its id.
/** The tile's "Validate <label>" action, beside (never inside) the tile. */
const tileAction = (page: Page, label: string) => page.getByRole("button", { name: `Validate ${label}`, exact: true });
/** The deviceId of every validation_start the GUI sent, in order. */
const startedIds = (backend: MockBackend) => backend.calls.filter((c) => c.cmd === "validation_start").map((c) => c.args.deviceId as number);
/** The panel's heading suffix naming the device it shows. */
const panelNames = (page: Page, label: string) => page.locator("aside div:has(> h2)", { hasText: /^Validation/ }).getByText(`· ${label}`, { exact: true });
/** The Validation panel's heading line. */
const panelLabel = (page: Page) => page.locator("aside div:has(> h2)", { hasText: /^Validation/ }).first();
/** The telemetry strip's caption ("last 60 s", named when there is a choice). */
const stripLabel = (page: Page) => page.getByText(/^last 60 s/);
/** The telemetry strip's fold toggle. */
const chartsToggle = (page: Page) => page.getByRole("button", { name: "Charts", exact: true });
/** The telemetry strip's root, by hook: DOM depth would narrow silently when a wrapper is added. */
const telemetryStrip = (page: Page) => page.locator("[data-telemetry-strip]");
/** The tile frame computes the SELECTED ring (box-shadow). */
const hasRing = async (tile: Locator) => (await tile.evaluate(selectionLook)).ring;
/** Backend reports a device active or not; the 1 Hz status poll applies it. */
const setActive = (backend: MockBackend, id: number, active: boolean) => {
  backend.s.devices.find((d) => d.device_id === id)!.active = active;
};
/** The tile inset parts (card token, well, gap) set at run time on the device list root, so only its tiles see them (`null` = the list's own values). */
const setTileInset = (page: Page, v: { border: string; padX: string; well: string; gap: string } | null) =>
  page.locator("[data-device-list]").first().evaluate((el, v) => {
    const s = (el as HTMLElement).style;
    const d = el as HTMLElement & { insetStyle?: string };
    d.insetStyle ??= el.getAttribute("style") ?? "";
    if (v === null) el.setAttribute("style", d.insetStyle);
    else for (const [k, x] of [["--card-border", v.border], ["--card-pad-x", v.padX], ["--tile-well", v.well], ["--tile-gap", v.gap]]) s.setProperty(k, x);
  }, v);
/** Every inset part changed at once. */
const WIDE_INSET = { border: "3px", padX: "1.5rem", well: "1.5rem", gap: "0.75rem" };
/** Keyboard focus is somewhere, not dropped on `body`. */
const focusNotOnBody = (page: Page) => page.evaluate(() => document.activeElement !== null && document.activeElement !== document.body);

/** With two trackers the tiles are the selector; the ring and both
 *  labels name the selected one. */
async function expectSelected(page: Page, label: string, other: string, at: string) {
  await expect(liveTile(page, label), at).toHaveAttribute("aria-pressed", "true");
  await expect(liveTile(page, other), at).toHaveAttribute("aria-pressed", "false");
  expect(await hasRing(liveTile(page, label)), `${at}: ${label} ring`).toBe(true);
  expect(await hasRing(liveTile(page, other)), `${at}: ${other} no ring`).toBe(false);
  await expect(panelLabel(page), at).toHaveText(new RegExp(`^Validation\\s*· ${label}$`));
  await expect(stripLabel(page), at).toHaveText(`last 60 s · ${label}`);
}

/** No tile is a control and no label names a device. */
async function expectNoSelector(page: Page, at: string) {
  await expect(page.locator("aside [data-device-tile][aria-pressed]"), `${at}: no aria-pressed tile`).toHaveCount(0);
  await expect(page.locator("aside button[data-device-tile]"), `${at}: no tile button`).toHaveCount(0);
  for (const t of await page.locator("aside [data-device-tile]").all()) expect(await hasRing(t), `${at}: no ring`).toBe(false);
  await expect(panelLabel(page), at).toHaveText(/^Validation\s*$/);
  await expect(stripLabel(page), at).toHaveText("last 60 s");
}

test("live, validation: the start button names its device", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  const start = (label: string) => page.getByRole("button", { name: `Start validation on ${label}`, exact: true });
  await expect(start("Neon A")).toBeVisible();
  await expectSelected(page, "Neon A", "G3 lab", "two trackers, first");
  await liveTile(page, "G3 lab").click();
  await expectSelected(page, "G3 lab", "Neon A", "G3 clicked");
  await liveTile(page, "Neon A").click();
  await expectSelected(page, "Neon A", "G3 lab", "Neon A clicked back");
  await start("Neon A").click();
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([fx.neon.device_id]);
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  await liveTile(page, "G3 lab").click();
  await expect(start("G3 lab")).toBeVisible();
  await expect(start("Neon A")).toHaveCount(0);
  await start("G3 lab").click();
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([fx.neon.device_id, fx.g3.device_id]);
  await expect(panelNames(page, "G3 lab")).toBeVisible();
});

test("live, validation: the start button names its device, one tracker", async ({ page }) => {
  const { backend } = await goLive(page);
  await page.getByRole("button", { name: "Start validation on Neon A", exact: true }).click();
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([fx.neon.device_id]);
  await expect(page.locator("[data-tile-action]")).toHaveCount(0);
});

// A selector tile is named by its device alone; link status, validation line and calibration warning are
// its description, and nothing in either ticks.
test("live: a selector tile is named by its device", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3, calibration_source: "spec_default" }] });
  const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const neon = liveTile(page, "Neon A");
  const g3 = liveTile(page, "G3 lab");
  const check = async (where: string) => {
    for (const [tile, label] of [[neon, "Neon A"], [g3, "G3 lab"]] as const) {
      await expect(tile, `${where}: ${label}`).toHaveAccessibleName(label);
      await expect(tile, `${where}: ${label}`).toHaveAccessibleDescription(/^streaming Not validated yet\./);
      await expect(tile, `${where}: ${label} holds no number`).toHaveAccessibleDescription(/^\D*$/);
      const surface = (await tile.locator("[data-surface-row] > span").first().textContent())!.trim();
      await expect(tile, `${where}: ${label} no surface row`).not.toHaveAccessibleDescription(new RegExp(esc(surface)));
    }
    await expect(g3, where).toHaveAccessibleDescription(/Datasheet camera calibration/);
    await expect(neon, where).not.toHaveAccessibleDescription(/Datasheet/);
  };
  await check("first state");
  // New live numbers change neither.
  for (const id of [fx.neon.device_id, fx.g3.device_id]) {
    await backend.emit("device:live_state", { device_id: id, state: { ...fx.liveStreaming(), gaze_throughput: 123 } });
  }
  await settle(page, 300);
  await check("after a live update");
  await g3.click();
  await expect(g3).toHaveAttribute("aria-pressed", "true");
  await expect(neon).toHaveAttribute("aria-pressed", "false");
  await neon.click();
  await expect(neon).toHaveAttribute("aria-pressed", "true");

  // While validating: the word, never the clock; the same across ticks.
  await startEpisode(page);
  const line = neon.locator("[data-validating-line]");
  await expect(line).toBeVisible();
  await expect(neon).toHaveAccessibleDescription("streaming validating");
  const shown = await line.textContent();
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 2500));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  await expect.poll(() => line.textContent(), { timeout: 5_000 }).not.toBe(shown);
  await expect(neon).toHaveAccessibleDescription("streaming validating");
  await expect(neon).toHaveAccessibleName("Neon A");
  // Done with timing: the timing line is described.
  backend.s.lagAppliedMs = 12;
  await completeEpisode(page, backend, fx.neon.device_id);
  await expect(neon).toHaveAccessibleDescription(/Timing corrected/);
  await expect(neon).toHaveAccessibleDescription(/validation #1/);
  // After a WebView reload only counts are known; the description holds count and outcome.
  backend.setCount(fx.g3.device_id, 2, 0);
  await expect(g3, "counted, none usable").toHaveAccessibleDescription(/2 validations None usable\. Run validation again\./, { timeout: 5_000 });
  backend.setCount(fx.g3.device_id, 2, 1);
  await expect(g3, "counted, one usable").toHaveAccessibleDescription(/2 validations 1 usable/, { timeout: 5_000 });
  await expect(g3, "counted, one usable").not.toHaveAccessibleDescription(/None usable/);
});

// The panel start says what validation checks while the device has none usable; a shown reason replaces it.
test("live, validation: the start says what validation checks", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  const start = page.locator("aside").getByRole("button", { name: /^Start validation/ });
  const help = page.locator("[data-start-help]");
  await expect(help).toHaveText("Validation checks accuracy and timing. Run it before the task.");
  await expect(start).toHaveAccessibleDescription("Validation checks accuracy and timing. Run it before the task.");
  await expect(help).not.toHaveAttribute("data-tone");
  const p = await paintOne(help);
  expect(Math.max(...p.fg.slice(0, 3)) - Math.min(...p.fg.slice(0, 3)), "untoned slate, not amber").toBeLessThan(60);
  // A lost link: its reason in the slot, no help line.
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  const streaming = backend.s.live;
  backend.s.live = (id) => (id === fx.neon.device_id ? { ...streaming(id), link: lost } : streaming(id));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: backend.s.live(fx.neon.device_id) });
  await expect(page.getByText("This tracker's connection is lost. Start validation once it is back.")).toBeVisible();
  await expect(help).toHaveCount(0);
  backend.s.live = streaming;
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: streaming(fx.neon.device_id) });
  await expect(help).toBeVisible();
  // Device A's Complete in flight: B's line stays.
  await startEpisode(page);
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  backend.held.add("validation_complete");
  await page.locator("[data-finish]").click();
  await expect.poll(() => backend.count("validation_complete")).toBeGreaterThan(0);
  await liveTile(page, "G3 lab").click();
  await expect(start).toBeDisabled();
  await expect(help).toBeVisible();
  // A hidden block: AT hears the reason alone, sighted users keep the line.
  await expect(start).toHaveAccessibleDescription("Another validation action is still running. Validate once it has finished.");
  backend.release("validation_complete");
  await expect(start).toBeEnabled({ timeout: 5_000 });
  await expect(help).toBeVisible();
  // A usable episode on G3 lab: the line goes.
  backend.s.lagAppliedMs = 12;
  await start.click();
  await settle(page, 300);
  await completeEpisode(page, backend, fx.g3.device_id);
  await expect(help).toHaveCount(0);
});

test("recorder: a blocked Start reason has no duplicate tooltip", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  const start = page.locator("aside").getByRole("button", { name: /^Start validation/ });
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  const streaming = backend.s.live;
  backend.s.live = (id) => (id === fx.neon.device_id ? { ...streaming(id), link: lost } : streaming(id));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: backend.s.live(fx.neon.device_id) });
  const text = "This tracker's connection is lost. Start validation once it is back.";
  const reason = page.getByText(text);
  await expect(reason).toBeVisible();
  // Shown whole under the button: a title would repeat it on hover and in a screen reader's browse mode.
  await expect(reason).not.toHaveAttribute("title");
  await expect(start).toHaveAttribute("title", text);
});

// The store refuses a start on a device whose episode runs, whoever calls it.
test("validation: a start on a running episode is refused", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  await startEpisode(page);
  await expect(page.locator("[data-validating-row]")).toBeVisible();
  const before = startedIds(backend).length;
  await page.evaluate((d) => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.startValidation(d), fx.neon.device_id);
  await settle(page, 300);
  expect(startedIds(backend)).toHaveLength(before);
});

test("live, one tracker: the tile is no selector", async ({ page }) => {
  // Started on two, G3 then reported inactive: one active tracker.
  const { backend } = await goLive(page, twoTrackers());
  setActive(backend, fx.g3.device_id, false);
  await expect(liveTile(page, "G3 lab")).toHaveCount(0, { timeout: 5_000 });
  await expectNoSelector(page, "one tracker");
  const tile = liveTile(page, "Neon A");
  expect(await tile.evaluate((el) => (el as HTMLElement).tabIndex), "tile not a tab stop").toBeLessThan(0);
  expect(await tile.evaluate((el) => el.querySelectorAll("button, a, [tabindex]:not([tabindex='-1'])").length), "nothing focusable in the tile").toBe(0);
  // Two tiles shown, one inactive (Stop in flight keeps both on screen): still no choice.
  setActive(backend, fx.g3.device_id, true);
  await expect(page.locator("aside button[data-device-tile]")).toHaveCount(2, { timeout: 5_000 });
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
  setActive(backend, fx.g3.device_id, false);
  await expect(page.locator("aside button[data-device-tile]")).toHaveCount(0, { timeout: 5_000 });
  await expect(page.locator("aside [data-device-tile]"), "both tiles still shown").toHaveCount(2);
  await expectNoSelector(page, "two tiles shown, one inactive");
  backend.release("end_session");
});

/** `g3First`: the backend lists G3 before Neon A, so the
 *  fallback `active[0]` is G3, not the device the operator was shown: a
 *  returning or arriving G3 must still not take the view. */
async function selectorGoesAndComes(page: Page, g3First: boolean) {
  const { backend } = await goLive(page, { devices: g3First ? [{ ...fx.g3 }, { ...fx.neon }] : [{ ...fx.neon }, { ...fx.g3 }] });
  const start = (label: string) => page.getByRole("button", { name: `Start validation on ${label}`, exact: true });
  if (g3First) await expectSelected(page, "G3 lab", "Neon A", "two trackers, G3 listed first");
  else await expectSelected(page, "Neon A", "G3 lab", "two trackers");

  // G3 leaves while the Neon tile has keyboard focus, reached by Tab: the fallback's ring shows only after a keyboard focus.
  const neonTile = liveTile(page, "Neon A");
  for (let i = 0; i < 60 && !(await neonTile.evaluate((el) => el === document.activeElement)); i++) await page.keyboard.press("Tab");
  await expect(neonTile).toBeFocused();
  setActive(backend, fx.g3.device_id, false);
  await expect(liveTile(page, "G3 lab")).toHaveCount(0, { timeout: 5_000 });
  await expectNoSelector(page, "G3 left");
  expect(await focusNotOnBody(page), "focus not on body after the Neon tile stopped being a button").toBe(true);
  const ring = await page.evaluate(() => {
    const el = document.activeElement as HTMLElement;
    const cs = getComputedStyle(el);
    return { visible: el.matches(":focus-visible"), style: cs.outlineStyle, width: parseFloat(cs.outlineWidth) };
  });
  expect(ring.visible, "focus fallback matches :focus-visible").toBe(true);
  expect(ring.style, "focus fallback outline").not.toBe("none");
  expect(ring.width, "focus fallback outline width").toBeGreaterThanOrEqual(2);
  await expect(start("Neon A")).toBeVisible();

  // G3 back and picked; it leaves (focused) and returns: the view stays on Neon A.
  setActive(backend, fx.g3.device_id, true);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "false", { timeout: 5_000 });
  await expectSelected(page, "Neon A", "G3 lab", "G3 back, nothing picked");
  await liveTile(page, "G3 lab").click();
  await expectSelected(page, "G3 lab", "Neon A", "G3 picked");
  await expect(start("G3 lab")).toBeVisible();
  await liveTile(page, "G3 lab").focus();
  setActive(backend, fx.g3.device_id, false);
  await expect(liveTile(page, "G3 lab")).toHaveCount(0, { timeout: 5_000 });
  expect(await focusNotOnBody(page), "focus not on body after the focused G3 tile left").toBe(true);
  await expectNoSelector(page, "picked G3 left");
  await expect(start("Neon A")).toBeVisible();
  setActive(backend, fx.g3.device_id, true);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "false", { timeout: 5_000 });
  await expectSelected(page, "Neon A", "G3 lab", "picked G3 returned");
  await expect(start("Neon A")).toBeVisible();
  await liveTile(page, "G3 lab").click();
  await expectSelected(page, "G3 lab", "Neon A", "operator picks G3 again");
  await liveTile(page, "Neon A").click();

  // One tracker, episode on Neon A; G3 arrives mid-episode.
  setActive(backend, fx.g3.device_id, false);
  await expect(liveTile(page, "G3 lab")).toHaveCount(0, { timeout: 5_000 });
  await startEpisode(page);
  setActive(backend, fx.g3.device_id, true);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "false", { timeout: 5_000 });
  await expectSelected(page, "Neon A", "G3 lab", "G3 arrived mid-episode");
  await expect(liveTile(page, "Neon A").locator("[data-validating-line]")).toBeVisible();
  await expect(tileAction(page, "G3 lab"), "no Validate G3 while busy").toHaveCount(0);
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  expect(backend.count("validation_cancel"), "Cancel acted on the running episode").toBe(1);
  const cancelled = backend.calls.find((c) => c.cmd === "validation_cancel")!.args.episodeId as string;
  expect(backend.deviceOfEpisode(cancelled), "Cancel names Neon A's episode").toBe(fx.neon.device_id);
  await expect(liveTile(page, "Neon A").locator("[data-validating-line]")).toHaveCount(0);
  expect(startedIds(backend)).toEqual([fx.neon.device_id]);
}

test("live: the selector goes and comes with the second tracker", async ({ page }) => {
  await selectorGoesAndComes(page, false);
});

test("live: the selector goes and comes with the second tracker, G3 listed first", async ({ page }) => {
  await selectorGoesAndComes(page, true);
});

// The mid-episode gate reads every listed device's episode, whichever tile is selected; an episode whose device
// left the list blocks nothing (its Cancel is out of reach).
test("live: a tracker that arrived mid-episode gets no Validate while another tile is selected", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  const B = neonB().device_id;
  const arrive = async (where: string) => {
    setActive(backend, B, false);
    await expect(liveTile(page, "Neon B"), where).toHaveCount(0, { timeout: 5_000 });
    await startEpisode(page);
    await expect(liveTile(page, "Neon A").locator("[data-validating-line]"), where).toBeVisible();
    setActive(backend, B, true);
    await expect(liveTile(page, "Neon B"), where).toHaveAttribute("aria-pressed", "false", { timeout: 5_000 });
    await settle(page, 300);
    await expect(tileAction(page, "Neon B"), `${where}: Neon B arrived mid-episode, Neon A selected`).toHaveCount(0);
  };
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "true");
  await arrive("first episode");
  await expect(tileAction(page, "G3 lab"), "G3 active at the start keeps its action").toBeVisible();
  await liveTile(page, "G3 lab").click();
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
  await settle(page, 300);
  await expect(tileAction(page, "Neon B"), "G3 selected: Neon A's episode still blocks Neon B").toHaveCount(0);
  await liveTile(page, "Neon A").click();
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "true");
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  expect(backend.count("validation_cancel"), "Cancel acted on Neon A's episode").toBe(1);
  await expect(tileAction(page, "Neon B"), "episode over: Neon B gets its action").toBeVisible({ timeout: 5_000 });

  // Neon A leaves mid-episode: its episode blocks no arrival, no Stop needed.
  await arrive("second episode");
  setActive(backend, fx.neon.device_id, false);
  await expect(liveTile(page, "Neon A")).toHaveCount(0, { timeout: 5_000 });
  await expect(tileAction(page, "Neon B"), "episode's device left: Neon B gets its action").toBeVisible({ timeout: 5_000 });
  expect(backend.count("validation_cancel"), "nothing cancelled the left device's episode").toBe(1);
});

test("live, validation: an unselected tile starts its own device", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  const g3 = liveTile(page, "G3 lab");
  const ask = g3.locator("[data-validation-ask]");
  // The selected G3's Complete, its nodding step started first; then back to Neon A.
  const completeG3 = async (lag: number | null) => {
    backend.s.lagAppliedMs = lag;
    await completeEpisode(page, backend, fx.g3.device_id);
    await liveTile(page, "Neon A").click();
    await settle(page, 300);
  };
  // 1. Not validated yet: the whole line, nothing only in a title, at both widths.
  await expect(ask).toHaveText("Not validated yet.");
  await expect(ask).not.toHaveAttribute("title");
  await atWidths(page, async (width) => {
    const [sw, cw] = await ask.evaluate((e) => [e.scrollWidth, e.clientWidth]);
    expect(sw, `ask line fits at ${width}`).toBeLessThanOrEqual(cw);
  });
  const unvalidatedHeight = (await g3.boundingBox())!.height;
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  // Validate ends one name-line gap left of the link well, also after every inset part changes at run time.
  const actionGap = async (where: string) => {
    const well = (await g3.locator('[data-tone-role="well"]').first().boundingBox())!;
    const act = (await tileAction(page, "G3 lab").boundingBox())!;
    const gap = parseFloat(await g3.locator("[data-name-line]").first().evaluate((el) => getComputedStyle(el).columnGap));
    const right = act.x + act.width;
    expect(Math.abs(well.x - right - gap), `${where}: well left ${well.x}, Validate right ${right}, gap ${gap}`).toBeLessThanOrEqual(1);
    const name = (await g3.locator("[data-device-name]").first().boundingBox())!;
    expect(name.x + name.width, `${where}: name right edge clears Validate left ${act.x}`).toBeLessThanOrEqual(act.x + 0.5);
  };
  await actionGap("at rest");
  await setTileInset(page, WIDE_INSET);
  await settle(page, 100);
  await actionGap("inset parts changed");
  await setTileInset(page, null);
  await settle(page, 100);
  // The action is a sibling of the tile's selection button, not inside it.
  await expect(g3.getByRole("button")).toHaveCount(0);
  // 2. Counted, none usable (episodes scored before a reload).
  backend.setCount(fx.g3.device_id, 1, 0);
  await expect(ask).toHaveText("None usable. Run validation again.", { timeout: 5_000 });
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  // Counted with one usable: the line reports a usable validation.
  backend.setCount(fx.g3.device_id, 1, 1);
  await expect(g3.getByText("1 usable", { exact: true })).toBeVisible({ timeout: 5_000 });
  await expect(ask).toHaveCount(0);
  await expect(tileAction(page, "G3 lab")).toHaveCount(0);
  backend.setCount(fx.g3.device_id, 1, 0);
  await expect(ask).toHaveText("None usable. Run validation again.", { timeout: 5_000 });
  // One click selects G3 lab and starts its episode.
  await tileAction(page, "G3 lab").click();
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([fx.g3.device_id]);
  await expect(g3.locator("[data-validating-line]")).toBeVisible();
  expect((await g3.boundingBox())!.height, "validating line as tall as Not validated yet").toBeCloseTo(unvalidatedHeight, 0);
  await expect(g3).toHaveAttribute("aria-pressed", "true");
  await expect(panelNames(page, "G3 lab")).toBeVisible();
  await expect(page.locator("aside [data-step='points']")).toBeVisible();
  // 3. A nod with no usable timing.
  await completeG3(null);
  await expect(ask).toHaveText("Timing not measured yet. Run validation again.");
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  // 4. Validated: the line reports it, no action.
  await tileAction(page, "G3 lab").click();
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([fx.g3.device_id, fx.g3.device_id]);
  await completeG3(-22);
  await expect(g3.getByText(/Timing corrected/)).toBeVisible();
  await expect(ask).toHaveCount(0);
  await expect(tileAction(page, "G3 lab")).toHaveCount(0);
});

test("live, validation: tile action only where it can act", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  // Selected: the panel's button already offers it.
  await expect(tileAction(page, "Neon A")).toHaveCount(0);
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  // A lost link.
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  const streaming = backend.s.live;
  backend.s.live = (id) => (id === fx.g3.device_id ? { ...streaming(id), link: lost } : streaming(id));
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: backend.s.live(fx.g3.device_id) });
  await expect(tileAction(page, "G3 lab")).toHaveCount(0);
  backend.s.live = streaming;
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: streaming(fx.g3.device_id) });
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  // An episode in flight on the tile's device.
  await tileAction(page, "G3 lab").click();
  await settle(page, 300);
  await liveTile(page, "Neon A").click();
  await settle(page, 300);
  await expect(liveTile(page, "G3 lab").locator("[data-validating-line]")).toBeVisible();
  await expect(tileAction(page, "G3 lab")).toHaveCount(0);
  await liveTile(page, "G3 lab").click();
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  await liveTile(page, "Neon A").click();
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  // While Stop is in flight: no tile action, and no start from the panel either.
  const before = startedIds(backend).length;
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
  await expect(page.locator("[data-tile-action]")).toHaveCount(0);
  await page.getByRole("button", { name: /^Start validation on/ }).click({ force: true });
  await settle(page, 300);
  expect(startedIds(backend)).toHaveLength(before);
  backend.release("end_session");
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  expect(startedIds(backend)).toHaveLength(before);
});

test("live, validation: tile action only where it can act, no targets", async ({ page }) => {
  const plain = {
    ...fx.profileReading,
    id: "7f3c2a10-0000-4000-8000-000000000009",
    name: "No validation study",
    surfaces: fx.profileReading.surfaces.map((s) => ({ ...s, validation_targets: [] })),
  };
  await goLive(page, { ...twoTrackers(), profiles: [plain], activeProfileId: plain.id });
  await expect(liveTile(page, "G3 lab")).toBeVisible();
  await expect(page.locator("[data-tile-action]")).toHaveCount(0);
  // The app runs no validation without targets (`Orchestrator::validates`): no panel start either.
  await expect(page.locator("aside").getByRole("button", { name: /Start validation/ })).toHaveCount(0);
});

// The gate is the app's `validates` (records + validation on + targets), whoever calls the store.
test("live, validation: a store start in a study the app does not validate is refused", async ({ page }) => {
  const off = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-00000000000a", name: "Validation off study", validation_enabled: false };
  const { backend } = await goLive(page, { ...twoTrackers(), profiles: [off], activeProfileId: off.id });
  await expect(page.locator("aside").getByRole("button", { name: /Start validation/ })).toHaveCount(0);
  await page.evaluate((d) => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.startValidation(d), fx.neon.device_id);
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([]);
});

test("live, validation: a double click on the tile action keeps the started device selected", async ({ page }) => {
  const { backend, cap } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  await cap.shot(
    "14e-live-validation-tile-action",
    "Recording with three trackers, none validated: each unselected tile offers its own Validate action.",
    tileAction(page, "G3 lab"),
  );
  const labels = ["Neon A", "G3 lab", "Neon B"];
  // Each tile's box in the sidebar's scrolled content: Start may scroll the
  // panel's step into view, which is not a tile moving.
  const boxes = async () =>
    Promise.all(
      labels.map((l) =>
        liveTile(page, l).evaluate((el) => {
          const sc = el.closest(".overflow-y-auto")!;
          const r = el.getBoundingClientRect();
          const o = sc.getBoundingClientRect();
          return { x: r.left - o.left, y: r.top - o.top + sc.scrollTop, width: r.width, height: r.height };
        }),
      ),
    );
  const before = await boxes();
  await tileAction(page, "G3 lab").dblclick();
  await settle(page, 500);
  expect(startedIds(backend)).toEqual([fx.g3.device_id]);
  // The tiles are the selector: aria-pressed is `selectedDeviceId`.
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "false");
  await expect(liveTile(page, "Neon B")).toHaveAttribute("aria-pressed", "false");
  await expect(panelNames(page, "G3 lab")).toBeVisible();
  await expect(page.locator("aside [data-step='points']")).toBeVisible();
  const after = await boxes();
  for (let i = 0; i < labels.length; i++) {
    expect(after[i], `${labels[i]}'s tile does not move`).toEqual(before[i]);
  }
  // The second click lands on another tile (moved under the pointer): ignored.
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);
  await clickCentre(page, tileAction(page, "Neon B"));
  await settle(page, 300);
  await clickAt(page, liveTile(page, "Neon A"), 2);
  await settle(page, 300);
  await expect(liveTile(page, "Neon B")).toHaveAttribute("aria-pressed", "true");
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "false");
  expect(startedIds(backend)).toEqual([fx.g3.device_id, neonB().device_id]);
});

async function clickCentre(page: Page, loc: Locator, clickCount = 1) {
  const b = (await loc.boundingBox())!;
  await page.mouse.move(b.x + b.width / 2, b.y + b.height / 2);
  await page.mouse.down({ clickCount });
  await page.mouse.up({ clickCount });
}

/** A tile's lower left, clear of its Validate action (top right). */
async function clickAt(page: Page, tile: Locator, clickCount: number) {
  const b = (await tile.boundingBox())!;
  await page.mouse.move(b.x + 16, b.y + b.height - 8);
  await page.mouse.down({ clickCount });
  await page.mouse.up({ clickCount });
}

test("live, validation: a double click on the tile action starts one episode", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  await clickCentre(page, tileAction(page, "Neon B"));
  await settle(page, 300);
  // The second click of the double click, on another tile's action.
  await clickCentre(page, tileAction(page, "G3 lab"), 2);
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([neonB().device_id]);
  await expect(liveTile(page, "Neon B")).toHaveAttribute("aria-pressed", "true");
});

test("live, validation: a click on another tile right after the tile action selects it", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  await clickCentre(page, tileAction(page, "G3 lab"));
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
  await clickAt(page, liveTile(page, "Neon B"), 1);
  await expect(liveTile(page, "Neon B")).toHaveAttribute("aria-pressed", "true");
  expect(startedIds(backend)).toEqual([fx.g3.device_id]);
});

// The panel start and the tile action refuse from one rule, and so does the store.
test("live, validation: the panel start waits for an action in flight", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  const start = page.locator("aside").getByRole("button", { name: /^Start validation/ });
  const viaStore = (id: number) =>
    page.evaluate((d) => (globalThis as unknown as { __gazedeckTest: GazedeckTestHook }).__gazedeckTest.startValidation(d), id);
  const inFlight = "Another validation action is still running. Validate once it has finished.";
  const stopping = "The session is stopping. Validation cannot start now.";

  // A Complete in flight.
  await startEpisode(page);
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  backend.held.add("validation_complete");
  await page.locator("[data-finish]").click();
  await expect.poll(() => backend.count("validation_complete")).toBeGreaterThan(0);
  await liveTile(page, "G3 lab").click();
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
  const before = startedIds(backend).length;
  await expect(start).toBeDisabled();
  await expect(start).toHaveAccessibleDescription(inFlight);
  await expect(tileAction(page, "Neon B")).toHaveAccessibleDescription(inFlight);
  await start.click({ force: true });
  await viaStore(neonB().device_id);
  await settle(page, 300);
  expect(startedIds(backend)).toHaveLength(before);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
  backend.release("validation_complete");
  await expect(start).toBeEnabled({ timeout: 5_000 });
  await start.click();
  await settle(page, 300);
  expect(startedIds(backend).slice(before)).toEqual([fx.g3.device_id]);
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);

  // The operator's own start: no visible "another action" line during its round trip.
  backend.held.add("validation_start");
  await start.click();
  await expect.poll(() => startedIds(backend).length).toBe(before + 2);
  const id = await start.getAttribute("aria-describedby");
  expect(id, "the in-flight reason is the start's description").toBeTruthy();
  const reasonHeight = await page.locator(`[id="${id}"]`).evaluate((e) => e.getBoundingClientRect().height);
  expect(reasonHeight, "the in-flight reason is not shown as text").toBeLessThanOrEqual(1);
  backend.release("validation_start");
  await expect(page.locator("[data-validating-row]")).toBeVisible();
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 300);

  // No device left active: blocked with a reason, never an enabled no-op.
  const active = backend.s.devices.map((d) => d.active);
  for (const d of backend.s.devices) d.active = false;
  await expect(start).toHaveAccessibleDescription("This tracker is not active in this session. Select another to validate.", { timeout: 15_000 });
  await start.click({ force: true });
  await settle(page, 300);
  expect(startedIds(backend)).toHaveLength(before + 2);
  backend.s.devices.forEach((d, i) => (d.active = active[i]));
  await expect(start).toBeEnabled({ timeout: 15_000 });

  // Stop in flight.
  const pressed = await liveTile(page, "G3 lab").getAttribute("aria-pressed");
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
  await expect(start).toHaveAccessibleDescription(stopping);
  await start.click({ force: true });
  await viaStore(neonB().device_id);
  await settle(page, 300);
  expect(startedIds(backend)).toHaveLength(before + 2);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", pressed!);
  backend.release("end_session");
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
});

// The running row's status word never truncates; the gate countdown reads; the nod counters stay together.
test("live, validation: the running row reads in full", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  await startEpisode(page);
  const word = page.locator("[data-validating-row] [data-validating-line]");
  const complete = page.locator("[data-finish]");
  const cancel = page.locator("aside").getByRole("button", { name: "Cancel", exact: true });
  const timer = page.locator("[data-validating-row] [data-validating-timer]");
  const name = page.locator("aside [data-validation-device]");
  const over = (l: Locator) => l.evaluate((e) => e.scrollWidth - e.clientWidth);
  const fits = async (step: string) =>
    atWidths(page, async (w) => {
      await expect(word).toHaveText("Validating");
      expect(await over(word), `${step} at ${w}: 'Validating' truncated`).toBeLessThanOrEqual(0);
      // Status text, not the section label's look.
      const look = await word.evaluate((e) => [getComputedStyle(e).fontSize, getComputedStyle(e).fontWeight, getComputedStyle(e).textTransform]);
      expect(look, `${step} at ${w}: status look`).toEqual(["12px", "500", "none"]);
      await expect(timer).toHaveText(/^\d\d:\d\d:\d\d$/);
      expect(await over(timer), `${step} at ${w}: timer truncated`).toBeLessThanOrEqual(0);
      await expect(name).toHaveText("· Neon A");
      expect(await over(name), `${step} at ${w}: device name truncated`).toBeLessThanOrEqual(0);
      const row = (await page.locator("[data-validating-row]").boundingBox())!;
      const [c, x] = [(await complete.boundingBox())!, (await cancel.boundingBox())!];
      expect(c.y, `${step} at ${w}: Complete below the status`).toBeGreaterThanOrEqual(row.y + row.height - 0.5);
      expect(Math.abs(c.y - x.y), `${step} at ${w}: Complete and Cancel on one row`).toBeLessThanOrEqual(1);
    });
  await fits("points step");
  // The gate countdown reads.
  await expect(complete).toHaveText(/^Complete \(\d+s\)$/);
  const p = await paintOne(complete);
  const ratio = contrast(p.fg, composite(p.bg, p.under));
  expect(ratio, "gate countdown contrast").toBeGreaterThanOrEqual(4.5);

  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  await expect(page.locator("[data-nod-counters]")).toBeVisible();
  await fits("nodding step");
  await atWidths(page, async (w) => {
    const [no, yes] = [
      (await page.locator("[data-nod-counter='No']").boundingBox())!,
      (await page.locator("[data-nod-counter='Yes']").boundingBox())!,
    ];
    expect(Math.abs(no.y - yes.y), `nod counters on one line at ${w}`).toBeLessThanOrEqual(1);
  });
  // A long label may truncate; the status word never does and the title carries the full name.
  const long = "Neon participant room B left";
  backend.s.devices = backend.s.devices.map((d) => (d.device_id === fx.neon.device_id ? { ...d, label: long } : d));
  await expect(name).toHaveAttribute("title", long);
  await atWidths(page, async (w) => {
    expect(await over(word), `long label at ${w}: 'Validating' truncated`).toBeLessThanOrEqual(0);
  });
});

test("live, validation: tile action waits for a validation in flight", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  await startEpisode(page);
  expect(startedIds(backend)).toEqual([fx.neon.device_id]);
  backend.held.add("validation_complete");
  await completeEpisode(page, backend, fx.neon.device_id);
  await expect.poll(() => backend.count("validation_complete")).toBe(1);
  const action = tileAction(page, "G3 lab");
  await expect(action).toBeDisabled();
  await expect(action).toHaveAttribute("title", /Another validation action is still running/);
  await action.click({ force: true });
  await settle(page, 300);
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "true");
  await expect(panelNames(page, "Neon A")).toBeVisible();
  expect(startedIds(backend)).toEqual([fx.neon.device_id]);
  backend.release("validation_complete");
  await expect(action).toBeEnabled({ timeout: 5_000 });
  await action.click();
  await settle(page, 300);
  expect(startedIds(backend)).toEqual([fx.neon.device_id, fx.g3.device_id]);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
});

test("live, validation: a refused tile start names the device", async ({ page }) => {
  const { backend } = await goLive(page, { ...twoTrackers(), validationStartRefusal: "no validation targets: ui-review mock" });
  await tileAction(page, "G3 lab").click();
  await settle(page, 300);
  await expect(toast(page, "G3 lab: validation start failed: no validation targets: ui-review mock").first()).toBeVisible();
  await expect(page.locator("aside [data-validating-line]")).toHaveCount(0);
  await expect(liveTile(page, "G3 lab")).toHaveAttribute("aria-pressed", "true");
  expect(startedIds(backend)).toEqual([fx.g3.device_id]);
});

test("live, validation: a refused tile start names the device, no label", async ({ page }) => {
  await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3, label: "" }], validationStartRefusal: "refused: ui-review mock" });
  await tileAction(page, fx.g3.name).click();
  await settle(page, 300);
  await expect(toast(page, `${fx.g3.name}: validation start failed: refused: ui-review mock`).first()).toBeVisible();
  await expect(toast(page, /^: validation start failed/)).toHaveCount(0);
});

// The current step is scrolled into view on a step change, never on a tick.
test("live, validation: the current step scrolls into view", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await page.setViewportSize({ width: 1024, height: 700 });
  // Three trackers: with two the points step fits above the fold.
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  // The sidebar's scrolling body (a named region only while it overflows).
  const body = page.locator("aside .overflow-y-auto").first();
  const top = () => body.evaluate((el) => el.scrollTop);
  const toTop = () => body.evaluate((el) => (el.scrollTop = 0));
  await settle(page, 1200);
  expect(await top(), "nothing scrolls before Start").toBe(0);
  // Start from the tile at the top: the points step, rendered below the fold,
  // is scrolled fully into view. Without the scroll it stays cut at the
  // bottom with the sidebar at the top.
  await tileAction(page, "G3 lab").click();
  const points = page.locator("aside [data-step='points']");
  await expect(points).toBeInViewport({ ratio: 1 });
  expect(await top(), "Start scrolled the sidebar").toBeGreaterThan(0);
  await toTop();
  await expect(points, "the points step starts below the fold").not.toBeInViewport({ ratio: 1 });
  // The nodding step starts: it comes into view again.
  await expect(page.locator("aside [data-step='nod']")).not.toBeInViewport();
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: fx.liveStreaming() });
  await expect(page.locator("aside [data-step='nod']")).toBeInViewport({ ratio: 1 });
  expect(await top(), "the nodding step scrolled the sidebar").toBeGreaterThan(0);
  // Scrolled up mid-step, the sidebar stays through two nod-progress polls.
  await toTop();
  const polls = backend.count("validation_nod_progress");
  await expect.poll(() => backend.count("validation_nod_progress"), { timeout: 10_000 }).toBeGreaterThanOrEqual(polls + 2);
  await settle(page, 200);
  expect(await top(), "a 1 Hz tick does not scroll").toBe(0);
  // Cancel mid-step: nothing scrolls, nothing throws.
  await page.locator("aside").getByRole("button", { name: "Cancel", exact: true }).dispatchEvent("click");
  await settle(page, 1200);
  await expect(page.locator("aside [data-step]")).toHaveCount(0);
  expect(await top(), "nothing scrolls after Cancel").toBe(0);
  expect(errors).toEqual([]);
});

test("live: no validation is stated once per device", async ({ page }) => {
  await goLive(page, twoTrackers());
  for (const size of [{ width: 1280, height: 800 }, { width: 1024, height: 700 }]) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const at = `${size.width}x${size.height}`;
    for (const label of ["Neon A", "G3 lab"]) {
      await expect(liveTile(page, label).getByText(NOT_VALIDATED), at).toHaveCount(1);
    }
    await expect(page.locator("aside").getByText(/Not validated yet/), at).toHaveCount(2);
    // The panel holds the action and no validation state.
    await expect(page.getByRole("button", { name: "Start validation" }), at).toBeVisible();
    await expect(page.locator("aside [data-notice]"), at).toHaveCount(0);
    await expect(page.getByText(/No validation yet/), at).toHaveCount(0);
  }
});

// "not validated yet" is a state (neutral on the tile) and Stop's consequence is a fact (neutral line, from second 0):
// a healthy recording paints no warn or bad. Only an in-flight episode's cancel line warns.
test.describe("a healthy recording shows no warn", () => {
  // Status tones only: Stop's red is its action fill (data-tone-role action), not a condition; a bar share (fill)
  // is a magnitude beside its row word, which states the condition.
  const toned = (page: Page) =>
    page.locator(':is([data-tone="warn"], [data-tone="bad"]):not([data-tone-role="action"], [data-tone-role="fill"])').filter({ visible: true });
  for (const [name, devices] of [
    ["one tracker", [{ ...fx.neon }]],
    ["two trackers", [{ ...fx.neon }, { ...fx.g3 }]],
    ["three trackers", [{ ...fx.neon }, { ...fx.g3 }, neonB()]],
  ] as const) {
    test(name, async ({ page }) => {
      await goLive(page, { devices: devices.map((d) => ({ ...d })) });
      for (const d of devices) {
        const ask = page.locator(`aside [data-device-tile="${d.device_id}"] [data-validation-ask]`);
        await expect(ask).toHaveText(NOT_VALIDATED);
        await expect(ask).toHaveAttribute("data-tone", "neutral");
      }
      const line = page.getByTestId("stop-no-validation");
      await expect(line).toHaveText(devices.length === 1 ? "Stopping now leaves this recording without a usable validation." : /^Stopping now leaves .+ without a usable validation\.$/);
      await expect(line).toHaveAttribute("data-tone", "neutral");
      await settle(page, 400);
      expect(await toned(page).evaluateAll((els) => els.map((e) => e.outerHTML.slice(0, 160))), "no warn or bad on a healthy live screen").toEqual([]);
    });
  }
  // Stop's line is neutral too (asserted below).
  test("live, validation: not validated yet is neutral on tiles, amber only under Stop", async ({ page }) => {
    await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
    for (const id of [fx.neon.device_id, fx.g3.device_id, neonB().device_id]) {
      await expect(page.locator(`aside [data-device-tile="${id}"] [data-validation-ask]`)).toHaveAttribute("data-tone", "neutral");
    }
    await expect(page.getByTestId("stop-no-validation")).toHaveAttribute("data-tone", "neutral");
    await expect(page.locator('aside [data-tone="warn"][data-tone-role="text"]').filter({ visible: true })).toHaveCount(0);
  });
  test("in-flight episode", async ({ page }) => {
    await goLive(page, twoTrackers());
    await liveTile(page, "Neon A").click();
    await startEpisode(page);
    const cancel = page.getByTestId("stop-cancels-validation");
    await expect(cancel).toHaveText("Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation.");
    await expect(cancel).toHaveAttribute("data-tone", "warn");
    // The cancel sentence carries the leave clause: no second, neutral line.
    await expect(page.getByTestId("stop-no-validation")).toHaveCount(0);
  });
});

/** A tile's ask line, by device id. */
const askOf = (page: Page, id: number) => page.locator(`aside [data-device-tile="${id}"] [data-validation-ask]`);

test("live, validation: a failed result stays amber on its tile: timing not measured", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  backend.s.lagAppliedMs = null;
  await tileAction(page, "G3 lab").click();
  await settle(page, 300);
  await completeEpisode(page, backend, fx.g3.device_id);
  await expect(askOf(page, fx.g3.device_id)).toHaveText("Timing not measured yet. Run validation again.");
  await expect(askOf(page, fx.g3.device_id)).toHaveAttribute("data-tone", "warn");
  await expect(askOf(page, fx.neon.device_id)).toHaveText(NOT_VALIDATED);
  await expect(askOf(page, fx.neon.device_id)).toHaveAttribute("data-tone", "neutral");
});

test("live, validation: a failed result stays amber on its tile: none usable after reload", async ({ page }) => {
  // Counts from the backend with no local episode, as a fresh WebView after a reload.
  await goLive(page, { ...twoTrackers(), countsAtStart: { [fx.g3.device_id]: { completed: 1, usable: 0 } } });
  await expect(askOf(page, fx.g3.device_id)).toHaveText("None usable. Run validation again.");
  await expect(askOf(page, fx.g3.device_id)).toHaveAttribute("data-tone", "warn");
  await expect(askOf(page, fx.neon.device_id)).toHaveText(NOT_VALIDATED);
  await expect(askOf(page, fx.neon.device_id)).toHaveAttribute("data-tone", "neutral");
});

// The unselected tile's action shows 'Validate' (label in its accessible name) and never covers the name.
const LONG_LABEL = "Neon A participant 12";
async function unselectedActionAtNarrow(page: Page, label: string) {
  await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3, label }] });
  await page.setViewportSize(fx.NARROW);
  await settle(page, 300);
  const tile = page.locator(`aside [data-device-tile="${fx.g3.device_id}"]`);
  await expect(tile).toHaveAttribute("aria-pressed", "false");
  const action = tileAction(page, label);
  await expect(action).toHaveText("Validate");
  await expect(action).toHaveAccessibleName(`Validate ${label}`);
  return { name: tile.locator("[data-device-name]"), action };
}

test("live, validation: unselected tile action at 1024 keeps the name whole", async ({ page }) => {
  const { name } = await unselectedActionAtNarrow(page, LONG_LABEL);
  const [sw, cw] = await name.evaluate((e) => [e.scrollWidth, e.clientWidth]);
  expect(sw, "the name is not cut").toBeLessThanOrEqual(cw);
});

test("live, validation: unselected tile action at 1024: a long name ends before the action", async ({ page }) => {
  const { name, action } = await unselectedActionAtNarrow(page, `${LONG_LABEL} left eye session`);
  const [sw, cw, contentRight] = await name.evaluate((e) => {
    const cs = getComputedStyle(e);
    return [e.scrollWidth, e.clientWidth, e.getBoundingClientRect().right - parseFloat(cs.paddingRight) - parseFloat(cs.borderRightWidth)];
  });
  expect(sw, "the name truncates").toBeGreaterThan(cw);
  const left = (await action.boundingBox())!.x;
  expect(left - contentRight, "gap between the name's ellipsis and the action").toBeGreaterThanOrEqual(2);
});

test("live", async ({ page }) => {
  // The summary shot offers the app's next label for the closed P15.
  const { cap } = await goLive(page, { stopListsRecording: true, closedNextLabel: "P16" });
  await cap.shot("11-live", "Recording, two surfaces: monitor registered with gaze on it, answer sheet out of view. Telemetry folded (default).", page.locator("[data-telemetry-headline]"), { tabs: true });
  // A recording screen is still; the recording dot does not pulse.
  await expectStill(page, "11-live");
  // One row per surface of the session's profile, each with its own word and tag count.
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(2);
  const monitor = surfaceRow(tile, "Monitor");
  const sheet = surfaceRow(tile, "Answer sheet");
  await expect(rowWord(monitor)).toHaveText("tags");
  await expect(monitor).toContainText(`${fx.detectedTags.length} tags`);
  await expect(rowWord(sheet)).toHaveText("not found");
  await expect(sheet).toContainText("0 tags");
  // One count per fact: the tags are counted per surface row only; the
  // tally line starts with the gaze rate, no orphan separator.
  await expect(tile.locator("[data-tally]")).toHaveText(/^[0-9]+ Hz\s*$/);
  await expect(page.locator('[title="Tags detected on the newest frame, all surfaces"]')).toHaveCount(0);
  // Out of view while the monitor holds a pose: neutral, not alarm.
  await expect(rowWord(sheet)).toHaveAttribute("data-tone", "neutral");
  // The gaze marker is text, on the monitor row only. Not the tile button's name: that is the label alone.
  await expect(monitor.getByText("gaze", { exact: true })).toHaveCount(1);
  await expect(tile.locator("[data-gaze-marker]")).toHaveCount(1);
  await expectPlainTile(tile, "11-live");
  // Two rows, one with the gaze dot: count and word share their columns.
  await atWidths(page, async (width) => {
    await expectOneX(tile.locator("[data-surface-tags]"), `11-live tag counts at ${width}`);
    await expectOneX(tile.locator("[data-surface-word]"), `11-live words at ${width}`);
  });
  await chartsToggle(page).click();
  await settle(page, 800);
  await cap.shot("12-live-telemetry", "Recording with the telemetry strip unfolded (last 60 s).", page.locator("#telemetry-charts"), { tabs: true });
  await expectStill(page, "12-live-telemetry");
  // The strip names and colours its bands as the delivery modal does.
  const swatch = (label: string) =>
    page.locator("span", { hasText: new RegExp(`^${label}$`) }).locator("i").first()
      .evaluate((el) => getComputedStyle(el).backgroundColor);
  expect(await swatch("B in GazeDeck")).toBe(GAZE_B_RGB);
  for (const [label, rgb] of Object.entries(fx.STAGE_RGB)) expect(await swatch(label), `strip swatch ${label}`).toBe(rgb);
  // Outcomes keep their inks, and each one's bar segment paints its swatch's ink.
  const panels = await chartInks(page);
  const pinned: [number, Record<string, string>][] = [[0, fx.GAZE_OUTCOME_RGB], [1, fx.POSE_OUTCOME_RGB], [3, { "freshness gate": fx.FRESHNESS_GATE_RGB }]];
  for (const [k, pins] of pinned) {
    for (const [label, rgb] of Object.entries(pins)) {
      const entry = panels[k].legend.find((e) => e.label === label);
      expect(entry?.raw, `panel ${k + 1} swatch ${label}`).toBe(rgb);
      expect(panels[k].marks.some((m) => m.raw === rgb), `panel ${k + 1} paints ${label}`).toBe(true);
    }
  }
  // The gaze legend (the one holding B), not the pose legend, which said "transit" before.
  const gazeLegend = page.locator("div", { has: page.locator("span", { hasText: /^B in GazeDeck$/ }) }).last();
  await expect(gazeLegend.getByText("transit", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await settle(page, 1200);
  await cap.shot("15-saved", "Session summary after Stop recording.", page.getByText("Session saved"), { tabs: true });
  await expect(page.locator("[data-saved-quality] > [data-quality]")).toHaveText("check");
});

/** One strip chart panel as painted: its background, each legend entry (swatch ink and opacity) and each mark
 *  (band fill or line stroke, with its own opacity). Grid lines and the line casing are no series. */
interface PanelInks {
  bg: number[];
  legend: { label: string; raw: string; alpha: number }[];
  marks: { raw: string; alpha: number }[];
  excluded: { raw: string; casing: boolean; ground: string }[];
}
const chartInks = async (page: Page): Promise<PanelInks[]> => {
  const panels = page.locator("#telemetry-charts [data-chart-panel]");
  await expect(panels).toHaveCount(4);
  const raw = await panels.evaluateAll((els) =>
    els.map((p) => ({
      legend: Array.from(p.querySelectorAll("[data-legend] > span"))
        .filter((s) => s.querySelector("i"))
        .map((s) => {
          const cs = getComputedStyle(s.querySelector("i")!);
          return { label: (s.textContent ?? "").trim(), raw: cs.backgroundColor, alpha: +cs.opacity };
        }),
      marks: Array.from(p.querySelectorAll("svg rect, svg polyline, svg line"))
        .filter((e) => !e.matches("[data-grid], [data-casing]"))
        .map((e) => {
          const cs = getComputedStyle(e);
          return e.tagName === "rect"
            ? { raw: cs.fill, alpha: +cs.opacity * +cs.fillOpacity }
            : { raw: cs.stroke, alpha: +cs.opacity * +cs.strokeOpacity };
        }),
      excluded: Array.from(p.querySelectorAll("svg [data-grid], svg [data-casing]")).map((e) => ({ raw: getComputedStyle(e).stroke, casing: e.hasAttribute("data-casing"), ground: getComputedStyle(p).backgroundColor })),
    })),
  );
  const bgs: number[][] = [];
  for (const p of await panels.all()) bgs.push((await paintOne(p)).bg);
  return raw.map((r, k) => ({ ...r, bg: bgs[k] }));
};
/** Every colour an entry is seen in: each of its marks blended at its opacity, or its swatch where nothing is drawn. */
const seenInks = (p: PanelInks, label: string): number[][] => {
  const e = p.legend.find((x) => x.label === label);
  if (!e) throw new Error(`no legend entry "${label}"`);
  const over = (css: string, a: number) => composite([...parseRgb(css).slice(0, 3), a], p.bg);
  const marks = p.marks.filter((m) => m.raw === e.raw);
  const seen = marks.length > 0 ? marks.map((m) => over(m.raw, m.alpha)) : [over(e.raw, e.alpha)];
  return [...new Map(seen.map((c) => [c.map(Math.round).join(), c])).values()];
};
/** The probe and consumer status words under panel 4, and the no-transit word, as seen. */
const stripWords = async (page: Page) => {
  const charts = page.locator("#telemetry-charts");
  const words = [
    charts.locator('span[title^="two-way clock probe"] > span'),
    charts.locator('span[title^="WebSocket consumers"] > span', { hasText: /^echo / }),
    charts.getByText("no transit (probe)", { exact: true }),
  ];
  const out: { name: string; rgb: number[] }[] = [];
  for (const w of words) {
    if ((await w.count()) === 0) continue;
    const p = await paintOne(w);
    out.push({ name: p.text, rgb: composite(p.fg, p.under) });
  }
  return out;
};

test("telemetry strip: stage colours are no status colour", async ({ page }) => {
  const { backend } = await goLive(page);
  await chartsToggle(page).click();
  await settle(page, 400);
  const panels = await chartInks(page);
  const words = await stripWords(page);
  // Stale: the probe batch is 40 s old (so no transit band) and the consumer stopped echoing.
  backend.s.windowPatch = (w) => ({ ...w, probe: w.probe && { ...w.probe, age_s: 40, fresh: false }, pose: w.pose.map((b) => ({ ...b, a_ms_mean: null })) });
  backend.s.broadcaster = { ...fx.broadcasterConnected, echoing_clients: 0 };
  const charts = page.locator("#telemetry-charts");
  await expect(charts.getByText("no transit (probe)", { exact: true })).toBeVisible({ timeout: 5000 });
  await expect(charts.getByText(/^echo 0\/1$/)).toBeVisible({ timeout: 5000 });
  await expect(charts.getByText(/· 40 s$/)).toBeVisible();
  words.push(...(await stripWords(page)));
  expect(words.length, "fresh probe and echo, stale probe and echo, no-transit word").toBe(5);

  type Ref = [number, string];
  const STATUS: Ref[] = [[0, "projected"], [0, "no pose"], [0, "stale"], [1, "tags"], [1, "forward blur"], [1, "no pose"], [1, "residual"], [1, "few tags"], [1, "skipped"], [1, "residual gate"], [3, "freshness gate"], [3, "skipped"]];
  const OTHER: Ref[] = [[0, "lead"], [0, "no estimate"], [1, "one tag"], [1, "superseded"], [1, "out of order"], [1, "max residual px"], [3, "frame interval"], [3, "host total max"]];
  const BANDS: Ref[] = [[3, "transit"], [3, "queue"], [3, "decode"], [3, "mailbox"], [3, "detect"], [3, "handoff"]];
  const STAGES: Ref[] = [[2, "transit"], [2, "B in GazeDeck"], ...BANDS, [3, "pose age at use"]];
  const inks = (refs: Ref[]) => refs.flatMap(([k, label]) => seenInks(panels[k], label).map((rgb) => ({ name: `panel ${k + 1} ${label}`, rgb })));
  const status = [...inks(STATUS), ...words];
  const apart = (a: { name: string; rgb: number[] }[], b: { name: string; rgb: number[] }[], floor: number) => {
    for (const x of a) for (const y of b) {
      const d = cvdDistance(x.rgb, y.rgb);
      expect(d, `${x.name} vs ${y.name}: worst-case dE ${d.toFixed(1)}`).toBeGreaterThanOrEqual(floor);
    }
  };
  const stages = inks(STAGES);
  apart(stages, status, 8);
  apart(stages, inks(OTHER), 5);
  for (const s of stages) expect(contrast(s.rgb, panels[3].bg), `${s.name} on the strip`).toBeGreaterThanOrEqual(3);
  // The pose-age line is its own ink: apart from every band it crosses, the other panel 4 lines and max residual.
  const poseAge = inks([[3, "pose age at use"]]);
  apart(poseAge, inks([...BANDS, [3, "freshness gate"], [3, "frame interval"], [3, "host total max"], [1, "max residual px"]]), 8);
});

test("telemetry strip: every painted colour has its legend entry", async ({ page }) => {
  const { backend } = await goLive(page);
  await chartsToggle(page).click();
  await settle(page, 400);
  const check = async (at: string) => {
    const panels = await chartInks(page);
    panels.forEach((p, k) => {
      const legend = p.legend.map((e) => e.raw);
      expect(new Set(legend).size, `${at}: panel ${k + 1} legend entries share a colour: ${p.legend.map((e) => `${e.label} ${e.raw}`).join(", ")}`).toBe(legend.length);
      for (const raw of new Set(p.marks.map((m) => m.raw))) expect(legend, `${at}: panel ${k + 1} paints ${raw} with no legend entry`).toContain(raw);
      for (const x of p.excluded) {
        if (x.casing) expect(x.raw, `${at}: panel ${k + 1} casing is the panel ground`).toBe(x.ground);
        else expect(x.raw, `${at}: panel ${k + 1} grid line`).toBe("rgb(255, 255, 255)");
      }
    });
    return panels;
  };
  const panels = await check("probe fresh");
  // The fixture paints the rare marks too.
  for (const label of ["out of order", "skipped"]) expect(panels[1].legend.map((e) => e.label)).toContain(label);
  for (const label of ["transit", "skipped", "frame interval", "host total max", "pose age at use"]) expect(panels[3].legend.map((e) => e.label)).toContain(label);
  const charts = page.locator("#telemetry-charts");
  await expect(charts.getByText("no transit (probe)", { exact: true })).toHaveCount(0);

  backend.s.windowPatch = (w) => ({ ...w, pose: w.pose.map((b) => ({ ...b, a_ms_mean: null })) });
  await expect(charts.getByText("no transit (probe)", { exact: true })).toBeVisible({ timeout: 5000 });
  const noProbe = await check("no probe");
  expect(noProbe[3].legend.map((e) => e.label), "no transit swatch without a probe").not.toContain("transit");
  expect(noProbe[2].legend.map((e) => e.label), "gaze latency keeps its transit").toContain("transit");
});

/** The folded headline's fields, measured in the page. */
interface HeadlineField { label: string; value: string; cls: string; title: string; x: number; y: number; w: number; h: number; valueFits: boolean; trackW: number; textRight: number }
interface Headline { box: { x: number; y: number; w: number; h: number }; headerScrolls: boolean; fields: HeadlineField[]; labels: { x: number; y: number; w: number; h: number }[] }
const measureHeadline = (page: Page): Promise<Headline> =>
  page.locator("[data-telemetry-headline]").evaluate((root) => {
    const rect = (e: Element) => {
      const b = e.getBoundingClientRect();
      return { x: b.x, y: b.y, w: b.width, h: b.height };
    };
    const header = root.parentElement!;
    const fields = Array.from(root.querySelectorAll("[data-field]")).map((f) => {
      const dd = f.querySelector("dd")!;
      const r = document.createRange();
      r.selectNodeContents(dd);
      return {
        ...rect(f),
        label: f.querySelector("dt")!.textContent!.trim(),
        value: dd.textContent!.trim(),
        cls: dd.className,
        title: f.getAttribute("title") ?? "",
        valueFits: dd.scrollWidth <= dd.clientWidth,
        trackW: dd.getBoundingClientRect().width,
        textRight: r.getBoundingClientRect().right,
      };
    });
    return { box: rect(root), headerScrolls: header.scrollWidth > header.clientWidth, fields, labels: Array.from(root.querySelectorAll("dt")).map(rect) };
  });
const fieldOf = (page: Page, label: string) =>
  page.locator("[data-telemetry-headline] [data-field]", { has: page.locator("dt", { hasText: new RegExp(`^${label}$`) }) });

test("telemetry strip: Charts toggle states its fold", async ({ page }) => {
  await goLive(page);
  const charts = chartsToggle(page);
  const headline = page.getByRole("group", { name: "Last complete second" });
  await expect(charts).toHaveAttribute("aria-expanded", "false");
  expect(await charts.getAttribute("aria-controls"), "folded: nothing to control").toBeNull();
  await expect(headline).toBeVisible();
  await expect(headline.locator("button, a, input, select, textarea, [tabindex]"), "no control in the headline").toHaveCount(0);
  await atWidths(page, async (w) => {
    const box = (await charts.boundingBox())!;
    expect(box.width, `Charts width at ${w}`).toBeGreaterThanOrEqual(24);
    expect(box.height, `Charts height at ${w}`).toBeGreaterThanOrEqual(24);
    // One line of 10 px text plus padding stays under 30 px; a wrapped chevron would not.
    expect(box.height, `Charts on one line at ${w}`).toBeLessThan(30);
  });
  await charts.focus();
  await page.keyboard.press("Enter");
  await expect(charts).toHaveAttribute("aria-expanded", "true");
  const id = await charts.getAttribute("aria-controls");
  expect(id).toBe("telemetry-charts");
  await expect(page.getByRole("region", { name: /Telemetry charts/ })).toHaveAttribute("id", id!);
  await expect(page.locator(`#${id}`)).toBeVisible();
  await expect(headline, "unfolded: numbers still shown").toBeVisible();
  await page.keyboard.press(" ");
  await expect(charts).toHaveAttribute("aria-expanded", "false");
  await expect(page.locator("#telemetry-charts")).toHaveCount(0);
  await expect(headline).toBeVisible();
  await charts.focus();
  await page.keyboard.press("Tab");
  expect(await page.evaluate(() => document.activeElement?.closest("[data-telemetry-headline]") != null), "Tab from Charts skips the headline").toBe(false);
});

test("telemetry headline: fields hold their places as values change", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  await expect(stripLabel(page)).toHaveText("last 60 s · Neon A");
  const base = Math.floor(fx.FIXED_NOW_S);
  /** Bins keyed past the mock's 1 Hz tick (which repeats `base`), so its tick cannot overwrite them. */
  const binsAt = (ts: number[], edit: (g: GazeBinOut, p: PoseBinOut) => void = () => {}) => {
    const w = fx.windowEvent(1, Math.max(...ts));
    const gaze = w.gaze.filter((b) => ts.includes(b.t));
    const pose = w.pose.filter((b) => ts.includes(b.t));
    edit(gaze[0], pose[0]);
    return { ...w, gaze, pose };
  };
  const setLive = async (s: DeviceLiveState) => {
    backend.s.live = () => s;
    await backend.emit("device:live_state", { device_id: 1, state: s });
  };
  const states: [string, () => Promise<void>][] = [
    ["healthy", async () => {}],
    ["degraded", async () => {
      await setLive(fx.liveDegraded());
      backend.s.degradedWindow = true;
      const w = fx.windowEvent(1, base + 2, true);
      for (const b of w.gaze.slice(-6)) b.seen = 143;
      await backend.emit("device:window", w);
    }],
    ["no data", async () => {
      const s = fx.liveStreaming();
      await setLive({ ...s, surfaces: s.surfaces.map((x) => ({ ...x, distance_mm: 0 })) });
      // Newest bin base + 4, nothing at base + 3: the last complete second is empty.
      await backend.emit("device:window", binsAt([base + 4]));
    }],
  ];
  const seen: Record<string, Record<number, Headline>> = {};
  for (const [name, apply] of states) {
    await apply();
    await settle(page, 600);
    seen[name] = {};
    await atWidths(page, async (w) => {
      const h = await measureHeadline(page);
      seen[name][w] = h;
      const at = `${name} at ${w}`;
      // Readable: inside the headline, values fit, nothing meets, no sideways scroll, two lines at most.
      for (const f of h.fields) {
        expect(f.x >= h.box.x - 0.5 && f.x + f.w <= h.box.x + h.box.w + 0.5 && f.y >= h.box.y - 0.5 && f.y + f.h <= h.box.y + h.box.h + 0.5, `${at}: ${f.label} inside the headline`).toBe(true);
        expect(f.valueFits, `${at}: ${f.label} value "${f.value}" fits its track`).toBe(true);
      }
      for (const a of h.fields) for (const b of h.fields) {
        if (a === b) continue;
        const hit = a.x < b.x + b.w - 0.5 && b.x < a.x + a.w - 0.5 && a.y < b.y + b.h - 0.5 && b.y < a.y + a.h - 0.5;
        expect(hit, `${at}: ${a.label} meets ${b.label}`).toBe(false);
      }
      expect(h.headerScrolls, `${at}: strip header scrolls sideways`).toBe(false);
      const lineYs = [...new Set(h.fields.map((f) => Math.round(f.y)))].sort((a, b) => a - b);
      expect(lineYs.length, `${at}: headline lines`).toBeLessThanOrEqual(2);
      // Line 2 starts on line 1's tracks.
      const line1 = h.fields.filter((f) => Math.round(f.y) === lineYs[0]);
      for (const f of h.fields.filter((g) => Math.round(g.y) !== lineYs[0])) {
        expect(line1.some((g) => Math.abs(g.x - f.x) <= 0.5), `${at}: ${f.label} at x ${f.x} on no line-1 track`).toBe(true);
      }
      const yOf = (l: string) => h.fields.find((f) => f.label === l)!.y;
      expect(Math.abs(yOf("transit") - yOf("B in GazeDeck")), `${at}: transit and B in GazeDeck on one line`).toBeLessThanOrEqual(0.5);
      if (w === 1024) {
        const fit = await page.evaluate(() => ({ doc: document.documentElement.scrollHeight, view: window.innerHeight }));
        expect(fit.doc, `${at}: page scrolls vertically`).toBeLessThanOrEqual(fit.view);
        const strip = (await telemetryStrip(page).boundingBox())!;
        expect(strip.y + strip.height, `${at}: strip inside the viewport`).toBeLessThanOrEqual(fit.view + 0.5);
      }
    });
  }
  const value = (name: string, label: string) => seen[name][1440].fields.find((f) => f.label === label)!.value;
  // The degraded second really changed values, so equal boxes are not vacuous.
  expect(value("degraded", "residual")).not.toBe(value("healthy", "residual"));
  expect(value("degraded", "samples")).not.toBe(value("healthy", "samples"));
  expect(seen.degraded[1440].fields.find((f) => f.label === "residual")!.cls, "degraded residual is past the gate").toContain("text-rose-400");
  for (const f of seen["no data"][1440].fields) if (f.label !== "gaze") expect(f.value, `no data: ${f.label}`).toBe("–");
  const sameBoxes = (a: Headline, b: Headline, at: string) => {
    expect(b.fields.map((f) => f.label), at).toEqual(a.fields.map((f) => f.label));
    a.fields.forEach((f, i) => {
      expect(Math.abs(b.fields[i].x - f.x), `${at}: ${f.label} moved`).toBeLessThanOrEqual(0.5);
      expect(Math.abs(b.fields[i].w - f.w), `${at}: ${f.label} resized`).toBeLessThanOrEqual(0.5);
    });
  };
  for (const w of [1440, 1024]) for (const name of ["degraded", "no data"]) sameBoxes(seen.healthy[w], seen[name][w], `${name} vs healthy at ${w}`);

  // A 60-character device label: caption one line, cut, whole label in its title; no field moves.
  const long = "Neon A, participant room 2, left table, near north window 12";
  expect(long.length).toBe(60);
  backend.s.devices.find((d) => d.device_id === 1)!.label = long;
  await expect(stripLabel(page)).toHaveText(`last 60 s · ${long}`, { timeout: 5000 });
  await atWidths(page, async (w) => {
    const cap = await stripLabel(page).evaluate((el) => ({ h: el.getBoundingClientRect().height, cut: el.scrollWidth > el.clientWidth, title: el.getAttribute("title") }));
    expect(cap.h, `caption one line at ${w}`).toBeLessThan(20);
    expect(cap.cut, `caption truncated at ${w}`).toBe(true);
    expect(cap.title).toBe(`last 60 s · ${long}`);
    sameBoxes(seen["no data"][w], await measureHeadline(page), `60-char label at ${w}`);
  });

  // Stall second: every field at its worst real value spills at most into the gap, never onto a label.
  await setLive(fx.liveStreaming());
  await backend.emit("device:window", binsAt([base + 5, base + 6], (g, p) => {
    Object.assign(g, { seen: 250, projected: 250, a_ms_mean: 999, b_ms_mean: 123.45, pose_age_ms_mean: 999 });
    Object.assign(p, { accepted: 0, frames: 30, skipped: 9, residual_max: 123.4, proc_ms_max: 123, latency_ms_mean: 12345 });
  }));
  await settle(page, 600);
  await atWidths(page, async (w) => {
    const h = await measureHeadline(page);
    expect(h.fields.find((f) => f.label === "pose in GazeDeck")!.value, `stall at ${w}`).toBe("12345 ms");
    for (const f of h.fields) {
      console.log(`stall ${w}: ${f.label} "${f.value}" text right ${f.textRight.toFixed(1)}, track ${f.trackW.toFixed(1)} px, field right ${(f.x + f.w).toFixed(1)}`);
      for (const l of h.labels) {
        const onIt = f.textRight > l.x + 0.5 && f.x < l.x && Math.abs(l.y - f.y) < f.h - 0.5;
        expect(onIt, `stall at ${w}: ${f.label} "${f.value}" runs onto a label at x ${l.x}`).toBe(false);
      }
    }
  });
});

test("telemetry strip: latency named by stage, tooltips plain", async ({ page }) => {
  await goLive(page);
  const labels = (await page.locator("[data-telemetry-headline] dt").allTextContents()).map((t) => t.trim());
  expect(new Set(labels).size, `labels unique: ${labels.join(", ")}`).toBe(labels.length);
  expect(labels.filter((l) => /^[AB]$/.test(l)), "no bare letter label").toEqual([]);
  for (const l of ["gaze", "samples", "frames", "transit", "B in GazeDeck", "pose age", "pose in GazeDeck"]) expect(labels).toContain(l);
  const strip = telemetryStrip(page);
  // Scope guards: one root holding headline and toggle; the charts check after unfold rules out a header-level hook.
  await expect(strip).toHaveCount(1);
  await expect(strip.locator("[data-telemetry-headline]")).toHaveCount(1);
  await expect(strip.getByRole("button", { name: "Charts", exact: true })).toHaveCount(1);
  const banned = /\(Q1\)|anchor|bind|sets delivery|largest/i;
  const checkTitles = async (at: string) => {
    const titles = await strip.evaluate((el) => [el, ...Array.from(el.querySelectorAll("[title]"))].map((e) => e.getAttribute("title")).filter((t): t is string => t !== null));
    expect(titles.length, at).toBeGreaterThan(5);
    expect(titles.filter((t) => banned.test(t)), `${at}: titles with internal or false wording`).toEqual([]);
    return titles;
  };
  const folded = await checkTitles("folded");
  const poseAge = await fieldOf(page, "pose age").getAttribute("title");
  expect(poseAge).toMatch(/surface pose/i);
  expect(poseAge).toMatch(/projected/i);
  const transit = await fieldOf(page, "transit").getAttribute("title");
  for (const word of [/glasses/i, /phone/i, /network/i]) expect(transit).toMatch(word);
  expect(await fieldOf(page, "detect").getAttribute("title")).toMatch(/frame interval/i);
  await chartsToggle(page).click();
  await settle(page, 400);
  await expect(strip.locator("#telemetry-charts"), "charts inside the hooked strip").toHaveCount(1);
  const unfolded = await checkTitles("unfolded");
  expect(unfolded.length, "unfolding adds chart titles to the strip scan").toBeGreaterThan(folded.length);
  const legendInStrip = await strip.locator("#telemetry-charts span", { hasText: /^pose age at use$/ }).getAttribute("title");
  expect(unfolded, "legend title in the strip scan").toContain(legendInStrip);
  await expect(page.locator("#telemetry-charts").getByText("bars: mean · thin line: transit max")).toBeVisible();
  const legend = await page.locator("#telemetry-charts span", { hasText: /^pose age at use$/ }).getAttribute("title");
  expect(legend).toMatch(/surface pose/i);
  expect(legend).toMatch(/projected/i);
});

test("recording pill names failed disk writes", async ({ page }) => {
  // The disk refuses rows mid-recording. The timer pill keeps the count in view, the Stop line the advice;
  // the device line (topic write_failures) is not toasted.
  const { backend, cap } = await goLive(page, { writeFailures: 1240, deviceWriteFailures: { [fx.neon.device_id]: 1240 } });
  await backend.emit("device:log", { device_id: 1, level: "ERROR", topic: "write_failures", message: WRITE_FAILED_LOG });
  await settle(page, 1200);
  const pill = page.locator("[data-rec-overlay]");
  await expect(pill.locator("[data-write-failures]")).toHaveText("1,240 disk writes failed");
  await expect(pill.locator("[data-write-failures]")).not.toHaveAttribute("title", /.*/);
  await expect(page.locator("[data-toast-line] [data-toast-text]")).toHaveCount(0);
  // One device: pill and Stop line say it; no tile line a third time, and the tile's description names none.
  await expect(page.locator("aside [data-device-write-failures]")).toHaveCount(0);
  const dangling = await page.locator("aside [data-device-tile][aria-describedby]").evaluateAll((tiles) =>
    tiles.flatMap((t) => t.getAttribute("aria-describedby")!.split(" ").filter((id) => !document.getElementById(id))),
  );
  expect(dangling, "every described-by id renders").toEqual([]);
  await expect(page.getByTestId("stop-write-failed")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Start validation on/ })).toHaveAttribute("aria-disabled", "true");
  await cap.shot("13-live-write-failed", "Recording while the disk refuses writes: failed writes counted on the timer pill, Stop advised (and validation off) in one red line, Start validation blocked without a second reason line.", pill, { tabs: true });
  // A second tracker activated after Start: two selectable tiles, one recorded device. Still no tile line, and no description naming one.
  backend.activateLate(fx.g3);
  const described = page.locator("aside [data-device-tile][aria-describedby]");
  await expect(described).toHaveCount(2);
  await expect(page.locator("aside [data-device-write-failures]")).toHaveCount(0);
  const late = await described.evaluateAll((tiles) =>
    tiles.flatMap((t) => t.getAttribute("aria-describedby")!.split(" ").filter((id) => !document.getElementById(id))),
  );
  expect(late, "every described-by id renders with one recorded device of two").toEqual([]);
});

// The tile names its own device's failed writes; the pill keeps the total.
test("live: a tile names its own failed disk writes", async ({ page }) => {
  await goLive(page, { ...twoTrackers(), writeFailures: 1243, deviceWriteFailures: { [fx.g3.device_id]: 1240 } });
  const g3 = page.locator(`aside [data-device-tile="${fx.g3.device_id}"]`);
  const neon = page.locator(`aside [data-device-tile="${fx.neon.device_id}"]`);
  const line = g3.locator("[data-device-write-failures]");
  await expect(line).toHaveText("1,240 disk writes failed");
  await expect(line).toHaveAttribute("data-tone", "bad");
  // The advice is the Stop line's alone; the count carries no title restating it.
  await expect(line).not.toHaveAttribute("title", /.*/);
  // At the tile's end: tally and surface rows stay one group above it.
  const follows = await g3.evaluate((t) => {
    const list = t.querySelector("[data-surface-list]")!;
    const l = t.querySelector("[data-device-write-failures]")!;
    return (list.compareDocumentPosition(l) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0 && !list.contains(l);
  });
  expect(follows, "line after the surface rows").toBe(true);
  await expect(g3).toHaveAccessibleDescription(/1,240 disk writes failed/);
  await expect(neon.locator("[data-device-write-failures]")).toHaveCount(0);
  await expect(page.locator("[data-rec-overlay] [data-write-failures]")).toHaveText("1,243 disk writes failed");
  // One hover title for both counts.
  expect(await line.getAttribute("title")).toBe(await page.locator("[data-rec-overlay] [data-write-failures]").getAttribute("title"));
  const dangling = await page.locator("aside [data-device-tile][aria-describedby]").evaluateAll((tiles) =>
    tiles.flatMap((t) => t.getAttribute("aria-describedby")!.split(" ").filter((id) => !document.getElementById(id))),
  );
  expect(dangling, "every described-by id renders").toEqual([]);
});

test("a stimulus program leaving the recording is a toast naming it", async ({ page }) => {
  // One of two programs crashes (warn, expires), then the last one (sticky warn: no
  // program receives gaze), then one closing on purpose (info). Recording continues.
  const { backend, cap } = await goLive(page);
  await holdToasts(page, true);
  await backend.emit("consumer:left", { peer: "192.168.1.20:52114", remaining: 1, close_code: null });
  await expect(toast(page, "Stimulus program at 192.168.1.20 disconnected. Recording continues; 1 other program is still receiving gaze.")).toBeVisible();
  await backend.emit("consumer:left", { peer: "192.168.1.21:52120", remaining: 0, close_code: null });
  const last = toast(page, "Stimulus program at 192.168.1.21 disconnected. Recording continues; no program is receiving gaze.");
  await expect(last).toBeVisible();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible();
  await cap.shot("p52-consumer-left-toast", "A stimulus program crashed mid-recording: warning toasts name its host and how many programs still receive gaze; with none left the toast stays.", last);
  await holdToasts(page, false);
  await backend.emit("consumer:left", { peer: "192.168.1.22:52130", remaining: 0, close_code: 1000 });
  const closed = toast(page, "Stimulus program at 192.168.1.22 closed its connection. Recording continues; no program is receiving gaze.");
  await expect(closed).toBeVisible();
  await page.mouse.move(5, 5);
  await expect(closed, "a deliberate close is news, it expires").toHaveCount(0, { timeout: 8_000 });
  await expect(last, "the sticky warning outlives the timeout").toBeVisible();
});

test("live top bar gives the build id width to the toast line", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  const { backend } = await goLive(page);
  await holdToasts(page, true);
  const id = page.getByTestId("build-id");
  await expect(id, "live: no build id").toHaveCount(0);
  await backend.emit("consumer:left", { peer: "192.168.1.20:52114", remaining: 1, close_code: null });
  await backend.emit("consumer:left", { peer: "192.168.1.21:52120", remaining: 0, close_code: null });
  const full = "Stimulus program at 192.168.1.21 disconnected. Recording continues; no program is receiving gaze.";
  const text = page.locator("[data-toast-line] [data-toast-text]");
  await expect(text).toHaveText(full);
  const clamped = await text.evaluate((el) => el.scrollHeight > el.clientHeight + 1);
  expect(clamped, "newest toast shown whole").toBe(false);
  await expect(id).toHaveCount(0);
  await holdToasts(page, false);
  await stopButton(page).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await expect(id, "off the live screen the build id is back").toBeVisible();
});

test("header nav holds still from Start through Live, Stop and Analyse", async ({ context }) => {
  const xs = async (p: Page) => [(await p.getByRole("banner").locator("[data-profile-chip]").boundingBox())!.x, (await p.getByRole("banner").locator("[data-segmented]").boundingBox())!.x];
  const idAtEnd = async (p: Page, what: string) => {
    const id = p.getByTestId("build-id");
    await expect(id, what).toBeVisible();
    const b = (await p.getByRole("banner").boundingBox())!;
    const i = (await id.boundingBox())!;
    expect(Math.abs(b.x + b.width - 16 - (i.x + i.width)), `${what}: id at header padding`).toBeLessThanOrEqual(1);
  };
  const same = (a: number[], ref: number[], what: string) => {
    expect(Math.abs(a[0] - ref[0]), `${what}: chip x`).toBeLessThanOrEqual(1);
    expect(Math.abs(a[1] - ref[1]), `${what}: segment x`).toBeLessThanOrEqual(1);
  };
  for (const width of [1440, 1024]) {
    const size = { width, height: 900 };
    // Warm-up on its own page: the mock installs once per page.
    const w = await context.newPage();
    await w.setViewportSize(size);
    await open(w, { stuckInWarmup: true });
    const ready = await xs(w);
    await idAtEnd(w, `${width} ready`);
    await w.locator("#session-id-input").fill("P15");
    await w.getByRole("button", { name: /Start recording/ }).click();
    await expect(w.getByRole("heading", { name: "Preparing session" })).toBeVisible();
    same(await xs(w), ready, `${width} warm-up`);
    await idAtEnd(w, `${width} warm-up`);
    await w.close();
    const p = await context.newPage();
    await p.setViewportSize(size);
    await goLive(p);
    same(await xs(p), ready, `${width} live`);
    await expect(p.getByTestId("build-id"), "live: no build id").toHaveCount(0);
    await stopButton(p).click();
    await expect(p.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
    same(await xs(p), ready, `${width} saved`);
    await idAtEnd(p, `${width} saved`);
    await expectNoOverflow(p.getByRole("banner"), `${width} saved header`);
    await expectNoOverflow(p.getByRole("banner").locator("[data-profile-chip]").locator("xpath=descendant-or-self::*"), `${width} saved chip`);
    await p.getByRole("banner").locator('[data-mode="analyse"]').click();
    await expect(p.getByRole("banner").locator('[data-mode="analyse"]')).toHaveAttribute("aria-current", "page");
    same(await xs(p), ready, `${width} analyse`);
    await idAtEnd(p, `${width} analyse`);
    await expectNoOverflow(p.getByRole("banner"), `${width} analyse header`);
    await expectNoOverflow(p.getByRole("banner").locator("[data-profile-chip]").locator("xpath=descendant-or-self::*"), `${width} analyse chip`);
    await p.close();
  }
});

test("live, degraded", async ({ page }) => {
  // Warm-up needs a streaming link, so the session starts healthy and then
  // degrades, as it does in a real head turn.
  const { backend, cap } = await goLive(page);
  backend.s.live = () => fx.liveDegraded();
  backend.s.degradedWindow = true;
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveDegraded() });
  await backend.emit("device:window", fx.windowEvent(1, fx.FIXED_NOW_S, true));
  await holdToasts(page, true);
  try {
    await backend.emit("device:log", { device_id: 1, level: "WARN", message: "video stream ended: RTSP read timed out (attempt 2)", topic: "link" });
    await settle(page, 1500);
    // At both sizes, before the shot.
    await expectLiveLayout(page, "13-live-degraded");
    await expect(page.getByTestId("link-lost-banner")).toBeVisible();
    await expect(page.getByTestId("link-lost-banner").locator("[data-lost-headline]"), "H105: only video is lost").toHaveText("Video lost: gaze still recorded from Neon A, not mapped onto surfaces");
    await expect(page.getByTestId("pose-refused-panel")).toBeVisible();
    await expect(toast(page, /stream ended/), "U18: a link line has its home in banner and row").toHaveCount(0);
    await cap.shot("13-live-degraded", "Recording during a head turn and a video reconnect: pose refused on residual, frames skipped, banner and device row name the reconnect and its reason.", page.getByTestId("link-lost-banner"), { tabs: true });
  } finally {
    await holdToasts(page, false);
  }
  // The monitor reads refused, with the newest frame's reason as visible text in its own row;
  // it is in view (tags seen), so the answer sheet out of view is neutral, word and share.
  const tile = liveTile(page, "Neon A");
  const monitor = surfaceRow(tile, "Monitor");
  const sheet = surfaceRow(tile, "Answer sheet");
  const sheetFill = sheet.locator(":scope > [aria-hidden] [data-tone-role=fill]");
  await expect(rowWord(monitor)).toHaveText("refused");
  await expect(monitor.getByText(/residual 3\.7 px over the 2\.0 px limit/)).toBeVisible();
  await expect(sheet.locator("[data-surface-reason]")).toHaveCount(0);
  // Detection skipping: the tally line reads the rate, then the warning.
  await expect(tile.locator("[data-tally]")).toHaveText(/^[0-9]+ Hz · det [0-9]+[/][0-9]+ fps$/);
  await expect(rowWord(sheet)).toHaveText("not found");
  await expect(rowWord(sheet)).toHaveAttribute("data-tone", "neutral");
  await expect(sheetFill).toHaveAttribute("data-tone", "neutral");
  // Gaze refused: no row carries the marker.
  await expect(tile.locator("[data-gaze-marker]")).toHaveCount(0);
  await expectPlainTile(tile, "13-live-degraded");
  // No monitor frame accepted, only refused and not found: refused frames still put it in view.
  backend.s.windowSurfaces = () => [fx.counts(30, 0, 4), fx.counts(30, 0, 30)];
  await expect(monitor.locator("[data-surface-reason]")).toHaveText(/refused|residual/);
  await expect(monitor.locator(":scope > [aria-hidden] [data-tone-role=fill]")).toHaveCount(2);
  await expect(rowWord(sheet)).toHaveAttribute("data-tone", "neutral");
  await expect(sheetFill).toHaveAttribute("data-tone", "neutral");
});

/** Computed fills of Tailwind `bg-rose-500` and `bg-slate-400`, as the page canvas reads them. */
const ROSE_500 = [255, 32, 86];
const SLATE_400 = [144, 161, 185];
const near = (got: number[], want: number[]) => want.every((v, i) => Math.abs(got[i] - v) <= 3);

test("surface rows: one surface lost, bar share rose", async ({ page }) => {
  // A one-surface study with the surface not found all second: nothing in view, so the lost share is rose like its word.
  await goLive(page, { activeProfileId: fx.profilePilot.id, live: () => fx.liveOneSurface(), windowSurfaces: () => [fx.counts(30, 0, 30)] });
  const row = surfaceRow(liveTile(page, "Neon A"), "Monitor");
  await expect(rowWord(row)).toHaveText("not found");
  await expect(rowWord(row)).toHaveAttribute("data-tone", "bad");
  const fill = row.locator(":scope > [aria-hidden] > span");
  await expect(fill).toHaveCount(1);
  await expect(fill).toHaveAttribute("data-tone", "bad");
  await expect(fill).toHaveAttribute("data-tone-role", "fill");
  const bg = (await paintOne(fill)).bg;
  expect(near(bg, ROSE_500), `lost share fill ${bg} is rose-500`).toBe(true);
  expect(near(bg, SLATE_400), `lost share fill ${bg} is not the neutral slate`).toBe(false);
});

test("surface rows: nothing in view reads rose", async ({ page }) => {
  // Both surfaces not found all second: the device sees nothing of the study.
  await goLive(page, { windowSurfaces: () => [fx.counts(30, 0, 30), fx.counts(30, 0, 30)] });
  const tile = liveTile(page, "Neon A");
  for (const name of ["Monitor", "Answer sheet"]) {
    await expect(rowWord(surfaceRow(tile, name))).toHaveText("not found");
    await expect(rowWord(surfaceRow(tile, name)), name).toHaveAttribute("data-tone", "bad");
  }
});

test("surface rows: head turn reads neutral", async ({ page }) => {
  // A head turn mid-second: each surface seen on 14 of 30 frames, so both words read not found, yet the device
  // saw the study all second. In view comes from the counts, not the sibling's word: no rose for zero loss.
  const { backend } = await goLive(page, { windowSurfaces: () => [fx.counts(30, 14, 16), fx.counts(30, 14, 16)] });
  const tile = liveTile(page, "Neon A");
  for (const name of ["Monitor", "Answer sheet"]) {
    const row = surfaceRow(tile, name);
    await expect(rowWord(row)).toHaveText("not found");
    await expect(rowWord(row), name).toHaveAttribute("data-tone", "neutral");
    await expect(row.locator(":scope > [aria-hidden] [data-tone-role=fill]"), name).toHaveCount(2);
    // Bar order: tags share, then not found share.
    await expect(row.locator(":scope > [aria-hidden] [data-tone-role=fill]:nth-child(1)"), name).toHaveAttribute("data-tone", "ok");
    await expect(row.locator(":scope > [aria-hidden] [data-tone-role=fill]:nth-child(2)"), name).toHaveAttribute("data-tone", "neutral");
  }
  // A nearly lost device: the monitor seen on 1 of 30 frames, the sheet on none. The monitor stays rose.
  backend.s.windowSurfaces = () => [fx.counts(30, 1, 29), fx.counts(30, 0, 30)];
  await expect(rowWord(surfaceRow(tile, "Monitor"))).toHaveAttribute("data-tone", "bad");
});

test("live, one surface", async ({ page }) => {
  const { cap } = await goLive(page, {
    activeProfileId: fx.profilePilot.id,
    live: () => fx.liveOneSurface(),
    windowSurfaces: () => [fx.counts(30, 29, 0)],
  });
  await cap.shot("11b-live-one-surface", "Recording a one-surface study: one named row, the monitor registered.", surfaceRow(liveTile(page, "Neon A"), "Monitor"));
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(1);
  await expect(rowWord(surfaceRow(tile, "Monitor"))).toHaveText("tags");
  // One surface, the caption names it; no name on the canvas.
  await expect(page.locator("[data-surface-label]")).toHaveCount(0);
  await expectPlainTile(tile, "11b-live-one-surface");
});

test("live surface rows: a nearly lost device reads rose on the surface it lost", async ({ page }) => {
  // The monitor registered on 1 of 30 frames, the answer sheet on none: the sheet
  // saw nothing, so the monitor's not found is rose. The monitor was in view on
  // one frame, so the sheet's is neutral (the loss reads once, on the monitor).
  await goLive(page, { windowSurfaces: () => [fx.counts(30, 1, 29), fx.counts(30, 0, 30)] });
  const tile = liveTile(page, "Neon A");
  for (const name of ["Monitor", "Answer sheet"]) await expect(rowWord(surfaceRow(tile, name))).toHaveText("not found");
  await expect(rowWord(surfaceRow(tile, "Monitor"))).toHaveAttribute("data-tone", "bad");
  await expect(rowWord(surfaceRow(tile, "Answer sheet"))).toHaveAttribute("data-tone", "neutral");
});

test("live surface rows: refused this second, newest frame accepted", async ({ page }) => {
  // 16 of 30 refused, the newest frame accepted: the reason is the count, never empty.
  await goLive(page, { windowSurfaces: () => [fx.counts(30, 14, 0), fx.counts(30, 0, 30)] });
  const tile = liveTile(page, "Neon A");
  const monitor = surfaceRow(tile, "Monitor");
  await expect(rowWord(monitor)).toHaveText("refused");
  await expect(tile.getByText("refused on 16 of 30 frames")).toBeVisible();
  expect(await monitor.getAttribute("title")).toContain("16 refused");
  await expectPlainTile(tile, "refused, newest accepted");
});

test("live surface rows: an older backend without surface counts", async ({ page }) => {
  // No `surfaces` in the pose bins: each row reads its own surface's newest frame.
  await goLive(page, { windowSurfaces: () => null });
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(2);
  await expect(rowWord(surfaceRow(tile, "Monitor"))).toHaveText("tags");
  await expect(rowWord(surfaceRow(tile, "Answer sheet"))).toHaveText("not found");
  await expectPlainTile(tile, "no surface counts");
  // No bars (words from the newest frame): the tracks hold their places.
  await expect(tile.locator("[data-surface-row] > [aria-hidden]")).toHaveCount(0);
  for (const { width, check } of await rowsAtWidths(page)) expect(check.entries, `rowOrder at ${width}`).toEqual([]);
  await atWidths(page, async (width) => {
    await expectOneX(tile.locator("[data-surface-word]"), `words at ${width}`);
    await expectOneX(tile.locator("[data-surface-tags]"), `tag counts at ${width}`);
  });
});

test("live surface rows: a second with no judged frame", async ({ page }) => {
  // Both surfaces judged 0 (video stalled) and no snapshot verdict: no ratio of
  // zero frames, no not found or refused.
  const zero = fx.counts(0, 0, 0);
  await goLive(page, { live: () => fx.liveNothingJudged(), windowSurfaces: () => [zero, zero] });
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(2);
  for (const name of ["Monitor", "Answer sheet"]) {
    await expect(rowWord(surfaceRow(tile, name))).toHaveText("no video");
  }
  await expect(tile.locator("[data-surface-row] [aria-hidden] > span")).toHaveCount(0);
  await expectPlainTile(tile, "nothing judged");
});

/** An eight-surface study, the second surface with a long name. */
const LONG_SURFACE = "Answer sheet for the second reading passage, printed in colour";
function eightSurfaceProfile() {
  const surfaces = Array.from({ length: 8 }, (_, i) => ({
    ...fx.monitorSurface,
    name: i === 1 ? LONG_SURFACE : i === 0 ? "Monitor" : `Card ${i + 1}`,
    tag_layouts: i === 0 ? fx.monitorSurface.tag_layouts : { [String(10 + 2 * i)]: fx.monitorSurface.tag_layouts["0"], [String(11 + 2 * i)]: fx.monitorSurface.tag_layouts["1"] },
    validation_targets: i === 0 ? fx.monitorSurface.validation_targets : [],
  }));
  return { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000008", name: "Eight cards", surfaces };
}

test("live surface rows: eight surfaces and a long name fit", async ({ page }) => {
  const long = LONG_SURFACE;
  const p8 = eightSurfaceProfile();
  await page.setViewportSize({ width: 1024, height: 700 });
  await goLive(page, { profiles: [p8], activeProfileId: p8.id });
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(8);
  const overflow = await tile.evaluate((el) => el.scrollWidth - el.clientWidth);
  expect(overflow, "the tile does not overflow sideways").toBeLessThanOrEqual(0);
  const longRow = surfaceRow(tile, "Answer sheet for");
  await expect(longRow).toContainText(long);
  expect(await longRow.getAttribute("title")).toContain(long);
  await expectInView(page, page.getByRole("button", { name: /Stop recording/ }), "Stop recording with eight surface rows");
});

// A device tile lays out from the top, so its status well sits on the
// name line whatever follows (surface rows, a reason line, validation lines,
// the setup screen's lines and Remove). Measured on the name's own box.
/** |well centre y - name centre y| in a device tile frame. */
async function wellOffName(tile: Locator): Promise<number> {
  return tile.evaluate((el) => {
    const mid = (sel: string) => {
      const r = el.querySelector(sel)!.getBoundingClientRect();
      return r.top + r.height / 2;
    };
    return Math.abs(mid('[data-tone-role="well"]') - mid("[data-device-name]"));
  });
}
async function expectWellOnName(tile: Locator, where: string) {
  await expect(tile.locator("[data-device-name]"), where).toHaveCount(1);
  expect(await wellOffName(tile), `${where}: well centre off the name line's centre`).toBeLessThanOrEqual(1);
}

test("device tile well sits on the name line: start screen", async ({ page }) => {
  const { backend } = await open(page, { devices: [{ ...fx.neon, reachable: false, unreachable_for_s: 42 }, { ...fx.g3 }] });
  watchMock(backend);
  await settle(page, 300);
  const frame = (label: string) => page.locator('[data-tone-role="frame"]', { hasText: label });
  await expectWellOnName(frame("Neon A"), "unreachable setup tile");
  await expectWellOnName(frame("G3 lab"), "reachable setup tile");
  // The setup word is unchanged: its own line, in its tone.
  await expect(frame("G3 lab").getByText("reachable", { exact: true })).toBeVisible();
  await expect(frame("Neon A").getByText(/^unreachable/)).toBeVisible();
  // Remove stays on the name line, inside the tile frame.
  const neon = frame("Neon A");
  const remove = neon.getByRole("button", { name: "Remove" });
  await expect(remove).toBeVisible();
  const [rb, tb, nb] = [await remove.boundingBox(), await neon.boundingBox(), await neon.locator("[data-device-name]").boundingBox()];
  expect(Math.abs(rb!.y + rb!.height / 2 - (nb!.y + nb!.height / 2)), "Remove centre off the name line's centre").toBeLessThanOrEqual(2);
  expect(rb!.y, "Remove inside the tile (top)").toBeGreaterThanOrEqual(tb!.y);
  expect(rb!.y + rb!.height, "Remove inside the tile (bottom)").toBeLessThanOrEqual(tb!.y + tb!.height);
  expect(rb!.x + rb!.width, "Remove inside the tile (right)").toBeLessThanOrEqual(tb!.x + tb!.width);
  expect(rb!.height, "tile Remove >= 24 px tall (WCAG 2.5.8)").toBeGreaterThanOrEqual(24);
});

test("device tile well sits on the name line: one surface", async ({ page }) => {
  await goLive(page, { activeProfileId: fx.profilePilot.id, live: () => fx.liveOneSurface(), windowSurfaces: () => [fx.counts(30, 29, 0)] });
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(1);
  await expectWellOnName(tile, "one surface");
});

test("device tile well sits on the name line: two surfaces, then a lost link with a reason line", async ({ page }) => {
  const { backend } = await goLive(page);
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(2);
  await expectWellOnName(tile, "two surfaces");
  backend.s.live = () => fx.liveDegraded();
  backend.s.degradedWindow = true;
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveDegraded() });
  await backend.emit("device:window", fx.windowEvent(1, fx.FIXED_NOW_S, true));
  await settle(page, 300);
  await expect(tile.getByText(/residual 3\.7 px over the 2\.0 px limit/)).toBeVisible();
  await expect(tile.locator("[data-link-word]")).toHaveCount(1);
  await expectWellOnName(tile, "lost link with a reason line");
});

// The lost-link word is short (cause in title, toast, banner), so two long similar labels stay whole.
test("a lost link keeps the device name", async ({ page }) => {
  const lostName = "Neon A participant 15";
  const okName = "Neon A participant 14";
  const { backend, cap } = await goLive(page, { devices: [{ ...fx.neon, label: lostName }, { ...neonB(), label: okName }] });
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "RTSP read timed out", gaze_flowing: true };
  const streaming = backend.s.live;
  backend.s.live = (id) => (id === fx.neon.device_id ? fx.liveStreaming(lost) : streaming(id));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming(lost) });
  // The healthy tile selected: an unselected one carries the "Validate <label>" action, a separate layout.
  await liveTile(page, okName).click();
  await settle(page, 300);
  await cap.shot("13c-live-lost-long-label", `Two Neons with long similar labels, the first's video reconnecting: both names whole, the word reads "connection lost" (cause in its title, toast, banner).`, liveTile(page, lostName));
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 300);
  const fits = (l: Locator) => l.evaluate((e) => e.scrollWidth <= e.clientWidth);
  const lostTile = liveTile(page, lostName);
  const name = lostTile.locator("[data-device-name]");
  await expect(name).toHaveText(lostName);
  expect(await fits(name), "lost tile name not truncated at 1024 px").toBe(true);
  const word = lostTile.locator("[data-link-word]");
  await expect(word.locator("[data-link-word-text]")).toHaveText("connection lost");
  await expect(word.locator("[data-link-word-text]")).toBeVisible();
  expect(await fits(word), "word not clipped").toBe(true);
  await expect(word).not.toHaveAttribute("aria-label", /.*/);
  await expect(word).toHaveAttribute("title", /^connection lost: reconnecting video.*RTSP read timed out/);
  await expect(word.locator(".sr-only")).toHaveText(/^connection lost: reconnecting video.*RTSP read timed out$/);
  await expect(lostTile).toHaveAccessibleDescription(/^connection lost: reconnecting video.*RTSP read timed out/);
  const okNameEl = liveTile(page, okName).locator("[data-device-name]");
  await expect(okNameEl).toHaveText(okName);
  expect(await fits(okNameEl), "streaming tile name not truncated at 1024 px").toBe(true);
});

test("device tile well sits on the name line: eight surfaces", async ({ page }) => {
  const p8 = eightSurfaceProfile();
  await goLive(page, { profiles: [p8], activeProfileId: p8.id });
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(8);
  await expectWellOnName(tile, "eight surfaces");
});

test("device tile well sits on the name line: a done validation", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  await completeEpisode(page, backend);
  const tile = liveTile(page, "Neon A");
  await expect(tile.getByText(/^validation #1$/)).toBeVisible();
  await expectWellOnName(tile, "done validation");
});

// The link is said once. Streaming is the green well alone (its word is
// for assistive tech); every other link state shows its word, on the name
// line, so the tile's height never follows the link.
test("device tile link word: shown only off streaming, height kept", async ({ page }) => {
  // Two trackers: the tile is a selector button, so it has an accessible name.
  const { backend } = await goLive(page, twoTrackers());
  const tile = liveTile(page, "Neon A");
  const word = tile.locator("[data-link-word]");
  const steps: [DeviceLink, number, RegExp, string][] = [
    [{ kind: "reconnecting", stream: "video", attempt: 2, error: "RTSP read timed out", gaze_flowing: false }, 1, /connection lost/, "bad"],
    [{ kind: "connecting" }, 1, /connecting/, "info"],
    [{ kind: "streaming" }, 0, /streaming/, "ok"],
    [{ kind: "reconnecting", stream: "gaze", attempt: 1, error: "read timed out", gaze_flowing: false }, 1, /connection lost/, "bad"],
    [{ kind: "streaming" }, 0, /streaming/, "ok"],
  ];
  const heights: Record<string, number> = {};
  for (const [link, shown, name, tone] of steps) {
    const where = `${link.kind} (${tone})`;
    backend.s.live = () => fx.liveStreaming(link);
    await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming(link) });
    await settle(page, 300);
    await expect(tile, where).toHaveAttribute("data-tone", tone);
    await expect(word, where).toHaveCount(shown);
    await expect(tile, where).toHaveAccessibleDescription(name);
    await expect(tile, where).toHaveAccessibleName("Neon A");
    if (shown) {
      await expect(word, where).toBeVisible();
      await expect(word, where).toHaveAttribute("data-tone", tone);
      expect((await word.boundingBox())!.width, `${where}: the word is rendered, not clipped to a pixel`).toBeGreaterThan(8);
    }
    await expect(tile.locator('[title="streaming"]'), where).toHaveCount(0);
    heights[link.kind] = (await tile.boundingBox())!.height;
    // The connecting well spins, and only it; reduced motion stops it.
    // Connecting is start-up running as expected, so the well is info.
    if (link.kind === "connecting") {
      await expect(tile.locator('[data-tone-role="well"]'), where).toHaveAttribute("data-tone", "info");
      await expectWaitSpinner(page, "connecting tile");
    }
  }
  expect(Math.abs(heights.streaming - heights.connecting), "tile height, streaming vs connecting").toBeLessThanOrEqual(1);
  expect(Math.abs(heights.streaming - heights.reconnecting), "tile height, streaming vs reconnecting").toBeLessThanOrEqual(1);
});

// A healthy tile says ok once per fact: the well (link) and the surface
// row's word (pose). The bar's shares are magnitudes beside that word (fill), not a second say; the link's hidden word none.
test("device tile says ok once per fact", async ({ page }) => {
  const { backend } = await goLive(page, { activeProfileId: fx.profilePilot.id, live: () => fx.liveOneSurface(), windowSurfaces: () => [fx.counts(30, 29, 0)] });
  const tile = liveTile(page, "Neon A");
  await expect(tile).toHaveAttribute("data-tone", "ok");
  const oks = () =>
    tile.evaluate((el) =>
      Array.from(el.querySelectorAll('[data-tone="ok"]:not([data-tone-role="frame"], [data-tone-role="fill"])'))
        .filter((e) => (e as HTMLElement).checkVisibility())
        .map((e) => (e.hasAttribute("data-surface-word") ? "surface-word" : (e.getAttribute("data-tone-role") ?? e.tagName)))
        .sort(),
    );
  expect(await oks()).toEqual(["surface-word", "well"]);
  // The word cell's text is the visible word alone; the track's
  // sizers (one per word) add no text.
  for (const cell of await tile.locator("[data-surface-word]").locator("..").all()) {
    await expect(cell).toHaveText(await cell.locator("[data-surface-word]").innerText());
  }
  // A warn or bad fact still shows in its tone: gaze stopped, detection skipping.
  const stalled = { ...fx.liveOneSurface(), gaze_throughput: 0, detect_skipped: 9, detect_throughput: 21 };
  backend.s.live = () => stalled;
  await backend.emit("device:live_state", { device_id: 1, state: stalled });
  await settle(page, 300);
  const hz = tile.locator("[data-tally]").getByText(/^0 Hz$/);
  await expect(hz).toBeVisible();
  await expect(hz).toHaveAttribute("data-tone", "bad");
  const det = tile.locator("[data-tally]").getByText(/^det 21\/30 fps$/);
  await expect(det).toBeVisible();
  await expect(det).toHaveAttribute("data-tone", "warn");
});

// With a lost link the panel says why under the start, no hover needed.
test("live, validation: a blocked start says why", async ({ page }) => {
  const start = page.locator("aside").getByRole("button", { name: /^Start validation/ });
  /** The description as text under the start: a real line, not the screen-reader-only copy. */
  const expectShown = async (reason: string) => {
    await expect(start).toHaveAccessibleDescription(reason);
    const id = await start.getAttribute("aria-describedby");
    const line = page.locator(`[id="${id}"]`);
    await expect(line).toHaveText(reason);
    expect((await line.boundingBox())!.height, "reason shown as text").toBeGreaterThan(8);
    const [b, l] = [(await start.boundingBox())!, (await line.boundingBox())!];
    expect(l.y, "reason under the start").toBeGreaterThanOrEqual(b.y + b.height - 0.5);
  };
  const { backend } = await goLive(page);
  await expect(start).toBeEnabled();
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  const streaming = backend.s.live;
  backend.s.live = (id) => ({ ...streaming(id), link: lost });
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: backend.s.live(fx.neon.device_id) });
  await expectShown("This tracker's connection is lost. Start validation once it is back.");
  await start.click({ force: true });
  await settle(page, 300);
  expect(backend.count("validation_start")).toBe(0);

  // One slot for reason and help line: its height holds through lost -> back -> lost and an action in flight,
  // at both widths, before and after a usable episode.
  const slot = page.locator("[data-start-slot]");
  const heights: Record<number, string[]> = {};
  const sample = (at: string) =>
    atWidths(page, async (w) => {
      (heights[w] ??= []).push(`${at} ${(await slot.boundingBox())!.height.toFixed(1)}`);
    });
  const setLink = async (link: DeviceLink | null) => {
    backend.s.live = link ? (id) => ({ ...streaming(id), link }) : streaming;
    await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: backend.s.live(fx.neon.device_id) });
    await settle(page, 300);
  };
  for (const phase of ["unvalidated", "validated"]) {
    await sample(`${phase} lost`);
    await setLink(null);
    await sample(`${phase} back`);
    await setLink(lost);
    await sample(`${phase} lost again`);
    await setLink(null);
    if (phase === "validated") break;
    backend.held.add("validation_start");
    await start.click();
    await expect.poll(() => backend.count("validation_start")).toBe(1);
    await sample("start in flight");
    backend.release("validation_start");
    await expect(page.locator("[data-validating-row]")).toBeVisible();
    backend.s.lagAppliedMs = 12;
    await completeEpisode(page, backend, fx.neon.device_id);
    await expect(page.locator("[data-start-help]")).toHaveCount(0);
    await setLink(lost);
  }
  for (const [w, hs] of Object.entries(heights)) {
    expect(new Set(hs.map((h) => h.split(" ").pop())).size, `slot heights at ${w}: ${hs.join(", ")}`).toBe(1);
  }
});

/** Every landmark and named region on the page with its accessible name (aria-label or aria-labelledby). */
const landmarks = (page: Page) =>
  page.evaluate(() =>
    Array.from(document.querySelectorAll("aside, header, main, nav, footer, [role=region], [role=complementary], [role=banner], [role=main], [role=navigation]"))
      .filter((el) => el.getClientRects().length > 0 || el.closest(".sr-only"))
      .map((el) => {
        const by = el.getAttribute("aria-labelledby");
        const name = el.getAttribute("aria-label") ?? (by ? (document.getElementById(by)?.textContent ?? "").trim() : "");
        return { tag: el.tagName.toLowerCase(), role: el.getAttribute("role") ?? "", name };
      }),
  );
const h1 = (page: Page) => page.getByRole("heading", { level: 1 });
const h2In = (scope: Locator, name: string) => scope.getByRole("heading", { level: 2, name, exact: true });

async function expectLiveLandmarks(page: Page, mode: string) {
  const all = await landmarks(page);
  const names = all.map((l) => l.name).filter(Boolean);
  expect(new Set(names).size, `${mode}: landmark and region names unique: ${JSON.stringify(all)}`).toBe(names.length);
  const aside = all.find((l) => l.tag === "aside");
  expect(aside?.name, `${mode}: the live aside is named`).toBeTruthy();
  return names;
}

// Each screen one h1, sections h2, live landmarks named once.
test("screen headings: one h1 per screen, sections as h2", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await expect(h1(page)).toHaveCount(1);
  await expect(h1(page)).toHaveText("Start a New Session");
  await expect(h2In(page.locator("body"), "Device")).toHaveCount(1);
  const h2AfterH1 = await page.evaluate(() => {
    const a = document.querySelector("h1");
    const b = Array.from(document.querySelectorAll("h2")).find((h) => h.textContent?.trim() === "Device");
    return !!a && !!b && !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
  });
  expect(h2AfterH1, "Device h2 follows the h1 in document order").toBe(true);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(h1(page)).toHaveCount(1);
  await expect(h1(page)).toHaveText("Preparing session");
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect(page.getByRole("button", { name: /Start recording/ })).toBeEnabled({ timeout: 5_000 });
  backend.s.stuckInWarmup = false;
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 10_000 });
  await settle(page, 600);
  await expect(h1(page)).toHaveCount(1);
  await expect(h1(page)).toHaveText("Recording");
  const aside = page.getByRole("complementary", { name: "Recording" });
  await expect(aside).toHaveCount(1);
  for (const name of ["Recording from", "Marks", "Validation"]) await expect(h2In(aside, name), `live h2 ${name}`).toHaveCount(1);
  // Overflowing or focused, the scroll body is a region: its name differs from the aside's.
  await page.setViewportSize({ width: 1024, height: 500 });
  await settle(page, 300);
  await expectLiveLandmarks(page, "recording");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await expect(h1(page)).toHaveCount(1);
  await expect(h1(page)).toHaveText("Session saved");
  await sessionsTab(page).click();
  await expect(h1(page)).toHaveCount(1);
  await expect(h1(page)).toHaveText("Analyse");
});

test("screen headings: one h1 per screen, sections as h2, broadcast-only", async ({ page }) => {
  const bcast = fx.broadcastOnlyProfile;
  await goLive(page, { profiles: [bcast], activeProfileId: bcast.id });
  await expect(h1(page)).toHaveCount(1);
  await expect(h1(page)).toHaveText("Broadcasting");
  const aside = page.getByRole("complementary", { name: "Broadcasting" });
  await expect(h2In(aside, "Broadcasting from")).toHaveCount(1);
  await expect(h2In(aside, "Recording from")).toHaveCount(0);
  await expect(h2In(aside, "Marks")).toHaveCount(0);
  await expect(h2In(aside, "Validation")).toHaveCount(0);
  await page.setViewportSize({ width: 1024, height: 500 });
  await settle(page, 300);
  const names = await expectLiveLandmarks(page, "broadcast-only");
  expect(names.filter((n) => /validation/i.test(n)), "no landmark promises validation").toEqual([]);
});

/** Live state with the monitor (and, with `both`, the second surface too) refused on its residual; link up. */
function refused(both = false): DeviceLiveState {
  const s = fx.liveDegraded();
  const reject = { kind: "high_residual" as const, reproj_err_px: 3.7, max_reproj_err_px: 2.0 };
  return {
    ...s,
    link: { kind: "streaming" },
    surfaces: s.surfaces!.map((x, i) => (i === 0 || both ? { ...x, pose_valid: false, pose_reject: reject, reprojection_error_px: 3.7 } : x)),
  };
}

// The headline names each refusing tracker once, on one line, full text in a hoverable title.
for (const c of [
  { name: "two trackers", over: twoTrackers(), live: () => refused(), ids: [1, 2], text: "Surface pose rejected: Neon A, G3 lab" },
  { name: "one tracker", over: {}, live: () => refused(), ids: [1], text: "Surface pose rejected: Neon A" },
  { name: "one tracker on two surfaces", over: {}, live: () => refused(true), ids: [1], text: "Surface pose rejected: Neon A", lines: 2 },
]) {
  test(`pose-refused headline names each refused tracker on one line: ${c.name}`, async ({ page }) => {
    const { backend } = await goLive(page, c.over);
    await page.setViewportSize({ width: 1024, height: 700 });
    backend.s.live = c.live;
    for (const id of c.ids) await backend.emit("device:live_state", { device_id: id, state: c.live() });
    await settle(page, 600);
    const head = page.locator("[data-pose-headline]");
    await expect(head).toHaveText(c.text);
    await expect(head).toHaveAttribute("title", c.text);
    const box = (await head.boundingBox())!;
    const lh = await head.evaluate((el) => parseFloat(getComputedStyle(el).lineHeight));
    expect(box.height, `${c.name}: one line (${lh} px)`).toBeLessThanOrEqual(lh + 1);
    const hit = await head.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return el.contains(document.elementFromPoint(r.left + 4, r.top + r.height / 2));
    });
    expect(hit, `${c.name}: the headline takes the pointer, so its title shows`).toBe(true);
    if (c.lines) {
      await page.getByTestId("pose-refused-panel").getByText(/what to check/).click();
      await expect(page.getByTestId("pose-refused-panel").locator("details .font-mono")).toHaveCount(c.lines);
    }
  });
}

// Live state lives in the backend; a reloaded WebView rebuilds the live screen from status.
const recTime = (page: Page) => page.locator("[data-rec-time]");
const markCount = (page: Page) => page.locator("[data-mark-count]");
const headerLabel = (page: Page) => page.getByTitle("Session name this recording is saved under");

test("reload mid-recording returns to the live screen", async ({ page }) => {
  const { backend } = await goLive(page, { countsAtStart: { [fx.neon.device_id]: { completed: 2, usable: 1 } } });
  for (let i = 0; i < 3; i++) await page.getByTestId("mark").click();
  await expect(markCount(page)).toHaveText("· 3");
  backend.s.elapsedS = 125;
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  await expect(headerLabel(page)).toHaveText("P15");
  await expect(recTime(page)).toHaveText(/^00:02:0[5-7]$/, { timeout: 2000 });
  // Then it advances 1 s per s (Date.now is pinned here: move it 2 s on).
  await page.clock.setFixedTime(new Date(fx.FIXED_NOW.getTime() + 2000));
  await expect(recTime(page)).toHaveText(/^00:02:0[7-9]$/, { timeout: 2000 });
  await expect(markCount(page)).toHaveText("· 3");
  await page.getByTestId("mark").click();
  await expect(markCount(page)).toHaveText("· 4");
  await expect(liveTile(page, "Neon A").locator("[data-validation-count]")).toHaveText("2 validations");
  expect(backend.count("start_session"), "no second start").toBe(1);
});

test("reload resumes live only while a session is open: idle", async ({ page }) => {
  await open(page);
  await reloadApp(page);
  await expect(startButton(page)).toBeVisible();
  await expect(stopButton(page)).toHaveCount(0);
});

test("reload resumes live only while a session is open: stream-only", async ({ page }) => {
  const bcast = fx.broadcastOnlyProfile;
  await goLive(page, { profiles: [bcast], activeProfileId: bcast.id });
  await reloadApp(page);
  await expect(page.getByRole("button", { name: /Stop broadcast/ })).toBeVisible();
});

/** Start pressed, devices warming up, then the reload. */
async function reloadInWarmup(page: Page) {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect.poll(() => backend.count("start_session")).toBe(1);
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  return backend;
}

test("reload resumes live only while a session is open: warm-up then publish", async ({ page }) => {
  const backend = await reloadInWarmup(page);
  await expect(headerLabel(page)).toHaveCount(0);
  backend.s.elapsedS = 40;
  backend.publishStart();
  // Label and clock from the first status with the recording, not from the reload.
  await expect(headerLabel(page)).toHaveText("P15", { timeout: 2500 });
  await expect(recTime(page)).toHaveText(/^00:00:4[0-2]$/, { timeout: 2500 });
});

test("reload resumes live only while a session is open: warm-up then start failure", async ({ page }) => {
  const backend = await reloadInWarmup(page);
  const listed = backend.count("get_recorded_sessions");
  backend.failStart();
  await expect(startButton(page)).toBeVisible({ timeout: 2000 });
  await expect(toast(page, /Start did not complete; nothing recorded/)).toBeVisible();
  await expect(page.getByText("Session saved")).toHaveCount(0);
  expect(backend.count("get_recorded_sessions"), "session list reloaded").toBeGreaterThan(listed);
});

test("reload resumes live only while a session is open: reload during stop teardown", async ({ page }) => {
  const { backend } = await goLive(page);
  const dir = backend.beginStopTeardown();
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  backend.s.recordings = [fx.asRecording({ ...backend.s.recordings[0], label: "P15", name: "P15" }, { path: dir!, dir_name: "2026-11-05_10-00-00_P15", session_id: "0b1d9999-0000-4000-8000-00000000abcd" }), ...backend.s.recordings];
  backend.finishStopTeardown(dir);
  await expect(startButton(page)).toBeVisible({ timeout: 2000 });
  await expect(toast(page, "2026-11-05_10-00-00_P15")).toBeVisible();
  // A clean close keeps the warn tone and says nothing of problems.
  await expect(toast(page, "2026-11-05_10-00-00_P15")).toHaveAttribute("data-level", "warn");
  await expect(toast(page, /problems/)).toHaveCount(0);
  // No bare 'saved' verdict; the quality word lives in Analyse.
  await expect(toast(page, "2026-11-05_10-00-00_P15")).toContainText(/Open it in Analyse for its quality\.$/);
  await expect(toast(page, /saved/)).toHaveCount(0);
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await sessionsTab(page).click();
  await expect(sessionRow(page, "P15")).toBeVisible();
});

/** The toast a reload into a failed or incomplete teardown leaves: error tone, every problem and the folder, sticky. */
async function expectProblemsToast(page: Page, words: string[]) {
  await expect(startButton(page)).toBeVisible({ timeout: 2000 });
  const ended = toast(page, /ended while the window reloaded/);
  await expect(ended).toHaveCount(1);
  await expect(ended).toHaveAttribute("data-level", "error");
  for (const w of words) await expect(ended).toContainText(w);
  await expect(toast(page, /It was saved/)).toHaveCount(0);
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await settle(page, 4500);
  await expect(ended, "sticky").toHaveCount(1);
}

test("reload during stop teardown that failed names the problems", async ({ page }) => {
  const { backend } = await goLive(page);
  const dir = backend.beginStopTeardown();
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  const problems = ["Neon A: 3 failed disk writes", "journal: 1 failed write"];
  backend.finishStopTeardown(dir, problems);
  await expectProblemsToast(page, [...problems, dir!]);
});

test("reload during stop teardown that failed names the problems: footer not written", async ({ page }) => {
  const { backend } = await goLive(page);
  const dir = backend.beginStopTeardown();
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  // The teardown the reload landed in fails on its own; this window holds no Stop.
  backend.s.endSessionRejectsOnce = true;
  await backend.handle("end_session").catch(() => {});
  await expectProblemsToast(page, ["footer.json could not be written: ui-review mock", dir!]);
});

test("reload during warm-up after an earlier close toasts nothing about it", async ({ page }) => {
  const { backend } = await open(page, { stuckInWarmup: true });
  watchMock(backend);
  // An earlier recording of this app run closed cleanly.
  backend.finishStopTeardown("D:/earlier/2026-11-05_09-00-00_P14");
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect.poll(() => backend.count("start_session")).toBe(1);
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status"), { timeout: 5000 }).toBeGreaterThanOrEqual(polls + 3);
  await expect(toast(page, /window reloaded|It was saved/)).toHaveCount(0);
  // The warm-up fails: nothing of it was recorded, and the earlier folder is not this session's.
  backend.failStart();
  await expect(toast(page, /Start did not complete; nothing recorded/)).toBeVisible({ timeout: 2000 });
  await expect(toast(page, /window reloaded|It was saved|P14/)).toHaveCount(0);
});

test("resume precedes slow session list", async ({ page }) => {
  const { backend } = await goLive(page);
  backend.held.add("get_recorded_sessions");
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible({ timeout: 2500 });
  expect(backend.held.has("get_recorded_sessions"), "the list has not answered").toBe(true);
  backend.release("get_recorded_sessions");
});

test("failed boot status read resumes on the next poll", async ({ page }) => {
  const { backend } = await goLive(page);
  // Every status read fails until the start screen shows: the old page's 1 Hz poll cannot consume the loss before the reload.
  backend.statusReadsFail = true;
  await reloadApp(page);
  await expect(startButton(page)).toBeVisible();
  const polls = backend.count("get_system_status");
  backend.statusReadsFail = false;
  // No Start press: the first poll newer than the lost read resumes.
  await expect(stopButton(page)).toBeVisible({ timeout: 5000 });
  expect(backend.count("get_system_status")).toBeGreaterThan(polls);
  expect(backend.count("start_session"), "no second start").toBe(1);
  expect(backend.recordingOpen, "the recording is still open").toBe(true);
  expect(backend.count("end_session")).toBe(0);
});

test("refused start with failed fresh read resumes on the next poll", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await expect(startButton(page)).toBeVisible();
  // Another client opens a recording behind this window's Start screen.
  await backend.handle("start_session", { deviceIds: [fx.neon.device_id], label: "P15" });
  const polls = backend.count("get_system_status");
  await expect.poll(() => backend.count("get_system_status")).toBeGreaterThan(polls);
  // The refused Start's fresh read is lost, and the polls with it until Start is refused.
  backend.statusReadsFail = true;
  // The name field is locked with the session; Start stays pressable.
  await startButton(page).click();
  await expect.poll(() => backend.count("start_session")).toBe(2);
  await expect(floatStack(page)).toContainText("A recording is already running");
  await expect(startButton(page)).toBeVisible();
  backend.statusReadsFail = false;
  await expect(stopButton(page)).toBeVisible({ timeout: 5000 });
  expect(backend.recordingOpen, "the recording is still open").toBe(true);
  expect(backend.count("end_session")).toBe(0);
});

test("resumed session summary counts connection losses since reload", async ({ page }) => {
  await goLive(page);
  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  await stopButton(page).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  const row = page.locator("div.flex.justify-between").filter({ hasText: "Connection losses" });
  await expect(row).toHaveText(/^Connection losses since reload\s*none$/);
});

test("clock and marks agree across reload", async ({ page }) => {
  await goLive(page, { elapsedS: 3 });
  // A fresh Start counts from the backend's publish too.
  await expect(recTime(page)).toHaveText(/^00:00:0[3-5]$/);
  await page.getByTestId("mark").click();
  await page.getByTestId("mark").click();
  await expect(page.getByTestId("mark-row")).toHaveCount(2);
  await expect(page.getByTestId("marks-earlier")).toHaveCount(0);
  await reloadApp(page);
  await expect(recTime(page)).toHaveText(/^00:00:0[3-5]$/, { timeout: 2000 });
  await expect(markCount(page)).toHaveText("· 2");
  await expect(page.getByTestId("marks-earlier")).toHaveText("Earlier marks are in the journal.");
  await page.getByTestId("mark").click();
  await expect(page.getByTestId("mark-row")).toHaveCount(1);
  await expect(page.getByTestId("mark-row")).toContainText("#3");
});

// A recording that lost rows is replaced, not validated: Stop's line says so, alone.
const FAILED_STOP = "Rows lost to failed disk writes: stop, free disk space, record again. Validation is off until then.";
const WRITE_FAILED_LOG = "Neon A: disk write failed, rows are missing from this recording. Stop, free disk space, then start a new recording.";
const WRITE_BLOCK = "This recording lost rows to failed disk writes: validate in a new recording.";
/** The text of every element `loc` names in aria-describedby: its accessible description. */
const descriptionOf = (loc: Locator) =>
  loc.evaluate((el) => (el.getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean).map((id) => document.getElementById(id)?.textContent ?? "").join(" "));
const stopFooterLines = (page: Page) => page.locator("aside [data-pinned-actions] p[data-tone-role=text]").filter({ hasNotText: /full disk/ });

test("live: a failing disk turns the Stop line into stop advice", async ({ page }) => {
  const { backend } = await goLive(page);
  await expect(stopFooterLines(page), "before the first failed write: the usual line").toHaveText(["Stopping now leaves this recording without a usable validation."]);
  backend.failWrites(3, { [fx.neon.device_id]: 3 });
  await expect(stopFooterLines(page)).toHaveText([FAILED_STOP], { timeout: 5_000 });
  await expect(page.getByTestId("stop-write-failed")).toHaveAttribute("data-tone", "bad");
  await expect(page.getByTestId("stop-no-validation")).toHaveCount(0);
});

test("live: a failing disk turns the Stop line into stop advice, two trackers, one validating", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await expect(stopFooterLines(page)).toHaveText(["Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation."]);
  await expect(page.getByTestId("stop-cancels-validation")).toHaveAttribute("data-tone", "warn");
  backend.failWrites(5, { [fx.g3.device_id]: 5 });
  await expect(stopFooterLines(page)).toHaveText([FAILED_STOP], { timeout: 5_000 });
  await expect(page.getByTestId("stop-cancels-validation")).toHaveCount(0);
  await expect(page.locator("[data-validating-row]"), "the episode still runs").toBeVisible();
});

test("live: a failing disk blocks validation starts", async ({ page }) => {
  const reason = WRITE_BLOCK;
  const { backend } = await goLive(page, twoTrackers());
  await liveTile(page, "Neon A").click();
  backend.failWrites(1240, { [fx.neon.device_id]: 1240 });
  const start = page.getByRole("button", { name: /^Start validation on Neon A/ });
  await expect(start).toHaveAttribute("aria-disabled", "true", { timeout: 5_000 });
  await expect(start).not.toHaveAttribute("data-tone", /.*/);
  // The Stop line says it on screen; the button carries the reason as its description.
  await expect.poll(() => descriptionOf(start)).toContain(reason);
  await expect(page.getByText(reason), "screen-reader only").toHaveClass(/(^|\s)sr-only(\s|$)/);
  await expect(page.getByTestId("stop-write-failed")).toBeVisible();
  // No tile asks for a validation the backend refuses.
  await expect(page.locator(`[data-tile-action="${fx.g3.device_id}"]`)).toHaveCount(0);
  await start.click({ force: true });
  await settle(page, 400);
  expect(backend.count("validation_start"), "no start sent").toBe(0);
  await expect(page.locator("[data-validating-row]")).toHaveCount(0);
  // Permanent, so ahead of a lost link: the reason never promises a start once the link is back.
  const lost: DeviceLink = { kind: "reconnecting", stream: "video", attempt: 2, error: "no UDP packet in 3 s", gaze_flowing: false };
  const streaming = backend.s.live;
  backend.s.live = (id) => ({ ...streaming(id), link: lost });
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: backend.s.live(fx.neon.device_id) });
  await settle(page, 400);
  expect(await descriptionOf(start)).toContain(reason);
  await expect(page.getByText("This tracker's connection is lost. Start validation once it is back.")).toHaveCount(0);
});

// One fact, one site. The advice lives in the red Stop line (alert, names the validation consequence); the pill keeps
// the count; the device line is not toasted; Start validation keeps its reason as description only.
test.describe("write failure has one home", () => {
  const advice = /stop, free disk space, record again/i;
  const toastTexts = (page: Page) => page.locator("[data-toast-line] [data-toast-text]");
  // The sidebar's alerts: the root announcer region (link loss) stays in the DOM, empty, and is not this one.
  const alerts = (page: Page) => page.locator("aside").getByRole("alert");
  /** Every element whose own text, or title, carries the advice. */
  const adviceSites = (page: Page) =>
    page.evaluate((src) => {
      const re = new RegExp(src, "i");
      const own = (el: Element) => Array.from(el.childNodes).filter((n) => n.nodeType === Node.TEXT_NODE).map((n) => n.textContent).join("");
      const visible = (el: Element) => el.getClientRects().length > 0 && !el.closest(".sr-only");
      const all = Array.from(document.querySelectorAll("body *"));
      return {
        text: all.filter((el) => visible(el) && re.test(own(el))).map((el) => el.outerHTML.slice(0, 120)),
        title: all.filter((el) => re.test(el.getAttribute("title") ?? "")).map((el) => el.outerHTML.slice(0, 120)),
      };
    }, advice.source);
  const expectOneHome = async (page: Page) => {
    const alert = alerts(page);
    await expect(alert).toHaveCount(1);
    await expect(alert).toHaveText(FAILED_STOP);
    await expect(alert).toHaveAttribute("data-testid", "stop-write-failed");
    await expect(alert).toHaveAttribute("data-tone", "bad");
    await expect(alert, "the Stop line names the validation consequence").toContainText(/validation is off/i);
    const sites = await adviceSites(page);
    expect(sites.text, "advice visible in exactly one element").toHaveLength(1);
    expect(sites.title, "no title repeats the advice").toEqual([]);
    await expect(page.locator("[data-rec-overlay] [data-write-failures]")).toHaveText(/disk writes failed$/);
    // Refused start: reason in the description, no visible reason line, in the same state as the visible Stop line.
    const start = page.getByRole("button", { name: /^Start validation on/ });
    await expect(start).toHaveAttribute("aria-disabled", "true");
    expect(await descriptionOf(start)).toContain(WRITE_BLOCK);
    await expect(page.getByText(WRITE_BLOCK), "screen-reader only").toHaveClass(/(^|\s)sr-only(\s|$)/);
    await expect(alert).toBeVisible();
  };

  test("one tracker", async ({ page }) => {
    const { backend } = await goLive(page, { writeFailures: 1240, deviceWriteFailures: { [fx.neon.device_id]: 1240 } });
    await backend.emit("device:log", { device_id: 1, level: "ERROR", topic: "write_failures", message: WRITE_FAILED_LOG });
    await settle(page, 600);
    await expect(toastTexts(page)).toHaveCount(0);
    await expect(page.locator("[data-rec-overlay] [data-write-failures]")).toHaveText("1,240 disk writes failed");
    await expectOneHome(page);
  });

  test("consumer-only failures", async ({ page }) => {
    // Consumer stream failed, device rows intact: total counts, every device's own count 0.
    await goLive(page, { ...twoTrackers(), writeFailures: 50, deviceWriteFailures: {} });
    await expect(page.locator("[data-rec-overlay] [data-write-failures]")).toHaveText("50 disk writes failed");
    await expect(page.locator("aside [data-device-write-failures]")).toHaveCount(0);
    await liveTile(page, "Neon A").click();
    await expectOneHome(page);
  });

  test("healthy, then the disk refuses writes", async ({ page }) => {
    const { backend } = await goLive(page);
    await expect(page.getByTestId("stop-no-validation")).toHaveAttribute("data-tone", "neutral");
    await expect(alerts(page)).toHaveCount(0);
    backend.failWrites(1240, { [fx.neon.device_id]: 1240 });
    await backend.emit("device:log", { device_id: 1, level: "ERROR", topic: "write_failures", message: WRITE_FAILED_LOG });
    await expect(alerts(page)).toHaveCount(1, { timeout: 2_500 });
    await expect(alerts(page)).toContainText("stop, free disk space, record again");
    await expect(toastTexts(page)).toHaveCount(0);
    await expect(page.getByTestId("stop-no-validation")).toHaveCount(0);
    await expect(page.locator("[data-rec-overlay] [data-write-failures]")).toHaveText("1,240 disk writes failed");
    await expectOneHome(page);
    // Inserted once: the same node over further polls, never re-announced.
    const node = await alerts(page).elementHandle();
    const polls = backend.count("get_system_status");
    await expect.poll(() => backend.count("get_system_status"), { timeout: 5_000 }).toBeGreaterThanOrEqual(polls + 3);
    await settle(page, 200);
    expect(await node!.evaluate((el) => el.isConnected), "same alert node after 3 polls").toBe(true);
    await expect(alerts(page)).toHaveCount(1);
    await expect(toastTexts(page)).toHaveCount(0);
  });
});

// A surface row's reason line is inside the tile button (presentational): it reaches AT through the description.
test("live: surface reasons reach the tile description", async ({ page }) => {
  // Neon A: the monitor refused on every frame (a reason line), the answer sheet registered; G3 lab: the default, all found.
  await goLive(page, { ...twoTrackers(), windowSurfaces: (id) => (id === fx.neon.device_id ? [fx.counts(30, 0, 0), fx.counts(30, 30, 0)] : undefined) });
  const a = page.locator(`aside [data-device-tile="${fx.neon.device_id}"]`);
  const b = page.locator(`aside [data-device-tile="${fx.g3.device_id}"]`);
  const description = (t: Locator) =>
    t.evaluate((el) => (el.getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean).map((id) => document.getElementById(id)?.textContent ?? "").join(" "));
  const reasonLine = a.locator("[data-surface-reason]").first();
  await expect(reasonLine).toBeVisible({ timeout: 5_000 });
  const reason = (await reasonLine.textContent())!.trim();
  expect(reason, "a reason line").toMatch(/refused|latest frame/);
  await expect.poll(() => description(a)).toContain(reason);
  await expect(b.locator("[data-surface-reason]"), "tile B shows no reason").toHaveCount(0);
  const bText = await description(b);
  for (const surface of fx.profileReading.surfaces.map((s) => s.name)) expect(bText, `no surface name: ${surface}`).not.toContain(surface);
  expect(bText, "no reason on an all-found tile").not.toMatch(/residual|not found|refused/);
});

// The live tile drops the identity line and puts the battery on the
// tally line, so the running validation card stays above the sidebar's fold.
/** `loc`'s box lies inside the sidebar's scroll area, which sits unscrolled. */
async function expectAboveFold(page: Page, loc: Locator, what: string) {
  const area = page.locator("aside .overflow-y-auto").first();
  expect(await area.evaluate((el) => el.scrollTop), `${what}: sidebar not scrolled`).toBe(0);
  const a = (await area.boundingBox())!;
  const b = (await loc.boundingBox())!;
  expect(b, `${what}: rendered`).not.toBeNull();
  expect(b.y >= a.y - 0.5 && b.y + b.height <= a.y + a.height + 0.5, `${what}: y ${b.y}..${b.y + b.height} inside ${a.y}..${a.y + a.height}`).toBe(true);
}

test("live, validation: script and nod progress above the fold with three trackers", async ({ page: wide, browser }) => {
  let page = wide;
  const unscroll = () => page.locator("aside .overflow-y-auto").first().evaluate((el) => (el.scrollTop = 0));
  const complete = () => page.locator("aside").getByRole("button", { name: /^(Complete|Finish early)/ });
  await page.setViewportSize({ width: 1440, height: 900 });
  await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] });
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "true");
  await startEpisode(page);
  // Start scrolls the step into view; the claim is for the unscrolled sidebar.
  await unscroll();
  await settle(page, 300);
  await expectAboveFold(page, page.locator("aside [data-nod-counters]"), "1440x900, three trackers: nod counters");
  await expectAboveFold(page, complete(), "1440x900, three trackers: Complete");

  // The narrow window, two trackers: script and step heading. A fresh page: the mock binds once per page.
  page = await browser.newPage({ viewport: { width: 1024, height: 700 } });
  await goLive(page, twoTrackers());
  await startEpisode(page);
  await unscroll();
  await settle(page, 300);
  await expectAboveFold(page, complete(), "1024x700, two trackers: Complete");
  await expectAboveFold(page, page.locator('aside [data-step="points"]').getByText("Points", { exact: true }), "1024x700, two trackers: Step 1 heading");
  await expectAboveFold(page, page.locator("aside").getByText(/^Say: /).first(), "1024x700, two trackers: script");
  await page.close();
});

// The narrow window, two trackers, nodding step: the counters read without scrolling.
test("live, validation narrow: nod counters above the fold with two trackers", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  const { backend } = await goLive(page, twoTrackers());
  await expect(liveTile(page, "Neon A")).toHaveAttribute("aria-pressed", "true");
  await startEpisode(page);
  const now = await page.evaluate(() => Date.now());
  await page.clock.setFixedTime(new Date(now + 25_000));
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0 };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  const counters = page.locator("aside [data-step='nod'] [data-nod-counters]");
  await expect(counters).toBeVisible();
  // Start and the step change scroll the step into view; the claim is for the unscrolled sidebar.
  await page.locator("aside .overflow-y-auto").first().evaluate((el) => (el.scrollTop = 0));
  await settle(page, 300);
  await expectAboveFold(page, counters, "1024x700, two trackers: nod counters");
});

test("live: tile puts battery on the Hz line, identity in the name title", async ({ page }) => {
  const g3Battery = { level_pct: 8, charging: true, band: "critical" as const, age_s: 120, stale: true, warns: true };
  const { backend } = await open(page, { devices: [{ ...fx.neon }, { ...fx.g3, battery: g3Battery }] });
  watchMock(backend);
  const startFont = await page.locator('[data-battery="ok"]').first().evaluate((el) => getComputedStyle(el).fontFamily);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(stopButton(page)).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);

  const neon = liveTile(page, "Neon A");
  const battery = neon.locator("[data-battery]");
  const tally = neon.locator("[data-tally]");
  const top = async (l: Locator) => (await l.boundingBox())!.y;
  expect(Math.abs((await top(battery)) - (await top(tally))), "battery and tally on one line").toBeLessThanOrEqual(2);
  await expect(tally, "tally holds the rate alone").toHaveText(/^[0-9]+ Hz\s*$/);
  expect(await battery.evaluate((el) => getComputedStyle(el).fontFamily), "battery in the Start tile's face").toBe(startFont);
  const text = await neon.innerText();
  await expect(page.locator("[data-identity]"), "no identity line in live").toHaveCount(0);
  expect(text, "no model line").not.toContain("Pupil Labs Neon");
  expect(text, "no hardware id").not.toContain(fx.neon.hardware_id);
  const title = await neon.locator("[data-device-name]").getAttribute("title");
  for (const part of ["Pupil Labs Neon", fx.neon.hardware_id, `${fx.neon.address}:${fx.neon.port}`]) expect(title, `name title names ${part}`).toContain(part);

  // Worst line, detection skipping on G3 with its critical, stale battery.
  const skipping = { ...fx.liveStreaming(), detect_skipped: 9, detect_throughput: 17 };
  backend.s.live = (id) => (id === fx.g3.device_id ? skipping : fx.liveStreaming());
  await backend.emit("device:live_state", { device_id: fx.g3.device_id, state: skipping });
  await settle(page, 300);
  const g3 = liveTile(page, "G3 lab");
  await expect(g3.locator("[data-tally]")).toHaveText(/^[0-9]+ Hz · det 17[/]26 fps$/);
  const g3Battery$ = g3.locator("[data-battery]");
  // The start check's tone, as on the start tile (one snippet).
  await expect(g3Battery$).toHaveAttribute("data-tone", "warn");
  const fit = await g3Battery$.evaluate((el) => {
    const node = el.firstChild!;
    const at = node.textContent!.indexOf("%");
    const r = document.createRange();
    r.setStart(node, at);
    r.setEnd(node, at + 1);
    const g = r.getBoundingClientRect();
    const b = el.getBoundingClientRect();
    return { g: [g.left, g.right], b: [b.left, b.right] };
  });
  expect(fit.g[0] >= fit.b[0] - 0.5 && fit.g[1] <= fit.b[1] + 0.5, `'%' at ${fit.g} inside battery box ${fit.b}`).toBe(true);
  const tallyFits = await g3.locator("[data-tally]").evaluate((el) => el.scrollWidth <= el.clientWidth + 0.5);
  expect(tallyFits, "Hz and det never truncate").toBe(true);
  const bTitle = await g3Battery$.getAttribute("title");
  expect(bTitle).toContain("Battery 8 %");
  expect(bTitle).toContain("charging");
  expect(bTitle).toContain("read");
});

// ── The surface reason slot holds over the strip's 60 s span, one line ──

/** One pose bin at device-second `t`: the monitor (surface 0) refused, registered, or with no judged frame; the answer sheet registered. */
function monitorBin(t: number, monitor: "refused" | "ok" | "none"): PoseBinOut {
  const c = monitor === "refused" ? fx.counts(30, 0, 0) : monitor === "ok" ? fx.counts(30, 30, 0) : fx.counts(0, 0, 0);
  return { ...fx.windowEvent(fx.neon.device_id, t, false, [c, fx.counts(30, 30, 0)]).pose.at(-1)!, t };
}

/** Live with the fixture's 1 Hz windows silenced: only bins pushed by `pushBins` reach the tiles. */
async function liveWithOwnBins(page: Page) {
  const { backend } = await goLive(page, twoTrackers());
  backend.s.windowPatch = (w) => ({ ...w, pose: [], gaze: [] });
  const pushBins = async (bins: PoseBinOut[]) => {
    await backend.emit("device:window", { ...fx.windowEvent(fx.neon.device_id, fx.FIXED_NOW_S), gaze: [], pose: bins });
    await settle(page, 150);
  };
  return { backend, pushBins };
}

/** Bins `from..to` (inclusive), each `word`. */
const binsFrom = (from: number, to: number, word: "refused" | "ok" | "none") => Array.from({ length: to - from + 1 }, (_, i) => monitorBin(from + i, word));

test("surface reason slot holds across refused/ok flips", async ({ page }) => {
  const { pushBins } = await liveWithOwnBins(page);
  const tile = page.locator(`aside [data-device-tile="${fx.neon.device_id}"]`);
  const reason = tile.locator("[data-surface-reason]");
  const mark = page.getByTestId("mark");
  const second = page.locator(`aside [data-device-tile="${fx.g3.device_id}"]`);
  const T = Math.floor(fx.FIXED_NOW_S) + 1000;
  const steps: [PoseBinOut[], string][] = [
    [[monitorBin(T, "refused")], "bad"],
    [[monitorBin(T + 1, "ok")], "neutral"],
    [[monitorBin(T + 2, "refused")], "bad"],
    [[monitorBin(T + 3, "none")], "neutral"],
  ];
  let ys: [number, number] | null = null;
  for (const [bins, tone] of steps) {
    await pushBins(bins);
    await expect(reason).toHaveCount(1);
    await expect(reason).toHaveAttribute("data-tone", tone);
    const now: [number, number] = [(await mark.boundingBox())!.y, (await second.boundingBox())!.y];
    if (ys) expect(now, `Mark and next tile still after a ${tone} reason`).toEqual(ys);
    ys = now;
  }
  // Every second in the span ok (the judged-0 one included): no reason line.
  await pushBins(binsFrom(T + 4, T + 62, "ok"));
  await expect(reason).toHaveCount(0);
});

test("surface reason is one line with full text in title and description", async ({ page }) => {
  const { pushBins } = await liveWithOwnBins(page);
  const tile = page.locator(`aside [data-device-tile="${fx.neon.device_id}"]`);
  const T = Math.floor(fx.FIXED_NOW_S) + 1000;
  await pushBins([monitorBin(T, "refused")]);
  const reason = tile.locator("[data-surface-reason]");
  await expect(reason).toHaveCount(1);
  const text = (await reason.textContent())!.trim();
  expect(text.length).toBeGreaterThan(0);
  expect((await reason.boundingBox())!.height, "one 16 px line").toBeLessThanOrEqual(16.5);
  await expect(reason).toHaveAttribute("title", text);
  const description = await tile.evaluate((el) =>
    (el.getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean).map((id) => document.getElementById(id)?.textContent ?? "").join(" "),
  );
  expect(description).toContain(text);
});

test("reason hold ends with the strip window", async ({ page }) => {
  const { pushBins } = await liveWithOwnBins(page);
  const reason = page.locator(`aside [data-device-tile="${fx.neon.device_id}"] [data-surface-reason]`);
  let B = Math.floor(fx.FIXED_NOW_S) + 1000;
  // 1 refused, then 60 ok: the refused second left the span.
  await pushBins([monitorBin(B, "refused"), ...binsFrom(B + 1, B + 60, "ok")]);
  await expect(reason).toHaveCount(0);
  // 1 refused, then 59 ok: still inside.
  B += 1000;
  await pushBins([monitorBin(B, "refused"), ...binsFrom(B + 1, B + 59, "ok")]);
  await expect(reason).toHaveText("refused in 1 of the last 60 s");
  await expect(reason).toHaveAttribute("data-tone", "neutral");
  // A 20 s gap, then ok bins up to t + 60: out by device time, not by bin count.
  B += 1000;
  await pushBins([monitorBin(B, "refused"), ...binsFrom(B + 21, B + 60, "ok")]);
  await expect(reason).toHaveCount(0);
  // A gap, ok bins t + 30..t + 50: M counts the bins in the span.
  B += 1000;
  await pushBins([monitorBin(B, "refused"), ...binsFrom(B + 30, B + 50, "ok")]);
  await expect(reason).toHaveText("refused in 1 of the last 22 s");
});

// ── Failed disk writes hide every tile's validation ask ──

test("write failures hide the tile validation ask", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()], countsAtStart: { [neonB().device_id]: { completed: 1, usable: 0 } } });
  // Neon A none, G3 lab done without timing, Neon B counted none usable.
  await expect(askOf(page, fx.neon.device_id)).toHaveText(NOT_VALIDATED);
  await expect(tileAction(page, "G3 lab")).toBeVisible();
  backend.s.lagAppliedMs = null;
  await tileAction(page, "G3 lab").click();
  await settle(page, 300);
  await completeEpisode(page, backend, fx.g3.device_id);
  await liveTile(page, "Neon A").click();
  await settle(page, 300);
  await expect(askOf(page, fx.g3.device_id)).toHaveText("Timing not measured yet. Run validation again.");
  await expect(askOf(page, neonB().device_id)).toHaveText("None usable. Run validation again.");

  backend.failWrites(12, { [fx.neon.device_id]: 12 });
  await expect(page.locator("aside [data-validation-ask]")).toHaveCount(0, { timeout: 5_000 });
  await expect(page.getByRole("button", { name: /^Validate / })).toHaveCount(0);
  const empty = await page.evaluate(() =>
    Array.from(document.querySelectorAll("aside [data-device-tile][aria-describedby]")).flatMap((t: Element) =>
      (t.getAttribute("aria-describedby") ?? "").split(" ").filter(Boolean).filter((id: string) => !(document.getElementById(id)?.textContent ?? "").trim()),
    ),
  );
  expect(empty, "every described-by id names text").toEqual([]);
  await expect(page.locator("[data-start-slot]")).toContainText("disk");
});

// ── Remembered addresses on the setup screen ──

test("remembered address row and Remove", async ({ page }) => {
  const refused = "answers, but GazeDeck cannot use it (No connected DIRECT sensors found in device status); check the tracker type and address, or remove it";
  const { backend, cap } = await open(page, {
    remembered: [
      { device_type: "neon", address: "192.168.1.20", port: 8080, refused: null },
      { device_type: "tobii_g3", address: "192.168.1.30", port: 80, refused },
    ],
  });
  watchMock(backend);
  await settle(page);
  const rows = page.locator("[data-remembered]");
  await expect(rows).toHaveCount(2);
  const silent = page.locator('[data-remembered="192.168.1.20:8080"]');
  const bad = page.locator('[data-remembered="192.168.1.30:80"]');
  await expect(silent).toContainText("Neon · 192.168.1.20:8080 · not answering");
  await expect(silent.locator("[data-remembered-state]")).toHaveAttribute("data-tone", "neutral");
  await expect(bad).toContainText(`Tobii G3 · 192.168.1.30:80 · ${refused}`);
  await expect(bad.locator("[data-remembered-state]")).toHaveAttribute("data-tone", "bad");
  await expect(page.locator("[data-toast]"), "a refusal is the row's, never a toast").toHaveCount(0);
  await cap.shot("06c-ready-remembered", "Start screen, two remembered addresses no tracker holds: Neon 192.168.1.20:8080 not answering (muted), Tobii G3 192.168.1.30:80 refused with its reason (rose); each with a grey Remove, only the refusal rose.", page.locator("[data-remembered-list]"), { reveal: true });

  const removeOf = (addr: string) => page.getByRole("button", { name: `Remove ${addr}`, exact: true });
  expect((await removeOf("192.168.1.20:8080").boundingBox())!.height, "row Remove >= 24 px tall (WCAG 2.5.8)").toBeGreaterThanOrEqual(24);
  backend.s.remembered.push({ device_type: "neon", address: "192.168.1.40", port: 8080, refused: null });
  await expect(rows).toHaveCount(3);

  // Keyboard: focus stays in the list after each Remove.
  await removeOf("192.168.1.20:8080").focus();
  await page.keyboard.press("Enter");
  await expect(silent).toHaveCount(0);
  await expect(removeOf("192.168.1.30:80"), "focus on the next row's Remove").toBeFocused();
  expect(backend.count("forget_address")).toBe(1);
  await expect(page.locator("[data-toast]")).toHaveCount(0);
  await removeOf("192.168.1.40:8080").focus();
  await page.keyboard.press("Enter");
  await expect(rows).toHaveCount(1);
  await expect(removeOf("192.168.1.30:80"), "last row gone: focus on the previous Remove").toBeFocused();
  await page.keyboard.press("Enter");
  await expect(rows).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Cannot find your device?" }), "none left: focus on the help link").toBeFocused();
});

test("Remove is a neutral action, rose only on the refusal", async ({ page }) => {
  const refused = "answers, but GazeDeck cannot use it (No connected DIRECT sensors found in device status); check the tracker type and address, or remove it";
  const { backend } = await open(page, {
    remembered: [
      { device_type: "neon", address: "192.168.1.20", port: 8080, refused: null },
      { device_type: "tobii_g3", address: "192.168.1.30", port: 80, refused },
    ],
    devices: [{ ...fx.neon, reachable: false, unreachable_for_s: 42 }],
  });
  watchMock(backend);
  await settle(page);
  const removes = page.locator("[data-remove]");
  await expect(removes).toHaveCount(3);
  const help = (await paintOne(page.getByRole("button", { name: "Cannot find your device?" }))).fg;
  const reason = (await paintOne(page.locator('[data-remembered="192.168.1.30:80"] [data-remembered-state]'))).fg;
  expect(chroma(reason), "refusal sentence stays rose").toBeGreaterThan(0.08);
  for (let i = 0; i < 3; i++) {
    const r = removes.nth(i);
    const what = (await r.getAttribute("aria-label"))!;
    expect(await r.getAttribute("data-tone"), `${what}: no tone`).toBeNull();
    expect(await r.getAttribute("data-tone-role"), `${what}: no tone role`).toBeNull();
    const p = await paintOne(r);
    expect(chroma(p.fg), `${what}: grey ink (rose ~0.22, slate ~0.046)`).toBeLessThan(0.08);
    expect(sameColour(p.fg, help), `${what}: ink of 'Cannot find your device?'`).toBe(true);
    expect(sameColour(p.fg, reason), `${what}: not the refusal's colour`).toBe(false);
    expect((await r.boundingBox())!.height, `${what}: >= 24 px tall (WCAG 2.5.8)`).toBeGreaterThanOrEqual(24);
    expect(contrast(composite(p.fg, p.under), p.under), `${what}: text contrast at rest`).toBeGreaterThanOrEqual(4.5);
    await r.hover();
    await settle(page, 250);
    const h = await paintOne(r);
    const bg = composite(h.bg, h.under);
    expect(contrast(composite(h.fg, bg), bg), `${what}: text contrast on hover`).toBeGreaterThanOrEqual(4.5);
  }
  await page.mouse.move(0, 0);
  // Tile Remove and row Remove end at one x: one column of Remove words.
  const rights = await removes.evaluateAll((els) => els.map((e) => e.getBoundingClientRect().right));
  expect(Math.max(...rights) - Math.min(...rights), `Remove right edges ${rights.join(", ")}`).toBeLessThanOrEqual(1);
  // The row inset follows the tile's parts, none restated: change all four at run time, one edge stays.
  await setTileInset(page, WIDE_INSET);
  await settle(page, 100);
  const moved = await removes.evaluateAll((els) => els.map((e) => e.getBoundingClientRect().right));
  expect(moved[0], "the tile Remove moved with the inset").not.toBeCloseTo(rights[0], 0);
  expect(Math.max(...moved) - Math.min(...moved), `inset changed: Remove right edges ${moved.join(", ")}`).toBeLessThanOrEqual(1);
});

test("removing an unreachable tile keeps focus in the device list", async ({ page }) => {
  const gone = (d: typeof fx.neon, device_id: number, label: string) => ({ ...d, device_id, label, reachable: false, unreachable_for_s: 42 });
  const { backend } = await open(page, { devices: [gone(fx.neon, 1, "Neon A"), gone(fx.g3, 2, "G3 lab"), gone(fx.neon, 3, "Neon B")] });
  watchMock(backend);
  await settle(page);
  const removes = page.locator("[data-remove]");
  await expect(removes).toHaveCount(3);
  const names = await removes.evaluateAll((els) => els.map((e) => e.getAttribute("aria-label")!));
  const btn = (n: string) => page.getByRole("button", { name: n, exact: true });
  await btn(names[1]).focus();
  await page.keyboard.press("Enter");
  await expect(removes).toHaveCount(2);
  await expect(btn(names[2]), "focus on the next Remove").toBeFocused();
  await page.keyboard.press("Enter");
  await expect(removes).toHaveCount(1);
  await expect(btn(names[0]), "last tile gone: focus on the previous Remove").toBeFocused();
  await page.keyboard.press("Enter");
  await expect(removes).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Cannot find your device?" }), "none left: focus on the help link").toBeFocused();
  expect(backend.count("forget_device")).toBe(3);
});

test("failed Remove keeps focus on its button", async ({ page }) => {
  const { backend } = await open(page, {
    remembered: [
      { device_type: "neon", address: "192.168.1.20", port: 8080, refused: null },
      { device_type: "tobii_g3", address: "192.168.1.30", port: 80, refused: null },
    ],
  });
  watchMock(backend);
  await settle(page);
  const rows = page.locator("[data-remembered]");
  await expect(rows).toHaveCount(2);
  backend.forgetAddressRejectsOnce = true;
  const first = page.getByRole("button", { name: "Remove 192.168.1.20:8080", exact: true });
  await first.focus();
  await page.keyboard.press("Enter");
  await expect(page.locator("[data-toast]").filter({ hasText: "Remove failed" }).first()).toBeVisible();
  await expect(rows).toHaveCount(2);
  await expect(first, "focus stays on the failed row's own Remove").toBeFocused();
});

// The probe's amber ink is the app's verdict, never an age the GUI compares itself.
test("probe ink follows the app's fresh verdict", async ({ page }) => {
  const { backend } = await goLive(page);
  await chartsToggle(page).click();
  const charts = page.locator("#telemetry-charts");
  backend.s.windowPatch = (w) => ({ ...w, probe: w.probe && { ...w.probe, age_s: 40, fresh: true } });
  const old = charts.getByText(/· 40 s$/);
  await expect(old).toBeVisible({ timeout: 5000 });
  await expect(old).not.toHaveAttribute("data-tone", "warn");
  backend.s.windowPatch = (w) => ({ ...w, probe: w.probe && { ...w.probe, age_s: 4, fresh: false } });
  const young = charts.getByText(/· 4 s$/);
  await expect(young).toBeVisible({ timeout: 5000 });
  await expect(young).toHaveAttribute("data-tone", "warn");
});

/** Content-box left of every visible outermost card in the sidebar. */
const cardLefts = (page: Page) =>
  page.locator("aside [data-card]:not([data-card] [data-card])").evaluateAll((els) =>
    els
      .filter((e) => e.getClientRects().length > 0)
      .map((e) => {
        const r = e.getBoundingClientRect();
        const s = getComputedStyle(e);
        return { what: e.getAttribute("data-device-tile") ?? e.getAttribute("data-testid") ?? e.className.slice(0, 40), left: r.left + parseFloat(s.borderLeftWidth) + parseFloat(s.paddingLeft) };
      }),
  );

/** One left edge: every card's content, and the Marks / Validation headings at the first tile's name. */
async function expectOneCardEdge(page: Page, where: string, min: number) {
  const lefts = await cardLefts(page);
  expect(lefts.length, `${where}: cards measured ${JSON.stringify(lefts)}`).toBeGreaterThanOrEqual(min);
  const xs = lefts.map((l) => l.left);
  expect(Math.max(...xs) - Math.min(...xs), `${where}: card content lefts ${JSON.stringify(lefts)}`).toBeLessThanOrEqual(0.5);
  const name = (await page.locator("aside [data-device-name]").first().boundingBox())!;
  const headings = await page.locator("aside h2").filter({ hasText: /^(Marks|Validation)/ }).all();
  if (min >= 4) expect(headings.length, `${where}: Marks / Validation headings measured`).toBeGreaterThanOrEqual(1);
  for (const h of headings) {
    const x = (await h.boundingBox())!.x;
    expect(Math.abs(x - name.x), `${where}: heading "${await h.textContent()}" x ${x}, first tile name x ${name.x}`).toBeLessThanOrEqual(1);
  }
}

// Stacked cards in the live sidebar share one content inset, from one token.
const card3 = { ...fx.monitorSurface, name: "Card 3", tag_layouts: { "40": fx.monitorSurface.tag_layouts["0"], "41": fx.monitorSurface.tag_layouts["1"] }, validation_targets: [] };
const profile3 = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000003", name: "Three surfaces", surfaces: [...fx.profileReading.surfaces, card3] };
const U122_SCENARIOS: [string, () => Parameters<typeof goLive>[1], number][] = [
  ["14e three trackers", () => ({ devices: [{ ...fx.neon }, { ...fx.g3 }, neonB()] }), 4],
  ["13b three surfaces", () => ({ profiles: [profile3], activeProfileId: profile3.id, windowSurfaces: () => [fx.counts(30, 14, 0), fx.counts(30, 0, 30), fx.counts(0, 0, 0)] }), 2],
  ["broadcast-only", () => ({ profiles: [fx.broadcastOnlyProfile], activeProfileId: fx.broadcastOnlyProfile.id }), 2],
];
for (const [what, over, min] of U122_SCENARIOS) {
  test(`card content shares one left edge: ${what}`, async ({ page }) => {
    await goLive(page, over());
    await settle(page, 300);
    await atWidths(page, async (width) => {
      await expectOneCardEdge(page, `${what} at ${width}`, min);
      // One token: a wider inset on the root moves every card's content together.
      await page.evaluate(() => document.documentElement.style.setProperty("--card-pad-x", "1.5rem"));
      await settle(page, 100);
      await expectOneCardEdge(page, `${what} at ${width}, --card-pad-x 1.5rem`, min);
      await page.evaluate(() => document.documentElement.style.removeProperty("--card-pad-x"));
      await settle(page, 100);
    });
    expect(await page.locator("[data-device-list]").first().getAttribute("style"), "the device list declares no card variable").not.toMatch(/--card-[\w-]+\s*:/);
  });
}

// Failed writes are permanent for the recording; the start slot keeps no reserve, and the Stop advice fits two lines.
test("write-failed: no reserved band under Start validation, Stop advice in two lines", async ({ page }) => {
  await goLive(page, { writeFailures: 1240, deviceWriteFailures: { [fx.neon.device_id]: 1240 } });
  const start = page.getByRole("button", { name: /^Start validation on/ });
  await expect(start).toHaveAttribute("aria-disabled", "true", { timeout: 5_000 });
  const stopLine = page.getByTestId("stop-write-failed");
  await expect(stopLine).toContainText(/validation is off/i);
  expect((await stopLine.textContent())!.trim().length, "advice <= 100 chars").toBeLessThanOrEqual(100);
  await atWidths(page, async (width) => {
    const b = (await start.boundingBox())!;
    const slot = (await page.locator("[data-start-slot]").boundingBox())!;
    expect(Math.abs(slot.y + slot.height - (b.y + b.height)), `${width}: slot bottom ${slot.y + slot.height}, button bottom ${b.y + b.height}`).toBeLessThanOrEqual(1);
    const card = await page.locator("[data-start-slot]").evaluate((s) => {
      const c = s.closest("[data-card]")!;
      const r = c.getBoundingClientRect();
      const st = getComputedStyle(c);
      let last = true;
      for (let e: Element = s; e !== c; e = e.parentElement!) if (e.nextElementSibling) last = false;
      return { contentBottom: r.bottom - parseFloat(st.borderBottomWidth) - parseFloat(st.paddingBottom), last };
    });
    expect(card.last, `${width}: no episode yet, nothing follows the slot in the card`).toBe(true);
    expect(card.contentBottom - (b.y + b.height), `${width}: card content bottom to button bottom`).toBeLessThanOrEqual(8);
    const h = await stopLine.evaluate((p) => ({ h: p.getBoundingClientRect().height, lh: parseFloat(getComputedStyle(p).lineHeight) }));
    expect(h.h, `${width}: Stop line height ${h.h}, line-height ${h.lh}`).toBeLessThanOrEqual(2 * h.lh + 1);
  });
});
