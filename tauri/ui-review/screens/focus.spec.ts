import { test, expect, watchMock, watchedMock, open, floatStack, goLive, sessionsTab, startButton, openSessions, openThresholds, runDone, toastLine, toastRows, pushToast, clearToasts, dialog, stopOf, expectReached } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { domPath, settle, tabWalk, focusStop, type TabWalk } from "../capture";
import * as fx from "../fixtures";
import { NARROW } from "../fixtures";
import { textBox } from "./geometry";

/** Every judged stop of a walk passes, and the walk came back to its start. */
function expectRings(walk: TabWalk, where: string) {
  expect(walk.capped, `${where}: Tab never came back to the first stop`).toBe(false);
  expect(walk.stops.length, `${where}: no tab stop`).toBeGreaterThan(0);
  const bad = walk.stops.filter((s) => !s.focusVisible).map((s) => `#${s.n} ${s.element} "${s.name}": ${s.ring}`);
  expect(bad, `${where}: stops without a 2 px, 3:1, unclipped focus ring`).toEqual([]);
}

/** The dark telemetry strip sets its own light ring: brand on slate-950 is
 *  3.5:1, so the 3:1 floor alone could not tell that the override is gone. */
async function expectLightStripRing(page: Page, walk: TabWalk) {
  const toggle = page.getByRole("button", { name: "Charts", exact: true });
  const s = await expectReached(walk, toggle, "telemetry fold toggle");
  expect(s.contrast!, `telemetry fold toggle ring ${s.ring}: the strip's light --focus-ring`).toBeGreaterThanOrEqual(7);
  // The inset ring is at most 4 px deep: text kept further in leaves no glyph among the sampled ring pixels.
  const t = await textBox(toggle);
  const box = (await toggle.boundingBox())!;
  const b = { left: box.x, right: box.x + box.width, top: box.y, bottom: box.y + box.height };
  const inset = Math.min(t.left - b.left, b.right - t.right, t.top - b.top, b.bottom - t.bottom);
  expect(inset, "telemetry fold toggle: text clear of its focus ring").toBeGreaterThanOrEqual(4);
}

interface RingScreen {
  name: string;
  title?: string;
  size?: { width: number; height: number };
  setup: (page: Page) => Promise<void>;
  check?: (page: Page, walk: TabWalk) => Promise<void>;
}

/** WCAG 2.4.3: in a session row, Tab follows reading order: line 1's
 *  folder, then line 2's chips left to right. */
const sessionRowOrder: RingScreen["check"] = async (page, walk) => {
  const row = page.locator("[data-session-row]").first();
  const order: [string, Locator][] = [
    ["details", row.locator("[data-disclosure]")],
    ["select", row.locator("[data-include]")],
  ];
  const ns: number[] = [];
  for (const [what, loc] of order) ns.push((await expectReached(walk, loc, `session row ${what}`)).n);
  for (let i = 1; i < ns.length; i++) {
    expect(ns[i], `session row: ${order[i][0]} (stop ${ns[i]}) must follow ${order[i - 1][0]} (stop ${ns[i - 1]})`).toBeGreaterThan(ns[i - 1]);
  }
};

const profileEditor: RingScreen["setup"] = async (page) => {
  watchMock((await open(page)).backend);
  await page.locator("[data-profile-chip]").click();
  await page.getByRole("button", { name: "New profile" }).click();
  await settle(page);
};

const profileEditorDialog: RingScreen["check"] = async (page, walk) => {
  // The picker stays open under the editor: name the editor.
  const dialog = page.getByRole("dialog", { name: "New study profile", exact: true });
  await expectReached(walk, dialog.getByRole("button", { name: "Close" }), "09 dialog Close");
  await expectReached(walk, dialog.getByRole("button", { name: "Cancel" }), "09 dialog Cancel");
  // The footer primary is disabled, so not a stop, until the profile has a name.
  await dialog.getByRole("textbox", { name: "Name" }).fill("Ring study");
  await settle(page, 200);
  const named = await tabWalk(page);
  expectRings(named, "09 with a name");
  const primary = dialog.getByRole("button").last();
  await expect(primary).toBeEnabled();
  await expectReached(named, primary, `09 dialog footer primary "${(await primary.textContent())?.trim()}"`);
};

