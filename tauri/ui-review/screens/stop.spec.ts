import { test, expect, open, watchMock, startButton, toast, goLive, liveTile, noValidationLine, episodeRows, badges, startEpisode, completeEpisode, reloadApp, stopButton, sessionsTab, sessionRow, sessionRows } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { twoTrackers, NOT_VALIDATED } from "../fixtures";
import { TONE, badgeClass } from "../../app/lib/tone";
import type { Scenario } from "../backend";

// The saved summary's verdict is the listing's quality word for the closed folder, as Analyse shows it.
const savedQuality = (page: Page) => page.locator("[data-saved-quality]");
const savedWord = (page: Page) => savedQuality(page).locator(":scope > [data-quality]");
const savedReasons = (page: Page) => savedQuality(page).locator("[data-quality-reasons] li, [data-saved-reasons] li");
const savedDevices = (page: Page) => savedQuality(page).locator("[data-device-quality]");
const savedWell = (page: Page) => page.locator("[data-saved-well]");

async function stopAndSave(page: Page) {
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await settle(page, 600);
}

/** The word, its tone on the icon well, every reason once, verbatim, in the backend's order. */
async function expectQuality(page: Page, c: fx.ClosedListing) {
  const q = c.quality!;
  const tone = { usable: "ok", check: "warn", problem: "bad" }[q.word];
  await expect(savedWord(page)).toHaveText(q.word);
  await expect(savedWell(page)).toHaveAttribute("data-tone", tone);
  await expect(savedWell(page).locator("[data-glyph=tick]")).toHaveCount(q.word === "usable" ? 1 : 0);
  await expect(savedReasons(page)).toHaveText(q.reasons);
  // One line per device only when there are several, each its own word.
  const many = q.devices.length > 1;
  await expect(savedDevices(page)).toHaveText(many ? q.devices.map((d) => `${d.device}: ${d.word}`) : []);
  if (many) for (const [k, d] of q.devices.entries()) await expect(savedDevices(page).nth(k).locator("[data-quality]")).toHaveAttribute("data-tone", { usable: "ok", check: "warn", problem: "bad" }[d.word]);
}

// Titles written whole: a test is found by its literal title.
const HEADLINE_CASES: { key: string; title: string; shot?: [string, string]; timing: RegExp | null }[] = [
  { key: "p06", title: "saved summary headline is the recording quality word: p06", shot: ["15-saved-usable", "Session summary of a usable recording: the word and its sentence."], timing: /Timing corrected\s*yes/ },
  { key: "reading", title: "saved summary headline is the recording quality word: reading", timing: null },
  { key: "p12", title: "saved summary headline is the recording quality word: p12", shot: ["15-saved-validation-failed", "Session summary: one tracker's newest validation not usable, the other not validated."], timing: /Timing corrected\s*not on G3 lab/ },
];
for (const c of HEADLINE_CASES) {
  test(c.title, async ({ page }) => {
    const closed = fx.closedListing(c.key);
    const { cap } = await goLive(page, { ...twoTrackers(), closed });
    await stopAndSave(page);
    await expectQuality(page, closed);
    // In the heading block: after the h1, before the first fact row, no smaller than the h1.
    const h1 = page.getByRole("heading", { name: "Session saved" });
    const label = page.locator("[data-saved-card]").getByText("Label", { exact: true });
    const before = await savedWord(page).evaluate((w, l) => !!(w.compareDocumentPosition(l!) & Node.DOCUMENT_POSITION_FOLLOWING), await label.elementHandle());
    expect(before, "word before the Label row").toBe(true);
    const size = (l: Locator) => l.evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
    expect(await size(savedWord(page))).toBeGreaterThanOrEqual(await size(h1));
    // Large in size only; weight and face are every small chip's, as computed in this app.
    const face = (l: Locator) => l.evaluate((e) => [getComputedStyle(e).fontWeight, getComputedStyle(e).fontFamily]);
    // A small chip beside it, in the same container: the face it inherits is the word's.
    const small = await savedQuality(page).evaluate((box, cls) => {
      const e = document.createElement("span");
      e.className = cls;
      e.textContent = "usable";
      box.append(e);
      const s = getComputedStyle(e);
      const f = [s.fontWeight, s.fontFamily];
      e.remove();
      return f;
    }, badgeClass("ok"));
    expect(await face(savedWord(page)), "saved word weight, family = small chip's").toEqual(small);
    // Each reason starts at the card's left edge, not centred.
    const cardLeft = (await page.locator("[data-saved-card]").boundingBox())!.x;
    for (const li of await savedReasons(page).all()) expect(Math.abs((await li.boundingBox())!.x - cardLeft), "reason on the card's left edge").toBeLessThanOrEqual(0.5);
    // Timing is a fact: no warn tone beside the word.
    const timing = page.locator("[data-saved-timing]");
    if (c.timing) {
      await expect(timing).toHaveText(c.timing);
      const value = timing.locator("span").last();
      await expect(value).not.toHaveAttribute("data-tone", /.*/);
      await expect(value).not.toHaveClass(new RegExp(TONE.text.warn));
    } else {
      await expect(timing).toHaveCount(0);
    }
    if (c.shot) await cap.shot(c.shot[0], c.shot[1], page.getByText("Session saved"), { tabs: true });
  });
}

