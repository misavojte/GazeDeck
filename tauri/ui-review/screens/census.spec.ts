// The harness's own censuses on synthetic pages: tab walk names, one DOM path routine, spinners
// of both motion passes. And one census across the GUI's screens: section labels.
import { test, expect, open, watchMock, managerRow, sessionsTab } from "./gui";
import type { Locator } from "@playwright/test";
import * as fx from "../fixtures";
import { paints, contrast, composite } from "./paint";
import { domPath, motionCensus, motionProblems, rowOrderOn, settle, tabWalk, type TabStop } from "../capture";
import { flaggedCell } from "../teardown";
import { AA_NOISE, decodePng, pixelDiff } from "../png";

const LONG = "Export every recording of this study for gazeMapper into its folder";

test("tab walk: names stops as assistive tech hears them", async ({ page }) => {
  await page.setContent(`
    <button id="b1" title="Tooltip words">Visible text</button>
    <span id="lbl">Referenced name</span><button id="b2" aria-labelledby="lbl">ignored content</button>
    <div><button id="b3">${LONG}</button></div>
    <div><button id="b4">Before</button></div>
    <button id="b5">Removed later</button>
    <div id="p6"><button id="b6">Stable after a shift</button></div>
    <button id="b7">Last</button>
    <script>
      // Mid-walk: b4's text changes and b5 leaves; on b7 a sibling lands before b6's parent (b6's path shifts).
      document.getElementById("b6").addEventListener("focus", () => {
        document.getElementById("b4").textContent = "After";
        document.getElementById("b5").remove();
      });
      document.getElementById("b7").addEventListener("focus", () => {
        document.body.insertBefore(document.createElement("div"), document.getElementById("p6"));
      });
    </script>`);
  const walk = await tabWalk(page);
  const by = (name: string) => walk.stops.find((s) => s.name === name);
  expect(walk.stops.map((s) => s.name)).toEqual(["Visible text", "Referenced name", LONG, "Before", "Removed later", "Stable after a shift", "Last"]);
  expect(by("Visible text")?.description, "title is the description once content names it").toBe("Tooltip words");
  expect(LONG.length).toBeGreaterThan(60);
  expect(by(LONG)?.flag).toBe("long");
  expect(by("Before")?.flag).toBe("changing");
  const gone = by("Removed later")!;
  expect(gone.gone).toBe(true);
  expect(gone.flag).toBeUndefined();
  for (const n of ["Visible text", "Referenced name", "Stable after a shift", "Last"]) expect(by(n)?.flag, n).toBeUndefined();
  // INDEX counts flagged stops, gone ones never.
  expect(flaggedCell({ tabOrder: walk.stops })).toBe("2");
  const stop = (over: Partial<TabStop>): TabStop => ({ ...walk.stops[0], ...over });
  expect(flaggedCell({ tabOrder: [stop({ flag: "long" }), stop({ flag: "changing" }), stop({ gone: true, flag: undefined }), stop({})] })).toBe("2");
  expect(flaggedCell({})).toBe("not walked");
});

test("censuses agree on a node's path", async ({ page }) => {
  const row = (cell: string, n: number) => `<div style="display:flex;gap:8px"><button>${cell}</button><span>${n}</span></div>`;
  await page.setContent(`
    <style>@keyframes spin { to { transform: rotate(360deg) } } #spin { animation: spin 1s linear infinite }</style>
    <div id="list">${row("Alpha", 1)}${row("Beta", 2)}<div style="display:flex;gap:8px"><button id="cell">Gamma<svg id="spin" data-wait width="16" height="16"><circle cx="8" cy="8" r="4"/></svg></button><span>3</span></div></div>`);
  // html > [head, body]; style lands in head, #list is body's first child.
  const [list, cell, spin] = ["1/0", "1/0/2/0", "1/0/2/0/0"];
  expect(await domPath(page.locator("#list"))).toBe(list);
  expect(await domPath(page.locator("#cell"))).toBe(cell);
  expect(await domPath(page.locator("#spin"))).toBe(spin);
  const rows = await rowOrderOn(page);
  expect(rows.measured.map((m) => m.container), "row census").toContain(list);
  const motion = await motionCensus(page);
  expect(motion.infinite.map((e) => e.path), "motion census").toContain(spin);
  const walk = await tabWalk(page);
  expect(walk.stops.map((s) => s.path), "tab walk").toContain(cell);
});

