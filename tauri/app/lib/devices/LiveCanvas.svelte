<script lang="ts">
  import { fmtEpisodeNumber } from "$lib/format";
  import { devices, describeLink, gazeFlowing, LINK_REMEDY, linkRecovers, writeFailuresText } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { recorder } from "$lib/recorder/recorder.svelte";
  import { validation } from "$lib/validation/validation.svelte";
  import Check from "$lib/ui/Check.svelte";
  import VerdictBadge from "$lib/validation/VerdictBadge.svelte";
  import { TARGET_TONE, targetState, verdictTitle, type TargetState } from "$lib/validation/episode-verdict";
  import { GAZE_INK, GAZE_NEAR, NOD, REC, TONE, type Tone } from "$lib/tone";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import { liveSurface, validationSurfaceIndex } from "$lib/profiles/surfaces";
  import { onDestroy, onMount } from "svelte";
  import { letterbox } from "$lib/devices/overlay-builder";
  import { FrameRenderer } from "$lib/devices/frame-renderer";
  import Notice from "$lib/ui/Notice.svelte";
  import type { DeviceLiveState, PoseReject } from "$lib/types";

  // WebGL2 canvas (`frame-renderer.ts`): the SELECTED device's scene video plus an overlay registered to it (surface border where the
  // solved plane is, each detected tag as a quad, the gaze). Video, overlay and validation circles follow
  // `devices.selectedDeviceId`; per-device numbers live in `TelemetryStrip.svelte`, not here.
  //
  // Geometry arrives already projected, in raw distorted pixels of the detection frame (`live.frame_width/height`).
  // The lens model stays in Rust (`core/src/camera/project.rs`); the only transform here is the `letterbox`
  // shared with the renderer (overlay is only as correct as its agreement with the video quad).
  //
  // One gaze dot: projecting `gaze_mm` back through the pose returns the raw gaze pixel, so a second would coincide.
  // `gaze_raw_norm` is drawn (newest sample, always present); `gaze_norm` supplies the label. Do not add a second.
  //
  // The overlay may lag the image by one frame in head motion: the preview socket carries no frame id and the
  // preview and detection mailboxes are independent. Deliberate: the preview stays live (no frame buffering).
  //
  // One raw-frame WebSocket per activated device, announced via `device:frame_server`; `devices.frameWsPort` resolves
  // the selected one, so a selection change reconnects through the same effect. Per device on purpose: a video from
  // another device under the overlay would look like the tag/layout mismatch the overlay exists to reveal.

  let canvas: HTMLCanvasElement | null = $state(null);
  let renderer: FrameRenderer | null = null;
  /** WebGL2 did not start; shown over the canvas so a missing live view is never a silent black box. */
  let rendererError = $state<string | null>(null);
  let frameWs: WebSocket | null = null;
  /** Port `frameWs` was opened against; `connectFrameWs` is a no-op while a live socket to it exists. */
  let frameWsPort: number | null = null;
  // `$state`: `targetPx` derives from these (HTML markers recompute in Svelte, not from the 60 Hz draw loop).
  let cameraWidth = $state(1600);
  let cameraHeight = $state(1200);
  let canvasW = $state(0);
  let canvasH = $state(0);
  let resizeObserver: ResizeObserver | null = null;
  let animFrame: number | null = null;
  // What `buildOverlay` last ran against: a rAF between two 30 Hz `device:live_state` pushes skips the CPU rebuild
  // and GPU upload. `noteLiveState` replaces the entry per push, so reference inequality is a free change check.
  let lastOverlayLive: DeviceLiveState | undefined;
  let lastOverlayDeviceId: number | null = null;
  let lastOverlayW = -1;
  let lastOverlayH = -1;
  /** Latest-wins single slot for the newest preview frame: `onmessage` only stores it, the rAF tick uploads it, so a
   *  frame superseded before the next tick is never uploaded. */
  let pendingFrame: { pixels: Uint8Array; w: number; h: number } | null = null;
  /** A resize cleared the canvas: redraw even if neither frame nor overlay changed. */
  let needsDraw = true;

  let gazeLabel = $state("");
  let gazeLabelX = $state(0);
  let gazeLabelY = $state(0);
  let gazeLabelVisible = $state(false);
  /** Pose estimated by `vision::forward_blur`, not solved from detected corners (badge; the overlay says it in colour). */
  let poseEstimated = $state(false);
  /** Pose held by 1-tag planar lock (`poses.tracked`). */
  let poseTracked = $state(false);

  /** Each drawn outline's name (2+ surfaces), CSS px, outside the outline: inside, it sat on the first tag's id. */
  let surfaceLabels = $state<{ key: number; text: string; left: number; top: number }[]>([]);
  type LabelSide = "above" | "below" | "inside";
  const LABEL_SIDES: readonly LabelSide[] = ["above", "below", "inside"];
  /** Label height (`leading-4`) and gap to its outline, CSS px. */
  const LABEL_H = 16;
  const LABEL_GAP = 4;
  /** A label keeps its side until that side is short by more than this, or a preferred side is free by more (px):
   *  head jitter near a canvas edge flipped it every frame. */
  const LABEL_HOLD = 8;
  const labelSide = new Map<number, LabelSide>();
  let captionEl: HTMLSpanElement | undefined = $state();
  let measureCtx: CanvasRenderingContext2D | null = null;

  /** Profile name, with its 1-based place when the name is shared; a live state longer than the profile (stale after an edit) gets the place alone. */
  function surfaceTitle(surfaces: readonly { name: string }[], i: number): string {
    const s = surfaces[i];
    if (!s) return `surface ${i + 1}`;
    return surfaces.filter((o) => o.name === s.name).length > 1 ? `${s.name} (surface ${i + 1})` : s.name;
  }

  /** Rendered label width, CSS px (caption font = label font): the right clamp needs it before the span exists. */
  function labelWidth(text: string): number {
    measureCtx ??= document.createElement("canvas").getContext("2d");
    if (!measureCtx || !captionEl) return text.length * 7 + 10;
    const cs = getComputedStyle(captionEl);
    measureCtx.font = `${cs.fontSize} ${cs.fontFamily}`;
    // + px-1 padding both sides, + 2 for subpixel rounding.
    return Math.ceil(measureCtx.measureText(text).width) + 10;
  }

  /** Dash length for every pose-derived line, canvas px: one number so border and expected quads read as one kind of claim. */
  const DASH_PX = 6;

  /** Warn once per mount when the overlay outgrows the vertex budget. */
  let warnedDropped = false;

  let primaryDeviceId = $derived(devices.selectedDeviceId);

  // The pose guard covers EVERY device with an episode in flight, not only the selected one; devices not being
  // validated are excluded (a second participant looking away is not a fault).
  let validationPoseLost = $derived(validation.anyValidationActive && !validation.validatingPosesValid);
  let poseLostValidating = $derived(
    validation.validatingDevices.filter((d) => !validation.validationPoseValid(d.device_id)),
  );

  let vIdx = $derived(profiles.activeProfile ? validationSurfaceIndex(profiles.activeProfile.surfaces) : -1);
  let vSurface = $derived(vIdx >= 0 ? profiles.activeProfile!.surfaces[vIdx] : null);
  let multiSurface = $derived((profiles.activeProfile?.surfaces.length ?? 0) > 1);

  /** Banner headlines and the alert's text: no per-second link words, so the alert is read once per loss. Real data loss first: order is the only severity cue. */
  let lostVideoOnly = $derived(devices.lostDevices.filter((d) => gazeFlowing(devices.liveStates[d.device_id]?.link)));
  let lostHeadlines = $derived.by(() => {
    const rec = devices.records ? "recorded" : "received";
    const names = (ds: typeof lostVideoOnly) => ds.map((d) => d.label || d.name).join(", ");
    const noGaze = devices.lostDevices.filter((d) => !lostVideoOnly.includes(d));
    return [
      noGaze.length ? `Connection lost: no gaze is being ${rec} from ${names(noGaze)}` : "",
      lostVideoOnly.length ? `Video lost: gaze still ${rec} from ${names(lostVideoOnly)}, not mapped onto surfaces` : "",
    ].filter(Boolean);
  });
  let lostAlert = $derived(lostHeadlines.join(". "));
  toasts.announce("alert", () => lostAlert);

  /** Devices that saw enough tags but failed the residual gate; held briefly so 30 Hz flicker reads steady, not as a strobe. */
  let residualRejects = $state<{ device_id: number; device: string; label: string; err: number | null; limit: number; tags: number }[]>([]);
  let residualHoldUntil = 0;
  /** Each refusing tracker once (a tracker refusing on two surfaces has two entries); surfaces stay in the lines. */
  let poseHeadline = $derived(
    `Surface pose rejected: ${[...new Map(residualRejects.map((r) => [r.device_id, r.device])).values()].join(", ")}`,
  );
  $effect(() => {
    const now = Date.now();
    const cur = devices.activeDevices.flatMap((d) => {
      const live = devices.liveStates[d.device_id];
      return (live?.surfaces ?? []).flatMap((sl, i) => {
        if (sl.pose_valid || sl.pose_reject?.kind !== "high_residual") return [];
        const r = sl.pose_reject as Extract<PoseReject, { kind: "high_residual" }>;
        const name = multiSurface ? ` on ${surfaceTitle(profiles.activeProfile?.surfaces ?? [], i)}` : "";
        return [{
          device_id: d.device_id,
          device: d.label || d.name,
          label: (d.label || d.name) + name,
          err: r.reproj_err_px,
          limit: r.max_reproj_err_px,
          tags: live!.detected_tags?.length ?? 0,
        }];
      });
    });
    if (cur.length > 0) {
      residualRejects = cur;
      residualHoldUntil = now + 1500;
    } else if (now > residualHoldUntil) {
      residualRejects = [];
    }
  });

  /** Degrees the shown episode was judged at (the score's own); none = a matched target reads neutral. */
  let accThresholdDeg = $derived(validation.selectedValidation?.device.accuracy_threshold_deg ?? null);

  /** Target circle state for the episode selected in SessionControls (no interaction here). "pending" while the
   *  selected device records an episode (old results hidden); else `targetState`, shared with the episode detail. */
  type RingState = "pending" | TargetState;
  function ringState(label: string): RingState {
    if (validation.activeValidation) return "pending";
    // `?? true` never decides: no shown episode -> no metrics -> `targetState` returns "fail" before reading trust.
    return targetState(validation.getTargetMetrics(label), accThresholdDeg, shownVerdict?.matchesTrusted ?? true);
  }
  const STATE_TONE: Record<RingState, Tone> = { pending: "info", ...TARGET_TONE };

  /** Completed episode the rings show when none records; its verdict tints the rings and, unless passed, is captioned. */
  let shownVerdict = $derived(validation.activeValidation ? null : validation.selectedValidation);

  /** Accuracy for the chip by the circle; null when unmatched or while an episode records. */
  function worstAcc(label: string): number | null {
    if (validation.activeValidation) return null;
    const m = validation.getTargetMetrics(label);
    return !m || !m.matched_fixation ? null : m.acc_deg;
  }

  /** Set first in onDestroy: the rAF from onMount can fire after it, and must not open an unstoppable socket and render loop. */
  let unmounted = false;

  function start() {
    if (!canvas || renderer || unmounted) return;
    // `create` can throw (shader compile) as well as return null (no context).
    try {
      renderer = FrameRenderer.create(canvas);
    } catch (e) {
      console.warn("WebGL2 failed", e);
    }
    if (!renderer) {
      rendererError = "Live view unavailable: this system's webview could not start WebGL2.";
      return;
    }
    resizeObserver = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      if (!rect) return;
      const dpr = window.devicePixelRatio || 1;
      canvasW = Math.round(rect.width);
      canvasH = Math.round(rect.height);
      renderer?.resize(Math.round(rect.width * dpr), Math.round(rect.height * dpr));
      needsDraw = true;
    });
    resizeObserver.observe(canvas);
    const dpr = window.devicePixelRatio || 1;
    const rect = canvas.getBoundingClientRect();
    canvasW = Math.round(rect.width);
    canvasH = Math.round(rect.height);
    renderer.resize(Math.round(rect.width * dpr), Math.round(rect.height * dpr));

    if (devices.frameWsPort) connectFrameWs(devices.frameWsPort);
    loop();
  }

  function connectFrameWs(port: number) {
    // Idempotent: the effect below re-runs on any signal the `frameWsPort` getter reads (the device list is replaced
    // every status poll), and reconnecting each time opened a socket per second at 58 MB/s each.
    if (frameWs && frameWsPort === port && frameWs.readyState <= WebSocket.OPEN) return;
    if (frameWs) {
      const old = frameWs;
      frameWs = null;
      frameWsPort = null;
      // Detach before closing: the old socket's async `onclose` would null the new socket's reference and orphan
      // a live socket per reconnect (measured: 31 sockets, 24.8 GB buffered, WebKit killed the page).
      old.onclose = null;
      old.onerror = null;
      old.onmessage = null;
      old.close();
    }
    const ws = new WebSocket(`ws://127.0.0.1:${port}`);
    ws.binaryType = "arraybuffer";
    ws.onmessage = (ev: MessageEvent) => {
      const buf = ev.data as ArrayBuffer;
      if (buf.byteLength < 4) return;
      const header = new DataView(buf, 0, 4);
      const w = header.getUint16(0, true);
      const h = header.getUint16(2, true);
      const pixels = new Uint8Array(buf, 4);
      if (pixels.length < w * h) return;
      pendingFrame = { pixels, w, h };
    };
    // Only the current socket may clear the reference.
    ws.onclose = () => {
      if (frameWs === ws) {
        frameWs = null;
        frameWsPort = null;
      }
    };
    ws.onerror = () => ws.close();
    frameWs = ws;
    frameWsPort = port;
  }

  // Reacts to a new frame port or selection change, but runs on every signal the getter reads: hence idempotent `connectFrameWs`.
  $effect(() => {
    const port = devices.frameWsPort;
    if (port && renderer) connectFrameWs(port);
  });

  function loop() {
    if (!canvas || !renderer) return;
    let overlayChanged = false;
    let frameChanged = false;
    const f = pendingFrame;
    if (f) {
      pendingFrame = null;
      // Assign only on change: `$state`, drives `targetPx`.
      if (cameraWidth !== f.w) cameraWidth = f.w;
      if (cameraHeight !== f.h) cameraHeight = f.h;
      renderer.uploadFrame(f.pixels, f.w, f.h);
      frameChanged = true;
    }
    if (primaryDeviceId !== null) {
      const live = devices.liveStates[primaryDeviceId];
      if (
        live !== lastOverlayLive ||
        primaryDeviceId !== lastOverlayDeviceId ||
        canvasW !== lastOverlayW ||
        canvasH !== lastOverlayH
      ) {
        buildOverlay(primaryDeviceId);
        lastOverlayLive = live;
        lastOverlayDeviceId = primaryDeviceId;
        lastOverlayW = canvasW;
        lastOverlayH = canvasH;
        overlayChanged = true;
      }
    }
    // Draw only on change: frames come at 25-30 Hz, the overlay at 30 Hz, rAF at display rate (60-144 Hz). An
    // undrawn canvas keeps its last image (`preserveDrawingBuffer: false` only clears on a new draw).
    if (frameChanged || overlayChanged || needsDraw) {
      renderer.render(overlayChanged);
      needsDraw = false;
    }
    animFrame = requestAnimationFrame(loop);
  }

  function buildOverlay(deviceId: number) {
    if (!renderer || !profiles.activeProfile) return;
    const B = renderer.overlay;
    const W = canvasW, H = canvasH;
    if (W < 1 || H < 1) return;
    B.w = W;
    B.h = H;
    B.clear();

    const live = devices.liveStates[deviceId];
    const surfaces = profiles.activeProfile.surfaces;

    // Video quad rect and detection-frame mapping, shared with the renderer.
    const cam = letterbox(cameraWidth, cameraHeight, W, H);
    const fw = live?.frame_width || cameraWidth;
    const fh = live?.frame_height || cameraHeight;
    B.setFrameTransform(cam.x, cam.y, cam.w / fw, cam.h / fh);

    // 1. Each surface where its pose puts it, whenever a pose was solved, never in an accepted pose's colour.
    //    `surface_overlay` outlives `pose_valid` on purpose: where a refused pose thought the surface was, against
    //    the measured quads, is the diagnosis. A refused pose must never read as registered: the colour carries
    //    that, the pose chip and residual panel give the reason.
    //
    //    Two channels. Dotted always = derived from a pose (border, expected tag quads); measured quads stay solid
    //    (pixels the detector read), so a claim reads differently from a measurement without the colours.
    //    Colour = pose kind:
    //      green  = solved from >= 2 detected tags, accepted;
    //      cyan   = held by 1-tag planar lock (`poses.tracked`);
    //      yellow = estimated by `vision::forward_blur` (tags rendered and blurred to match the frame, since the
    //               detector read nothing): ~8 mm on the surface vs sub-millimetre detected, and no measured quads to
    //               check it by eye, hence never the same colour;
    //      rose   = solved and refused, half alpha.
    //
    //    Several surfaces use the same rule; the gaze surface gets the full line width, the others a thinner one.
    const gazeOn = live?.gaze_surface ?? null;
    const boxes: { si: number; minX: number; minY: number; maxX: number; maxY: number }[] = [];
    (live?.surfaces ?? []).forEach((sl, si) => {
    const ov = sl.surface_overlay;
    const ok = sl.pose_valid;
    const est = sl.pose_forward_blur;
    const tracked = ok && !est && sl.pose_tracked;
    if (ov) {
      const sr = !ok ? 0.937 : est ? 0.984 : tracked ? 0.22 : 0.204;
      const sg = !ok ? 0.267 : est ? 0.749 : tracked ? 0.741 : 0.827;
      const sb = !ok ? 0.267 : est ? 0.141 : tracked ? 0.973 : 0.6;
      const lw = surfaces.length === 1 || si === gazeOn ? 2 : 1;
      B.polylineFrame(ov.outline, 0, ov.outline.length, true, lw, sr, sg, sb, ok ? 1 : 0.5, DASH_PX);
      // Every point null (lens model refused all): nothing drawn, so no box and no label.
      let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
      for (const p of ov.outline) {
        if (!p) continue;
        const x = B.frameX(p[0]), y = B.frameY(p[1]);
        minX = Math.min(minX, x); maxX = Math.max(maxX, x);
        minY = Math.min(minY, y); maxY = Math.max(maxY, y);
      }
      if (isFinite(minX)) boxes.push({ si, minX, minY, maxX, maxY });

      // Where the profile says each tag should be, drawn under the measured quads (their offset shows a printed
      // surface disagreeing with the layout). Colour as the border: same claim, same pose. Brighter when estimated
      // (no measured quads then, so these are the only tag geometry).
      const ea = est ? 0.75 : tracked ? 0.65 : ok ? 0.4 : 0.5;
      for (const q of ov.expected_tags) {
        B.quadOutlineFrame(q.corners, 1, sr, sg, sb, ea, DASH_PX);
      }
    }
    });

    // Names (2+ surfaces) outside every drawn outline: above, else below, else (outline fills the view) inside at its
    // visible bottom-left, away from the first tag at its top-left. Placed against outline boxes, not the polygons.
    const labels: { key: number; text: string; left: number; top: number }[] = [];
    if (surfaces.length > 1) {
      const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(v, Math.max(lo, hi)));
      for (const b of boxes) {
        const text = surfaceTitle(surfaces, b.si);
        const w = labelWidth(text);
        const left = clamp(b.minX, 0, W - w);
        // Signed room (px) of a label row at `top`: to the canvas edges and to every other outline sharing its columns.
        const room = (top: number) => boxes.reduce(
          (r, o) => o === b || o.maxX < left || o.minX > left + w ? r : Math.min(r, Math.max(o.minY - top - LABEL_H, top - o.maxY)),
          Math.min(top, H - top - LABEL_H),
        );
        const tops = { above: b.minY - LABEL_GAP - LABEL_H, below: b.maxY + LABEL_GAP };
        const slack: Record<LabelSide, number> = { above: room(tops.above), below: room(tops.below), inside: 0 };
        const prev = labelSide.get(b.si);
        let side = LABEL_SIDES.find((s) => slack[s] >= 0)!;
        if (prev && slack[prev] >= -LABEL_HOLD && !LABEL_SIDES.slice(0, LABEL_SIDES.indexOf(prev)).some((s) => slack[s] >= LABEL_HOLD)) side = prev;
        labelSide.set(b.si, side);
        labels.push(side === "inside"
          ? { key: b.si, text, left: clamp(Math.max(b.minX, 0) + LABEL_GAP, 0, W - w), top: clamp(Math.min(b.maxY, H) - LABEL_GAP - LABEL_H, 0, H - LABEL_H) }
          : { key: b.si, text, left, top: clamp(tops[side], 0, H - LABEL_H) });
      }
    }
    for (const k of labelSide.keys()) if (!labels.some((l) => l.key === k)) labelSide.delete(k);
    surfaceLabels = labels;

    // 2. Measured tags, always: solid, one fixed colour (direct detections, the reference for the rest). Solid
    //    quads with a rose dotted outline = solved and refused; solid quads with no outline = no pose solved;
    //    a yellow dotted outline with no solid quads = forward blur (nothing read, nothing corroborates the fit).
    const tags = live?.detected_tags;
    if (tags) {
      for (const t of tags) {
        B.quadFillFrame(t.corners, 0.204, 0.827, 0.6, 0.15);
        B.quadOutlineFrame(t.corners, 2, 0.204, 0.827, 0.6, 1);
        B.digits(
          String(t.tag_id),
          B.frameX(t.center[0]),
          B.frameY(t.center[1]),
          11,
          0.204,
          0.827,
          0.6,
          1,
        );
      }
    }

    // 3. Gaze: camera-normalised, so it goes through `cam`, not the frame transform.
    gazeLabelVisible = false;
    const g = live?.gaze_raw_norm;
    if (g) {
      const gx = cam.x + g[0] * cam.w;
      const gy = cam.y + g[1] * cam.h;
      const onSurface = live?.gaze_norm != null;

      B.gradient(gx, gy, 24, 0.937, 0.267, 0.267, onSurface ? 0.5 : 0.2);
      B.hline(gx - 12, gy, 24, 1.5, 0.937, 0.267, 0.267, 1);
      B.vline(gx, gy - 12, 24, 1.5, 0.937, 0.267, 0.267, 1);
      B.circle(gx, gy, 3, 1, 1, 1, 1);

      if (onSurface) {
        const [nx, ny] = live!.gaze_norm!;
        gazeLabelVisible = true;
        gazeLabelX = gx + 16;
        gazeLabelY = gy - 16;
        const mm = live!.gaze_mm;
        gazeLabel = `(${nx.toFixed(3)}, ${ny.toFixed(3)})${mm ? ` · ${mm[0].toFixed(0)}, ${mm[1].toFixed(0)} mm` : ""}`;
      }
    }

    const shown = liveSurface(live);
    poseEstimated = !!shown?.pose_valid && !!shown?.pose_forward_blur;
    poseTracked = !!shown?.pose_valid && !shown?.pose_forward_blur && !!shown?.pose_tracked;

    // Overflow is otherwise silent garbage past the buffer. Console only: nothing load-bearing reads it.
    if (B.dropped > 0 && !warnedDropped) {
      warnedDropped = true;
      console.warn(
        `Overlay exceeded MAX_OVERLAY_VERTS; ${B.dropped} vertices dropped. ` +
          "Geometry is incomplete: too many tags in view for the vertex budget.",
      );
    }
  }

  /** Canvas-pixel target centres, `null` where one did not project. Derived, not set from the draw loop: assigning
   *  `$state` at 60 Hz would re-render every marker every frame; they move only at 30 Hz. */
  let targetPx = $derived.by((): (readonly [number, number] | null)[] => {
    const live = primaryDeviceId === null ? undefined : devices.liveStates[primaryDeviceId];
    // From the validation surface's own pose, held over one refused frame (`validationSurfaceShown`).
    const sl = vIdx >= 0 ? validation.validationSurfaceShown(primaryDeviceId) : undefined;
    const ov = sl?.surface_overlay;
    const n = vSurface?.validation_targets.length ?? 0;
    // A length mismatch means the profile changed since projection: skip rather than mispair. No pose, no positions.
    if (!live || !sl?.pose_valid || !ov || ov.targets.length !== n) return [];
    if (canvasW < 1 || canvasH < 1) return [];
    const cam = letterbox(cameraWidth, cameraHeight, canvasW, canvasH);
    const kx = cam.w / (live.frame_width || cameraWidth);
    const ky = cam.h / (live.frame_height || cameraHeight);
    return ov.targets.map((p) =>
      p ? ([cam.x + p[0] * kx, cam.y + p[1] * ky] as const) : null,
    );
  });

  /** Surface whose targets get rings: an episode records or one is selected. Rings + readout both read this. */
  let ringSurface = $derived(validation.activeValidation || validation.selectedValidation ? vSurface : null);

  /** Each ring's target with its pose position (`targetPx` is built from the same surface). */
  let ringTargets = $derived(ringSurface ? ringSurface.validation_targets.map((target, i) => ({ target, pos: targetPx[i] ?? null })) : []);

  /** A ring is on the canvas: the gaze readout would sit under it, and the rings carry the match. */
  let ringsShown = $derived(ringTargets.some((r) => r.pos !== null));

  onMount(() => {
    requestAnimationFrame(() => start());
  });

  onDestroy(() => {
    unmounted = true;
    if (animFrame) cancelAnimationFrame(animFrame);
    animFrame = null;
    if (frameWs) {
      frameWs.close();
      frameWs = null;
    }
    if (resizeObserver) {
      resizeObserver.disconnect();
      resizeObserver = null;
    }
    if (renderer) {
      renderer.destroy();
      renderer = null;
    }
  });
