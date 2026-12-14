import { test, expect, watchMock, open, toast, goLive, sessionsTab, managerRow, startEpisode, completeEpisode, showEpisode, pushToast } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { type Scenario } from "../backend";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { expectInView } from "./geometry";

test("a dialog opened from a scrolling body covers the window", async ({ page }) => {
  // 1024x520, no tracker: the start card's body scrolls and holds the
  // "Cannot find your device?" button. Its dialog must cover the whole
  // window, above the pinned Start button (a mask on the body
  // confined it to the body).
  const { backend } = await open(page, { devices: [] });
  watchMock(backend);
  await page.setViewportSize({ width: 1024, height: 520 });
  await settle(page, 250);
  const scrolls = await page.evaluate(() => {
    const body = document.querySelector("[data-pinned-actions]")!.previousElementSibling!.firstElementChild!;
    return body.scrollHeight > body.clientHeight + 1;
  });
  expect(scrolls, "the start card's body scrolls at 1024x520").toBe(true);
  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  await settle(page);
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  // The dialog's own body scrolls (max 75vh); Connect is at its end.
  const connect = dialog.getByRole("button", { name: "Connect", exact: true });
  await connect.scrollIntoViewIfNeeded();
  await settle(page, 100);
  await expectInView(page, connect, "dialog Connect");
  // The backdrop, not the card, is under every corner of the window, and
  // the Start button is covered.
  const corners = await page.evaluate(() => {
    const w = innerWidth, h = innerHeight;
    return [[2, 2], [w - 3, 2], [2, h - 3], [w - 3, h - 3]].map(([x, y]) => {
      const el = document.elementFromPoint(x, y);
      return !!el && el.matches("dialog[open]");
    });
  });
  expect(corners, "backdrop at the four window corners").toEqual([true, true, true, true]);
  const start = page.getByRole("button", { name: /Start recording/ });
  const startCovered = await start.evaluate((el) => {
    const r = el.getBoundingClientRect();
    const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
    return !hit || !(hit === el || el.contains(hit));
  });
  expect(startCovered, "Start is under the dialog").toBe(true);

  // Each dialog keeps its pre-change width, stays centred (or 16 px from
  // the edge when taller than the window), and inherits the page's colour.
  test.setTimeout(240_000);
  const BASE_WIDTH: Record<string, number> = {
    "Troubleshoot connection": 512,
    "Study profile picker": 448,
    "Profile details": 960,
    "New study profile": 1000,
    "Delivery latency": 448,
    "Validation episodes": 448,
    "Validation detail": 896,
  };
  for (const size of [{ width: 1440, height: 900 }, { width: 1024, height: 700 }]) {
    for (const row of DIALOG_ROWS) {
      const p = await page.context().newPage();
      await p.setViewportSize(size);
      const o = await open(p, {});
      watchMock(o.backend);
      await row.open(p);
      const dlg = p.getByRole("dialog", { name: row.name, exact: true });
      await expect(dlg).toBeVisible();
      await settle(p, 300);
      const m = await dlg.evaluate((el) => {
        const r = el.getBoundingClientRect();
        return {
          x: r.x, y: r.y, w: r.width, h: r.height, vw: innerWidth, vh: innerHeight,
          scrollH: el.scrollHeight, clientH: el.clientHeight,
          color: getComputedStyle(el).color,
          pageColor: getComputedStyle(el.parentElement!).color,
        };
      });
      const where = `${row.name} at ${size.width}x${size.height}`;
      expect(m.w, `${where}: width`).toBeCloseTo(Math.min(BASE_WIDTH[row.name], m.vw - 32), 0);
      expect(Math.abs(m.x + m.w / 2 - m.vw / 2), `${where}: horizontally centred`).toBeLessThanOrEqual(1);
      if (m.h < m.vh - 32) expect(Math.abs(m.y + m.h / 2 - m.vh / 2), `${where}: vertically centred`).toBeLessThanOrEqual(1);
      else expect(m.y, `${where}: top at least 16 px from the edge`).toBeGreaterThanOrEqual(15.5);
      expect(m.y + m.h, `${where}: inside the window`).toBeLessThanOrEqual(m.vh + 0.5);
      // The UA caps a modal dialog at the window minus 38 px; the reset in app.css lifts it. A cap shows as clipped content in the overflow-hidden box.
      expect(m.scrollH, `${where}: content not clipped (box ${m.h} px)`).toBeLessThanOrEqual(m.clientH + 1);
      expect(m.h, `${where}: box taller than its header`).toBeGreaterThan(80);
      expect(m.color, `${where}: text colour is the page's`).toBe(m.pageColor);
      await p.close();
    }
  }
});

