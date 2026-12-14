import { test, expect, goLive, liveTile, openSessions, openFirstValidation, noValidationLine, episodeRows, badges, caption, rings, ringsIn, toasts, startEpisode, completeEpisode, showEpisode, holdToasts } from "./gui";
import AxeBuilder from "@axe-core/playwright";
import type { Locator, Page } from "@playwright/test";
import type { Scenario } from "../backend";
import type { EpisodeVerdict } from "../../app/lib/types";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { SHORT_STEP, OVER } from "../fixtures";
import { nodInferred5Targets } from "../wire-samples";
import { dialogContrast, paintOne } from "./paint";
import { expectLiveLayout, atWidths } from "./geometry";
import { type PlotEl, type PlotGeometry, plotGeometry, expectGlyphsInside, hasDirection, canvasStates, expectDetailMatchesCanvas, expectCanvasMarks, expectPlotRules } from "./canvas";

/** The backend's own sentence at the fixture's 5 targets; it comes with a measured lag. */
const NOD_INFERRED = nodInferred5Targets;

/** A badge shows its fraction and word whole: nothing scrolls inside it and
 *  no clipping ancestor cuts it. */
async function expectWhole(badge: Locator, what: string) {
  await expect(badge, what).toBeVisible();
  const whole = await badge.evaluate((el) => {
    const r = el.getBoundingClientRect();
    if (el.scrollWidth > el.clientWidth) return false;
    for (let a = el.parentElement; a; a = a.parentElement) {
      if (getComputedStyle(a).overflowX === "visible") continue;
      const p = a.getBoundingClientRect();
      if (r.left < p.left - 0.5 || r.right > p.right + 0.5) return false;
    }
    return true;
  });
  expect(whole, `${what}: badge shown whole`).toBe(true);
}

/** axe colour contrast on the live page's verdict UI: every badge (device
 *  tile, pane row) and the canvas caption. */
async function verdictUiContrast(page: Page): Promise<string[]> {
  const axe = await new AxeBuilder({ page })
    .include('[data-testid="verdict-badge"]')
    .include('[data-testid="verdict-caption"]')
    .withRules(["color-contrast"])
    .analyze();
  return axe.violations.flatMap((v) => v.nodes.map((n) => n.target.join(" ")));
}

/** The condition block precedes the timing panel in the detail. */
async function conditionsBeforeTiming(page: Page) {
  const before = await page.getByTestId("episode-conditions").evaluate((c) => {
    const t = document.querySelector('[data-testid="episode-timing"]');
    return !!t && (c.compareDocumentPosition(t) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
  });
  expect(before, "conditions come before the timing panel").toBe(true);
  // The stacked pair shares one content left edge.
  const contentLeft = (id: string) =>
    page.getByTestId(id).evaluate((e) => {
      const s = getComputedStyle(e);
      return e.getBoundingClientRect().left + parseFloat(s.borderLeftWidth) + parseFloat(s.paddingLeft);
    });
  const [c, t] = [await contentLeft("episode-conditions"), await contentLeft("episode-timing")];
  expect(Math.abs(c - t), `conditions content left ${c}, timing content left ${t}`).toBeLessThanOrEqual(0.5);
}

test("validation verdict is the backend's: live", async ({ page }) => {
  const { backend, cap } = await goLive(page, {
    validationResult: { verdict: "points_step_short", warnings: [NOD_INFERRED, SHORT_STEP] },
  });
  // The top bar's toast count is in the shot: no toast may expire on wall time before it.
  await holdToasts(page, true);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await expect(toasts(page).filter({ hasText: `Neon A: ${SHORT_STEP}` })).toHaveCount(1);
  await expect(page.getByText(/validation complete/)).toHaveCount(0);
  // No "continue" after a fail, however good the timing.
  await expect(toasts(page).filter({ hasText: /Timing checked/ }), "usable timing raises no toast").toHaveCount(0);
  await expect(toasts(page).filter({ hasText: /continue/i })).toHaveCount(0);
  // A measured lag never stands beside "timing was not measured": the backend sends that only with no lag.
  await expect(page.getByText(/timing was not measured/)).toHaveCount(0);
  // The pane's row and the device tile both say it, in its word, never pass.
  for (const [where, b] of [
    ["tile", badges(liveTile(page, "Neon A"))],
    ["row", badges(episodeRows(page))],
  ] as const) {
    await expect(b, where).toHaveCount(1);
    await expect(b, where).toContainText("5/5");
    await expect(b, where).toContainText("too short");
    await expect(b, where).toHaveAttribute("data-tone", "bad");
  }
  // Complete leaves the canvas to the task; the row shows the verdict on demand.
  await expect(rings(page)).toHaveCount(0);
  await expect(caption(page)).toHaveCount(0);
  await showEpisode(page);
  // Every ring stays, none reads pass: the matches are not to be trusted.
  await expect(rings(page)).toHaveCount(5);
  await expect(ringsIn(page, "pass")).toHaveCount(0);
  await expect(ringsIn(page, "unreliable")).toHaveCount(5);
  await expect(rings(page).locator("svg")).toHaveCount(0);
  // The accuracy chips beside the matched rings are neutral too, never green.
  await expect(page.getByTestId("validation-acc-chip")).not.toHaveCount(0);
  await expect(page.locator('[data-testid="validation-acc-chip"]:not([data-state="unreliable"])')).toHaveCount(0);
  expect([...(await expectCanvasMarks(page, "too short"))].sort()).toEqual(["caption:unreliable", "ring:unreliable"]);
  await expect(caption(page)).toBeVisible();
  await expect(caption(page)).toContainText("too short");
  expect(await verdictUiContrast(page), "verdict badges and caption contrast").toEqual([]);
  await settle(page, 300);
  // At both sizes, before the shot; every ring reached.
  await expectLiveLayout(page, "29-validation-verdict", { rings: true });
  await expect(page.getByTestId("gaze-readout"), "H132: no readout over rings or chips").toHaveCount(0);
  await cap.shot("29-validation-verdict", "A validation the backend judged unreliable (points step too short) though every target matched: its toast, the badge on the episode row and device tile, neutral rings with a caption after a click on its row.", caption(page));
  // The narrow window still shows each badge whole.
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 300);
  await expectWhole(badges(liveTile(page, "Neon A")), "tile at 1024x700");
  await expectWhole(badges(episodeRows(page)), "row at 1024x700");
  await page.setViewportSize({ width: 1440, height: 900 });
  // The toasts expire; the detail keeps every warning, verbatim.
  await holdToasts(page, false);
  await expect(toasts(page)).toHaveCount(0, { timeout: 8_000 });
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByTestId("episode-verdict")).toHaveAttribute("data-tone", "bad");
  await expect(dialog.getByTestId("episode-verdict")).toContainText("too short");
  await expect(dialog.getByTestId("tile-matched")).toHaveAttribute("data-tone", "neutral");
  await expect(dialog.getByText(/continue/i)).toHaveCount(0);
  // The backend's sentence heads the detail, said once; the warnings keep only what it does not say.
  await expect(dialog.getByTestId("episode-verdict-sentence")).toHaveText(SHORT_STEP);
  await expect(dialog.getByText(SHORT_STEP)).toHaveCount(1);
  const warnings = dialog.getByTestId("episode-warnings");
  await expect(warnings).toContainText("Warnings at completion (1)");
  await expect(warnings.getByText(NOD_INFERRED)).toBeHidden();
  await warnings.locator("summary").focus();
  await page.keyboard.press("Enter");
  await expect(warnings.getByText(NOD_INFERRED)).toBeVisible();
  await expect(warnings.getByText(SHORT_STEP)).toHaveCount(0);
  expect(await dialogContrast(page)).toEqual([]);
});

test("timing chip follows lag_usable: recorded", async ({ page }) => {
  const lag = { ...fx.deviceMetrics("Neon A", true).lag!, status: "fair" as const };
  const episodes = () => fx.validationEpisodes().map((e) => Object.assign(e, { device: { ...e.device, lag }, lag_usable: false }));
  await openSessions(page, { validationEpisodes: episodes });
  await openFirstValidation(page);
  await settle(page);
  await page.getByTitle("Open this episode's full detail").first().click();
  await settle(page);
  const timing = page.getByRole("dialog").getByTestId("episode-timing");
  await expect(timing).toContainText("Timing not measured");
  await expect(timing).toHaveAttribute("data-tone", "neutral");
});

