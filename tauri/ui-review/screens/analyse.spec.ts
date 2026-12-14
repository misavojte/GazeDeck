import { test, expect, clearToasts, watchMock, open, toast, floatStack, goLive, sessionsTab, switchTo, openSessions, showSessions, openThresholds, sessionRow, sessionRows, disclosure, runDone, recordFromSessions, reloadApp, expandAll } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { MockBackend, FIXATIONS_UNREADABLE } from "../backend";
import { domPath, rowOrderOn, settle, WIDTHS } from "../capture";
import * as fx from "../fixtures";
import * as S from "../session-samples";
import type { RecordedSessionInfo, RecordingQuality } from "../../app/lib/types";
import { expectPlotRules } from "./canvas";
import { atWidths, expectInView, textBox } from "./geometry";
import { verdictWord } from "../../app/lib/validation/episode-verdict";

/** The row's own quality word: an opened detail holds device words too. */
const rowWord = (row: Locator) => row.locator(":scope > [role=cell] > [data-quality]");

const SESSION_REFUSAL = "Not available during a session: it would slow live tracking. Stop the session first.";

/** The `path` of every `open_session_folder` the GUI sent. */
const openedFolders = (backend: MockBackend) =>
  backend.calls.filter((c) => c.cmd === "open_session_folder").map((c) => c.args.path as string);

const selectAll = (page: Page) => page.getByRole("checkbox", { name: "Select all recordings" });
const exportButton = (page: Page) => page.locator("[data-export-button]");
/** The header box as drawn: checked and half-ticked, read off the element. */
const headerState = (page: Page) => selectAll(page).evaluate((el: HTMLInputElement) => ({ checked: el.checked, indeterminate: el.indeterminate }));
/** Header clicks until every kept row is ticked: one click from an unticked header; a half-ticked one may clear first. */
async function checkAll(page: Page) {
  const before = await headerState(page);
  if (before.checked) return;
  await selectAll(page).click();
  if (before.indeterminate && !(await headerState(page)).checked) await selectAll(page).click();
  await expect(selectAll(page)).toBeChecked();
}
/** Header clicks until no row is ticked. */
async function clearAll(page: Page) {
  for (let i = 0; i < 2; i++) {
    const s = await headerState(page);
    if (!s.checked && !s.indeterminate) return;
    await selectAll(page).click();
  }
}

test("analyse: one table of the profile's recordings", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  const { backend, cap } = await openSessions(page, { recordings });
  await runDone(page);
  const rows = sessionRows(page);
  await expect(rows).toHaveCount(14);
  await cap.shot("analyse", "Analyse: one table of the profile's recordings, quality as one word, fixations as a count; export below.", page.locator('[data-step="recordings"]'), { tabs: true });
  // No chip anywhere, no Compute, no hint paragraph.
  await expect(page.locator("[data-chip]")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Compute" })).toHaveCount(0);
  expect(backend.calls.filter((c) => c.cmd.startsWith("compute_"))).toEqual([]);
  // Buttons outside the rows carry unique names.
  const names = await page.locator("button, [role='button']").evaluateAll((els) =>
    els.filter((e) => !e.closest("[role='row']") && !e.closest("header, [role='banner']")).map((e) => (e.getAttribute("aria-label") ?? e.textContent ?? "").trim()),
  );
  expect(new Set(names).size, `button names outside rows: ${names.join(" | ")}`).toBe(names.length);
  // Every row's checkbox and disclosure name the recording.
  for (const r of recordings) {
    const row = sessionRow(page, r.label);
    await expect(row.getByRole("checkbox")).toHaveAccessibleName(new RegExp(`${r.label}`));
    await expect(disclosure(row)).toHaveAccessibleName(new RegExp(`${r.label}`));
  }
  // The disclosure opens on Enter and says so.
  const first = disclosure(rows.first());
  await first.focus();
  await expect(first).toHaveAttribute("aria-expanded", "false");
  await page.keyboard.press("Enter");
  await expect(first).toHaveAttribute("aria-expanded", "true");
  await page.keyboard.press("Enter");
  await expect(first).toHaveAttribute("aria-expanded", "false");
  // Tab order: select all, then the rows, then Export.
  await selectAll(page).focus();
  await rows.first().getByRole("checkbox").focus();
  const seen: string[] = [];
  for (let i = 0; i < 14 * 2 + 4 && !seen.includes("export"); i++) {
    await page.keyboard.press("Tab");
    seen.push(await page.evaluate(() => {
      const a = document.activeElement as HTMLElement | null;
      if (a?.hasAttribute("data-export-button")) return "export";
      if (a?.hasAttribute("data-include")) return "include";
      if (a?.hasAttribute("data-disclosure")) return "disclosure";
      return a?.tagName ?? "";
    }));
  }
  expect(seen.at(-1)).toBe("export");
  expect(seen.filter((s) => s === "include")).toHaveLength(13);
  const ring = await exportButton(page).evaluate((el) => {
    const cs = getComputedStyle(el);
    return cs.outlineStyle !== "none" || cs.boxShadow !== "none";
  });
  expect(ring, "Export shows focus").toBe(true);
});

test("analyse: row detail shows validation and latency", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  const { backend, cap } = await openSessions(page, { recordings });
  await runDone(page);
  const withValidation = sessionRow(page, backend.s.recordings[fx.RUSHED_NEWEST_VALIDATION - 1].label);
  await disclosure(withValidation).click();
  const detail = withValidation.locator("[data-row-detail]");
  await expect(detail.locator('[data-detail="validation"]')).toBeVisible();
  await expect(detail.locator('[data-detail="latency"]')).toBeVisible();
  await expect(detail.locator('[data-detail="folder"]')).toHaveCount(1);
  await cap.shot("22-analyse-detail", "A row opened: quality reasons, validation, latency and the folder.", withValidation);
  // The folder button opens this row's folder.
  await detail.locator('[data-detail="folder"]').click();
  await settle(page, 300);
  expect(openedFolders(backend)).toEqual([withValidation.locator("[data-session-name]") && backend.s.recordings[fx.RUSHED_NEWEST_VALIDATION - 1].path]);
  // Validation episodes, then one episode's detail.
  await detail.locator('[data-detail="validation"]').click();
  await settle(page);
  await cap.shot("23-validation-episodes", "List of validation episodes in one recording.", page.getByRole("dialog", { name: "Validation episodes" }));
  await page.getByTitle("Open this episode's full detail").last().click();
  await settle(page, 600);
  await cap.shot("24-validation-detail", "Validation detail: one episode with a missed target and an imprecise lag.", page.getByRole("dialog", { name: "Validation detail" }));
  const shown = fx.validationEpisodes().at(-1)!;
  await expectPlotRules(page, shown.device.targets, shown.accuracy_threshold_deg!);
  await page.keyboard.press("Escape");
  await settle(page);
  if (await page.getByRole("dialog").count()) {
    await page.keyboard.press("Escape");
    await settle(page);
  }
  await detail.locator('[data-detail="latency"]').click();
  await settle(page, 400);
  await expect(page.getByRole("dialog", { name: "Delivery latency" })).toBeVisible();
});

/** Every battery line of `row` starts at its detail's content left, which is the Participant column's left, and sits under the facts line. */
async function expectBatteryUnderFacts(row: Locator, what: string) {
  const left = await row.locator("[data-row-detail]").evaluate((e) => {
    const s = getComputedStyle(e);
    return e.getBoundingClientRect().left + parseFloat(s.borderLeftWidth) + parseFloat(s.paddingLeft);
  });
  const participant = (await row.page().getByRole("columnheader", { name: "Participant", exact: true }).boundingBox())!;
  expect(Math.abs(left - participant.x), `${what}: detail at the Participant column's left`).toBeLessThanOrEqual(2);
  const facts = (await row.locator("[data-detail-facts]").boundingBox())!;
  for (const line of await row.locator('[data-detail="battery"]').all()) {
    const b = (await line.boundingBox())!;
    expect(Math.abs(b.x - left), `${what}: battery line at the detail's left`).toBeLessThanOrEqual(2);
    expect(b.y, `${what}: battery line under the facts`).toBeGreaterThanOrEqual(facts.y + facts.height - 0.5);
  }
}

test("row detail names each device's last battery reading", async ({ page }) => {
  // A complete journal without a reading: says nothing, leaves no gap.
  const plain = fx.recordings(fx.profileReading, 14).find((r) => r.journal_complete === true && r.devices.length > 0 && r.devices.every((d) => !d.last_battery));
  expect(plain, "a complete recording without battery readings").toBeTruthy();
  const recordings = [...fx.batteryRecordings(), plain!];
  const { cap } = await openSessions(page, { recordings, fixationsNoInside: [plain!.path] });
  await runDone(page);
  const batteryOf = async (label: string) => {
    const row = sessionRow(page, label);
    await disclosure(row).click();
    const lines = await row.locator('[data-row-detail] [data-detail="battery"]').allInnerTexts();
    return { row, lines };
  };
  // Closed, two devices: one at 4 % read 25 s before stop, one without a reading.
  const closed = await batteryOf("B1");
  expect(closed.lines).toEqual(["Neon A: Battery 4 %, read 25 s before stop"]);
  await expectBatteryUnderFacts(closed.row, "B1");
  await cap.shot("recording-row-battery", "A closed recording's detail: each device's last battery reading.", closed.row);
  // Not closed: the reading's clock time, never an empty or missing duration.
  const unclosed = await batteryOf("B2");
  expect(unclosed.lines).toHaveLength(1);
  expect(unclosed.lines[0]).toMatch(/^Neon A: Battery 37 %, charging, read at \d{1,2}:\d{2}:\d{2}/);
  for (const bad of ["null", "NaN", "undefined", "before stop"]) expect(unclosed.lines[0]).not.toContain(bad);
  await expectBatteryUnderFacts(unclosed.row, "B2");
  // Not closed, journal cut short, no reading: lost, not absent.
  const lost = await batteryOf("B3");
  expect(lost.lines).toEqual(["Neon A: Battery readings lost (journal cut short)"]);
  // Journal unreadable: unknown, never "No battery reading"; the quality reasons carry the listing's sentence, once.
  const unreadable = await batteryOf("B4");
  expect(unreadable.lines).toEqual([]);
  await expect(unreadable.row.locator("[data-row-detail] [data-quality-reasons]")).toContainText(/battery readings unknown/);
  await expect(unreadable.row.locator('[data-detail="battery"]')).toHaveCount(0);
  const none = await batteryOf(plain!.name);
  expect(none.lines).toEqual([]);
  await expect(none.row.locator("[data-row-detail]")).not.toContainText("battery");
  const detail = (await none.row.locator("[data-row-detail]").boundingBox())!;
  const facts = (await none.row.locator("[data-detail-facts]").boundingBox())!;
  // Only the detail's own bottom padding (4 px, within the 8 px bound): an empty battery box would add a grid gap.
  const pad = await none.row.locator("[data-row-detail]").evaluate((e) => parseFloat(getComputedStyle(e).paddingBottom));
  expect(detail.y + detail.height - (facts.y + facts.height), "no gap under the facts line").toBeLessThanOrEqual(Math.min(8, pad + 0.5));
  // The longest inside sentence wraps inside its slot, never cut.
  const unsizedSlot = none.row.locator(SLOTS.fixations);
  await expect(unsizedSlot).toHaveText(/^\d[\d,]* fixations, none counted inside: no surface size recorded$/);
  await atWidths(page, async (w) => {
    await expectBatteryUnderFacts(closed.row, `${w}: B1`);
    expect(await unsizedSlot.evaluate((e) => e.scrollWidth <= e.clientWidth), `${w}: inside sentence uncut`).toBe(true);
    await expectFactsOnTracks(page, w);
  });
});

/** Each opened row's facts on the table's tracks, each at its column header's left (2 px): fixations Participant, validation Duration, latency Quality, folder Fixations. One first line per row; buttons narrower than their area. */
async function expectFactsOnTracks(page: Page, w: number) {
  const headerLeft = async (name: string) => (await page.getByRole("columnheader", { name, exact: true }).boundingBox())!.x;
  const at: Record<string, number> = { fixations: await headerLeft("Participant"), validation: await headerLeft("Duration"), latency: await headerLeft("Quality"), folder: await headerLeft("Fixations") };
  const lines = await page.locator("[data-detail-facts]").evaluateAll((all, slots) => all.map((l) => {
    const out: Record<string, { x: number; top: number; w: number }> = {};
    for (const [k, sel] of Object.entries(slots)) {
      const b = l.querySelector(sel)!.getBoundingClientRect();
      out[k] = { x: b.left, top: b.top, w: b.width };
    }
    return { slots: out, right: l.getBoundingClientRect().right };
  }), SLOTS);
  expect(lines.length, `${w}: opened rows`).toBeGreaterThan(0);
  for (const [i, l] of lines.entries()) {
    for (const k of Object.keys(SLOTS)) expect(Math.abs(l.slots[k].x - at[k]), `${w}: row ${i + 1} ${k} at its column's left`).toBeLessThanOrEqual(2);
    const tops = Object.values(l.slots).map((s) => s.top);
    expect(Math.max(...tops) - Math.min(...tops), `${w}: row ${i + 1} facts share a first line`).toBeLessThanOrEqual(2);
    // Buttons hug their words: hover and click cover no blank track.
    expect(l.slots.validation.w, `${w}: row ${i + 1} validation hugs`).toBeLessThan(l.slots.latency.x - l.slots.validation.x);
    expect(l.slots.latency.w, `${w}: row ${i + 1} latency hugs`).toBeLessThan(l.slots.folder.x - l.slots.latency.x);
    expect(l.slots.folder.w, `${w}: row ${i + 1} folder hugs`).toBeLessThan(l.right - l.slots.folder.x);
  }
}

const SLOTS = {
  fixations: '[data-detail="fixations"]',
  validation: '[data-detail="validation"], [data-detail-missing="validation"]',
  latency: '[data-detail="latency"], [data-detail-missing="latency"]',
  folder: '[data-detail="folder"]',
};

test("analyse: opened row details share fact slots", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  const [unsized, , broken, , stale] = recordings;
  expect(recordings.some((r) => r.devices.length === 2), "a two-device row").toBe(true);
  await openSessions(page, { recordings, fixationsRejects: { [broken.path]: FIXATIONS_UNREADABLE }, fixationsOutdated: { [stale.path]: ["closed"] }, fixationsNoInside: [unsized.path] });
  await runDone(page);
  await expandAll(page);
  const facts = page.locator("[data-detail-facts]");
  await expect(facts).toHaveCount(14);
  // The rows differ in every slot.
  for (const sel of ['[data-detail="validation"]', '[data-detail-missing="validation"]', '[data-detail="latency"]', '[data-detail-missing="latency"]']) {
    expect(await page.locator(sel).count(), sel).toBeGreaterThan(0);
  }
  // No count: a dash and its words in one element at the slot.
  const dash = sessionRow(page, broken.label).locator(SLOTS.fixations);
  await expect(dash.locator('[aria-hidden="true"]')).toHaveText("\u2013");
  await expect(dash.locator(".sr-only")).toHaveText("no fixation count");
  // Outdated: the cell's count, muted, never "no fixation count".
  const outdated = sessionRow(page, stale.label).locator(SLOTS.fixations);
  await expect(outdated).toHaveText(/^\d[\d,]* fixations, outdated$/);
  const unsizedSlot = sessionRow(page, unsized.label).locator(SLOTS.fixations);
  await expect(unsizedSlot).toHaveText(/^\d[\d,]* fixations, none counted inside: no surface size recorded$/);
  await atWidths(page, async (w) => {
    expect(await unsizedSlot.evaluate((e) => e.scrollWidth <= e.clientWidth), `${w}: inside sentence uncut`).toBe(true);
    await expectFactsOnTracks(page, w);
  });
});

test("ui-review row check judges opened detail lines", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 14) });
  await runDone(page);
  for (let i = 0; i < 4; i++) await disclosure(sessionRows(page).nth(i)).click();
  const lines = page.locator("[data-detail-facts]");
  await expect(lines).toHaveCount(4);
  const first = await domPath(lines.first());
  const before = await rowOrderOn(page);
  expect(before.measured.find((m) => m.container === first)?.rows, "the four opened lines judged as one group").toBe(4);
  expect(before.entries, "aligned lines: no entry").toEqual([]);
  const narrow = async (template: string) => {
    await lines.nth(1).evaluate((e, t) => ((e as HTMLElement).style.gridTemplateColumns = t), template);
    return (await rowOrderOn(page)).entries;
  };
  // The second line given its own template, the table's line names kept (no gap of its own): its slots after a narrowed track move, one group flagged.
  const wide = await narrow("[name] 10rem [dur] 8rem [quality] 7rem [fix] minmax(0,1fr)");
  // Narrowing the fixations area moves validation, latency and folder: one entry each.
  expect(wide.map((e) => e.cell).sort(), "narrowed line flagged").toEqual(["dur", "fix", "quality"]);
  expect(new Set(wide.map((e) => e.container)), "one line group").toEqual(new Set([first]));
  for (const e of wide) expect(e.xs[1], `${e.cell}: the narrowed line moved`).not.toBe(e.xs[0]);
  // Only the latency area narrowed (others as the table's tracks plus its 0.75rem gap): exactly one entry, for the folder slot.
  const one = await narrow("[name] 21.5rem [dur] 12.75rem [quality] 3rem [fix] minmax(0,1fr)");
  expect(one.map((e) => `${e.container} ${e.cell} ${e.kind}`)).toEqual([`${first} fix x`]);
});

test("analyse: quality shows the listing's verdict verbatim", async ({ page }) => {
  const [a, b, c] = fx.recordings(fx.profileReading, 3);
  // Sentinel verdicts no rule gives: the cell shows the app's word and reasons, deriving none of its own.
  const verdicts: Record<string, RecordingQuality> = {
    [a.path]: { word: "usable", reasons: ["Sentinel 7q: fine"], devices: [] },
    [b.path]: { word: "check", reasons: ["Sentinel 7q: one", "Sentinel 7q: two"], devices: [] },
    [c.path]: { word: "problem", reasons: ["Sentinel 7q: lost"], devices: [] },
  };
  const rows = [a, b, c].map((r) => fx.asRecording({ ...S.recordings.reading, quality: verdicts[r.path] }, fx.identity(r)));
  await openSessions(page, { recordings: rows });
  await runDone(page);
  const tone = { usable: "ok", check: "warn", problem: "bad" };
  for (const r of rows) {
    const row = sessionRow(page, r.label);
    const q = rowWord(row);
    const v = verdicts[r.path];
    await expect(q).toHaveText(v.word);
    await expect(q).toHaveAttribute("data-tone", tone[v.word]);
    // No cause lives only on hover: the opened detail shows the reasons first.
    await expect(q).not.toHaveAttribute("title");
    await disclosure(row).click();
    await expect(row.locator("[data-row-detail] [data-quality-reasons] li")).toHaveText(v.reasons);
    await expect(row.locator("[data-row-detail] > :first-child [data-quality-reasons]")).toHaveCount(1);
  }
});

