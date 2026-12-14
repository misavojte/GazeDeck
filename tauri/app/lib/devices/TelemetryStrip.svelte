<script lang="ts">
  import { devices, WINDOW_SHOW_S } from "$lib/devices/devices.svelte";
  import { validation } from "$lib/validation/validation.svelte";
  import { liveSurface } from "$lib/profiles/surfaces";
  import { TONE, type Tone } from "$lib/tone";
  import {
    SEGMENTS,
    GAZE_OUTCOMES as G,
    POSE_OUTCOMES as P,
    RESIDUAL_GATE,
    MAX_RESIDUAL,
    FRESHNESS_GATE,
    FRAME_BUDGET,
    HOST_TOTAL_MAX,
    SKIPPED_COLUMN,
    POSE_AGE,
    POSE_AGE_HINT,
    type Series,
  } from "$lib/devices/chart-series";
  // Strip charts for the SELECTED device, last 60 device-seconds: (1) gaze sample fate in counts (stack height =
  // delivered rate), (2) surface registration (accepted/refused frames, residual vs gate), (3) gaze latency by
  // stage, (4) pose latency by stage.
  //
  // Panels 3 and 4 are the same chart for the two paths. Each second is a stacked bar of means
  // (parts only sum as means), so maxima are lines, never stack heights.
  // Panel 4 also carries the probe's reading and the consumers' echo state as chips, never toasts.
  //
  // Bins are keyed by device time (`GazeBinOut`): one bin = one second of the tracker's clock, so a deficit is a real
  // missing sample, not jitter. The right edge advances on host time from the newest bin's arrival (a stalled stream
  // grows empty bins; late data fills its own key retroactively). The newest bin is translucent (filling); headline
  // numbers read the last complete one. Plain inline SVG, no charting library.
  import type { GazeBinOut, PoseBinOut } from "$lib/types";
  /** Device-seconds visible. */
  const SHOW = WINDOW_SHOW_S;
  /** viewBox units per bin, bar width, chart height, top padding. */
  const U = 4;
  const BAR = 3.2;
  const W = SHOW * U;
  const H = 100;
  const PAD_T = 8;
  /** Elapsed-time labels under every chart, oldest to newest (one shared 60 s window). */
  const X_TICKS = [`-${SHOW}s`, `-${(SHOW * 0.75).toFixed(0)}s`, `-${(SHOW * 0.5).toFixed(0)}s`, `-${(SHOW * 0.25).toFixed(0)}s`, "now"];

  let deviceId = $derived(devices.selectedDeviceId);
  let win = $derived(deviceId === null ? undefined : devices.windows[deviceId]);
  // Instantaneous fields with no home in the 60 s bins; here, not on the canvas, so numbers live in one place.
  let live = $derived(deviceId === null ? undefined : devices.liveStates[deviceId]);
  /** Gaze dot beside the sr word: neutral when no live state yet. */
  let gazeTone: Tone = $derived(live === undefined ? "neutral" : live.gaze_valid ? "ok" : "bad");

  /** Key of the right-most slot: newest bin plus whole host seconds since it arrived. */
  let rightT = $derived.by(() => {
    if (!win || !Number.isFinite(win.newestT)) return null;
    return win.newestT + Math.max(0, Math.floor((validation.now - win.newestArrivedAt) / 1000));
  });

  function slots<B extends { t: number }>(bins: B[], right: number | null): (B | null)[] {
    const out: (B | null)[] = new Array(SHOW).fill(null);
    if (right === null) return out;
    const left = right - SHOW + 1;
    for (const b of bins) {
      const i = b.t - left;
      if (i >= 0 && i < SHOW) out[i] = b;
    }
    return out;
  }
  let gazeSlots = $derived(slots(win?.gaze ?? [], rightT));
  let poseSlots = $derived(slots(win?.pose ?? [], rightT));

  /** Last complete bin, for the headline numbers. */
  let gazeNow = $derived(rightT === null ? null : (gazeSlots[SHOW - 2] ?? null));
  let poseNow = $derived(rightT === null ? null : (poseSlots[SHOW - 2] ?? null));

  function niceMax(v: number, floor: number): number {
    const m = Math.max(v, floor);
    const step = m <= 50 ? 10 : m <= 250 ? 50 : 100;
    return Math.ceil(m / step) * step;
  }
  let gazeMax = $derived(niceMax(Math.max(0, ...gazeSlots.map((b) => b?.seen ?? 0)), 50));
  let poseMax = $derived(
    niceMax(Math.max(0, ...poseSlots.map((b) => (b ? b.frames + b.skipped : 0))), 30),
  );
  let gate = $derived(win?.maxReprojErrPx ?? 2);
  let residualMax = $derived(
    Math.max(gate * 1.5, ...poseSlots.map((b) => b?.residual_max ?? 0)) * 1.1,
  );
  /** Camera frame interval from the busiest complete bin (seen + skipped); device-dependent (30 Hz Neon, 25 Hz G3), so measured. */
  let frameBudgetMs = $derived.by(() => {
    const rate = Math.max(0, ...poseSlots.slice(0, SHOW - 1).map((b) => (b ? b.frames + b.skipped : 0)));
    return rate > 0 ? 1000 / rate : null;
  });
  const yOf = (v: number, max: number) => H - (v / max) * (H - PAD_T);
  const xOf = (i: number) => i * U + (U - BAR) / 2;

  /** A positioned stack segment (`y0` = bottom, data units). */
  type Seg = { v: number; y0: number; c: string };
  /** Positions segments bottom to top; hoisted out of `{#each}` (a running total in the inner loop would be O(n²) per bin). */
  function stack(parts: { v: number; c: string }[]): { segs: Seg[]; total: number } {
    const segs: Seg[] = [];
    let below = 0;
    for (const p of parts) {
      const v = p.v > 0 ? p.v : 0;
      if (v > 0) segs.push({ v, y0: below, c: p.c });
      below += v;
    }
    return { segs, total: below };
  }

  function gazeStack(b: GazeBinOut): { v: number; c: string }[] {
    return [
      { v: b.projected, c: G.projected.ink },
      { v: b.tracker_invalid, c: G.noEstimate.ink },
      { v: b.no_pose, c: G.noPose.ink },
      { v: b.refused_stale, c: G.stale.ink },
      { v: b.refused_lead, c: G.lead.ink },
    ];
  }
  function poseStack(b: PoseBinOut): { v: number; c: string }[] {
    const tracked = b.accepted_tracked ?? 0;
    const esm = b.accepted_forward_blur ?? 0;
    const direct6dof = Math.max(0, b.accepted - tracked - esm);
    return [
      { v: direct6dof, c: P.tags.ink },
      { v: tracked, c: P.oneTag.ink },
      { v: esm, c: P.forwardBlur.ink },
      { v: b.superseded, c: P.superseded.ink },
      { v: b.rejected_no_pose, c: P.noPose.ink },
      { v: b.rejected_high_residual, c: P.residual.ink },
      { v: b.rejected_underdetermined, c: P.fewTags.ink },
      { v: b.rejected_out_of_order, c: P.outOfOrder.ink },
      { v: b.skipped, c: P.skipped.ink },
    ];
  }
  function polyline(vals: (number | null)[], max: number): string {
    const pts: string[] = [];
    vals.forEach((v, i) => {
      if (v !== null) pts.push(`${(i * U + U / 2).toFixed(1)},${yOf(v, max).toFixed(1)}`);
    });
    return pts.join(" ");
  }
  let residualLine = $derived(polyline(poseSlots.map((b) => b?.residual_max ?? null), residualMax));
  /** A swatch only for what is painted. */
  let poseFateLegend = $derived([...Object.values(P), RESIDUAL_GATE, ...(residualLine ? [MAX_RESIDUAL] : [])]);

  // ── 3. Gaze latency, stacked by stage ────────────────────────────────
  // A (glasses + phone + network) under B (inside GazeDeck); bars are means, the thin line is A's max.
  // Names and colours from `chart-series.ts`.
  const GAZE_LAT_LEGEND: Series[] = [
    { ...SEGMENTS.transit, hint: `${SEGMENTS.transit.hint}. Blank while no two-way probe batch is fresh.` },
    { ...SEGMENTS.gazeB, hint: `${SEGMENTS.gazeB.hint}.` },
  ];
  // Two stages: transit to the host, then ingress to emission; no stage waits for a pose.
  let gazeLatStacks = $derived(
    gazeSlots.map((b) => {
      if (b === null) return null;
      return stack([
        { v: b.a_ms_mean ?? 0, c: SEGMENTS.transit.ink },
        { v: b.b_ms_mean ?? 0, c: SEGMENTS.gazeB.ink },
      ]);
    }),
  );
  let gazeLatMax = $derived(
    niceMax(
      Math.max(
        0,
        ...gazeLatStacks.map((s) => s?.total ?? 0),
        ...gazeSlots.map((b) => b?.a_ms_max ?? 0),
      ),
      50,
    ),
  );
  let gazeAMaxLine = $derived(polyline(gazeSlots.map((b) => b?.a_ms_max ?? null), gazeLatMax));

  // ── 4. Pose latency, stacked by stage ────────────────────────────────
  // Six additive segments in journey order. `a_ms` is omitted while no probe batch is fresh: the stack then shows only
  // GazeDeck's own share (the legend says so) rather than riding a stale offset.
  const POSE_SEGMENTS = [
    { key: "a_ms_mean", seg: SEGMENTS.transit },
    { key: "queue_ms_mean", seg: SEGMENTS.queue },
    { key: "decode_ms_mean", seg: SEGMENTS.decode },
    { key: "mailbox_ms_mean", seg: SEGMENTS.mailbox },
    { key: "proc_ms_mean", seg: SEGMENTS.detect },
    { key: "handoff_ms_mean", seg: SEGMENTS.handoff },
  ] as const;
  let poseLatStacks = $derived(
    poseSlots.map((b) =>
      b === null ? null : stack(POSE_SEGMENTS.map((s) => ({ v: b[s.key] ?? 0, c: s.seg.ink }))),
    ),
  );
  /** Any visible bin measured a transit (the probe feeds the first band). */
  let poseHasTransit = $derived(poseSlots.some((b) => b?.a_ms_mean != null));
  let poseGate = $derived(win?.maxPoseAgeMs ?? 50);
  let poseLatMax = $derived(
    niceMax(
      Math.max(
        0,
        poseGate,
        ...poseLatStacks.map((s) => s?.total ?? 0),
        ...poseSlots.map((b) => b?.latency_ms_max ?? 0),
        ...gazeSlots.map((b) => b?.pose_age_ms_mean ?? 0),
      ),
      50,
    ),
  );
  let poseTotalMaxLine = $derived(
    polyline(poseSlots.map((b) => b?.latency_ms_max ?? null), poseLatMax),
  );
  /** Same scale: how old the anchor pose was when a gaze sample used it. */
  let poseAgeMeanLine = $derived(
    polyline(gazeSlots.map((b) => b?.pose_age_ms_mean ?? null), poseLatMax),
  );
  let poseTotalNow = $derived(poseNow?.latency_ms_mean ?? null);
  let poseSkipped = $derived(poseSlots.some((b) => b !== null && b.skipped > 0));
  /** A swatch only for what is painted; with no fresh probe the transit band is absent (the legend says why). */
  let poseLatLegend = $derived([
    ...POSE_SEGMENTS.filter((s) => s.key !== "a_ms_mean" || poseHasTransit).map((s) => s.seg),
    ...(poseSkipped ? [SKIPPED_COLUMN] : []),
    ...(poseAgeMeanLine ? [POSE_AGE] : []),
    FRESHNESS_GATE,
    ...(frameBudgetMs !== null ? [FRAME_BUDGET] : []),
    ...(poseTotalMaxLine ? [HOST_TOTAL_MAX] : []),
  ]);
  /** Probe batch A rests on; not fresh = A blank (the app decides). */
  let probe = $derived(win?.probe ?? null);
  let probeStale = $derived(probe !== null && !probe.fresh);
  /** WebSocket consumers, session-wide (the broadcaster is per active profile). */
  let bc = $derived(devices.broadcaster);
  let consumerSilent = $derived(bc.client_count > 0 && bc.echoing_clients < bc.client_count);

  const fmt = (v: number | null | undefined, d = 1) => (v == null ? "–" : v.toFixed(d));
  const pct = (n: number, d: number) => (d > 0 ? `${Math.round((100 * n) / d)}%` : "–");
  const ms = (v: number | null | undefined, d = 0) => (v == null ? "–" : `${v.toFixed(d)} ms`);
  let caption = $derived(`last 60 s${devices.hasChoice ? ` · ${devices.selectedDevice?.label ?? "no device"}` : ""}`);
  let distanceCm = $derived.by(() => {
    const d = liveSurface(live)?.distance_mm;
    return d ? `${(d / 10).toFixed(0)} cm` : "–";
  });