test("saved summary: no validation reads check with its sentence", async ({ page }) => {
  const closed = fx.closedListing("reading");
  await goLive(page, { ...twoTrackers(), closed });
  await stopAndSave(page);
  await expectQuality(page, closed);
  expect(closed.quality!.reasons.some((r) => r.startsWith("Not validated: no saved validation episode"))).toBe(true);
  // No verdict of its own: no Validation row, no 'none', no Recording complete row.
  const card = page.locator("[data-saved-card]");
  await expect(card.locator("[data-tone=warn]")).toHaveCount(0);
  await expect(card.getByText("Validation", { exact: true })).toHaveCount(0);
  await expect(card.getByText("Recording complete")).toHaveCount(0);
  await expect(page.locator("[data-saved-timing]")).toHaveCount(0);
});

test("saved summary states each fact once", async ({ page }) => {
  await goLive(page);
  await stopAndSave(page);
  const card = page.locator("[data-saved-card]");
  const value = (name: string) => card.getByText(name, { exact: true }).locator("xpath=following-sibling::span");
  // Substring count over the page text, so a fact folded into a longer line
  // (subtitle "label · duration") still counts; the output path may hold the label.
  const out = (await card.getByText("Output", { exact: true }).locator("xpath=following-sibling::*").innerText()).trim();
  const text = (await page.locator("body").innerText()).split(out).join("");
  for (const name of ["Label", "Duration", "Gaze samples received"]) {
    const v = (await value(name).textContent())!.trim();
    expect(text.split(v).length - 1, `${name} ${v} once`).toBe(1);
  }
});

test("a link loss during recording counts in the summary", async ({ page }) => {
  // Counted against the link from before the update: ok, lost, ok
  // during a recording is one loss.
  const { backend } = await goLive(page);
  const lost = fx.liveStreaming({ kind: "reconnecting", stream: "video", attempt: 2, error: "RTSP read timed out", gaze_flowing: false });
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  backend.s.live = () => lost;
  await backend.emit("device:live_state", { device_id: 1, state: lost });
  await expect(page.getByTestId("link-lost-banner")).toBeVisible();
  backend.s.live = () => fx.liveStreaming();
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  await expect(page.getByTestId("link-lost-banner")).toHaveCount(0);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  const row = page.locator("div.flex.justify-between").filter({ hasText: "Connection losses" });
  await expect(row).toHaveText(/^Connection losses\s*1$/);
});

test("saved summary: timing corrected comes from the recording after a reload", async ({ page }) => {
  // The episodes were scored, but this window's own episode list is empty, as
  // after a webview reload or when another client ran them.
  await goLive(page, { ...twoTrackers(), closed: fx.closedListing("p06") });
  await stopAndSave(page);
  await expect(page.locator("[data-saved-timing]")).toHaveText(/Timing corrected\s*yes/);
});

test("saved summary: unreadable validation file reads its sentence", async ({ page }) => {
  const closed = fx.closedListing("p03");
  const { cap } = await goLive(page, { ...twoTrackers(), closed });
  await stopAndSave(page);
  await expectQuality(page, closed);
  // One cause, one line: the file and its consequence together.
  const file = closed.validation!.unreadable[0].split(":")[0];
  const naming = savedReasons(page).filter({ hasText: file });
  await expect(naming).toHaveCount(1);
  await expect(naming).toHaveText(/newest validation episode unreadable/);
  await expect(savedReasons(page).filter({ hasText: /episode unreadable\.$/ })).toHaveCount(0);
  await expect(page.locator("[data-saved-card] [data-tone=warn]")).toHaveCount(0);
  await cap.shot("15-saved-validation-unreadable", "Session summary when a validation file could not be read: the backend's sentence.", page.getByText("Session saved"), { tabs: true });
});

// As `GazeDeck::end_session`: a failed close still ends the recording and stops every device; the folder is kept without footer.
test("failed close ends the session and names the kept folder with its footer error", async ({ page }) => {
  const closed = fx.closedListing("p12");
  const { backend } = await goLive(page, { ...twoTrackers(), endSessionRejectsOnce: true, closed });
  await stopButton(page).click();
  const kept = toast(page, /footer\.json could not be written/).first();
  await expect(kept).toBeVisible({ timeout: 10_000 });
  await expect(kept).toContainText("2026-11-05_10-00-00_P15");
  await expect(startButton(page)).toBeVisible();
  await expect(stopButton(page)).toHaveCount(0);
  expect(backend.s.devices.every((d) => d.active === false), "every device stopped").toBe(true);
  expect(backend.recordingOpen, "no recording stays open").toBe(false);
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await expect(savedQuality(page)).toHaveCount(0);
  await expect(page.getByText("nothing was saved")).toHaveCount(0);
});