// ok has no panel form. Good lag paints the neutral stat tile's look, fair lag amber, unusable lag neutral;
// the sentence carries the word once, no chip.
test("timing panel takes no ok fill", async ({ page }) => {
  const base = fx.deviceMetrics("Neon A", true).lag!;
  const cases = [
    { what: "good", lag: { ...base, status: "good" as const }, usable: true, tone: "ok", says: "Timing checked: OK" },
    { what: "fair", lag: { ...base, status: "fair" as const }, usable: true, tone: "warn", says: "more precise" },
    { what: "unusable", lag: { ...base, status: "fair" as const }, usable: false, tone: "neutral", says: "Timing not measured" },
  ];
  for (const c of cases) {
    const p = await page.context().newPage();
    const episodes = () => fx.validationEpisodes().map((e) => Object.assign(e, { device: { ...e.device, lag: c.lag }, lag_usable: c.usable }));
    await openSessions(p, { validationEpisodes: episodes });
    await openFirstValidation(p);
    await settle(p);
    await p.getByTitle("Open this episode's full detail").first().click();
    await settle(p);
    const dialog = p.getByRole("dialog");
    const timing = dialog.getByTestId("episode-timing");
    await expect(timing, c.what).toHaveAttribute("data-tone", c.tone);
    await expect(timing, c.what).toContainText(c.says);
    await expect(dialog.getByTestId("episode-timing-chip"), `${c.what}: no chip`).toHaveCount(0);
    await expect(dialog.locator("p", { hasText: /Timing checked: OK/ }), `${c.what}: OK said at most once`).toHaveCount(c.what === "unusable" ? 0 : 1);
    await p.mouse.move(0, 0);
    const neutral = dialog.getByTestId("tile-matched");
    await expect(neutral).toHaveAttribute("data-tone", "neutral");
    const [t, n] = [await paintOne(timing), await paintOne(neutral)];
    // The stat tiles draw no border; the panel's must be grey (the neutral tile border), not tinted.
    const chroma = (c: number[] | null) => (c ? Math.max(...c.slice(0, 3)) - Math.min(...c.slice(0, 3)) : 0);
    if (c.tone === "warn") {
      expect(JSON.stringify(t.bg), `${c.what}: amber, not neutral`).not.toEqual(JSON.stringify(n.bg));
    } else {
      expect(JSON.stringify(t.bg), `${c.what}: neutral fill`).toEqual(JSON.stringify(n.bg));
      expect(chroma(t.border), `${c.what}: grey border`).toBeLessThan(20);
    }
    await p.close();
  }
});

test("validation verdict is the backend's: recorded", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  // ep-0 is an older episode (no verdict written, so none given), ep-3 a rushed one written all matched.
  const recorded = fx.validationEpisodes("verdicts_recorded");
  const shortNote = recorded.find((e) => e.verdict === "points_step_short")!.condition_notes[0];
  expect(shortNote).toMatch(/^The points step lasted /);
  await openSessions(page, { validationEpisodes: () => fx.validationEpisodes("verdicts_recorded") });
  await openFirstValidation(page);
  await settle(page);
  const row = (word: string) => page.getByTitle("Open this episode's full detail").filter({ has: badges(page).filter({ hasText: word }) });
  const short = badges(row("too short"));
  await expect(short).toHaveCount(1);
  await expect(short).toContainText("5/5");
  await expect(short).toHaveAttribute("data-tone", "bad");
  await expect(badges(row("passed"))).toHaveAttribute("data-tone", "ok");
  const partial = badges(row("partial"));
  await expect(partial).toHaveCount(2);
  for (const b of await partial.all()) await expect(b).toContainText("4/5");
  // Its detail: the fail sits on the verdict line, the Matched tile is not judged.
  await row("too short").click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByTestId("episode-verdict")).toHaveAttribute("data-tone", "bad");
  await expect(dialog.getByTestId("episode-verdict")).toContainText("too short");
  await expect(dialog.getByTestId("episode-verdict-sentence")).toHaveText(shortNote);
  await expect(dialog.getByTestId("tile-matched")).not.toHaveAttribute("data-tone", /bad|warn/);
  // Re-judged by this version's rules: one untoned line names both verdicts, no condition box.
  const given = dialog.getByTestId("episode-verdict-given");
  await expect(given).toHaveText("Judged passed when recorded; this version's validation rules judge it too short.");
  await expect(given).toHaveAttribute("data-tone", "neutral");
  await expect(dialog.getByTestId("episode-conditions")).toHaveCount(0);
  await expect(dialog.getByText(/continue/i)).toHaveCount(0);
  // The passed episode, same lag: its timing says continue.
  await page.getByRole("button", { name: "Back to episode list" }).click();
  await settle(page);
  await row("passed").click();
  await settle(page);
  await expect(page.getByTestId("episode-timing")).toContainText("Timing checked: OK, continue.");
  // All matched: the matched line heads it, no condition box.
  await expect(page.getByTestId("episode-verdict-sentence")).toHaveText("5/5 targets matched");
  await expect(page.getByTestId("episode-conditions")).toHaveCount(0);
  await expect(page.getByTestId("episode-verdict-given"), "verdict unchanged: no given line").toHaveCount(0);
  // The old episode: badged from its verdict, no given line.
  await page.getByRole("button", { name: "Back to episode list" }).click();
  await settle(page);
  await row("partial").first().click();
  await settle(page);
  await expect(page.getByTestId("episode-verdict")).toContainText("4/5");
  await expect(page.getByTestId("episode-verdict-given")).toHaveCount(0);
  await page.getByRole("button", { name: "Back to episode list" }).click();
  await settle(page);
  await row("partial").nth(1).click();
  await settle(page);
  await expect(page.getByTestId("episode-verdict")).toContainText("4/5");
  // Every detail opened, the episode with no verdict written (ep-0) among them: none throws.
  expect(errors, "page errors opening the recorded list and details").toEqual([]);
});

test("validation accuracy over threshold: live", async ({ page }) => {
  const device = { ...fx.deviceMetrics("Neon A", true), accuracy_threshold_deg: 0.5 };
  const { backend, cap } = await goLive(page, {
    validationResult: { verdict: "accuracy_over_threshold", warnings: [OVER], condition_notes: [OVER], device },
  });
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await expect(toasts(page).filter({ hasText: `Neon A: ${OVER}` })).toHaveCount(1);
  await expect(toasts(page).filter({ hasText: /continue/i })).toHaveCount(0);
  for (const b of [badges(liveTile(page, "Neon A")), badges(episodeRows(page))]) {
    await expect(b).toContainText("inaccurate");
    await expect(b).toHaveAttribute("data-tone", "warn");
  }
  await expect(page.getByText(/Validated\./)).toHaveCount(0);
  // The longest word, whole in the narrow window too.
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 300);
  await expectWhole(badges(liveTile(page, "Neon A")), "tile at 1024x700");
  await expectWhole(badges(episodeRows(page)), "row at 1024x700");
  await page.setViewportSize({ width: 1440, height: 900 });
  // The matches stand: the rings keep their own states, the caption says why.
  await expect(caption(page)).toContainText("inaccurate");
  await expect(ringsIn(page, "unreliable")).toHaveCount(0);
  await expect(ringsIn(page, "pass")).not.toHaveCount(0);
  await expect(ringsIn(page, "warn")).not.toHaveCount(0);
  await expect(page.locator('[data-testid="validation-acc-chip"][data-state="unreliable"]')).toHaveCount(0);
  await expect(page.locator('[data-testid="validation-acc-chip"][data-state="warn"]')).not.toHaveCount(0);
  const over = await expectCanvasMarks(page, "inaccurate");
  const canvas = await canvasStates(page);
  for (const m of ["ring:pass", "ring:warn", "caption:pass", "caption:warn"]) expect(over.has(m), m).toBe(true);
  expect(await verdictUiContrast(page), "verdict badges and caption contrast").toEqual([]);
  await settle(page, 300);
  await cap.shot("30-validation-accuracy-over", "Every target matched but the median accuracy is above the study's 0.5 deg: amber badge on row and tile, caption on the canvas, no 'Validated.'.", caption(page));
  // The detail: the threshold the score was judged at, and the condition.
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByTestId("vd-legend")).toContainText("0.50° threshold");
  await expectPlotRules(page, device.targets, 0.5);
  await expectDetailMatchesCanvas(page, canvas, "inaccurate");
  // The backend's sentence heads the detail, once: no condition box, no warnings list repeating it.
  await expect(dialog.getByTestId("episode-verdict-sentence")).toHaveText(OVER);
  await expect(dialog.getByText(OVER)).toHaveCount(1);
  await expect(dialog.getByTestId("episode-conditions")).toHaveCount(0);
  await expect(dialog.getByTestId("episode-warnings")).toHaveCount(0);
  await expect(dialog.getByTestId("tile-median-acc")).toHaveAttribute("data-tone", "warn");
  await expect(dialog.getByTestId("tile-matched")).not.toHaveAttribute("data-tone", "warn");
  await expect(dialog.getByText(/continue/i)).toHaveCount(0);
  await expect(dialog.getByTestId("episode-timing")).toContainText("Timing checked: OK");
  // The notice is toned by its lines alone; a rose line after the headline makes it rose.
  await page.keyboard.press("Escape");
  await settle(page);
  backend.s.validationResult = {
    verdict: "some_unmatched",
    warnings: [],
    conditions: ["some_unmatched", "points_step_short"],
    device: { ...fx.deviceMetrics("Neon A", false), accuracy_threshold_deg: 0.5 },
  };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  await expect(dialog.getByTestId("episode-conditions")).toHaveAttribute("data-tone", "bad");
});

