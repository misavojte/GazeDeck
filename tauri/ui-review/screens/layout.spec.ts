import { test, expect, watchMock, open, goLive, startButton, blockedReason } from "./gui";
import type { Page } from "@playwright/test";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { ACTION_SIZES } from "../fixtures";
import { type Loc, expectInView } from "./geometry";

/** The fade over each PinnedActions body, as the operator sees it: drawn
 *  only while more of the body is below; a pointer-events-none sibling of
 *  the scroller (never inside it); 16 px, no taller than the body's bottom
 *  padding; its opaque end the colour behind it. `where` is "top" (just
 *  opened) or "end" (scrolled to the end). */
async function expectFade(page: Page, where: "top" | "end", size: string) {
  const sites = await page.evaluate(() => {
    const px = (c: string) => {
      const cv = document.createElement("canvas");
      cv.width = cv.height = 1;
      const ctx = cv.getContext("2d")!;
      ctx.fillStyle = c;
      ctx.fillRect(0, 0, 1, 1);
      return Array.from(ctx.getImageData(0, 0, 1, 1).data.slice(0, 3)).join(",");
    };
    return Array.from(document.querySelectorAll("[data-pinned-actions]")).map((f) => {
      const wrap = f.previousElementSibling as HTMLElement;
      const scroller = wrap.firstElementChild as HTMLElement;
      const fades = Array.from(document.querySelectorAll<HTMLElement>("[data-pinned-fade]")).filter(
        (d) => wrap.contains(d),
      );
      const overflows = scroller.scrollHeight > scroller.clientHeight + 1;
      const atEnd = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
      const d = fades[0];
      let behind = "";
      for (let n: Element | null = wrap; n && !behind; n = n.parentElement) {
        const bg = getComputedStyle(n).backgroundColor;
        if (bg && bg !== "rgba(0, 0, 0, 0)" && bg !== "transparent") behind = bg;
      }
      const stop = d ? (getComputedStyle(d).backgroundImage.match(/(oklch|oklab|rgba?|color|hsla?)\([^)]*\)/)?.[0] ?? "") : "";
      return {
        overflows,
        atEnd,
        count: fades.length,
        sibling: d ? d.parentElement === wrap && !scroller.contains(d) : null,
        pointer: d ? getComputedStyle(d).pointerEvents : null,
        height: d ? d.getBoundingClientRect().height : null,
        pad: parseFloat(getComputedStyle(scroller.firstElementChild!).paddingBottom),
        stop: stop ? px(stop) : null,
        behind: behind ? px(behind) : null,
      };
    });
  });
  for (const [i, s] of sites.entries()) {
    const at = `site ${i} at ${size} (${where})`;
    if (where === "end" || !s.overflows) {
      expect(s.count, `${at}: no fade at the end or when the body fits`).toBe(0);
      continue;
    }
    expect(s.atEnd, `${at}: opens at the top`).toBe(false);
    expect(s.count, `${at}: one fade while more is below`).toBe(1);
    expect(s.sibling, `${at}: fade is the scroller's sibling`).toBe(true);
    expect(s.pointer, `${at}: fade lets the pointer through`).toBe("none");
    expect(s.height, `${at}: fade 16 px`).toBe(16);
    expect(s.height!, `${at}: fade within the body's bottom padding`).toBeLessThanOrEqual(s.pad);
    expect(s.stop, `${at}: fade colour is the colour behind it`).toBe(s.behind);
  }
}

/** At every size: the actions sit in the pinned footer and are in view as
 *  the screen opens; the screen wrapper does not scroll (one scroller); the
 *  body's last item scrolls into view clear of them; they stay in view. */