test("motion census: checks spinners of both passes", async ({ page }) => {
  // Text exists only while reduce matches: the no-preference pass never sees it.
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setContent(`
    <style>
      @keyframes spin { to { transform: rotate(360deg) } }
      #big { animation: spin 1s linear infinite }
      @media (prefers-reduced-motion: reduce) { #big { animation: none } }
    </style>
    <span id="only-reduced" data-wait></span>
    <svg id="big" data-wait width="70" height="70"><circle cx="35" cy="35" r="30" fill="none" stroke="black"/></svg>
    <script>
      const mq = matchMedia("(prefers-reduced-motion: reduce)");
      const show = () => { document.getElementById("only-reduced").textContent = mq.matches ? "Loading" : ""; };
      mq.addEventListener("change", show);
      show();
    </script>`);
  const problems = motionProblems(await motionCensus(page));
  const big = await domPath(page.locator("#big"));
  expect(problems.filter((p) => p.includes("holds text")), problems.join("\n")).toHaveLength(1);
  // Still under reduce (70 px), turned under no preference (wider): one spinner, listed once.
  expect(problems.filter((p) => p.includes("over 64 x 64") && p.endsWith(` at ${big}`)), problems.join("\n")).toHaveLength(1);
});

test("screen compare: noise is no change, a real step reports pixel count and box", async ({ page }) => {
  await page.setContent(`<div style="width:40px;height:20px;background:rgb(10,200,30);border-radius:8px"></div>`);
  const shot = decodePng(await page.screenshot({ clip: { x: 0, y: 0, width: 40, height: 20 } }));
  expect([shot.width, shot.height]).toEqual([40, 20]);
  const mid = (10 * 40 + 20) * shot.channels;
  expect([...shot.data.slice(mid, mid + 3)]).toEqual([10, 200, 30]);
  // A 3x2 block at (x, y) = (17, 9), one channel stepped per pixel.
  const nudged = (step: number) => {
    const data = shot.data.slice();
    for (let y = 9; y < 11; y++) for (let x = 17; x < 20; x++) data[(y * 40 + x) * shot.channels + 1] += step;
    return { ...shot, data };
  };
  expect(pixelDiff(shot, nudged(AA_NOISE))).toBeNull();
  expect(pixelDiff(shot, nudged(AA_NOISE + 1))).toEqual({ px: 6, x: 17, y: 9, w: 3, h: 2 });
  expect(pixelDiff(shot, { ...shot, width: 20, height: 40 })).toEqual({ size: "40x20 -> 20x40" });
  // Same pixels, RGBA base against RGB new: no change, never a same-size "size" change.
  const [rgba, rgb] = [new Uint8Array(40 * 20 * 4), new Uint8Array(40 * 20 * 3)];
  for (let p = 0; p < 40 * 20; p++) {
    const px = shot.data.subarray(p * shot.channels, p * shot.channels + 3);
    rgba.set([...px, 255], p * 4);
    rgb.set(px, p * 3);
  }
  expect(pixelDiff({ ...shot, channels: 4, data: rgba }, { ...shot, channels: 3, data: rgb })).toBeNull();
});