test("analyse: an unvalidated recording reads check", async ({ page }) => {
  // List position 1 is case p01: no validation episode, profile validating.
  const recordings = fx.recordings(fx.profileReading, 1);
  expect(recordings[0].validation).toBeNull();
  const { backend } = await openSessions(page, { recordings }, { held: ["get_sessions_analysis_status"] });
  const row = sessionRow(page, recordings[0].label);
  const q = rowWord(row);
  await disclosure(row).click();
  const expectCheck = async () => {
    await expect(q).toHaveText("check");
    await expect(q).toHaveAttribute("data-tone", "warn");
    await expect(row.locator("[data-row-detail] [data-quality-reasons]")).toContainText(/Not validated/);
  };
  expect(backend.answered("get_sessions_analysis_status"), "status not answered yet").toBe(0);
  await expectCheck();
  backend.release("get_sessions_analysis_status");
  await expect.poll(() => backend.answered("get_sessions_analysis_status"), "status answered").toBeGreaterThan(0);
  await runDone(page);
  await expectCheck();
});

test("analyse: row detail states the verdict once", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  const rushed = recordings[fx.RUSHED_NEWEST_VALIDATION - 1];
  const two = recordings.find((r) => r.quality?.devices.length === 2 && r.validation && r.validation.episode_count > 0);
  expect(two, "a two-device row with validation").toBeTruthy();
  const verdict = rushed.validation?.worst?.verdict;
  expect(verdict, "blessed newest verdict of the rushed row").toBe("points_step_short");
  await openSessions(page, { recordings });
  await runDone(page);
  for (const r of [rushed, two!]) {
    const row = sessionRow(page, r.label);
    await disclosure(row).click();
    const detail = row.locator("[data-row-detail]");
    await expect(detail.locator('[data-detail="validation"]')).toHaveText(/^\d+ validations?$/);
    await expect(detail.locator("[data-testid=verdict-badge]"), `${r.label}: no verdict badge in the detail`).toHaveCount(0);
  }
  // The live badge's word is in the backend's sentence: renaming one side alone fails here.
  const reasons = sessionRow(page, rushed.label).locator("[data-row-detail] [data-quality-reasons]");
  await expect(reasons).toContainText(`not usable: points step ${verdictWord(verdict!)}`);
});

test("analyse: a row shows the listing's name and date verbatim", async ({ page }) => {
  // A name neither the trimmed label nor the id's first 8 characters: only the app's field gives it.
  const [first, ...rest] = fx.recordings(fx.profileReading, 3);
  const wearer = fx.asRecording(first, { label: null, name: "Wearer 3", started_at: null, started_label: "Unknown date" });
  await openSessions(page, { recordings: [wearer, ...rest] });
  await runDone(page);
  const row = page.locator("[data-session-row]").filter({ has: page.locator("[data-session-name]", { hasText: "Wearer 3" }) });
  await expect(row).toHaveCount(1);
  await expect(row.locator("[data-session-name]")).toHaveText("Wearer 3");
  await expect(row.locator("[data-date]")).toHaveText("Unknown date");
});

test("analyse: dates share one fixed-width format", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 14) });
  await runDone(page);
  // Every row must parse: the regex fails an "Unknown date" row, so the fixture is held to have none.
  const cells = await page.locator("[data-session-row] [data-date]").all();
  expect(cells.length, "date cells").toBeGreaterThan(1);
  const rights: number[] = [];
  for (const c of cells) {
    await expect(c).toHaveText(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}$/);
    rights.push((await textBox(c)).right);
  }
  expect(Math.max(...rights) - Math.min(...rights), "date text right edges").toBeLessThanOrEqual(0.5);
});

/** Opens `row`'s detail by keys alone: a disclosure out of the Tab order fails here. */
async function openByKeys(page: Page, row: Locator) {
  await row.locator("[data-include]").focus();
  await page.keyboard.press("Shift+Tab");
  await expect(disclosure(row), "Shift+Tab from the checkbox").toBeFocused();
  await page.keyboard.press("Enter");
}

test("analyse: row detail names each device's verdict", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 12);
  const i = recordings.findIndex((r) => r.quality?.devices.length === 2 && r.quality.word === "problem");
  expect(i, "p12: two devices, problem").toBeGreaterThanOrEqual(0);
  // A long second name: the chips must still share one column.
  const q0 = recordings[i].quality!;
  const old = q0.devices[1].device;
  const long = "Tobii G3 room 2";
  const rename = (s: string) => s.split(old).join(long);
  const q: RecordingQuality = {
    ...q0,
    reasons: q0.reasons.map(rename),
    devices: q0.devices.map((d, k) => (k === 1 ? { ...d, device: long, reasons: d.reasons.map(rename) } : d)),
  };
  recordings[i] = fx.asRecording({ ...recordings[i], quality: q, devices: recordings[i].devices.map((d) => (d.label === old ? { ...d, label: long } : d)) });
  const two = recordings[i];
  const one = recordings.find((r) => r.quality?.devices.length === 1)!;
  expect(one, "a one-device recording").toBeTruthy();
  const { cap } = await openSessions(page, { recordings });
  await runDone(page);
  const tone = { usable: "ok", check: "warn", problem: "bad" };
  // Keyboard only: Shift+Tab from the row's checkbox reaches its disclosure, Enter opens the detail.
  const row = sessionRow(page, two.label);
  await openByKeys(page, row);
  const lines = row.locator("[data-row-detail] [data-device-quality]");
  await expect(lines).toHaveText(q.devices.map((d) => `${d.device}: ${d.word}`));
  expect(q.devices.map((d) => d.word)).toEqual(["problem", "check"]);
  for (const [k, d] of q.devices.entries()) await expect(lines.nth(k).locator("[data-quality]")).toHaveAttribute("data-tone", tone[d.word]);
  const xs = await Promise.all(q.devices.map(async (_, k) => (await lines.nth(k).locator("[data-quality]").boundingBox())!.x));
  expect(Math.abs(xs[0] - xs[1]), "chips share one column").toBeLessThanOrEqual(0.5);
  await expect(row.locator("[data-row-detail] [data-quality-reasons] li")).toHaveText(q.reasons);
  // The row's word stays the recording's, not a device's.
  await expect(rowWord(row)).toHaveText("problem");
  await cap.shot("22e-analyse-quality-reasons", "A two-device row opened: each wearer's word, then the reasons.", row);
  cap.expectShot("22e-analyse-quality-reasons");
  // One device: reasons, no per-device line.
  const single = sessionRow(page, one.label);
  await openByKeys(page, single);
  await expect(single.locator("[data-row-detail] [data-device-quality]")).toHaveCount(0);
  await expect(single.locator("[data-row-detail] [data-quality-reasons] li")).toHaveText(one.quality!.reasons);
});

test("analyse: a verdict grafted onto an unlike row throws", async () => {
  // p13 given validation, grafted onto the datasheet row it sits on: Rust never lists that row.
  const p13 = { ...S.listed.p13, validation: S.listed.p06.validation, quality: S.listed.p06.quality };
  expect(() => fx.graft(S.recordings.datasheet_g3, p13)).toThrow(/datasheet_calibration/);
  expect(() => fx.graft(S.recordings.reading, S.listed.p04)).toThrow(/devices/);
  expect(() => fx.graft(S.recordings.integrity_incomplete, S.listed.p06)).toThrow(/complete/);
  // The default rows graft only like onto like.
  expect(fx.recordings(fx.profileReading, 30)).toHaveLength(30);
});

test("analyse: a failed recording shows on its row", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  const broken = recordings[2];
  const { backend } = await openSessions(page, { recordings, fixationsRejects: { [broken.path]: FIXATIONS_UNREADABLE } });
  await runDone(page);
  const cell = sessionRow(page, broken.label).locator("[data-fixations]");
  await expect(cell).toHaveAttribute("data-fixations", "failed");
  await expect(cell).toHaveText("Failed");
  await expect(cell.getByText("Failed")).toHaveAttribute("title", /gazes\.jsonl\.zst cannot be read/);
  // The others went on.
  await expect(page.locator('[data-fixations="count"]').first()).toBeVisible();
  expect(backend.s.recordings.length).toBe(14);
});

test("row detail says why a row has no fixations", async ({ page }) => {
  // Failed: the cause opened by keyboard, no hover.
  const recordings = fx.recordings(fx.profileReading, 14);
  const broken = recordings[2];
  const { cap } = await openSessions(page, { recordings, fixationsRejects: { [broken.path]: FIXATIONS_UNREADABLE } });
  await runDone(page);
  const row = sessionRow(page, broken.label);
  await disclosure(row).focus();
  await page.keyboard.press("Enter");
  await expect(row.locator("[data-fixations-reason]")).toHaveText(/^Analysis failed: Pupil Neon 1\/gazes\.jsonl\.zst cannot be read/);
  await cap.shot("22c-analyse-failed", "Analyse: a failed row opened, the analysis failure's cause on its own line, no hover.", row);

  // Other format: not judged, its refusal said once, on the fixations reason line.
  const [a, b] = fx.recordings(fx.profileReading, 2);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(a));
  const p2 = await page.context().newPage();
  await openSessions(p2, { recordings: [old, fx.asRecording(S.recordings.reading, fx.identity(b))] });
  await runDone(p2);
  const oldRow = sessionRow(p2, old.label);
  await disclosure(oldRow).click();
  await expect(oldRow.locator("[data-row-detail]").getByText(old.analysis_refusal!, { exact: true })).toHaveCount(1);
  await expect(oldRow.locator("[data-fixations-reason]")).toHaveText(old.analysis_refusal!);
  await p2.close();

  // Not analysed: a run that returned early, nothing pending, no report (the third sample; the first two read outdated).
  const p3 = await page.context().newPage();
  const three = fx.recordings(fx.profileReading, 3);
  const slow = await openSessions(p3, { recordings: three, computeDelayMs: 30_000 });
  await slow.backend.emit("analysis:run", { profile_id: fx.profileReading.id, total: 3, done: 0, computing: null, failures: [], finished: true, waiting_for: null, set_aside: [] });
  const stale = p3.locator("[data-session-row]").filter({ has: p3.locator('[data-fixations="not-analysed"]') }).first();
  await disclosure(stale).click();
  await expect(stale.locator("[data-fixations-reason]")).toHaveText("Not analysed yet: it is analysed when you next open Analyse, or after the next Stop.");
  await p3.close();
});

test("analyse: other-format row wears no quality word", async ({ page }) => {
  const [a, b, c] = fx.recordings(fx.profileReading, 3);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(a));
  // Unclosed in another format: the listing's not-closed sentence is its one damage fact.
  const NOT_CLOSED = OLD_NOT_CLOSED;
  const crashed = fx.withProblems(fx.asRecording({ ...S.recordings.export_old_format, closed: false, integrity: null, complete: null, duration_s: null }, fx.identity(b)), [NOT_CLOSED]);
  await openSessions(page, { recordings: [old, crashed, fx.asRecording(S.recordings.reading, fx.identity(c))] });
  await runDone(page);
  for (const r of [old, crashed]) {
    const row = sessionRow(page, r.label);
    await expect(row.locator("[data-quality]"), r.label ?? "").toHaveCount(0);
    await disclosure(row).click();
    await expect(row.getByText(r.analysis_refusal!, { exact: true }), r.label ?? "").toHaveCount(1);
  }
  await expect(sessionRow(page, old.label).locator("[data-row-problem]")).toHaveCount(0);
  const said = sessionRow(page, crashed.label).locator("[data-row-problem]");
  await expect(said).toHaveText([NOT_CLOSED]);
  // A plain fact: no severity word beside it.
  await expect(sessionRow(page, crashed.label).getByText(/^(problem|check|good)$/i)).toHaveCount(0);
});

test("analyse: number columns keep one right edge", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  const [r0, r1, r2, r3] = recordings;
  // 5-digit outdated: the longest word of the track.
  await openSessions(page, { recordings, fixationCounts: { [r0.path]: 937, [r1.path]: 12045, [r3.path]: 12345 }, fixationsRejects: { [r2.path]: FIXATIONS_UNREADABLE }, fixationsOutdated: { [r3.path]: ["closed"] } });
  await runDone(page);
  const cells = page.locator("[data-fixations]");
  await expect(cells).toHaveText(["937", "12,045", "Failed", "12,345 outdated"]);
  // Text box, not element box: alignment shows where the glyphs end.
  const box = async (l: Locator) => (await l.boundingBox())!;
  const fixHead = page.getByRole("columnheader", { name: "Fixations" });
  const devHead = page.getByRole("columnheader", { name: "Devices" });
  const qualHead = page.getByRole("columnheader", { name: "Quality" });
  const badges = page.locator("[data-quality]");
  for (const w of WIDTHS) {
    await page.setViewportSize({ width: w.width, height: w.height });
    await settle(page, 250);
    const edges = [fixHead, ...(await cells.all())];
    for (const [i, c] of edges.entries()) {
      const b = await box(c);
      expect(Math.abs((await textBox(c)).right - (b.x + b.width)), `${w.width}: fixations ${i} ends at its cell's right edge`).toBeLessThanOrEqual(1);
      expect(Math.abs((await textBox(c)).right - (await textBox(fixHead)).right), `${w.width}: fixations ${i} ends at the header's edge`).toBeLessThanOrEqual(1);
    }
    expect((await textBox(qualHead)).left - (await textBox(devHead)).right, `${w.width}: Devices to Quality header gap`).toBeGreaterThanOrEqual(36);
    // Every row carries a badge, so the loop below checks each one.
    await expect(badges).toHaveCount(4);
    for (const r of recordings) {
      const row = sessionRow(page, r.label);
      const gap = (await box(rowWord(row))).x - (await textBox(row.locator("[data-devices]"))).right;
      expect(gap, `${w.width}: ${r.label} device count to badge gap`).toBeGreaterThanOrEqual(36);
    }
    for (const n of await page.locator("[data-session-name]").all()) {
      expect(await n.evaluate((e) => e.scrollWidth <= e.clientWidth), `${w.width}: ${await n.textContent()} shows whole`).toBe(true);
    }
  }
});

test("analyse: saved thresholds recompute this profile's rows", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 700 });
  await runDone(page);
  const dialog = await openThresholds(page);
  const merge = dialog.getByRole("spinbutton", { name: /Merge distance/ });
  await merge.fill("1.7");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(page.locator('[data-fixations="computing"]').first()).toBeVisible({ timeout: 5000 });
  await runDone(page);
  await expect(page.locator('[data-fixations="count"]')).toHaveCount(3);
  const saved = backend.calls.filter((c) => c.cmd === "set_profile_fixations");
  expect(saved).toHaveLength(1);
  expect(saved[0].args.profileId).toBe(fx.profileReading.id);
  expect(saved[0].args.config.i2mc.merge_dist_deg).toBe(1.7);
});

test("analyse: thresholds refused by name", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 3) });
  await runDone(page);
  const dialog = await openThresholds(page);
  const merge = dialog.getByRole("spinbutton", { name: /Merge distance/ });
  const gate = dialog.getByRole("spinbutton", { name: /Interpolation gate/ });
  await merge.fill("-1");
  await gate.fill("-2");
  await dialog.getByRole("button", { name: "Save" }).click();
  const alert = dialog.getByRole("alert");
  await expect(alert).toContainText("Merge distance must be greater than 0");
  await expect(alert).toContainText("Interpolation gate must be greater than 0");
  await expect(merge).toHaveAttribute("aria-invalid", "true");
  await expect(gate).toHaveAttribute("aria-invalid", "true");
  await expect(dialog.getByRole("spinbutton", { name: /Min fixation duration/ })).toHaveAttribute("aria-invalid", "false");
  await dialog.getByRole("button", { name: "Reset to reference" }).click();
  await expect(merge).toHaveValue(String(fx.offlineFixations.config.i2mc.merge_dist_deg));
});

test("analyse: export passes the selected paths", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  const { backend } = await openSessions(page, { recordings });
  await runDone(page);
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (4)");
  await exportButton(page).click();
  await expect(page.getByTestId("gazeplotter-result")).toBeVisible();
  await expect(resultStatus(page)).toContainText(/^4 of 4 selected recordings exported, [\d,]+ fixation rows, [\d,]+ gaze rows, in /);
  await expect(plotterWell(page)).toHaveAttribute("data-tone", "ok");
  await expect(plotterWell(page).locator("svg")).toHaveCount(1);
  const study = backend.calls.filter((c) => c.cmd === "export_study_for_gazeplotter");
  expect(study).toHaveLength(1);
  expect(study[0].args.paths).toEqual(recordings.map((r) => r.path));
  expect(study[0].args).not.toHaveProperty("study");
  await page.locator('[data-export="gazemapper"]').click();
  await exportButton(page).click();
  const mapperCard = page.getByTestId("gazemapper-result");
  await expect(mapperCard.getByRole("status").locator("p").first()).toHaveText("4 of 4 selected recordings exported", { timeout: 10_000 });
  // Everything written, no warning: green well, no line.
  await expectCardTone(mapperCard, "ok", 0);
  const mapper = backend.calls.filter((c) => c.cmd === "export_recordings_for_gazemapper");
  expect(mapper).toHaveLength(1);
  expect(mapper[0].args.paths).toEqual(recordings.map((r) => r.path));
  // The bundle's folder opens through its own command.
  await page.locator('[data-export="gazeplotter"]').click();
  await page.getByTitle("Open the export folder").click();
  await settle(page, 300);
  expect(backend.calls.filter((c) => c.cmd === "open_export_folder")).toHaveLength(1);
  expect(openedFolders(backend)).toHaveLength(0);
});

test("analyse: export targets say what each writes", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 2) });
  await runDone(page);
  const hint = page.locator("#export-target-hint");
  await page.locator('[data-export="gazeplotter"]').click();
  await expect(hint).toBeVisible();
  await expect(hint).toHaveText(/every gaze sample as CSV, for R or Python/);
  await page.locator('[data-export="gazemapper"]').click();
  await expect(hint).toHaveText(/scene video/);
});