// ── The active profile is the study ──────────────────────────────────

const activeIs = (loc: Locator) => loc.evaluate((el) => el === document.activeElement);
const focusInside = (loc: Locator) => loc.evaluate((el) => el.contains(document.activeElement));
/** Whether the focused element is the one `mark` tagged earlier. */
const markActive = (page: Page) =>
  page.evaluate(() => {
    document.querySelectorAll("[data-h1-mark]").forEach((e) => e.removeAttribute("data-h1-mark"));
    document.activeElement?.setAttribute("data-h1-mark", "1");
  });
const isMarked = (page: Page) => page.evaluate(() => document.activeElement?.hasAttribute("data-h1-mark") ?? false);

test("Tab and Enter under a dialog never reach the start screen", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  const dlg = page.getByRole("dialog", { name: "Troubleshoot connection" });
  await expect(dlg).toBeVisible();
  const left = () =>
    page.evaluate(() => {
      const d = document.querySelector("dialog[open]")!;
      const a = document.activeElement;
      return !d.contains(a) || a?.id === "session-id-input";
    });
  // (a) before any Tab, Enter and Space on the box start nothing.
  expect(await activeIs(dlg), "focus is on the dialog box").toBe(true);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Space");
  // (b) 40 Tab and 40 Shift+Tab stay inside, never on the name field.
  for (const key of ["Tab", "Shift+Tab"]) {
    for (let i = 0; i < 40; i++) {
      await page.keyboard.press(key);
      expect(await left(), `${key} #${i + 1} left the dialog`).toBe(false);
    }
  }
  // (c) Enter after the walk starts nothing.
  await page.keyboard.press("Enter");
  await settle(page, 200);
  expect(backend.count("start_session"), "no recording started").toBe(0);
});

interface DialogRow {
  name: string;
  /** Opens the dialog; returns the control that opened it. */
  open: (page: Page) => Promise<Locator>;
  /** Where focus returns after a close, for a dialog opened from another dialog. */
  focusAfter?: (page: Page) => Locator;
  scrollBody?: boolean;
  nameField?: boolean;
  /** Scenario overrides this dialog needs (a body long enough to scroll). */
  scenario?: Partial<Scenario>;
  /** The button that dismisses it, where the header has no X. */
  closeName?: string;
}

const CHANGE = (page: Page) => page.locator("[data-profile-chip]");
const openSessionsTab = async (page: Page) => {
  await sessionsTab(page).click();
  await settle(page, 800);
};

/** The first row's detail button of `kind` (latency, validation), every row's detail opened. */
const detailButton = async (page: Page, kind: "latency" | "validation") => {
  await openSessionsTab(page);
  for (const d of await page.locator("[data-disclosure]").all()) await d.click();
  return page.locator(`[data-detail="${kind}"]`).first();
};