const NEXT = (page: Page) => page.getByRole("button", { name: /Start New Session/ });

/** Records the retake P14b and stops at the summary; the closed row's app next label is the scenario's. */
async function stopRetake(page: Page, over: Partial<Scenario>) {
  const { backend } = await open(page, { stopListsRecording: true, ...over });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P14b");
  await startButton(page).click();
  await expect(stopButton(page)).toBeVisible({ timeout: 20_000 });
  await stopAndSave(page);
}

test("after a retake Start New Session offers the app next label", async ({ page }) => {
  await stopRetake(page, { closedNextLabel: "P15", savedRoot: "/home/operator/GazeDeck/recordings" });
  await expect(NEXT(page)).toHaveText(/^Start New Session\s*P15$/);
  await NEXT(page).click();
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
});

test("no next label leaves the name empty after Stop", async ({ page }) => {
  // Every other row offers P15: the closed row's own null decides.
  await stopRetake(page, { closedNextLabel: null });
  await expect(NEXT(page)).toHaveText(/^Start New Session\s*$/);
  await NEXT(page).click();
  await expect(page.locator("#session-id-input")).toHaveValue("");
});

test("Windows closed folder path still offers the next label", async ({ page }) => {
  await stopRetake(page, { closedNextLabel: "P15", savedRoot: "C:\\Users\\operator\\Documents\\GazeDeck\\sessions" });
  await expect(page.getByText("C:\\Users\\operator\\Documents\\GazeDeck\\sessions\\2026-11-05_10-00-00_P14b")).toBeVisible();
  await expect(NEXT(page)).toHaveText(/^Start New Session\s*P15$/);
  await NEXT(page).click();
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
});

test("summary and pill count gaze samples as received", async ({ page }) => {
  await goLive(page);
  // Rows handed to the writer, failed disk writes included.
  await expect(page.locator("[data-rec-time] + span")).toHaveText(/^[\d,]+ gaze samples received$/);
  await stopAndSave(page);
  await expect(page.locator("[data-saved-card]").getByText("Gaze samples received", { exact: true })).toBeVisible();
  await expect(page.locator("[data-saved-card]").getByText("Gaze samples", { exact: true })).toHaveCount(0);
});

const cancelLine = (page: Page) => page.getByTestId("stop-cancels-validation");
/** Record from now on whether the no-validation line is ever in the DOM, however briefly. */
async function watchNoValidationLine(page: Page) {
  await page.evaluate(() => {
    const w = window as any;
    w.__p54Seen = false;
    const seen = () => {
      if (document.querySelector('[data-testid="stop-no-validation"]')) w.__p54Seen = true;
    };
    seen();
    new MutationObserver(seen).observe(document.body, { subtree: true, childList: true, characterData: true });
  });
}
const noValidationLineSeen = (page: Page) => page.evaluate(() => (window as any).__p54Seen as boolean);

test("stop warns: no usable validation", async ({ page }) => {
  const { backend } = await goLive(page);
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves this recording without a usable validation.");
  // A scored but unusable episode is no validation: the line stays.
  backend.s.validationResult = { verdict: "none_matched", warnings: ["No target matched a fixation, so the episode is unusable. Run another one."] };
  await startEpisode(page);
  await expect(noValidationLine(page)).toHaveCount(0);
  await completeEpisode(page, backend);
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves this recording without a usable validation.");
  // A usable one: the line goes at the completion and never flashes back,
  // not for the device leaving flight, not for a poll asked before the count
  // rose and answered after it.
  backend.s.validationResult = { verdict: "all_matched", warnings: [] };
  await startEpisode(page);
  await watchNoValidationLine(page);
  backend.holdStatus = true;
  await expect.poll(() => backend.heldStatusCount, { message: "a 1 Hz poll is in flight" }).toBeGreaterThan(0);
  backend.holdStatus = false;
  await completeEpisode(page, backend);
  backend.releaseStatus();
  await settle(page, 1500);
  await expect(noValidationLine(page)).toHaveCount(0);
  expect(await noValidationLineSeen(page), "the line flashed after the completion").toBe(false);
});

test("stop warns: every device validated", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves Neon A and G3 lab without a usable validation.");
  for (const d of [fx.neon, fx.g3]) {
    await liveTile(page, d.label).click();
    await startEpisode(page);
    await completeEpisode(page, backend, d.device_id);
  }
  await settle(page, 1200);
  await expect(noValidationLine(page)).toHaveCount(0);
});

test("stop warns: names the unvalidated device", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await completeEpisode(page, backend, fx.neon.device_id);
  await settle(page, 1200);
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves G3 lab without a usable validation.");
});

