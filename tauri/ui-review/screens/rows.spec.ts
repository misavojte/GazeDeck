import { test, expect, watchMock, open, goLive, sessionsTab, liveTile, surfaceRow, rowWord, openSessions, runDone, sessionRows, recordFromSessions, episodeRows, startEpisode, completeEpisode } from "./gui";
import type { Locator, Page } from "@playwright/test";
import type { Scenario } from "../backend";
import { domPath, settle } from "../capture";
import * as fx from "../fixtures";
import { runningRecording, everyVerdictEpisodes } from "../fixtures";
import { paints, paintOne, contrast, composite } from "./paint";
import { leftsOf, expectOneX, expectNoOverflow, atWidths, rowsAtWidths } from "./geometry";

/** `list` is judged by `rowOrder` with `minRows` or more rows at both widths,
 *  and the page reports no misaligned row. */
async function expectListInOrder(page: Page, list: Locator, what: string, minRows = 3) {
  const path = await domPath(list);
  for (const { width, check } of await rowsAtWidths(page)) {
    const m = check.measured.find((x) => x.container === path);
    expect(m?.rows ?? 0, `${what} at ${width}: judged with ${minRows}+ rows; measured ${JSON.stringify(check.measured)}`).toBeGreaterThanOrEqual(minRows);
    expect(check.entries, `${what} at ${width}: rowOrder entries`).toEqual([]);
  }
}

/** A study with three surfaces, so a tile has three rows to line up. */
const card3 = {
  ...fx.monitorSurface,
  name: "Card 3",
  tag_layouts: { "40": fx.monitorSurface.tag_layouts["0"], "41": fx.monitorSurface.tag_layouts["1"] },
  validation_targets: [],
};
const profile3 = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-000000000003", name: "Three surfaces", surfaces: [...fx.profileReading.surfaces, card3] };
const surfaceList = (tile: Locator) => tile.locator("[data-surface-list]");

/** Surface rows of one tile: name, count, word and bar in shared columns at
 *  both widths; no name that fits is cut, nothing overflows. */
async function expectSurfaceColumns(page: Page, tile: Locator, what: string) {
  await atWidths(page, async (width) => {
    const w = `${what} at ${width}`;
    await expectOneX(tile.locator("[data-surface-row] > :first-child"), `${w}: names`);
    await expectOneX(tile.locator("[data-surface-tags]"), `${w}: tag counts`);
    await expectOneX(tile.locator("[data-surface-tags]"), `${w}: tag counts, right edge`, 2, "right");
    await expectOneX(tile.locator("[data-surface-word]"), `${w}: words`);
    const bars = tile.locator("[data-surface-row] > [aria-hidden]");
    if ((await bars.count()) > 1) await expectOneX(bars, `${w}: bars`);
    await expectNoOverflow(tile.locator("[data-surface-row], [data-surface-row] > :first-child, [data-surface-list], [data-surface-word]"), w);
  });
}