/** Recordings of the reading profile labelled `labels`, in order. */
const labelled = (...labels: string[]) =>
  fx.recordings(fx.profileReading, labels.length).map((x, i) => fx.asRecording(x, { label: labels[i], name: labels[i] }));

/** Exports every listed recording for gazeMapper; the result section once it shows. */
async function exportGazemapper(page: Page) {
  await runDone(page);
  await checkAll(page);
  await page.locator('[data-export="gazemapper"]').click();
  await exportButton(page).click();
  const result = page.getByTestId("gazemapper-result");
  await expect(result).toBeVisible({ timeout: 10_000 });
  return result;
}

const mapperLine = (result: Locator, text: string) => result.getByText(text, { exact: true });

/** The card's well and every one of its `lines` lines carry `tone`. */
async function expectCardTone(result: Locator, tone: string, lines: number) {
  await expect(result.locator('[data-tone-role="well"]')).toHaveAttribute("data-tone", tone);
  const all = result.locator('[data-testid^="result-"]');
  await expect(all).toHaveCount(lines);
  for (const l of await all.all()) await expect(l).toHaveAttribute("data-tone", tone);
}

test("analyse: export result cards share one headline and tone rule", async ({ page }) => {
  const [p07, p08] = labelled("P07", "P08");
  const W = "Its gaze stream ends before its scene video";
  // gazeMapper, nothing written (P07 refused whole, P08's only device failed): rose well and every line rose, its warning too.
  const { cap } = await openSessions(page, { recordings: [p07, p08], exportRejects: { [p07.path]: "Unreadable manifest." }, exportDeviceErrors: { [p08.path]: { Neon: "Scene video unreadable." } }, exportDeviceWarnings: { [p08.path]: [W] } });
  await runDone(page);
  // Both status regions mounted empty before their first export: screen readers announce the first export of either.
  for (const t of ["gazeplotter", "gazemapper"]) {
    await page.locator(`[data-export="${t}"]`).click();
    const region = page.getByTestId(`${t}-result`).locator('[role="status"]');
    await expect(region, `${t}: status region waits empty`).toBeAttached();
    await expect(region).toHaveText("");
  }
  const nothing = await exportGazemapper(page);
  await expect(nothing.getByRole("status").locator("p").first()).toHaveText("0 of 2 selected recordings exported");
  await expectCardTone(nothing, "bad", 3);
  await expect(nothing.getByTestId("result-loss")).toHaveText(["P07 not exported: Unreadable manifest.", "P08 (Neon) not exported: Scene video unreadable."]);
  await expect(nothing.getByTestId("result-warning")).toHaveText([`P08 (Neon): ${W}.`]);
  await cap.shot("analyse-export-nothing-written", "Analyse: gazeMapper export that wrote nothing: rose well, '0 of 2 selected recordings exported', each loss and the warning rose.", nothing, { reveal: true });
  // Losses while something was written: amber on both targets.
  const LATE = "its scene video index ends before its last gaze sample";
  const p2 = await page.context().newPage();
  await openSessions(p2, { recordings: [p07, p08], studyLeftOut: { [p08.path]: LATE }, exportDeviceErrors: { [p07.path]: { "G3 lab": "Gaze file truncated." } } });
  await runDone(p2);
  await checkAll(p2);
  await p2.locator('[data-export="gazeplotter"]').click();
  await exportButton(p2).click();
  const plotter = p2.getByTestId("gazeplotter-result");
  await expect(plotter.getByRole("status").locator("p").first()).toContainText(/^1 of 2 selected recordings exported, [\d,]+ fixation rows, [\d,]+ gaze rows, in /);
  await expectCardTone(plotter, "warn", 1);
  await expect(plotter.getByTestId("result-loss")).toHaveText([`P08 not exported: ${LATE}.`]);
  const part = await exportGazemapper(p2);
  await expect(part.getByRole("status").locator("p").first()).toHaveText("1 of 2 selected recordings exported in full, 1 in part");
  await expectCardTone(part, "warn", 1);
  await expect(part.getByTestId("result-loss")).toHaveText(["P07 (G3 lab) not exported: Gaze file truncated."]);
  await p2.close();
  // Every recording written, with warnings: amber on both targets.
  const p3 = await page.context().newPage();
  const TW = "Two recordings share a wearer; check the participant column.";
  await openSessions(p3, { recordings: [p07, p08], studyWarnings: [TW], exportDeviceWarnings: { [p07.path]: [W] } });
  await runDone(p3);
  await checkAll(p3);
  await p3.locator('[data-export="gazeplotter"]').click();
  await exportButton(p3).click();
  const warned = p3.getByTestId("gazeplotter-result");
  await expect(warned.getByRole("status").locator("p").first()).toContainText(/^2 of 2 selected recordings exported, /);
  await expectCardTone(warned, "warn", 1);
  const mapperWarned = await exportGazemapper(p3);
  await expect(mapperWarned.getByRole("status").locator("p").first()).toHaveText("2 of 2 selected recordings exported");
  await expectCardTone(mapperWarned, "warn", 1);
  await p3.close();
});

test("analyse: export result card belongs to the profile that exported", async ({ page }) => {
  const pilot = fx.recordings(fx.profilePilot, 2).map((r) =>
    fx.asRecording(r, { session_id: r.session_id.replace("0b1d", "0b1e"), dir_name: `${r.dir_name}_pilot`, path: `${r.path}_pilot` }),
  );
  await openSessions(page, { recordings: [...fx.recordings(fx.profileReading, 2), ...pilot] });
  await runDone(page);
  await checkAll(page);
  await exportButton(page).click();
  await expect(resultStatus(page)).toContainText("2 of 2 selected recordings exported,");
  const dir = (await page.getByTitle("Open the export folder").textContent()) ?? "";
  expect(dir).not.toBe("");
  // Another profile: none of the first one's card.
  await switchTo(page, fx.profilePilot.name);
  await expect(sessionRows(page)).toHaveCount(2);
  await expect(resultStatus(page)).toHaveText("");
  await expect(page.getByTestId("gazeplotter-result")).not.toContainText(dir);
  await expect(plotterWell(page)).toHaveCount(0);
  // Back: its own card again, never another profile's.
  await switchTo(page, fx.profileReading.name);
  await expect(resultStatus(page)).toContainText("2 of 2 selected recordings exported,");
  await expect(page.getByTestId("gazeplotter-result")).toContainText(dir);
});

test("analyse: gazeMapper result counts recordings that share a label", async ({ page }) => {
  const recordings = labelled("P07", "P07", "P08");
  await openSessions(page, { recordings, exportRejects: { [recordings[0].path]: "Unreadable manifest.", [recordings[1].path]: "Unreadable manifest." } });
  const result = await exportGazemapper(page);
  await expect(result.getByRole("status")).toContainText("1 of 3 selected recordings exported");
  await expect(mapperLine(result, "P07, 2026-10-04 10:13 not exported: Unreadable manifest.")).toHaveCount(1);
  await expect(mapperLine(result, "P07, 2026-10-03 10:12 not exported: Unreadable manifest.")).toHaveCount(1);
});

test("analyse: gazeMapper result counts a label with parentheses", async ({ page }) => {
  const recordings = labelled("P07 (retake)", "P07");
  await openSessions(page, { recordings, exportRejects: { [recordings[0].path]: "Unreadable manifest." }, exportDeviceErrors: { "*": { "G3 lab": "Scene video unreadable." } } });
  const result = await exportGazemapper(page);
  // P07's Neon is written, its G3 not: exported in part, its G3 line names the failure.
  await expect(result.getByRole("status")).toContainText("0 of 2 selected recordings exported in full, 1 in part");
  await expect(result.locator('[data-tone-role="well"]')).toHaveAttribute("data-tone", "warn");
  await expect(mapperLine(result, "P07 (retake) not exported: Unreadable manifest.")).toHaveCount(1);
  await expect(mapperLine(result, "P07 (G3 lab) not exported: Scene video unreadable.")).toHaveCount(1);
});

test("analyse: gazeMapper result counts a recording once when several of its devices fail", async ({ page }) => {
  const [p07, p08] = labelled("P07", "P08");
  const recordings = [{ ...p07, device_count: 2 } as typeof p07, p08];
  const { cap } = await openSessions(page, { recordings, exportDeviceErrors: { [p07.path]: { Neon: "Scene video unreadable.", "G3 lab": "Gaze file truncated." } } });
  await runDone(page);
  await expect(sessionRow(page, "P07").locator("[data-devices]")).toHaveText("2");
  await page.locator('[data-export="gazemapper"]').click();
  // Mounted empty before the first export: screen readers announce a change, often not a region inserted filled.
  const region = page.getByTestId("gazemapper-result").locator('[role="status"]');
  await expect(region, "status region waits empty").toBeAttached();
  await expect(region).toHaveText("");
  const result = await exportGazemapper(page);
  const status = result.getByRole("status");
  await expect(status.locator("p").first()).toHaveText("1 of 2 selected recordings exported");
  // Something written: each loss amber under an amber well.
  await expectCardTone(result, "warn", 2);
  const neon = "P07 (Neon) not exported: Scene video unreadable.";
  const g3 = "P07 (G3 lab) not exported: Gaze file truncated.";
  await expect(mapperLine(result, neon)).toHaveCount(1);
  await expect(mapperLine(result, g3)).toHaveCount(1);
  await expect(status).toContainText(neon);
  await expect(status).toContainText(g3);
  await expect(toast(page, /P07/), "the card is the one site of the failures").toHaveCount(0);
  await cap.shot("analyse-mapper-failed-devices", "Analyse: gazeMapper result with both devices of P07 failed (its Devices cell reads 2): '1 of 2 selected recordings exported', one amber not exported line per device under the amber well.", result, { reveal: true });
});

test("analyse: gazeMapper result names a recording exported in part", async ({ page }) => {
  const [p07, p08, p09] = labelled("P07", "P08", "P09");
  const recordings = [{ ...p07, device_count: 2 } as typeof p07, p08, { ...p09, device_count: 2 } as typeof p09];
  const exportDeviceErrors: Record<string, Record<string, string>> = { [p07.path]: { "G3 lab": "Gaze file truncated." }, [p09.path]: { Neon: "Scene video unreadable.", "G3 lab": "Gaze file truncated." } };
  const { cap } = await openSessions(page, { recordings, exportDeviceErrors });
  const result = await exportGazemapper(page);
  const status = result.getByRole("status");
  // Same rule as `MapperRunSummary::add`: P08 complete, P07 in part, P09 neither.
  await expect(status.locator("p").first()).toHaveText("1 of 3 selected recordings exported in full, 1 in part");
  await expect(mapperLine(result, "P07 (G3 lab) not exported: Gaze file truncated.")).toHaveCount(1);
  await expect(result.getByText(/^P07 .*not exported:/)).toHaveCount(1);
  await expect(mapperLine(result, "P09 (Neon) not exported: Scene video unreadable.")).toHaveCount(1);
  await expect(mapperLine(result, "P09 (G3 lab) not exported: Gaze file truncated.")).toHaveCount(1);
  await expect(result.getByText(/^Next: in gazeMapper, add "GazeDeck Neon" under/)).toHaveCount(1);
  await expect(result.getByText(/^Next:.*G3/)).toHaveCount(0);
  await cap.shot("analyse-mapper-partial", "Analyse: gazeMapper result with P07 exported in part (Neon written, G3 lab failed), P08 whole and P09 failed on both devices: '1 of 3 selected recordings exported in full, 1 in part'.", result, { reveal: true });
});

test("analyse: gazeMapper failure line with folder path wraps inside card", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  const recordings = labelled("P07", "P08");
  // Each path wider than the card's text column at 1024 px.
  const errors = {
    Neon: "Cannot read D:\\EyeTrackingLab\\departmental_projects_archive\\reading_comprehension_study_2026\\autumn_semester_cohort\\gazedeck_sessions\\2026-10-03_10-12-00_P07\\neon\\scene_video_part_000001.mp4.",
    "G3 lab": "Cannot read /home/eyetracking_lab/departmental_projects_archive/reading_comprehension_study_2026/autumn_semester_cohort/gazedeck_sessions/2026-10-03_10-12-00_P07/g3/scene_video_part_000001.mp4.",
  };
  const { cap } = await openSessions(page, { recordings, exportDeviceErrors: { [recordings[0].path]: errors } });
  const result = await exportGazemapper(page);
  for (const [device, error] of Object.entries(errors)) {
    const line = mapperLine(result, `P07 (${device}) not exported: ${error}`);
    await expect(line).toHaveCount(1);
    const path = error.split(" ")[2];
    const m = await line.evaluate((el, word) => {
      const style = getComputedStyle(el);
      const ctx = document.createElement("canvas").getContext("2d")!;
      ctx.font = style.font;
      return {
        wider: ctx.measureText(word).width > el.clientWidth,
        fits: el.scrollWidth <= el.clientWidth + 1,
        height: el.getBoundingClientRect().height,
        lineHeight: parseFloat(style.lineHeight),
      };
    }, path);
    expect(m.wider, `${device}: the path alone is wider than the line: the case needs a break inside it`).toBe(true);
    expect(m.fits, `${device}: line wraps, no horizontal overflow`).toBe(true);
    expect(m.height, `${device}: line wrapped`).toBeGreaterThan(m.lineHeight * 1.5);
  }
  const box = (await result.boundingBox())!;
  expect(box.x + box.width, "card inside the viewport").toBeLessThanOrEqual(1024);
  const card = await result.evaluate((el) => el.scrollWidth <= el.clientWidth + 1);
  expect(card, "card does not overflow").toBe(true);
  await cap.shot("analyse-mapper-failed-wrap", "Analyse: gazeMapper failure lines holding a long folder path; the -narrow (1024 px) screen is the wrap evidence: the path breaks inside the card.", result, { reveal: true });
});

test("analyse: gazeMapper export counts progress from steps", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  await openSessions(page, { recordings, exportStepDelayMs: 600 });
  await runDone(page);
  await checkAll(page);
  await page.locator('[data-export="gazemapper"]').click();
  await exportButton(page).click();
  await expect(exportButton(page)).toHaveText(/Exporting [1-4] \/ 4/);
  await expect(page.getByTestId("gazemapper-result")).toContainText("4 of 4 selected recordings exported", { timeout: 10_000 });
  await expect(exportButton(page)).toHaveText("Export (4)");
});

test("analyse: gazeplotter export counts progress from steps", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  const { backend } = await openSessions(page, { recordings, exportStepDelayMs: 600 });
  await runDone(page);
  await checkAll(page);
  await page.locator('[data-export="gazeplotter"]').click();
  await exportButton(page).click();
  await expect(exportButton(page)).toHaveText(/Exporting [1-4] \/ 4/);
  // A step of another export (other total) moves nothing.
  await backend.emit("export:gazeplotter", { done: 9, total: 9 });
  await expect(exportButton(page)).toHaveText(/Exporting [1-4] \/ 4/);
  await expect(page.getByTestId("gazeplotter-result")).toBeVisible({ timeout: 10_000 });
  await expect(exportButton(page)).toHaveText("Export (4)");
});

test("analyse: gazeplotter export failing mid-run frees the button", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  const { backend } = await openSessions(page, { recordings, exportStepDelayMs: 600, studyExportFailsAfter: 2 });
  await runDone(page);
  await checkAll(page);
  await page.locator('[data-export="gazeplotter"]').click();
  await exportButton(page).click();
  await expect(exportButton(page)).toHaveText(/Exporting 2 \/ 4/);
  await expect(exportButton(page)).toHaveText("Export (4)");
  await expect(toast(page, "Export for GazePlotter failed: ").first()).toBeVisible();
  await expect(page.locator('[data-testid="gazeplotter-result"] [role=status]')).toBeEmpty();
  await expect(page.getByTestId("gazeplotter-result")).not.toContainText("recordings");
  // A late step of the failed export brings no progress back.
  await backend.emit("export:gazeplotter", { done: 3, total: 4 });
  await settle(page, 200);
  await expect(exportButton(page)).toHaveText("Export (4)");
});

test("analyse: outdated fixations keep their count", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 2);
  await openSessions(page, { recordings, fixationsOutdated: { [recordings[0].path]: ["closed"] } });
  await runDone(page);
  const row = sessionRow(page, recordings[0].label);
  const cell = row.locator('[data-fixations="outdated"]');
  await expect(cell).toHaveText(/^\d[\d,]* outdated$/);
  await expect(cell.locator(":scope > span")).toHaveAttribute("title", /it closed later/);
  await disclosure(row).click();
  await expect(row.locator("[data-fixations-reason]")).toContainText("it closed later");
  // GazePlotter leaves outdated fixations out: still ticked and sent (the result names it), forecast before the click.
  await expect(row.getByRole("checkbox")).toBeEnabled();
  await expect(row.getByRole("checkbox")).toBeChecked();
  await expect(page.getByTestId("export-left-out")).toHaveText(`Left out of this export: ${recordings[0].name} (outdated).`);
});

test("analyse: gazeMapper export ignores a late step from the previous run", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 2);
  const { backend } = await openSessions(page, { recordings });
  await runDone(page);
  await checkAll(page);
  await page.locator('[data-export="gazemapper"]').click();
  backend.held.add("export_recordings_for_gazemapper");
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_recordings_for_gazemapper")).toBe(1);
  // A step of an earlier batch over 4, delivered after its reply.
  await backend.emit("export:gazemapper", { done: 4, total: 4, session: "C:/old", devices: [], error: null });
  await settle(page, 100);
  await expect(exportButton(page)).toHaveText("Exporting 0 / 2");
  backend.release("export_recordings_for_gazemapper");
  await expect(page.getByTestId("gazemapper-result")).toContainText("2 of 2 selected recordings exported", { timeout: 10_000 });
});

test("analyse: openSessions waits for the session list", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  // Startup list load held too; boot tail resumes on release, so nothing but `done` and the rows is checked inside the hold.
  const o = await open(page, { recordings }, { held: ["get_recorded_sessions"] });
  let done = false;
  const shown = showSessions(page, o).then(() => (done = true));
  await settle(page, 1500);
  expect(done).toBe(false);
  o.backend.release("get_recorded_sessions");
  await shown;
  expect(await sessionRows(page).count()).toBe(3);
});