async function expectActionsPinned(page: Page, actions: [Loc, string][], last: [Loc, string], sizes: { width: number; height: number }[] = ACTION_SIZES) {
  const original = page.viewportSize()!;
  for (const size of sizes) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const outerScrolls = await page.evaluate(() =>
      // The screen wrapper does not overflow; the start card's frame is not
      // a scroller at all.
      Array.from(document.querySelectorAll("div.absolute.inset-0.overflow-y-auto")).some((el) => el.scrollHeight > el.clientHeight + 1) ||
      Array.from(document.querySelectorAll("[data-pinned-frame]")).some((el) => getComputedStyle(el).overflowY !== "visible"),
    );
    expect(outerScrolls, `screen wrapper scrolls at ${size.width}x${size.height}`).toBe(false);
    for (const [loc, what] of actions) await expectInView(page, loc, what);
    await expectFade(page, "top", `${size.width}x${size.height}`);
    // Scroll the body that holds the last item to its end, as a wheel would.
    await last[0].evaluate((el) => {
      let n: HTMLElement | null = el.parentElement;
      while (n && !(n.scrollHeight > n.clientHeight + 1 && getComputedStyle(n).overflowY === "auto")) n = n.parentElement;
      if (n) n.scrollTop = n.scrollHeight;
    });
    await settle(page, 100);
    await expectInView(page, last[0], last[1]);
    for (const [loc, what] of actions) await expectInView(page, loc, `${what} (scrolled)`);
    await expectFade(page, "end", `${size.width}x${size.height}`);
    await page.evaluate(() => document.querySelectorAll("*").forEach((el) => (el.scrollTop = 0)));
  }
  for (const [loc, what] of actions) {
    await expect(loc.locator("xpath=ancestor::*[@data-pinned-actions]"), `${what}: in the pinned footer`).toHaveCount(1);
  }
  // A dialog opened from a body is `position: fixed` and must cover the
  // window: nothing from the body up to the root may become its containing
  // block or clip it (mask, filter, transform, contain, will-change).
  const confining = await page.evaluate(() =>
    Array.from(document.querySelectorAll("[data-pinned-actions]")).flatMap((f) => {
      const out: string[] = [];
      // From the body content (its classes come from the caller) up: the
      // scroller is the first child of the footer's sibling, which also
      // holds the fade overlay.
      for (let n = f.previousElementSibling?.firstElementChild?.firstElementChild ?? null; n; n = n.parentElement) {
        const cs = getComputedStyle(n);
        const bad = [
          ["mask-image", cs.maskImage],
          ["filter", cs.filter],
          ["backdrop-filter", cs.backdropFilter],
          ["transform", cs.transform],
          ["perspective", cs.perspective],
          ["contain", cs.contain],
        ].filter(([, v]) => v && v !== "none" && v !== "normal");
        if (/transform|filter|perspective/.test(cs.willChange)) bad.push(["will-change", cs.willChange]);
        for (const [k, v] of bad) out.push(`${n.tagName}.${n.className}: ${k} ${v}`);
      }
      return out;
    }),
  );
  expect(confining, "ancestors that would confine a dialog").toEqual([]);
  await page.setViewportSize(original);
  await settle(page, 150);
}

/** The scrolling body of the (single) PinnedActions on screen. */
const pinnedBody = (page: Page) => page.locator("[data-pinned-actions]").locator("xpath=preceding-sibling::*[1]/*[1]");

/** A wheel at (x, y) scrolls the body from its top. */
async function expectWheelScrolls(page: Page, x: number, y: number, what: string) {
  const body = pinnedBody(page);
  await body.evaluate((el) => (el.scrollTop = 0));
  await page.mouse.move(x, y);
  await page.mouse.wheel(0, 200);
  await settle(page, 200);
  expect(await body.evaluate((el) => el.scrollTop), `wheel over ${what} scrolls the body`).toBeGreaterThan(0);
  await body.evaluate((el) => (el.scrollTop = 0));
  await settle(page, 100);
}

const startActions = (page: Page): [Loc, string][] => [
  [page.getByRole("button", { name: /Start recording/ }), "Start recording"],
];

test("primary actions stay in view: start screen, blocked", async ({ page }) => {
  const { backend } = await open(page, {
    devices: [{ ...fx.neon, reachable: false, unreachable_for_s: 42 }, { ...fx.g3 }],
    broadcaster: fx.broadcasterBindError,
    freeDiskBytes: 1.2 * 1024 ** 3,
  });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  await expectActionsPinned(
    page,
    [...startActions(page), [blockedReason(page), "the reason Start is blocked"]],
    [page.locator("[data-check]").last(), "last pre-flight tile"],
  );
});

test("primary actions stay in view: start screen, long tracker label", async ({ page }) => {
  const label = "Neon A left lab bench by the north window";
  expect(label.length).toBeGreaterThanOrEqual(40);
  const { backend } = await open(page, { devices: [{ ...fx.neon, label, reachable: false, unreachable_for_s: 42 }] });
  watchMock(backend);
  await page.setViewportSize({ width: 960, height: 540 });
  await settle(page, 250);
  await expect(blockedReason(page)).toHaveText(`Cannot start: reconnect ${label} or remove it from the list`);
  await expectInView(page, startButton(page), "Start recording");
  await expectInView(page, blockedReason(page), "the reason Start is blocked");
  const lines = await blockedReason(page).evaluate(
    (el) => el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight),
  );
  expect(lines, "reason wraps to at most two lines").toBeLessThanOrEqual(2.05);
});