test("repeated rows share columns: device tile with a reason line", async ({ page }) => {
  // As 13-live-degraded, three surfaces: the monitor refused this second
  // (reason line under it, gaze on it), the sheet not found, the card with
  // no judged frame (no bar).
  const { backend, cap } = await goLive(page, {
    profiles: [profile3],
    activeProfileId: profile3.id,
    windowSurfaces: () => [fx.counts(30, 14, 0), fx.counts(30, 0, 30), fx.counts(0, 0, 0)],
  });
  const tile = liveTile(page, "Neon A");
  await expect(tile.locator("[data-surface-row]")).toHaveCount(3);
  const monitor = surfaceRow(tile, "Monitor");
  const sheet = surfaceRow(tile, "Answer sheet");
  const sheetFill = sheet.locator(":scope > [aria-hidden] [data-tone-role=fill]");
  await expect(rowWord(monitor)).toHaveText("refused");
  await expect(rowWord(monitor)).toHaveAttribute("data-tone", "bad");
  // The reason belongs to its row, on a full-width line under the row's cells.
  await expect(monitor.getByText("refused on 16 of 30 frames")).toBeVisible();
  await expect(sheet.locator("[data-surface-reason]")).toHaveCount(0);
  const box = async (l: Locator) => (await l.boundingBox())!;
  const [rowBox, reasonBox, nameBox] = [await box(monitor), await box(monitor.locator("[data-surface-reason]")), await box(monitor.locator(":scope > :first-child"))];
  expect(Math.abs(reasonBox.x - rowBox.x), "reason left = row left").toBeLessThanOrEqual(1);
  expect(Math.abs(reasonBox.x + reasonBox.width - (rowBox.x + rowBox.width)), "reason right = row right").toBeLessThanOrEqual(1);
  expect(reasonBox.y, "reason under the row's cells").toBeGreaterThanOrEqual(nameBox.y + nameBox.height - 1);
  // The monitor is in view (refused frames saw its tags), so the sheet out of view is normal: word and share neutral.
  await expect(rowWord(sheet)).toHaveText("not found");
  await expect(rowWord(sheet)).toHaveAttribute("data-tone", "neutral");
  await expect(sheetFill).toHaveAttribute("data-tone", "neutral");
  await expect(rowWord(surfaceRow(tile, "Card 3"))).toHaveText("no video");
  await expect(surfaceRow(tile, "Card 3").locator(":scope > [aria-hidden]")).toHaveCount(0);
  await expect(tile.locator("[data-gaze-marker]")).toHaveCount(1);
  await cap.shot("13b-live-three-surfaces", "Recording a three-surface study: rows that differ in word, bar and gaze dot share one set of columns; a reason line under the refused row.", tile.getByText("refused on 16 of 30 frames"));
  await expectSurfaceColumns(page, tile, "three rows, reason line");
  await expectListInOrder(page, surfaceList(tile), "surface rows, reason line");
  // The reason line and the validation line start on the name edge (glyphs: a padding moves text, not the box).
  const lefts = await tile.locator("[data-surface-row] > :first-child, [data-surface-reason], [data-validation-ask]").evaluateAll((els) =>
    els.map((el) => {
      const r = document.createRange();
      r.selectNodeContents(el);
      return Math.round(r.getBoundingClientRect().left * 10) / 10;
    }),
  );
  expect(lefts.length, "names, reason line, validation line").toBeGreaterThanOrEqual(5);
  expect(Math.max(...lefts) - Math.min(...lefts), `names, reason line, validation line: left x ${lefts.join(", ")}`).toBeLessThanOrEqual(2);

  // Every judged monitor frame refused, none accepted: still in view.
  backend.s.windowSurfaces = () => [fx.counts(30, 0, 0), fx.counts(30, 0, 30), fx.counts(0, 0, 0)];
  await expect(rowWord(monitor)).toHaveText("refused");
  await expect(monitor.getByText("refused on 30 of 30 frames")).toBeVisible();
  await expect(rowWord(sheet)).toHaveAttribute("data-tone", "neutral");
  await expect(sheetFill).toHaveAttribute("data-tone", "neutral");

  // Monitor and sheet not found, the card with no judged frame: nothing of the device in view, so both rose.
  backend.s.windowSurfaces = () => [fx.counts(30, 0, 30), fx.counts(30, 0, 30), fx.counts(0, 0, 0)];
  await expect(rowWord(surfaceRow(tile, "Card 3"))).toHaveText("no video");
  for (const row of [monitor, sheet]) {
    await expect(rowWord(row)).toHaveText("not found");
    await expect(rowWord(row)).toHaveAttribute("data-tone", "bad");
  }
});

test("device tile reason line stays one line on the name edge", async ({ page }) => {
  // The monitor refused this second: no newest-frame reject reads the short count, one reads the long residual.
  const { backend } = await goLive(page, { windowSurfaces: () => [fx.counts(30, 14, 0), fx.counts(30, 0, 30)] });
  const tile = liveTile(page, "Neon A");
  const reason = tile.locator("[data-surface-reason]");
  const mark = page.getByTestId("mark");
  const LONG = "latest frame: residual 12.3 px over the 6.0 px limit";
  const rejectNow = () => {
    const s = fx.liveStreaming();
    const [first, ...rest] = s.surfaces;
    const reject = { kind: "high_residual" as const, reproj_err_px: 12.3, max_reproj_err_px: 6.0 };
    return { ...s, surfaces: [{ ...first, pose_valid: false, pose_reject: reject, reprojection_error_px: 12.3 }, ...rest] };
  };
  // One line in any face; a wider platform face (12 px stands in) truncates, full text in the title.
  const runs = [
    { at: "normal", size: null, face: false },
    { at: "narrow", size: fx.NARROW, face: false },
    { at: "narrow, wider face", size: fx.NARROW, face: true },
  ];
  for (const { at, size, face } of runs) {
    if (size) await page.setViewportSize(size);
    if (face) await page.addStyleTag({ content: "[data-surface-reason] { font-size: 12px !important; }" });
    backend.s.live = () => fx.liveStreaming();
    await backend.emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
    await expect(reason).toHaveText("refused on 16 of 30 frames");
    const short = (await reason.boundingBox())!;
    const markShort = (await mark.boundingBox())!;
    backend.s.live = rejectNow;
    await backend.emit("device:live_state", { device_id: 1, state: rejectNow() });
    await expect(reason).toHaveText(LONG);
    const long = (await reason.boundingBox())!;
    const markLong = (await mark.boundingBox())!;
    expect(Math.abs(long.height - short.height), `${at}: reason height, short ${short.height} vs long ${long.height}`).toBeLessThanOrEqual(1);
    expect(Math.abs(markLong.y - markShort.y), `${at}: Mark button moved`).toBeLessThanOrEqual(1);
    const fit = await reason.evaluate((el) => ({
      title: el.getAttribute("title"),
      lines: Math.round(el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight)),
    }));
    expect(fit.title, `${at}: full reason in the title`).toBe(LONG);
    expect(fit.lines, `${at}: long reason lines`).toBe(1);
  }
});