const DIALOG_ROWS: DialogRow[] = [
  {
    name: "Troubleshoot connection",
    scrollBody: true,
    open: async (page) => {
      const b = page.getByRole("button", { name: "Cannot find your device?" });
      await b.click();
      return b;
    },
  },
  {
    name: "Study profile picker",
    open: async (page) => {
      await CHANGE(page).click();
      return CHANGE(page);
    },
  },
  {
    name: "Profile details",
    focusAfter: CHANGE,
    open: async (page) => {
      await CHANGE(page).click();
      await managerRow(page, fx.profileReading.name).getByRole("button", { name: "View details", exact: true }).click();
      return CHANGE(page);
    },
  },
  {
    name: "New study profile",
    nameField: true,
    // The picker stays open under the editor: focus returns to its New profile button.
    open: async (page) => {
      await CHANGE(page).click();
      const b = page.getByRole("button", { name: "New profile", exact: true });
      await b.click();
      return b;
    },
  },
  {
    name: "Delivery latency",
    open: async (page) => {
      const b = await detailButton(page, "latency");
      await b.click();
      return b;
    },
  },
  {
    name: "Validation episodes",
    open: async (page) => {
      const b = await detailButton(page, "validation");
      await b.click();
      return b;
    },
  },
  {
    name: "Validation detail",
    open: async (page) => {
      const b = await detailButton(page, "validation");
      await b.click();
      await page.getByTitle("Open this episode's full detail").last().click();
      return b;
    },
  },
];