const troubleshoot: RingScreen["setup"] = async (page) => {
  watchMock((await open(page, { devices: [] })).backend);
  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  await settle(page);
};

const troubleshootDialog: RingScreen["check"] = async (page, walk) => {
  await expectReached(walk, dialog(page).getByRole("button", { name: "Close" }), "06 dialog Close");
  await expectReached(walk, dialog(page).getByRole("button", { name: "Connect" }), "06 dialog Connect");
  // The page behind the dialog is inert: Tab never reaches it.
  const behind = await stopOf(walk, page.getByRole("banner").getByRole("button").first());
  expect(behind, "the TopBar behind the dialog is not a tab stop").toBeUndefined();
  expect(walk.stops.some((s) => s.covered), "no stop is marked covered").toBe(false);
};

const RING_SCREENS: RingScreen[] = [
  {
    name: "01-first-launch",
    setup: async (page) => {
      watchMock((await open(page, { profiles: [], activeProfileId: null, recordings: [] })).backend);
    },
  },
  {
    name: "03-ready",
    setup: async (page) => {
      watchMock((await open(page)).backend);
      await page.locator("#session-id-input").fill("P15");
      await settle(page);
    },
  },
  {
    name: "04-ready-blocked",
    setup: async (page) => {
      watchMock((
        await open(page, {
          devices: [{ ...fx.neon, reachable: false, unreachable_for_s: 42 }, { ...fx.g3 }],
          broadcaster: fx.broadcasterBindError,
          freeDiskBytes: 1.2 * 1024 ** 3,
        })
      ).backend);
      await page.locator("#session-id-input").fill("P14");
      await settle(page);
    },
    // A blocked Start stays focusable.
    check: async (page, walk) => {
      await expectReached(walk, startButton(page), "blocked Start");
    },
  },
  {
    name: "03b-ready-broadcast",
    setup: async (page) => {
      watchMock((await open(page, { profiles: [fx.broadcastOnlyProfile], activeProfileId: fx.broadcastOnlyProfile.id })).backend);
      await settle(page);
    },
    check: async (page, walk) => {
      await expectReached(walk, page.getByRole("button", { name: /Start broadcast/ }), "broadcast Start");
    },
  },
  { name: "06-troubleshoot", title: "every tab stop shows a 2 px focus ring with 3:1 contrast: 06-troubleshoot", setup: troubleshoot, check: troubleshootDialog },
  // At 1024x700 the dialog reaches past the card's scroller it is mounted
  // in; its fixed backdrop escapes that scroller, so nothing is clipped.
  { name: "06-troubleshoot-narrow", size: NARROW, setup: troubleshoot, check: troubleshootDialog },
  {
    name: "07-profile-manager",
    setup: async (page) => {
      watchMock((await open(page)).backend);
      await page.locator("[data-profile-chip]").click();
      await settle(page);
    },
    check: async (page, walk) => {
      await expectReached(walk, dialog(page).getByRole("button", { name: "Close" }), "07 dialog Close");
      await expectReached(walk, dialog(page).getByRole("button", { name: "New profile" }), "07 dialog New profile");
    },
  },
  { name: "09-profile-editor-new", title: "every tab stop shows a 2 px focus ring with 3:1 contrast: 09-profile-editor-new", setup: profileEditor, check: profileEditorDialog },
  { name: "09-profile-editor-new-narrow", size: NARROW, setup: profileEditor, check: profileEditorDialog },
  {
    name: "11-live",
    setup: async (page) => {
      await goLive(page);
    },
    check: expectLightStripRing,
  },
  {
    name: "11f-live-broadcast",
    setup: async (page) => {
      await goLive(page, { profiles: [fx.broadcastOnlyProfile], activeProfileId: fx.broadcastOnlyProfile.id });
    },
    check: expectLightStripRing,
  },
  {
    name: "12-live-telemetry",
    setup: async (page) => {
      await goLive(page);
      await page.getByRole("button", { name: "Charts", exact: true }).click();
      await settle(page, 800);
    },
    check: expectLightStripRing,
  },
  {
    name: "13-live-degraded",
    setup: async (page) => {
      const { backend } = await goLive(page);
      backend.s.live = () => fx.liveDegraded();
      backend.s.degradedWindow = true;
      await backend.emit("device:live_state", { device_id: 1, state: fx.liveDegraded() });
      await backend.emit("device:window", fx.windowEvent(1, fx.FIXED_NOW_S, true));
      await backend.emit("device:log", { device_id: 1, level: "WARN", message: "video stream ended: RTSP read timed out (attempt 2)", topic: "link" });
      await settle(page, 1500);
    },
    check: async (page, walk) => {
      // No toast for a link line: the degraded screen's own stop is the pose-refused help.
      await expectReached(walk, page.getByTestId("pose-refused-panel").locator("summary"), "pose-refused help");
    },
  },
  {
    // A two-line toast in the line, then its list scrolled to the end.
    name: "13-live-two-line-toast",
    size: NARROW,
    setup: async (page) => {
      await goLive(page);
      await clearToasts(page);
      const long = `Neon A: ${"the scene stream reconnects after a read timeout and the recording keeps running ".repeat(2)}end`;
      for (let i = 0; i < 11; i++) await pushToast(page, i % 3 === 2 ? "error" : "warn", `${i + 1}: ${long}`, true);
      await pushToast(page, "error", long, true);
      await settle(page, 300);
    },
    check: async (page, walk) => {
      expect((await toastLine(page).locator("[data-toast-text]").boundingBox())!.height, "a two-line toast").toBeGreaterThan(20);
      await expectReached(walk, toastLine(page), "two-line toast line button");
      // The list closes when focus leaves it, so its rows are walked from
      // the line button: Enter opens it, Tab goes down every row.
      await toastLine(page).focus();
      await page.keyboard.press("Enter");
      await expect(toastRows(page)).toHaveCount(12);
      const list = page.locator("[data-toast-list]");
      expect(await list.evaluate((el) => el.scrollHeight > el.clientHeight), "the list scrolls").toBe(true);
      for (let i = 0; i < 12; i++) {
        await page.keyboard.press("Tab");
        await expect(toastRows(page).nth(i)).toBeFocused();
        const s = (await focusStop(page))!;
        expect(s.focusVisible, `list row ${i + 1}: ${s.ring}`).toBe(true);
      }
    },
  },
  {
    name: "14-live-validation",
    setup: async (page) => {
      await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
      await page.getByRole("button", { name: "Start validation" }).click();
      await settle(page, 1200);
    },
    check: async (page, walk) => {
      await expectReached(walk, page.getByTitle(/^Discard this episode/), "validation Cancel");
      // Past the points step's cap the gate opens: Complete or Finish early,
      // on emerald or amber, is a stop with a passing ring.
      const now = await page.evaluate(() => Date.now());
      await page.clock.setFixedTime(new Date(now + 25_000));
      watchedMock().progress = { ...watchedMock().progress, nod_due: true, nod_due_in_s: 0 };
      await watchedMock().emit("device:live_state", { device_id: 1, state: fx.liveStreaming() });
      const finish = page.getByRole("button", { name: /^(Complete|Finish early)$/ });
      await expect(finish).toBeEnabled();
      await settle(page, 300);
      const opened = await tabWalk(page);
      expectRings(opened, "14 with Complete open");
      await expectReached(opened, finish, `validation ${(await finish.textContent())?.trim()}`);
    },
  },
  {
    name: "15-saved",
    setup: async (page) => {
      await goLive(page);
      await page.getByRole("button", { name: /Stop recording/ }).click();
      await settle(page, 1200);
    },
  },
  {
    name: "20-sessions",
    setup: async (page) => {
      await openSessions(page);
    },
    check: sessionRowOrder,
  },
  {
    name: "20-sessions-narrow",
    size: NARROW,
    setup: async (page) => {
      await openSessions(page);
      // Row 3 (p03): its only artefact cannot be read; that line lives in the row's detail.
      await page.locator("[data-session-row]").nth(2).locator("[data-disclosure]").click();
    },
    check: async (page, walk) => {
      await sessionRowOrder!(page, walk);
      await expect(page.getByText(/validation files? could not be read/).first()).toBeInViewport();
    },
  },
  {
    name: "25-classifier-rejected",
    setup: async (page) => {
      await openSessions(page);
      await openThresholds(page);
      await page.getByRole("spinbutton", { name: /Merge distance/ }).fill("-1");
      await page.getByRole("button", { name: "Save", exact: true }).click();
      await settle(page, 600);
    },
    check: async (page) => {
      // The empty field: red border unfocused, the ring on it focused.
      const minDur = page.getByRole("spinbutton", { name: /Min fixation duration/ });
      await minDur.fill("");
      await minDur.evaluate((el) => (el as HTMLElement).blur());
      const border = await minDur.evaluate((el) => {
        const c = document.createElement("canvas").getContext("2d")!;
        c.fillStyle = getComputedStyle(el).borderTopColor;
        c.fillRect(0, 0, 1, 1);
        return [...c.getImageData(0, 0, 1, 1).data];
      });
      expect(border[0] > 180 && border[1] < 100 && border[2] < 120, `missing-value border ${border}`).toBe(true);
      const walk = await tabWalk(page);
      expectRings(walk, "25 with an empty field");
      await expectReached(walk, minDur, "empty Min fixation duration");
    },
  },
  {
    // The text-field rule's promise for any future scroller: no screen today
    // puts a field flush against a scroller's side, so one is built here,
    // with the app's own stylesheet, after the start screen's controls.
    name: "a text field flush in a scroller",
    setup: async (page) => {
      watchMock((await open(page)).backend);
      await page.evaluate(() => {
        const box = document.createElement("div");
        box.className = "fixed bottom-0 left-0 w-60 h-32 overflow-y-auto bg-white";
        box.innerHTML =
          '<input type="text" aria-label="flush text" class="block w-full border border-slate-300">' +
          '<select aria-label="flush select" class="block w-full border border-slate-300"><option>a</option></select>' +
          '<textarea aria-label="flush textarea" class="block w-full border border-slate-300"></textarea>' +
          '<div class="h-24"></div>';
        document.body.appendChild(box);
      });
    },
    check: async (page, walk) => {
      for (const name of ["flush text", "flush select", "flush textarea"]) await expectReached(walk, page.getByLabel(name, { exact: true }), name);
    },
  },
  {
    name: "28-folder-gone",
    setup: async (page) => {
      const recordings = fx.recordings(fx.profileReading, 14);
      await openSessions(page, { recordings, goneFolders: [recordings[0].path] });
      await runDone(page);
      await page.locator("[data-disclosure]").first().click();
      await page.locator('[data-detail="folder"]').first().click();
      await expect(floatStack(page)).toContainText("is gone");
      await settle(page, 300);
    },
    check: async (page, walk) => {
      await expectReached(walk, page.locator("[data-toast]").first(), "folder-gone toast");
    },
  },
];

