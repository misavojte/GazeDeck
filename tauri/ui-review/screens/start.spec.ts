import { test, expect, watchMock, open, startButton, blockedReason, expectPlainTile, switchTo, reloadApp, floatStack, pauseClock } from "./gui";
import type { Locator, Page } from "@playwright/test";
import type { Scenario } from "../backend";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { BLOCKED_04, ACTION_SIZES } from "../fixtures";
import { within, expectInView, expectNoOverflow, scrollBody, textBox, atWidths } from "./geometry";
import { paintOne, composite, sameColour } from "./paint";

/** At this height the unfixed start screen leaves the focused name field below the card body's fold. */
const SHORT_H = 400;
/** Battery + calibration warns leave (fresh devices), the unreachable tracker's block enters first. */
const KEYS_BEFORE_SWAP = ["calibration-G3 lab", "battery-Neon A", "disk", "consumer"];
const KEYS_AFTER_SWAP = ["trackers", "disk", "consumer"];
/** A node below every tile the swap changes: its displacement is the net height change above it. */
const SCROLL_ANCHOR = "[data-check-passes]";
/** Warn tiles under the field: with passes folded into one line, the short body needs them to scroll the field out of view. */
const TILES_UNDER_FIELD: Partial<Scenario> = {
  devices: [
    { ...fx.neon, battery: { level_pct: 14, charging: null, band: "low", age_s: 10, stale: false, warns: true } },
    { ...fx.g3, calibration_source: "spec_default", calibration_miss: "nothing_to_read" },
  ],
  freeDiskBytes: 1.2 * 1024 ** 3,
};

// Real timers: the 1 Hz status poll re-runs the readiness effect each tick.
test("a failing pre-flight check toasts once until it succeeds", async ({ page }) => {
  const { backend } = await open(page, { checkStartError: "ui-review mock: check unavailable" });
  watchMock(backend);
  const failed = floatStack(page).getByText(/Pre-flight check failed/);
  await expect(failed).toHaveCount(1);
  await failed.click();
  await expect(failed).toHaveCount(0);
  const asked = backend.count("check_start");
  await page.waitForTimeout(3500);
  expect(backend.count("check_start"), "the check was asked again while failing").toBeGreaterThan(asked);
  await expect(failed, "the same failure stays dismissed").toHaveCount(0);

  // A success, then the same failure: toasted again.
  backend.s.checkStartError = null;
  await page.locator("#session-id-input").fill("P21");
  await expect(startButton(page)).toBeEnabled();
  await expect(failed).toHaveCount(0);
  backend.s.checkStartError = "ui-review mock: check unavailable";
  await page.locator("#session-id-input").fill("P22");
  await expect(failed).toHaveCount(1);
});

/** The active profile's recordings with `newest` (label, app next label) on top. */
function newestIs(label: string, next_label: string | null): Partial<Scenario> {
  const rows = fx.recordings(fx.profileReading, 14);
  const top = fx.asRecording(rows[0], { label, name: label, next_label, session_id: "0b1d0099-0000-4000-8000-00000000abcd", dir_name: `${rows[0].dir_name}_${label}`, path: `${rows[0].path}_${label}` });
  return { recordings: [top, ...rows] };
}

test("launch seeds the newest recording next label", async ({ page }) => {
  const { backend } = await open(page, newestIs("P14b", "P15"));
  watchMock(backend);
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
});

test("launch with no next label leaves the name empty", async ({ page }) => {
  const { backend } = await open(page, newestIs("S01_pre", null));
  watchMock(backend);
  // Every older row offers P15; the newest decides, and its label is never offered again.
  await expect.poll(() => backend.count("get_recorded_sessions")).toBeGreaterThan(0);
  await settle(page, 600);
  await expect(page.locator("#session-id-input")).toHaveValue("");
});

test("first launch", async ({ page }) => {
  const { backend, cap } = await open(page, { profiles: [], activeProfileId: null, recordings: [] });
  watchMock(backend);
  await cap.shot("01-first-launch", "First launch: no study profile exists yet.", page.getByText("No profile. Create one to begin."), { tabs: true });
});

test("no profile selected", async ({ page }) => {
  const { backend, cap } = await open(page, { activeProfileId: null });
  watchMock(backend);
  await cap.shot("02-no-profile", "Profiles exist but none is active.", page.getByRole("main").getByText("No profile selected", { exact: true }));
});

test("no profile selected, remembered profile unreadable", async ({ page }) => {
  const problem =
    "profile C:/Users/lab/AppData/GazeDeck/profiles/7f3c2a10.json: not JSON: expected value at line 3 column 1; no study profile is open: repair the file or choose a profile";
  const { backend, cap } = await open(page, { activeProfileId: null, profileProblem: problem });
  watchMock(backend);
  await cap.shot("02-no-profile-unreadable", "Profiles exist but the remembered one does not load: none is open and the problem is shown.", page.getByTestId("profile-problem"));
});

test("ready to record", async ({ page }) => {
  const { backend, cap } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  await cap.shot("03-ready", "Start screen, every pre-flight check green, consumer connected.", startButton(page), { tabs: true });
  await expect(startButton(page)).toBeEnabled();
  await expect(blockedReason(page)).toHaveCount(0);
  await expect(page.getByText("↲ Enter")).toBeVisible();
  // The consumer pass entry never leaves '·' alone at a line end.
  const lines = await page.locator('[data-check-pass="consumer"]').evaluate((el) => {
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      const t = n.textContent ?? "";
      const dot = t.indexOf("·");
      if (dot < 0) continue;
      const top = (i: number) => {
        const r = document.createRange();
        r.setStart(n, i);
        r.setEnd(n, i + 1);
        return r.getBoundingClientRect().top;
      };
      return { dot: top(dot), echoing: top(t.indexOf("echoing")) };
    }
    return null;
  });
  expect(lines, "consumer tile shows '· echoing'").not.toBeNull();
  expect(Math.abs(lines!.dot - lines!.echoing), `'·' and 'echoing' on one line (${JSON.stringify(lines)})`).toBeLessThan(2);
});

/** The focused element's box against the visible part of its scrolling card body. */
async function inBody(field: Locator) {
  return (await scrollBody(field)).evaluate((s, el) => {
    const b = s.getBoundingClientRect();
    const r = el!.getBoundingClientRect();
    return { inside: r.top >= b.top - 0.5 && r.bottom <= b.bottom + 0.5, field: [r.top, r.bottom], body: [b.top, b.bottom] };
  }, await field.elementHandle());
}

/** scrollTop of the card body around `field`. */
async function bodyScroll(field: Locator) {
  return (await scrollBody(field)).evaluate((s) => s.scrollTop);
}

test("focused name field stays in view when the window gets shorter", async ({ page }) => {
  await page.setViewportSize({ width: 960, height: 720 });
  const { backend } = await open(page, TILES_UNDER_FIELD);
  watchMock(backend);
  await settle(page);
  const field = page.locator("#session-id-input");
  await expect(field).toBeFocused();
  expect(await inBody(field), "on open at 960x720").toMatchObject({ inside: true });
  await page.setViewportSize({ width: 960, height: SHORT_H });
  await settle(page, 300);
  expect(await inBody(field), `after the window got shorter (960x${SHORT_H})`).toMatchObject({ inside: true });
  await expect(field).toBeFocused();
  // The operator scrolls away to read tiles: replies leave the body where they put it.
  await (await scrollBody(field)).evaluate((s) => {
    s.scrollTop = s.scrollHeight;
  });
  await settle(page, 300);
  const away = await bodyScroll(field);
  const keys = () => page.locator("[data-check]").evaluateAll((ts) => ts.map((t) => t.getAttribute("data-check")));
  /** y of `sel` in the body's scrolled content: moves only when content above it changes height. */
  const contentY = async (sel: string) =>
    (await scrollBody(field)).evaluate((s, sel) => s.querySelector(sel)!.getBoundingClientRect().top - s.getBoundingClientRect().top + s.scrollTop, sel);
  const there = await inBody(field);
  expect(there, `scrolled away from the field (${JSON.stringify(there)}, scrollTop ${away})`).toMatchObject({ inside: false });
  const asked = backend.count("check_start");
  backend.s.broadcaster = { ...fx.broadcasterConnected, client_count: 0, echoing_clients: 0 };
  await expect.poll(() => backend.count("check_start")).toBeGreaterThan(asked);
  await settle(page, 300);
  expect(Math.abs((await bodyScroll(field)) - away), "a tile change moved the scrolled body").toBeLessThanOrEqual(1);
  await expect(field).toBeFocused();
  expect(await keys(), "tiles before the swap").toEqual(KEYS_BEFORE_SWAP);
  const anchorBefore = await contentY(SCROLL_ANCHOR);
  const scrollBefore = await bodyScroll(field);
  backend.s.devices = [{ ...fx.neon, reachable: false, unreachable_for_s: 42 }, { ...fx.g3 }];
  await expect(blockedReason(page)).toBeVisible({ timeout: 5_000 });
  await settle(page, 300);
  expect(await keys(), "tiles after the swap").toEqual(KEYS_AFTER_SWAP);
  // Scroll anchoring keeps the node in view where it was: scrollTop moves by exactly its displacement, nothing more.
  const moved = (await contentY(SCROLL_ANCHOR)) - anchorBefore;
  const now = await bodyScroll(field);
  expect(Math.abs(now - scrollBefore - moved), `scrollTop ${scrollBefore} -> ${now}, anchor moved ${moved}`).toBeLessThanOrEqual(1);
  expect(await inBody(field), "the reason under Start pulled the body back to the field").toMatchObject({ inside: false });
});

// Startup awaits nothing between the active-profile read and the
// recorded-session read but the status read; the Sessions list fills as soon as the profile is in.
// The status read (and the unawaited free-disk read) comes first, so a reload mid-session
// shows that session before the start screen accepts Start.
/** Only the commands `start()` itself sends, in its order: the profile reads,
 *  the recorded-session read, then the later panel fills. `get_system_status`
 *  is left out: an on-mount status poll must not make this test flaky. */
const START_SEQUENCE = ["get_profiles", "get_active_profile", "get_recorded_sessions", "get_log_folder", "get_offline_fixation_config", "get_build_commit"];
/** What `start()` sends after the recorded-session read. */
const START_LATER = ["get_log_folder", "get_offline_fixation_config", "get_build_commit"];
/** What the Start screen's components may send on mount between the two
 *  reads, by name. Empty today: start() sends the list read in the same task
 *  that flips `booted`, before any component mounts. Widen it by name if a
 *  mount read lands there; never drop the check. */
const START_SCREEN_MOUNT = new Set<string>([]);
/** The reads the resume needs before the first paint of Start. */
const START_RESUME = new Set<string>(["get_system_status", "get_free_disk_space"]);
test("startup reads the session list right after the active profile", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  // The Start screen, not Sessions: SessionsView sends its own list read on mount.
  await expect(startButton(page)).toBeVisible();
  const calls = backend.calls.map((c) => c.cmd);
  const from = calls.indexOf("get_active_profile");
  const to = calls.indexOf("get_recorded_sessions");
  expect(from, "start() reads the active profile").toBeGreaterThanOrEqual(0);
  expect(to, "start() reads the recorded sessions after the active profile").toBeGreaterThan(from);
  const between = calls.slice(from + 1, to);
  for (const cmd of between) {
    expect(START_LATER.includes(cmd), `startup awaits ${cmd} before the session list`).toBe(false);
    expect(START_SCREEN_MOUNT.has(cmd) || START_RESUME.has(cmd), `${cmd} between the active profile and the session list is not a Start screen mount command`).toBe(true);
  }
  // start()'s own order, other senders filtered out: the session list is next.
  const own = calls.filter((c) => START_SEQUENCE.includes(c));
  const i = own.indexOf("get_active_profile");
  expect(own[i + 1], "start()'s command after the active profile").toBe("get_recorded_sessions");
});

test("device tiles keep battery and well columns with Remove", async ({ page }) => {
  const { backend } = await open(page, BLOCKED_04);
  watchMock(backend);
  await settle(page);
  const tiles = page.locator("[data-device-tile]");
  await expect(tiles).toHaveCount(2);
  await expect(tiles.nth(0).locator("[data-remove]")).toHaveCount(1);
  await expect(tiles.nth(1).locator("[data-remove]")).toHaveCount(0);
  await atWidths(page, async (w) => {
    const box = async (l: Locator) => (await l.boundingBox())!;
    const m = await Promise.all([0, 1].map(async (i) => {
      const t = tiles.nth(i);
      return {
        tile: await box(t),
        battery: await box(t.locator("[data-battery]")),
        well: await box(t.locator('[data-tone-role="well"]')),
        line: await box(t.locator("[data-device-name]").locator("..")),
      };
    }));
    const [a, b] = m;
    expect(Math.abs(a.battery.x + a.battery.width - (b.battery.x + b.battery.width)), `${w}: battery right edges`).toBeLessThanOrEqual(1);
    expect(Math.abs(a.well.x - b.well.x), `${w}: well left edges`).toBeLessThanOrEqual(1);
    expect(Math.abs(a.line.height - b.line.height), `${w}: name line height`).toBeLessThanOrEqual(1);
    expect(Math.abs(a.tile.height - b.tile.height), `${w}: tile height`).toBeLessThanOrEqual(1);
    const r = await box(tiles.nth(0).locator("[data-remove]"));
    expect(r.x + r.width, `${w}: Remove left of the well`).toBeLessThanOrEqual(a.well.x);
    const cy = r.y + r.height / 2;
    expect(cy >= a.line.y && cy <= a.line.y + a.line.height, `${w}: Remove centred on the name line`).toBe(true);
    expect(r.height, `${w}: Remove >= 24 px`).toBeGreaterThanOrEqual(24);
  });
});