// A too-short points step that also missed a target and
// read inaccurate. Its matches are chance, so neither tile is judged.
test("validation untrusted verdict leaves the tiles unjudged", async ({ page }) => {
  const device = { ...fx.deviceMetrics("Neon A", false), accuracy_threshold_deg: 0.5 };
  const { backend } = await goLive(page, {
    validationResult: {
      verdict: "points_step_short",
      warnings: [SHORT_STEP],
      conditions: ["points_step_short"],
      device,
    },
  });
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  // On the canvas the matched rings are unreliable, the missed one unmatched.
  await expect(ringsIn(page, "unreliable")).toHaveCount(4);
  await expect(ringsIn(page, "fail")).toHaveCount(1);
  const marks = await expectCanvasMarks(page, "untrusted");
  for (const m of ["ring:unreliable", "ring:fail", "caption:unreliable"]) expect(marks.has(m), m).toBe(true);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByTestId("episode-verdict")).toHaveAttribute("data-tone", "bad");
  await expect(dialog.getByTestId("tile-matched")).toHaveAttribute("data-tone", "neutral");
  await expect(dialog.getByTestId("tile-median-acc")).toHaveAttribute("data-tone", "neutral");
  // The detail's rows follow the same rule as the canvas.
  await expect(dialog.locator('[data-testid="vd-row"][data-state="unreliable"]')).toHaveCount(4);
  await expect(dialog.locator('[data-testid="vd-row"][data-state="fail"]')).toHaveCount(1);
  await expect(dialog.locator('[data-testid="vd-dot"][data-state="pass"], [data-testid="vd-dot"][data-state="warn"]')).toHaveCount(0);
  await expect(dialog.locator('[data-testid="vd-row"][data-state="unreliable"]').first()).toHaveAttribute("title", /unreliable/);
});

// One per-target rule (`targetState`, episode-verdict.ts) judges every
// target on the canvas and in the detail. Three answers cover its five states.
test("validation canvas and detail agree per target", async ({ page }) => {
  const over = { ...fx.deviceMetrics("Neon A", true), accuracy_threshold_deg: 0.5 };
  over.targets = over.targets.map((t, k) => (k === 4 ? { ...t, matched_fixation: false, acc_deg: null, acc_x_deg: null, acc_y_deg: null } : t));
  const answers: { what: string; result: Scenario["validationResult"] }[] = [
    { what: "over threshold", result: { verdict: "some_unmatched", warnings: [OVER], conditions: ["some_unmatched", "accuracy_over_threshold"], device: over } },
    { what: "no threshold", result: { verdict: "all_matched", warnings: [], device: fx.plotLiveNoThreshold() } },
    { what: "short step", result: { verdict: "points_step_short", warnings: [SHORT_STEP], device: { ...fx.deviceMetrics("Neon A", false), accuracy_threshold_deg: 0.5 } } },
  ];
  const { backend, cap } = await goLive(page);
  // The top bar's toast count is in the shot: no toast may expire on wall time before it.
  await holdToasts(page, true);
  const ringUnion = new Set<string>();
  const rowUnion = new Set<string>();
  const chips = page.getByTestId("validation-acc-chip");
  for (const a of answers) {
    backend.s.validationResult = a.result;
    await startEpisode(page);
    // Recording: every ring pending, no chip.
    await expect(rings(page), `${a.what}: rings while recording`).not.toHaveCount(0);
    await expect(page.locator('[data-testid="validation-ring"]:not([data-state="pending"])'), `${a.what}: only pending while recording`).toHaveCount(0);
    await expect(chips, `${a.what}: no chip while recording`).toHaveCount(0);
    await completeEpisode(page, backend);
    await showEpisode(page);
    await expect(ringsIn(page, "pending")).toHaveCount(0);
    const canvas = await canvasStates(page);
    for (const c of canvas.values()) ringUnion.add(c.ring);
    if (a.what === "no threshold") {
      await expect(ringsIn(page, "neutral")).toHaveCount(5);
      await expect(rings(page).locator("svg"), "no check mark without a threshold").toHaveCount(0);
      expect(await chips.count(), "a chip shows").toBeGreaterThan(0);
      await expect(page.locator('[data-testid="validation-acc-chip"]:not([data-state="neutral"])')).toHaveCount(0);
      const marks = await expectCanvasMarks(page, "no threshold");
      for (const m of ["ring:neutral", "caption:neutral"]) expect(marks.has(m), m).toBe(true);
      await settle(page, 300);
      await cap.shot("29c-validation-no-threshold", "A live episode scored with no accuracy threshold: every matched target reads neutral on the canvas (ring and chip), no check marks, neither pass nor warn.", ringsIn(page, "neutral").first());
    }
    await page.getByRole("button", { name: /full detail/ }).click();
    await settle(page);
    for (const s of await expectDetailMatchesCanvas(page, canvas, a.what)) rowUnion.add(s);
    // A failed condition always heads the detail with a sentence, scenes giving only a verdict included.
    const conds = a.result.conditions ?? (a.result.verdict === "all_matched" ? [] : [a.result.verdict]);
    const sentence = page.getByRole("dialog").getByTestId("episode-verdict-sentence");
    if (conds.length > 0) await expect(sentence, `${a.what}: headline`).toHaveText(/\S/);
    if (a.what === "no threshold") {
      await expect(sentence).toHaveText("5/5 targets matched");
      await expect(page.getByRole("dialog").getByTestId("episode-conditions")).toHaveCount(0);
    }
    if (a.what === "no threshold") {
      const dialog = page.getByRole("dialog");
      await expect(dialog.locator('[data-testid="vd-row"][data-state="neutral"]')).toHaveCount(5);
      await expect(dialog.locator('[data-testid="vd-dot"][data-state="neutral"]')).toHaveCount(5);
    }
    await page.keyboard.press("Escape");
    await settle(page);
  }
  const all = ["fail", "neutral", "pass", "unreliable", "warn"];
  expect([...ringUnion].sort(), "ring states over the three answers").toEqual(all);
  expect([...rowUnion].sort(), "row states over the three answers").toEqual(all);
  // A threshold of 0 is no threshold: in the state, the ring and the legend.
  const zero = { ...fx.deviceMetrics("Neon A", true), accuracy_threshold_deg: 0 };
  zero.targets = zero.targets.map((t, k) => (k === 0 ? { ...t, acc_deg: 0.3, acc_x_deg: 0.24, acc_y_deg: 0.18 } : t));
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: zero };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  const first = zero.targets[0].label;
  await expect(dialog.locator(`[data-testid="vd-dot"][data-label="${first}"]`)).toHaveAttribute("data-state", "neutral");
  await expect(dialog.getByTestId("vd-ring")).toHaveCount(0);
  await expect(dialog.getByTestId("vd-legend")).toContainText("no threshold");
});