// The table's profile filter is the GUI's only guard against a mixed-profile bundle; the backend refusal is pinned in cargo tests.
test("analyse: export sends only the active profile recordings", async ({ page }) => {
  const [pilot] = fx.recordings(fx.profilePilot, 1).map((r) =>
    fx.asRecording(r, { session_id: r.session_id.replace("0b1d", "0b1e"), dir_name: `${r.dir_name}_pilot`, path: `${r.path}_pilot` }),
  );
  const reading = fx.recordings(fx.profileReading, 2);
  const { backend } = await openSessions(page, { recordings: [...reading, pilot] });
  await runDone(page);
  await expect(sessionRows(page)).toHaveCount(2);
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (2)");
  await exportButton(page).click();
  const result = page.getByTestId("gazeplotter-result");
  await expect(result).toBeVisible();
  await expect(result).toContainText("2 of 2 selected recordings exported,");
  await expect(result).toContainText(`${fx.profileReading.name} 2026-11-15`);
  const study = backend.calls.filter((c) => c.cmd === "export_study_for_gazeplotter");
  expect(study).toHaveLength(1);
  expect(study[0].args.paths).toEqual(reading.map((r) => r.path));
  expect(study[0].args.paths).not.toContain(pilot.path);
});

test("analyse: export waits for the selection's reports", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 1500 });
  await checkAll(page);
  await expect(exportButton(page)).toBeDisabled();
  await expect(page.getByText(/still being analysed/)).toBeVisible();
  await runDone(page);
  await expect(exportButton(page)).toBeEnabled();
  await expect(page.getByText(/still being analysed/)).toHaveCount(0);
  // A recording this build does not analyse: ticked and sent like any row, the toolbar line forecasts it, the card names it.
  const [a, b, c] = fx.recordings(fx.profileReading, 3);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(a));
  const ok = fx.asRecording(S.recordings.reading, fx.identity(b));
  const late = fx.asRecording(S.recordings.reading, fx.identity(c));
  // A cause only the export sees: the result card names it, and only it.
  const LATE = "its scene video index ends before its last gaze sample";
  void backend;
  const p2 = await page.context().newPage();
  const second = await openSessions(p2, { recordings: [old, ok, late], studyLeftOut: { [late.path]: LATE } });
  watchMock(second.backend);
  await runDone(p2);
  await expect(sessionRow(p2, old.label).locator("[data-fixations]")).toHaveText("Other format");
  await checkAll(p2);
  // Counts what the forecast says is delivered; all 3 are sent.
  await expect(exportButton(p2)).toHaveText("Export (2)");
  await expect(exportButton(p2)).toBeEnabled();
  await expect(sessionRow(p2, old.label).getByRole("checkbox")).toBeChecked();
  await expect(p2.getByTestId("export-left-out")).toHaveText(`Left out of this export: ${old.name} (other format).`);
  // Mounted empty before the first export, so that export is announced as a change.
  await expect(resultStatus(p2)).toHaveCount(1);
  await expect(resultStatus(p2)).toHaveText("");
  await exportButton(p2).click();
  // Partial: amber mark, the count of what Export sent, only the export's own loss in the status region.
  await expect(plotterWell(p2)).toHaveAttribute("data-tone", "warn");
  await expect(plotterWell(p2)).toHaveText("!");
  await expect(plotterWell(p2).locator("svg")).toHaveCount(0);
  await expect(resultStatus(p2)).toContainText(/^1 of 3 selected recordings exported, [\d,]+ fixation rows, [\d,]+ gaze rows, in/);
  const left = resultStatus(p2).getByTestId("result-loss");
  // The backend's sentences, anchored on the name (not the path), one final period each.
  await expect(left).toHaveText([`${old.name} not exported: ${lowerClause(old.analysis_refusal!)}.`, `${late.name} not exported: ${LATE}.`]);
  // One site per fact: the card names it, the toolbar line does not; the count stays the forecast's.
  await expect(p2.getByTestId("export-left-out")).toHaveCount(0);
  await expect(exportButton(p2)).toHaveText("Export (2)");
  expect(await p2.getByTestId("gazeplotter-result").textContent()).not.toMatch(/compute/i);
  await second.cap.shot("analyse-export-left-out", "Analyse: GazePlotter export sent with one recording in another format and one left out for a cause only the export sees: amber mark, '1 of 3 selected recordings exported', and each left-out recording named with the export's reason in the status block.", p2.getByTestId("gazeplotter-result"));
  // The count is the written bundle's, not the live selection's.
  await sessionRow(p2, ok.label).getByRole("checkbox").uncheck();
  await expect(resultStatus(p2)).toContainText("1 of 3 selected recordings exported,");
  // No gazeMapper card names it yet: the line does.
  await p2.locator('[data-export="gazemapper"]').click();
  await expect(p2.getByTestId("export-left-out")).toHaveText(`Left out of this export: ${old.name} (other format).`);
  await exportButton(p2).click();
  const mapper = p2.getByTestId("gazemapper-result");
  await expect(mapper.getByText(`${old.name} not exported:`, { exact: false })).toHaveCount(1);
  await expect(p2.getByTestId("export-left-out")).toHaveCount(0);
  await p2.close();
});

test("analyse: export is off when every selected recording is left out", async ({ page }) => {
  const [a] = fx.recordings(fx.profileReading, 1);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(a));
  await openSessions(page, { recordings: [old] });
  await runDone(page);
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (0)");
  await expect(exportButton(page)).toBeDisabled();
  await expect(exportButton(page)).toHaveAccessibleDescription("Every selected recording is left out of this export.");
});

test("analyse: a new left-out cause after the export shows in the line", async ({ page }) => {
  const recordings = labelled("P01", "P02", "P03");
  const p03 = recordings[2];
  const { backend } = await openSessions(page, { recordings, fixationsOutdated: { [p03.path]: ["closed"] } });
  await runDone(page);
  await checkAll(page);
  const line = page.getByTestId("export-left-out");
  await expect(line).toHaveText("Left out of this export: P03 (outdated).");
  await exportButton(page).click();
  await expect(resultStatus(page).getByTestId("result-loss")).toHaveText([/^P03 not exported: /]);
  await expect(line).toHaveCount(0);
  // Recomputed and failed: a new cause the card does not say.
  await backend.emit("analysis:run", finishedRun([{ path: p03.path, error: "broken" }]));
  await expect(line).toHaveText("Left out of this export: P03 (failed).");
  await expect(resultStatus(page).getByTestId("result-loss")).toHaveText([/^P03 not exported: /]);
});

test("analyse: another profile's run keeps the left-out line", async ({ page }) => {
  const recordings = labelled("P01", "P02", "P03");
  const p03 = recordings[2];
  const { backend } = await openSessions(page, { recordings, fixationsOutdated: { [p03.path]: ["closed"] } });
  await runDone(page);
  await checkAll(page);
  const line = page.getByTestId("export-left-out");
  await expect(line).toHaveText("Left out of this export: P03 (outdated).");
  await expect(exportButton(page)).toHaveText("Export (2)");
  // Status reads held: what the events alone do.
  backend.held.add("get_sessions_analysis_status");
  const pilot = { ...finishedRun([]), profile_id: fx.profilePilot.id };
  await backend.emit("analysis:run", pilot);
  await backend.emit("analysis:run", { ...pilot, finished: false, computing: "C:/elsewhere" });
  await settle(page, 100);
  await expect(line).toHaveText("Left out of this export: P03 (outdated).");
  await expect(exportButton(page)).toHaveText("Export (2)");
  // The active profile's finished run: its status read pending, the verdict before it holds.
  await backend.emit("analysis:run", finishedRun([]));
  await expect(exportButton(page)).toBeDisabled();
  await settle(page, 100);
  await expect(exportButton(page)).toHaveText("Export (2)");
  await expect(line).toHaveText("Left out of this export: P03 (outdated).");
  // A step of its next run: P03 is queued, not left out, and Export waits for it.
  await backend.emit("analysis:run", { ...finishedRun([]), finished: false, computing: recordings[0].path });
  await expect(sessionRow(page, "P03").locator("[data-fixations]")).toHaveAttribute("data-fixations", "waiting");
  await expect(line).toHaveCount(0);
  await expect(exportButton(page)).toBeDisabled();
  await expect(exportButton(page)).toHaveAccessibleDescription(/still being analysed/);
});

test("analyse: a stale row after a finished run never reads Waiting", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 2);
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 30_000 });
  await expect(page.locator('[data-fixations="computing"]')).toHaveCount(1);
  // A run that returned early (CLI second signal, unreadable folder): stale rows, nothing pending.
  await backend.emit("analysis:run", { profile_id: fx.profileReading.id, total: 2, done: 0, computing: null, failures: [], finished: true, waiting_for: null, set_aside: [] });
  await expect(page.locator('[data-fixations="waiting"], [data-fixations="computing"]')).toHaveCount(0);
  await expect(page.locator('[data-fixations="not-analysed"], [data-fixations="outdated"]').first()).toBeVisible();
  await checkAll(page);
  // Stale rows are left out by GazePlotter, named on the toolbar line, never as still being analysed.
  await expect(page.getByTestId("export-left-out")).toHaveText(/^Left out of this export: .*\((not analysed|outdated)\)/);
  await expect(page.getByText(/still being analysed/)).toHaveCount(0);
});

/** A finished run of the reading profile that set `rows` aside from an earlier rules revision. */
const setAsideRun = (rows: RecordedSessionInfo[]) => ({ ...finishedRun([]), set_aside: rows.map((r) => ({ path: r.path, revision: 18 })) });
const ASIDE_EACH = "recomputed under this build's rules. The earlier results stay in each folder as fixations.rev18.csv.";

test("analyse: names recordings recomputed under new rules", async ({ page }) => {
  const recordings = labelled("P01", "P02", "P03");
  const [p01, , p03] = recordings;
  const { backend, cap } = await openSessions(page, { recordings });
  await runDone(page);
  const line = page.getByTestId("rules-set-aside");
  await expect(line).toHaveCount(0);
  await backend.emit("analysis:run", setAsideRun([p01, p03]));
  await expect(line).toHaveText(`Fixations of P01, P03 ${ASIDE_EACH}`);
  await cap.shot("22d-analyse-rules-set-aside", "Analyse: one status line above the table naming the recordings recomputed under this build's rules (P01, P03) and the kept earlier file.", page.locator('[data-screen="analysis"] > div'));
  await backend.emit("analysis:run", setAsideRun(recordings));
  await expect(line).toHaveText(`Fixations of all 3 recordings ${ASIDE_EACH}`);
  await backend.emit("analysis:run", setAsideRun([p01]));
  await expect(line).toHaveText("Fixations of P01 recomputed under this build's rules. The earlier results stay in its folder as fixations.rev18.csv.");
  await backend.emit("analysis:run", setAsideRun([]));
  await expect(line).toHaveCount(0);

  // An excluded row is recomputed too: its folder holds the earlier file as well.
  const p2 = await page.context().newPage();
  const four = labelled("P01", "P02", "P03", "P04");
  const b2 = await openSessions(p2, { recordings: four });
  await runDone(p2);
  await sessionRow(p2, "P04").getByRole("checkbox").uncheck();
  await b2.backend.emit("analysis:run", setAsideRun(four));
  await expect(p2.getByTestId("rules-set-aside")).toHaveText(`Fixations of all 4 recordings ${ASIDE_EACH}`);
  await p2.close();

  // More than 3 names: a count. A row in another format is never recomputed: no 'all'.
  const p3 = await page.context().newPage();
  const six = labelled("P01", "P02", "P03", "P04", "P05", "P06");
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(six[5]));
  const b3 = await openSessions(p3, { recordings: [...six.slice(0, 5), old] });
  await runDone(p3);
  await b3.backend.emit("analysis:run", setAsideRun(six.slice(0, 5)));
  await expect(p3.getByTestId("rules-set-aside")).toHaveText(`Fixations of 5 recordings ${ASIDE_EACH}`);
  await p3.close();
});

/** The recording the mock run is computing (stale, no current report), and another one. */
async function staleAndOther(page: Page, recordings: RecordedSessionInfo[]) {
  const busy = page.locator("[data-session-row]").filter({ has: page.locator('[data-fixations="computing"]') });
  await expect(busy).toHaveCount(1);
  const name = await busy.locator("[data-session-name]").textContent();
  const r = recordings.find((x) => x.label === name?.trim())!;
  return [r, recordings.find((x) => x !== r)!] as const;
}

test("analyse: a retried failure reads Computing after a threshold save", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 2);
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 30_000 });
  const [r] = await staleAndOther(page, recordings);
  const run = { profile_id: fx.profileReading.id, total: 2, done: 0, computing: null, waiting_for: null, set_aside: [] as { path: string; revision: number }[] };
  await backend.emit("analysis:run", { ...run, failures: [{ path: r.path, kind: "delivery", error: "old thresholds failed" }], finished: true });
  const cell = sessionRow(page, r.label).locator("[data-fixations]");
  await expect(cell).toHaveAttribute("data-fixations", "failed");
  await expect(page.getByTestId("export-left-out")).toContainText(`${r.name} (failed)`);
  // After the save the app drops the old failure and retries the recording.
  await backend.emit("analysis:run", { ...run, computing: r.path, failures: [], finished: false });
  await expect(cell).toHaveAttribute("data-fixations", "computing");
  await expect(page.getByText(/\(failed\)/)).toHaveCount(0);
});

test("analyse: a run waiting on another recording names it", async ({ page }) => {
  // A listed label ending in 8 hex: the recorder's folder format, yet the operator's whole name.
  const recordings = fx.recordings(fx.profileReading, 2).map((x, i) => (i === 0 ? fx.asRecording(x, { label: "P01_20261120", name: "P01_20261120" }) : x));
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 30_000 });
  const [r, other] = await staleAndOther(page, recordings);
  expect(other.label, "label on the row waited for").toBe("P01_20261120");
  const run = { profile_id: fx.profileReading.id, total: 2, done: 0, computing: null, failures: [], finished: false, set_aside: [] as { path: string; revision: number }[] };
  const waiting = sessionRow(page, r.label).locator('[data-fixations="waiting"] > span');
  // The cell is one word in the number track; the folder is the toolbar's and the hover's.
  const fits = () => waiting.evaluate((e) => e.scrollWidth <= e.clientWidth);
  await backend.emit("analysis:run", { ...run, waiting_for: other.path });
  await expect(waiting).toHaveAttribute("title", `Waiting for the recording or copy in progress to finish: ${other.label}`);
  await expect(waiting).toHaveText("Waiting", { useInnerText: true });
  await expect(page.locator("[data-fixations]").filter({ hasText: "Waits for" })).toHaveCount(0);
  // Ends where the Fixations header and counts end.
  const cell = sessionRow(page, r.label).locator('[data-fixations="waiting"]');
  const endsAtEdge = async () => {
    const { right } = await textBox(waiting);
    const b = (await cell.boundingBox())!;
    return Math.abs(right - (b.x + b.width));
  };
  expect(await fits(), "default width").toBe(true);
  await page.setViewportSize({ width: 1440, height: 900 });
  await settle(page, 250);
  expect(await fits(), "1440").toBe(true);
  expect(await endsAtEdge(), "1440: right edge").toBeLessThanOrEqual(1);
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  expect(await fits(), "1024").toBe(true);
  expect(await endsAtEdge(), "1024: right edge").toBeLessThanOrEqual(1);
  await sessionRow(page, r.label).getByRole("checkbox").check();
  await expect(page.getByText(`To export 1 selected recording, wait for the recording or copy in progress to finish: ${other.label}`, { exact: true })).toBeVisible();
  await expect(page.getByText(/still being analysed/)).toHaveCount(0);
  // Not a row of this table: the folder name.
  await backend.emit("analysis:run", { ...run, waiting_for: "/data/sessions/20260101-000000_live" });
  await expect(waiting).toHaveAttribute("title", "Waiting for the recording or copy in progress to finish: 20260101-000000_live");
  await expect(page.getByText("To export 1 selected recording, wait for the recording or copy in progress to finish: 20260101-000000_live", { exact: true })).toBeVisible();
  await expect(waiting).toHaveText("Waiting", { useInnerText: true });
});

test("analyse: gazeMapper export keeps a failed row", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  // gazeMapper: an outdated row goes, and a run can still fail it (a current report would win).
  const failedRow = recordings[1];
  const { backend } = await openSessions(page, { recordings, fixationsOutdated: { [failedRow.path]: ["closed"] } });
  await runDone(page);
  await page.locator('[data-export="gazemapper"]').click();
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (4)");
  await expect(exportButton(page)).toBeEnabled();
  await expect(page.getByTestId("export-left-out")).toHaveCount(0);
  // A ticked row's analysis fails: gazeMapper reads gaze, so it stays ticked and unnamed.
  await backend.emit("analysis:run", { profile_id: fx.profileReading.id, total: 1, done: 1, computing: null, finished: true, waiting_for: null, set_aside: [], failures: [{ path: failedRow.path, kind: "delivery", error: "broken" }] });
  await expect(sessionRow(page, failedRow.label).locator("[data-fixations]")).toHaveAttribute("data-fixations", "failed");
  await expect(exportButton(page)).toHaveText("Export (4)");
  await expect(exportButton(page)).toBeEnabled();
  await expect(page.getByTestId("export-left-out")).toHaveCount(0);
  await expect.poll(() => headerState(page)).toEqual({ checked: true, indeterminate: false });
  await expect(sessionRow(page, failedRow.label).getByRole("checkbox")).toBeChecked();
  await expect(page.getByText(/Untick/)).toHaveCount(0);
});

/** A backend refusal sentence as `left_out` words it: first letter lower case, no final stop. */
const lowerClause = (t: string) => t.replace(/\.$/, "").replace(/^./, (c) => c.toLowerCase());