// The word track is sized by the words in the face that renders. A
// fixed 3.875rem fit Segoe UI with 2 px spare and overflowed wider faces
// into the gaze track.
test("device tile word track fits a wider face", async ({ page }) => {
  const g3Counts = [fx.counts(30, 24, 6, 0, 20), fx.counts(30, 0, 30), fx.counts(0, 0, 0)];
  await goLive(page, {
    profiles: [profile3],
    activeProfileId: profile3.id,
    devices: [{ ...fx.neon }, { ...fx.g3 }],
    windowSurfaces: (id) => (id === fx.g3.device_id ? g3Counts : [fx.counts(30, 29, 0), fx.counts(30, 0, 30), fx.counts(30, 0, 30)]),
  });
  await page.addStyleTag({ content: '[data-surface-list] { font-family: Verdana, "DejaVu Sans", sans-serif !important; letter-spacing: 0.1em !important; }' });
  await settle(page, 300);
  await expect(rowWord(surfaceRow(liveTile(page, "G3 lab"), "Monitor"))).toHaveText("forward blur");
  await atWidths(page, async (width) => {
    for (const label of ["Neon A", "G3 lab"]) {
      const tile = liveTile(page, label);
      const at = `${label} at ${width}`;
      const problems = await tile.evaluate((t) => {
        const out: string[] = [];
        const tileRight = t.getBoundingClientRect().right;
        for (const row of Array.from(t.querySelectorAll("[data-surface-row]"))) {
          const word = row.querySelector("[data-surface-word]")!.getBoundingClientRect();
          const name = row.firstElementChild as HTMLElement;
          const gaze = row.querySelector("[data-gaze-marker]");
          const tag = name.textContent ?? "";
          if (gaze && word.right > gaze.getBoundingClientRect().left + 0.5) out.push(`${tag}: word right ${word.right} > gaze left ${gaze.getBoundingClientRect().left}`);
          if (word.right > tileRight + 0.5) out.push(`${tag}: word right ${word.right} > tile right ${tileRight}`);
          if (!(name.clientWidth > 0)) out.push(`${tag}: name cell has no width`);
          const r = document.createRange();
          const text = name.firstChild;
          if (!text || !text.textContent) {
            out.push(`${tag}: name cell has no text`);
            continue;
          }
          r.setStart(text, 0);
          r.setEnd(text, 1);
          const c = r.getBoundingClientRect();
          const box = name.getBoundingClientRect();
          if (!(c.width > 0) || c.right > box.right + 0.5) out.push(`${tag}: first character not rendered (${c.width} px, right ${c.right} > ${box.right})`);
        }
        return out;
      });
      expect(problems, at).toEqual([]);
      await expectNoOverflow(tile.locator("[data-surface-word]"), `${at}: words`);
      await expectOneX(tile.locator("[data-surface-word]"), `${at}: words`);
    }
  });
});