test("validation beyond layout reach: recorded", async ({ page }) => {
  // ep-3 is an older episode 260 cm away, written all matched: no threshold, no layout angles.
  const { cap } = await openSessions(page, { validationEpisodes: () => fx.validationEpisodes("beyond_reach_old") });
  await openFirstValidation(page);
  await settle(page);
  const row = badges(page).filter({ hasText: "too far" });
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("5/5");
  await expect(row).toHaveAttribute("data-tone", "bad");
  await page.getByTitle("Open this episode's full detail").last().click();
  await settle(page);
  await expect(page.getByTestId("episode-verdict")).toContainText("too far");
  const far = fx.validationEpisodes("beyond_reach_old").find((e) => e.verdict === "beyond_layout_reach")!.condition_notes[0];
  expect(far).toContain("about 260 cm from the surface");
  await expect(page.getByTestId("episode-verdict-sentence")).toHaveText(far);
  // The recorded verdict is a neutral fact under the verdict row, never an amber band.
  await expect(page.getByTestId("episode-conditions")).toHaveCount(0);
  const given = page.getByTestId("episode-verdict-given");
  await expect(given).toHaveText("Judged passed when recorded; this version's validation rules judge it too far.");
  await expect(given).toHaveAttribute("data-tone", "neutral");
  const legend = page.getByTestId("vd-legend");
  for (const words of ["degrees", "1.50°", "(default, not recorded)"]) await expect(legend).toContainText(words);
  // Beyond reach the matches are unreliable, row by row too.
  await expect(page.locator('[data-testid="vd-row"][data-state="unreliable"]')).toHaveCount(5);
  await expect(page.locator('[data-testid="vd-row"][data-state="pass"], [data-testid="vd-row"][data-state="warn"]')).toHaveCount(0);
  // At 260 cm the rings are the layout's, not the distance's.
  expect(Math.abs((await expectRingLayout(page)) / MONITOR_RING_OF_WIDTH - 1), "ring / surface width at 260 cm").toBeLessThanOrEqual(0.01);
  await settle(page, 300);
  await cap.shot("31-validation-beyond-reach", "A recorded episode the 5.6 rule called all matched, re-judged beyond the layout's reach, scrolled to the plot: offsets in degrees, the default threshold ring marked as not recorded.", page.getByTestId("vd-plot"), { reveal: true });
});

// An older episode recorded no threshold; the listing's default
// (1.50 deg) judges its targets, as on the canvas.
test("validation recorded without a threshold follows the listing default", async ({ page }) => {
  // ep-5 is an older episode with no threshold: 0.8 and 2.4 deg on its first two targets.
  const old = fx.validationEpisodes("no_threshold").at(-1)!;
  const targets = old.device.targets;
  expect(old.accuracy_threshold_source).toBe("default");
  expect(old.matches_trusted).toBe(true);
  await openSessions(page, { validationEpisodes: () => fx.validationEpisodes("no_threshold") });
  await openFirstValidation(page);
  await settle(page);
  await page.getByTitle("Open this episode's full detail").last().click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  for (const [k, state] of [[0, "pass"], [1, "warn"]] as const) {
    const label = targets[k].label;
    await expect(dialog.locator(`[data-testid="vd-row"][data-label="${label}"]`), `${label} row`).toHaveAttribute("data-state", state);
    await expect(dialog.locator(`[data-testid="vd-dot"][data-label="${label}"]`), `${label} dot`).toHaveAttribute("data-state", state);
  }
});

// On a tilted surface the closest targets can be too close as the
// participant saw them at a short distance; the condition names the angles.
test("validation beyond layout reach: tilted surface", async ({ page }) => {
  // ep-4: 30 cm away, the closest targets 2.4 deg apart under the 4.76 deg needed.
  const { cap } = await openSessions(page, { validationEpisodes: () => fx.validationEpisodes("beyond_reach_tilted") });
  await openFirstValidation(page);
  await settle(page);
  await page.getByTitle("Open this episode's full detail").last().click();
  await settle(page);
  const tilted = fx.validationEpisodes("beyond_reach_tilted").find((e) => e.verdict === "beyond_layout_reach")!.condition_notes[0];
  expect(tilted).toContain("the two closest targets were 2.4 deg apart, under the 4.8 deg the classifier needs");
  const headline = page.getByTestId("episode-verdict-sentence");
  await expect(headline).toHaveText(tilted);
  await expect(page.getByRole("dialog")).not.toContainText("cm from the surface");
  // At 30 cm the rings are the same as at 260 cm.
  expect(Math.abs((await expectRingLayout(page)) / MONITOR_RING_OF_WIDTH - 1), "ring / surface width at 30 cm").toBeLessThanOrEqual(0.01);
  await settle(page, 300);
  await cap.shot("31b-validation-beyond-reach-tilted", "A 5.8 episode on a tilted surface: the participant sat at 30 cm, but the closest targets were 2.4° apart as seen, under the 4.8° the classifier needs. Scrolled to the plot: the rings are as large as at 260 cm.", page.getByTestId("vd-plot"), { reveal: true });
});

/** Plot inks as the page paints them (Tailwind palette, read in the page so the oracle owns no hex): icon shades
 *  for crosshairs, dots, vectors; text shade for numbers. */
async function plotInk(page: Page) {
  return page.evaluate(() => {
    const g = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
    const of = (v: string) => {
      const e = document.createElement("i");
      e.style.color = `var(--color-${v})`;
      document.body.append(e);
      g.clearRect(0, 0, 1, 1);
      g.fillStyle = getComputedStyle(e).color;
      e.remove();
      g.fillRect(0, 0, 1, 1);
      const [r, gr, b] = g.getImageData(0, 0, 1, 1).data;
      return `rgb(${r}, ${gr}, ${b})`;
    };
    return { fail: of("rose-600"), warn: of("amber-600"), warnText: of("amber-700"), passIcon: of("emerald-600"), passText: of("emerald-700") };
  });
}
/** The keys' states are the states drawn (one per row), and each key's
 *  colour is that of a dot, fail crosshair or (text-only) accuracy text of its state. */
async function expectKeys(page: Page, what: string): Promise<string[]> {
  const { keys, drawn } = await page.getByRole("dialog").evaluate((d) => {
    const color = (e: Element) => getComputedStyle(e).color;
    const stateOf = new Map(Array.from(d.querySelectorAll('[data-testid="vd-row"]')).map((r) => [r.getAttribute("data-label"), r.getAttribute("data-state")!]));
    const drawn: Record<string, string[]> = {};
    const add = (s: string | null | undefined, c: string) => {
      if (s) (drawn[s] ??= []).push(c);
    };
    for (const s of stateOf.values()) drawn[s] ??= [];
    for (const e of Array.from(d.querySelectorAll('[data-testid="vd-dot"], [data-testid="vd-acc-text"]'))) add(stateOf.get(e.getAttribute("data-label")), color(e));
    for (const e of Array.from(d.querySelectorAll('[data-testid="vd-marker"]'))) {
      const s = stateOf.get(e.getAttribute("data-label"));
      if (s === "fail") add(s, color(e));
    }
    const keys = Array.from(d.querySelectorAll('[data-testid="vd-key"]')).map((k) => ({ state: k.getAttribute("data-state")!, color: color(k.querySelector("svg")!) }));
    return { keys, drawn };
  });
  expect(keys.map((k) => k.state).sort(), `${what}: one key per state drawn`).toEqual(Object.keys(drawn).sort());
  for (const k of keys) expect(drawn[k.state], `${what}: ${k.state} key in its marks' colour`).toContain(k.color);
  return keys.map((k) => k.state);
}

const boxesMeet = (a: PlotEl, b: PlotEl) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

/** Ring at least twice the crosshair, neighbouring rings
 *  apart; returns ring radius / surface width. */