for (const s of RING_SCREENS) {
  test(s.title ?? `every tab stop shows a 2 px focus ring with 3:1 contrast: ${s.name}`, async ({ page }) => {
    if (s.size) await page.setViewportSize(s.size);
    await s.setup(page);
    const walk = await tabWalk(page);
    expectRings(walk, s.name);
    await s.check?.(page, walk);
  });
}

test("a click paints the ring on a text field, not on a button", async ({ page }) => {
  await openSessions(page);
  const outline = (loc: Locator) =>
    loc.evaluate((el) => ({ style: getComputedStyle(el).outlineStyle, width: parseFloat(getComputedStyle(el).outlineWidth) }));
  const button = page.locator("[data-disclosure]").first();
  await button.click();
  await expect(button).toBeFocused();
  expect((await outline(button)).style).toBe("none");
  await openThresholds(page);
  const field = page.getByRole("spinbutton", { name: /Merge distance/ });
  await field.click();
  await expect(field).toBeFocused();
  const o = await outline(field);
  expect(o.style).toBe("solid");
  expect(o.width).toBeGreaterThanOrEqual(2);
});

test("the focus ring survives forced colors", async ({ page }) => {
  await page.emulateMedia({ forcedColors: "active" });
  watchMock((await open(page)).backend);
  await page.locator("#session-id-input").fill("P15");
  const walk = await tabWalk(page);
  const targets: [string, Locator][] = [
    ["first TopBar button", page.getByRole("banner").getByRole("button").first()],
    ["session name field", page.locator("#session-id-input")],
  ];
  for (const [what, loc] of targets) {
    const s = await stopOf(walk, loc);
    expect(s, `${what}: not a tab stop`).toBeTruthy();
    const m = /^(?:\w+ )?(\d+(?:\.\d+)?)px/.exec(s!.ring);
    expect(m, `${what}: no outline under forced colors (${s!.ring})`).toBeTruthy();
    expect(parseFloat(m![1]), `${what}: ${s!.ring}`).toBeGreaterThanOrEqual(2);
  }
});

