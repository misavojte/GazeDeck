import { test, expect, watchMock, open, goLive, liveTile, openSessions, runDone, badges, startEpisode, completeEpisode, showEpisode, pushToast } from "./gui";
import type { Page } from "@playwright/test";
import { TONE } from "../../app/lib/tone";
import { settle } from "../capture";
import * as fx from "../fixtures";
import { SHORT_STEP, OVER, runningRecording, EVERY_VERDICT, everyVerdictEpisodes, BLOCKED_04 } from "../fixtures";
import type { DeviceLink, DeviceLiveState, SurfaceLiveState } from "../../app/lib/types";
import { type Paint, paints, paintOne, contrast, composite, sameColour } from "./paint";

/** Text inside a device tile frame holds AA on what the frame paints under
 *  it, in every tone (a rose-50/40 bad frame would take the tile's
 *  slate-500 meta text to 4.4:1). Decorative punctuation (the tally's
 *  middots) is not text to read and is skipped. Polled: the frame animates
 *  its colours (`transition-all`). */
async function expectFrameTextAA(page: Page, where: string) {
  const texts = page.locator('xpath=//*[@data-tone-role="frame"]//*[text()[normalize-space()]]');
  await expect
    .poll(
      async () => {
        const ps = (await paints(texts)).filter((p) => /[\p{L}\p{N}]/u.test(p.text));
        if (ps.length === 0) return ["no text found in a frame"];
        return ps
          .map((p) => {
            const fill = composite(p.bg, p.under);
            const fg = p.fg[3] < 1 ? composite(p.fg, fill) : p.fg;
            return { p, c: contrast(fg, fill) };
          })
          .filter(({ c }) => c < 4.5)
          .map(({ p, c }) => `"${p.text}" ${c.toFixed(2)}:1`);
      },
      { message: `${where}: text in a device tile frame below 4.5:1` },
    )
    .toEqual([]);
}

test("a selected device keeps its tone", async ({ page }) => {
  const { backend } = await goLive(page, { devices: [{ ...fx.neon }, { ...fx.g3 }] });
  const a = liveTile(page, "Neon A");
  const b = liveTile(page, "G3 lab");
  await a.click();
  const links: [string, DeviceLink, string][] = [
    ["bad", { kind: "reconnecting", stream: "video", attempt: 2, error: "RTSP read timed out", gaze_flowing: false }, "reconnecting"],
    ["info", { kind: "connecting" }, "connecting"],
    ["ok", { kind: "streaming" }, "streaming"],
  ];
  const frameBorders: number[][] = [];
  const ringColours: number[][] = [];
  for (const [tone, link, name] of links) {
    backend.s.live = () => fx.liveStreaming(link);
    for (const d of [fx.neon, fx.g3]) await backend.emit("device:live_state", { device_id: d.device_id, state: fx.liveStreaming(link) });
    await settle(page, 300);
    // Off the tiles: a hovered ok frame reads its hover border.
    await page.mouse.move(0, 0);
    await expect(a, name).toHaveAttribute("aria-pressed", "true");
    await expect(b, name).toHaveAttribute("aria-pressed", "false");
    await expect(a, name).toHaveAttribute("data-tone", tone);
    await expect(b, name).toHaveAttribute("data-tone", tone);
    // Selection adds a ring; it never replaces the tone's border or fill.
    await expect
      .poll(
        async () => {
          const [pa, pb] = [await paintOne(a), await paintOne(b)];
          return { border: sameColour(pa.border, pb.border), bg: sameColour(pa.bg, pb.bg), selectedRing: !!pa.ring, otherRing: !!pb.ring };
        },
        { message: `${name}: tone frame kept under the selection` },
      )
      .toEqual({ border: true, bg: true, selectedRing: true, otherRing: false });
    const pa = await paintOne(a);
    frameBorders.push(pa.border!);
    ringColours.push(pa.ring!.rgb);
    // WCAG 1.4.11: the ring against the panel the tiles sit on.
    expect(contrast(pa.ring!.rgb, pa.under), `${name}: ring on the panel`).toBeGreaterThanOrEqual(3);
    await expectFrameTextAA(page, name);
  }
  // No tone's hue: the ring is none of the frame borders.
  for (const r of ringColours) for (const f of frameBorders) expect(sameColour(r.slice(0, 3), f.slice(0, 3)), `ring ${r} vs frame ${f}`).toBe(false);

  // Keyboard focus on the selected tile of a lost link: the brand outline
  // sits fully outside the ring, in another colour, and both are drawn.
  backend.s.live = () => fx.liveDegraded();
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveDegraded() });
  await settle(page, 300);
  await expect(a).toHaveAttribute("data-tone", "bad");
  // The click above focused it by pointer; reach it by keyboard instead.
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  for (let i = 0; i < 80; i++) {
    await page.keyboard.press("Tab");
    if (await a.evaluate((el) => el === document.activeElement)) break;
  }
  await expect(a).toBeFocused();
  const brand = await page.evaluate(() => {
    const c = document.createElement("canvas").getContext("2d")!;
    c.fillStyle = getComputedStyle(document.documentElement).getPropertyValue("--color-brand").trim();
    c.fillRect(0, 0, 1, 1);
    return [...c.getImageData(0, 0, 1, 1).data].slice(0, 3);
  });
  const f = await paintOne(a);
  expect(f.outline.style).toBe("solid");
  expect(f.outline.width).toBe(2);
  expect(f.outline.rgb.slice(0, 3), "outline in the brand colour").toEqual(brand);
  expect(f.ring, "selection ring still drawn while focused").not.toBeNull();
  expect(f.outline.offset, "outline outside the ring").toBeGreaterThanOrEqual(f.ring!.spread);
  expect(sameColour(f.outline.rgb.slice(0, 3), f.ring!.rgb.slice(0, 3)), "outline and ring differ").toBe(false);
});