test("ready, blocked", async ({ page }) => {
  const { backend, cap } = await open(page, { ...BLOCKED_04, recordings: fx.withOlderFormat(fx.recordings(fx.profileReading, 14)) });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  await expect(page.locator('[data-check="format"]')).toHaveAttribute("data-check-level", "warn");
  await expect(page.locator('[data-check="format"]')).toContainText("Other format");
  await cap.shot("04-ready-blocked", "Start screen with problems: one tracker unreachable, WebSocket port taken, disk under 2 GB, label already recorded, one earlier recording in another format.", blockedReason(page), { tabs: true });
  // Every check in view without scrolling; the page heading takes no room above the Device label.
  const rect = await expectChecksFit(page, "two trackers");
  const h1 = page.getByRole("heading", { level: 1, name: "Start a New Session" });
  const hb = (await h1.boundingBox())!;
  expect(Math.max(hb.width, hb.height), "page heading sr-only").toBeLessThanOrEqual(1);
  const device = await textBox(page.locator("[data-section-label]").filter({ hasText: /^\s*Device\s*$/ }));
  expect(device.top, "Device label right under the body's top padding").toBeLessThanOrEqual(rect.top + 32 + 2);
  // Blocks gone, the warns read as phrases in the line, the format one included.
  backend.s.devices = [{ ...fx.neon }, { ...fx.g3 }];
  backend.s.broadcaster = fx.broadcasterConnected;
  await expect(blockedReason(page)).toHaveCount(0, { timeout: 10_000 });
  const attention = page.locator("#start-attention");
  await expect(attention).toHaveText(/^Check before starting: /);
  await expect(attention).toContainText("1 earlier recording in another format");
});

/** Card 24 px under its area's top; every tile and the pass line inside the body without scrolling. Logs the room left. */
async function expectChecksFit(page: Page, what: string) {
  const body = await scrollBody(page.locator("#session-id-input"));
  const rect = await body.evaluate((el) => {
    const r = el.getBoundingClientRect();
    return { x: r.left + el.clientLeft, y: r.top + el.clientTop, width: el.clientWidth, height: el.clientHeight, scrolls: el.scrollHeight > el.clientHeight, top: r.top, over: el.scrollHeight - el.clientHeight };
  });
  const card = page.locator("[data-pinned-actions]").locator("..");
  const c = (await card.boundingBox())!;
  const area = (await card.locator("..").boundingBox())!;
  const room = area.y + area.height - 24 - (c.y + c.height);
  console.log(`${what}: card ${room.toFixed(1)} px short of its max height, body overflow ${rect.over} px`);
  expect(Math.abs(c.y - area.y - 24), `${what}: card top ${c.y - area.y} px under its area`).toBeLessThanOrEqual(1);
  expect(rect.scrolls, `${what}: card body scrolls (overflow ${rect.over} px, room ${room.toFixed(1)} px)`).toBe(false);
  for (const el of await page.locator("[data-check], [data-check-passes]").all()) {
    const b = (await el.boundingBox())!;
    expect(within(b, rect), `${what}: ${(await el.getAttribute("data-check")) ?? "pass line"} inside the card body`).toBe(true);
  }
  return rect;
}

test("ready, blocked: one tracker", async ({ page }) => {
  const { backend } = await open(page, { ...BLOCKED_04, devices: [BLOCKED_04.devices![0]], recordings: fx.withOlderFormat(fx.recordings(fx.profileReading, 14)) });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  await expect(page.locator('[data-check="format"]')).toHaveAttribute("data-check-level", "warn");
  await expectChecksFit(page, "one tracker");
});

test("other format exported no warn", async ({ page }) => {
  // The app's listing decides: an exported other-format recording no longer counts.
  const rows = fx.withOlderFormat(fx.recordings(fx.profileReading, 14));
  const last = rows[rows.length - 1];
  expect(last.other_format, "the fixture row is refused by format").not.toBeNull();
  await open(page, { recordings: [...rows.slice(0, -1), fx.asRecording({ ...last, counts_at_start: false })] });
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  await expect(page.locator("[data-check]").first()).toBeVisible();
  await expect(page.locator('[data-check="format"]')).toHaveCount(0);
});

test("other format remedy names the Analyse row", async ({ page }) => {
  await open(page, { recordings: fx.withOlderFormat(fx.recordings(fx.profileReading, 14)) });
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  const tile = page.locator('[data-check="format"]');
  await expect(tile).toContainText(/GazeDeck version its row in Analyse names/);
});

test("top bar names version and build", async ({ page }) => {
  const full = "0123456789abcdef0123456789abcdef01234567";
  const { backend, cap } = await open(page);
  const id = page.getByTestId("build-id");
  await expect(id).toBeVisible();
  await expect(id).toHaveText("0.1.0 · 0123456789ab");
  await expect(id).toHaveAttribute("title", full);
  expect(await id.evaluate((el) => el.closest('[aria-hidden="true"]') === null), "outside aria-hidden").toBe(true);
  await expect(page.getByRole("banner")).toContainText("0.1.0 · 0123456789ab");
  const bar = await page.getByRole("banner").boundingBox();
  const at = await id.boundingBox();
  expect(Math.abs(bar!.x + bar!.width - 16 - (at!.x + at!.width)), "id ends at the header padding").toBeLessThanOrEqual(1);
  await cap.shot("topbar-build", "Top bar: running version and short build commit at the right end of the header.", page.getByRole("banner"));
  expect(backend.s.buildCommit).toBe(full);
});

test("top bar names version and build: no commit shows the version only", async ({ page }) => {
  await open(page, { buildCommit: null });
  const id = page.getByTestId("build-id");
  await expect(id).toHaveText("0.1.0");
  await expect(id).not.toHaveAttribute("title", /.+/);
});

// ok has no panel form. A passed check is a grey row; its emerald check glyph says ok. A warn check keeps amber.
test("passed checks are quiet", async ({ page }) => {
  const { backend } = await open(page, { devices: [{ ...fx.neon, battery: { level_pct: 14, charging: null, band: "low", age_s: 10, stale: false, warns: true } }, { ...fx.g3 }] });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P16");
  await settle(page);
  await page.mouse.move(0, 0);
  const paintOf = async (l: Locator) => {
    const p = await paintOne(l);
    return { bg: p.bg, border: p.border ?? [0, 0, 0], fg: p.fg };
  };
  // Passes are one untoned line, not tiles.
  await expect(page.locator('[data-check][data-tone="ok"]')).toHaveCount(0);
  const row = page.locator("[data-check-passes]");
  await expect(row).toHaveCount(1);
  // No own paint: what shows through the line's fill and border is the card's fill (no tile, no card-coloured box).
  const line = await paintOne(row);
  // The setup card: PinnedActions' root, the nearest rounded-2xl ancestor.
  const card = await paintOne(row.locator("xpath=ancestor::*[contains(concat(' ', @class, ' '), ' rounded-2xl ')][1]"));
  const cardFill = composite(card.bg, card.under);
  expect(sameColour(composite(line.bg, line.under), cardFill), `pass line fill ${line.bg} over ${line.under} vs card ${cardFill}`).toBe(true);
  expect(line.border, "the border keeps the glyph column aligned").not.toBeNull();
  expect(sameColour(composite(line.border!, line.under), cardFill), `pass line border ${line.border} vs card fill ${cardFill}`).toBe(true);
  const icon = await paintOf(row.locator('[data-tone-role="icon"]'));
  expect(icon.fg[1] - Math.max(icon.fg[0], icon.fg[2]), "emerald check glyph").toBeGreaterThan(30);
  const battery = page.locator('[data-check="battery-Neon A"]');
  await expect(battery).toHaveAttribute("data-tone", "warn");
  const b = await paintOf(battery);
  expect(b.bg[0] - b.bg[2], "amber battery row").toBeGreaterThan(15);
});

test("ready, low battery", async ({ page }) => {
  const { backend, cap } = await open(page, {
    devices: [
      { ...fx.neon, battery: { level_pct: 14, charging: null, band: "low", age_s: 10, stale: false, warns: true } },
      { ...fx.g3, battery: { level_pct: 8, charging: true, band: "critical", age_s: 120, stale: true, warns: true } },
      { ...fx.neon, device_id: 3, label: "Neon B", hardware_id: "7a1c4e9b2d3f5068", address: "192.168.1.22", battery: null },
    ],
  });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P16");
  await settle(page);
  await cap.shot("04-ready-low-battery", "Start screen, battery: Neon A at 14 % (amber tile line, amber pre-flight row), G3 lab at 8 % charging read 2 min ago (amber line, amber row: a stale charging reading warns), Neon B unread (muted line, no row); Start enabled. Scrolled to the pre-flight row.", page.locator('[data-check="battery-Neon A"]'), { reveal: true });
  const rows = page.locator('[data-check^="battery-"]');
  await expect(rows).toHaveCount(2);
  const row = page.locator('[data-check="battery-Neon A"]');
  await expect(row).toHaveAttribute("data-check-level", "warn");
  await expect(row.locator("[data-check-text]")).toHaveText("Warning: Neon A: battery 14 %");
  await expect(row.locator("[data-check-remedy]")).toHaveText("Charge or swap it before the participant.");
  await expect(startButton(page)).toBeEnabled();
  await expect(page.locator("[data-battery]")).toHaveCount(3);
  await expect(page.locator('[data-battery="low"]')).toHaveText("Battery 14 %");
  await expect(page.locator('[data-battery="low"]')).toHaveAttribute("data-tone", "warn");
  await expect(page.locator('[data-battery="critical"]')).toHaveText("Battery 8 % · charging · read 2 min ago");
  // One tone for one fact: the tile line follows the start check's level, as the row does.
  await expect(page.locator('[data-battery="critical"]')).toHaveAttribute("data-tone", "warn");
  const g3Row = page.locator('[data-check="battery-G3 lab"]');
  await expect(g3Row).toHaveAttribute("data-check-level", "warn");
  await expect(g3Row).toHaveAttribute("data-tone", "warn");
  await expect(page.locator('[data-battery][data-tone="bad"]')).toHaveCount(0);
  await expect(page.locator('[data-battery="none"]')).toHaveText("Battery not reported");
  // Setup keeps the identity line (the live tile drops it).
  await expect(page.locator("[data-identity]")).toHaveCount(3);
  await expect(page.locator("[data-identity]").first()).toHaveText(`Pupil Labs Neon · ${fx.neon.hardware_id} · ${fx.neon.address}:${fx.neon.port}`);
  // Start enabled, the line under it names every warn, each a phrase, and describes Start.
  const attention = page.locator("#start-attention");
  await expect(attention).toHaveAttribute("data-tone", "warn");
  const said = (await attention.textContent())!;
  expect(said).toMatch(/^Check before starting: /);
  const parts = said.replace(/^Check before starting: /, "").split("; ");
  expect(parts).toContain("Neon A battery at 14 %");
  expect(parts).toContain("G3 lab battery at 8 %");
  for (const p of parts) expect(p, "one phrase, no nested colon").not.toContain(": ");
  await expect(startButton(page)).toHaveAccessibleDescription(said);
  // At 1024x700 the body cannot hold three tiles, the session field and the
  // row at once: a second capture centres the middle tile's battery line, so
  // the narrow pair shows the row and all three tile lines.
  await cap.shot("04-ready-low-battery-tiles", "Start screen, same battery state, scrolled to the device list: Neon A `Battery 14 %` (amber), G3 lab `Battery 8 % · charging · read 2 min ago` (amber), Neon B `Battery not reported` (muted).", page.locator('[data-battery="critical"]'), { reveal: true });
});

// The tile shows the reading's age only when the app calls it stale; the GUI holds no age cutoff.
test("tile battery age follows the app stale verdict", async ({ page }) => {
  const g3 = (age_s: number, stale: boolean) => ({ ...fx.g3, battery: { level_pct: 64, charging: false, band: "ok" as const, age_s, stale, warns: false } });
  const { backend } = await open(page, { devices: [{ ...fx.neon }, g3(100, false)] });
  watchMock(backend);
  await settle(page);
  const line = page.locator(`[data-device-tile="${fx.g3.device_id}"] [data-battery]`);
  await expect(line, "app says fresh at 100 s: no age").toHaveText("Battery 64 %");
  backend.s.devices = [{ ...fx.neon }, g3(45, true)];
  await expect(line, "app says stale at 45 s: age shown").toHaveText("Battery 64 % · read 45 s ago", { timeout: 5_000 });
});