</script>

<div class="relative w-full h-full bg-black overflow-hidden select-none">
  <canvas
    bind:this={canvas}
    data-live-canvas
    class="absolute inset-0 w-full h-full block"
  ></canvas>

  {#if rendererError}
    <div class="absolute inset-0 flex items-center justify-center p-6">
      <Notice tone="bad" class="max-w-md text-sm" data-testid="live-renderer-error">{rendererError}</Notice>
    </div>
  {/if}

  {#each surfaceLabels as l (l.key)}
    <!-- Achromatic: a name, not a status; the outline's hue already says the pose. -->
    <span
      data-surface-label
      class="absolute z-10 pointer-events-none select-none whitespace-nowrap px-1 rounded text-[10px] leading-4 font-mono bg-black/75 text-slate-100"
      style="left:{l.left}px; top:{l.top}px;"
    >{l.text}</span>
  {/each}

  {#if gazeLabelVisible && !ringsShown}
    <span
      data-testid="gaze-readout"
      class="absolute text-[10px] font-mono {GAZE_INK} pointer-events-none select-none z-10"
      style="left:{gazeLabelX}px; top:{gazeLabelY}px;"
    >
      {gazeLabel}
    </span>
  {/if}

  <!-- Named slots in one grid so no notice, REC pill or caption covers another. Columns 1fr auto 1fr keep the pill
       centred and the caption right (1fr, not minmax(0,1fr): the caption wraps, never overflows the clipped canvas).
       Validation rings come later at the same z, so they paint over a notice; the pose-loss warning (z-40) is above all.
       Click-through except the pill and chips, whose titles carry a remedy. -->
  <div data-live-overlays class="absolute inset-0 z-30 grid grid-rows-[auto_1fr_auto] grid-cols-[1fr_auto_1fr] p-3 gap-2 pointer-events-none select-none">
    <!-- Notices: one centred column, never a corner. -->
    <div data-slot="notices" class="row-start-1 col-span-3 min-w-0 flex flex-col items-center gap-2">
  <!-- Connection lost: says which device and why, so a data gap is seen as it happens. -->
  {#if lostHeadlines.length > 0}
    <div data-testid="link-lost-banner" class="max-w-[min(26rem,100%)] {TONE.caption.bad} backdrop-blur-sm border rounded-lg px-3 py-2 text-[11px] leading-relaxed shadow-lg" data-tone="bad" data-tone-role="caption">
      <!-- One ink: the headline leads by weight and size, device lines are 10 px mono. -->
      {#each lostHeadlines as headline (headline)}
        <div data-lost-headline class="font-semibold mb-0.5 flex items-center gap-1.5">
          <span class="w-2 h-2 rounded-full bg-current shrink-0"></span>
          {headline}
        </div>
      {/each}
      {#each devices.lostDevices as d (d.device_id)}
        <div data-lost-row class="font-mono text-[10px]">
          {d.label || d.name}: {describeLink(devices.liveStates[d.device_id]?.link)}
        </div>
      {/each}
      <!-- Silent and reconnecting recover on their own (a stop would split one participant across two recordings); a failed stream does not. -->
      {#if devices.lostDevices.every((d) => linkRecovers(devices.liveStates[d.device_id]?.link))}
        <div class="mt-1">
          {#if lostVideoOnly.length === devices.lostDevices.length}
            {LINK_REMEDY} Mapping onto surfaces resumes when video returns.
          {:else}
            {LINK_REMEDY} The recording keeps running and resumes when data returns.
          {/if}
        </div>
      {/if}
    </div>
  {/if}

  <!-- Pose refused on the reprojection gate: the solve ran but does not fit the profile geometry, so re-aiming cannot fix it. Information only. -->
  {#if residualRejects.length > 0 && !validationPoseLost}
    <!-- Headline only until opened: stacked notices covered the surface's top tags at 1024x700. Brand on the dark
         panel is 2.75:1, so it sets a white ring. -->
    <div data-testid="pose-refused-panel" class="max-w-[min(22rem,100%)] [--focus-ring:#fff] {TONE.caption.bad} backdrop-blur-sm border rounded-lg px-3 py-2 text-[11px] leading-relaxed" data-tone="bad" data-tone-role="caption">
      <!-- Clickable for its title: the grid is click-through. -->
      <div class="font-semibold mb-0.5 truncate pointer-events-auto" title={poseHeadline} data-pose-headline>{poseHeadline}</div>
      <details class="pointer-events-auto" data-remedy>
        <summary class="cursor-pointer w-fit">Tags do not fit the surface: what to check</summary>
        {#each residualRejects as r (r.label)}
          <div class="font-mono text-[10px]">
            {r.label}: {r.tags} tags, reprojection error {r.err == null ? "n/a" : r.err.toFixed(1)} px (limit {r.limit.toFixed(1)} px)
          </div>
        {/each}
        The detected tag corners disagree with the profile's tag layout. Check the
        surface width/height and tag positions against the printed surface, and that
        the tags are flat. Gaze is not projected until a pose passes.
      </details>
    </div>
  {/if}

  <!-- Verdict of the selected episode when it did not pass (rings cannot say a too-short points step); opaque so contrast does not depend on the video. -->
  {#if shownVerdict && shownVerdict.verdict !== "all_matched"}
    <div
      data-testid="verdict-caption"
      class="max-w-[min(28rem,100%)] rounded-lg bg-slate-950 border border-slate-700 px-3 py-1.5 text-[11px] leading-snug text-slate-100 shadow-lg"
    >
      <div class="flex items-center gap-2">
        <span class="font-medium">validation {fmtEpisodeNumber(validation.validationNumber(shownVerdict))}</span>
        <VerdictBadge verdict={shownVerdict.verdict} matched={shownVerdict.matched} total={shownVerdict.total} />
      </div>
      <p class="mt-0.5">{verdictTitle(shownVerdict.verdict, shownVerdict.matched, shownVerdict.total)}</p>
    </div>
  {/if}
    </div>

  <!-- Pose badges only: which surface gaze is on is the tile's dot (one fact, one site). Always mounted: `labelWidth` reads its font. -->
  <span bind:this={captionEl} data-slot="caption" data-testid="pose-caption" class="row-start-3 col-start-3 justify-self-end self-end text-right text-[10px] font-mono select-none">
    {#if poseEstimated}
      <!-- Colour alone is a poor carrier for "this is an estimate": the badge says what and roughly what it costs. -->
      <span
        class="pointer-events-auto px-1.5 py-0.5 rounded {TONE.caption.warn} border"
        data-tone="warn"
        data-tone-role="caption"
        title="This frame gave no usable pose of its own while the image moved, so the pose was fitted to the blurred image (forward blur): roughly 8 mm on the surface, against well under 1 mm for a pose from tags."
      >
        pose: forward blur
      </span>
    {:else if poseTracked}
      <span
        class="pointer-events-auto px-1.5 py-0.5 rounded {TONE.caption.info} border"
        data-tone="info"
        data-tone-role="caption"
        title="Only one tag was read on this frame. The surface keeps its tilt and distance from the frame before and moves with that one tag."
      >
        pose: one tag
      </span>
    {/if}
  </span>

  {#if devices.evidence.active}
    <!-- Black at 75 %: the words keep >= 4.5:1 over a white frame; 50 % left them at 2.7:1. -->
    <div class="row-start-3 col-start-2 self-end pointer-events-auto flex items-center gap-3 bg-black/75 backdrop-blur-sm rounded-full px-5 py-2 border border-white/5" data-slot="pill" data-rec-overlay>
      <span class="inline-flex items-center gap-1.5" title="Recording in progress">
        <span class={REC} data-rec aria-hidden="true"></span><span class="text-xs font-semibold tracking-wide text-slate-300" data-rec-word>REC</span>
      </span>
      {#if devices.evidence.label}
        <span class="text-xs font-mono font-semibold text-slate-300" title="Session name this recording is saved under">{devices.evidence.label}</span>
      {/if}
      <span class="text-lg font-mono text-slate-200 tabular-nums" data-rec-time>{recorder.sessionElapsed}</span>
      <span class="text-[10px] font-mono text-slate-300">
        {devices.evidence.gaze_rows.toLocaleString()} gaze samples received
      </span>
      {#if devices.writeFailed}
        <span class="px-2 py-0.5 rounded-full border text-[10px] font-mono font-semibold {TONE.caption.bad}" data-tone="bad" data-tone-role="caption" data-write-failures>
          {writeFailuresText(devices.evidence.write_failures)}
        </span>
      {/if}
    </div>
  {/if}
  </div>

  <!-- Fullscreen pose-loss warning, ONLY while an episode records on a device that lost the surface (completed results must never hijack the
       live view). Global: the device need not be the selected one. Dimmed, not blurred: the operator re-aims by the video. -->
  {#if validationPoseLost}
    <div data-testid="pose-lost-warning" class="absolute inset-0 bg-slate-950/70 flex flex-col items-center justify-center text-center p-6 z-40">
      <div class="w-20 h-20 rounded-full {TONE.caption.bad} border-2 flex items-center justify-center mb-5" data-tone="bad" data-tone-role="caption">
        <svg class="w-10 h-10" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
        </svg>
      </div>
      <h2 class="text-2xl font-bold text-white mb-2 tracking-tight">
        {residualRejects.length > 0
          ? "Surface pose rejected: validation is recording data loss"
          : "Surface not detected: validation is recording data loss"}
      </h2>
      {#if residualRejects.length > 0}
        <p class="text-xs text-slate-300 max-w-md leading-relaxed mb-6">
          {residualRejects.map((r) => `${r.label}: ${r.tags} tags, reprojection error ${r.err == null ? "n/a" : r.err.toFixed(1)} px (limit ${r.limit.toFixed(1)} px)`).join("; ")}.
          The tags are in view but do not fit the profile's surface geometry, so re-aiming
          will not help. Cancel the episode, then check the surface size and tag layout
          in the profile against the printed surface.
        </p>
      {:else}
        <p class="text-xs text-slate-300 max-w-md leading-relaxed mb-6">
          The scene camera of {poseLostValidating.map((d) => d.label).join(", ") || "the device"}
          must clearly see the AprilTag surface pattern.
          Adjust camera orientation or surface lighting; every sample until then counts as lost.
          Cancel or complete the episode from the left pane.
        </p>
      {/if}
    </div>
  {/if}

  <!-- Rings for `ringSurface`. Not clickable; the ring takes the pointer only so a hit test finds it over a notice. -->
  {#if ringSurface}
    {#each ringTargets as { target, pos } (target.label)}
      {@const state = ringState(target.label)}
      {@const acc = worstAcc(target.label)}
      {@const tone = STATE_TONE[state]}
      <!-- The matcher's rule, the same the checkmarks count by: the
           nearest target within half the closest spacing (one target: 4.76°
           at the viewing distance), so a stable calibration offset still
           reads as looking at the point. -->
      {@const isGazeNear = !!validation.activeValidation && validation.gazeTargetOf(primaryDeviceId) === target.label}

      <!-- No pose, no marker. Nodding: one point to hold, the rest recede. -->
      {@const nodding = validation.nodPhase}
      {@const nodTarget = nodding && target.label === validation.nodTargetLabel}
      {#if pos}
        <div
          class="absolute -translate-x-1/2 -translate-y-1/2 z-30 pointer-events-none transition-opacity
            {nodding && !nodTarget ? 'opacity-25' : ''}"
          style="left: {pos[0]}px; top: {pos[1]}px;"
        >
          {#if nodTarget}
            <div data-nod-ring class="absolute inset-0 -m-4 rounded-full {NOD.ring} pointer-events-none"></div>
            <span class="absolute left-1/2 -translate-x-1/2 -bottom-6 whitespace-nowrap text-[10px] font-semibold {NOD.label} rounded px-1.5 py-0.5">
              hold · nod
            </span>
          {/if}
          <!-- Gaze rests here: one still edge outside the ring, so the ring keeps its own tone. -->
          {#if isGazeNear}
            <div data-gaze-near class="absolute inset-0 -m-1 rounded-full pointer-events-none {GAZE_NEAR}"></div>
          {/if}

          <!-- info = recording (pending), ok = within threshold, warn = above it, bad = unmatched, neutral solid = no
               threshold, neutral dashed "?" = matched under a verdict that makes it unreliable. -->
          <div
            data-testid="validation-ring"
            data-label={target.label}
            data-state={state}
            data-tone={tone}
            data-tone-role="ring"
            class="pointer-events-auto relative w-10 h-10 rounded-full flex items-center justify-center font-mono font-bold text-xs shadow-2xl border-2 {TONE.ring[tone]}
              {state === 'unreliable' ? 'border-dashed' : ''}"
          >
            {#if state === "pass" || (state === "pending" && validation.activeProgress?.points_seen.includes(target.label))}
              <Check cls="w-4 h-4" />
            {:else}
              {target.label}
            {/if}
            {#if state === "unreliable"}
              <span
                class="absolute -top-1.5 -right-1.5 w-4 h-4 rounded-full bg-slate-100 text-slate-800 text-[10px] leading-4 text-center font-bold"
                title="Matched, but this episode's verdict makes the match unreliable"
              >?</span>
            {/if}
          </div>

          {#if acc !== null}
            <!-- Carries the ring's state: one judgement per target. -->
            <div
              data-testid="validation-acc-chip"
              data-label={target.label}
              data-state={state}
              data-tone={tone}
              data-tone-role="caption"
              class="absolute left-12 top-1/2 -translate-y-1/2 whitespace-nowrap px-2 py-0.5 rounded-full border text-[10px] font-mono shadow-md pointer-events-none {TONE.caption[tone]}"
            >
              {acc.toFixed(2)}°
            </div>
          {/if}

        </div>
      {/if}
    {/each}
  {/if}

</div>