/** Every SVG text in the open detail dialog holds 4.5:1 on what is painted under it. */
async function expectDialogSvgTextAA(p: Page, where: string, plotted = true) {
  await p.mouse.move(0, 0);
  const ps = (await paints(p.getByRole("dialog").locator("svg text"))).filter((x) => x.text !== "");
  if (plotted) expect(ps.length, `${where}: svg text in the detail`).toBeGreaterThan(0);
  for (const x of ps) expect(contrast(x.fg, x.under), `${where}: svg text "${x.text}"`).toBeGreaterThanOrEqual(4.5);
}

/** A caption on the scene video holds 4.5:1 on its own fill over a grey 205 and a white frame. */
async function expectCaptionsAA(p: Page, where: string) {
  await p.mouse.move(0, 0);
  const ps = await paints(p.locator("[data-tone-role=caption]"));
  expect(ps.length, `${where}: captions`).toBeGreaterThan(0);
  for (const x of ps) {
    for (const grey of [205, 255]) {
      expect(contrast(x.fg, composite(x.bg, [grey, grey, grey, 1])), `${where}: caption "${x.text}" over grey ${grey}`).toBeGreaterThanOrEqual(4.5);
    }
  }
}

/** One status chip's shape as computed: what `BADGE` sets, and the faces of the text inside it. */
type Chip = { site: string; text: string; summary: boolean; analyseRow: boolean; shape: string; height: number; own: string; inner: string[] };
type EpisodePair = { th: number; vh: number; tp: string[]; vp: string[] };

/** Badge census: every visible chip's shape, and each live episode row's timing chip beside its verdict. */
async function chips(p: Page): Promise<{ chips: Chip[]; pairs: EpisodePair[] }> {
  const found = await p.locator("[data-tone-role=badge]").evaluateAll((els) =>
    els
      .filter((e) => e.getClientRects().length > 0)
      .map((e) => {
        const cs = getComputedStyle(e);
        const face = (s: CSSStyleDeclaration) => `${s.fontFamily}|${s.fontWeight}`;
        const inner = new Set<string>();
        for (const d of Array.from(e.querySelectorAll("*"))) {
          if (Array.from(d.childNodes).some((n) => n.nodeType === Node.TEXT_NODE && n.textContent!.trim() !== "")) inner.add(face(getComputedStyle(d)));
        }
        const shape = [cs.fontSize, cs.fontWeight, cs.lineHeight, cs.paddingTop, cs.paddingRight, cs.paddingBottom, cs.paddingLeft, cs.borderTopLeftRadius, cs.borderTopWidth, cs.fontFamily].join(" ; ");
        return {
          site: e.getAttribute("data-testid") ?? (e.hasAttribute("data-quality") ? "quality" : "badge"),
          text: (e.textContent ?? "").trim(),
          summary: !!e.closest("[data-saved-quality]"),
          analyseRow: !!e.closest("[data-session-row]"),
          shape,
          height: e.getBoundingClientRect().height,
          own: face(cs),
          inner: [...inner],
        };
      }),
  );
  const pairs = await p.locator("[data-testid=episode-row]").evaluateAll((rows) =>
    rows.flatMap((r) => {
      const t = r.querySelector("[data-testid=timing-chip]");
      const v = r.querySelector("[data-testid=verdict-badge]");
      if (!t || !v) return [];
      const [st, sv] = [getComputedStyle(t), getComputedStyle(v)];
      return [{ th: t.getBoundingClientRect().height, vh: v.getBoundingClientRect().height, tp: [st.paddingLeft, st.paddingRight], vp: [sv.paddingLeft, sv.paddingRight] }];
    }),
  );
  return { chips: found, pairs };
}