// Every section label renders through `SectionLabel`: one size, weight, spacing and colour on every screen, readable
// on every background, and each site keeps its own element (label labels its field, headings keep their level).
test("section labels share one look on every screen", async ({ page }) => {
  const { backend } = await open(page, { recordings: [...fx.recordings(fx.profileReading, 2), ...fx.orphanRecordings()] });
  watchMock(backend);
  const looks: string[] = [];
  const census = async (scope: Locator, where: string, min: number) => {
    await settle(page, 300);
    const labels = scope.locator("[data-section-label]");
    const got = await labels.evaluateAll((els) =>
      els.map((e) => {
        const cs = getComputedStyle(e);
        return {
          shown: e.getClientRects().length > 0,
          text: (e.textContent ?? "").trim(),
          look: [cs.fontSize, cs.fontWeight, cs.letterSpacing, cs.color].join(" | "),
          unlabelled: e instanceof HTMLLabelElement && e.control === null,
        };
      }),
    );
    const painted = await paints(labels);
    // `paints` keeps only rendered elements, in order.
    const shown = got.filter((g) => g.shown).map((g, i) => ({ ...g, paint: painted[i] }));
    expect(shown.length, `${where}: section labels shown`).toBeGreaterThanOrEqual(min);
    for (const g of shown) {
      looks.push(`${g.look}  <- ${where}: ${g.text}`);
      expect(g.unlabelled, `${where}: ${g.text} labels no field`).toBe(false);
      const ratio = contrast(composite(g.paint.fg, g.paint.under), g.paint.under);
      expect(ratio, `${where}: ${g.text} contrast`).toBeGreaterThanOrEqual(4.5);
    }
  };
  /** Field values keep the input's own face: only the label text is restyled. */
  const plainInputs = async (scope: Locator, where: string) => {
    const faces = await scope.locator("input[type=text], input[type=number]").evaluateAll((els) =>
      els.map((e) => [getComputedStyle(e).fontWeight, getComputedStyle(e).letterSpacing]),
    );
    expect(faces.length, `${where}: inputs`).toBeGreaterThan(0);
    for (const f of faces) expect(f, `${where}: input weight, spacing`).toEqual(["400", "normal"]);
  };

  // Analyse: recordings of profiles not on this computer.
  await sessionsTab(page).click();
  await census(page.getByTestId("orphaned-recordings"), "orphaned recordings", 1);
  await page.locator('[data-mode="record"]').click();
  await expect(page.locator("#session-id-input")).toBeVisible();
  await census(page.locator("body"), "start card", 2);

  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  const help = page.getByRole("dialog");
  await census(help, "troubleshooting", 2);
  await page.keyboard.press("Escape");
  await expect(help).toHaveCount(0);

  await page.locator("[data-profile-chip]").click();
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "View details", exact: true }).click();
  await census(page.getByRole("dialog", { name: "Profile details" }), "inspector", 2);
  await page.keyboard.press("Escape");
  await settle(page);
  if (!(await page.getByRole("dialog", { name: "Study profile picker" }).isVisible())) await page.locator("[data-profile-chip]").click();
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Next" }) });
  await census(editor, "editor Name", 1);
  await plainInputs(editor, "editor Name");
  const next = async (heading: string | RegExp) => {
    await editor.getByRole("button", { name: "Next" }).click();
    await expect(editor.getByRole("heading", { name: heading }).first()).toBeVisible();
  };
  await next("Surfaces");
  // Two surfaces: the side preview names the one shown, on the slate-100 aside.
  await expect(editor.getByText(/^\s*Preview ·/)).toBeVisible();
  await census(editor, "editor Surfaces", 2);
  await plainInputs(editor, "editor Surfaces");
  await next("Tag layout");
  await census(editor, "editor Tags", 1);
  await expect(editor.getByRole("heading", { level: 4 }), "Tags: placed tags heading").not.toHaveCount(0);
  await next("Validation targets");
  await census(editor, "editor Targets", 1);
  await expect(editor.getByRole("heading", { level: 4 }), "Targets: placed targets heading").not.toHaveCount(0);
  await page.keyboard.press("Escape");
  const discard = page.getByRole("button", { name: "Discard draft", exact: true });
  if (await discard.isVisible()) await discard.click();
  await expect(editor).toHaveCount(0);
  if (await page.getByRole("dialog").count()) await page.keyboard.press("Escape");

  // Live: device list and session controls.
  await page.locator("#session-id-input").fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  const aside = page.locator("aside");
  await census(aside, "live aside", 3);
  // Labels holding an inline device or count stay one line: flex, children on the label's top.
  const inline = aside.locator("[data-section-label]").filter({ has: page.locator("h2") });
  expect(await inline.count(), "session controls labels").toBeGreaterThanOrEqual(1);
  for (const l of await inline.all()) {
    const row = await l.evaluate((el) => ({
      display: getComputedStyle(el).display,
      top: el.getBoundingClientRect().top,
      tops: Array.from(el.children).map((c) => c.getBoundingClientRect().top),
    }));
    expect(row.display, "session controls label display").toBe("flex");
    for (const t of row.tops) expect(Math.abs(t - row.top), "session controls label child on its top").toBeLessThanOrEqual(2);
  }

  expect(new Set(looks.map((l) => l.split("  <- ")[0])).size, `one look:\n${looks.join("\n")}`).toBe(1);
});