test("tile battery tone follows the start check", async ({ page }) => {
  const g3 = (age_s: number, stale: boolean, warns: boolean) => ({ ...fx.g3, battery: { level_pct: 8, charging: true, band: "critical" as const, age_s, stale, warns } });
  // Fresh charging reading: not running down. Neutral tile, no care asked, no pre-flight row, not under Start.
  // Neon A low and unplugged keeps the line under Start present.
  const neon = { ...fx.neon, battery: { level_pct: 14, charging: null, band: "low" as const, age_s: 10, stale: false, warns: true } };
  const { backend } = await open(page, { devices: [neon, g3(30, false, false)] });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P16");
  await settle(page);
  const tile = page.locator('[data-battery="critical"]');
  await expect(tile).toHaveText("Battery 8 % · charging");
  await expect(tile).toHaveAttribute("data-tone", "neutral");
  expect(await tile.getAttribute("title")).not.toContain("charge or swap");
  await expect(page.locator('[data-check="battery-G3 lab"]')).toHaveCount(0);
  await expect(page.locator("#start-attention")).toContainText("Neon A battery at 14 %");
  await expect(page.locator("#start-attention")).not.toContainText("G3 lab battery");

  // Stale (2 min): the cable may be gone. Warns like an unplugged one, in the start check's tone.
  backend.s.devices = [neon, g3(120, true, true)];
  await expect(tile).toHaveAttribute("data-tone", "warn");
  expect(await tile.getAttribute("title")).toContain("charge or swap");
  await expect(page.locator('[data-check="battery-G3 lab"]')).toHaveCount(1);
  await expect(page.locator("#start-attention")).toContainText("G3 lab battery at 8 %");
});

test("ready, datasheet calibration", async ({ page }) => {
  const { backend, cap } = await open(page, {
    devices: [{ ...fx.neon }, { ...fx.g3, calibration_source: "spec_default", calibration_miss: "nothing_to_read" }],
  });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  await cap.shot("04-ready-datasheet-calibration", "Start screen, a G3 on datasheet camera values (empty card): one amber pre-flight tile, an amber line on its device tile; Start enabled.", page.locator('[data-check="calibration-G3 lab"]'), { reveal: true });
  const tiles = page.locator('[data-check^="calibration-"]');
  await expect(tiles).toHaveCount(1);
  const tile = page.locator('[data-check="calibration-G3 lab"]');
  await expect(tile).toHaveAttribute("data-check-level", "warn");
  await expect(tile).toContainText("G3 lab: datasheet camera calibration");
  const remedy = tile.locator("[data-check-remedy]");
  await expect(remedy).toBeVisible();
  await expect(remedy).toContainText("Make one short recording on the glasses; Start then reads the calibration again.");
  await expect(tile).not.toHaveAttribute("title");
  await expect(startButton(page)).toBeEnabled();
  await expect(blockedReason(page)).toHaveCount(0);
  // The device tile says it in text, not only in a title; the Neon on its own read does not.
  const line = page.locator('[data-calibration="spec_default"]');
  await expect(line).toHaveCount(1);
  await expect(line).toBeVisible();
  await expect(line).toHaveText("Datasheet camera calibration");
  await expect(line.locator("xpath=..")).toContainText("G3 lab", { ignoreCase: false });
  await expect(page.getByText("Datasheet camera calibration", { exact: true })).toHaveCount(1);
});

/** Three G3s on datasheet values (empty card, not read, unknown miss), a Neon on its own read, a G3 on its kept copy. */
const DATASHEET_DEVICES: Scenario["devices"] = [
  { ...fx.g3, calibration_source: "spec_default", calibration_miss: "nothing_to_read" },
  {
    ...fx.g3,
    device_id: 3,
    label: "G3 hall",
    hardware_id: "TG03B-080200045982",
    calibration_source: "spec_default",
    calibration_miss: { not_read: "no answer within 5 s" },
  },
  // No label assigned: named by its name, never ": datasheet ...".
  { ...fx.g3, device_id: 4, label: "", name: "TG03B-080200045983", hardware_id: "TG03B-080200045983", calibration_source: "spec_default", calibration_miss: null },
  { ...fx.neon, calibration_source: "device" },
  { ...fx.g3, device_id: 5, label: "G3 kept", hardware_id: "TG03B-080200045984", calibration_source: "cache" },
];

test("preflight_lists_each_datasheet_tracker", async ({ page }) => {
  const { backend } = await open(page, { devices: DATASHEET_DEVICES });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const tiles = page.locator('[data-check^="calibration-"]');
  await expect(tiles).toHaveCount(3);
  const lab = page.locator('[data-check="calibration-G3 lab"]');
  const hall = page.locator('[data-check="calibration-G3 hall"]');
  const unnamed = page.locator('[data-check="calibration-TG03B-080200045983"]');
  await expect(lab).toContainText("G3 lab: datasheet camera calibration");
  await expect(lab.locator("[data-check-remedy]")).toContainText("Make one short recording");
  await expect(hall).toContainText("G3 hall: datasheet camera calibration");
  await expect(unnamed).toContainText("TG03B-080200045983: datasheet camera calibration");
  // Not read and unknown: Start reads again, no recording asked; the reason only behind Details.
  for (const t of [hall, unnamed]) {
    const remedy = t.locator("[data-check-remedy]");
    await expect(remedy).toBeVisible();
    await expect(remedy).toContainText("Start reads the calibration again");
    await expect(remedy).not.toContainText("recording");
  }
  await expect(hall).not.toContainText("no answer within 5 s");
  await expect(page.locator("[data-check][title]")).toHaveCount(0);
  for (const [t, why] of [
    [hall, "no answer within 5 s"],
    [unnamed, "not read from this unit"],
  ] as const) {
    const details = t.getByRole("button", { name: "Details" });
    await details.focus();
    await page.keyboard.press("Enter");
    await expect(details).toHaveAttribute("aria-expanded", "true");
    await expect(t.locator("[data-check-detail]")).toContainText(why);
  }
  for (const t of await tiles.all()) await expect(t).toHaveAttribute("data-check-level", "warn");
  await expect(startButton(page)).toBeEnabled();
  // A G3 on datasheet values beside a Neon on its own read giving exactly one tile is
  // "ready, datasheet calibration" above.
});

test("troubleshoot names remembered addresses", async ({ page }) => {
  const { backend } = await open(page, { devices: [] });
  watchMock(backend);
  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  const dialog = page.getByRole("dialog", { name: "Troubleshoot connection" });
  await expect(dialog.getByText("GazeDeck remembers an address you connect by and tries it at every launch; Remove on its row forgets it.")).toBeVisible();
});

test("ready, no tracker", async ({ page }) => {
  const { backend, cap } = await open(page, { devices: [] });
  watchMock(backend);
  await cap.shot("05-ready-no-tracker", "Start screen, no tracker found on the network.", page.getByText("Looking for trackers on this network..."));
  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  await settle(page);
  await cap.shot("06-troubleshoot", "Troubleshoot dialog with manual connect form.", page.getByRole("dialog", { name: "Troubleshoot connection" }), { tabs: true });
});

// A Notice adds nothing for assistive technology. Its glyph is hidden
// and not focusable, and it is no live region: a panel already on screen is
// not announced again. Its text is its whole accessible content.
test("Notice is its text alone", async ({ page }) => {
  const { backend } = await open(page, { devices: [] });
  watchMock(backend);
  await page.getByRole("button", { name: "Cannot find your device?" }).click();
  await settle(page);
  const notice = page.getByTestId("mdns-notice");
  // Exact, not toMatchAriaSnapshot: that matches children partially, so an
  // unhidden glyph (an extra `- img`) would still pass.
  expect(await notice.ariaSnapshot()).toBe(
    [
      '- strong: "mDNS Restriction Workaround:"',
      "- paragraph: Try creating a personal mobile hotspot from your phone and connecting both this computer and the tracker to it. Alternatively, use a dedicated, standalone local router to establish a private network.",
    ].join("\n"),
  );
  await expect(notice.locator("svg")).toHaveAttribute("focusable", "false");
  const live = await notice.evaluate((el) => {
    for (let n: Element | null = el; n; n = n.parentElement)
      if (n.hasAttribute("aria-live") || ["status", "alert", "log"].includes(n.getAttribute("role") ?? "")) return true;
    return false;
  });
  expect(live, "Notice inside a live region").toBe(false);
});

// The tiles, Start and Enter come from one list of checks. A
// blocked Start says why under itself, where it stays in view.
const tiles = (page: Page, level: string) => page.locator(`[data-check-level="${level}"]`);

/** Background colour of every tile at a level. */
const tileColours = (page: Page, level: string) =>
  tiles(page, level).evaluateAll((els) => els.map((e) => getComputedStyle(e).backgroundColor));