test("analyse: GazePlotter export sends rows it cannot carry; the card names each", async ({ page }) => {
  // Status samples by table position: p01 and p05 current, p02 outdated, p03 and p06 no report; p04's row in another format.
  const rows = fx.recordings(fx.profileReading, 6);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(rows[3]));
  const recordings = [rows[0], rows[1], rows[2], old, rows[4], rows[5]];
  const [, outdated, failed, , , notAnalysed] = recordings;
  // The run never computes: the failed row keeps no report on disk.
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 30_000 });
  await backend.emit("analysis:run", finishedRun([{ path: failed.path, error: "broken" }]));
  const kinds: [RecordedSessionInfo, string][] = [[outdated, "outdated"], [failed, "failed"], [old, "other-format"], [notAnalysed, "not-analysed"]];
  for (const [r, kind] of kinds) await expect(sessionRow(page, r.label).locator("[data-fixations]"), r.label ?? "").toHaveAttribute("data-fixations", kind);
  await checkAll(page);
  for (const r of recordings) await expect(sessionRow(page, r.label).getByRole("checkbox"), r.label ?? "").toBeChecked();
  // Counts the forecast's deliveries; all 6 are sent.
  await expect(exportButton(page)).toHaveText("Export (2)");
  await expect(exportButton(page)).toBeEnabled();
  // The forecast before the click: the toolbar's one line (count form from 4 rows).
  const line = (await leftOutLine(page).textContent()) ?? "";
  expect(line).toMatch(/^Left out of this export: /);
  const forecast = [...line.matchAll(/(\d+) [a-z]/g)].reduce((n, m) => n + Number(m[1]), 0);
  await exportButton(page).click();
  await expect(resultStatus(page)).toContainText(/^2 of 6 selected recordings exported,/);
  const sent = backend.calls.find((c) => c.cmd === "export_study_for_gazeplotter")!.args.paths as string[];
  expect([...sent].sort()).toEqual(recordings.map((r) => r.path).sort());
  // The backend's reasons only: the failed row's is its disk cause, never the GUI's 'its analysis failed'.
  const reason = new Map([[outdated.path, "its fixations do not match its profile thresholds or this build rules"], [failed.path, "it has no fixations yet"], [old.path, lowerClause(old.analysis_refusal!)], [notAnalysed.path, "it has no fixations yet"]]);
  const lines = resultStatus(page).getByTestId("result-loss");
  const byName = new Map(recordings.map((r) => [r.path, r.name]));
  await expect(lines).toHaveText(sent.filter((p) => reason.has(p)).map((p) => `${byName.get(p)} not exported: ${reason.get(p)}.`));
  await expect(resultStatus(page)).not.toContainText("its analysis failed");
  expect(await lines.count()).toBe(forecast);
  // A retake pair: each named by its dated row name in the list Export sent, never a bare name or a path.
  const [x, y] = fx.recordings(fx.profileReading, 2);
  const retake = fx.asRecording({ ...y, label: x.label, name: x.name });
  expect(retake.started_label, "the retake starts another minute").not.toBe(x.started_label);
  const LATE = "its scene video index ends before its last gaze sample";
  const p2 = await page.context().newPage();
  await openSessions(p2, { recordings: [x, retake], studyLeftOut: { [retake.path]: LATE } });
  await runDone(p2);
  await checkAll(p2);
  await exportButton(p2).click();
  await expect(resultStatus(p2).getByTestId("result-loss")).toHaveText([`${x.name}, ${retake.started_label} not exported: ${LATE}.`]);
  await p2.close();
});

test("analyse: export does not block a row whose status is unread", async ({ page }) => {
  // The status read fails: unknown is no cause; the backend's left_out decides.
  const recordings = fx.recordings(fx.profileReading, 3);
  await openSessions(page, { recordings, statusRejects: true });
  await runDone(page);
  await checkAll(page);
  await expect(exportButton(page)).toBeEnabled();
  await expect(exportButton(page)).toHaveText("Export (3)");
  await expect(page.getByText(/Untick/)).toHaveCount(0);
  // One row listed after the last read: no status row for it.
  const p2 = await page.context().newPage();
  const missing = recordings[1];
  await openSessions(p2, { recordings, statusMissing: [missing.path] });
  await runDone(p2);
  await expect(sessionRow(p2, missing.label).getByRole("checkbox")).toBeChecked();
  await expect(exportButton(p2)).toBeEnabled();
  await expect(exportButton(p2)).toHaveText("Export (3)");
  await expect(p2.getByText(/Untick/)).toHaveCount(0);
  await p2.close();
});

test("analyse: GazePlotter export of only rows it cannot carry is off", async ({ page }) => {
  const [kept, ...rest] = fx.recordings(fx.profileReading, 3);
  const olds = rest.map((r) => fx.asRecording(S.recordings.export_old_format, fx.identity(r)));
  const { backend } = await openSessions(page, { recordings: [kept, ...olds] });
  await runDone(page);
  // One export first: its card must outlive the next selection.
  await expect(exportButton(page)).toHaveText("Export (1)");
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_study_for_gazeplotter")).toBe(1);
  await expect(resultStatus(page)).not.toBeEmpty();
  const card = await resultStatus(page).textContent();
  await sessionRow(page, kept.label).getByRole("checkbox").uncheck();
  await expect(exportButton(page)).toHaveText("Export (0)");
  await expect(exportButton(page)).toBeDisabled();
  await expect(selectAll(page)).not.toHaveAttribute("title");
  await exportButton(page).click({ force: true });
  await settle(page, 100);
  expect(backend.count("export_study_for_gazeplotter")).toBe(1);
  await expect(resultStatus(page)).toHaveText(card ?? "");
});

test("analyse: empty study asks for no selection", async ({ page }) => {
  await openSessions(page, { recordings: [] });
  await expect(page.getByTestId("study-empty")).toBeVisible();
  // No row to tick: no toolbar, so no Export to press and no ask to select.
  await expect(exportButton(page)).toHaveCount(0);
  await expect(page.getByText("Select at least one recording.")).toHaveCount(0);
});

test("analyse: quality chip sits on the row's text line", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  await openSessions(page, { recordings });
  await runDone(page);
  for (const r of recordings) {
    const row = sessionRow(page, r.label);
    const chip = (await rowWord(row).boundingBox())!;
    const name = await textBox(row.locator("[data-session-name]"));
    const off = Math.abs(chip.y + chip.height / 2 - (name.top + name.bottom) / 2);
    expect(off, `${r.label}: chip centre vs name centre`).toBeLessThanOrEqual(1);
  }
});

test("analyse: an unreadable validation file is said once in the row", async ({ page }) => {
  // p03: its only validation file unreadable, no episode read.
  const recordings = fx.recordings(fx.profileReading, 14);
  const r = recordings[2];
  expect(r.validation?.episode_count).toBe(0);
  const file = r.validation!.unreadable[0].split(":")[0];
  await openSessions(page, { recordings });
  await runDone(page);
  const row = sessionRow(page, r.label);
  await disclosure(row).click();
  const detail = row.locator("[data-row-detail]");
  await expect(detail).toContainText("No validation");
  expect((await detail.innerText()).split(file).length - 1, `${file} said once`).toBe(1);
  await expect(row).not.toContainText(/validation files? unreadable/);
});

test("analyse: profile switch scopes rows and selection", async ({ page }) => {
  const pilot = fx.recordings(fx.profilePilot, 3).map((r) =>
    fx.asRecording(r, { session_id: r.session_id.replace("0b1d", "0b1e"), dir_name: `${r.dir_name}_pilot`, path: `${r.path}_pilot` }),
  );
  const reading = fx.recordings(fx.profileReading, 3);
  await openSessions(page, { recordings: [...reading, ...pilot] });
  await runDone(page);
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (3)");
  await switchTo(page, fx.profilePilot.name);
  await expect(sessionRows(page)).toHaveCount(3);
  for (const name of await page.locator("[data-session-name]").all()) await expect(name).toHaveAttribute("title", /_pilot/);
  void reading;
  // Each study's own selection: Pilot's rows by Pilot's exclusions, none of Reading's carried over.
  await expect(exportButton(page)).toHaveText("Export (3)");
  await expect(page.locator('[data-fixations="computing"]')).toHaveCount(0);
});

test("analyse: a recording folder that is gone leaves the selection", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  // A row low enough that the toast, top right, does not cover its button.
  const gone = recordings[6];
  const { backend, cap } = await openSessions(page, { recordings, goneFolders: [gone.path] });
  await runDone(page);
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (14)");
  const row = sessionRow(page, gone.label);
  await disclosure(row).click();
  await row.locator('[data-detail="folder"]').click();
  await expect(floatStack(page)).toContainText(`The folder ${gone.path} is gone`);
  await expect(sessionRows(page)).toHaveCount(13);
  await expect(exportButton(page)).toHaveText("Export (13)");
  expect(openedFolders(backend)).toEqual([gone.path]);
  await settle(page, 300);
  await cap.shot("28-folder-gone", "A recording deleted outside GazeDeck: its folder button says so and the row leaves the table.", floatStack(page).getByText(`The folder ${gone.path} is gone`), { tabs: true });
});

test("header opens no shared folder", async ({ page }) => {
  const noFolder = () => expect(page.getByRole("banner").getByRole("button", { name: /folder/i })).toHaveCount(0);
  const { backend } = await goLive(page);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await noFolder();
  await page.getByRole("button", { name: /Start New Session/ }).click();
  await settle(page);
  await noFolder();
  await sessionsTab(page).click();
  await settle(page, 800);
  await noFolder();
  expect(openedFolders(backend)).toEqual([]);
});

test("folder buttons open their own folder", async ({ page }) => {
  const { backend } = await goLive(page);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  const summaryPath = page.getByTitle("Open the session folder");
  const saved = (await summaryPath.textContent())!.trim();
  expect(saved).toContain("P15");
  await summaryPath.click();
  await settle(page, 300);
  expect(openedFolders(backend)).toEqual([saved]);
  backend.s.goneFolders.push(saved);
  await summaryPath.click();
  await expect(floatStack(page)).toContainText(`${saved} is gone`);

  await page.getByRole("button", { name: /Start New Session/ }).click();
  await settle(page);
  await sessionsTab(page).click();
  await settle(page, 800);
  await runDone(page);
  const first = backend.s.recordings[0];
  const row = sessionRows(page).first();
  await expect(row.locator("[data-session-name]")).toHaveAttribute("title", new RegExp(first.dir_name));
  await clearToasts(page);
  await disclosure(row).click();
  await row.locator('[data-detail="folder"]').click();
  await settle(page, 300);
  expect(openedFolders(backend).at(-1)).toBe(first.path);
});

test("a folder outside the sessions folder is refused", async ({ page }) => {
  const oldRoot = "D:\\Moved\\GazeDeck\\sessions";
  const { backend, cap } = await goLive(page, { savedRoot: oldRoot });
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  const summaryPath = page.getByTitle("Open the session folder");
  const saved = (await summaryPath.textContent())!.trim();
  expect(saved.startsWith(oldRoot)).toBe(true);
  await summaryPath.click();
  const t = floatStack(page);
  await expect(t).toContainText(`${saved} is not inside the sessions folder ${fx.ROOT}`);
  expect(await t.textContent()).not.toContain("is gone");
  expect(openedFolders(backend)).toEqual([saved]);
  const refusal = (path: string) =>
    Promise.resolve()
      .then(() => backend.handle("open_session_folder", { path }))
      .then(() => "opened", (e) => String(e));
  for (const root of [fx.ROOT, `${fx.ROOT}\\`, fx.ROOT.toUpperCase()]) {
    expect(await refusal(root)).toContain("never the sessions folder");
  }
  expect(await refusal(`${fx.ROOT}\\2026-11-05_P01`)).toBe("opened");
  await settle(page, 300);
  await cap.shot("28b-folder-outside", "A folder outside the sessions folder (log folder moved after recording): the backend refuses it and says why.", t.getByText(`${saved} is not inside`), { tabs: true });
});