test("stop warns: validation in flight", async ({ page }) => {
  await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  // One click, one sentence: the cancelled episode is never saved, so Neon A is left unvalidated too.
  await expect(stopLines(page)).toHaveText(["Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation."]);
  await expect(cancelLine(page)).toHaveAttribute("data-tone", "warn");
  await expect(noValidationLine(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 1200);
  await expect(cancelLine(page)).toHaveCount(0);
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves Neon A and G3 lab without a usable validation.");
  await expect(noValidationLine(page)).toHaveAttribute("data-tone", "neutral");
});

test("stop warns: one sentence per click, one tracker", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  await expect(stopLines(page)).toHaveText(["Stopping now cancels the validation in progress, leaving this recording without a usable validation."]);
  await expect(cancelLine(page)).toHaveAttribute("data-tone", "warn");
  await completeEpisode(page, backend);
  await settle(page, 1200);
  await expect(stopLines(page)).toHaveCount(0);
  // A usable episode stands: Stop only cancels the new one.
  await startEpisode(page);
  await expect(stopLines(page)).toHaveText(["Stopping now cancels the validation in progress."]);
  await expect(cancelLine(page)).toHaveAttribute("data-tone", "warn");
});

/** Every consequence line under Stop, in order; the disk line is not one. */
const stopLines = (page: Page) => page.locator("aside [data-pinned-actions] p[data-tone-role=text]").filter({ hasNotText: /full disk/ });
/** A tile's validation line reading "Not validated yet". */
const notValidated = (scope: Page | Locator) => scope.getByText(/^Not validated yet/);
/** Record from now on whether the footer ever names `label` as unvalidated. */
async function watchFooterNames(page: Page, label: string) {
  await page.evaluate((label) => {
    const w = window as any;
    w.__namedSeen = false;
    const seen = () => {
      const t = document.querySelector('[data-testid="stop-no-validation"]')?.textContent ?? "";
      if (t.includes(label)) w.__namedSeen = true;
    };
    seen();
    new MutationObserver(seen).observe(document.body, { subtree: true, childList: true, characterData: true });
  }, label);
}
const footerNamedSeen = (page: Page) => page.evaluate(() => (window as any).__namedSeen as boolean);

test("stop warns: two validations in flight name both devices", async ({ page }) => {
  await goLive(page, twoTrackers());
  for (const d of [fx.neon, fx.g3]) {
    await liveTile(page, d.label).click();
    await startEpisode(page);
  }
  // One sentence: both cancelled, both left without a usable validation.
  await expect(stopLines(page)).toHaveText(["Stopping now cancels the validations on Neon A and G3 lab, leaving Neon A and G3 lab without a usable validation."]);
  await expect(cancelLine(page)).toHaveAttribute("data-tone", "warn");
  await expect(noValidationLine(page)).toHaveCount(0);
});

test("critical disk line under Stop names the free amount, no title", async ({ page }) => {
  await goLive(page, { ...twoTrackers(), freeDiskBytes: 1.2 * 1024 ** 3 });
  const line = page.locator("aside [data-pinned-actions] p", { hasText: "A full disk cuts the recording short" });
  await expect(line).toContainText("Disk: 1.2 GB free.");
  await expect(line).not.toContainText(/under \d/i);
  // Rust owns the 2 GB threshold: no mouse-only title restates it.
  expect(await line.getAttribute("title")).toBeNull();
});

test("stop warns: footer lines share one tone", async ({ page }) => {
  await goLive(page, { ...twoTrackers(), freeDiskBytes: 1024 ** 3 });
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  const lines = page.locator("aside [data-pinned-actions] p");
  await expect(lines).toHaveCount(2);
  await expect(lines.nth(0)).toHaveText("Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation.");
  await expect(lines.nth(1)).toContainText("A full disk cuts the recording short");
  const colours = new Set<string>();
  for (const i of [0, 1]) {
    await expect(lines.nth(i)).toHaveAttribute("data-tone", "warn");
    await expect(lines.nth(i)).toHaveAttribute("data-tone-role", "text");
    colours.add(await lines.nth(i).evaluate((el) => getComputedStyle(el).color));
  }
  expect([...colours], "every warn footer line computes one colour").toHaveLength(1);
});

test("stop warns: a failed poll after completion does not name the device", async ({ page }) => {
  const { backend } = await goLive(page, { ...twoTrackers(), statusFailsAfterComplete: true });
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await watchFooterNames(page, "Neon A");
  await completeEpisode(page, backend, fx.neon.device_id);
  await expect(liveTile(page, "Neon A")).toContainText("validation #1");
  await settle(page, 1500);
  await expect(stopLines(page)).toHaveText(["Stopping now leaves G3 lab without a usable validation."]);
  expect(await footerNamedSeen(page), "the footer named Neon A while its episode was not counted").toBe(false);
});