test("disabled Start names what blocks it", async ({ page }) => {
  const { backend } = await open(page, BLOCKED_04);
  watchMock(backend);
  const name = page.locator("#session-id-input");
  const start = startButton(page);
  // Every block, in list order; a block that appears lands in its place.
  await name.fill("");
  await settle(page);
  const three =
    "Cannot start: reconnect Neon A or remove it from the list; enter a session name; free ws://127.0.0.1:8765 or choose the profile again";
  await expect(blockedReason(page)).toHaveText(three);
  await expect(start).toHaveAccessibleDescription(three);
  await name.fill("P14");
  await settle(page);
  const line = "Cannot start: reconnect Neon A or remove it from the list; free ws://127.0.0.1:8765 or choose the profile again";
  await expect(start).toBeDisabled();
  await expect(start).toHaveAttribute("aria-disabled", "true");
  await expect(blockedReason(page)).toHaveText(line);
  await expect(start).toHaveAccessibleDescription(line);
  // A block outranks the warns (disk under 2 GB, P14 taken): one line, the block's, rose.
  await expect(tiles(page, "warn")).not.toHaveCount(0);
  await expect(page.locator("#start-attention")).toHaveCount(0);
  await expect(page.getByText(/^Check before starting/)).toHaveCount(0);
  await expect(blockedReason(page)).toHaveAttribute("data-tone", "bad");
  // Not a live region: typing announces nothing.
  const live = await blockedReason(page).evaluate((el) => {
    for (let n: Element | null = el; n && !n.hasAttribute("data-pinned-actions"); n = n.parentElement)
      if (n.hasAttribute("aria-live") || ["status", "alert"].includes(n.getAttribute("role") ?? "")) return true;
    return false;
  });
  expect(live, "reason line inside a live region").toBe(false);

  // Start stays in the tab order, so its description is reached; Enter,
  // Space and a click on it do nothing.
  // The port tile's Details and the retake's are the tab stops between them, in tile (app) order: block first.
  await name.focus();
  await page.keyboard.press("Tab");
  await expect(page.locator('[data-check="consumer"]').getByRole("button", { name: "Details" })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(page.locator('[data-check="name"]').getByRole("button", { name: "Details" })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(start).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Space");
  await start.click({ force: true });
  await settle(page, 300);
  await expect(start).toBeVisible();
  expect(backend.count("start_session")).toBe(0);

  // Blocking and warning tiles say so without colour; ok tiles say neither.
  for (const t of await tiles(page, "block").all()) expect(await t.textContent()).toContain("Blocks Start");
  for (const t of await tiles(page, "warn").all()) {
    const text = (await t.textContent())!;
    expect(text).toContain("Warning");
    expect(text).not.toContain("Blocks Start");
  }
  for (const t of await tiles(page, "ok").all()) expect(await t.textContent()).not.toMatch(/Blocks Start|Warning/i);
  expect(await page.locator('[data-check-level] svg:not([aria-hidden="true"])').count(), "icons are aria-hidden").toBe(0);
});

test("disabled Start counts blocking checks, not trackers", async ({ page }) => {
  const { backend } = await open(page, {
    devices: [{ ...fx.neon, reachable: false }, { ...fx.g3, reachable: false }],
  });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  // Literal Rust `StartFact::Unreachable` Display for [fx.neon.label, fx.g3.label]: the CLI refusal's sentence.
  await expect(blockedReason(page)).toHaveText("Cannot start: reconnect Neon A, G3 lab or remove them from the list");
});

const ALONE: [string, Partial<Scenario>, string][] = [
  ["no tracker", { devices: [] }, "connect an eye tracker"],
  ["an unreachable tracker", { devices: [{ ...fx.neon, reachable: false }] }, "reconnect Neon A or remove it from the list"],
  ["the port not bound", { broadcaster: fx.broadcasterBindError }, "free ws://127.0.0.1:8765 or choose the profile again"],
  [
    "a profile without tags",
    {
      profiles: [
        { ...fx.profileReading, surfaces: fx.profileReading.surfaces.map((s) => ({ ...s, tag_layouts: {} })) },
        fx.profilePilot,
      ],
    },
    "add tags to this profile (Change)",
  ],
];
for (const [what, over, fix] of ALONE) {
  test(`Start blocked by ${what} alone`, async ({ page }) => {
    const { backend } = await open(page, over);
    watchMock(backend);
    await page.locator("#session-id-input").fill("P15");
    await settle(page);
    await expect(startButton(page)).toBeDisabled();
    await expect(blockedReason(page)).toHaveText(`Cannot start: ${fix}`);
    await expect(startButton(page)).toHaveAccessibleDescription(`Cannot start: ${fix}`);
    await expect(tiles(page, "block")).toHaveCount(1);
  });
}

// Host reaches the GUI through the CLI `start check -` facts (StartFact::PortUnavailable.host); the reason is
// formatted by the preflight.ts twin and does not depend on localHost, so only the tile text pins the non-local branch.
test("pre-flight port tile names a non-local bind address", async ({ page }) => {
  const { backend } = await open(page, {
    broadcaster: {
      ...fx.broadcasterBindError,
      host: "192.168.1.20",
      error: "broadcaster bind failed on 192.168.1.20:8765: The requested address is not valid in its context. (os error 10049)",
    },
  });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  await expect(page.locator('[data-check="consumer"] [data-check-text]')).toHaveText("Blocks Start: 192.168.1.20:8765 unavailable");
  await expect(blockedReason(page)).toHaveText("Cannot start: free ws://192.168.1.20:8765 or choose the profile again");
});

const LONG_LABEL = "Neon A left lab bench by the north window";
const NO_TAGS: Partial<Scenario> = ALONE.find(([what]) => what === "a profile without tags")![1];

/** The tiles' keys and levels in DOM order. */
const tileOrder = (page: Page) =>
  page
    .locator("[data-check]")
    .evaluateAll((els) => els.map((e) => [e.getAttribute("data-check")!, e.getAttribute("data-check-level")!]));

/** Scenario, typed name, problem tiles in `check_start` order (blocks first, as the CLI prints the facts). */
const ORDER_SCENARIOS: [string, Partial<Scenario>, string, string[]][] = [
  [
    "04-ready-blocked",
    { ...BLOCKED_04, recordings: fx.withOlderFormat(fx.recordings(fx.profileReading, 14)) },
    "P14",
    ["trackers", "consumer", "name", "format", "disk"],
  ],
  [
    "datasheet calibration",
    { devices: [{ ...fx.neon }, { ...fx.g3, calibration_source: "spec_default", calibration_miss: "nothing_to_read" }] },
    "P15",
    ["calibration-G3 lab"],
  ],
];
// What each blocking key says under Start, to read the footer's order.
const REASON: Record<string, string> = {
  tags: "add tags to this profile",
  trackers: "reconnect Neon A",
  name: "enter a session name",
  consumer: "free ws://127.0.0.1:8765",
};
for (const [what, over, label, expected] of ORDER_SCENARIOS) {
  test(`pre-flight tiles keep the app order: ${what}`, async ({ page }) => {
    const { backend } = await open(page, over);
    watchMock(backend);
    await page.locator("#session-id-input").fill(label);
    await settle(page);
    const order = await tileOrder(page);
    expect(order.map(([k]) => k), `${what}: tiles in app order`).toEqual(expected);
    expect(order.every(([, l]) => l !== "ok"), `${what}: only problems are tiles`).toBe(true);
    // Every block before every warn.
    expect(order.some(([, l], i) => l === "block" && order.slice(0, i).some(([, w]) => w === "warn")), `${what}: no block after a warn`).toBe(false);
    // The footer names the blocks in the tiles' order.
    const footer = async () => {
      const blocks = (await tileOrder(page)).filter(([, l]) => l === "block").map(([k]) => k);
      if (blocks.length === 0) return;
      const text = (await blockedReason(page).textContent())!;
      const at = blocks.map((k) => text.indexOf(REASON[k]));
      expect(at.every((x) => x >= 0), `${what}: footer names ${blocks.join(", ")}: ${text}`).toBe(true);
      expect(at, `${what}: footer order`).toEqual([...at].sort((a, b) => a - b));
    };
    await footer();
    // Full width, no half-width warn beside a pass.
    const list = (await page.locator("[data-check]").first().locator("..").boundingBox())!;
    for (const t of await page.locator("[data-check]").all())
      expect((await t.boundingBox())!.width, `${what}: ${await t.getAttribute("data-check")} full width`).toBeGreaterThanOrEqual(0.95 * list.width);
    // The pass line's glyph and first entry sit on the tiles' icon and text columns.
    const passes = page.locator("[data-check-passes]");
    if ((await passes.count()) > 0) {
      const tile = page.locator("[data-check]").first();
      const glyph = (await passes.locator("svg").boundingBox())!;
      const icon = (await tile.locator("svg").boundingBox())!;
      expect(Math.abs(glyph.x - icon.x), `${what}: pass glyph x ${glyph.x}, tile icon x ${icon.x}`).toBeLessThanOrEqual(1);
      const entry = (await passes.locator("[data-check-pass]").first().boundingBox())!;
      const text = (await tile.locator("[data-check-text]").boundingBox())!;
      expect(Math.abs(entry.x - text.x), `${what}: pass entry x ${entry.x}, tile text x ${text.x}`).toBeLessThanOrEqual(1);
    }
    // Stable across status polls.
    await settle(page, 2500);
    expect(await tileOrder(page), `${what}: order stable across polls`).toEqual(order);
    await footer();
  });
}

const ALL_FOUR: [string, Scenario["devices"], string][] = [
  [
    "one tracker with a long label unreachable",
    [{ ...fx.neon, label: LONG_LABEL, reachable: false, unreachable_for_s: 42 }],
    `reconnect ${LONG_LABEL} or remove it from the list`,
  ],
  ["no tracker", [], "connect an eye tracker"],
];
for (const [variant, devices, tracker] of ALL_FOUR) {
  test(`disabled Start names all four blocks: ${variant}`, async ({ page }) => {
    const { backend } = await open(page, { ...NO_TAGS, devices, broadcaster: fx.broadcasterBindError });
    watchMock(backend);
    await page.locator("#session-id-input").fill("");
    await settle(page);
    const line = `Cannot start: add tags to this profile (Change); ${tracker}; enter a session name; free ws://127.0.0.1:8765 or choose the profile again`;
    await expect(blockedReason(page)).toHaveText(line);
    await expect(startButton(page)).toHaveAccessibleDescription(line);
    for (const size of ACTION_SIZES) {
      await page.setViewportSize(size);
      await settle(page, 250);
      await expectInView(page, startButton(page), `Start recording at ${size.width}x${size.height}`);
      await expectInView(page, blockedReason(page), `the reason line at ${size.width}x${size.height}`);
    }
  });
}

/** Per blocking tile: inside the body scroller's visible box, topmost at its
 *  centre, and the clearance (px) from its bottom to the fade's top (or the
 *  pinned footer's top when no fade is drawn). */
async function blockClearance(page: Page) {
  return page.locator('[data-check-level="block"]').evaluateAll((els) =>
    els.map((el) => {
      const r = el.getBoundingClientRect();
      const footer = document.querySelector("[data-pinned-actions]")!;
      const scroller = footer.previousElementSibling!.firstElementChild!;
      const s = scroller.getBoundingClientRect();
      const fade = document.querySelector("[data-pinned-fade]");
      const floor = (fade ?? footer).getBoundingClientRect().top;
      const hit = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2);
      return {
        key: el.getAttribute("data-check")!,
        inside: r.top >= s.top - 0.5 && r.bottom <= s.bottom + 0.5 && r.left >= s.left - 0.5 && r.right <= s.right + 0.5,
        topmost: !!hit && (hit === el || el.contains(hit)),
        clearance: Math.round((floor - r.bottom) * 10) / 10,
        against: fade ? "fade" : "footer",
      };
    }),
  );
}

// The fixture is the Windows bind error; a short message is the second run,
// so the closed tile is shown not to depend on the OS text.
const CLEARANCE_RUNS: [string, Partial<Scenario>][] = [
  ["windows error", BLOCKED_04],
  ["short error", { ...BLOCKED_04, broadcaster: { ...fx.broadcasterBindError, error: "address already in use (os error 98)" } }],
];
for (const [what, over] of CLEARANCE_RUNS) {
  test(`blocking tiles in view above the fade at 1440x900: ${what}`, async ({ page }) => {
    const { backend } = await open(page, over);
    watchMock(backend);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.locator("#session-id-input").fill("P14");
    await settle(page);
    await expect(page.locator("[data-check-detail]")).toHaveCount(0);
    const found = await blockClearance(page);
    console.log(`blocking tiles at 1440x900, ${what}: ${JSON.stringify(found)}`);
    expect(found.map((t) => t.key)).toEqual(["trackers", "consumer"]);
    for (const t of found) {
      expect(t.inside, `${what}: ${t.key} inside the body's visible box`).toBe(true);
      expect(t.topmost, `${what}: ${t.key} not covered`).toBe(true);
      expect(t.clearance, `${what}: ${t.key} ${t.clearance} px above the ${t.against}`).toBeGreaterThanOrEqual(8);
    }
    // Accepted, measured only: with the name emptied the port
    // tile moves to row 2, and the footer names all three blocks.
    await page.locator("#session-id-input").fill("");
    await settle(page);
    console.log(`blocking tiles at 1440x900, ${what}, name empty: ${JSON.stringify(await blockClearance(page))}`);
  });
}

/** Every tile's text fits its box; its text, buttons and detail lie inside
 *  the tile; its icon sits on the text's first line (a wrapping
 *  tile never strands the icon on a line of its own). The remedy runs on
 *  after the fact: it starts on the fact's last line or at the fact's left
 *  edge, and every later remedy line starts at the fact's left edge;
 *  the detail starts its own line under the text. */
async function expectTilesBounded(page: Page, what: string) {
  await expectNoOverflow(page.locator("[data-check-body]"), `${what}: tile text`);
  const bad = await page.locator("[data-check]").evaluateAll((els) =>
    els.flatMap((el) => {
      const key = el.getAttribute("data-check");
      const t = el.getBoundingClientRect();
      const body = el.querySelector("[data-check-body]")!;
      const fact = Array.from(el.querySelector("[data-check-text]")!.getClientRects());
      // The body is a flex item (one box): its first line is its top plus one line height.
      const br = body.getBoundingClientRect();
      const line = { top: br.top, bottom: br.top + parseFloat(getComputedStyle(body).lineHeight) };
      const icon = el.querySelector("svg")!.getBoundingClientRect();
      const out: string[] = [];
      for (const c of [body, ...Array.from(el.querySelectorAll("button, [data-check-detail]"))]) {
        const r = c.getBoundingClientRect();
        if (r.left < t.left - 0.5 || r.right > t.right + 0.5 || r.top < t.top - 0.5 || r.bottom > t.bottom + 0.5)
          out.push(`${key}: ${c.tagName} leaves its tile`);
      }
      if (icon.top < line.top - 4 || icon.top > line.bottom) out.push(`${key}: icon off the first text line`);
      const remedy = el.querySelector("[data-check-remedy]");
      if (remedy) {
        const rs = Array.from(remedy.getClientRects());
        const last = fact[fact.length - 1];
        // Same line: sans and mono inline boxes differ by their ascent, a line apart is a whole line height.
        if (Math.abs(rs[0].top - last.top) > line.bottom - line.top - 4 && Math.abs(rs[0].left - fact[0].left) > 1)
          out.push(`${key}: remedy starts at ${rs[0].left},${rs[0].top}, fact line at ${last.top}, edge ${fact[0].left}`);
        for (const r of rs.slice(1)) if (Math.abs(r.left - fact[0].left) > 1) out.push(`${key}: remedy line at x ${r.left}, fact edge ${fact[0].left}`);
      }
      for (const c of Array.from(el.querySelectorAll("[data-check-detail]")))
        if (c.getBoundingClientRect().top < br.bottom - 0.5) out.push(`${key}: detail beside the text`);
      return out;
    }),
  );
  expect(bad, what).toEqual([]);
}

// Titles literal: a test is found by its title alone.
for (const [size, blockedTitle, readyTitle] of [
  [
    { width: 960, height: 540 },
    "pre-flight tiles and reason wrap, never truncate: blocked 960x540",
    "pre-flight tiles and reason wrap, never truncate: ready 960x540",
  ],
  [
    { width: 1440, height: 900 },
    "pre-flight tiles and reason wrap, never truncate: blocked 1440x900",
    "pre-flight tiles and reason wrap, never truncate: ready 1440x900",
  ],
] as const) {
  const at = `${size.width}x${size.height}`;
  // (a) Blocked: a 40-character tracker label unreachable, the Windows bind error.
  test(blockedTitle, async ({ page }) => {
      const { backend } = await open(page, {
        devices: [{ ...fx.neon, label: LONG_LABEL, reachable: false, unreachable_for_s: 42 }],
        broadcaster: fx.broadcasterBindError,
      });
      watchMock(backend);
      await page.setViewportSize(size);
      await page.locator("#session-id-input").fill("P14");
      await settle(page, 250);
      const port = page.locator('[data-check="consumer"]');
      await expect(port.locator("[data-check-text]")).toHaveText("Blocks Start: Port 8765 unavailable");
      const details = port.getByRole("button", { name: "Details" });
      await expect(details).toHaveAttribute("aria-expanded", "false");
      await expect(port.locator("[data-check-detail]")).toHaveCount(0);
      await details.focus();
      await page.keyboard.press("Enter");
      await expect(details).toHaveAttribute("aria-expanded", "true");
      await expect(port.locator("[data-check-remedy]")).toBeVisible();
      await expect(port.locator("[data-check-remedy]")).toHaveText("Close the program using it.");
      // A sentence break between fact and remedy, seen and spoken.
      expect(await port.locator("[data-check-body]").evaluate((el) => (el as HTMLElement).innerText), `${at}: fact, stop, remedy`).toMatch(/unavailable[.:] Close/);
      const detail = port.locator("[data-check-detail]");
      await expect(detail).toHaveText(
        "broadcaster bind failed on 127.0.0.1:8765: Only one usage of each socket address (protocol/network address/port) is normally permitted. (os error 10048)",
      );
      await expectNoOverflow(detail, `${at}: detail`);
      await expectNoOverflow(blockedReason(page), `${at}: reason line`);
      await expectTilesBounded(page, `${at} blocked, detail open`);
      const pb = (await port.boundingBox())!;
      const tb = (await port.locator("[data-check-body]").boundingBox())!;
      const bb = (await details.boundingBox())!;
      expect(within(bb, pb), `${at}: Details inside its tile`).toBe(true);
      expect(bb.x >= tb.x + tb.width - 0.5 || bb.y >= tb.y + tb.height - 0.5, `${at}: Details clear of the text`).toBe(true);
      await page.keyboard.press("Enter");
      await expect(details).toHaveAttribute("aria-expanded", "false");
      await expect(port.locator("[data-check-detail]")).toHaveCount(0);
      await expect(port.locator("[data-check-remedy]")).toBeVisible();
      await expect(port.locator("[data-check-remedy]")).toHaveText("Close the program using it.");
      await expectTilesBounded(page, `${at} blocked, detail closed`);
  });
  // (b) Ready, nobody on the port: the Copy button stays beside the text.
  test(readyTitle, async ({ page }) => {
      const { backend } = await open(page, { broadcaster: fx.broadcasterIdle });
      watchMock(backend);
      await page.setViewportSize(size);
      await page.locator("#session-id-input").fill("P15");
      await settle(page, 250);
      const tile = page.locator('[data-check="consumer"]');
      const text = tile.locator("[data-check-text]");
      await expect(text).toHaveText("Warning: No consumer on ws://127.0.0.1:8765");
      await expectNoOverflow(text, `${at}: consumer text`);
      await expectTilesBounded(page, `${at} ready`);
      const copy = tile.getByRole("button", { name: "Copy" });
      await expect(copy).toBeVisible();
      await expect(copy).toBeEnabled();
      const cb = (await copy.boundingBox())!;
      const tb = (await tile.locator("[data-check-body]").boundingBox())!;
      expect(within(cb, (await tile.boundingBox())!), `${at}: Copy inside its tile`).toBe(true);
      expect(cb.x >= tb.x + tb.width - 0.5 || cb.y >= tb.y + tb.height - 0.5, `${at}: Copy clear of the text`).toBe(true);
      await copy.click();
      await expect(tile.getByRole("button", { name: "Copied" })).toBeVisible();
  });
}

test("Start blocked by an empty session name alone", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const name = page.locator("#session-id-input");
  await name.fill("");
  await settle(page);
  await expect(startButton(page)).toBeDisabled();
  await expect(blockedReason(page)).toHaveText("Cannot start: enter a session name");
  await name.fill("P15");
  await expect(startButton(page)).toBeEnabled();
  await expect(blockedReason(page)).toHaveCount(0);
  await expect(startButton(page)).not.toHaveAttribute("aria-describedby", /.+/);
});