test("primary actions stay in view: start screen, ready", async ({ page }) => {
  // No consumer yet: the amber row's Copy button is the body's last control.
  const { backend } = await open(page, { broadcaster: fx.broadcasterIdle });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  await expectActionsPinned(page, startActions(page), [page.getByText(/No consumer on/), "consumer check"]);

  // Anchored to its area's top, never centred: a check changing height moves only what sits below it.
  const card = page.locator("[data-pinned-actions]").locator("..");
  const c = (await card.boundingBox())!;
  const area = (await card.locator("..").boundingBox())!;
  expect(Math.abs(c.y - area.y - 24), `card top ${c.y - area.y} px under its area at 1440x900`).toBeLessThanOrEqual(1);

  // Keyboard into the body: the last focusable control above the footer,
  // reached by Tab, is fully visible and not under the footer.
  await page.setViewportSize({ width: 1024, height: 700 });
  await settle(page, 250);
  const lastInBody = await page.evaluate(() => {
    const footer = document.querySelector("[data-pinned-actions]")!;
    const body = footer.previousElementSibling!;
    const all = Array.from(body.querySelectorAll<HTMLElement>("button, input, a[href], [tabindex]")).filter(
      (e) => !(e as HTMLButtonElement).disabled,
    );
    const el = all[all.length - 1];
    el.setAttribute("data-last-in-body", "");
    return `${el.tagName} ${(el.textContent ?? "").trim()}`;
  });
  expect(lastInBody, "the Copy button, not the name field").toContain("Copy");
  await page.locator("#session-id-input").focus();
  let tabs = 0;
  for (; tabs < 20; tabs++) {
    if (await page.evaluate(() => document.activeElement?.hasAttribute("data-last-in-body"))) break;
    await page.keyboard.press("Tab");
  }
  expect(tabs, "reached by Tab").toBeGreaterThan(0);
  expect(await page.evaluate(() => document.activeElement?.hasAttribute("data-last-in-body")), lastInBody).toBe(true);
  await settle(page, 100);
  await expectInView(page, page.locator("[data-last-in-body]"), "last control in the body, focused");
  // Inside the scrolling body's visible box, so not clipped by its edge.
  const clear = await page.evaluate(() => {
    const el = document.querySelector("[data-last-in-body]")!.getBoundingClientRect();
    const body = document.querySelector("[data-pinned-actions]")!.previousElementSibling!.getBoundingClientRect();
    return el.top >= body.top - 0.5 && el.bottom <= body.bottom + 0.5;
  });
  expect(clear, "focused control inside the body's visible box").toBe(true);

  // A wheel over the grey margin left of the card, and over its footer,
  // scrolls the card's body (the screen around it does not scroll). Short enough that the body overflows.
  await page.setViewportSize({ width: 1024, height: 460 });
  await settle(page, 250);
  await expectWheelScrolls(page, 8, 350, "the margin left of the card");
  const startBox = (await page.getByRole("button", { name: /Start recording/ }).boundingBox())!;
  await expectWheelScrolls(page, startBox.x + startBox.width / 2, startBox.y + startBox.height / 2, "the card's footer");
});