async function expectRingLayout(page: Page): Promise<number> {
  const g = await plotGeometry(page);
  const rings = Object.entries(g.rings);
  expect(rings.length, "a ring per target").toBeGreaterThan(0);
  for (const [label, r] of rings) {
    expect(r.w / 2, `${label}: ring >= 2 x marker`).toBeGreaterThanOrEqual(2 * (g.markers[label].w / 2) - 0.01);
    for (const [other, o] of rings) {
      if (other <= label) continue;
      expect(Math.hypot(r.cx - o.cx, r.cy - o.cy), `${label}-${other}: rings apart`).toBeGreaterThanOrEqual(r.w / 2 + o.w / 2 - 0.01);
    }
  }
  return rings[0][1].w / 2 / g.surface.w;
}
/** Ring radius / surface width on the monitor (520 mm wide, closest pair
 *  145 mm): a quarter of the pair, whatever the viewing distance. The 260 cm
 *  and the 30 cm tests both hold to it. */
const MONITOR_RING_OF_WIDTH = (0.25 * 145) / 520;

// The plot draws offsets in degrees at one scale; the ring is the
// threshold, the dots sit above every marker, off-scale ones are capped.
test("validation detail: plot in degrees", async ({ page }) => {
  const { backend, cap } = await openSessions(page, { validationEpisodes: () => [...fx.validationEpisodes(), fx.plotDegreesEpisode()] });
  const dialog = page.getByRole("dialog", { name: "Validation detail" });
  const openNewest = async () => {
    await openFirstValidation(page);
    await settle(page);
    await page.getByTitle("Open this episode's full detail").last().click();
    await settle(page);
  };
  const row = (label: string) => dialog.locator(`[data-testid="vd-row"][data-label="${label}"]`);
  const hitAt = (x: number, y: number) =>
    page.evaluate(([px, py]) => {
      const e = document.elementFromPoint(px, py);
      return e ? `${e.getAttribute("data-testid")}:${e.getAttribute("data-label")}` : null;
    }, [x, y]);
  // Glyph hinting differs by window: check each capture window, not only the default.
  const expectInside = (what: string) =>
    atWidths(page, async (w) => expectGlyphsInside(await plotGeometry(page), `${what} at ${w}`));
  const expectNoForeignRing = (g: PlotGeometry) => {
    for (const [l, d] of Object.entries(g.dots))
      for (const [o, r] of Object.entries(g.rings))
        if (o !== l) expect(Math.hypot(d.cx - r.cx, d.cy - r.cy), `${l}'s dot outside ${o}'s ring`).toBeGreaterThan(r.w / 2);
  };
  const UNFILLED = ["none", "transparent", "rgba(0, 0, 0, 0)"];

  // Step 1: the 9-grid episode.
  await openNewest();
  const T = Object.fromEntries(fx.PLOT_DEG_TARGETS.map((t) => [t.label, t]));
  const g = await expectPlotRules(page, fx.PLOT_DEG_TARGETS, 1.5);
  const plot = await plotInk(page);
  // 1: every dot on top, crosshairs unfilled.
  for (const t of fx.PLOT_DEG_TARGETS.filter(hasDirection)) {
    expect(await hitAt(g.dots[t.label].cx, g.dots[t.label].cy), `${t.label}: nothing covers the dot`).toBe(`vd-dot:${t.label}`);
  }
  for (const [l, m] of Object.entries(g.markers)) expect(UNFILLED, `${l}: crosshair unfilled`).toContain(m.fill);
  // 3: the states, the dot's and the row's.
  const states: Record<string, string> = { A: "pass", B: "pass", H: "pass", C: "warn", D: "warn", I: "warn" };
  for (const [l, st] of Object.entries(states)) {
    expect(g.dots[l].state, `${l}: dot state`).toBe(st);
    await expect(row(l), `${l}: row state`).toHaveAttribute("data-state", st);
  }
  const ratio = (l: string) => Math.hypot(g.dots[l].cx - g.markers[l].cx, g.dots[l].cy - g.markers[l].cy) / (g.rings[l].w / 2);
  expect(Math.abs(ratio("B") / 0.933 - 1), "B at 1.4 / 1.5 of the ring").toBeLessThanOrEqual(0.02);
  expect(Math.hypot(T.B.offset_x_mm!, T.B.offset_y_mm!), "B's mm offset is past the old mm ring").toBeGreaterThan(
    fx.plotDegreesEpisode().device.classifier_distance_mm! * Math.tan((1.5 * Math.PI) / 180),
  );
  expect(Math.abs(ratio("H") / 0.9997 - 1), "H at its acc_deg, not its axes' hypot").toBeLessThanOrEqual(0.02);
  expect(ratio("H"), "H inside its ring").toBeLessThanOrEqual(1);
  // 5: D and I off scale, hollow, in the warn colour, with their number.
  const warn = g.dots.C.fill;
  expect(warn).toBe(plot.warn);
  for (const l of ["D", "I"]) {
    expect(g.dots[l].capped, `${l}: capped`).toBe(true);
    expect(UNFILLED, `${l}: hollow`).toContain(g.dots[l].fill);
    expect(g.dots[l].stroke, `${l}: warn stroke`).toBe(warn);
    expect(g.texts[l]?.text, `${l}: its accuracy beside it`).toBe("6.00°");
  }
  expect(Object.entries(g.dots).filter(([, d]) => d.capped).map(([l]) => l).sort()).toEqual(["D", "I"]);
  expect(g.dots.D.cy, "D points out of the top row").toBeLessThan(g.surface.y);
  expect(g.dots.I.cx, "I points out of the left column").toBeLessThan(g.surface.x);
  await expectInside("9-grid");
  expectNoForeignRing(g);
  // 6: no direction, no dot: E unmatched and G with no accuracy in the fail
  // colour, F's accuracy written beside its crosshair.
  for (const l of ["E", "F", "G"]) {
    expect(g.dots[l], `${l}: no dot`).toBeUndefined();
    expect(g.vectors[l], `${l}: no vector`).toBeUndefined();
  }
  for (const l of ["E", "G"]) {
    expect(g.markers[l].stroke, `${l}: fail crosshair`).toBe(plot.fail);
    expect(g.markers[l].stroke).not.toBe(g.markers.A.stroke);
  }
  expect(g.texts.F?.text).toBe("1.00°");
  expect(g.texts.F.fill, "F's text in its pass colour").toBe(plot.passText);
  await expect(row("F")).toContainText("1.00°");
  expect(g.html).not.toContain("NaN");
  // Each label clear of its own ring; one key per state drawn, in its marks' colour.
  for (const [l, lb] of Object.entries(g.labels)) expect(lb.baseline!, `${l}: label baseline above its ring`).toBeLessThanOrEqual(g.rings[l].y + 0.5);
  const gridLabelH = Math.max(...Object.values(g.labels).map((lb) => lb.h));
  await expectKeys(page, "9-grid");
  await expect(dialog.locator('[data-testid="vd-key"][data-state="fail"]')).toHaveText("no match or no accuracy");
  await settle(page, 300);
  await cap.shot("24c-validation-plot-degrees", "The validation plot in degrees on a 9-grid: crosshairs under the dots, the dashed ring at the 1.5° threshold, two off-scale targets capped with their accuracy, a missed and a direction-less target.", page.getByTestId("vd-plot"), { reveal: true });

  // Step 2: the monitor's layout, TL at 6 deg pointing straight at BL; J
  // matched with its per-axis keys absent.
  await page.keyboard.press("Escape");
  await settle(page);
  backend.s.validationEpisodes = () => [...fx.validationEpisodes(), fx.plotCapEpisode()];
  await openNewest();
  const g2 = await expectPlotRules(page, fx.PLOT_CAP_TARGETS, 1.5);
  expect(g2.dots.TL.capped, "TL capped").toBe(true);
  expect(Math.hypot(g2.dots.TL.cx - g2.rings.BL.cx, g2.dots.TL.cy - g2.rings.BL.cy), "TL's capped dot outside BL's ring").toBeGreaterThan(g2.rings.BL.w / 2);
  expect(g2.texts.TL?.text).toBe("6.00°");
  expect(boxesMeet(g2.texts.TL, g2.labels.BL), "TL's 6.00° clear of BL's label").toBe(false);
  expect(g2.dots.J, "J: no dot").toBeUndefined();
  expect(g2.vectors.J, "J: no vector").toBeUndefined();
  expect(g2.texts.J?.text).toBe("0.90°");
  expect(g2.texts.J.fill).toBe(plot.passText);
  await expect(row("J")).toContainText("0.90°");
  // TR over threshold with zero axes has no direction: text, no dot.
  expect(g2.dots.TR, "TR: no dot").toBeUndefined();
  expect(g2.vectors.TR, "TR: no vector").toBeUndefined();
  expect(g2.texts.TR?.text).toBe("2.00°");
  expect(g2.texts.TR.fill, "TR's text in the warn colour").toBe(plot.warnText);
  await expect(row("TR")).toHaveAttribute("data-state", "warn");
  await expectKeys(page, "monitor");
  await expectInside("monitor");
  expectNoForeignRing(g2);
  expect(g2.html).not.toContain("NaN");

  // Step 2b: tight layout, P and Q 25 mm apart: glyphs shrink, guarantees hold.
  await page.keyboard.press("Escape");
  await settle(page);
  backend.s.validationEpisodes = () => [...fx.validationEpisodes(), fx.plotTightEpisode()];
  await openNewest();
  const g4 = await expectPlotRules(page, fx.PLOT_TIGHT_TARGETS, 1.5);
  await expectRingLayout(page);
  expect(g4.dots.P.capped, "P capped").toBe(true);
  expect(g4.dots.N.capped, "N uncapped").toBe(false);
  expect(Math.hypot(g4.dots.P.cx - g4.rings.Q.cx, g4.dots.P.cy - g4.rings.Q.cy), "P's dot outside Q's ring").toBeGreaterThan(g4.rings.Q.w / 2);
  expect(Math.hypot(g4.dots.P.cx - g4.rings.P.cx, g4.dots.P.cy - g4.rings.P.cy), "P's dot outside its own ring").toBeGreaterThan(g4.rings.P.w / 2);
  expect(g4.texts.P?.text).toBe("6.00°");
  expect(boxesMeet(g4.texts.P, g4.labels.Q), "P's 6.00° clear of Q's label").toBe(false);
  expect(g4.dots.N.state, "N warn").toBe("warn");
  await expect(row("P")).toBeVisible();
  // Labels shrink with the layout: the dot itself names its target.
  expect(await hitAt(g4.dots.P.cx, g4.dots.P.cy), "P: nothing covers the dot").toBe("vd-dot:P");
  await expect(dialog.locator('[data-testid="vd-dot"][data-label="P"] title')).toHaveText("P 6.00°");
  await expectInside("tight");
  expectNoForeignRing(g4);
  // The view fits the targets, not the surface: they fill the plot, P and Q readable.
  const drawn = [...Object.values(g4.rings), ...Object.values(g4.labels), ...Object.values(g4.dots)];
  const spanW = Math.max(...drawn.map((b) => b.x + b.w)) - Math.min(...drawn.map((b) => b.x));
  const spanH = Math.max(...drawn.map((b) => b.y + b.h)) - Math.min(...drawn.map((b) => b.y));
  expect(Math.max(spanW / g4.svg.w, spanH / g4.svg.h), "tight: targets fill the plot").toBeGreaterThanOrEqual(0.8);
  for (const l of ["P", "Q"]) expect(g4.labels[l].h, `tight: ${l} label px`).toBeGreaterThanOrEqual(6);
  const pLabel = { type: "tight P label px at 1440x900", description: g4.labels.P.h.toFixed(2) };
  test.info().annotations.push(pLabel);
  // The list reporter prints no annotation: the figure goes to the run log.
  process.stdout.write(`annotation ${pLabel.type}: ${pLabel.description}\n`);
  expect(g4.html).not.toContain("NaN");
  await cap.shot("24d-validation-plot-tight", "Validation plot on a monitor with two targets 25 mm apart: markers, dots and labels shrink with the spacing, P's capped dot clears both rings and Q's label.", dialog.locator('[data-testid="vd-dot"][data-label="P"]'), { reveal: true });

  // Step 2c: P and Q 2 mm apart, a spacing the app accepts: the same guarantees.
  await page.keyboard.press("Escape");
  await settle(page);
  backend.s.validationEpisodes = () => [...fx.validationEpisodes(), fx.plotCrowdedEpisode()];
  await openNewest();
  const g5 = await expectPlotRules(page, fx.PLOT_CROWDED_TARGETS, 1.5);
  await expectRingLayout(page);
  expect(g5.dots.P.capped, "crowded: P capped").toBe(true);
  expect(g5.dots.N.capped, "crowded: N uncapped").toBe(false);
  expect(Math.hypot(g5.dots.P.cx - g5.rings.P.cx, g5.dots.P.cy - g5.rings.P.cy), "crowded: P's dot outside its own ring").toBeGreaterThan(g5.rings.P.w / 2);
  // No label check here: the browser measures a text box at least 1 px, the font is ~0.35 px.
  await expectInside("crowded");
  expectNoForeignRing(g5);
  expect(g5.html).not.toContain("NaN");

  // Step 2d: sparse layouts, one target and a lone close pair: the fit's span floor keeps glyphs near the 9-grid's.
  for (const keep of [["N"], ["P", "Q"]]) {
    await page.keyboard.press("Escape");
    await settle(page);
    backend.s.validationEpisodes = () => {
      const e = fx.plotTightEpisode();
      e.surface.validation_targets = e.surface.validation_targets.filter((t) => keep.includes(t.label));
      e.device.targets = e.device.targets.filter((t) => keep.includes(t.label));
      return [...fx.validationEpisodes(), e];
    };
    await openNewest();
    const gs = await plotGeometry(page);
    const what = `sparse ${keep.join("")}`;
    expect(Object.keys(gs.labels).sort(), `${what}: its labels`).toEqual([...keep].sort());
    await expectInside(what);
    for (const [l, lb] of Object.entries(gs.labels)) expect(lb.h, `${what}: ${l} label <= 2 x 9-grid label`).toBeLessThanOrEqual(2 * gridLabelH);
  }

  // Step 3: live, a score with no threshold: no ring, the dots still drawn
  // and neutral, the capped one too.
  await page.keyboard.press("Escape");
  await settle(page);
  await page.locator('[data-mode="record"]').click();
  await settle(page);
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 1500);
  backend.s.validationResult = { verdict: "all_matched", warnings: [], device: fx.plotLiveNoThreshold() };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const live = page.getByRole("dialog");
  await expect(live.locator('[data-testid="vd-ring"]')).toHaveCount(0);
  await expect(live.locator('[data-testid="vd-dot"]')).toHaveCount(5);
  await expect(live.locator('[data-testid="vd-dot"][data-state="pass"], [data-testid="vd-dot"][data-state="warn"]')).toHaveCount(0);
  const g3 = await plotGeometry(page);
  expect(g3.dots.TL.capped, "TL capped live").toBe(true);
  expect([plot.passIcon, plot.warn], "the capped dot is neither pass nor warn").not.toContain(g3.dots.TL.stroke);
  await expect(live.getByTestId("vd-legend")).toContainText("no threshold");
  expect(await live.evaluate((el) => el.outerHTML)).not.toContain("NaN");
});