test("pre-flight level follows Start: blocked", async ({ page }) => {
  // Scenario 04 has both levels: an unreachable tracker and the port block,
  // a taken label and a nearly full disk warn. Enter does not start.
  const { backend } = await open(page, BLOCKED_04);
  watchMock(backend);
  const name = page.locator("#session-id-input");
  await name.fill("P14");
  await settle(page);
  await expect(tiles(page, "block")).toHaveCount(2);
  await expect(tiles(page, "warn")).toHaveCount(2);
  const block = await tileColours(page, "block");
  const warn = await tileColours(page, "warn");
  expect(new Set(block).size, "every blocking tile one colour").toBe(1);
  expect(new Set(warn).size, "every warning tile one colour").toBe(1);
  expect(warn[0], "warning colour is not the blocking colour").not.toBe(block[0]);
  for (const t of await tiles(page, "block").all()) await expect(t).toHaveAttribute("data-tone", "bad");
  for (const t of await tiles(page, "warn").all()) await expect(t).toHaveAttribute("data-tone", "warn");
  await expect(page.locator('[data-check="disk"]')).toHaveAttribute("data-check-level", "warn");
  await name.press("Enter");
  await settle(page, 300);
  await expect(startButton(page)).toBeVisible();
  expect(backend.count("start_session")).toBe(0);
});

test("pre-flight level follows Start: disk unknown", async ({ page }) => {
  // Unreadable free space is a warning, never a tick, and does not block.
  const { backend } = await open(page, { freeDiskBytes: null });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const disk = page.locator('[data-check="disk"]');
  await expect(disk).toHaveAttribute("data-check-level", "warn");
  await expect(disk).toContainText("Disk space unknown");
  await expect(startButton(page)).toBeEnabled();
});

test("first paint waits for the first disk read", async ({ page }) => {
  // A read still in flight is not 'Disk space unknown': boot waits for it (backend bounds it at 2 s).
  const GB = 1024 ** 3;
  const { backend } = await open(page, { freeDiskBytes: 8 * GB }, { holdDisk: true });
  watchMock(backend);
  await expect.poll(() => backend.count("get_free_disk_space"), { timeout: 15_000 }).toBeGreaterThan(0);
  await page.waitForTimeout(1000);
  await expect(page.locator("#session-id-input")).not.toBeVisible();
  backend.releaseDisk();
  await expect(page.locator("#session-id-input")).toBeVisible({ timeout: 15_000 });
  await expect(page.locator('[data-check="disk"]')).toContainText("Disk: 8.0 GB free");
});

test("pre-flight level follows Start: disk read fails after a good one", async ({ page }) => {
  // A failed read is unknown, never the last good number.
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const disk = page.locator('[data-check="disk"]');
  await expect(page.locator('[data-check-pass="disk"]')).toBeVisible();
  await expect(disk).toHaveCount(0);
  backend.s.freeDiskBytes = null;
  await expect(disk).toHaveAttribute("data-check-level", "warn", { timeout: 3000 });
  await expect(disk).toContainText("Disk space unknown");
  await expect(startButton(page)).toBeEnabled();
});

test("a hung disk read holds one pending read; status ticks continue", async ({ page }) => {
  // Each read is a blocking thread in the backend; a tick that started
  // while the last one still waits would queue one more per second. The
  // status read has no part in that wait.
  const { backend } = await open(page);
  watchMock(backend);
  await settle(page);
  const answered = backend.count("get_free_disk_space");
  const status = backend.count("get_system_status");
  backend.s.freeDiskHangsAfter = answered;
  await page.waitForTimeout(5000);
  expect(backend.count("get_free_disk_space")).toBe(answered + 1);
  expect(backend.count("get_system_status")).toBeGreaterThanOrEqual(status + 4);
});

// The latch never freezes a stale number: a rejected or long-pending read is unknown, a late answer counts.
test("disk read rejects then recovers", async ({ page }) => {
  const GB = 1024 ** 3;
  const { backend } = await open(page, { freeDiskBytes: 8 * GB });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  const disk = page.locator('[data-check="disk"]');
  const reads = () => backend.count("get_free_disk_space");
  await expect(disk).toContainText("Disk: 8.0 GB free");
  // Ordered on read counts, not wall time: the 1 Hz tick starts after boot, and under load that takes long.
  const booted = reads();
  await expect.poll(reads, { timeout: 15_000 }).toBeGreaterThan(booted);
  backend.diskRejectsOnce = true;
  const armed = reads();
  await expect.poll(reads, { timeout: 15_000 }).toBeGreaterThan(armed);
  await expect(disk).toContainText("Disk space unknown", { timeout: 10_000 });
  const afterReject = reads();
  await expect.poll(reads, { timeout: 2000 }).toBeGreaterThan(afterReject);
  await expect(disk).toContainText("Disk: 8.0 GB free");
  backend.holdDisk = true;
  const held = reads();
  await expect.poll(reads, { timeout: 15_000 }).toBeGreaterThan(held);
  await expect(disk).toContainText("Disk space unknown", { timeout: 10_000 });
  const pending = reads();
  backend.s.freeDiskBytes = 9 * GB;
  backend.releaseDisk();
  await expect(disk).toContainText("Disk: 9.0 GB free", { timeout: 1500 });
  await expect.poll(reads, { timeout: 2000 }).toBeGreaterThan(pending);
  const beforeSwitch = reads();
  await switchTo(page, fx.profilePilot.name);
  await expect.poll(reads, { timeout: 1000 }).toBeGreaterThan(beforeSwitch);
});