test("stop warns: a failed or cancelled episode leaves tile and footer agreeing", async ({ page }) => {
  // Cancel with no earlier episode.
  const { backend } = await goLive(page, twoTrackers());
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 1200);
  await expect(liveTile(page, "Neon A").getByText(NOT_VALIDATED)).toHaveAttribute("data-tone", "neutral");
  await expect(stopLines(page)).toHaveText(["Stopping now leaves Neon A and G3 lab without a usable validation."]);
  // Cancel after a usable episode.
  await startEpisode(page);
  await completeEpisode(page, backend, fx.neon.device_id);
  await startEpisode(page);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await settle(page, 1200);
  await expect(liveTile(page, "Neon A")).toContainText("validation #1");
  await expect(badges(liveTile(page, "Neon A"))).toHaveCount(1);
  await expect(notValidated(liveTile(page, "Neon A"))).toHaveCount(0);
  await expect(stopLines(page)).toHaveText(["Stopping now leaves G3 lab without a usable validation."]);
});

/** A failed complete, one tracker: after the failure the screen never says
 *  validating beside the no-validation line. */
test("stop warns: a failed or cancelled episode leaves tile and footer agreeing: failed complete", async ({ page }) => {
  const { backend } = await goLive(page, { validationCompleteRejects: true });
  await startEpisode(page);
  await page.evaluate(() => {
    const w = window as any;
    w.__bothSeen = false;
    const seen = () => {
      if (!document.querySelector("[data-toast]")) return;
      if (document.querySelector("[data-validating-line]") && document.querySelector('[data-testid="stop-no-validation"]')) w.__bothSeen = true;
    };
    new MutationObserver(seen).observe(document.body, { subtree: true, childList: true, characterData: true });
  });
  await completeEpisode(page, backend);
  await expect(toast(page, /Validation complete failed/).first()).toBeVisible();
  await settle(page, 1500);
  await expect(liveTile(page, "Neon A").getByText(NOT_VALIDATED)).toHaveAttribute("data-tone", "neutral");
  await expect(stopLines(page)).toHaveText(["Stopping now leaves this recording without a usable validation."]);
  expect(await page.evaluate(() => (window as any).__bothSeen as boolean), "validating beside the no-validation line").toBe(false);
});

test("stop warns: study without validation targets says nothing", async ({ page }) => {
  const plain = {
    ...fx.profileReading,
    id: "7f3c2a10-0000-4000-8000-000000000009",
    name: "No validation study",
    surfaces: fx.profileReading.surfaces.map((s) => ({ ...s, validation_targets: [] })),
  };
  await goLive(page, { ...twoTrackers(), profiles: [plain], activeProfileId: plain.id });
  // The app says the study does not validate: no validation panel at all, the mark stays.
  await expect(page.getByTestId("mark")).toBeVisible();
  await expect(page.getByRole("button", { name: "Start validation" })).toHaveCount(0);
  await expect(notValidated(page)).toHaveCount(0);
  await expect(page.locator("aside").getByText(/usable/)).toHaveCount(0);
  await expect(stopLines(page)).toHaveCount(0);
});

test("validation status from backend counts without a local episode", async ({ page }) => {
  await goLive(page, {
    ...twoTrackers(),
    countsAtStart: { [fx.neon.device_id]: { completed: 1, usable: 1 }, [fx.g3.device_id]: { completed: 1, usable: 0 } },
  });
  const neon = liveTile(page, "Neon A");
  const g3 = liveTile(page, "G3 lab");
  // The done tile's two-line slot: a neutral count, then the toned sentence.
  await expect(neon.locator("[data-validation-count]")).toHaveText("1 validation");
  await expect(neon.locator("[data-validation-count]")).not.toHaveAttribute("data-tone", /./);
  await expect(neon.getByText("1 usable", { exact: true })).toHaveAttribute("data-tone", "ok");
  await expect(notValidated(neon)).toHaveCount(0);
  await expect(neon.getByText(/Timing/)).toHaveCount(0);
  await expect(g3.locator("[data-validation-count]")).toHaveText("1 validation");
  await expect(g3.getByText("None usable. Run validation again.", { exact: true })).toHaveAttribute("data-tone", "warn");
  await expect(stopLines(page)).toHaveText(["Stopping now leaves G3 lab without a usable validation."]);
  await neon.click();
  await settle(page);
  await expect(page.getByRole("button", { name: "Start validation" })).toBeVisible();
  await expect(page.locator("aside [data-notice]")).toHaveCount(0);
  await expect(episodeRows(page)).toHaveCount(0);
});

test("validation status from backend counts: plural", async ({ page }) => {
  await goLive(page, { ...twoTrackers(), countsAtStart: { [fx.neon.device_id]: { completed: 2, usable: 1 } } });
  await expect(liveTile(page, "Neon A").locator("[data-validation-count]")).toHaveText("2 validations");
});