// The table sits beside the plot and both show without scrolling the body.
test("validation detail: table and plot in view without scrolling", async ({ page }) => {
  const SIZES = [{ width: 1440, height: 900 }, { width: 1024, height: 700 }, { width: 960, height: 720 }];
  const dialog = page.getByRole("dialog", { name: "Validation detail" });
  const body = dialog.locator("div.overflow-y-auto");
  const openNewest = async () => {
    await openFirstValidation(page);
    await settle(page);
    await page.getByTitle("Open this episode's full detail").last().click();
    await settle(page);
  };
  const expectTableInView = async (what: string, every: boolean) => {
    expect(await body.evaluate((el) => el.scrollTop), `${what}: body not scrolled`).toBe(0);
    const rows = dialog.getByTestId("vd-row");
    await expect(rows.first(), `${what}: first row`).toBeInViewport({ ratio: 1 });
    if (every) {
      for (const r of await rows.all()) await expect(r, `${what}: every row`).toBeInViewport({ ratio: 1 });
      await expect(dialog.getByTestId("vd-plot"), `${what}: plot`).toBeInViewport({ ratio: 1 });
    }
  };
  const box = async (l: Locator) => (await l.boundingBox())!;

  // 5-target recorded episode (screen 24's).
  const { backend } = await openSessions(page, {});
  await openNewest();
  for (const size of SIZES) {
    await page.setViewportSize(size);
    await settle(page, 300);
    const what = `5-target ${size.width}x${size.height}`;
    await expectTableInView(what, size.width === 1440);
    const row = await box(dialog.getByTestId("vd-row").first());
    const copy = await box(dialog.getByRole("button", { name: /Copy table/ }));
    expect(copy.x, `${what}: Copy table inside the table column`).toBeGreaterThanOrEqual(row.x - 0.5);
    expect(copy.x + copy.width, `${what}: Copy table inside the table column`).toBeLessThanOrEqual(row.x + row.width + 0.5);
  }
  // At 640 px the plot wraps below the table: the table comes first.
  await page.setViewportSize({ width: 640, height: 720 });
  await settle(page, 300);
  const firstRow = await box(dialog.getByTestId("vd-row").first());
  expect(firstRow.y + firstRow.height, "640x720: first row above the plot").toBeLessThanOrEqual((await box(dialog.getByTestId("vd-plot"))).y + 0.5);
  // Accuracy sits beside the widest target label, not across the free width (text, not cell, edges).
  await page.setViewportSize(SIZES[0]);
  await settle(page, 300);
  const textGap = await dialog.evaluate((d) => {
    const text = (e: Element) => {
      const r = document.createRange();
      r.selectNodeContents(e);
      return r.getBoundingClientRect();
    };
    const header = Array.from(d.querySelectorAll(".row-list > .row:first-child > span"));
    const named = (t: string) => header.find((s) => s.textContent?.trim() === t)!;
    const targets = [named("Target"), ...Array.from(d.querySelectorAll('[data-testid="vd-row"] > span:first-child'))];
    return text(named("Accuracy")).left - Math.max(...targets.map((e) => text(e).right));
  });
  expect(textGap, "1440x900: Accuracy text beside the widest target label").toBeLessThanOrEqual(24);
  await page.keyboard.press("Escape");
  await settle(page);
  await page.keyboard.press("Escape");
  await settle(page);

  // 9-grid recorded episode, then the same with a portrait surface.
  for (const portrait of [false, true]) {
    backend.s.validationEpisodes = () => {
      const e = fx.plotDegreesEpisode();
      if (portrait) Object.assign(e.surface, { width_mm: 210, height_mm: 297 });
      return [...fx.validationEpisodes(), e];
    };
    await page.setViewportSize(SIZES[0]);
    await openNewest();
    for (const size of SIZES) {
      await page.setViewportSize(size);
      await settle(page, 300);
      const what = `9-grid${portrait ? " portrait" : ""} ${size.width}x${size.height}`;
      await expectTableInView(what, false);
      if (!portrait) continue;
      const g = await plotGeometry(page);
      expect(g.svg.h, `${what}: plot height capped`).toBeLessThanOrEqual(0.4 * size.height + 0.5);
      expectGlyphsInside(g, what);
      const d = (a: PlotEl, b: PlotEl) => Math.hypot(a.cx - b.cx, a.cy - b.cy);
      const aspect = d(g.markers.A, g.markers.F) / d(g.markers.A, g.markers.B);
      expect(Math.abs(aspect / (297 / 210) - 1), `${what}: surface aspect kept`).toBeLessThanOrEqual(0.02);
    }
    await page.keyboard.press("Escape");
    await settle(page);
    await page.keyboard.press("Escape");
    await settle(page);
  }
});