test("every dialog: first focus, Tab wrap, dismissal and focus return", async ({ page: base }) => {
  test.setTimeout(240_000);
  for (const row of DIALOG_ROWS) {
    for (const how of ["X", "Escape", "backdrop"] as const) {
      // `open` wires a page once: one fresh page per case.
      const page = await base.context().newPage();
      await page.setViewportSize({ width: 1024, height: 700 });
      const where = `${row.name} / ${how}`;
      const { backend } = await open(page, row.scenario);
      watchMock(backend);
      // WKWebView does not focus a pressed button (and blurs the focused field) on the opener's press only: reproduce it.
      if (how === "backdrop") {
        await page.evaluate(() => document.addEventListener(
            "mousedown",
            (e) => {
              e.preventDefault();
              (document.activeElement as HTMLElement | null)?.blur();
            },
            { capture: true, once: true },
          ),
        );
      }
      const opener = await row.open(page);
      const dlg = page.getByRole("dialog", { name: row.name, exact: true });
      await expect(dlg, `${where}: opens`).toBeVisible();
      await settle(page, 150);
      const xButton = dlg.getByRole("button", { name: row.closeName ?? "Close", exact: true });
      if (how === "X" && row.nameField) {
        const nameBox = dlg.getByRole("textbox", { name: "Name" });
        expect(await activeIs(nameBox), `${where}: focus on the name field`).toBe(true);
        await page.keyboard.type("Typed name");
        await expect(nameBox).toHaveValue(/Typed name$/);
        await page.keyboard.press("Enter");
        // Back shows, disabled, on step 1 too; Enter moves only once the typed name's check answers.
        await expect(dlg.getByRole("button", { name: "Back", exact: true }), "Enter moves to step 2").toBeEnabled();
        // Past step 1 every close route asks; Escape and a backdrop press while asked drop the question.
        const keep = dlg.getByRole("button", { name: "Keep editing", exact: true });
        await page.keyboard.press("Escape");
        await expect(keep, "Escape asks: focus on Keep editing").toBeFocused();
        await page.keyboard.press("Escape");
        await expect(keep, "Escape again drops the question").toHaveCount(0);
        expect(await focusInside(dlg), "focus stays inside the editor").toBe(true);
        await page.mouse.click(2, 2);
        await expect(keep, "backdrop asks").toBeVisible();
        await page.mouse.click(2, 2);
        await expect(keep, "backdrop again drops the question").toHaveCount(0);
        await settle(page, 150);
        await expect(dlg, "editor past step 1 stays open").toBeVisible();
        expect(await focusInside(dlg), "focus stays inside the editor").toBe(true);
      } else if (how === "X") {
        expect(await activeIs(dlg), `${where}: focus is on the dialog box`).toBe(true);
        await page.keyboard.press("Tab");
        await markActive(page);
        const setLast = () =>
          page.evaluate(() => {
            document.querySelectorAll("[data-h1-last]").forEach((e) => e.removeAttribute("data-h1-last"));
            document.activeElement?.setAttribute("data-h1-last", "1");
          });
        const isLast = () => page.evaluate(() => document.activeElement?.hasAttribute("data-h1-last") ?? false);
        await setLast();
        for (let i = 0; i < 80; i++) {
          await page.keyboard.press("Tab");
          if (await isMarked(page)) break;
          expect(await focusInside(dlg), `${where}: Tab stays inside`).toBe(true);
          await setLast();
        }
        expect(await isMarked(page), `${where}: Tab from the last stop lands on the first`).toBe(true);
        await page.keyboard.press("Shift+Tab");
        expect(await isLast(), `${where}: Shift+Tab from the first lands on the last`).toBe(true);
        await page.evaluate(() => (document.querySelector("dialog[open]") as HTMLElement).focus());
        await page.keyboard.press("Shift+Tab");
        expect(await isLast(), `${where}: Shift+Tab from the box lands on the last`).toBe(true);
        if (row.scrollBody) {
          await page.evaluate(() => (document.querySelector("dialog[open]") as HTMLElement).focus());
          await page.keyboard.press("Tab");
          await expect(xButton).toBeFocused();
          await page.keyboard.press("Tab");
          const sc = await page.evaluate(() => {
            const a = document.activeElement as HTMLElement;
            return { scrolls: a.scrollHeight > a.clientHeight, inside: !!a.closest("dialog"), html: a.outerHTML.slice(0, 90) + " sh " + a.scrollHeight + " ch " + a.clientHeight };
          });
          expect(sc, `${where}: Tab from X lands on the scroll body ${sc.html}`).toMatchObject({ scrolls: true, inside: true });
          await page.keyboard.press("PageDown");
          await settle(page, 200);
          expect(await page.evaluate(() => (document.activeElement as HTMLElement).scrollTop), `${where}: PageDown scrolls it`).toBeGreaterThan(0);
        }
      }
      // Dismissal returns focus to the opener.
      if (how === "X") {
        await xButton.click();
        if (row.nameField) await dlg.getByRole("button", { name: "Discard draft", exact: true }).click();
      } else if (how === "Escape") await page.keyboard.press("Escape");
      else {
        // A press inside the box (padding included) does not close it.
        const r = (await dlg.boundingBox())!;
        await page.mouse.click(r.x + 1, r.y + 1);
        await settle(page, 100);
        await expect(dlg, `${where}: a press inside keeps it open`).toBeVisible();
        await page.mouse.click(2, 2);
      }
      await expect(dlg, `${where}: closed`).toHaveCount(0);
      await expect(row.focusAfter ? row.focusAfter(page) : opener, `${where}: focus back on the opener`).toBeFocused();
      await page.close();
    }
  }
  // The stacked pair, picker under the editor.
  {
    const page = await base.context().newPage();
    await page.setViewportSize({ width: 1024, height: 700 });
    const { backend } = await open(page);
    watchMock(backend);
    await CHANGE(page).click();
    const picker = page.getByRole("dialog", { name: "Study profile picker", exact: true });
    const newProfile = page.getByRole("button", { name: "New profile", exact: true });
    await newProfile.click();
    const editor = page.getByRole("dialog", { name: "New study profile", exact: true });
    await expect(editor).toBeVisible();
    await expect(page.locator("dialog[open]"), "stack: both dialogs are open").toHaveCount(2);
    expect(await focusInside(editor), "stack: focus is inside the editor").toBe(true);
    await page.keyboard.press("Escape");
    await expect(page.locator("dialog[open]"), "stack: the first Escape closes only the editor").toHaveCount(1);
    await expect(picker).toBeVisible();
    await expect(newProfile, "stack: focus on New profile").toBeFocused();
    await page.keyboard.press("Escape");
    await expect(page.locator("dialog[open]")).toHaveCount(0);
    await expect(CHANGE(page), "stack: focus on Change").toBeFocused();
    await page.close();
  }
  // Episodes -> detail -> Back -> episodes, then Escape.
  {
    const page = await base.context().newPage();
    await page.setViewportSize({ width: 1024, height: 700 });
    const { backend } = await open(page);
    watchMock(backend);
    const chip = await detailButton(page, "validation");
    await chip.click();
    const episodes = page.getByRole("dialog", { name: "Validation episodes", exact: true });
    await expect(episodes).toBeVisible();
    await page.getByTitle("Open this episode's full detail").last().click();
    const detail = page.getByRole("dialog", { name: "Validation detail", exact: true });
    await expect(detail).toBeVisible();
    await detail.getByRole("button", { name: "Back to episode list", exact: true }).click();
    await expect(episodes).toBeVisible();
    expect(await focusInside(episodes), "chain: focus is inside the episodes dialog").toBe(true);
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(chip, "chain: focus on the control that opened the episodes").toBeFocused();
    await page.close();
  }
});