test("only status ticks age a pending disk read", async ({ page }) => {
  const GB = 1024 ** 3;
  const { backend } = await open(page, { freeDiskBytes: 8 * GB }, { clock: "install" });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  const disk = page.locator('[data-check="disk"]');
  await expect(disk).toContainText("Disk: 8.0 GB free");
  await pauseClock(page);
  const reads = () => backend.count("get_free_disk_space");
  // A read a tick sent just before the pause reaches the mock unheld (no page timers run now).
  await expect.poll(() => reads() - backend.answered("get_free_disk_space")).toBe(0);
  backend.holdDisk = true;
  const before = reads();
  // No settle under the paused clock: the chip, the name, the closed dialog.
  const pick = async (name: string) => {
    await page.getByRole("banner").getByRole("button").first().click();
    await page.getByRole("dialog").getByText(name, { exact: true }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  };
  await pick(fx.profilePilot.name);
  await pick(fx.profileReading.name);
  await pick(fx.profilePilot.name);
  // The free-disk fact the newest pre-flight check was asked with, once every check answered: the line itself may
  // still show the previous reply.
  const asked = async () => {
    // A round trip: page microtasks (the check's effect) ran, its call reached the mock (no timers under the paused clock).
    await page.evaluate(() => Promise.resolve(0));
    await expect.poll(() => backend.count("check_start") - backend.answered("check_start")).toBe(0);
    return backend.calls.filter((c) => c.cmd === "check_start").at(-1)?.args.facts.free_disk ?? null;
  };
  // The first switch started the held read; the others sent none and aged it not at all.
  expect(reads()).toBe(before + 1);
  expect(backend.count("set_active_profile")).toBe(3);
  expect(await asked()).not.toBeNull();
  await expect(disk).toContainText("GB free");
  // Each 1000 ms window holds exactly one 1 Hz tick.
  for (let tick = 1; tick <= 2; tick++) {
    await page.clock.runFor(1000);
    expect(await asked(), `tick ${tick}`).not.toBeNull();
    await expect(disk).toContainText("GB free");
  }
  expect(reads()).toBe(before + 1);
  await page.clock.runFor(1000);
  await expect(disk).toContainText("Disk space unknown");
  expect(reads()).toBe(before + 1);
  backend.releaseDisk();
});

test("missing log folder warns and names where free space was read", async ({ page }) => {
  // The bytes belong to whatever volume holds the ancestor: no 'GB free', a warn naming where the read landed.
  const { backend } = await open(page, { freeDiskBytes: 212 * 1024 ** 3, freeDiskFolderMissing: true });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const disk = page.locator('[data-check="disk"]');
  await expect(disk).toHaveAttribute("data-check-level", "warn");
  await expect(disk).toContainText("Recordings folder not found");
  await expect(disk.locator("[data-check-remedy]")).toContainText("connect it first");
  await expect(disk).not.toContainText("GB free");
  await expect(page.locator('[data-check-pass="disk"]')).toHaveCount(0);
  const details = disk.getByRole("button", { name: "Details" });
  await details.click();
  await expect(disk.locator("[data-check-detail]")).toContainText("Free space was read on /Volumes.");
  await expect(startButton(page)).toBeEnabled();
});

for (const [gb, text, remedy] of [
  [8, "Disk: 8.0 GB free", "Little free space on the recordings drive."],
  [1.2, "Disk: only 1.2 GB free", "A long recording may run out. Free some space first."],
] as const) {
  test(`pre-flight level follows Start: disk ${gb} GB`, async ({ page }) => {
    // Under 10 GB and under 2 GB: both warnings, the second worded more strongly.
    const { backend } = await open(page, { freeDiskBytes: gb * 1024 ** 3 });
    watchMock(backend);
    await page.locator("#session-id-input").fill("P15");
    await settle(page);
    const disk = page.locator('[data-check="disk"]');
    await expect(disk).toHaveAttribute("data-check-level", "warn");
    await expect(disk).toContainText(text);
    await expect(disk.locator("[data-check-remedy]")).toHaveText(remedy);
    // Rust owns the thresholds: no GUI text restates one.
    await expect(disk).not.toContainText(/under \d/i);
    await expect(startButton(page)).toBeEnabled();
  });
}

test("pre-flight level follows Start: warnings only", async ({ page }) => {
  // Validation off alone is the study's choice: its tile, no line under Start.
  const off = { ...fx.profileReading, id: "7f3c2a10-0000-4000-8000-00000000000b", name: "Validation off study", validation_enabled: false };
  const { backend } = await open(page, { profiles: [fx.profileReading, off], activeProfileId: off.id });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P99");
  await settle(page);
  await expect(page.locator('[data-check="validation"]')).toBeVisible();
  await expect(page.locator('[data-check="validation"]')).toHaveAttribute("data-check-level", "warn");
  await expect(tiles(page, "warn")).toHaveCount(1);
  await expect(page.locator("#start-attention")).toHaveCount(0);
  // Label taken, disk 1.2 GB, no consumer: nothing blocks and Enter starts.
  backend.s.broadcaster = fx.broadcasterIdle;
  backend.s.freeDiskBytes = 1.2 * 1024 ** 3;
  await switchTo(page, fx.profileReading.name);
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  await expect(tiles(page, "block")).toHaveCount(0);
  await expect(tiles(page, "warn")).toHaveCount(3, { timeout: 10_000 });
  await expect(startButton(page)).toBeEnabled();
  await expect(blockedReason(page)).toHaveCount(0);
  await expect(page.locator("#start-attention")).toHaveText(/^Check before starting: .+; .+; .+$/);
  await page.locator("#session-id-input").press("Enter");
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
});

// A start in flight names no warn; the line is back once Start is free.
test("no warn line while a start unwinds", async ({ page }) => {
  const { backend } = await open(page, { broadcaster: fx.broadcasterIdle });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P16");
  await settle(page);
  const attention = page.locator("#start-attention");
  await expect(attention).toBeVisible();
  backend.held.add("start_session");
  await startButton(page).click();
  await expect(page.getByText("Preparing session")).toBeVisible();
  backend.held.add("end_session");
  await page.getByRole("button", { name: /Cancel/ }).click();
  backend.s.startSessionRefusal = "cancelled";
  backend.release("start_session");
  // The card is back while the start still unwinds (session busy), once the warm-up card (its Cancel also pinned) faded out.
  await expect(page.locator("[data-warmup-row]")).toHaveCount(0);
  const busy = page.locator("[data-pinned-actions]").getByRole("button", { name: "Cancelling…" });
  await expect(busy).toBeVisible();
  await expect(attention).toHaveCount(0);
  expect(await busy.getAttribute("aria-describedby") ?? "", "no warn description while busy").not.toContain("start-attention");
  backend.release("end_session");
  await expect(attention).toBeVisible({ timeout: 10_000 });
});

/** Left x of each start-card part that must share the reading edge: label, hint and line glyphs; tile, field, Start boxes. */
async function expectOneLeftEdge(page: Page, what: string) {
  const xs: [string, number][] = [];
  for (const l of await page.locator("[data-section-label]").all()) xs.push([`label ${(await l.textContent())!.trim()}`, (await textBox(l)).left]);
  xs.push(["hint", (await textBox(page.locator("#session-id-hint"))).left]);
  const line = page.locator("#start-attention").or(blockedReason(page));
  if ((await line.count()) > 0) xs.push(["line under Start", (await textBox(line)).left]);
  for (const t of await page.locator("[data-device-tile]").all()) xs.push(["device tile", (await t.boundingBox())!.x]);
  xs.push(["name field", (await page.locator("#session-id-input").boundingBox())!.x]);
  xs.push(["Start", (await page.locator("[data-pinned-actions]").getByRole("button", { name: /Start recording/ }).boundingBox())!.x]);
  // Pre-flight tiles and the pass line: one column on the edge.
  const checks = await page.locator("[data-check], [data-check-passes]").evaluateAll((els) => els.map((e) => e.getBoundingClientRect().left));
  xs.push(["first pre-flight column", Math.min(...checks)]);
  // Median, not the first label: one drifting element must not make the others fail.
  const edge = xs.map(([, x]) => x).sort((a, b) => a - b)[Math.floor(xs.length / 2)];
  for (const [name, x] of xs) expect(Math.abs(x - edge), `${what}: ${name} at x ${x.toFixed(1)}, edge ${edge.toFixed(1)}`).toBeLessThanOrEqual(2);
  for (const x of checks) expect(Math.abs(x - edge), `${what}: pre-flight row at x ${x}, edge ${edge}`).toBeLessThanOrEqual(2);
  const sizes = await page.locator("[data-section-label]").evaluateAll((els) => [...new Set(els.map((e) => getComputedStyle(e).fontSize))]);
  expect(sizes, `${what}: section label font sizes`).toHaveLength(1);
  const align = await page.locator("#session-id-input").evaluate((el) => getComputedStyle(el).textAlign);
  expect(["start", "left"], `${what}: name value alignment`).toContain(align);
}

test("start card reads from one left edge", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await settle(page);
  await expectOneLeftEdge(page, "one tracker, ready");
  // The name label labels the field; Device and Pre-flight are headings.
  expect(await page.getByLabel("Session name / ID").getAttribute("id")).toBe("session-id-input");
  await expect(page.getByRole("heading", { name: /pre-flight/i })).toBeVisible();
  await expect(page.getByRole("heading", { name: /^device$/i })).toBeVisible();
});

test("start card reads from one left edge, blocked", async ({ page }) => {
  const { backend } = await open(page, BLOCKED_04);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P14");
  await settle(page);
  await expect(blockedReason(page)).toBeVisible();
  await expectOneLeftEdge(page, "two trackers, blocked");
});

// With no consumer, a broadcast-only profile produces no data anywhere; a recording profile still saves.
test.describe("no consumer remedy follows the profile's recording", () => {
  const noClient = { ...fx.broadcasterConnected, client_count: 0, echoing_clients: 0 };
  test("broadcast-only: nothing receives or saves gaze", async ({ page }) => {
    const bcast = fx.broadcastOnlyProfile;
    const { backend, cap } = await open(page, { profiles: [bcast], activeProfileId: bcast.id, broadcaster: noClient });
    watchMock(backend);
    await settle(page);
    const consumer = page.locator('[data-check="consumer"]');
    await expect(consumer).toHaveAttribute("data-check-level", "warn");
    await expect(consumer).toContainText("No consumer on ws://127.0.0.1:8765");
    await expect(consumer.locator("[data-check-remedy]")).toContainText("Nothing receives or saves gaze until a program connects");
    await expect(consumer.locator("[data-check-remedy]")).not.toContainText("Recording works without one");
    await expect(page.getByRole("button", { name: /Start broadcast/ })).toBeEnabled();
    // One column; the warn tile spans the list.
    const list = (await consumer.locator("..").boundingBox())!;
    expect((await consumer.boundingBox())!.width, "consumer tile full width").toBeGreaterThanOrEqual(0.95 * list.width);
    await cap.shot("03c-ready-broadcast-no-consumer", "Start screen, broadcast-only profile, no consumer: the consumer tile warns that nothing receives or saves gaze until a program connects.", consumer);
  });
  test("recording profile: recording works without one", async ({ page }) => {
    const { backend } = await open(page, { broadcaster: noClient });
    watchMock(backend);
    await settle(page);
    const consumer = page.locator('[data-check="consumer"]');
    await expect(consumer).toHaveAttribute("data-check-level", "warn");
    await expect(consumer).toContainText("No consumer on ws://127.0.0.1:8765");
    await expect(consumer.locator("[data-check-remedy]")).toHaveText("Point the stimulus program at this address. Recording works without one.");
    await expect(consumer.locator("[data-check-remedy]")).not.toContainText("Nothing receives or saves gaze");
    await page.locator("#session-id-input").fill("P81");
    await expect(startButton(page)).toBeEnabled();
  });
});

// Card anchored to the top, checks in app order: a check resolving moves nothing above it.
test("start card holds its place as checks resolve", async ({ page }) => {
  const bcast = fx.broadcastOnlyProfile;
  const noClient = { ...fx.broadcasterConnected, client_count: 0, echoing_clients: 0 };
  const { backend } = await open(page, { profiles: [bcast], activeProfileId: bcast.id, broadcaster: noClient });
  watchMock(backend);
  await settle(page);
  const consumer = page.locator('[data-check="consumer"]');
  await expect(consumer).toHaveAttribute("data-check-level", "warn");
  const card = page.locator("[data-pinned-actions]").locator("..");
  const start = page.getByRole("button", { name: /Start broadcast/ });
  const boxes = async () => {
    const c = (await card.boundingBox())!;
    const area = (await card.locator("..").boundingBox())!;
    return {
      offset: c.y - area.y,
      card: c.y,
      device: (await page.locator("[data-device-tile]").first().boundingBox())!.y,
      tiles: await page.locator("[data-check]").evaluateAll((els) => els.map((e) => [e.getAttribute("data-check")!, e.getBoundingClientRect().top] as [string, number])),
      start: (await start.boundingBox())!.y,
      passes: await page.locator("[data-check-pass]").evaluateAll((els) => els.map((e) => e.getAttribute("data-check-pass")!)),
    };
  };
  const before = await boxes();
  expect(Math.abs(before.offset - 24), `card top ${before.offset} px under its area, no consumer`).toBeLessThanOrEqual(1);
  backend.s.broadcaster = fx.broadcasterConnected;
  await expect(consumer).toHaveCount(0, { timeout: 10_000 });
  await settle(page, 300);
  const after = await boxes();
  expect(Math.abs(after.offset - 24), `card top ${after.offset} px under its area, consumer connected`).toBeLessThanOrEqual(1);
  expect(Math.abs(after.card - before.card), "card top kept").toBeLessThanOrEqual(1);
  expect(Math.abs(after.device - before.device), "first device tile kept").toBeLessThanOrEqual(1);
  for (const [k, y] of before.tiles.slice(0, before.tiles.findIndex(([j]) => j === "consumer"))) {
    const now = after.tiles.find(([j]) => j === k);
    expect(now && Math.abs(now[1] - y), `${k} above the consumer check kept`).toBeLessThanOrEqual(1);
  }
  expect(after.start, `Start moved down (${before.start} -> ${after.start})`).toBeLessThanOrEqual(before.start + 1);
  // The resolved check leaves the tiles and joins the pass line, last in app order.
  expect(after.passes, "pass line gains the consumer").toEqual([...before.passes, "consumer"]);
});

test("typing a taken label moves only what sits below the name check", async ({ page }) => {
  const { backend } = await open(page, BLOCKED_04);
  watchMock(backend);
  const field = page.locator("#session-id-input");
  const card = page.locator("[data-pinned-actions]").locator("..");
  const name = page.locator('[data-check="name"]');
  const at = async () => ({
    card: (await card.boundingBox())!.y,
    field: (await field.boundingBox())!.y,
    trackers: (await page.locator('[data-check="trackers"]').boundingBox())!.y,
    start: (await startButton(page).boundingBox())!.y,
  });
  await field.fill("P1");
  await settle(page);
  await expect(name).toHaveCount(0);
  const free = await at();
  await field.fill("P14");
  await expect(name).toHaveAttribute("data-check-level", "warn", { timeout: 5_000 });
  await settle(page, 300);
  const taken = await at();
  // The tile that appeared plus the list's gap.
  const bound = (await name.boundingBox())!.height + 8;
  await field.fill("P149");
  await expect(name).toHaveCount(0, { timeout: 5_000 });
  await settle(page, 300);
  const back = await at();
  console.log(`U107 typing: Start y P1 ${free.start}, P14 ${taken.start}, P149 ${back.start}; bound ${bound}`);
  for (const [what, now] of [["P14", taken], ["P149", back]] as const) {
    expect(Math.abs(now.card - free.card), `${what}: card top kept`).toBeLessThanOrEqual(1);
    expect(Math.abs(now.field - free.field), `${what}: name field kept`).toBeLessThanOrEqual(1);
    expect(Math.abs(now.trackers - free.trackers), `${what}: tracker tile above the name check kept`).toBeLessThanOrEqual(1);
    expect(Math.abs(now.start - free.start), `${what}: Start moved ${now.start - free.start} px`).toBeLessThanOrEqual(bound + 1);
  }
  expect(Math.abs(back.start - free.start), "Start back where it was").toBeLessThanOrEqual(1);
});