test("validation detail: live detail shows the table at the default window", async ({ page }) => {
  const { backend } = await goLive(page, {
    validationResult: { verdict: "points_step_short", warnings: [NOD_INFERRED, SHORT_STEP] },
  });
  await holdToasts(page, true);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await page.setViewportSize({ width: 960, height: 720 });
  await holdToasts(page, false);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  expect(await dialog.locator("div.overflow-y-auto").evaluate((el) => el.scrollTop)).toBe(0);
  await expect(dialog.getByTestId("vd-row").first()).toBeInViewport({ ratio: 1 });
  // The warnings the headline does not say: there, folded.
  const warnings = dialog.getByTestId("episode-warnings");
  await expect(warnings).toHaveCount(1);
  await expect(warnings).not.toHaveAttribute("open");
  await expect(dialog.getByTestId("episode-verdict-given"), "live: no written verdict").toHaveCount(0);
});

// Trust is the backend's (`EpisodeVerdict::matches_trusted`), shipped on
// every answer; the GUI holds no rule. The verdicts come from core's table.
test("every verdict's rings follow the backend's trust", async ({ page }) => {
  const { backend } = await goLive(page);
  for (const verdict of fx.VERDICTS) {
    backend.s.validationResult = { verdict, warnings: [] };
    await startEpisode(page);
    await completeEpisode(page, backend);
    await showEpisode(page);
    await expect(ringsIn(page, "unreliable"), verdict).toHaveCount(fx.trust(verdict).matches_trusted ? 0 : 5);
  }
});

test("recorded detail tiles follow the backend's trust", async ({ page }) => {
  // Beyond reach with a miss and a median over the threshold, as core can
  // score it: trusted, both tiles would be toned, so untoned tiles show the
  // modal reads the backend's trust.
  // ep-far: 4/5 matched, median over its 1.0 deg threshold, closest targets too close.
  await openSessions(page, { validationEpisodes: () => fx.validationEpisodes("beyond_reach_missed") });
  await openFirstValidation(page);
  await settle(page);
  const row = (word: string) => page.getByTitle("Open this episode's full detail").filter({ has: badges(page).filter({ hasText: word }) });
  const dialog = page.getByRole("dialog");
  const judged = ["ok", "warn", "bad"];
  await row("too far").click();
  await settle(page);
  for (const tile of ["tile-matched", "tile-median-acc"]) {
    const tone = await dialog.getByTestId(tile).getAttribute("data-tone");
    expect(judged, `${tile}: ${tone}`).not.toContain(tone);
  }
  // No remedy rests on chance matches.
  await expect(dialog.getByText(/Consider recalibrating/)).toHaveCount(0);
  await expect(dialog.getByText(/Check the unmatched targets/)).toHaveCount(0);
  // The keys follow trust too.
  const keys = await expectKeys(page, "too far");
  expect(keys).toContain("unreliable");
  expect(keys).not.toContain("pass");
  await page.keyboard.press("Escape");
  await settle(page);
  await openFirstValidation(page);
  await settle(page);
  await row("partial").first().click();
  await settle(page);
  // The matched count is the verdict row's; its tile is never judged.
  await expect(dialog.getByTestId("tile-matched")).toHaveAttribute("data-tone", "neutral");
});

// The matched count has one owner, the verdict row. Scope: the header
// region (episode-verdict, the stat tiles, episode-conditions, episode-timing);
// plot and table per-target tones are tested on their own.
test("one owner for the matched count", async ({ page }) => {
  const device = { ...fx.deviceMetrics("Neon A", false), accuracy_threshold_deg: 0.5 };
  const { backend } = await goLive(page, {
    validationResult: { verdict: "some_unmatched", warnings: [], conditions: ["some_unmatched", "accuracy_over_threshold"], device },
  });
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await page.getByRole("button", { name: /full detail/ }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByTestId("episode-verdict")).toHaveAttribute("data-tone", "bad");
  for (const tile of ["tile-matched", "tile-data-loss", "tile-fixations"]) await expect(dialog.getByTestId(tile), tile).toHaveAttribute("data-tone", "neutral");
  await expect(dialog.getByTestId("tile-median-acc")).toHaveAttribute("data-tone", "warn");
  await expect(dialog.locator('dl [data-tone="bad"]'), "no rose stat tile").toHaveCount(0);
  // The notice holds only the accuracy line: amber like its tile.
  const notice = dialog.getByTestId("episode-conditions");
  await expect(notice).toContainText(OVER);
  await expect(notice).toHaveAttribute("data-tone", "warn");
  await conditionsBeforeTiming(page);
  const timing = dialog.getByTestId("episode-timing");
  expect(["ok", "warn", "neutral"]).toContain(await timing.getAttribute("data-tone"));
  await expect(timing.locator('[data-tone="bad"]')).toHaveCount(0);
  // The sentence carries the timing word; no chip repeats it.
  await expect(timing.getByTestId("episode-timing-chip")).toHaveCount(0);
  await expect(timing.locator("p").first()).toHaveText(/^Timing /);
});