/** A dialog's `::backdrop`: colour fully transparent, and its filter. */
const backdrop = (dlg: Locator) =>
  dlg.evaluate((el) => {
    const s = getComputedStyle(el, "::backdrop");
    const alpha = s.backgroundColor.match(/[\d.]+/g)?.[3];
    return { clear: s.backgroundColor === "transparent" || alpha === "0", blur: s.backdropFilter };
  });

test("stacked dialogs dim the page once", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  await open(page);
  await CHANGE(page).click();
  const picker = page.getByRole("dialog", { name: "Study profile picker", exact: true });
  await expect(picker).toBeVisible();
  await settle(page, 200);
  expect(await backdrop(picker), "alone: dims").toEqual({ clear: false, blur: "blur(8px)" });
  await page.getByRole("button", { name: "New profile", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New study profile", exact: true });
  await expect(editor).toBeVisible();
  await settle(page, 200);
  expect(await backdrop(picker), "stacked: lower dialog draws no dim").toEqual({ clear: true, blur: "none" });
  expect(await backdrop(editor), "stacked: top dialog dims").toEqual({ clear: false, blur: "blur(8px)" });
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
  // The dim transitions back in: poll for its end state.
  await expect.poll(() => backdrop(picker), { message: "top closed: lower dims again" }).toEqual({ clear: false, blur: "blur(8px)" });
});

test("a dialog does not re-announce toasts shown before it was on top", async ({ page }) => {
  await page.setViewportSize({ width: 1024, height: 700 });
  await open(page);
  // Sticky: each stays the newest until a later one, so only the latch keeps it out.
  await pushToast(page, "warn", "before probe", true);
  await CHANGE(page).click();
  const picker = page.getByRole("dialog", { name: "Study profile picker", exact: true });
  await expect(picker).toBeVisible();
  const region = (dlg: Locator) => dlg.locator(":scope > [role=status]");
  await settle(page, 200);
  await expect(region(picker), "opened over a shown toast: not re-read").toHaveText("");
  await pushToast(page, "warn", "picker probe", true);
  await expect(region(picker)).toHaveText("picker probe");
  await page.getByRole("button", { name: "New profile", exact: true }).click();
  const editor = page.getByRole("dialog", { name: "New study profile", exact: true });
  await expect(editor).toBeVisible();
  await settle(page, 200);
  await expect(region(editor), "stacked over a shown toast: not re-read").toHaveText("");
  await pushToast(page, "warn", "editor probe", true);
  await expect(region(editor)).toHaveText("editor probe");
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
  await settle(page, 200);
  await expect(region(picker)).toHaveCount(1);
  await expect(region(picker), "back on top: the toast the editor read is not re-read").toHaveText("");
  await pushToast(page, "warn", "after probe", true);
  await expect(region(picker)).toHaveText("after probe");
});

test("a toast is announced while a dialog is open", async ({ page }) => {
  const { backend } = await goLive(page);
  await startEpisode(page);
  await completeEpisode(page, backend);
  await showEpisode(page);
  await page.getByTestId("episode-detail").click();
  const dlg = page.getByRole("dialog", { name: "Validation detail" });
  await expect(dlg).toBeVisible();
  await backend.emit("device:log", { device_id: 1, level: "WARN", message: "mirror probe", topic: "general" });
  await expect(dlg.getByRole("status")).toContainText("mirror probe");
  await expect(toast(page, "mirror probe").first()).toBeVisible();
  // Newest only, and an older toast back on top (newest gone) is never re-inserted: no re-read.
  const status = dlg.getByRole("status");
  await pushToast(page, "warn", "first probe", true);
  await pushToast(page, "warn", "second probe");
  await expect(status).toContainText("second probe");
  await expect(status).not.toContainText("first probe");
  await expect(status).not.toContainText("mirror probe");
  await expect(toast(page, "second probe"), "second probe expires").toHaveCount(0, { timeout: 10_000 });
  await expect(toast(page, "first probe").first()).toBeVisible();
  await expect(status).not.toContainText("first probe");
  await page.keyboard.press("Escape");
  await expect(dlg).toHaveCount(0);
  await backend.emit("device:log", { device_id: 1, level: "WARN", message: "after probe", topic: "general" });
  await expect(page.locator("[data-toast-announcer]")).toContainText("after probe");
});

test("dialogs still open and close where showModal is missing", async ({ page: base }) => {
  test.setTimeout(240_000);
  const context = base.context();
  await context.addInitScript(() => {
    (HTMLDialogElement.prototype as unknown as { showModal?: unknown }).showModal = undefined;
  });
  const errors: string[] = [];
  context.on("weberror", (e) => errors.push(String(e.error())));
  for (const row of DIALOG_ROWS) {
    for (const how of ["X", "Escape"] as const) {
      const page = await context.newPage();
      const { backend } = await open(page, row.scenario);
      watchMock(backend);
      const opener = await row.open(page);
      const dlg = page.getByRole("dialog", { name: row.name, exact: true });
      await expect(dlg, `${row.name}: visible without showModal`).toBeVisible();
      if (how === "X") await dlg.getByRole("button", { name: row.closeName ?? "Close", exact: true }).click();
      else await page.keyboard.press("Escape");
      await expect(dlg).toHaveCount(0);
      await expect(row.focusAfter ? row.focusAfter(page) : opener, `${row.name}/${how}: focus back`).toBeFocused();
      await page.close();
    }
  }
  expect(errors, "no uncaught error").toEqual([]);
});

test("manual connect failure is announced and tied to the address field", async ({ page }) => {
  const MSG = "Cannot connect to 10.0.0.9:8080: Failed to reach device: connection refused";
  const { backend, cap } = await open(page, { devices: [] });
  watchMock(backend);
  const openDialog = async () => {
    await page.getByRole("button", { name: "Cannot find your device?" }).click();
    const d = page.getByRole("dialog", { name: "Troubleshoot connection" });
    await expect(d).toBeVisible();
    return d;
  };
  let dlg = await openDialog();
  const ip = dlg.getByRole("textbox", { name: "Address", exact: true });
  const connect = dlg.getByRole("button", { name: "Connect", exact: true });
  await ip.fill("10.0.0.9");

  // One focus look per row: each field Tab-focused, no error showing (the invalid border differs by design).
  await expect(ip).not.toHaveAttribute("aria-invalid", "true");
  const select = dlg.getByRole("combobox", { name: "Device" });
  const border = (l: typeof ip) => l.evaluate((e) => getComputedStyle(e).borderColor);
  await page.keyboard.press("Shift+Tab");
  await expect(select).toBeFocused();
  const looks = [await border(select)];
  await page.keyboard.press("Tab");
  await expect(ip).toBeFocused();
  looks.push(await border(ip));
  expect(new Set(looks).size, `focused borders ${looks.join(" | ")}`).toBe(1);

  // Failure: announced, tied to the field, focus returned to it.
  backend.s.connectRefused = MSG;
  await connect.click();
  await expect(dlg.getByRole("alert")).toHaveText(MSG);
  await expect(ip).toHaveAttribute("aria-invalid", "true");
  await expect(ip).toHaveAccessibleDescription(MSG);
  await expect(ip).toBeFocused();
  const first = await dlg.getByRole("alert").elementHandle();

  // Retry pending: the old error is gone; identical failure is a new element.
  backend.held.add("connect_device_manual");
  await connect.click();
  await expect(dlg.getByRole("button", { name: "Connecting…" })).toBeVisible();
  await expect(dlg.getByRole("alert")).toHaveCount(0);
  await expect(ip).not.toHaveAttribute("aria-invalid", "true");
  backend.release("connect_device_manual");
  await expect(dlg.getByRole("alert")).toHaveText(MSG);
  const second = await dlg.getByRole("alert").elementHandle();
  expect(await page.evaluate(([a, b]) => a === b, [first, second])).toBe(false);

  // Operator moved to Close while connecting: failure leaves focus there.
  backend.held.add("connect_device_manual");
  await connect.click();
  await expect(dlg.getByRole("button", { name: "Connecting…" })).toBeVisible();
  const close = dlg.getByRole("button", { name: "Close" });
  await close.focus();
  backend.release("connect_device_manual");
  await expect(dlg.getByRole("alert")).toHaveText(MSG);
  await expect(close).toBeFocused();
  // Unfocused, so the focus ring does not cover the invalid border.
  await expect(ip).toHaveAttribute("aria-invalid", "true");
  await expect(ip).not.toBeFocused();
  await cap.shot("06b-troubleshoot-failed", "Troubleshoot: manual connect refused, backend message as alert under the form, IP field unfocused (focus moved off it) with its rose invalid border.", dlg, { tabs: true });

  // Success closes the dialog; reopened, nothing of the failure remains.
  backend.s.connectRefused = null;
  await connect.click();
  await expect(page.getByRole("dialog", { name: "Troubleshoot connection" })).toBeHidden();
  dlg = await openDialog();
  await expect(dlg.getByRole("alert")).toHaveCount(0);
  const ip2 = dlg.getByRole("textbox", { name: "Address", exact: true });
  await expect(ip2).not.toHaveAttribute("aria-invalid", "true");
  await expect(ip2).toHaveAccessibleDescription("");
});

test("manual connect sends the typed text; reopened form starts empty", async ({ page }) => {
  const { backend } = await open(page, { devices: [] });
  watchMock(backend);
  const openDialog = async () => {
    await page.getByRole("button", { name: "Cannot find your device?" }).click();
    const d = page.getByRole("dialog", { name: "Troubleshoot connection" });
    await expect(d).toBeVisible();
    return d;
  };
  let dlg = await openDialog();
  await dlg.getByRole("combobox", { name: "Device" }).selectOption({ label: "Tobii G3" });
  await dlg.getByRole("textbox", { name: "Address", exact: true }).fill("http://10.0.0.9:8080/");
  await dlg.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByRole("dialog", { name: "Troubleshoot connection" })).toBeHidden();
  const sent = backend.calls.filter((c) => c.cmd === "connect_device_manual").at(-1);
  expect(sent?.args).toEqual({ deviceType: "tobii_g3", address: "http://10.0.0.9:8080/" });
  // The app lists the host only; the typed URL never reaches a row.
  await expect(page.getByText("http://")).toHaveCount(0);

  dlg = await openDialog();
  await expect(dlg.getByRole("textbox", { name: "Address", exact: true })).toHaveValue("");
  await expect(dlg.getByRole("combobox", { name: "Device" })).toHaveValue("neon");
});