test("passed checks fold into one line", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  await expect(page.locator('[data-check][data-tone-role="tile"]')).toHaveCount(0);
  const row = page.locator("[data-check-passes]");
  await expect(row).toHaveCount(1);
  const entries = row.locator("[data-check-pass]");
  expect(await entries.evaluateAll((els) => els.map((e) => e.getAttribute("data-check-pass"))), "entries in app order").toEqual(["tags", "disk", "consumer"]);
  const section = row.locator("..");
  await expect(section.getByText(/reachable/)).toHaveCount(0);
  await expect(section.getByText("Session name set")).toHaveCount(0);
  const chroma = (c: number[]) => Math.max(...c.slice(0, 3)) - Math.min(...c.slice(0, 3));
  const p = await paintOne(row);
  expect(chroma(p.bg), "pass line: grey fill").toBeLessThan(8);
  expect(chroma(p.border ?? [0, 0, 0]), "pass line: grey border").toBeLessThan(20);
  expect(p.tone, "pass line claims no tone").toBeNull();
  for (const e of await entries.all()) {
    const q = await paintOne(e);
    const what = (await e.textContent())!;
    expect(q.tone, `${what}: claims no tone`).toBeNull();
    const lines = await e.evaluate((el) => el.getBoundingClientRect().height / parseFloat(getComputedStyle(el).lineHeight));
    expect(lines, `${what}: one line`).toBeLessThanOrEqual(1.05);
  }
  await expect(row.locator("svg")).toHaveCount(1);
  const glyph = await paintOne(row.locator('[data-tone-role="icon"]'));
  expect(glyph.fg[1] - Math.max(glyph.fg[0], glyph.fg[2]), "emerald glyph").toBeGreaterThan(30);
  expect(glyph.site, "glyph counts in the preflight paint site").toBe("preflight");
  // No empty tile list above the line: label to line is the section's 8 px gap.
  const label = (await section.locator("[data-section-label]").boundingBox())!;
  const rb = (await row.boundingBox())!;
  expect(Math.abs(rb.y - (label.y + label.height) - 8), `pass line ${rb.y - (label.y + label.height)} px under its label`).toBeLessThanOrEqual(1);
  // With a problem shown, the tile list holds only it; the passes stay in the line.
  backend.s.broadcaster = fx.broadcasterIdle;
  await expect(page.locator('[data-check="consumer"]')).toHaveAttribute("data-check-level", "warn", { timeout: 10_000 });
  await expect(page.locator("[data-check]")).toHaveCount(1);
  await expect(page.locator('[data-check][data-check-level="ok"]')).toHaveCount(0);
  expect(await entries.evaluateAll((els) => els.map((e) => e.getAttribute("data-check-pass"))), "passes beside a problem").toEqual(["tags", "disk"]);
});

// A non-ok tile says what to do in a visible line, never in a hover title; the reason is behind Details.
const remedyOf = (tile: Locator) => tile.locator("[data-check-remedy]");
/** Where a box's text starts: its left edge plus its left padding. */
const textLeft = (loc: Locator) =>
  loc.evaluate(
    (el) =>
      el.getBoundingClientRect().left +
      parseFloat(getComputedStyle(el).paddingLeft),
  );

const NEON_CRITICAL = {
  ...fx.neon,
  device_id: 6,
  label: "Neon C",
  hardware_id: "7a1c4e9b2d3f5069",
  address: "192.168.1.23",
  battery: { level_pct: 4, charging: false, band: "critical", age_s: 5, stale: false, warns: true },
} satisfies Scenario["devices"][number];
const LOW_BATTERY_DEVICES: Scenario["devices"] = [
  {
    ...fx.neon,
    battery: { level_pct: 14, charging: null, band: "low", age_s: 10, stale: false, warns: true },
  },
  {
    ...fx.g3,
    battery: { level_pct: 8, charging: true, band: "critical", age_s: 120, stale: true, warns: true },
  },
  {
    ...fx.neon,
    device_id: 3,
    label: "Neon B",
    hardware_id: "7a1c4e9b2d3f5068",
    address: "192.168.1.22",
    battery: null,
  },
];
const OTHER_HEAD: Scenario["devices"] = [
  { ...fx.neon },
  {
    ...fx.g3,
    calibration_source: "spec_default",
    calibration_miss: { other_head_unit: { recorded: "H1", attached: "H2" } },
  },
];
/** Passed trackers and name checks are no entry: the device list and the filled field say them. */
const BASE_KEYS = ["consumer", "disk", "tags"];
/** Scenario, typed name, every tile and pass entry key expected. */
const REMEDY_RUNS: [string, Partial<Scenario>, string, string[]][] = [
  ["ready, blocked", BLOCKED_04, "P14", [...BASE_KEYS, "trackers", "name"]],
  [
    "ready, low battery",
    { devices: [...LOW_BATTERY_DEVICES, NEON_CRITICAL] },
    "P16",
    [...BASE_KEYS, "battery-Neon A", "battery-G3 lab", "battery-Neon C"],
  ],
  [
    "preflight_lists_each_datasheet_tracker",
    { devices: DATASHEET_DEVICES },
    "P15",
    [
      ...BASE_KEYS,
      "calibration-G3 lab",
      "calibration-G3 hall",
      "calibration-TG03B-080200045983",
    ],
  ],
  ["disk unknown", { freeDiskBytes: null }, "P15", BASE_KEYS],
  [
    "disk 5 GB, no consumer",
    { freeDiskBytes: 5 * 1024 ** 3, broadcaster: fx.broadcasterIdle },
    "P15",
    BASE_KEYS,
  ],
];
/** Tiles that carry no reason, so no Details. */
const NO_DETAILS = /^(battery-|disk$|trackers$)/;

test("pre-flight tiles show every remedy without hover", async ({ page: first }) => {
  for (const [what, over, label, keys] of REMEDY_RUNS) {
    const page = await first.context().newPage();
    const { backend } = await open(page, over);
    watchMock(backend);
    await page.locator("#session-id-input").fill(label);
    await settle(page);
    const found = await page
      .locator("[data-check], [data-check-pass]")
      .evaluateAll((els) => els.map((e) => e.getAttribute("data-check") ?? e.getAttribute("data-check-pass")!));
    expect([...found].sort(), what).toEqual([...keys].sort());
    for (const tile of await page
      .locator('[data-check]:not([data-check-level="ok"])')
      .all()) {
      const key = (await tile.getAttribute("data-check"))!;
      await expect(remedyOf(tile), `${what}: ${key}`).toBeVisible();
      expect(
        (await remedyOf(tile).textContent())!.trim(),
        `${what}: ${key} remedy`,
      ).not.toBe("");
      await expect(tile, `${what}: ${key}`).not.toHaveAttribute("title");
      const consumerWarn =
        key === "consumer" &&
        (await tile.getAttribute("data-check-level")) === "warn";
      if (NO_DETAILS.test(key) || consumerWarn)
        await expect(
          tile.getByRole("button", { name: "Details" }),
          `${what}: ${key}`,
        ).toHaveCount(0);
    }
    await expect(page.locator("[data-check][title]"), what).toHaveCount(0);
  }
});

test("pre-flight names the recording remedy for another head unit", async ({
  page,
}) => {
  const { backend, cap } = await open(page, { devices: OTHER_HEAD });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const tile = page.locator('[data-check="calibration-G3 lab"]');
  await expect(tile).toHaveAttribute("data-check-level", "warn");
  const remedy = remedyOf(tile);
  await expect(remedy).toBeVisible();
  await expect(remedy).toContainText("short recording");
  await expect(remedy).not.toContainText("Not read");
  await expect(remedy).not.toContainText("undefined");
  const details = tile.getByRole("button", { name: "Details" });
  await details.focus();
  await page.keyboard.press("Enter");
  await expect(details).toHaveAttribute("aria-expanded", "true");
  const detail = tile.locator("[data-check-detail]");
  await expect(detail).toContainText("H1");
  await expect(detail).toContainText("H2");
  await expect(remedy).toBeVisible();
  expect(
    Math.abs((await textLeft(detail)) - (await textLeft(remedy))),
    "detail starts at the remedy's left edge",
  ).toBeLessThan(0.5);
  // The detail reads neutral (passes line's colour) under the warn remedy, so the remedy stays the line to act on.
  const colour = (l: Locator) => l.evaluate((e) => getComputedStyle(e).color);
  const passesColour = await colour(page.locator("[data-check-passes]"));
  expect(await colour(detail), "detail colour = passes line").toBe(passesColour);
  expect(await colour(detail), "detail colour differs from the remedy").not.toBe(await colour(remedy));
  await expect(startButton(page)).toBeEnabled();
  await cap.shot(
    "04-ready-other-head-unit",
    "Start screen, a G3 whose card's newest recording came from another head unit: amber pre-flight tile, its line asks for a short recording with these glasses; Details open names both head units.",
    tile,
    { reveal: true },
  );
});

/** `aria-controls` of `button`: no whitespace, and the id resolves to `detail` itself. */
async function controlsOwnDetail(button: Locator, detail: Locator): Promise<string> {
  const id = (await button.getAttribute("aria-controls"))!;
  expect(id).toMatch(/^\S+$/);
  expect(await detail.evaluate((p, id) => document.getElementById(id) === p, id), `${id} resolves to its tile's detail`).toBe(true);
  return id;
}

test("Details survives a level change", async ({ page }) => {
  const { backend } = await open(page, { devices: OTHER_HEAD });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const tile = page.locator('[data-check="calibration-G3 lab"]');
  const details = tile.getByRole("button", { name: "Details: G3 lab: datasheet camera calibration", exact: true });
  await details.click();
  const detail = tile.locator("[data-check-detail]");
  await expect(detail).toBeVisible();
  const before = await controlsOwnDetail(details, detail);
  expect((await tileOrder(page)).map(([k]) => k)).toEqual(["calibration-G3 lab"]);
  const y = (await tile.boundingBox())!.y;
  await page.locator("#session-id-input").fill("");
  await settle(page);
  // The name check turns block and its tile leads (blocks first): the open tile moves down, still open.
  // Its y is traded for blocks-first; what holds is the open state and the same detail.
  await expect(page.locator('[data-check="name"]')).toHaveAttribute("data-check-level", "block");
  expect((await tileOrder(page)).map(([k]) => k), "the new block leads, the open warn follows").toEqual(["name", "calibration-G3 lab"]);
  expect((await tile.boundingBox())!.y, "open tile moved below the new block").toBeGreaterThan(y);
  await expect(details).toHaveAttribute("aria-expanded", "true");
  await expect(detail).toBeVisible();
  expect(await controlsOwnDetail(details, detail)).toBe(before);
});

test("Details ids stay apart for look-alike labels", async ({ page }) => {
  const g3 = OTHER_HEAD[1]!;
  const { backend } = await open(page, {
    devices: [g3, { ...g3, device_id: 3, label: "G3_lab", name: "TG03B-080200045982", hardware_id: "TG03B-080200045982", address: "192.168.1.41" }],
  });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const ids: string[] = [];
  for (const label of ["G3 lab", "G3_lab"]) {
    const tile = page.locator(`[data-check="calibration-${label}"]`);
    await tile.getByRole("button", { name: `Details: ${label}: datasheet camera calibration`, exact: true }).click();
  }
  for (const label of ["G3 lab", "G3_lab"]) {
    const tile = page.locator(`[data-check="calibration-${label}"]`);
    const detail = tile.locator("[data-check-detail]");
    await expect(detail).toBeVisible();
    ids.push(await controlsOwnDetail(tile.getByRole("button", { name: `Details: ${label}: datasheet camera calibration`, exact: true }), detail));
  }
  expect(ids[0]).not.toBe(ids[1]);
});

/** The Reading profile's P14 to P01 plus recordings named `extra`. */
function recordedAs(...extra: string[]): Scenario["recordings"] {
  const base = fx.recordings(fx.profileReading, 14);
  return [
    ...base,
    ...extra.map((label, n) =>
      fx.asRecording(base[0], {
        label,
        name: label,
        session_id: `0b1d99${n}0-0000-4000-8000-00000000abcd`,
        dir_name: `${base[0].dir_name}-${n}`,
        path: `${base[0].path}-${n}`,
      }),
    ),
  ];
}

test("pre-flight retake tile names the retake ID without hover", async ({
  page,
}) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("p14");
  await settle(page);
  const tile = page.locator('[data-check="name"]');
  await expect(tile).toHaveAttribute("data-check-level", "warn");
  await expect(remedyOf(tile)).toBeVisible();
  await expect(remedyOf(tile)).toContainText("p14b");
  await expect(tile).not.toHaveAttribute("title");
  const details = tile.getByRole("button", { name: "Details" });
  await details.focus();
  await page.keyboard.press("Enter");
  await expect(details).toHaveAttribute("aria-expanded", "true");
  await expect(tile.locator("[data-check-detail]")).toContainText(
    "GazePlotter",
  );
  await expect(startButton(page)).toBeEnabled();
  // The taken check and the retake ID read one trimmed, lower-cased set; a typed retake continues from its stem.
  const rows: [string[], string][] = [
    [["P14b"], "p14"],
    [[" p14B "], "p14"],
    [["P14b"], "p14b"],
  ];
  for (const [extra, typed] of rows) {
    const p = await page.context().newPage();
    const again = await open(p, { recordings: recordedAs(...extra) });
    watchMock(again.backend);
    await p.locator("#session-id-input").fill(typed);
    await settle(p);
    const name = p.locator('[data-check="name"]');
    await expect(name, `${extra} typed ${typed}`).toHaveAttribute(
      "data-check-level",
      "warn",
    );
    await expect(remedyOf(name), `${extra} typed ${typed}`).toContainText(
      "p14c",
    );
    await expect(remedyOf(name), `${extra} typed ${typed}`).not.toContainText(
      "p14bb",
    );
  }
});