/** `BADGE.sm` height: leading-4 (16) + py-px (2) + border (2). */
const SM_CHIP_H = 20;

test("one tone, one colour", async ({ page }) => {
  const all: Paint[] = [];
  const shapes: Chip[] = [];
  const pairs: EpisodePair[] = [];
  const collect = async (p: Page, badgeSite?: string) => {
    await p.mouse.move(0, 0);
    const ps = await paints(p.locator("[data-tone-role]"));
    all.push(...ps.map((x) => (badgeSite && x.site === "verdict-badge" ? { ...x, site: badgeSite } : x)));
    const c = await chips(p);
    shapes.push(...c.chips);
    pairs.push(...c.pairs);
  };

  // The blocked Start screen, with a warning and an error toast.
  const first = await open(page, BLOCKED_04);
  watchMock(first.backend);
  await page.locator("#session-id-input").fill("P14");
  await first.backend.emit("device:log", { device_id: 1, level: "WARN", message: "Neon A: phone battery at 12%; charge it before the next participant", topic: "general" });
  await first.backend.emit("device:log", { device_id: 1, level: "ERROR", message: "G3 lab: calibration could not be read: HTTP 404", topic: "general" });
  // Sticky: a timed info toast could expire before the census reads it.
  await pushToast(page, "info", "Profile saved", true);
  await settle(page, 300);
  await collect(page);
  // A blocked Start takes no tone; its shown reason is bad text.
  const blockedStart = page.getByRole("button", { name: /Start (recording|broadcast)/ });
  await expect(blockedStart).not.toHaveAttribute("data-tone", /.*/);
  const reasonId = (await blockedStart.getAttribute("aria-describedby"))!.split(" ")[0];
  await expect(page.locator(`[id="${reasonId}"]`)).toHaveAttribute("data-tone", "bad");
  await expect(page.locator(`[id="${reasonId}"]`)).toHaveAttribute("data-tone-role", "text");
  // The unreachable Neon A: a bad frame on the Start screen.
  await expect(page.locator('[data-tone-role="frame"][data-tone="bad"]')).toHaveCount(1);
  await expectFrameTextAA(page, "blocked Start");
  first.backend.stop();
  expect([...first.backend.unknown]).toEqual([]);

  // A second page: the ready Start screen, then a session with two trackers.
  // The Neon's episode is too short to trust and its timing unmeasured; the
  // G3's is inaccurate with good timing; the G3 holds one surface from one
  // tag and does not see the other.
  const live = await page.context().newPage();
  const untrusted = { ...fx.deviceMetrics("Neon A", false), accuracy_threshold_deg: 0.5 };
  const { backend } = await open(live, {
    devices: [{ ...fx.neon }, { ...fx.g3 }],
    recordings: [...fx.recordings(fx.profileReading, 14), runningRecording()],
    windowSurfaces: (id) => (id === fx.g3.device_id ? [fx.counts(30, 24, 6, 20, 0), fx.counts(30, 0, 30)] : undefined),
    validationResult: {
      verdict: "points_step_short",
      warnings: [SHORT_STEP],
      conditions: ["points_step_short", "beyond_layout_reach"],
      device: untrusted,
    },
  });
  watchMock(backend);
  await live.locator("#session-id-input").fill("P15");
  await settle(live, 300);
  await collect(live);
  const readyStart = live.getByRole("button", { name: /Start recording/ });
  await expect(readyStart).toHaveAttribute("data-tone", "ok");
  await expect(readyStart).toHaveAttribute("data-tone-role", "action");
  await readyStart.click();
  await expect(live.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(live, 1500);
  await expect(live.getByRole("button", { name: /Stop recording/ })).toHaveAttribute("data-tone", "bad");
  await expect(live.getByRole("button", { name: /Stop recording/ })).toHaveAttribute("data-tone-role", "action");
  await collect(live);
  // The operator mark carries no tone: an instant, not a running activity.
  await live.getByTestId("mark").click();
  await expect(live.locator("[data-mark-count]")).toHaveText("· 1");
  await expect(live.getByTestId("mark-row")).toHaveCount(1);
  await collect(live);
  // A link connecting again is start-up running as expected: info tile.
  const live0 = backend.s.live;
  backend.s.live = (id) => (id === fx.neon.device_id ? fx.liveStreaming({ kind: "connecting" }) : live0(id));
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming({ kind: "connecting" }) });
  await settle(live, 300);
  await expect(liveTile(live, "Neon A")).toHaveAttribute("data-tone", "info");
  await collect(live);
  backend.s.live = live0;
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: live0(fx.neon.device_id) });
  await settle(live, 300);
  // Pending rings, the validating lines, the gate countdown (no tone).
  await startEpisode(live);
  await collect(live);
  await expect(live.locator('[data-validating-line][data-tone="info"]')).toHaveCount(2);
  await live.mouse.move(0, 0);
  const countdown = await paintOne(live.locator("[data-finish]"));
  expect(countdown.tone, "the gate countdown has no tone").toBeNull();
  // Past the cap with points unseen: Finish early, a warn action.
  const capNow = await live.evaluate(() => Date.now());
  await live.clock.setFixedTime(new Date(capNow + 25_000));
  // With the nodding step's hint chip, from the app's progress.
  backend.progress = { ...backend.progress, nod_due: true, nod_due_in_s: 0, hint: "slower" };
  await backend.emit("device:live_state", { device_id: fx.neon.device_id, state: fx.liveStreaming() });
  await settle(live, 300);
  await expect(live.locator('[data-finish][data-tone="warn"]')).toBeVisible();
  await expect(live.getByTestId("hint-chip").first()).toBeVisible();
  await collect(live);
  await completeEpisode(live, backend);
  await showEpisode(live);
  await collect(live);
  await live.getByRole("button", { name: /full detail/ }).click();
  await settle(live);
  // Too short to trust: no plot, so possibly no svg text.
  await expectDialogSvgTextAA(live, "Neon A detail", false);
  // Chance matches judge no tile and earn no remedy.
  await expect(live.getByRole("dialog").getByTestId("tile-median-acc")).toHaveAttribute("data-tone", "neutral");
  await expect(live.getByRole("dialog").getByText(/Consider recalibrating/)).toHaveCount(0);
  await collect(live);
  await live.keyboard.press("Escape");
  await settle(live);
  backend.s.validationResult = {
    verdict: "accuracy_over_threshold",
    warnings: [OVER],
    device: { ...fx.deviceMetrics("G3 lab", true), device_id: fx.g3.device_id, accuracy_threshold_deg: 0.5 },
  };
  await liveTile(live, "G3 lab").click();
  await settle(live);
  await startEpisode(live);
  await completeEpisode(live, backend, fx.g3.device_id);
  await showEpisode(live);
  await collect(live);
  await live.getByRole("button", { name: /full detail/ }).click();
  await settle(live);
  // An inaccurate target's plot mark is a warn icon, held to every other warn icon.
  const g3Icons = await live.getByRole("dialog").locator("[data-tone-role=icon]").evaluateAll((els) => els.map((e) => `${e.tagName}:${e.getAttribute("data-tone")}`));
  expect(g3Icons.filter((t) => t.endsWith(":warn")).length, `warn plot marks in the G3 detail (${g3Icons.join(" ")})`).toBeGreaterThan(0);
  await expectDialogSvgTextAA(live, "G3 detail");
  await collect(live);
  await live.keyboard.press("Escape");
  await settle(live);
  await live.close();

  // Every caption on the scene video (pose chips, lost link, refused pose, pose-lost icon) and every
  // status word on the telemetry strip (stale probe, silent consumer, missed, residual over the gate).
  const scene = await page.context().newPage();
  const sc = await goLive(scene);
  await scene.getByRole("button", { name: "Charts" }).click();
  sc.backend.s.windowPatch = (w) => ({ ...w, probe: w.probe && { ...w.probe, age_s: 40, fresh: false }, pose: w.pose.map((b) => ({ ...b, residual_max: 9 })) });
  sc.backend.s.broadcaster = { ...fx.broadcasterConnected, echoing_clients: 0, consumer_lagged: 3 };
  const posed = (patch: Partial<SurfaceLiveState>): DeviceLiveState => {
    const s = fx.liveStreaming();
    return { ...s, surfaces: [{ ...s.surfaces[0], ...patch }, s.surfaces[1]] };
  };
  const show = async (st: DeviceLiveState) => {
    sc.backend.s.live = () => st;
    await sc.backend.emit("device:live_state", { device_id: fx.neon.device_id, state: st });
    await settle(scene, 600);
  };
  await show(posed({ pose_forward_blur: true }));
  await expect(scene.getByText("pose: forward blur")).toHaveAttribute("data-tone", "warn");
  await expectCaptionsAA(scene, "forward blur");
  await collect(scene);
  await show(posed({ pose_tracked: true }));
  await expect(scene.getByText("pose: one tag")).toHaveAttribute("data-tone", "info");
  await expectCaptionsAA(scene, "one tag");
  await collect(scene);
  // Monitor not found and refused, sheet seen nowhere: the monitor's two shares are both rose, so one share painted
  // apart from its tone breaks "one fill".
  const prevWindowSurfaces = sc.backend.s.windowSurfaces;
  sc.backend.s.windowSurfaces = () => [fx.counts(30, 0, 20), fx.counts(30, 0, 30)];
  await expect(scene.locator('[data-tone-role="fill"][data-tone="bad"]')).toHaveCount(2, { timeout: 3000 });
  await collect(scene);
  sc.backend.s.windowSurfaces = prevWindowSurfaces;
  await show(fx.liveDegraded());
  await expect(scene.getByTestId("link-lost-banner")).toHaveAttribute("data-tone-role", "caption");
  await expect(scene.getByTestId("pose-refused-panel")).toHaveAttribute("data-tone-role", "caption");
  await expectCaptionsAA(scene, "lost link, refused pose");
  const strip = scene.locator("[data-telemetry-strip]");
  for (const word of [/· 40 s$/, /^echo 0\/1$/, /^missed 3$/, /^9(\.0+)? px$/]) {
    await expect(strip.getByText(word), `${word} on the strip`).toHaveAttribute("data-tone-role", "ink", { timeout: 5000 });
  }
  await scene.mouse.move(0, 0);
  for (const x of await paints(strip.locator("[data-tone-role=ink]"))) {
    expect(contrast(x.fg, x.under), `strip ink "${x.text}" on the strip`).toBeGreaterThanOrEqual(4.5);
  }
  await collect(scene);
  await show(fx.liveStreaming());
  await startEpisode(scene);
  // Past the pose grace.
  const graceNow = await scene.evaluate(() => Date.now());
  await scene.clock.setFixedTime(new Date(graceNow + 2_000));
  await show(fx.liveDegraded());
  await expect(scene.getByTestId("pose-lost-warning")).toBeVisible();
  await expectCaptionsAA(scene, "pose lost");
  await collect(scene);
  await scene.close();

  // A warm-up: a device still connecting reads info.
  const warm = await page.context().newPage();
  const warming = await open(warm, { stuckInWarmup: true });
  watchMock(warming.backend);
  await warm.locator("#session-id-input").fill("P15");
  await warm.getByRole("button", { name: /Start recording/ }).click();
  await expect(warm.locator('[data-warmup-word][data-tone="info"]')).toHaveCount(1);
  await collect(warm);
  await warm.getByRole("button", { name: /Cancel/ }).click();
  warming.backend.stop();
  expect([...warming.backend.unknown]).toEqual([]);
  watchMock(backend);
  await warm.close();

  // Broadcast-only Start and live: the chip word and the notices read info, held to every other info.
  const bcast = await page.context().newPage();
  const bo = await open(bcast, { profiles: [fx.broadcastOnlyProfile], activeProfileId: fx.broadcastOnlyProfile.id });
  watchMock(bo.backend);
  await expect(bcast.getByTestId("not-recording-start")).toHaveAttribute("data-tone", "info");
  await settle(bcast, 300);
  await collect(bcast);
  await bcast.getByRole("button", { name: /Start broadcast/ }).click();
  await expect(bcast.getByRole("button", { name: /Stop broadcast/ })).toBeVisible({ timeout: 20_000 });
  await settle(bcast, 1500);
  await expect(bcast.getByTestId("not-recording")).toHaveAttribute("data-tone", "info");
  await collect(bcast);
  await bcast.close();

  // A third page: the recorded episode list, one episode per verdict.
  const list = await page.context().newPage();
  await openSessions(list, { validationEpisodes: everyVerdictEpisodes });
  await runDone(list);
  for (const d of await list.locator("[data-disclosure]").all()) await d.click();
  await list.locator('[data-detail="validation"]').first().click();
  await settle(list);
  await expect(badges(list.getByRole("dialog"))).toHaveCount(EVERY_VERDICT.length);
  await collect(list, "episode list");
  await list.close();
  expect(new Set(all.filter((p) => p.site === "episode list").map((p) => p.tone)), "episode list tones").toEqual(new Set(["ok", "warn", "bad"]));

  // A fourth page: the Analyse table. Quality words are coloured by state through TONE
  // (usable ok, check warn, problem bad), held to every other tile of their tone.
  const sessions = await page.context().newPage();
  await openSessions(sessions);
  await runDone(sessions);
  // An opened row: the plain list's quality word beside the detail's per-device words.
  await sessions.locator("[data-disclosure]").first().click();
  await settle(sessions);
  await collect(sessions);
  const words = all.filter((p) => p.site === "quality word");
  expect(new Set(words.map((p) => p.tone)), "quality word tones").toEqual(new Set(["ok", "warn", "bad"]));
  expect(new Set(words.map((p) => JSON.stringify(p.bg))).size, "distinct quality fills").toBeLessThanOrEqual(3);
  for (const t of new Set(words.map((p) => p.tone))) {
    expect(words.every((p) => p.role === "badge"), "quality words are badges").toBe(true);
    expect(all.some((p) => p.role === "badge" && p.tone === t && p.site !== "quality word"), `a ${t} badge elsewhere to hold the quality words to`).toBe(true);
  }
  await sessions.close();

  // A fifth page: the troubleshoot dialog, whose mDNS Notice carries a glyph.
  const help = await page.context().newPage();
  await open(help, { devices: [], connectRefused: "Cannot connect to 10.0.0.9:8080: Failed to reach device: connection refused" });
  await help.getByRole("button", { name: "Cannot find your device?" }).click();
  await settle(help);
  await collect(help);
  // A failed manual connect: red message and red border on the focused address field.
  await help.getByRole("textbox", { name: "Address", exact: true }).fill("10.0.0.9");
  await help.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(help.getByRole("dialog").getByRole("alert")).toBeVisible();
  await expect(help.getByRole("textbox", { name: "Address", exact: true })).toBeFocused();
  const before = all.length;
  await collect(help);
  const rose = await help.evaluate(() => {
    const e = document.createElement("i");
    e.style.color = "var(--color-rose-600)";
    document.body.append(e);
    const c = getComputedStyle(e).color;
    e.remove();
    const g = document.createElement("canvas").getContext("2d")!;
    g.fillStyle = c;
    g.fillRect(0, 0, 1, 1);
    const [r, gr, b] = g.getImageData(0, 0, 1, 1).data;
    return `rgb(${r}, ${gr}, ${b})`;
  });
  await help.close();
  const failed = all.filter((p) => p.tone === "bad" && p.text.startsWith("Cannot connect to"));
  expect(failed.some((p) => p.role === "text"), "the failed manual connect message is bad text").toBe(true);
  const badField = all.slice(before).filter((p) => p.role === "field" && p.tone === "bad");
  expect(badField.length, "the focused invalid address field is a bad field").toBeGreaterThan(0);
  for (const p of badField) expect(p.border && `rgb(${p.border.slice(0, 3).join(", ")})`, "an invalid field border is tone red").toBe(rose);

  // Every toned panel is a Notice. Its tiles must be here, warn and bad,
  // so a Notice ignoring its tone cannot pass by being absent.
  const notices = all.filter((p) => p.site === "notice" && p.role === "tile");
  expect(notices.some((p) => p.tone === "warn"), "a warn Notice (troubleshoot mDNS, episode conditions)").toBe(true);
  expect(notices.some((p) => p.tone === "bad"), "a bad Notice (episode conditions holding a bad line)").toBe(true);
  expect(all.some((p) => p.site === "notice" && p.role === "icon" && p.tone === "warn"), "the Notice glyph").toBe(true);

  const TONES = ["ok", "info", "warn", "bad", "neutral"];
  for (const p of all) expect(TONES, `data-tone of a ${p.role} at ${p.site}`).toContain(p.tone);
  const key = (c: number[] | null) => JSON.stringify(c);
  const sitesOf = (role: string, tone: string) => new Set(all.filter((p) => p.role === role && p.tone === tone).map((p) => p.site));
  for (const tone of TONES) {
    for (const role of ["tile", "badge", "text", "strong", "icon", "well", "frame", "ring", "caption", "action", "field", "ink", "fill"]) {
      const ps = all.filter((p) => p.role === role && p.tone === tone);
      if (ps.length === 0) continue;
      const where = `${role} ${tone} (${[...new Set(ps.map((p) => p.site))].join(", ")})`;
      // A fill is an empty span: its text colour is the row's, not its own.
      if (role !== "fill") expect(new Set(ps.map((p) => key(p.fg))).size, `${where}: one text colour`).toBe(1);
      if (role === "text" || role === "strong" || role === "ink") continue;
      expect(new Set(ps.map((p) => key(p.bg))).size, `${where}: one fill`).toBe(1);
      const borders = ps.filter((p) => p.border).map((p) => key(p.border));
      expect(new Set(borders).size, `${where}: one border colour`).toBeLessThanOrEqual(1);
      // Tile text holds AA on its own fill; an action button too.
      if (role === "tile" || role === "badge" || role === "action") for (const p of ps) expect(contrast(p.fg, composite(p.bg, p.under)), `${where}: text on fill at ${p.site}`).toBeGreaterThanOrEqual(4.5);
    }
  }
  // Every tone is one colour across enough different places to mean it.
  // Neutral counts ok tiles: same look, held equal below. Pre-flight passes are a line, not tiles; the info toast is the third neutral site.
  for (const tone of ["warn", "bad", "neutral"]) {
    const sites = new Set([...sitesOf("tile", tone), ...(tone === "neutral" ? sitesOf("tile", "ok") : [])]);
    expect(sites.size, `tile sites for ${tone}: ${[...sites].join(", ")}`).toBeGreaterThanOrEqual(3);
  }
  // ok has no panel form. A tile or frame with data-tone ok paints exactly its role's neutral look;
  // this list is also the one exemption from the distinct-fill check below.
  const OK_LOOKS_NEUTRAL = ["tile", "frame"];
  // No screen collects a neutral frame, so the frame rule is checked on the class maps.
  expect(TONE.frame.ok, "frame ok looks neutral").toBe(TONE.frame.neutral);
  for (const role of OK_LOOKS_NEUTRAL) {
    const oks = all.filter((p) => p.role === role && p.tone === "ok");
    const neutrals = all.filter((p) => p.role === role && p.tone === "neutral");
    // Some sites draw no border: compare borders against a neutral that draws one.
    const neutral = neutrals[0];
    const neutralBorder = neutrals.find((p) => p.border)?.border ?? null;
    // Tile must be measured both ways; no screen here shows a neutral frame.
    if (role === "tile") expect(oks.length > 0 && !!neutral, "tile ok and tile neutral collected").toBe(true);
    if (!neutral) continue;
    for (const p of oks) {
      const look = (x: Paint) => ({ fg: key(x.fg), bg: key(x.bg) });
      expect(look(p), `${role} ok at ${p.site} looks neutral`).toEqual(look(neutral!));
      if (p.border) expect(key(p.border), `${role} ok at ${p.site}: neutral border`).toBe(key(neutralBorder));
    }
  }
  // Verdict and quality badges keep ok's own fill.
  expect(all.some((p) => p.role === "badge" && p.tone === "ok"), "an ok badge").toBe(true);
  // The info tile (not-recording Notice) is measured, its text AA on its fill (loop above).
  expect(all.some((p) => p.role === "tile" && p.tone === "info"), "an info tile").toBe(true);
  expect(sitesOf("text", "info").has("surface row"), "info: the 'one tag' surface row").toBe(true);
  expect(all.some((p) => p.role === "ring" && p.tone === "info" && p.state === "pending"), "info: the pending ring").toBe(true);
  // Every in-progress site is info, and info is one hue in every role:
  // the role's coloured part within 15 degrees of the info text's hue.
  for (const site of ["device tile", "other"]) {
    expect(all.some((p) => p.tone === "info" && p.site === site), `info at ${site}`).toBe(true);
  }
  expect(all.some((p) => p.tone === "info" && p.role === "frame"), "info: a connecting tile frame").toBe(true);
  expect(all.some((p) => p.tone === "info" && p.role === "well"), "info: a connecting tile well").toBe(true);
  const hueOf = (c: number[]) => {
    const [r, g, b] = c.slice(0, 3).map((v) => v / 255);
    const [mx, mn] = [Math.max(r, g, b), Math.min(r, g, b)];
    if (mx - mn < 0.02) return null;
    const d = mx - mn;
    const h = mx === r ? ((g - b) / d) % 6 : mx === g ? (b - r) / d + 2 : (r - g) / d + 4;
    return (h * 60 + 360) % 360;
  };
  const infoHue = hueOf(all.find((p) => p.role === "text" && p.tone === "info")!.fg)!;
  const partOf: Record<string, (p: Paint) => number[] | null> = {
    tile: (p) => p.bg, badge: (p) => p.bg, text: (p) => p.fg, strong: (p) => p.fg, icon: (p) => p.fg, well: (p) => p.bg,
    frame: (p) => p.border, ring: (p) => p.bg, caption: (p) => p.fg, action: (p) => p.bg, field: (p) => p.border, ink: (p) => p.fg, fill: (p) => p.bg,
  };
  for (const p of all.filter((x) => x.tone === "info")) {
    const h = hueOf(partOf[p.role ?? ""]?.(p) ?? [0, 0, 0]);
    expect(h, `info ${p.role} at ${p.site} is chromatic`).not.toBeNull();
    const dh = Math.min(Math.abs(h! - infoHue), 360 - Math.abs(h! - infoHue));
    expect(dh, `info ${p.role} at ${p.site}: hue ${Math.round(h!)} vs info text ${Math.round(infoHue)}`).toBeLessThanOrEqual(15);
  }
  // The gate countdown's disabled fill is no action fill.
  const actions = all.filter((p) => p.role === "action");
  expect(actions.some((p) => p.tone === "warn"), "Finish early collected").toBe(true);
  for (const a of actions) expect(sameColour(countdown.bg, a.bg), `countdown fill vs ${a.tone} action`).toBe(false);
  // One chip shape. Every kind measured, so a site dropping the role cannot pass unseen.
  for (const site of ["verdict-badge", "timing-chip", "quality", "hint-chip"]) expect(shapes.some((c) => c.site === site), `a ${site} measured`).toBe(true);
  expect(shapes.some((c) => c.site === "quality" && c.analyseRow), "a quality word on an Analyse list row").toBe(true);
  const small = shapes.filter((c) => !c.summary);
  const bySig = new Map<string, string[]>();
  for (const c of small) bySig.set(c.shape, [...(bySig.get(c.shape) ?? []), `${c.site} "${c.text}"`]);
  expect(bySig.size, `chip shapes: ${[...bySig].map(([k, v]) => `${k} <- ${v.slice(0, 3).join(", ")}`).join(" | ")}`).toBe(1);
  for (const c of small) {
    // The hint chip wraps a sentence: height only exempt.
    if (c.site !== "hint-chip") expect(Math.abs(c.height - SM_CHIP_H), `${c.site} "${c.text}" height ${c.height}`).toBeLessThanOrEqual(0.5);
  }
  for (const c of shapes) for (const f of c.inner) expect(f, `${c.site} "${c.text}": text inside in the chip's own face`).toBe(c.own);
  // The live episode row's timing chip and verdict: one height (the sm one, not a stretched row) and padding.
  expect(pairs.length, "live episode rows with a timing chip and a verdict").toBeGreaterThan(0);
  for (const x of pairs) {
    expect(Math.abs(x.th - x.vh), `timing ${x.th} vs verdict ${x.vh}`).toBeLessThanOrEqual(0.5);
    expect(Math.abs(x.th - SM_CHIP_H), `timing chip height ${x.th}`).toBeLessThanOrEqual(0.5);
    expect(x.tp, "timing chip padding left, right = verdict's").toEqual(x.vp);
  }
  // And the tones look different from one another (ok exempt where it looks neutral).
  for (const role of ["tile", "badge"]) {
    const shown = TONES.filter((t) => !(t === "ok" && OK_LOOKS_NEUTRAL.includes(role)) && all.some((p) => p.role === role && p.tone === t));
    const fills = new Set(shown.map((t) => key(all.find((p) => p.role === role && p.tone === t)!.bg)));
    expect(fills.size, `each tone's ${role} has its own fill (${shown.join(", ")})`).toBe(shown.length);
  }
});