</script>

{#snippet field(label: string, value: string, title: string, ch: number, tone: Tone | null = null)}
  <div class="flex gap-1" data-field {title}>
    <dt class="text-slate-400 whitespace-nowrap">{label}</dt>
    <!-- Half a ch spare: a box of whole ch rounds below its text in scrollWidth. -->
    <dd class="shrink-0 text-right whitespace-nowrap {tone ? `${TONE.ink[tone]} font-semibold` : 'text-slate-100'}" data-tone={tone ?? undefined} data-tone-role={tone ? "ink" : undefined} style="width:{ch + 0.5}ch">{value}</dd>
  </div>
{/snippet}

<!-- Legend swatches straight from the drawn series: same ink, same opacity as the mark. -->
{#snippet swatches(series: readonly Series[])}
  {#each series as s (s.label)}
    <span title={s.hint}><i class="inline-block w-2 align-middle mr-1 {s.kind === 'line' ? 'h-0.5' : 'h-2 rounded-sm'}" style="background:{s.ink};opacity:{s.opacity ?? 1}"></i>{s.label}</span>
  {/each}
{/snippet}

<!-- Dark strip: the focus rule (app.css) reads --focus-ring (brand on it is 3.5:1, white 19:1) and --focus-offset (inset: the layout clips an outset ring). -->
<div data-telemetry-strip class="bg-slate-950 border-t border-white/10 text-slate-300 select-none [--focus-ring:#fff] [--focus-offset:-2px]">
  <!-- Fold toggle, caption and numbers are siblings: the toggle's name stays "Charts", the numbers stay readable folded. -->
  <div class="flex flex-wrap items-start gap-x-4 gap-y-1 px-3 py-1 text-[10px] font-mono">
    <div class="flex items-center gap-3 shrink-0">
      <button
        type="button"
        onclick={() => (devices.telemetryCollapsed = !devices.telemetryCollapsed)}
        aria-expanded={!devices.telemetryCollapsed}
        aria-controls={devices.telemetryCollapsed ? undefined : "telemetry-charts"}
        class="shrink-0 whitespace-nowrap min-h-6 px-1.5 py-1 rounded-sm hover:bg-white/5 transition-colors"
      >
        <span class="text-slate-400" aria-hidden="true">{devices.telemetryCollapsed ? "▸" : "▾"}</span> Charts
      </button>
      <!-- Bounded so a long device label cannot move the headline's wrap point. -->
      <span class="text-slate-400 truncate max-w-[30ch]" title={devices.hasChoice ? caption : undefined}>{caption}</span>
    </div>
    <!-- Two fixed lines, gaze path over pose path, sharing column tracks; each value has a fixed track sized for its
         worst real value, so no field moves when a value changes. Named on a wrapper: a dl takes no ARIA name. -->
    <div role="group" aria-label="Last complete second" data-telemetry-headline class="ml-auto">
      <dl class="grid grid-cols-[repeat(6,max-content)] gap-x-3 gap-y-0.5 tabular-nums">
        <div class="flex gap-1" data-field title={live ? (live.gaze_valid ? "gaze estimate available" : "no gaze estimate") : "unknown"}>
          <dt class="text-slate-400 whitespace-nowrap">gaze</dt>
          <dd class="shrink-0 flex items-center justify-end" style="width:2ch">
            <span aria-hidden="true" class="w-1.5 h-1.5 rounded-full shrink-0 bg-current {TONE.ink[gazeTone]}" data-tone={gazeTone} data-tone-role="ink"></span>
            <span class="sr-only">{live === undefined ? "unknown" : live.gaze_valid ? "available" : "none"}</span>
          </dd>
        </div>
        {@render field("samples", gazeNow ? `${gazeNow.seen}/s` : "–", "Gaze samples received in the last complete second", 5)}
        {@render field("projected", gazeNow ? pct(gazeNow.projected, gazeNow.seen) : "–", "Share of those samples projected onto a surface; the rest were flagged invalid by the tracker or had no usable surface pose", 4)}
        {@render field(SEGMENTS.transit.label, ms(gazeNow?.a_ms_mean), `${SEGMENTS.transit.hint}. Mean of the last complete second, from the two-way clock probe; blank without a fresh probe batch`, 6)}
        {@render field(SEGMENTS.gazeB.label, ms(gazeNow?.b_ms_mean, 2), `${SEGMENTS.gazeB.hint}. Mean of the last complete second`, 8)}
        {@render field("pose age", ms(gazeNow?.pose_age_ms_mean), POSE_AGE_HINT, 6)}
        {@render field("distance", distanceCm, "Scene camera to the surface, measured square to the surface plane", 6)}
        {@render field("frames", poseNow ? `${poseNow.accepted}/${poseNow.frames + poseNow.skipped}` : "–", "Scene frames registered on a surface, of those received in the last complete second", 5)}
        <!-- Rose past the gate in force (the chart's dashed line). -->
        {@render field("residual", poseNow?.residual_max != null ? `${fmt(poseNow.residual_max)} px` : "–", "Worst tag reprojection residual of the last complete second, against the registration gate", 7, poseNow?.residual_max != null && poseNow.residual_max > gate ? "bad" : null)}
        {@render field("detect", poseNow?.proc_ms_max != null ? `${fmt(poseNow.proc_ms_max, 0)} of ${fmt(frameBudgetMs, 0)} ms` : "–", "Detection cost per frame, max of the last complete second, against the camera's frame interval", 12)}
        {@render field("pose in GazeDeck", ms(poseTotalNow), "Scene frame arrival to registered surface pose reaching the live flow, inside GazeDeck. Mean of the last complete second", 7)}
      </dl>
    </div>
  </div>

  {#if !devices.telemetryCollapsed}
    <div id="telemetry-charts" role="region" aria-label="Telemetry charts, last 60 s" class="grid grid-cols-4 gap-px bg-white/10 border-t border-white/10">
      <!-- 1. Gaze sample fate -->
      <div class="bg-slate-950 px-3 pt-1.5 pb-2" data-chart-panel>
        <div class="flex items-baseline justify-between text-[10px] font-mono mb-1">
          <span class="text-slate-400">gaze sample fate</span>
          <span class="text-slate-400">{gazeMax}/s</span>
        </div>
        <div class="relative">
          <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" class="w-full h-20 block">
            <line x1="0" y1={yOf(gazeMax, gazeMax)} x2={W} y2={yOf(gazeMax, gazeMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={yOf(gazeMax / 2, gazeMax)} x2={W} y2={yOf(gazeMax / 2, gazeMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={H} x2={W} y2={H} data-grid stroke="#ffffff" stroke-opacity="0.18" />
            {#each gazeSlots as b, i (i)}
              {#if b}
                {@const filling = rightT !== null && b.t === win?.newestT && i === SHOW - 1}
                {@const st = stack(gazeStack(b))}
                <g opacity={filling ? 0.45 : 1}>
                  {#each st.segs as seg, k (k)}
                    <rect
                      x={xOf(i)}
                      y={yOf(seg.y0 + seg.v, gazeMax)}
                      width={BAR}
                      height={yOf(seg.y0, gazeMax) - yOf(seg.y0 + seg.v, gazeMax)}
                      fill={seg.c}
                    />
                  {/each}
                </g>
              {/if}
            {/each}
          </svg>
          <!-- Y axis: counts per device-second. -->
          <span class="absolute left-0.5 top-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{gazeMax}</span>
          <span class="absolute left-0.5 top-1/2 -translate-y-1/2 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{Math.round(gazeMax / 2)}</span>
          <span class="absolute left-0.5 bottom-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">0</span>
        </div>
        <div class="flex justify-between text-[8px] font-mono text-slate-400 mt-0.5 px-0.5">
          {#each X_TICKS as t (t)}<span>{t}</span>{/each}
        </div>
        <div class="flex flex-wrap gap-x-2.5 text-[9px] font-mono text-slate-400 mt-1" data-legend>
          {@render swatches(Object.values(G))}
        </div>
      </div>

      <!-- 2. Registration -->
      <div class="bg-slate-950 px-3 pt-1.5 pb-2" data-chart-panel>
        <div class="flex items-baseline justify-between text-[10px] font-mono mb-1">
          <span class="text-slate-400">surface registration</span>
          <span class="text-slate-400">{poseMax} fps · gate {gate.toFixed(1)} px</span>
        </div>
        <div class="relative">
          <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" class="w-full h-20 block">
            <line x1="0" y1={yOf(poseMax, poseMax)} x2={W} y2={yOf(poseMax, poseMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={yOf(poseMax / 2, poseMax)} x2={W} y2={yOf(poseMax / 2, poseMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={H} x2={W} y2={H} data-grid stroke="#ffffff" stroke-opacity="0.18" />
            {#each poseSlots as b, i (i)}
              {#if b}
                {@const filling = rightT !== null && b.t === win?.newestT && i === SHOW - 1}
                {@const st = stack(poseStack(b))}
                <g opacity={filling ? 0.45 : 1}>
                  {#each st.segs as seg, k (k)}
                    <rect
                      x={xOf(i)}
                      y={yOf(seg.y0 + seg.v, poseMax)}
                      width={BAR}
                      height={yOf(seg.y0, poseMax) - yOf(seg.y0 + seg.v, poseMax)}
                      fill={seg.c}
                    />
                  {/each}
                </g>
              {/if}
            {/each}
            <!-- Residual gate and per-second max on their own scale. -->
            <line x1="0" y1={yOf(gate, residualMax)} x2={W} y2={yOf(gate, residualMax)} stroke={RESIDUAL_GATE.ink} stroke-opacity={RESIDUAL_GATE.opacity} stroke-dasharray="3 3" vector-effect="non-scaling-stroke" />
            {#if residualLine}
              <polyline points={residualLine} fill="none" stroke={MAX_RESIDUAL.ink} stroke-width="1.5" vector-effect="non-scaling-stroke" />
            {/if}
          </svg>
          <!-- Y axis: frames/s. The residual line has its own scale (header, dashed gate). -->
          <span class="absolute left-0.5 top-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{poseMax}</span>
          <span class="absolute left-0.5 top-1/2 -translate-y-1/2 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{Math.round(poseMax / 2)}</span>
          <span class="absolute left-0.5 bottom-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">0</span>
        </div>
        <div class="flex justify-between text-[8px] font-mono text-slate-400 mt-0.5 px-0.5">
          {#each X_TICKS as t (t)}<span>{t}</span>{/each}
        </div>
        <div class="flex flex-wrap gap-x-2.5 text-[9px] font-mono text-slate-400 mt-1" data-legend>
          {@render swatches(poseFateLegend)}
        </div>
      </div>

      <!-- 3. Gaze latency -->
      <div class="bg-slate-950 px-3 pt-1.5 pb-2" data-chart-panel>
        <div class="flex items-baseline justify-between text-[10px] font-mono mb-1">
          <span class="text-slate-400">gaze latency</span>
          <span class="text-slate-400">{gazeLatMax} ms</span>
        </div>
        <div class="relative">
          <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" class="w-full h-20 block">
            <line x1="0" y1={yOf(gazeLatMax, gazeLatMax)} x2={W} y2={yOf(gazeLatMax, gazeLatMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={yOf(gazeLatMax / 2, gazeLatMax)} x2={W} y2={yOf(gazeLatMax / 2, gazeLatMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={H} x2={W} y2={H} data-grid stroke="#ffffff" stroke-opacity="0.18" />
            {#each gazeLatStacks as st, i (i)}
              {#if st}
                {@const filling = rightT !== null && gazeSlots[i]?.t === win?.newestT && i === SHOW - 1}
                <g opacity={filling ? 0.45 : 1}>
                  {#each st.segs as seg, k (k)}
                    <rect
                      x={xOf(i)}
                      y={yOf(seg.y0 + seg.v, gazeLatMax)}
                      width={BAR}
                      height={yOf(seg.y0, gazeLatMax) - yOf(seg.y0 + seg.v, gazeLatMax)}
                      fill={seg.c}
                    />
                  {/each}
                </g>
              {/if}
            {/each}
            {#if gazeAMaxLine}
              <polyline points={gazeAMaxLine} fill="none" stroke={SEGMENTS.transit.ink} stroke-width="1" vector-effect="non-scaling-stroke" />
            {/if}
          </svg>
          <!-- Y axis: ms per gaze sample (mean). -->
          <span class="absolute left-0.5 top-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{gazeLatMax}</span>
          <span class="absolute left-0.5 top-1/2 -translate-y-1/2 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{Math.round(gazeLatMax / 2)}</span>
          <span class="absolute left-0.5 bottom-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">0</span>
        </div>
        <div class="flex justify-between text-[8px] font-mono text-slate-400 mt-0.5 px-0.5">
          {#each X_TICKS as t (t)}<span>{t}</span>{/each}
        </div>
        <div class="flex flex-wrap gap-x-2.5 text-[9px] font-mono text-slate-400 mt-1" data-legend>
          {@render swatches(GAZE_LAT_LEGEND)}
          <span>bars: mean · thin line: transit max</span>
        </div>
      </div>

      <!-- 4. Pose latency -->
      <div class="bg-slate-950 px-3 pt-1.5 pb-2" data-chart-panel>
        <div class="flex items-baseline justify-between text-[10px] font-mono mb-1">
          <span class="text-slate-400">pose latency</span>
          <span class="text-slate-400">{poseLatMax} ms · gate {poseGate.toFixed(0)} ms</span>
        </div>
        <div class="relative">
          <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" class="w-full h-20 block">
            <line x1="0" y1={yOf(poseLatMax, poseLatMax)} x2={W} y2={yOf(poseLatMax, poseLatMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={yOf(poseLatMax / 2, poseLatMax)} x2={W} y2={yOf(poseLatMax / 2, poseLatMax)} data-grid stroke="#ffffff" stroke-opacity="0.08" />
            <line x1="0" y1={H} x2={W} y2={H} data-grid stroke="#ffffff" stroke-opacity="0.18" />
            <!-- Skipped frames: a pose with no latency at all, not a slow one. -->
            {#each poseSlots as b, i (i)}
              {#if b && b.skipped > 0}
                <rect x={xOf(i)} y={PAD_T} width={BAR} height={H - PAD_T} fill={SKIPPED_COLUMN.ink} opacity={SKIPPED_COLUMN.opacity} />
              {/if}
            {/each}
            {#each poseLatStacks as st, i (i)}
              {#if st}
                {@const filling = rightT !== null && poseSlots[i]?.t === win?.newestT && i === SHOW - 1}
                <g opacity={filling ? 0.45 : 1}>
                  {#each st.segs as seg, k (k)}
                    <rect
                      x={xOf(i)}
                      y={yOf(seg.y0 + seg.v, poseLatMax)}
                      width={BAR}
                      height={yOf(seg.y0, poseLatMax) - yOf(seg.y0 + seg.v, poseLatMax)}
                      fill={seg.c}
                    />
                  {/each}
                </g>
              {/if}
            {/each}
            <!-- Freshness gate in force (past it a gaze sample is refused as stale), same dashed idiom as panel 2. -->
            <line x1="0" y1={yOf(poseGate, poseLatMax)} x2={W} y2={yOf(poseGate, poseLatMax)} stroke={FRESHNESS_GATE.ink} stroke-opacity={FRESHNESS_GATE.opacity} stroke-dasharray="3 3" vector-effect="non-scaling-stroke" />
            {#if frameBudgetMs !== null}
              <line x1="0" y1={yOf(frameBudgetMs, poseLatMax)} x2={W} y2={yOf(frameBudgetMs, poseLatMax)} stroke={FRAME_BUDGET.ink} stroke-opacity={FRAME_BUDGET.opacity} stroke-dasharray="2 4" vector-effect="non-scaling-stroke" />
            {/if}
            {#if poseTotalMaxLine}
              <polyline points={poseTotalMaxLine} fill="none" stroke={HOST_TOTAL_MAX.ink} stroke-opacity={HOST_TOTAL_MAX.opacity} stroke-width="1" vector-effect="non-scaling-stroke" />
            {/if}
            {#if poseAgeMeanLine}
              <!-- Dark casing: the line crosses bands of every lightness and must part from each. -->
              <polyline points={poseAgeMeanLine} data-casing fill="none" class="text-slate-950" stroke="currentColor" stroke-width="3.5" vector-effect="non-scaling-stroke" />
              <polyline points={poseAgeMeanLine} fill="none" stroke={POSE_AGE.ink} stroke-width="1.5" stroke-dasharray="5 2" vector-effect="non-scaling-stroke" />
            {/if}
          </svg>
          <!-- Y axis: ms per scene frame (mean). -->
          <span class="absolute left-0.5 top-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{poseLatMax}</span>
          <span class="absolute left-0.5 top-1/2 -translate-y-1/2 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">{Math.round(poseLatMax / 2)}</span>
          <span class="absolute left-0.5 bottom-0 text-[8px] font-mono text-slate-400 bg-slate-950/70 px-0.5 leading-none">0</span>
        </div>
        <div class="flex justify-between text-[8px] font-mono text-slate-400 mt-0.5 px-0.5">
          {#each X_TICKS as t (t)}<span>{t}</span>{/each}
        </div>
        <div class="flex flex-wrap gap-x-2.5 text-[9px] font-mono text-slate-400 mt-1" data-legend>
          {@render swatches(poseLatLegend)}
          {#if !poseHasTransit}
            <span class={TONE.ink.warn} data-tone="warn" data-tone-role="ink" title="transit needs a fresh two-way clock-probe batch; until one lands the stack shows only the host-side segments">no transit (probe)</span>
          {/if}
          <span>bars: mean</span>
        </div>
        <!-- Is the probe alive, is the consumer reporting back: fixed labels, colour carries the state, no toast. -->
        <div class="flex flex-wrap gap-x-3 text-[9px] font-mono text-slate-400 mt-1 tabular-nums">
          <span title="two-way clock probe: device − host offset, ± half the smallest round trip, seconds since the batch. Amber once the batch is too old to drive the transit bands, which are then blank rather than riding a stale offset.">
            probe
            <span class={probe === null ? "text-slate-400" : probeStale ? TONE.ink.warn : "text-slate-300"} data-tone={probe !== null && probeStale ? "warn" : undefined} data-tone-role={probe !== null && probeStale ? "ink" : undefined}>
              {probe ? `${probe.offset_ms.toFixed(1)} ms ±${(probe.rtt_ms / 2).toFixed(1)} · ${probe.age_s.toFixed(0)} s` : "–"}
            </span>
          </span>
          <span title="WebSocket consumers: connected · echoing packets back within 5 s · echo round trip (last second, mean) · ping round trip · packets missed by a consumer too slow to keep up (shown once non-zero). A connected consumer that does not echo gets no delivery latency in the report: one line to fix, described in the hello frame.">
            consumers <span class="text-slate-300">{bc.client_count}</span>
            <span class={consumerSilent ? TONE.ink.warn : "text-slate-300"} data-tone={consumerSilent ? "warn" : undefined} data-tone-role={consumerSilent ? "ink" : undefined}>echo {bc.echoing_clients}/{bc.client_count}</span>
            {#if bc.consumer_lagged > 0}<span class={TONE.ink.warn} data-tone="warn" data-tone-role="ink">missed {bc.consumer_lagged}</span>{/if}
            <span>rt {fmt(bc.c_rt_ms_mean, 2)} ms</span>
            <span>ping {fmt(bc.last_pong_rtt_ms, 2)} ms</span>
          </span>
        </div>
      </div>
    </div>
  {/if}
</div>