test("sessions orphaned recordings", async ({ page }) => {
  const orphans = fx.orphanRecordings();
  const { backend, cap } = await openSessions(page, { recordings: orphans });
  const section = page.getByTestId("orphaned-recordings");
  const lines = section.getByTestId("orphan-line");
  await expect(lines).toHaveCount(4);
  const lab2 = lines.filter({ hasText: "Reading, lab 2" });
  const pilot = lines.filter({ hasText: "Pilot 2025" });
  const old = lines.filter({ hasText: "Old pilot" });
  const upper = lines.filter({ hasText: "Reading, upper case" });
  await expect(lab2.locator("[data-orphan-count]")).toHaveText("3 recordings");
  await expect(pilot.locator("[data-orphan-count]")).toHaveText("2 recordings");
  await expect(old.locator("[data-orphan-count]")).toHaveText("2 recordings");
  await expect(upper.locator("[data-orphan-count]")).toHaveText("2 recordings");
  await expect(pilot.locator("[data-orphan-refusal]")).toHaveText(fx.RESTORE_REFUSAL_5_1);
  await expect(pilot.getByRole("button")).toHaveCount(0);
  await expect(upper.locator("[data-orphan-refusal]")).toHaveText(fx.RESTORE_REFUSAL_CASE);
  await expect(upper.getByRole("button")).toHaveCount(0);
  await expect(old.getByRole("button")).toHaveCount(0);
  await expect(lab2.locator("[data-orphan-refusal]")).toHaveCount(0);
  await expect(lab2.getByRole("button", { name: "Restore profile" })).toHaveCount(1);
  await expect(page.getByTestId("study-empty")).toContainText("yet");
  await cap.shot("34-sessions-orphaned", "Recordings of profiles not on this computer, under an empty profile: one restores, one cannot (5.1).", section);

  backend.s.restoreRefusal = "The profile 'Reading, lab 2' here already has this recording's id 4c1e0000, so its recordings list under it; switch to it.";
  await lab2.getByRole("button", { name: "Restore profile" }).click();
  await settle(page);
  await expect(page.getByRole("status").getByText(/already has this recording's id/)).toBeVisible();
  await expect(lines).toHaveCount(4);

  backend.s.restoreRefusal = null;
  await lab2.getByRole("button", { name: "Restore profile" }).click();
  await settle(page, 600);
  const call = backend.calls.filter((c) => c.cmd === "restore_profile_from_recording").at(-1);
  expect(call?.args.path).toBe(orphans[1].path);
  await expect(lines).toHaveCount(3);
  await expect(lines.filter({ hasText: "Reading, lab 2" })).toHaveCount(0);
});

const OLD_NOT_CLOSED = "footer.json missing or unreadable: the recording did not close (crashed, still being written, or copied without it); its last rows may be missing.";

test("sessions incomplete recordings", async ({ page }) => {
  const [a, b, c, d, e] = fx.recordings(fx.profileReading, 5);
  const rows = [
    fx.asRecording(S.recordings.reading, fx.identity(a)),
    // Older format that did not close: not judged, its damage fact still said.
    fx.withProblems(fx.asRecording({ ...S.recordings.export_old_format, closed: false, integrity: null, complete: null, duration_s: null }, fx.identity(b)), [OLD_NOT_CLOSED]),
    fx.asRecording(S.recordings.integrity_unknown, fx.identity(c)),
    fx.asRecording(S.recordings.integrity_incomplete, fx.identity(d)),
    fx.asRecording(S.recordings.torn_footer, fx.identity(e)),
  ];
  const { cap } = await openSessions(page, { recordings: rows });
  await runDone(page);
  const row = (r: RecordedSessionInfo) => sessionRow(page, r.label);
  // Older format: its own word, never waiting; the refusal names format and build.
  const older = row(rows[1]).locator("[data-fixations]");
  await expect(older).toHaveText("Other format");
  await expect(older.getByText("Other format")).toHaveAttribute("title", rows[1].analysis_refusal!);
  expect(rows[1].analysis_refusal).toMatch(/format 5\.3.*recorded by GazeDeck 0\.5\.3, build abc1234/);
  // A software refusal, not a data verdict: no word; its not-closed fact in the opened detail, plain.
  await expect(row(rows[1]).locator("[data-quality]")).toHaveCount(0);
  await disclosure(row(rows[1])).click();
  await expect(row(rows[1]).locator("[data-row-problem]")).toHaveText([OLD_NOT_CLOSED]);
  // Did not close yet analysed: its count, the quality word still says so.
  const unclosed = row(rows[4]).locator("[data-fixations]");
  await expect(unclosed).toHaveAttribute("data-fixations", "count");
  await expect(rowWord(row(rows[3]))).toHaveText("problem");
  await expect(rowWord(row(rows[4]))).toHaveText("problem");
  await expect(row(rows[0]).locator("[data-fixations]")).not.toHaveText("Not analysed");
  // Unknown duration: a muted dash, read as unknown, its reason on hover.
  const known = row(rows[0]).locator("[data-duration]");
  await expect(known).toHaveText("12 min 30 s");
  const unknown: [RecordedSessionInfo, string][] = [
    [rows[4], "Duration unknown: the recording has not closed (still recording, or stopped by a crash)."],
    [rows[2], "Duration unknown: the footer has no stop time."],
  ];
  const lum = (rgb: string) => {
    const [r, g, b] = rgb.match(/[\d.]+/g)!.slice(0, 3).map((v) => { const c = Number(v) / 255; return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  // First opaque background up from the cell: the row's.
  const backdrop = (el: Element) => { for (let e: Element | null = el; e; e = e.parentElement) { const c = getComputedStyle(e).backgroundColor; if (c !== "rgba(0, 0, 0, 0)" && c !== "transparent") return c; } return "rgb(255, 255, 255)"; };
  const knownColour = await known.evaluate((e) => getComputedStyle(e).color);
  for (const [r, title] of unknown) {
    const d = row(r).locator("[data-duration]");
    await expect(d).toHaveAccessibleName("unknown");
    await expect(d.locator('[aria-hidden="true"]')).toHaveText("\u2013");
    await expect(d).toHaveAttribute("title", title);
    const colour = await d.evaluate((e) => getComputedStyle(e).color);
    const bg = await d.evaluate(backdrop);
    expect(colour, `${r.label}: dash muted against a known duration`).not.toBe(knownColour);
    const [hi, lo] = [lum(colour), lum(bg)].sort((x, y) => y - x);
    expect((hi + 0.05) / (lo + 0.05), `${r.label}: dash contrast`).toBeGreaterThanOrEqual(4.5);
  }
  await cap.shot("35-sessions-incomplete", "Recorded sessions with footer integrity: one incomplete, one that did not close (analysed, its count), one older format (Other format, no quality word, opened: its not-closed fact); complete and unknown rows unmarked.", page.locator("[data-session-list]"));
  // The footer's cause in the opened detail's reasons (after the shot: the shot shows rows closed).
  await disclosure(row(rows[4])).click();
  await expect(row(rows[4]).locator("[data-row-detail] [data-quality-reasons]")).toContainText(rows[4].footer_error!);
  // A slow run: a row behind the one computing waits, its title promising no queue; once the run ends without it, its outdated count names every trigger.
  const p2 = await page.context().newPage();
  const slow = await openSessions(p2, { recordings: rows, computeDelayMs: 30_000 });
  const behind = sessionRow(p2, rows[3].label).locator("[data-fixations]");
  await expect(behind.getByText("Waiting")).toHaveAttribute("title", "Analysed after the recording in progress.");
  await slow.backend.emit("analysis:run", { profile_id: fx.profileReading.id, total: 3, done: 1, computing: null, finished: true, waiting_for: null, failures: [], set_aside: [] });
  await expect(behind.getByText(/ outdated$/)).toHaveAttribute("title", /Analysed again when you next open Analyse, or after the next Stop\.$/);
  await p2.close();
  // Every outdated cause in one title, worded as the bundle's left-out reason: the blessed Rust phrase.
  const p3 = await page.context().newPage();
  await openSessions(p3, { recordings: rows, deliveryOutdated: { [rows[0].path]: ["rules", "settings", "files", "closed"] } });
  await runDone(p3);
  const first = sessionRow(p3, rows[0].label);
  await disclosure(first).click();
  const title = await first.locator('[data-detail="latency"]').getAttribute("title");
  expect(title).toContain(`; ${S.outdated_phrase.latency}.`);
  await p3.close();
});

test("analyse: gazeplotter card names each bundle warning", async ({ page }) => {
  // A crash and its retake of one participant, two folders of one name, three wearers' probes stopping early: one card line each, backend order.
  const [a, b] = fx.recordings(fx.profileReading, 2);
  const TWIN = "day1/P01 and day2/P01 share the folder name P01, so the bundle's recording column cannot tell them apart; rename one folder and export again.";
  const host = (who: string, gap: number) => `${who} (${who}): The clock probe stops ${gap} s before the gaze ends: gaze.csv host_s after it holds the last offset, uncorrected for clock drift.`;
  const studyWarnings = [TWIN, host("P01", 31), host("P02", 44), host("P03", 52)];
  await openSessions(page, { recordings: [a, fx.asRecording({ ...b, label: a.label, name: a.name })], studyWarnings });
  await runDone(page);
  await checkAll(page);
  await exportButton(page).click();
  await expect(page.getByTestId("gazeplotter-result")).toBeVisible();
  const lines = resultStatus(page).getByTestId("result-warning");
  await expect(lines).toHaveCount(5);
  await expect(lines.nth(0)).toHaveText(new RegExp(`^Recordings share a participant \\(${a.label} in `));
  await expect(lines).toHaveText([/share a participant/, TWIN, ...studyWarnings.slice(1)]);
  // Every recording written, with warnings: amber well, each line amber.
  await expectCardTone(page.getByTestId("gazeplotter-result"), "warn", 5);
  await expect(toast(page, "share a participant")).toHaveCount(0);
  // Two participants, nothing to say: no line, green well.
  const p2 = await page.context().newPage();
  await openSessions(p2, { recordings: fx.recordings(fx.profileReading, 2) });
  await runDone(p2);
  await checkAll(p2);
  await exportButton(p2).click();
  await expect(p2.getByTestId("gazeplotter-result")).toBeVisible();
  await expect(resultStatus(p2).getByTestId("result-warning")).toHaveCount(0);
  await expect(plotterWell(p2)).toHaveAttribute("data-tone", "ok");
  await expect(toast(p2, "share a participant")).toHaveCount(0);
  await p2.close();
});

test("sessions orphaned incomplete recordings", async ({ page }) => {
  const orphans = fx.orphanIncomplete();
  await openSessions(page, { recordings: orphans });
  const line = page.getByTestId("orphan-line");
  await expect(line).toHaveCount(1);
  await expect(line.locator("[data-orphan-count]")).toHaveText("3 recordings, 1 incomplete, 1 not closed");
});

test("sessions orphaned recordings: a same-name profile here", async ({ page }) => {
  const twin = fx.twinOrphans();
  await openSessions(page, { recordings: twin });
  const line = page.getByTestId("orphan-line");
  await expect(line).toHaveCount(1);
  await expect(line).toContainText(`(id 4c1e0000, another study than the "${fx.profilePilot.name}" here)`);
});

test("analyse disabled during a session", async ({ page }) => {
  const { backend } = await open(page, { recordings: fx.recordings(fx.profileReading, 2), stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  await expect(sessionsTab(page)).toHaveAttribute("aria-disabled", "true");
  await expect(backend.handle("export_study_for_gazeplotter", { paths: [backend.s.recordings[0].path] })).rejects.toBe(SESSION_REFUSAL);
});

test("offline jobs wait until the session stops", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  const { backend } = await openSessions(page, { recordings });
  await runDone(page);
  await recordFromSessions(page);
  await expect(sessionsTab(page)).toHaveAttribute("aria-disabled", "true");
  await expect(backend.handle("export_study_for_gazeplotter", { paths: recordings.map((r) => r.path) })).rejects.toBe(SESSION_REFUSAL);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(sessionsTab(page)).not.toHaveAttribute("aria-disabled", "true", { timeout: 20_000 });
  await sessionsTab(page).click();
  await runDone(page);
  await checkAll(page);
  await expect(exportButton(page)).toBeEnabled();
});

test("episodes modal shows journal numbers with a gap", async ({ page }) => {
  await openSessions(page, { validationEpisodes: () => fx.numberedEpisodes([1, null, 3]) });
  await runDone(page);
  for (const d of await page.locator("[data-disclosure]").all()) await d.click();
  await page.locator('[data-detail="validation"]').first().click();
  await settle(page);
  const modal = page.getByRole("dialog", { name: "Validation episodes" });
  const rows = modal.getByTitle("Open this episode's full detail");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText("#1");
  await expect(rows.nth(1)).toContainText("(unnumbered)");
  await expect(rows.nth(2)).toContainText("#3");
  await expect(page.getByText(/#2(?!\d)|#null/)).toHaveCount(0);
  await rows.nth(2).click();
  await settle(page);
  const detail = page.getByRole("dialog", { name: "Validation detail" });
  await expect(detail.getByRole("heading", { name: "Validation #3" })).toBeVisible();
  await page.getByRole("button", { name: "Back to episode list" }).click();
  await settle(page);
  await rows.nth(1).click();
  await settle(page);
  await expect(detail.getByRole("heading", { name: "Validation (unnumbered)" })).toBeVisible();
});

void toast;

/** Scroll the Analyse view's scroller (the layout's overflow container) to its top, bottom, or by a number of px. */
const scrollTo = (page: Page, where: "top" | "bottom" | number) =>
  page.evaluate((w) => {
    let el: HTMLElement | null = document.querySelector("[data-screen='analysis']");
    while (el && !/(auto|scroll)/.test(getComputedStyle(el).overflowY)) el = el.parentElement;
    if (el) el.scrollTop = w === "top" ? 0 : w === "bottom" ? el.scrollHeight : el.scrollTop + w;
  }, where);

const barTop = async (page: Page) => (await page.locator("[data-toolbar]").boundingBox())!.y;

const scrollTop = (page: Page) =>
  page.evaluate(() => {
    let el: HTMLElement | null = document.querySelector("[data-screen='analysis']");
    while (el && !/(auto|scroll)/.test(getComputedStyle(el).overflowY)) el = el.parentElement;
    return el?.scrollTop ?? 0;
  });

const resultStatus = (page: Page) => page.locator('[data-testid="gazeplotter-result"] [role=status]');
const plotterWell = (page: Page) => page.locator('[data-testid="gazeplotter-result"] [data-tone-role="well"]');

/** Tab from Select all to Export; each focused element in view. Returns the stops seen. */
async function tabToExport(page: Page, rows: number, what: string) {
  await selectAll(page).focus();
  await expectInView(page, page.locator(":focus"), `${what}: select all`);
  let tabs = 0;
  let includes = 0;
  for (let i = 0; i < rows * 2 + 4; i++) {
    await page.keyboard.press("Tab");
    tabs++;
    await settle(page, 30);
    await expectInView(page, page.locator(":focus"), `${what}: step ${tabs}`);
    // Wholly clear of the bar, not just its centre: a margin short of a taller bar leaves focus half covered.
    const f = (await page.locator(":focus").boundingBox())!;
    if (!(await page.evaluate(() => !!document.activeElement?.closest("[data-toolbar]")))) {
      expect(f.y + f.height, `${what}: step ${tabs} above the toolbar`).toBeLessThanOrEqual((await barTop(page)) + 0.5);
    }
    if (await page.evaluate(() => document.activeElement?.hasAttribute("data-include") ?? false)) includes++;
    if (await page.evaluate(() => document.activeElement?.hasAttribute("data-export-button") ?? false)) break;
  }
  expect(await page.evaluate(() => document.activeElement?.hasAttribute("data-export-button")), `${what}: ends on Export`).toBe(true);
  expect(includes, `${what}: row checkboxes`).toBe(rows);
}

test("analyse: closed rows stand 38 px apart, disclosure 24 px", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 30) });
  await runDone(page);
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  await scrollTo(page, "top");
  await settle(page, 100);
  const rows = await sessionRows(page).evaluateAll((all) => all.map((r) => ({ top: r.getBoundingClientRect().top, bottom: r.getBoundingClientRect().bottom })));
  expect(rows).toHaveLength(30);
  for (let i = 1; i < rows.length; i++) expect(rows[i].top - rows[i - 1].top, `row ${i + 1} pitch`).toBeLessThanOrEqual(38);
  for (const b of await page.locator("[data-disclosure]").evaluateAll((all) => all.map((d) => d.getBoundingClientRect()))) {
    expect(Math.min(b.width, b.height), "disclosure target (WCAG 2.5.8)").toBeGreaterThanOrEqual(24);
  }
  const header = page.locator("[data-session-list] > [role=row]").first();
  expect(await header.evaluate((e) => parseFloat(getComputedStyle(e).paddingTop)), "header keeps its taller padding").toBeGreaterThan(6);
  const bar = await barTop(page);
  expect(rows.filter((r) => r.bottom <= bar + 0.5).length, "rows wholly above the toolbar").toBeGreaterThanOrEqual(13);
});

test("analyse: Export stands apart from the target choice", async ({ page }) => {
  await openSessions(page, { recordings: fx.recordings(fx.profileReading, 3) });
  await runDone(page);
  await clearAll(page);
  const reason = page.locator('[data-toolbar] [id$="-reason"]');
  await expect(reason).toHaveText("Select at least one recording.");
  const divider = page.locator("[data-toolbar-divider]");
  const apart = async (w: string) => {
    const track = (await page.locator("[data-toolbar] [data-segmented]").boundingBox())!;
    const exp = (await exportButton(page).boundingBox())!;
    const d = (await divider.boundingBox())!;
    const right = track.x + track.width;
    expect(exp.x - right, `${w}: Export clear of the track`).toBeGreaterThanOrEqual(24);
    expect(d.width, `${w}: divider width`).toBeGreaterThanOrEqual(1);
    expect(d.height, `${w}: divider as tall as Export`).toBeGreaterThanOrEqual(exp.height - 0.5);
    expect(d.x, `${w}: divider after the track`).toBeGreaterThanOrEqual(right - 0.5);
    expect(d.x + d.width, `${w}: divider before Export`).toBeLessThanOrEqual(exp.x + 0.5);
    const alpha = await divider.evaluate((e) => {
      const m = getComputedStyle(e).backgroundColor.match(/[\d.]+/g)?.map(Number) ?? [];
      return m.length === 0 ? 0 : m.length === 3 ? 1 : m[3];
    });
    expect(alpha, `${w}: divider painted`).toBeGreaterThan(0);
  };
  await atWidths(page, async (w) => apart(`${w}`));
  await page.setViewportSize({ width: 960, height: 720 });
  await settle(page, 250);
  await apart("960");
  // One line: items centre on it, so their boxes share one middle.
  const mids = await Promise.all([exportButton(page), reason, page.locator('[data-action="thresholds"]')].map(async (l) => {
    const b = (await l.boundingBox())!;
    return b.y + b.height / 2;
  }));
  expect(Math.max(...mids) - Math.min(...mids), "960: Export, reason, Thresholds on one line").toBeLessThanOrEqual(2);
});

test("analyse: toolbar stays in view over a long table", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 30);
  const { backend, cap } = await openSessions(page, { recordings });
  await runDone(page);
  await clearAll(page);
  await sessionRows(page).first().getByRole("checkbox").check();
  await cap.shot("analyse-long", "Analyse: 30 recordings, the toolbar on its own background at the bottom, rows scrolling beneath.", page.locator("[data-toolbar]"));
  let call = 0;
  await atWidths(page, async (w) => {
    await scrollTo(page, "top");
    await settle(page, 100);
    await expectInView(page, page.locator('[data-export="gazeplotter"]'), `${w}: target`);
    await expectInView(page, page.locator('[data-export="gazemapper"]'), `${w}: target 2`);
    await expectInView(page, exportButton(page), `${w}: export`);
    await expectInView(page, page.locator('[data-action="thresholds"]'), `${w}: thresholds`);
    await exportButton(page).click();
    call++;
    await expect.poll(() => backend.calls.filter((c) => c.cmd === "export_study_for_gazeplotter").length).toBe(call);
    await expectInView(page, resultStatus(page), `${w}: result after click, no manual scroll`);
  });
  const study = backend.calls.filter((c) => c.cmd === "export_study_for_gazeplotter");
  for (const c of study) expect(c.args.paths).toEqual([recordings[0].path]);
  // gazeMapper after a GazePlotter result: its own result is brought into view too.
  await scrollTo(page, "top");
  await settle(page, 100);
  await page.locator('[data-export="gazemapper"]').click();
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_recordings_for_gazemapper")).toBe(1);
  await expect(page.getByTestId("gazemapper-result")).toBeVisible();
  await settle(page, 100);
  await expectInView(page, page.locator('[data-testid="gazemapper-result"] [role=status]'), "gazeMapper result after click, no manual scroll");
});

test("analyse: export result scrolls only for its own target", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 30);
  const { backend } = await openSessions(page, { recordings, exportDeviceWarnings: Object.fromEntries(recordings.map((r) => [r.path, ["Its gaze stream ends before its scene video"]])) });
  await runDone(page);
  await clearAll(page);
  await sessionRows(page).first().getByRole("checkbox").check();
  await page.locator('[data-export="gazemapper"]').click();
  await exportButton(page).click();
  await expect(page.getByTestId("gazemapper-result")).toBeVisible();
  // The whole card scrolls in: its action line and warnings, not only the count.
  await settle(page, 400);
  await expectInView(page, page.getByTestId("gazemapper-result").getByText(/^Next: in gazeMapper, add/), "gazeMapper Next notice after scroll");
  await expectInView(page, page.getByTestId("result-warning").first(), "gazeMapper warning after scroll");
  // GazePlotter export in flight, then back to gazeMapper (its earlier result shown) before the GazePlotter result lands.
  await page.locator('[data-export="gazeplotter"]').click();
  backend.held.add("export_study_for_gazeplotter");
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_study_for_gazeplotter")).toBe(1);
  await page.locator('[data-export="gazemapper"]').click();
  await scrollTo(page, "top");
  await settle(page, 100);
  const before = await scrollTop(page);
  backend.release("export_study_for_gazeplotter");
  await settle(page, 400);
  expect(await scrollTop(page), "a GazePlotter result under the gazeMapper target scrolls nothing").toBe(before);
  // Nor later: switching to it shows the result where it is, not as new.
  await page.locator('[data-export="gazeplotter"]').click();
  await expect(page.getByTestId("gazeplotter-result")).toBeVisible();
  await expect(resultStatus(page)).toContainText(" of ");
  await settle(page, 400);
  expect(await scrollTop(page), "switching to the target of an earlier hidden result scrolls nothing").toBe(before);
  // Away and back (the card remounts), then a fresh export of the shown target: still brought into view.
  await page.locator('[data-export="gazemapper"]').click();
  await page.locator('[data-export="gazeplotter"]').click();
  await scrollTo(page, "top");
  await settle(page, 100);
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_study_for_gazeplotter")).toBe(2);
  await settle(page, 400);
  expect(await scrollTop(page), "fresh result after a target round trip scrolls").not.toBe(before);
  await expectInView(page, resultStatus(page), "GazePlotter result after a target round trip");
});

test("analyse: tabbing rows keeps focus clear of the toolbar", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 30);
  await openSessions(page, { recordings });
  await runDone(page);
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  await sessionRows(page).first().getByRole("checkbox").check();
  await tabToExport(page, 30, "1024x700");
});

test("analyse: last row and export result clear of the toolbar", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 30);
  await openSessions(page, { recordings });
  await runDone(page);
  const rows = sessionRows(page);
  await atWidths(page, async (w) => {
    await scrollTo(page, "top");
    await settle(page, 100);
    // First row the bar covers at scroll top, scrolled until its bottom sits on the bar's top edge: its detail opens fully under the bar.
    const top = await barTop(page);
    const bottoms = await rows.evaluateAll((els) => els.map((e) => e.getBoundingClientRect().bottom));
    const idx = bottoms.findIndex((b) => b > top);
    expect(idx, `${w}: a row reaches under the bar`).toBeGreaterThan(0);
    await scrollTo(page, bottoms[idx] - top);
    await settle(page, 100);
    const near = rows.nth(idx);
    const flush = (await near.boundingBox())!;
    expect(Math.abs(flush.y + flush.height - (await barTop(page))), `${w}: row ${idx} bottom on the bar's top edge`).toBeLessThanOrEqual(1);
    await disclosure(near).click();
    await expectInView(page, near.locator("[data-row-detail]"), `${w}: detail of the row nearest the bar`);
    await disclosure(near).click();
    // Last row with its detail open, scrolled to the bottom.
    const last = rows.last();
    await disclosure(last).click();
    await scrollTo(page, "bottom");
    await settle(page, 100);
    await expectInView(page, last, `${w}: last row`);
    await expectInView(page, last.locator("[data-row-detail]"), `${w}: last row detail`);
    await disclosure(last).click();
    // Export all: the result sits below the bar, which stays at its natural spot.
    await checkAll(page);
    await exportButton(page).click();
    await expect(page.getByTestId("gazeplotter-result")).toBeVisible();
    await scrollTo(page, "bottom");
    await settle(page, 100);
    await expectInView(page, resultStatus(page), `${w}: result status`);
    const bar = (await page.locator("[data-toolbar]").boundingBox())!;
    const res = (await page.getByTestId("gazeplotter-result").boundingBox())!;
    expect(res.y, `${w}: result below the toolbar`).toBeGreaterThanOrEqual(bar.y + bar.height - 0.5);
    await clearAll(page);
  });
});