test("pre-flight remedies keep Start in view: datasheet and low battery 1024x700", async ({
  page,
}) => {
  const lowNeon = {
    ...fx.neon,
    device_id: 7,
    label: "Neon D",
    hardware_id: "7a1c4e9b2d3f5070",
    address: "192.168.1.24",
  };
  const { backend } = await open(page, {
    devices: [
      ...DATASHEET_DEVICES,
      {
        ...lowNeon,
        battery: { level_pct: 12, charging: false, band: "low", age_s: 10, stale: false, warns: true },
      },
    ],
  });
  watchMock(backend);
  await page.setViewportSize({ width: 1024, height: 700 });
  await page.locator("#session-id-input").fill("P15");
  await settle(page, 250);
  await expectInView(page, startButton(page), "Start recording at 1024x700");
  await expectTilesBounded(page, "datasheet and low battery 1024x700");
  for (const tile of await page.locator("[data-check]").all()) {
    const key = await tile.getAttribute("data-check");
    const tb = (await tile.boundingBox())!;
    if ((await remedyOf(tile).count()) > 0)
      expect(
        within((await remedyOf(tile).boundingBox())!, tb),
        `${key}: remedy inside its tile`,
      ).toBe(true);
    const text = (await tile.locator("[data-check-body]").boundingBox())!;
    const lh = parseFloat(await tile.locator("[data-check-body]").evaluate((e) => getComputedStyle(e).lineHeight));
    for (const b of await tile.getByRole("button").all()) {
      const bb = (await b.boundingBox())!;
      // Centred on the first text line (24 px target overhangs a 16 px line).
      expect(
        Math.abs(bb.y + bb.height / 2 - (text.y + lh / 2)),
        `${key}: button on the text's line`,
      ).toBeLessThan(1);
    }
  }
  const grid = await page
    .locator("[data-check]")
    .first()
    .evaluate((el) => {
      const g = el.parentElement!;
      const p = g.parentElement!;
      const cs = getComputedStyle(p);
      return {
        grid: g.getBoundingClientRect().width,
        content:
          p.clientWidth -
          parseFloat(cs.paddingLeft) -
          parseFloat(cs.paddingRight),
      };
    });
  expect(
    Math.abs(grid.grid - grid.content),
    "grid keeps its parent's content width",
  ).toBeLessThan(0.5);
});

test("pre-flight details open by keyboard and close when the detail goes", async ({
  page,
}) => {
  const { backend } = await open(page, { devices: DATASHEET_DEVICES });
  watchMock(backend);
  await page.locator("#session-id-input").fill("P15");
  await settle(page);
  const hall = page.locator('[data-check="calibration-G3 hall"]');
  await expect(remedyOf(hall)).toBeVisible();
  const details = hall.getByRole("button", { name: "Details" });
  await details.focus();
  await page.keyboard.press("Enter");
  await expect(details).toHaveAttribute("aria-expanded", "true");
  const detail = hall.locator("[data-check-detail]");
  await expect(detail).toContainText("no answer within 5 s");
  await expect(remedyOf(hall)).toBeVisible();
  expect(
    Math.abs((await textLeft(detail)) - (await textLeft(remedyOf(hall)))),
    "detail starts at the remedy's left edge",
  ).toBeLessThan(0.5);
  // Its tracker reads its calibration: the tile goes; a later miss brings it back closed.
  const hallAs = (over: Partial<Scenario["devices"][number]>) => {
    backend.s.devices = backend.s.devices.map((d) =>
      d.device_id === 3 ? { ...d, ...over } : d,
    );
  };
  hallAs({ calibration_source: "device", calibration_miss: null });
  await expect(page.locator('[data-check^="calibration-"]')).toHaveCount(2, {
    timeout: 3000,
  });
  hallAs({
    calibration_source: "spec_default",
    calibration_miss: { not_read: "no answer within 5 s" },
  });
  await expect(page.locator('[data-check^="calibration-"]')).toHaveCount(3, {
    timeout: 3000,
  });
  await expect(hall.getByRole("button", { name: "Details" })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await expect(page.locator("[data-check-detail]")).toHaveCount(0);
  await expect(remedyOf(hall)).toBeVisible();
});

/** Internal names no operator reads, beside the live tiles' banned tokens. */
const INTERNAL_NAMES = [
  "spec_default",
  "nothing_to_read",
  "not_read",
  "other_head_unit",
  "calibration_miss",
  "hint",
  "remedy",
  "undefined",
  "null",
];
const WORDING_RUNS: [string, Partial<Scenario>, string][] = [
  ["ready, blocked", BLOCKED_04, "P14"],
  [
    "ready, low battery",
    { devices: [...LOW_BATTERY_DEVICES, NEON_CRITICAL] },
    "P16",
  ],
  [
    "preflight_lists_each_datasheet_tracker",
    { devices: DATASHEET_DEVICES },
    "P15",
  ],
  ["other head unit", { devices: OTHER_HEAD }, "P15"],
  ["retake", {}, "p14"],
];

test("pre-flight tile wording holds with remedies and details", async ({
  page: first,
}) => {
  for (const [what, over, label] of WORDING_RUNS) {
    const page = await first.context().newPage();
    const { backend } = await open(page, over);
    watchMock(backend);
    await page.locator("#session-id-input").fill(label);
    await settle(page);
    for (const b of await page
      .locator("[data-check]")
      .getByRole("button", { name: "Details" })
      .all())
      await b.click();
    for (const tile of await page.locator("[data-check]").all()) {
      const key = await tile.getAttribute("data-check");
      await expectPlainTile(tile, `${what}: ${key}`);
      const text = (await tile.textContent())!;
      for (const n of INTERNAL_NAMES)
        expect(text.includes(n), `${what}: ${key} holds "${n}"`).toBe(false);
    }
  }
});

// Start acts on the app's reply for the name as typed now, never on the reply shown.
test("Enter right after typing a name starts with it", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const name = page.locator("#session-id-input");
  await name.fill("");
  await expect(blockedReason(page)).toContainText("enter a session name");
  await name.fill("P31");
  await name.press("Enter");
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  const starts = backend.calls.filter((c) => c.cmd === "start_session");
  expect(starts.map((c) => c.args.label)).toEqual(["P31"]);
});

test("Enter right after clearing the name does not start", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const name = page.locator("#session-id-input");
  await name.fill("P31");
  await expect(startButton(page)).not.toHaveAttribute("aria-disabled", "true");
  await name.fill("");
  await name.press("Enter");
  await expect(blockedReason(page)).toContainText("enter a session name");
  await settle(page, 300);
  expect(backend.count("start_session")).toBe(0);
});

test("Start reads checking until the first reply", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  backend.held.add("check_start");
  await reloadApp(page);
  const start = startButton(page);
  const name = page.locator("#session-id-input");
  await name.fill("P31");
  await expect(start).toHaveAttribute("aria-disabled", "true");
  await expect(blockedReason(page)).toHaveCount(0);
  await expect(page.locator("[data-check]")).toHaveCount(0);
  await name.press("Enter");
  await settle(page, 300);
  expect(backend.count("start_session")).toBe(0);
  backend.release("check_start");
  await expect(start).not.toHaveAttribute("aria-disabled", "true");
  await expect(page.locator("[data-check-passes]")).toBeVisible();
  expect(backend.count("start_session"), "the Enter while checking never starts later").toBe(0);
});

test("Start stays enabled across status ticks", async ({ page }) => {
  // A consumer is connected: its counters, a battery's reading age and an unreachable tracker's seconds move every tick; no check reads them.
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("#session-id-input").fill("P31");
  const start = startButton(page);
  await expect(start).not.toHaveAttribute("aria-disabled", "true");
  await settle(page, 300);
  const asked = backend.count("check_start");
  await start.evaluate((el) => {
    const w = window as unknown as { startFlips: number };
    w.startFlips = 0;
    new MutationObserver(() => {
      if (el.getAttribute("aria-disabled") === "true") w.startFlips++;
    }).observe(el, { attributes: true, attributeFilter: ["aria-disabled"] });
  });
  for (let i = 1; i <= 3; i++) {
    const b = backend.s.broadcaster;
    backend.s.broadcaster = { ...b, throughput: b.throughput + 7, echo_count: b.echo_count + 200, last_pong_rtt_ms: 0.6 + i / 10, c_rt_ms_last: 1 + i };
    backend.s.devices = backend.s.devices.map((d) => (d.battery ? { ...d, battery: { ...d.battery, age_s: d.battery.age_s + 1 } } : d));
    const polls = backend.count("get_system_status");
    await expect.poll(() => backend.count("get_system_status")).toBeGreaterThan(polls);
    await settle(page, 100);
  }
  expect(await page.evaluate(() => (window as unknown as { startFlips: number }).startFlips)).toBe(0);
  await expect(start).not.toHaveAttribute("aria-disabled", "true");
  expect(backend.count("check_start"), "no rule-relevant fact changed").toBe(asked);
});

/** One row per pre-flight tile: its height, whether its body is one line, body right, button box. */
const preflightRows = (page: Page) =>
  page.locator("[data-check]").evaluateAll((tiles) =>
    tiles.map((t) => {
      const body = t.querySelector("[data-check-body]")!;
      const b = body.getBoundingClientRect();
      const btn = t.querySelector(":scope > button")?.getBoundingClientRect() ?? null;
      return {
        key: t.getAttribute("data-check"),
        h: t.getBoundingClientRect().height,
        lines: Math.round(b.height / parseFloat(getComputedStyle(body).lineHeight)),
        bodyRight: b.right,
        btn: btn && { right: btn.right, h: btn.height },
      };
    }),
  );

/** Tiles of one line count share one height, button or not; `minSingle` single-line tiles at least. */
async function expectOnePitch(page: Page, what: string, button: string, minSingle: number) {
  await atWidths(page, async (width) => {
    const w = `${what} at ${width}`;
    const rows = await preflightRows(page);
    expect(rows.filter((r) => r.lines === 1).length, `${w}: single-line tiles ${JSON.stringify(rows)}`).toBeGreaterThanOrEqual(minSingle);
    const groups = [...new Set(rows.map((r) => r.lines))].map((n) => rows.filter((r) => r.lines === n));
    expect(groups.some((g) => g.some((r) => r.btn) && g.some((r) => !r.btn)), `${w}: tiles of one line count with and without ${button} ${JSON.stringify(rows)}`).toBe(true);
    for (const g of groups) {
      const hs = g.map((r) => r.h);
      expect(Math.max(...hs) - Math.min(...hs), `${w}: ${g[0].lines}-line tile heights ${JSON.stringify(g)}`).toBeLessThanOrEqual(1);
    }
    const rights = rows.map((r) => r.bodyRight);
    expect(Math.max(...rights) - Math.min(...rights), `${w}: fact right edges ${JSON.stringify(rows)}`).toBeLessThanOrEqual(1);
    const btns = rows.flatMap((r) => (r.btn ? [r.btn] : []));
    expect(Math.max(...btns.map((b) => b.right)) - Math.min(...btns.map((b) => b.right)), `${w}: button right edges`).toBeLessThanOrEqual(1);
    for (const b of btns) expect(b.h, `${w}: ${button} >= 24 px`).toBeGreaterThanOrEqual(24);
  });
}

// One grid per tile with a fixed button track: a button never changes the row's pitch or the fact's width.
test.describe("pre-flight rows keep one pitch and one button column", () => {
  test("04-ready-blocked, Details rows", async ({ page }) => {
    const { backend } = await open(page, { ...BLOCKED_04, recordings: fx.withOlderFormat(fx.recordings(fx.profileReading, 14)) });
    watchMock(backend);
    await page.locator("#session-id-input").fill("P14");
    await settle(page);
    await expectOnePitch(page, "blocked", "Details", 2);
  });
  test("Ready, nobody on the port, Copy row", async ({ page }) => {
    // The consumer fact + remedy take two lines at every width: the disk tile is the buttonless two-line peer.
    const { backend } = await open(page, { broadcaster: fx.broadcasterIdle, freeDiskBytes: 1.2 * 1024 ** 3 });
    watchMock(backend);
    await page.locator("#session-id-input").fill("P15");
    await settle(page, 250);
    await expect(page.locator('[data-check="consumer"]').getByRole("button", { name: "Copy" })).toBeVisible();
    await expectOnePitch(page, "ready", "Copy", 0);
  });
});