test("validation status from backend counts: next episode numbers on", async ({ page }) => {
  const { backend } = await goLive(page, { ...twoTrackers(), countsAtStart: { [fx.neon.device_id]: { completed: 1, usable: 1 } } });
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await completeEpisode(page, backend, fx.neon.device_id);
  await settle(page, 1200);
  await expect(liveTile(page, "Neon A")).toContainText("validation #2");
  await expect(episodeRows(page)).toHaveCount(1);
  await expect(episodeRows(page).last()).toContainText("#2");
  // The tile, the panel row and the canvas give one number: none says #1.
  await expect(page.getByText(/#1(?!\d)/)).toHaveCount(0);
  await expect(stopLines(page)).toHaveText(["Stopping now leaves G3 lab without a usable validation."]);
});

test("stop warns: footer empty while stopping, session ended after a failed stop", async ({ page }) => {
  const { backend } = await goLive(page, { ...twoTrackers(), endSessionRejectsOnce: true });
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await expect(stopLines(page)).toHaveText(["Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation."]);
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
  await expect.poll(() => backend.count("end_session")).toBe(1);
  await expect(stopLines(page)).toHaveCount(0);
  backend.release("end_session");
  await expect(toast(page, /footer\.json could not be written/).first()).toBeVisible({ timeout: 10_000 });
  // The failed close ended the recording: no Stop, no warning about stopping, no summary.
  await expect(startButton(page)).toBeVisible();
  await expect(stopButton(page)).toHaveCount(0);
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await expect(stopLines(page)).toHaveCount(0);
  await expect(page.getByText("nothing was saved")).toHaveCount(0);
});

// A failed close always ended the session (`stop_recording` detaches first): the screen leaves live whatever the
// client's lock mirror says, and names the kept folder.
const FOOTER_ERROR = /footer\.json could not be written/;

test("failed Stop before any locked poll ends on start screen, folder named", async ({ page }) => {
  const { backend } = await open(page, { ...twoTrackers(), endSessionRejectsOnce: true });
  watchMock(backend);
  // Start's own status read fails too: no locked reply ever clears `startInFlight`.
  backend.statusReadsFail = true;
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  await expect(stopButton(page)).toBeVisible({ timeout: 20_000 });
  backend.statusReadsFail = false;
  await stopButton(page).click();
  await expect(toast(page, /did not close cleanly: footer\.json could not be written.*2026-11-05_10-00-00_P15/).first()).toBeVisible({ timeout: 10_000 });
  await expect(startButton(page)).toBeVisible();
  await expect(stopButton(page)).toHaveCount(0);
  await expect(page.getByText("Session stop failed")).toHaveCount(0);
  await expect(page.getByText("nothing was saved")).toHaveCount(0);
  await page.locator("#session-id-input").fill("P16");
  await expect(startButton(page)).toBeEnabled();
});

test("failed Stop while status reads fail ends on start screen, folder named", async ({ page }) => {
  const { backend } = await goLive(page, { ...twoTrackers(), endSessionRejectsOnce: true });
  await expect(page.locator("[data-rec]")).toBeVisible();
  backend.statusReadsFail = true;
  await stopButton(page).click();
  // The catch's status read fails: the folder live at Stop, with the close's error.
  await expect(toast(page, /did not close cleanly: footer\.json could not be written.*2026-11-05_10-00-00_P15/).first()).toBeVisible({ timeout: 10_000 });
  await expect(startButton(page)).toBeVisible();
  await expect(stopButton(page)).toHaveCount(0);
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await expect(page.getByText("nothing was saved")).toHaveCount(0);
  backend.statusReadsFail = false;
  await expect(page.locator("[data-rec]")).toHaveCount(0, { timeout: 10_000 });
  await page.locator("#session-id-input").fill("P16");
  await expect(startButton(page)).toBeEnabled();
});

test("failed Stop with no poll since Start names no stale folder", async ({ page }) => {
  const { backend } = await open(page, { ...twoTrackers(), stopListsRecording: true, closedNextLabel: "P14" });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P13");
  await startButton(page).click();
  await expect(stopButton(page)).toBeVisible({ timeout: 20_000 });
  // A locked poll with P13's folder applied while live, then reads fail across both sessions.
  const answeredBefore = backend.answered("get_system_status");
  await expect.poll(() => backend.answered("get_system_status"), { timeout: 10_000 }).toBeGreaterThan(answeredBefore);
  backend.statusReadsFail = true;
  await stopAndSave(page);
  // The app's next label fills the name: the stale live evidence disables the field until a poll applies.
  await page.getByRole("button", { name: /Start New Session/ }).click();
  await expect(page.locator("#session-id-input")).toHaveValue("P14");
  backend.s.endSessionRejectsOnce = true;
  await startButton(page).click();
  await expect(stopButton(page)).toBeVisible({ timeout: 20_000 });
  await stopButton(page).click();
  await expect(toast(page, /Session stop failed: footer\.json could not be written/).first()).toBeVisible({ timeout: 10_000 });
  await expect(toast(page, /_P13/)).toHaveCount(0);
  await expect(page.getByText(FOOTER_ERROR).filter({ hasText: "_P13" })).toHaveCount(0);
  await expect(startButton(page)).toBeVisible();
  await expect(stopButton(page)).toHaveCount(0);
  await expect(page.getByText("nothing was saved")).toHaveCount(0);
});

test("stop: tiles keep their validation reading until the summary", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  await completeEpisode(page, backend, fx.neon.device_id);
  await settle(page, 1200);
  await expect(liveTile(page, "Neon A")).toContainText("validation #1");
  backend.held.add("get_recorded_sessions");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect.poll(() => backend.count("end_session")).toBe(1);
  await settle(page, 1500);
  await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
  await expect(liveTile(page, "Neon A")).toContainText("validation #1");
  await expect(badges(liveTile(page, "Neon A"))).toHaveCount(1);
  await expect(notValidated(liveTile(page, "Neon A"))).toHaveCount(0);
  await expect(liveTile(page, "G3 lab").getByText(NOT_VALIDATED)).toBeVisible();
  backend.release("get_recorded_sessions");
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
});

test("live, validation: one owner per validation fact", async ({ page }) => {
  await goLive(page, twoTrackers());
  await liveTile(page, "Neon A").click();
  await startEpisode(page);
  for (const size of [{ width: 1440, height: 900 }, { width: 1024, height: 700 }]) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const at = `${size.width}x${size.height}`;
    await expect(liveTile(page, "Neon A").locator("[data-validating-line]"), at).toHaveAttribute("data-tone", "info");
    await expect(liveTile(page, "G3 lab").getByText(NOT_VALIDATED), at).toHaveAttribute("data-tone", "neutral");
    await expect(page.getByText("No validation yet"), at).toHaveCount(0);
    await expect(stopLines(page), at).toHaveText(["Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation."]);
  }
});