test("analyse: a long export reason keeps the toolbar short", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 30);
  const { backend, cap } = await openSessions(page, { recordings, computeDelayMs: 30_000 });
  const toolbar = page.locator("[data-toolbar]");
  const reason = page.locator('[data-toolbar] [id$="-reason"]');
  const thresholds = page.locator('[data-action="thresholds"]');
  const fits = () => reason.evaluate((e) => e.scrollWidth <= e.clientWidth);
  // Nothing ticked: the short reason in full, no ellipsis.
  await clearAll(page);
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  await expect(reason).toHaveText("Select at least one recording.");
  expect(await fits(), "1024: short reason uncut").toBe(true);
  const single = (await toolbar.boundingBox())!.height;
  // Too narrow for it beside Export: its own line, still whole, never a bare ellipsis.
  await page.setViewportSize({ width: 560, height: 700 });
  await settle(page, 250);
  expect(await fits(), "560: short reason uncut").toBe(true);
  await expectInView(page, exportButton(page), "560: export");
  await expectInView(page, reason, "560: reason");
  await expectInView(page, thresholds, "560: thresholds");
  expect((await toolbar.boundingBox())!.height, "560: at most two lines").toBeLessThan(2 * single + 8);
  const [r] = await staleAndOther(page, recordings);
  const run = { profile_id: fx.profileReading.id, total: 2, done: 0, computing: null, failures: [], finished: false, set_aside: [] as { path: string; revision: number }[] };
  // A folder of another profile, named by its folder: the longest reason Export gives.
  const name = "2026-11-18_09-41-07_participant-0042_reading-block-B_second-attempt-after-recalibration_neon-and-g3";
  await backend.emit("analysis:run", { ...run, waiting_for: `/data/sessions/${name}` });
  await sessionRow(page, r.label).getByRole("checkbox").check();
  const full = `To export 1 selected recording, wait for the recording or copy in progress to finish: ${name}`;
  await expect(reason).toHaveText(/^To export 1 selected recording, wait for the recording or copy in progress to finish: 2026-11-18_09-41-07_participant-0042/);
  // Cut to one line, nothing lost: the button's description and the text's hover carry it whole.
  await expect(exportButton(page)).toHaveAccessibleDescription(full);
  await expect(reason).toHaveAttribute("title", full);
  await settle(page, 250);
  await cap.shot("analyse-long-blocked", "Analyse: Export waiting for a recording or copy in progress with a long folder name; Export, the reason and Thresholds on one line, the reason cut by an ellipsis on the folder where too narrow.", toolbar);
  // The reviewer's screen of this state comes from this run, at every width.
  cap.expectShot("analyse-long-blocked");
  for (const [width, height] of [[1024, 700], [960, 720]]) {
    const w = `${width}x${height}`;
    await page.setViewportSize({ width, height });
    await settle(page, 250);
    await scrollTo(page, "top");
    await settle(page, 100);
    const h = (await toolbar.boundingBox())!.height;
    test.info().annotations.push({ type: `toolbar height ${w}`, description: `${h} px (unblocked ${single} px)` });
    expect(h, `${w}: toolbar height`).toBeLessThanOrEqual(80);
    await expectInView(page, exportButton(page), `${w}: export`);
    await expectInView(page, reason, `${w}: reason`);
    await expectInView(page, thresholds, `${w}: thresholds`);
    // The ellipsis takes only the folder's tail: cause and action stay in sight.
    const edge = await reason.evaluate((e) => {
      const t = e.firstChild as Text;
      const range = document.createRange();
      range.setStart(t, 0);
      range.setEnd(t, t.data.indexOf("GazeDeck: ") + "GazeDeck: ".length);
      return { text: range.getBoundingClientRect().right, box: e.getBoundingClientRect().right - 12 };
    });
    expect(edge.text, `${w}: text before the folder inside the reason`).toBeLessThanOrEqual(edge.box + 0.5);
    await tabToExport(page, 30, w);
  }
});

test("analyse: switching export target scrolls nothing", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 30);
  await openSessions(page, { recordings });
  await runDone(page);
  await sessionRows(page).first().getByRole("checkbox").check();
  for (const t of ["gazemapper", "gazeplotter"]) {
    await page.locator(`[data-export="${t}"]`).click();
    await exportButton(page).click();
    await expect(page.getByTestId(`${t}-result`)).toBeVisible();
  }
  for (const t of ["gazemapper", "gazeplotter", "gazemapper"]) {
    await scrollTo(page, "top");
    await settle(page, 100);
    const before = await scrollTop(page);
    await page.locator(`[data-export="${t}"]`).click();
    await expect(page.getByTestId(`${t}-result`)).toBeAttached();
    await settle(page, 400);
    expect(await scrollTop(page), `switch to ${t}`).toBe(before);
  }
});

test("opening Analyse lists a copied-in recording and analyses it", async ({ page }) => {
  const [a, b, copied] = fx.recordings(fx.profileReading, 3);
  const o = await openSessions(page, { recordings: [a, b], computeDelayMs: 800 });
  await runDone(page);
  const before = o.backend.openAnalysisCalls;
  // An analysis-only laptop: the folder lands in the sessions folder while the app is open.
  await page.locator('[data-mode="record"]').click();
  await settle(page, 300);
  o.backend.s.recordings = [a, b, copied];
  await sessionsTab(page).click();
  await expect(sessionRows(page)).toHaveCount(3);
  const row = sessionRow(page, copied.label);
  await expect(row.locator('[data-fixations="computing"]')).toBeVisible();
  await expect(row.locator('[data-fixations="count"]')).toBeVisible({ timeout: 10_000 });
  expect(o.backend.openAnalysisCalls).toBe(before + 1);
});

test("Not analysed yet names a reachable way to analyse it", async ({ page }) => {
  // The third sample has no report; the first two read outdated.
  const recordings = fx.recordings(fx.profileReading, 3);
  const { backend } = await openSessions(page, { recordings, computeDelayMs: 30_000 });
  await expect(page.locator('[data-fixations="computing"]')).toHaveCount(1);
  // A copy that landed while a run was in flight: that run never saw it.
  await backend.emit("analysis:run", { profile_id: fx.profileReading.id, total: 2, done: 0, computing: null, failures: [], finished: true, waiting_for: null, set_aside: [] });
  const stale = page.locator('[data-fixations="not-analysed"]').first();
  await expect(stale).toBeVisible();
  const reason = await stale.locator("span").first().getAttribute("title");
  expect(reason).toBe("Not analysed yet: it is analysed when you next open Analyse, or after the next Stop.");
  // Named on the toolbar line; never an Untick: an untick is a saved exclusion that would shrink the study.
  await expect(page.getByTestId("export-left-out")).toContainText("(not analysed)");
  await expect(page.getByText(/Untick|when this profile opens/)).toHaveCount(0);
});

test("unticked rows stay excluded after reload", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  const o = await openSessions(page, { recordings });
  await runDone(page);
  // Every row ticked unless the study excludes it.
  await expect(exportButton(page)).toHaveText("Export (3)");
  await sessionRow(page, recordings[1].label).getByRole("checkbox").uncheck();
  await expect(exportButton(page)).toHaveText("Export (2)");
  await expect.poll(() => o.backend.answered("set_profile_excluded")).toBe(1);
  expect(o.backend.s.profiles.find((p) => p.id === fx.profileReading.id)?.excluded).toEqual([recordings[1].session_id]);
  await reloadApp(page);
  await showSessions(page, o);
  await runDone(page);
  await expect(sessionRow(page, recordings[1].label).getByRole("checkbox")).not.toBeChecked();
  await expect(sessionRow(page, recordings[0].label).getByRole("checkbox")).toBeChecked();
  await expect(sessionRow(page, recordings[2].label).getByRole("checkbox")).toBeChecked();
  await expect(exportButton(page)).toHaveText("Export (2)");
});

test("select all leaves the study's exclusions saved", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 5);
  const out = [recordings[0], recordings[2], recordings[3]].map((r) => r.session_id).sort();
  const profiles = [{ ...fx.profileReading, excluded: out }, fx.profilePilot];
  const o = await openSessions(page, { recordings, profiles });
  await runDone(page);
  const box = (i: number) => sessionRow(page, recordings[i].label).getByRole("checkbox");
  // The rows the study keeps are all ticked: the header reads checked, not mixed.
  await expect(exportButton(page)).toHaveText("Export (2)");
  await expect(selectAll(page)).toBeChecked();
  // A one-recording gazeMapper pick: clear all, tick one, then all again.
  await clearAll(page);
  await expect(exportButton(page)).toHaveText("Export (0)");
  await box(4).check();
  await expect(exportButton(page)).toHaveText("Export (1)");
  await checkAll(page);
  await expect(exportButton(page)).toHaveText("Export (2)");
  for (const i of [0, 2, 3]) await expect(box(i)).not.toBeChecked();
  await settle(page, 300);
  expect(o.backend.count("set_profile_excluded")).toBe(0);
  expect(o.backend.s.profiles.find((p) => p.id === fx.profileReading.id)?.excluded).toEqual(out);
  // A cleared pick lasts the launch; the study's exclusions survive it.
  await clearAll(page);
  await reloadApp(page);
  await showSessions(page, o);
  await runDone(page);
  await expect(exportButton(page)).toHaveText("Export (2)");
  // Only a row's own checkbox takes a recording back.
  await box(2).check();
  await expect.poll(() => o.backend.s.profiles.find((p) => p.id === fx.profileReading.id)?.excluded).toEqual([recordings[0].session_id, recordings[3].session_id].sort());
});

test("a failed exclusion save reverts the tick", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  const o = await openSessions(page, { recordings, excludedWriteFails: "The profile file is locked." });
  await runDone(page);
  const box = (i: number) => sessionRow(page, recordings[i].label).getByRole("checkbox");
  o.backend.held.add("set_profile_excluded");
  await box(0).uncheck();
  // A second click queued behind the failing save, computed from its state.
  await box(1).uncheck();
  await expect(exportButton(page)).toHaveText("Export (1)");
  o.backend.release("set_profile_excluded");
  await expect(toast(page, "Could not save which recordings this study leaves out: The profile file is locked.").first()).toBeVisible();
  // The screen shows what the profile file holds: nothing saved, every row ticked.
  await expect(exportButton(page)).toHaveText("Export (3)");
  for (const i of [0, 1, 2]) await expect(box(i)).toBeChecked();
  expect(o.backend.s.profiles.find((p) => p.id === fx.profileReading.id)?.excluded).toEqual([]);
  // Export waits for a save in flight, then carries the saved selection.
  o.backend.s.excludedWriteFails = null;
  o.backend.held.add("set_profile_excluded");
  await box(2).uncheck();
  await exportButton(page).click();
  await settle(page, 300);
  expect(o.backend.count("export_study_for_gazeplotter")).toBe(0);
  o.backend.release("set_profile_excluded");
  await expect(page.getByTestId("gazeplotter-result")).toBeVisible({ timeout: 10_000 });
  const study = o.backend.calls.filter((c) => c.cmd === "export_study_for_gazeplotter");
  expect(study[0].args.paths).toEqual([recordings[0].path, recordings[1].path]);
});

test("a late export step of another job leaves progress alone", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 3);
  const { backend } = await openSessions(page, { recordings });
  await runDone(page);
  const jobs = [
    { mine: "export:gazeplotter", other: "export:gazemapper", target: "gazeplotter", cmd: "export_study_for_gazeplotter" },
    { mine: "export:gazemapper", other: "export:gazeplotter", target: "gazemapper", cmd: "export_recordings_for_gazemapper" },
  ] as const;
  const step = (event: string, done: number, total: number) =>
    event === "export:gazemapper"
      ? backend.emit("export:gazemapper", { done, total, session: "C:/s", devices: [], error: null })
      : backend.emit("export:gazeplotter", { done, total });
  for (const job of jobs) {
    await page.locator(`[data-export="${job.target}"]`).click();
    backend.held.add(job.cmd);
    await exportButton(page).click();
    await expect.poll(() => backend.count(job.cmd)).toBeGreaterThan(0);
    await step(job.mine, 1, 3);
    await expect(exportButton(page)).toHaveText("Exporting 1 / 3");
    await step(job.other, 2, 3);
    await settle(page, 100);
    await expect(exportButton(page)).toHaveText("Exporting 1 / 3");
    await step(job.mine, 2, 5);
    await settle(page, 100);
    await expect(exportButton(page)).toHaveText("Exporting 1 / 3");
    backend.release(job.cmd);
    await expect(exportButton(page)).toHaveText("Export (3)", { timeout: 10_000 });
  }
});

const leftOutLine = (page: Page) => page.getByTestId("export-left-out");
const pickCell = (page: Page, label: string | null) => sessionRow(page, label).locator("[role=cell]").nth(1);
const finishedRun = (failures: { path: string; error: string }[]) =>
  ({ profile_id: fx.profileReading.id, total: failures.length, done: failures.length, computing: null, finished: true, waiting_for: null, set_aside: [] as { path: string; revision: number }[], failures: failures.map((f) => ({ ...f, kind: "fixations" as const })) });

/** GazePlotter rows: one failed, one in another format, one outdated, three current. */
function mixedRows() {
  const rows = fx.recordings(fx.profileReading, 6);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(rows[1]));
  const recordings = [rows[0], old, ...rows.slice(2)];
  const failed = rows[0];
  const outdated = rows[2];
  // A failure shows only without a current report: the failing row starts outdated.
  const over = { recordings, fixationsRejects: { [failed.path]: FIXATIONS_UNREADABLE }, fixationsOutdated: { [failed.path]: ["closed" as const], [outdated.path]: ["closed" as const] } };
  return { recordings, failed, old, outdated, over, words: new Map([[failed.label, "failed"], [old.label, "other format"], [outdated.label, "outdated"]]) };
}

/** The left-out line's names in table order, each with its word. */
async function expectedLine(page: Page, words: Map<string | null, string>) {
  const names = (await page.locator("[data-session-name]").allTextContents()).map((n) => n.trim());
  return `Left out of this export: ${names.filter((n) => words.has(n)).map((n) => `${n} (${words.get(n)})`).join(", ")}.`;
}

test("analyse: select all ticks every kept row", async ({ page }) => {
  const m = mixedRows();
  await openSessions(page, m.over);
  await runDone(page);
  const kinds = new Map([["failed", "failed"], ["other format", "other-format"], ["outdated", "outdated"]]);
  for (const r of m.recordings) await expect(sessionRow(page, r.label).locator("[data-fixations]"), r.label ?? "").toHaveAttribute("data-fixations", kinds.get(m.words.get(r.label) ?? "") ?? "count");
  await clearAll(page);
  await checkAll(page);
  for (const r of m.recordings) await expect(sessionRow(page, r.label).getByRole("checkbox"), r.label ?? "").toBeChecked();
  await expect.poll(() => headerState(page)).toEqual({ checked: true, indeterminate: false });
  await expect(exportButton(page)).toHaveText("Export (3)");
  await expect(exportButton(page)).toBeEnabled();
  await expect(leftOutLine(page)).toHaveText(await expectedLine(page, m.words));
  // A target switch changes no tick and no header state; the count follows the target's forecast.
  for (const [t, n] of [["gazemapper", 5], ["gazeplotter", 3]] as const) {
    await page.locator(`[data-export="${t}"]`).click();
    await expect(exportButton(page)).toHaveText(`Export (${n})`);
    expect(await headerState(page), t).toEqual({ checked: true, indeterminate: false });
  }
  // Only the carried rows ticked by hand: half, never checked; the header then ticks the rest.
  await clearAll(page);
  for (const r of m.recordings) if (!m.words.has(r.label)) await sessionRow(page, r.label).getByRole("checkbox").check();
  await expect(exportButton(page)).toHaveText("Export (3)");
  await expect.poll(() => headerState(page)).toEqual({ checked: false, indeterminate: true });
  await selectAll(page).click();
  for (const r of [m.failed, m.old, m.outdated]) await expect(sessionRow(page, r.label).getByRole("checkbox"), r.label ?? "").toBeChecked();
  await expect(exportButton(page)).toHaveText("Export (3)");
});

test("analyse: left-out line names each row, retakes by date", async ({ page }) => {
  // A not-analysed row whose status was read, and two retakes named P07: each P07 carries its date.
  const p2 = page;
  const three = fx.recordings(fx.profileReading, 4).map((x, i) => fx.asRecording(x, { label: ["P07", "P07", "P09", "P10"][i], name: ["P07", "P07", "P09", "P10"][i] }));
  // P10 reads outdated by its sample: excluded, so never named.
  const slow = await openSessions(p2, { recordings: three, computeDelayMs: 30_000, profiles: [{ ...fx.profileReading, excluded: [three[3].session_id] }, fx.profilePilot], fixationsOutdated: { [three[0].path]: ["closed"] } });
  await slow.backend.emit("analysis:run", finishedRun([{ path: three[0].path, error: "broken" }]));
  await expect(sessionRow(p2, "P09").locator('[data-fixations="not-analysed"]')).toHaveCount(1);
  await expect(leftOutLine(p2)).toHaveText(new RegExp(`^Left out of this export: `));
  const word = (r: RecordedSessionInfo) => (r === three[0] ? "failed" : r === three[1] ? "outdated" : "not analysed");
  const rowsInOrder = await p2.locator("[data-session-row]").evaluateAll((els) => els.map((e) => e.querySelector("[data-date]")?.textContent?.trim() ?? ""));
  const left = three.slice(0, 3).sort((a, b) => rowsInOrder.indexOf(a.started_label) - rowsInOrder.indexOf(b.started_label));
  const named = left.map((r) => `${r.name === "P07" ? `P07, ${r.started_label}` : r.name} (${word(r)})`);
  await expect(leftOutLine(p2)).toHaveText(`Left out of this export: ${named.join(", ")}.`);
});

test("analyse: left-out line counts when many rows are left out", async ({ page }) => {
  const rows = fx.recordings(fx.profileReading, 30);
  const olds = rows.slice(5, 7).map((r) => fx.asRecording(S.recordings.export_old_format, fx.identity(r)));
  const recordings = [...rows.slice(0, 5), ...olds, ...rows.slice(7)];
  // Five failed, one of them excluded by the study: never counted.
  const failing = rows.slice(0, 5);
  const profiles = [{ ...fx.profileReading, excluded: [failing[4].session_id] }, fx.profilePilot];
  await openSessions(page, { recordings, profiles, fixationsRejects: Object.fromEntries(failing.map((r) => [r.path, FIXATIONS_UNREADABLE])), fixationsOutdated: Object.fromEntries(failing.map((r) => [r.path, ["closed" as const]])) });
  await runDone(page);
  await expect(leftOutLine(page)).toHaveText("Left out of this export: 4 failed, 2 other format. The Fixations column marks them.");
  await scrollTo(page, "top");
  await settle(page, 100);
  await expectInView(page, leftOutLine(page), "left-out line in the sticky bar, table at its top");
});