// The viewBox fit holds for a monospace up to 0.7 em. Plot text widened
// to 0.75 em on any host font; I's capped number made wide enough (10 chars)
// that the 2 x GAP pad cannot absorb an estimate below 0.7 em.
test("validation detail: plot text fits a wider monospace", async ({ page }) => {
  const wide = fx.plotDegreesEpisode();
  wide.device.targets = wide.device.targets.map((t) => (t.label === "I" ? { ...t, acc_deg: 100000 } : t));
  const { backend } = await openSessions(page, { validationEpisodes: () => [...fx.validationEpisodes(), wide] });
  const openNewest = async () => {
    await openFirstValidation(page);
    await settle(page);
    await page.getByTitle("Open this episode's full detail").last().click();
    await settle(page);
  };
  const widenAndCheck = async (what: string) => {
    const advance = await page.getByTestId("vd-plot").evaluate((svg) => {
      const fs = Number(svg.querySelector('[data-testid="vd-label"]')!.getAttribute("font-size"));
      const probe = document.createElementNS("http://www.w3.org/2000/svg", "text");
      probe.setAttribute("font-family", "monospace");
      probe.setAttribute("font-size", String(fs));
      probe.textContent = "0000000000";
      svg.append(probe);
      const base = probe.getComputedTextLength() / 10 / fs;
      probe.remove();
      for (const t of Array.from(svg.querySelectorAll<SVGTextElement>('[data-testid="vd-acc-text"], [data-testid="vd-label"]'))) t.style.letterSpacing = `${0.75 - base}em`;
      const a = svg.querySelector<SVGTextElement>('[data-testid="vd-acc-text"]')!;
      return a.getComputedTextLength() / (a.textContent ?? "").trim().length / fs;
    });
    expect(advance, `${what}: widened advance`).toBeGreaterThanOrEqual(0.74);
    const g = await plotGeometry(page);
    for (const [l, lb] of Object.entries(g.labels)) expect(lb.baseline!, `${what}: ${l} label baseline above its ring`).toBeLessThanOrEqual(g.rings[l].y + 0.5);
    expectGlyphsInside(g, what);
  };
  await openNewest();
  // Premise, checked first: a shorter I text would let the pad pass a too-narrow estimate.
  await expect(
    page.getByTestId("vd-plot").locator('[data-testid="vd-acc-text"][data-label="I"]').first(),
    "premise: I's capped number at least 10 chars",
  ).toHaveText(/^\s*\S{10,}\s*$/);
  await widenAndCheck("9-grid");
  await page.keyboard.press("Escape");
  await settle(page);
  backend.s.validationEpisodes = () => [...fx.validationEpisodes(), fx.plotCapEpisode()];
  await openNewest();
  await widenAndCheck("monitor");
});

// An old recording's coincident targets (the app refuses under 1 mm) draw no plot, so no dot reads pass;
// exactly 1 mm, binary-exact (128 and 129 mm on 512), still plots.
test("validation detail: coincident targets draw no plot", async ({ page }) => {
  const withQAt = (qx: number) => () => {
    const e = fx.plotTightEpisode();
    e.surface.width_mm = 512;
    const p = e.surface.validation_targets.find((t) => t.label === "P")!;
    p.x_norm = 0.25;
    e.surface.validation_targets = e.surface.validation_targets.map((t) => (t.label === "Q" ? { ...t, x_norm: qx, y_norm: p.y_norm } : t));
    return [...fx.validationEpisodes(), e];
  };
  const { backend } = await openSessions(page, { validationEpisodes: withQAt(0.25) });
  const dialog = page.getByRole("dialog", { name: "Validation detail" });
  const openNewest = async () => {
    await openFirstValidation(page);
    await settle(page);
    await page.getByTitle("Open this episode's full detail").last().click();
    await settle(page);
  };
  await openNewest();
  await expect(dialog.getByTestId("vd-plot")).toHaveCount(0);
  await expect(dialog.getByTestId("vd-dot")).toHaveCount(0);
  const none = dialog.getByTestId("vd-plot-none");
  await expect(none).toHaveText("Targets closer than 1 mm: no plot. The table has every number.");
  await expect(none).toHaveAttribute("data-tone", "neutral");
  await expect(dialog.getByTestId("vd-row")).toHaveCount(3);
  for (const l of ["P", "Q", "N"]) await expect(dialog.locator(`[data-testid="vd-row"][data-label="${l}"]`), `${l} row`).toBeVisible();
  await page.keyboard.press("Escape");
  await settle(page);
  backend.s.validationEpisodes = withQAt(0.25 + 1 / 512);
  await openNewest();
  await expect(dialog.getByTestId("vd-plot")).toBeVisible();
  await expect(dialog.getByTestId("vd-plot-none")).toHaveCount(0);
});

test("a too-far validation leaves Stop warning", async ({ page }) => {
  const { backend } = await goLive(page);
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves this recording without a usable validation.");
  backend.s.validationResult = { verdict: "beyond_layout_reach", warnings: [] };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await settle(page, 1500);
  await expect(noValidationLine(page)).toHaveText("Stopping now leaves this recording without a usable validation.");
  backend.s.validationResult = { verdict: "all_matched", warnings: [] };
  await startEpisode(page);
  await completeEpisode(page, backend);
  await settle(page, 1500);
  await expect(noValidationLine(page)).toHaveCount(0);
});

// The mock never answers what core cannot: none_matched scores no match.
test("the mock's none_matched is not usable", async ({ page }) => {
  const { backend } = await goLive(page);
  backend.s.validationResult = { verdict: "none_matched", warnings: [] };
  const res = (await backend.handle("validation_complete", { episodeId: "ep-mock" })) as { usable: boolean; matches_trusted: boolean; device: { median_n: number } };
  expect(res.usable).toBe(false);
  expect(res.matches_trusted).toBe(true);
  expect(res.device.median_n).toBe(0);
});

// A measured device on none_matched is where a TS usable rule went wrong.
test("mock trust is the catalogue answer per verdict", async ({ page }) => {
  const { backend } = await goLive(page);
  for (const verdict of fx.VERDICTS) {
    backend.s.validationResult = { verdict, warnings: [], device: fx.deviceMetrics("Neon A", true) };
    const res = (await backend.handle("validation_complete", { episodeId: "ep-mock" })) as { usable: boolean; matches_trusted: boolean };
    const e = fx.everyVerdictEpisodes().find((x) => x.verdict === verdict);
    expect(e, verdict).toBeDefined();
    expect({ usable: res.usable, matches_trusted: res.matches_trusted }, verdict).toEqual({ usable: e!.usable, matches_trusted: e!.matches_trusted });
  }
});

test("an uncatalogued verdict makes the mock throw", async ({ page }) => {
  const { backend } = await goLive(page);
  // No conditions: only trust() can see the verdict, so its refusal alone is tested.
  backend.s.validationResult = { verdict: "lag_missing" as EpisodeVerdict, warnings: [], conditions: [], condition_notes: [] };
  await expect(backend.handle("validation_complete", { episodeId: "ep-mock" })).rejects.toThrow(/lag_missing/);
});

// One status-colour vocabulary (`app/lib/tone.ts`). A site names its
// tone in `data-tone` and the class role it took in `data-tone-role`; these
// specs read the colours the browser computes, never the class names.

test("validation detail data loss names samples missing from the stream", async ({ page }) => {
  // ep-2: the 200 Hz bad fixture, a fifth of its device-time grid missing from the stream.
  await openSessions(page);
  await openFirstValidation(page);
  await settle(page);
  await page.getByTitle("Open this episode's full detail").filter({ has: badges(page).filter({ hasText: "partial" }) }).first().click();
  await settle(page);
  const tile = page.getByRole("dialog").getByTestId("tile-data-loss");
  await expect(tile).toHaveText(/29\.8%/);
  const title = (await tile.getAttribute("title")) ?? "";
  expect(title).toContain("missing from the stream 20");
  expect(title).toContain("measured 200 Hz");
});