test("the tab walk starts at document start and passes identical inputs", async ({ page }) => {
  watchMock((await open(page)).backend);
  const firstTopBar = page.getByRole("banner").getByRole("button").first();
  // 03: the session field was typed into, so focus sits mid-page.
  await page.locator("#session-id-input").fill("P15");
  let walk = await tabWalk(page);
  expect(walk.stops[0]?.path, `03 first stop ${walk.stops[0]?.element} "${walk.stops[0]?.name}"`).toBe(await domPath(firstTopBar));

  // 09: the editor focuses its name field on open and traps Tab: the walk
  // goes round the dialog and never reaches the TopBar behind it.
  await page.locator("[data-profile-chip]").click();
  await page.getByRole("button", { name: "New profile" }).click();
  await settle(page);
  await expect(dialog(page).getByRole("textbox", { name: "Name" })).toBeFocused();
  walk = await tabWalk(page);
  expect(walk.capped, "09 the walk comes back round").toBe(false);
  expect(await stopOf(walk, firstTopBar), "09 the TopBar behind the dialog is not a stop").toBeUndefined();
  // Escape closes the editor, then the picker under it.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await settle(page);

  // 20: the filter, then every row.
  await sessionsTab(page).click();
  await settle(page, 800);
  walk = await tabWalk(page);
  expect(walk.capped).toBe(false);
  expect(walk.stops[0]?.path).toBe(await domPath(firstTopBar));
  await expectReached(walk, page.getByRole("checkbox", { name: "Select all recordings" }), "select all");
  await expectReached(walk, page.locator("[data-disclosure]").last(), "the last row's details button");
  // 21b: five classifier fields of one markup.
  await openThresholds(page);
  walk = await tabWalk(page);
  const fields = page.getByRole("spinbutton");
  expect(await fields.count()).toBeGreaterThanOrEqual(5);
  for (let i = 0; i < (await fields.count()); i++) await expectReached(walk, fields.nth(i), `classifier field ${i + 1}`);
});

// ── Repeated rows share columns. `rowOrder` is the check every capture runs; these specs prove it
// can fail and that each list the operator reads in rows passes it.