test("repeated rows share columns: device tiles while validating", async ({ page }) => {
  // As 14-live-validation, three surfaces: the G3 holds the monitor by
  // forward blur, the Neon from tags.
  const g3Counts = [fx.counts(30, 24, 6, 0, 20), fx.counts(30, 0, 30), fx.counts(0, 0, 0)];
  const { backend } = await goLive(page, {
    profiles: [profile3],
    activeProfileId: profile3.id,
    devices: [{ ...fx.neon }, { ...fx.g3 }],
    windowSurfaces: (id) => (id === fx.g3.device_id ? g3Counts : [fx.counts(30, 29, 0), fx.counts(30, 0, 30), fx.counts(30, 0, 30)]),
  });
  await startEpisode(page);
  const g3 = liveTile(page, "G3 lab");
  const neon = liveTile(page, "Neon A");
  await expect(rowWord(surfaceRow(g3, "Monitor"))).toHaveText("forward blur");
  for (const [tile, what] of [
    [neon, "Neon A"],
    [g3, "G3 lab"],
  ] as const) {
    await expect(tile.locator("[data-surface-row]")).toHaveCount(3);
    await expectSurfaceColumns(page, tile, what);
    await expectListInOrder(page, surfaceList(tile), `${what} surface rows`);
  }

  // A word that changes moves nothing: fixed tracks, not the widest word.
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  const cells = g3.locator("[data-surface-row] > *");
  const before = await leftsOf(cells);
  // The visible word span (not only its cell) keeps its x too.
  const words = g3.locator("[data-surface-word]");
  const wordsBefore = await leftsOf(words);
  backend.s.windowSurfaces = (id) => (id === fx.g3.device_id ? [fx.counts(30, 29, 0), ...g3Counts.slice(1)] : undefined);
  await backend.emit("device:window", fx.windowEvent(fx.g3.device_id, fx.FIXED_NOW_S, false, backend.s.windowSurfaces(fx.g3.device_id)));
  await expect(rowWord(surfaceRow(g3, "Monitor"))).toHaveText("tags");
  await settle(page, 250);
  expect(await leftsOf(cells), "every cell keeps its x when the monitor's word changes").toEqual(before);
  expect(await leftsOf(words), "every visible word keeps its x when the monitor's word changes").toEqual(wordsBefore);

  // Live episode rows: three completed on the Neon, in shared columns. Fair, good, fair lag: the good row has no
  // timing chip, and its verdict badge still starts at the others' x.
  const lag = fx.deviceMetrics("Neon A", true).lag!;
  const withLag = (status: "good" | "fair") => ({ verdict: "all_matched" as const, warnings: [], device: { ...fx.deviceMetrics("Neon A", true), lag: { ...lag, status } }, lag_usable: true });
  backend.s.validationResult = withLag("fair");
  await neon.click();
  await settle(page);
  await completeEpisode(page, backend);
  for (const status of ["good", "fair"] as const) {
    backend.s.validationResult = withLag(status);
    await startEpisode(page);
    await completeEpisode(page, backend);
  }
  await expect(episodeRows(page)).toHaveCount(3);
  await expectListInOrder(page, episodeRows(page).first().locator(".."), "live episode rows");
  await atWidths(page, async (width) => {
    await expectOneX(page.getByTestId("timing-chip"), `timing chips at ${width}`, 2);
    await expectOneX(episodeRows(page).getByTestId("verdict-badge"), `verdict badges at ${width}`, 3);
    await expectNoOverflow(episodeRows(page), `episode rows at ${width}`);
  });
  // A row still selects its episode.
  await episodeRows(page).first().click();
  await expect(episodeRows(page).first()).toHaveAttribute("aria-pressed", "true");
});

// Every cell shows its whole text inside its row (the running recording's row too).
test("recording rows: cells show their whole text", async ({ page }) => {
  await openSessions(page);
  await runDone(page);
  await atWidths(page, async (width) => {
    const bad = await page.locator("[data-session-row]").evaluateAll((rows) =>
      rows.flatMap((row) => {
        const rr = row.getBoundingClientRect();
        const who = (row.querySelector("[data-session-name]")?.textContent ?? "").trim().split(/\s+/)[0];
        return (Array.from(row.querySelectorAll("[role='cell'] > *")) as HTMLElement[]).flatMap((c) => {
          const out: string[] = [];
          if (c.hasAttribute("data-session-name")) return out;
          if (c.scrollWidth > c.clientWidth) out.push(`${who}: text cut (${c.scrollWidth} > ${c.clientWidth})`);
          if (c.getBoundingClientRect().right > rr.right + 0.5) out.push(`${who}: past the row's right edge`);
          return out;
        });
      }),
    );
    expect(bad, `cells at ${width}`).toEqual([]);
  });
});

/** Each cell kind starts at one x in every row, at both widths. */
async function expectSessionColumns(page: Page, what: string) {
  await atWidths(page, async (width) => {
    const w = `${what} at ${width}`;
    // Right edge: the badge sits against the fixations count it qualifies.
    await expectOneX(page.locator("[data-quality]"), `${w}: quality words`, 1, "right");
    await expectOneX(page.locator("[data-session-name]"), `${w}: names`, 3);
    await expectOneX(page.locator("[data-include]"), `${w}: checkboxes`, 3);
    await expectOneX(page.locator("[data-disclosure]"), `${w}: disclosures`, 3);
    await expectNoOverflow(sessionRows(page), w);
  });
}