// Stop on a live screen rebuilt after a reload closes the recording the backend holds; no second start, no second folder.
test("Stop after reload closes the open recording, no second folder", async ({ page }) => {
  const { backend } = await goLive(page, { elapsedS: 125, stopListsRecording: true });
  const listed = backend.s.recordings.length;
  await reloadApp(page);
  await stopButton(page).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  expect(backend.count("end_session")).toBe(1);
  expect(backend.count("start_session"), "no second recording").toBe(1);
  await expect(page.getByText("2026-11-05_10-00-00_P15")).toBeVisible();
  // Duration from the backend's publish, not from the reload.
  const duration = page.locator("[data-saved-card]").getByText("Duration", { exact: true }).locator("xpath=following-sibling::span");
  await expect(duration).toHaveText(/^00:02:0[5-9]$/);
  // The list holds exactly one new recording.
  await sessionsTab(page).click();
  await expect(sessionRows(page)).toHaveCount(listed + 1);
  await expect(sessionRow(page, "P15")).toHaveCount(1);
});

// The free-disk read has its own latch; a hung volume holds neither status nor Stop.
test("Stop reaches the summary while the free-disk read hangs", async ({ page }) => {
  const { backend } = await goLive(page);
  const disk = backend.count("get_free_disk_space");
  backend.s.freeDiskHangsAfter = disk;
  const status = backend.count("get_system_status");
  await page.waitForTimeout(3000);
  expect(backend.count("get_free_disk_space"), "one pending read").toBe(disk + 1);
  expect(backend.count("get_system_status"), "status keeps ticking").toBeGreaterThanOrEqual(status + 2);
  await stopButton(page).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 5000 });
});

test("saved summary names each cause of an incomplete recording", async ({ page }) => {
  // One device lost rows to the disk, the journal lost one. Causes reach the summary only as the backend's quality reasons.
  const closed = fx.closedListing("integrity_incomplete");
  const { cap } = await goLive(page, { closed });
  await stopAndSave(page);
  await expectQuality(page, closed);
  expect(closed.problems.length).toBeGreaterThan(0);
  for (const p of closed.problems) await expect(savedReasons(page).filter({ hasText: p }), `${p} once`).toHaveCount(1);
  await expect(page.getByText("Recording complete")).toHaveCount(0);
  await cap.shot("15-saved-incomplete", "Session summary of an incomplete recording: each cause named once, as Analyse names it.", page.getByText("Session saved"), { tabs: true });
});