test("primary actions stay in view: recording and summary", async ({ page }) => {
  await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }], freeDiskBytes: 1024 ** 3 });
  await page.getByRole("button", { name: "Start validation" }).click();
  await settle(page, 1200);
  await expectActionsPinned(
    page,
    [
      [page.getByRole("button", { name: /Stop recording/ }), "Stop recording"],
      [page.getByTestId("stop-cancels-validation").filter({ hasText: "Stopping now cancels the validation on Neon A, leaving Neon A and G3 lab without a usable validation." }), "cancel sentence"],
      [page.getByText(/A full disk cuts the recording short/), "disk line"],
    ],
    [page.getByRole("button", { name: "Cancel", exact: true }), "validation panel's Cancel"],
  );
  // Stop sits at the sidebar's bottom edge, as before, whether or not the
  // tiles above it overflow.
  for (const size of ACTION_SIZES) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const gap = await page.evaluate(() => {
      const f = document.querySelector("aside [data-pinned-actions]")!.getBoundingClientRect();
      return document.querySelector("aside")!.getBoundingClientRect().bottom - f.bottom;
    });
    expect(Math.abs(gap), `Stop at the sidebar bottom at ${size.width}x${size.height}`).toBeLessThanOrEqual(1);
  }

  // Stop from the footer of a short window reaches the summary.
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await page.setViewportSize({ width: 1440, height: 900 });
  await settle(page, 800);
  // Content that fits keeps its place: 53 px from the summary text to the
  // button, as in the unpinned layout.
  const p = (await page.getByText(/^Saved: gaze on the surface/).boundingBox())!;
  const b = (await page.getByRole("button", { name: /Start New Session/ }).boundingBox())!;
  expect(Math.abs(b.y - (p.y + p.height) - 53), "summary gap").toBeLessThanOrEqual(4);
  await expectActionsPinned(
    page,
    [
      [page.getByRole("button", { name: /Start New Session/ }), "Start New Session"],
    ],
    [page.getByText(/^Saved: gaze on the surface/), "summary text"],
  );

  // Short window: the summary's scroller spans the window, so a wheel over
  // its side margin scrolls it, as does one over its footer; the keyboard
  // reaches it as a named region and End shows the last paragraph.
  await page.setViewportSize({ width: 960, height: 540 });
  await settle(page, 250);
  const width = await pinnedBody(page).evaluate((el) => el.getBoundingClientRect().width - innerWidth);
  expect(Math.abs(width), "summary scroller spans the window").toBeLessThanOrEqual(1);
  await expectWheelScrolls(page, 8, 300, "the summary's side margin");
  const next = (await page.getByRole("button", { name: /Start New Session/ }).boundingBox())!;
  await expectWheelScrolls(page, next.x + next.width / 2, next.y + next.height / 2, "the summary's footer");
  const region = page.getByRole("region", { name: "Session summary" });
  await expect(region).toHaveCount(1);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  let tabs = 0;
  for (; tabs < 20; tabs++) {
    if (await region.evaluate((el) => el === document.activeElement)) break;
    await page.keyboard.press("Tab");
  }
  expect(await region.evaluate((el) => el === document.activeElement), "Tab reaches the summary body").toBe(true);
  await page.keyboard.press("End");
  await settle(page, 300);
  await expectInView(page, page.getByText(/^Saved: gaze on the surface/), "summary text after End");
  // Growing the window until the body fits keeps focus on it; once focus
  // leaves, the body is no longer a region or a tab stop.
  await page.setViewportSize({ width: 1440, height: 900 });
  await settle(page, 150);
  expect(await region.evaluate((el) => el === document.activeElement), "focus kept when the body stops scrolling").toBe(true);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await settle(page, 100);
  await expect(region, "no region while the summary fits").toHaveCount(0);
});

test("primary actions stay in view: warm-up", async ({ page }) => {
  const g3B = { ...fx.g3, device_id: 5, label: "G3 B", hardware_id: "g3b0000000000005", address: "192.168.1.25" };
  const { backend } = await open(page, { devices: [{ ...fx.neon }, { ...fx.g3 }, fx.neonB(), g3B], stuckInWarmup: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await startButton(page).click();
  const heading = page.getByRole("heading", { name: "Preparing session" });
  await expect(heading).toBeVisible();
  const rows = page.locator("[data-warmup-row]");
  await expect(rows).toHaveCount(4);
  const cancel = page.getByRole("button", { name: /Cancel/ });
  const short = { width: 1024, height: 360 };
  const sizes = [...ACTION_SIZES, short];
  await expectActionsPinned(page, [[cancel, "Cancel"]], [rows.last(), "last tracker row"], sizes);

  // The card's top as the screen opens, against the frame: the app header above it would hide a cut-off top from a window y 0 check.
  const original = page.viewportSize()!;
  for (const size of sizes) {
    await page.setViewportSize(size);
    await settle(page, 250);
    const at = `${size.width}x${size.height}`;
    const g = await page.evaluate(() => {
      const frame = document.querySelector("[data-pinned-frame]")!;
      return { frame: frame.getBoundingClientRect().top, card: frame.firstElementChild!.getBoundingClientRect().top };
    });
    expect(g.card, `${at}: card top below the frame's 24 px padding`).toBeGreaterThanOrEqual(g.frame + 24 - 0.5);
    expect((await heading.boundingBox())!.y, `${at}: heading top inside the frame`).toBeGreaterThanOrEqual(g.frame);
    await expectInView(page, page.locator("[data-pinned-frame]").getByText("P15", { exact: true }), `${at}: session label`);
    await expectInView(page, heading, `${at}: heading`);
  }

  // Short window: the body overflows, the last row scrolls into view above a Cancel that stays put; a wheel over the grey frame scrolls the body.
  await page.setViewportSize(short);
  await settle(page, 250);
  expect(await pinnedBody(page).evaluate((el) => el.scrollHeight > el.clientHeight), "body overflows at 1024x360").toBe(true);
  await rows.last().scrollIntoViewIfNeeded();
  await settle(page, 100);
  await expectInView(page, cancel, "Cancel after the last row scrolled into view");
  await expectWheelScrolls(page, 40, 200, "the frame left of the card");
  await page.setViewportSize(original);
});