test("repeated rows share columns: sessions", async ({ page }) => {
  await openSessions(page);
  await runDone(page);
  await expectSessionColumns(page, "20-sessions");
  await expectListInOrder(page, page.locator("[data-session-list]"), "session rows");
});

// One recording mark (REC), the same colour everywhere,
// beside a word, never a tone; one per screen.
test("recording mark is one", async ({ page }) => {
  const { backend } = await open(page, { recordings: [...fx.recordings(fx.profileReading, 14), runningRecording()] });
  watchMock(backend);
  const rec = page.locator("[data-rec]");

  // Before Start: no mark on Start or in the analysis.
  await expect(rec).toHaveCount(0);
  await sessionsTab(page).click();
  await settle(page, 500);
  await expect(rec).toHaveCount(0);

  await recordFromSessions(page);
  // The live screen: the overlay's mark alone.
  await expect(rec).toHaveCount(1);
  const overlay = page.locator("[data-rec-overlay]");
  await expect(overlay.locator("[data-rec]")).toHaveCount(1);
  const word = overlay.locator("[data-rec-word]");
  await expect(word).toBeVisible();
  await expect(word).toHaveText("REC");
  // Measured over the frame, as the canvas marks are: grey 205 and white.
  const fill = (await paintOne(overlay)).bg;
  const ink = (await paintOne(word)).fg;
  for (const grey of [205, 255]) {
    expect(contrast(ink, composite(fill, [grey, grey, grey, 1])), `overlay REC word over grey ${grey}`).toBeGreaterThanOrEqual(4.5);
  }
  // Every text on the pill's own fill (REC, session label, time, gaze samples); a chip with its own fill is judged by its tone.
  const texts = (await paints(overlay.locator("*"))).filter((p) => p.text !== "" && p.bg[3] === 0);
  expect(texts.map((p) => p.text).join(" | "), "pill texts measured").toMatch(/gaze samples/);
  for (const p of texts) {
    for (const grey of [205, 255]) {
      expect(contrast(p.fg, composite(fill, [grey, grey, grey, 1])), `pill text "${p.text}" over grey ${grey}`).toBeGreaterThanOrEqual(4.5);
    }
  }
  expect(await rec.evaluateAll((els) => els.filter((e) => e.hasAttribute("data-tone") || e.hasAttribute("data-tone-role")).length), "REC dots carry no tone").toBe(0);
});

// After Stop: no mark on the summary or in the analysis.
test("recording mark is one: none after Stop", async ({ page }) => {
  await goLive(page, { recordings: [...fx.recordings(fx.profileReading, 14), runningRecording()] });
  const rec = page.locator("[data-rec]");
  await expect(rec).toHaveCount(1);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await expect(rec).toHaveCount(0);
  await sessionsTab(page).click();
  await settle(page, 300);
  await expect(page.locator("[data-session-row]").first()).toBeVisible();
  await expect(rec).toHaveCount(0);
});

test("repeated rows share columns: recorded episodes", async ({ page }) => {
  const cases: [string, Partial<Scenario>][] = [
    ["23-validation-episodes", {}],
    ["23b-validation-verdicts", { validationEpisodes: everyVerdictEpisodes }],
  ];
  for (const [what, over] of cases) {
    const p = what === "23-validation-episodes" ? page : await page.context().newPage();
    await openSessions(p, over);
    for (const d of await p.locator("[data-disclosure]").all()) await d.click();
    await p.locator('[data-detail="validation"]').first().click();
    await settle(p);
    const rows = p.getByRole("dialog").getByTitle("Open this episode's full detail");
    expect(await rows.count(), what).toBeGreaterThanOrEqual(3);
    await expectListInOrder(p, rows.first().locator(".."), what);
    await atWidths(p, async (width) => {
      await expectOneX(rows.getByTestId("verdict-badge"), `${what} at ${width}: verdict badges`, 3);
      await expectOneX(rows.getByTitle("median accuracy", { exact: true }), `${what} at ${width}: accuracy, right edge`, 3, "right");
      await expectNoOverflow(rows, `${what} at ${width}`);
    });
    // A row still opens its episode.
    await rows.first().click();
    await expect(p.getByTestId("episode-verdict")).toBeVisible();
    if (p !== page) await p.close();
  }
});