// The summary shows the backend's sentences and derives nothing from the integrity flags: a sentence no rule
// writes shows verbatim; `problems` reach a read summary only through the quality's reasons.
test("saved summary shows backend problems verbatim", async ({ page }) => {
  const sentinel = "Sentinel 7q: a sentence only the backend could have sent";
  const problem = "Sentinel 8r: a problem the quality already states";
  const { backend } = await goLive(page, { closed: { ...fx.qualityWith("check", [sentinel]), problems: [problem] } });
  // No loss yet: 'none', no warn tone.
  const losses = page.locator("[data-saved-losses]");
  const lost = fx.liveStreaming({ kind: "reconnecting", stream: "video", attempt: 2, error: "RTSP read timed out", gaze_flowing: false });
  await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
  for (let i = 0; i < 2; i++) {
    backend.s.live = () => lost;
    await backend.emit("device:live_state", { device_id: 1, state: lost });
    await expect(page.getByTestId("link-lost-banner")).toBeVisible();
    backend.s.live = () => fx.liveStreaming();
    await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
    await expect(page.getByTestId("link-lost-banner")).toHaveCount(0);
  }
  await stopAndSave(page);
  await expect(savedReasons(page)).toHaveText([sentinel]);
  await expect(page.getByText(problem)).toHaveCount(0);
  // Losses: an unjudged data-gap caution, warn at > 0 with the count.
  await expect(losses).toHaveText("2");
  await expect(losses).toHaveAttribute("data-tone", "warn");
  await expect(losses).toHaveClass(new RegExp(TONE.text.warn));
});

test("saved summary: connection losses none carries no tone", async ({ page }) => {
  await goLive(page);
  await stopAndSave(page);
  const losses = page.locator("[data-saved-losses]");
  await expect(losses).toHaveText("none");
  await expect(losses).not.toHaveAttribute("data-tone", /.*/);
  await expect(losses).not.toHaveClass(new RegExp(TONE.text.warn));
});

test("saved summary shows no cause the backend did not send", async ({ page }) => {
  // Flags no backend pairs with no sentence: the summary must read the sentences alone.
  const closed = { ...fx.closedListing("reading"), integrity: { journal_complete: false, journal_io_failures: 3, consumer_complete: false } };
  await goLive(page, { closed });
  await stopAndSave(page);
  await expectQuality(page, closed);
  for (const t of ["disk write", "journal", "consumer", "incomplete"]) await expect(savedQuality(page)).not.toContainText(t);
});

// With the quality unread, the closed recording's integrity sentences still show, each once, verbatim.
const JOURNAL_CASES: { name: string; integrity: fx.ClosedListing["integrity"]; lines: string[] }[] = [
  { name: "rows refused", integrity: { journal_complete: false, journal_io_failures: 3 }, lines: ["journal: 3 rows not written"] },
  { name: "close failed", integrity: { journal_complete: false, journal_truncated: true }, lines: ["journal cut short when closing"] },
  {
    name: "both",
    integrity: { journal_complete: false, journal_io_failures: 3, journal_truncated: true },
    lines: ["journal: 3 rows not written", "journal cut short when closing"],
  },
  { name: "cause unknown", integrity: { journal_complete: false }, lines: ["journal incomplete (see footer.json)"] },
  { name: "clean", integrity: {}, lines: [] },
];
for (const c of JOURNAL_CASES) {
  test(`saved summary: quality not read says so: ${c.name}`, async ({ page }) => {
    const { cap } = await goLive(page, { closed: { ...fx.QUALITY_UNREAD, integrity: c.integrity, problems: c.lines } });
    await stopAndSave(page);
    await expect(savedWell(page)).toHaveAttribute("data-tone", "neutral");
    await expect(savedWell(page).locator("[data-glyph=tick]")).toHaveCount(0);
    await expect(savedWord(page)).toHaveCount(0);
    await expect(savedReasons(page)).toHaveText(["Quality not read: open this recording in Analyse.", ...c.lines]);
    await expect(savedDevices(page)).toHaveCount(0);
    if (c.name === "both") {
      await cap.shot("15-saved-journal", "Session summary when the quality could not be read: the journal's two causes named.", page.getByText("Session saved"), { tabs: true });
    }
  });
}

// A pending stop ends this session: its held tiles are no choice, and no clock freezes beside 'Stopping...'.
test("stop pending: tiles ignore clicks and show no clock", async ({ page }) => {
  const { backend } = await goLive(page, twoTrackers());
  const neon = liveTile(page, "Neon A");
  const g3 = liveTile(page, "G3 lab");
  await neon.click();
  await startEpisode(page);
  const validating = neon.locator("[data-validating-line]");
  await expect(validating).toHaveText(/validating\s+\d\d:\d\d:\d\d/);
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByRole("button", { name: /Stopping/ })).toBeVisible();
  await expect.poll(() => backend.count("end_session")).toBe(1);
  await g3.click({ force: true });
  await settle(page, 300);
  await expect(neon).toHaveAttribute("aria-pressed", "true");
  await expect(g3).toHaveAttribute("aria-pressed", "false");
  await expect(neon).toHaveAttribute("aria-disabled", "true");
  await expect(g3).toHaveAttribute("aria-disabled", "true");
  await expect(validating).toHaveText(/^\s*validating\s*$/);
  await expect(validating).not.toHaveText(/\d\d:\d\d:\d\d/);
  backend.release("end_session");
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
});