test("analyse: target switch keeps the ticks", async ({ page }) => {
  const m = mixedRows();
  await openSessions(page, m.over);
  await runDone(page);
  await expect(exportButton(page)).toHaveText("Export (3)");
  // gazeMapper reads no fixations: only the other-format row is forecast left out; ticks unchanged.
  await page.locator('[data-export="gazemapper"]').click();
  await expect(exportButton(page)).toHaveText("Export (5)");
  await expect(leftOutLine(page)).toHaveText(await expectedLine(page, new Map([[m.old.label, "other format"]])));
  await page.locator('[data-export="gazeplotter"]').click();
  await expect(exportButton(page)).toHaveText("Export (3)");
  // After Clear a switch ticks nothing.
  await clearAll(page);
  await expect(exportButton(page)).toHaveText("Export (0)");
  await page.locator('[data-export="gazemapper"]').click();
  await expect(exportButton(page)).toHaveText("Export (0)");
  await page.locator('[data-export="gazeplotter"]').click();
  await expect(exportButton(page)).toHaveText("Export (0)");
});

test("analyse: export waits for status read after a run ends", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 14);
  const r0 = recordings[0];
  const { backend } = await openSessions(page, { recordings, fixationsOutdated: { [r0.path]: ["closed"] } });
  await runDone(page);
  await expect(exportButton(page)).toHaveText("Export (13)");
  // The run recomputes r0; its end lands before the status read that shows it.
  backend.held.add("get_sessions_analysis_status");
  delete backend.s.fixationsOutdated[r0.path];
  await backend.emit("analysis:run", finishedRun([]));
  await expect.poll(() => backend.calls.filter((c) => c.cmd === "get_sessions_analysis_status" && !c.answered).length).toBeGreaterThan(0);
  // The verdict before the run holds until the read lands: no blink.
  await expect(exportButton(page)).toHaveText("Export (13)");
  await expect(exportButton(page)).toBeDisabled();
  await expect(exportButton(page)).toHaveAccessibleDescription("Reading the results of the analysis run.");
  backend.release("get_sessions_analysis_status");
  await expect(exportButton(page)).toBeEnabled();
  await expect(exportButton(page)).toHaveText("Export (14)");
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_study_for_gazeplotter")).toBe(1);
  const call = backend.calls.find((c) => c.cmd === "export_study_for_gazeplotter")!;
  expect(call.args.paths).toHaveLength(14);
  expect(call.args.paths).toContain(r0.path);
});

test("analyse: result card counts only the exported selection", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 15);
  const failed = recordings[3];
  const out = recordings[5];
  const profiles = [{ ...fx.profileReading, excluded: [out.session_id] }, fx.profilePilot];
  const { backend } = await openSessions(page, { recordings, profiles, fixationsRejects: { [failed.path]: FIXATIONS_UNREADABLE }, fixationsOutdated: { [failed.path]: ["closed"] } });
  await runDone(page);
  await expect(exportButton(page)).toHaveText("Export (13)");
  await expect(leftOutLine(page)).toHaveText(`Left out of this export: ${failed.name} (failed).`);
  await exportButton(page).click();
  // Total = the n of Export (n) at the click: the failed row is sent, the backend leaves it out and names it; the excluded row is neither.
  await expect(resultStatus(page)).toContainText(/^13 of 14 selected recordings exported,/);
  await expect(resultStatus(page).getByTestId("result-loss")).toHaveText([new RegExp(`^${failed.name} not exported: `)]);
  await expect(resultStatus(page)).not.toContainText(out.name ?? "");
  await expect(plotterWell(page)).toHaveAttribute("data-tone", "warn");
  const card = await page.getByTestId("gazeplotter-result").textContent();
  // Later: the toolbar line follows the current state, the card stays this bundle's.
  await page.locator('[data-export="gazemapper"]').click();
  await page.locator('[data-export="gazeplotter"]').click();
  await backend.emit("analysis:run", finishedRun([]));
  await expect(leftOutLine(page)).toHaveText(`Left out of this export: ${failed.name} (outdated).`);
  expect(await page.getByTestId("gazeplotter-result").textContent()).toBe(card);
});

test("analyse: left-out row ticks and unticks like any row", async ({ page }) => {
  const [a, b, c] = fx.recordings(fx.profileReading, 3);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(a));
  const { backend } = await openSessions(page, { recordings: [old, b, c] });
  await runDone(page);
  const excludedIds = () => backend.s.profiles.find((p) => p.id === fx.profileReading.id)?.excluded;
  const box = sessionRow(page, old.label).getByRole("checkbox");
  await expect(box).toBeEnabled();
  await expect(box).toBeChecked();
  await expect(exportButton(page)).toHaveText("Export (2)");
  // Untick: a study exclusion, saved; the title still names the cause the export would give.
  await box.uncheck();
  await expect(exportButton(page)).toHaveText("Export (2)");
  await expect.poll(excludedIds).toEqual([old.session_id]);
  await expect(pickCell(page, old.label)).toHaveAttribute("title", `Left out of this study; not in this export: ${old.analysis_refusal}`);
  await box.check();
  await expect(exportButton(page)).toHaveText("Export (2)");
  await expect.poll(excludedIds).toEqual([]);
  // An excluded row is never sent; the ticked-back left-out row is.
  await sessionRow(page, b.label).getByRole("checkbox").uncheck();
  await expect.poll(excludedIds).toEqual([b.session_id]);
  await exportButton(page).click();
  await expect.poll(() => backend.count("export_study_for_gazeplotter")).toBe(1);
  const sent = backend.calls.find((x) => x.cmd === "export_study_for_gazeplotter")!.args.paths as string[];
  expect([...sent].sort()).toEqual([old.path, c.path].sort());
});

test("analyse: gazeMapper export sends an other-format row; the card names its refusal", async ({ page }) => {
  const m = mixedRows();
  const { backend } = await openSessions(page, m.over);
  await runDone(page);
  await page.locator('[data-export="gazemapper"]').click();
  await expect(sessionRow(page, m.failed.label).locator("[data-fixations]")).toHaveAttribute("data-fixations", "failed");
  await expect(exportButton(page)).toHaveText("Export (5)");
  // gazeMapper reads gaze: a failed fixations analysis is no forecast cause.
  await expect(leftOutLine(page)).toHaveText(`Left out of this export: ${m.old.name} (other format).`);
  await expect(pickCell(page, m.failed.label)).not.toHaveAttribute("title");
  await exportButton(page).click();
  const result = page.getByTestId("gazemapper-result");
  await expect(result.getByText(/selected recordings exported$/)).toHaveText("5 of 6 selected recordings exported");
  const stop = (t: string) => (/[.!?]$/.test(t) ? t : `${t}.`);
  // The gate's sentence, as the real export says it: no listing suffix.
  const gate = m.old.analysis_refusal!.split(" It was recorded by ")[0];
  expect(gate).not.toBe(m.old.analysis_refusal);
  await expect(result.getByTestId("result-loss")).toHaveText([`${m.old.name} not exported: ${stop(gate)}`]);
  const sent = backend.calls.find((x) => x.cmd === "export_recordings_for_gazemapper")!.args.paths as string[];
  expect(sent).toContain(m.old.path);
  expect(sent).toContain(m.failed.path);
});

test("analyse: excluded left-out row can rejoin the study", async ({ page }) => {
  const recordings = fx.recordings(fx.profileReading, 4);
  const [failed, outdated, later] = recordings;
  const profiles = [{ ...fx.profileReading, excluded: [failed.session_id, outdated.session_id, later.session_id].sort() }, fx.profilePilot];
  // `later` outdated: a run's failure shows only without a current report.
  const o = await openSessions(page, { recordings, profiles, fixationsRejects: { [failed.path]: FIXATIONS_UNREADABLE }, fixationsOutdated: { [failed.path]: ["closed"], [outdated.path]: ["closed"], [later.path]: ["closed"] } });
  await runDone(page);
  // `later` fails in a run: excluded, so never named; its box stays the study's.
  await o.backend.emit("analysis:run", finishedRun([{ path: failed.path, error: FIXATIONS_UNREADABLE }, { path: later.path, error: "broken" }]));
  await expect(sessionRow(page, later.label).locator("[data-fixations]")).toHaveAttribute("data-fixations", "failed");
  for (const r of [failed, outdated, later]) {
    const box = sessionRow(page, r.label).getByRole("checkbox");
    await expect(box).toBeEnabled();
    await expect(box).not.toBeChecked();
    await expect(pickCell(page, r.label)).toHaveAttribute("title", /^Left out of this study; not in this export: /);
  }
  await expect(leftOutLine(page)).toHaveCount(0);
  // Clicked: back in the study and ticked; the export will name it, the toolbar forecasts it.
  await sessionRow(page, outdated.label).getByRole("checkbox").click();
  await expect.poll(() => o.backend.s.profiles.find((p) => p.id === fx.profileReading.id)?.excluded).toEqual([failed.session_id, later.session_id].sort());
  await expect(sessionRow(page, outdated.label).getByRole("checkbox")).toBeChecked();
  await expect(leftOutLine(page)).toHaveText(`Left out of this export: ${outdated.name} (outdated).`);
  // `later`'s failure clears (thresholds changed, recomputed): still excluded, still unticked.
  delete o.backend.s.fixationsOutdated[later.path];
  await o.backend.emit("analysis:run", finishedRun([{ path: failed.path, error: FIXATIONS_UNREADABLE }]));
  await expect(sessionRow(page, later.label).locator("[data-fixations]")).toHaveAttribute("data-fixations", "count");
  await expect(sessionRow(page, later.label).getByRole("checkbox")).not.toBeChecked();
  // Selected: the outdated row (forecast left out) and the fourth.
  await expect(exportButton(page)).toHaveText("Export (1)");
});

test("analyse: gazeMapper result names each export warning", async ({ page }) => {
  const recordings = labelled("P01");
  const W = "Its gaze stream ends before its scene video";
  await openSessions(page, { recordings, exportDeviceWarnings: { [recordings[0].path]: [W] } });
  const result = await exportGazemapper(page);
  await expect(result.locator('[data-tone-role="well"]')).toHaveAttribute("data-tone", "warn");
  await expect(result.getByRole("status").getByTestId("result-warning")).toHaveText([`P01 (Neon): ${W}.`]);
  expect(await result.textContent()).not.toMatch(/note|gazedeck_export\.json/i);
});

test("analyse: gazeMapper result groups a repeated warning", async ({ page }) => {
  const recordings = labelled("P01", "P02", "P03");
  const W = "Compute eye state was off, so no pupil diameter";
  const ONE = "Its gaze stream ends before its scene video";
  const p1 = recordings.find((r) => r.name === "P01")!;
  await openSessions(page, { recordings, exportDeviceWarnings: Object.fromEntries(recordings.map((r) => [r.path, r === p1 ? [W, ONE] : [W]])) });
  const result = await exportGazemapper(page);
  const lines = result.getByRole("status").getByTestId("result-warning");
  await expect(lines).toHaveCount(2);
  await expect(lines.nth(0)).toHaveText(new RegExp(`^${W}\\. (P0\\d \\(Neon\\)(; |\\.$)){3}`));
  for (const r of recordings) await expect(lines.nth(0)).toContainText(`${r.name} (Neon)`);
  await expect(lines.nth(1)).toHaveText(`P01 (Neon): ${ONE}.`);
  // More than 3 recordings: a count, not names.
  const p2 = await page.context().newPage();
  const four = labelled("P01", "P02", "P03", "P04");
  await openSessions(p2, { recordings: four, exportDeviceWarnings: Object.fromEntries(four.map((r) => [r.path, [W]])) });
  const r2 = await exportGazemapper(p2);
  await expect(r2.getByTestId("result-warning")).toHaveText([`${W}. 4 recordings.`]);
  await p2.close();
});

test("analyse: gazeMapper warning on two-device recordings names the recordings", async ({ page }) => {
  const recordings = labelled("P01", "P02");
  const [p1, p2] = recordings;
  const W = "Compute eye state was off, so no pupil diameter";
  // A tracker-level warning on every device, twice on one: each recording once, each device once.
  await openSessions(page, { recordings, exportDeviceWarnings: { [p1.path]: [W, W], [p2.path]: [W] }, exportG3Warnings: { [p1.path]: [W], [p2.path]: [W] } });
  const result = await exportGazemapper(page);
  await expect(result.getByTestId("result-warning")).toHaveText([`${W}. P01 (Neon, G3 lab); P02 (Neon, G3 lab).`]);
  // Four two-device recordings: a count of recordings, not of devices.
  const page2 = await page.context().newPage();
  const four = labelled("P01", "P02", "P03", "P04");
  const each = Object.fromEntries(four.map((r) => [r.path, [W]]));
  await openSessions(page2, { recordings: four, exportDeviceWarnings: each, exportG3Warnings: each });
  const r2 = await exportGazemapper(page2);
  await expect(r2.getByTestId("result-warning")).toHaveText([`${W}. 4 recordings.`]);
  await page2.close();
});

test("analyse: same-minute retakes named apart", async ({ page }) => {
  const [a, b, c] = fx.recordings(fx.profileReading, 3);
  const retake = (x: RecordedSessionInfo, sample: Readonly<RecordedSessionInfo>) => fx.asRecording(sample, { ...fx.identity(x), label: "P01", name: "P01", started_label: a.started_label });
  // Both in another format: the toolbar names each with its folder.
  const olds = [retake(a, S.recordings.export_old_format), retake(b, S.recordings.export_old_format)];
  await openSessions(page, { recordings: [...olds, c] });
  await runDone(page);
  const named = (x: RecordedSessionInfo) => `P01, ${a.started_label}, ${x.dir_name}`;
  await expect(leftOutLine(page)).toHaveText(`Left out of this export: ${named(olds[0])} (other format), ${named(olds[1])} (other format).`);
  for (const o of olds) expect((await leftOutLine(page).textContent())?.split(o.dir_name).length).toBe(2);
  // Both ticked, left out by the export: one card line each, named as the toolbar names rows.
  const LATE = "its scene video index ends before its last gaze sample";
  const rows = [retake(a, S.recordings.reading), retake(b, S.recordings.reading), c];
  const p2 = await page.context().newPage();
  await openSessions(p2, { recordings: rows, studyLeftOut: { [rows[0].path]: LATE, [rows[1].path]: LATE } });
  await runDone(p2);
  await checkAll(p2);
  await exportButton(p2).click();
  await expect(resultStatus(p2).getByTestId("result-loss")).toHaveText([`${named(rows[0])} not exported: ${LATE}.`, `${named(rows[1])} not exported: ${LATE}.`]);
  // Same gazeMapper warning on both: the card line names each with its folder.
  const W = "Its gaze stream ends before its scene video";
  const p3 = await page.context().newPage();
  await openSessions(p3, { recordings: rows, exportDeviceWarnings: { [rows[0].path]: [W], [rows[1].path]: [W] } });
  const m = await exportGazemapper(p3);
  await expect(m.getByTestId("result-warning")).toHaveText([`${W}. ${named(rows[0])} (Neon); ${named(rows[1])} (Neon).`]);
  await p2.close();
  await p3.close();
});

test("analyse: select all header checked only while every kept row is ticked", async ({ page }) => {
  const [a, b, c] = fx.recordings(fx.profileReading, 3);
  const old = fx.asRecording(S.recordings.export_old_format, fx.identity(a));
  await openSessions(page, { recordings: [old, b, c] });
  await runDone(page);
  // The other-format row is a kept row like any: every row ticked reads checked; Export counts the 2 it delivers.
  await expect(exportButton(page)).toHaveText("Export (2)");
  expect(await headerState(page)).toEqual({ checked: true, indeterminate: false });
  await selectAll(page).click();
  await expect(exportButton(page)).toHaveText("Export (0)");
  expect(await headerState(page)).toEqual({ checked: false, indeterminate: false });
  await sessionRow(page, b.label).getByRole("checkbox").check();
  await expect(exportButton(page)).toHaveText("Export (1)");
  expect(await headerState(page)).toEqual({ checked: false, indeterminate: true });
  await selectAll(page).click();
  await expect(exportButton(page)).toHaveText("Export (2)");
  expect(await headerState(page)).toEqual({ checked: true, indeterminate: false });
  // A row the study excludes is its decision: every other row ticked reads checked.
  const p2 = await page.context().newPage();
  const profiles = [{ ...fx.profileReading, excluded: [a.session_id] }, fx.profilePilot];
  await openSessions(p2, { recordings: [a, b, c], profiles });
  await runDone(p2);
  await expect(exportButton(p2)).toHaveText("Export (2)");
  expect(await headerState(p2)).toEqual({ checked: true, indeterminate: false });
  await selectAll(p2).click();
  await expect(exportButton(p2)).toHaveText("Export (0)");
  expect(await headerState(p2)).toEqual({ checked: false, indeterminate: false });
  await selectAll(p2).click();
  await expect(exportButton(p2)).toHaveText("Export (2)");
  expect(await headerState(p2)).toEqual({ checked: true, indeterminate: false });
  await p2.close();
});

test("analyse: columns sit together, free space right", async ({ page }) => {
  const rows = fx.recordings(fx.profileReading, 3);
  const long = fx.asRecording(rows[1], { label: "P02-reading-retake-b", name: "P02-reading-retake-b" });
  const recordings = [rows[0], long, rows[2]];
  await openSessions(page, { recordings, fixationCounts: { [rows[0].path]: 1437 } });
  await runDone(page);
  await page.setViewportSize({ width: 1440, height: 900 });
  await settle(page, 250);
  const name = page.getByRole("columnheader", { name: "Participant" });
  const fix = page.getByRole("columnheader", { name: "Fixations" });
  const span = (await textBox(fix)).right - (await name.boundingBox())!.x;
  expect(span, "participant left to fixations right").toBeLessThanOrEqual(800);
  const row = sessionRow(page, rows[0].label);
  await expect(row.locator("[data-fixations]")).toHaveText("1,437");
  const badge = (await rowWord(row).boundingBox())!;
  const gap = (await textBox(row.locator("[data-fixations]"))).left - (badge.x + badge.width);
  expect(gap, "quality badge to fixation count").toBeLessThanOrEqual(80);
  const cell = (await sessionRow(page, long.label).locator("[data-session-name]").boundingBox())!;
  expect(cell.width, "participant cell of a long name").toBeGreaterThanOrEqual(190);
});
