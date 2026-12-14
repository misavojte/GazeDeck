<script lang="ts">
  // Full per-target picture of one completed episode (LiveCanvas's circles carry only a state colour and one number):
  // the spatial offset pattern (target -> measured fixation as a vector) plus every `compute_episode_metrics` metric.
  // Opened from SessionControls; store-free like the other stats modals (plain data props).
  import { DEFAULT_ACCURACY_THRESHOLD_DEG, type DeviceScore, type EpisodeVerdict, type TargetScore, type ValidationTarget } from "$lib/types";
  import { knownThreshold, TARGET_TONE, targetState, verdictTitle, verdictTone, verdictWord, type TargetState } from "$lib/validation/episode-verdict";
  import { fmtMs, fmtDateTime, fmtEpisodeNumber } from "$lib/format";
  import { lagView } from "$lib/validation/scene-timing";
  import { TONE, type Tone } from "$lib/tone";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";
  import VerdictBadge from "$lib/validation/VerdictBadge.svelte";
  import Notice from "$lib/ui/Notice.svelte";

  /** Only what this modal draws, narrower than `Surface`: a live `Surface` and a finished session's manifest-sourced
   *  `ValidationSurfaceSnapshot` (no camera/detection config) both satisfy it structurally. */
  interface ValidationSurfaceView {
    /** For the timing text; null when the session's manifest has none. */
    name?: string | null;
    width_mm: number;
    height_mm: number;
    validation_targets: ValidationTarget[];
  }

  let {
    metrics,
    matched,
    total,
    verdict,
    conditions,
    conditionNotes = [],
    matchesTrusted,
    verdictGiven = null,
    accuracyThresholdDeg,
    thresholdRecorded = true,
    episodeNumber,
    surface,
    close,
    back,
    completedAt,
    lagAppliedMs = null,
    lagUsable,
    warnings = [],
  }: {
    metrics: DeviceScore;
    matched: number;
    total: number;
    /** The backend's verdict: the badge and sentence above the tiles. */
    verdict: EpisodeVerdict;
    /** Every condition found, worst first, one line each. */
    conditions: EpisodeVerdict[];
    /** The backend's sentence per condition, same order: the first heads the modal, the rest sit in the condition box. */
    conditionNotes?: string[];
    /** Matches are per-target evidence (`matches_trusted`). */
    matchesTrusted: boolean;
    /** What the operator was told when it was recorded, when known. */
    verdictGiven?: EpisodeVerdict | null;
    /** Ring threshold, degrees; omitted live (the score carries it). */
    accuracyThresholdDeg?: number;
    /** False for an episode recorded before the threshold existed: rings show the default, which judged nothing. */
    thresholdRecorded?: boolean;
    episodeNumber: number | null;
    surface: ValidationSurfaceView;
    /** X/Escape/backdrop fully dismiss (`<Modal close>`). `back` is a separate return to a list (as `ProfileInspectorModal`'s
     *  "←"); omitted from the live pane, which has no list. */
    close: () => void;
    back?: () => void;
    /** RFC 3339 completion time for the subtitle; only for a finished session's episode (the live row has its own clock). */
    completedAt?: string;
    /** Lag this episode put on the live gaze, ms (live result, or the recording's journal). */
    lagAppliedMs?: number | null;
    /** Backend `lag_usable` (`LagScore::usable`): the timing chip and sentence follow it. */
    lagUsable: boolean;
    /** Complete's `warnings`, verbatim (live only; a recorded episode stores none). */
    warnings?: string[];
  } = $props();

  const timing = $derived(lagView(metrics.lag, lagUsable, lagAppliedMs, surface.name, verdict === "all_matched"));

  const completedAtLabel = $derived(completedAt ? fmtDateTime(completedAt) : null);

  // The score's own, or the listing's for an older episode.
  const accThresholdDeg = $derived(accuracyThresholdDeg ?? metrics.accuracy_threshold_deg ?? NaN);
  const tone = $derived(verdictTone(verdict));
  const verdictSentence = $derived(conditions.length > 0 ? (conditionNotes[0] ?? "") : verdictTitle(verdict, matched, total));
  const trusted = $derived(matchesTrusted);
  // The matched count is the verdict row's alone; only accuracy is toned among the tiles, by its condition (core omits it
  // when matches are untrusted).
  const accTone = $derived<Tone>(conditions.includes("accuracy_over_threshold") ? "warn" : "neutral");
  // The first note is the headline.
  const conditionLines = $derived(conditionNotes.slice(1));
  // Toned by the lines it holds alone (worst first), so one fact never shows in two tones.
  const noticeTone = $derived<Tone>(conditions.slice(1).some((c) => verdictTone(c) === "bad") ? "bad" : "warn");
  // The recorded verdict differs only when the rules changed (`verdict_given`): a fact about the software, untoned.
  const verdictChanged = $derived(verdictGiven != null && verdictGiven !== verdict);
  // A condition's sentence is said above; the warnings list keeps only what it does not say.
  const otherWarnings = $derived(warnings.filter((w) => !conditionNotes.includes(w)));

  // `targetState` is shared with the live canvas; the same threshold test draws the ring and legend.
  const threshold = $derived(knownThreshold(accThresholdDeg));
  const hasThreshold = $derived(threshold !== null);
  function stateFor(t: TargetScore | null): TargetState {
    return targetState(t, accThresholdDeg, trusted);
  }

  function fmtDeg(v: number | null | undefined): string {
    return v == null || !Number.isFinite(v) ? "–" : `${v.toFixed(2)}°`;
  }
  function fmtPct(v: number | null): string {
    return v == null ? "–" : `${v.toFixed(1)}%`;
  }

  const metricsByLabel = $derived(new Map(metrics.targets.map((t) => [t.label, t])));


  // Plot geometry. Targets sit at real mm positions; each offset is drawn in angle space at one scale (`k` viewBox
  // units per degree), so the dashed ring IS the threshold and "inside" is exactly `acc_deg <= threshold` at any
  // distance. Direction from the per-axis angles (surface axes, +y down), length from `acc_deg` (never rounding-dependent).
  const W = $derived(surface.width_mm);
  const H = $derived(surface.height_mm);
  const S = $derived(Math.max(W, H));
  // Scaled to mm before subtracting, as Rust's `closest_target_pair`, so both agree at the 1 mm boundary.
  const closest = $derived.by(() => {
    const t = surface.validation_targets ?? [];
    let min = Infinity;
    for (let i = 0; i < t.length; i++)
      for (let j = i + 1; j < t.length; j++)
        min = Math.min(min, Math.hypot(t[i].x_norm * W - t[j].x_norm * W, t[i].y_norm * H - t[j].y_norm * H));
    return min;
  });
  // Under 1 mm (Rust `MIN_TARGET_SEPARATION_MM`, a layout the app refuses; only old recordings) rings and offsets have no
  // size: no plot, so no dot reads pass. Every drawn plot keeps the guarantees below.
  const plotRefused = $derived(closest < 1);
  // Crosshair half-length, dot radius, font size: fractions of the surface (legible on a tablet and a wall), shrunk by
  // `g` once the closest pair is too near for full-size glyphs. `tight` = spacing where they just fit
  // (ring RING_OF_CLOSEST x closest, cap CAP_MIN x ring).
  const RING_OF_CLOSEST = 0.25;
  const CAP_MIN = 1.2;
  const R0 = $derived(S * 0.013);
  const DOT0 = $derived(R0 * 0.55);
  const FS0 = $derived(S * 0.022);
  const GAP0 = $derived(FS0 * 0.25);
  const tight = $derived((GAP0 + 2 * FS0 + DOT0) / (1 - RING_OF_CLOSEST - CAP_MIN * RING_OF_CLOSEST));
  // 0 when targets coincide: only valid behind the plotRefused branch.
  const g = $derived(Math.min(1, closest / tight));
  const R = $derived(R0 * g);
  const DOT_R = $derived(DOT0 * g);
  const FS = $derived(FS0 * g);
  const GAP = $derived(GAP0 * g);
  // Ring radius from the layout, never the data (an outlier would shrink every ring): a quarter of the closest pair
  // keeps rings apart. Never under 2 x crosshair: 2R <= 0.2065 closest by `g`.
  const ringR = $derived(Math.min(RING_OF_CLOSEST * closest, 0.08 * S));
  // The scale needs a threshold even when none is known (then no ring).
  const scaleDeg = $derived(threshold ?? DEFAULT_ACCURACY_THRESHOLD_DEG);
  const k = $derived(ringR / scaleDeg);
  // One off-scale cap: glyphs shrink with spacing, so the inner term is never under CAP_MIN x ringR: the capped dot centre is
  // outside its own ring, and the dot clears the neighbour's ring and label.
  const cap = $derived(Math.min(2.5 * ringR, closest - ringR - GAP - 2 * FS - DOT_R));

  interface Mark {
    tx: number;
    ty: number;
    /** End of the drawn offset; null when the target has no direction. */
    end: { x: number; y: number; capped: boolean } | null;
  }
  const finite = (v: number | null | undefined): v is number => v != null && Number.isFinite(v);
  function markFor(target: ValidationTarget, m: TargetScore | null): Mark {
    const tx = target.x_norm * W;
    const ty = target.y_norm * H;
    if (!m || !m.matched_fixation || !finite(m.acc_deg) || !finite(m.acc_x_deg) || !finite(m.acc_y_deg)) {
      return { tx, ty, end: null };
    }
    const h = Math.hypot(m.acc_x_deg, m.acc_y_deg);
    // No direction for a non-zero offset: a dot on the target would read as a pass.
    if (h === 0 && m.acc_deg > 0) return { tx, ty, end: null };
    const [ux, uy] = h > 0 ? [m.acc_x_deg / h, m.acc_y_deg / h] : [0, 0];
    const len = m.acc_deg * k;
    const capped = len > cap;
    const d = capped ? cap : len;
    return { tx, ty, end: { x: tx + ux * d, y: ty + uy * d, capped } };
  }
  const marks = $derived(
    surface.validation_targets.map((target) => {
      const m = metricsByLabel.get(target.label) ?? null;
      return { target, m, state: stateFor(m), ...markFor(target, m) };
    }),
  );
  // A capped mark's number: above the dot for a mostly horizontal offset, beside it toward the middle for a vertical one (never cut at an edge).
  interface TextAt {
    x: number;
    y: number;
    anchor: "start" | "middle" | "end";
    baseline: "auto" | "central";
  }
  function cappedText(mk: Mark & { end: { x: number; y: number } }): TextAt {
    const { x, y } = mk.end;
    if (Math.abs(x - mk.tx) >= Math.abs(y - mk.ty)) {
      return { x, y: y - DOT_R - GAP, anchor: "middle", baseline: "auto" };
    }
    const right = x <= W / 2;
    return { x: right ? x + DOT_R + GAP : x - DOT_R - GAP, y, anchor: right ? "start" : "end", baseline: "central" };
  }
  // Matched with an accuracy but no direction: the number below the crosshair, toward the middle.
  function bareText(mk: Mark): TextAt {
    const right = mk.tx <= W / 2;
    return { x: right ? mk.tx + R + GAP : mk.tx - R - GAP, y: mk.ty + R + FS, anchor: right ? "start" : "end", baseline: "auto" };
  }
  // Fitted to everything drawn, not the surface (an SVG root clips at its viewBox: the outline is cut away from the
  // targets); text boxes estimated at 0.7 em, a wide fallback monospace's advance. Longer side never under half the
  // surface: glyphs are fractions of it, a sparse layout's fit would blow them up.
  const view = $derived.by(() => {
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    const add = (xa: number, ya: number, xb: number, yb: number) => {
      x0 = Math.min(x0, xa); y0 = Math.min(y0, ya); x1 = Math.max(x1, xb); y1 = Math.max(y1, yb);
    };
    const addText = (t: TextAt, chars: number) => {
      const w = 0.7 * FS * chars;
      const left = t.anchor === "start" ? t.x : t.anchor === "end" ? t.x - w : t.x - w / 2;
      const top = t.baseline === "central" ? t.y - 0.6 * FS : t.y - FS;
      add(left, top, left + w, top + 1.3 * FS);
    };
    for (const mk of marks) {
      add(mk.tx - ringR, mk.ty - ringR, mk.tx + ringR, mk.ty + ringR);
      addText({ x: mk.tx, y: mk.ty - ringR - GAP, anchor: "middle", baseline: "auto" }, mk.target.label.length);
      if (mk.end) {
        add(mk.end.x - DOT_R, mk.end.y - DOT_R, mk.end.x + DOT_R, mk.end.y + DOT_R);
        if (mk.end.capped) addText(cappedText({ ...mk, end: mk.end }), fmtDeg(mk.m?.acc_deg).length);
      } else if (mk.m?.matched_fixation && finite(mk.m.acc_deg)) {
        addText(bareText(mk), fmtDeg(mk.m.acc_deg).length);
      }
    }
    if (marks.length === 0) [x0, y0, x1, y1] = [0, 0, W, H];
    const pad = 2 * GAP;
    let [x, y, w, h] = [x0 - pad, y0 - pad, x1 - x0 + 2 * pad, y1 - y0 + 2 * pad];
    const span = 0.5 * S;
    if (w >= h && w < span) [x, w] = [x - (span - w) / 2, span];
    else if (h > w && h < span) [y, h] = [y - (span - h) / 2, span];
    return { x, y, w, h };
  });
  // One key per state drawn, coloured as its marks.
  const KEY_WORD: Record<TargetState, string> = {
    pass: "within",
    warn: "above",
    fail: "no match or no accuracy",
    unreliable: "unreliable",
    neutral: "not judged",
  };
  const KEY_ORDER: TargetState[] = ["pass", "warn", "fail", "unreliable", "neutral"];
  const keys = $derived(KEY_ORDER.filter((s) => marks.some((mk) => mk.state === s)));
  const legend = $derived(
    hasThreshold
      ? `offsets in degrees · dashed ring = ${fmtDeg(accThresholdDeg)} threshold${thresholdRecorded ? "" : " (default, not recorded)"}`
      : "offsets in degrees · no threshold",
  );

  // Per-target table as tab-separated text (pastes as columns), full precision, empty cells for a missing value. Store-free: a failure shows in the button.
  let copyState = $state<"idle" | "copied" | "failed">("idle");
  async function copyTable() {
    const cell = (v: number | null | undefined) => (v == null ? "" : String(v));
    const rows = [
      ["target", "accuracy_deg", "precision_rms_s2s_deg", "data_loss_pct", "dwell_ms"],
      ...surface.validation_targets.map((t) => {
        const m = metricsByLabel.get(t.label);
        return [t.label, cell(m?.acc_deg), cell(m?.rms_deg), cell(m?.data_loss_pct), cell(m?.fixation_duration_ms)];
      }),
    ];
    try {
      await navigator.clipboard.writeText(rows.map((r) => r.join("\t")).join("\n"));
      copyState = "copied";
    } catch {
      copyState = "failed";
    }
    setTimeout(() => (copyState = "idle"), 1500);
  }

  const subtitle = $derived(`${metrics.device_label}${completedAtLabel ? ` · ${completedAtLabel}` : ""}`);
</script>

<Modal {close} ariaLabel="Validation detail" dialogClass="w-[min(56rem,calc(100vw-2rem))]">
  <ModalHeader
    title="Validation {fmtEpisodeNumber(episodeNumber)}"
    {subtitle}
    {back}
    backLabel="Back to episode list"
    {close}
  />

  <div class="p-5 max-h-[80vh] overflow-y-auto space-y-5">
    <div class="space-y-1">
      <div data-testid="episode-verdict" data-tone={tone} data-tone-role="strong" class="flex items-center gap-2 text-[12px] font-medium {TONE.strong[tone]}">
        <VerdictBadge {verdict} {matched} {total} />
        <span data-testid="episode-verdict-sentence">{verdictSentence}</span>
      </div>
      {#if verdictGiven && verdictChanged}
        <p data-testid="episode-verdict-given" data-tone="neutral" data-tone-role="text" class="text-[11px] {TONE.text.neutral}">
          Judged {verdictWord(verdictGiven)} when recorded; this version's validation rules judge it {verdictWord(verdict)}.
        </p>
      {/if}
    </div>

    <dl class="grid grid-cols-4 gap-2 text-center">
      <div
        data-testid="tile-matched"
        data-tone="neutral"
        data-tone-role="tile"
        class="{TONE.tile.neutral} rounded-lg py-2"
        title="Targets matched to a fixation, of {total}"
      >
        <dt data-tone="neutral" data-tone-role="text" class="text-[9px] {TONE.text.neutral} uppercase tracking-wide font-medium">Matched</dt>
        <dd class="text-sm font-mono font-semibold">
          {matched}/{total}
        </dd>
      </div>
      <div
        data-testid="tile-median-acc"
        data-tone={accTone}
        data-tone-role="tile"
        class="{TONE.tile[accTone]} rounded-lg py-2"
        title="Median accuracy over the {metrics.median_n} matched targets that have one, of {total}"
      >
        <dt data-tone={accTone} data-tone-role="text" class="text-[9px] {TONE.text[accTone]} uppercase tracking-wide font-medium">Median acc.</dt>
        <dd class="text-sm font-mono font-semibold">{fmtDeg(metrics.median_acc_deg)}</dd>
      </div>
      <div
        data-testid="tile-data-loss"
        data-tone="neutral"
        data-tone-role="tile"
        class="{TONE.tile.neutral} rounded-lg py-2"
        title="Samples missing or lost over the episode, {metrics.gaze_rate_hz == null ? 'gaze rate not measured' : `measured ${Math.round(metrics.gaze_rate_hz)} Hz`}, by cause: missing from the stream {fmtPct(metrics.loss_missing_pct)}, glasses gave no gaze {fmtPct(metrics.loss_tracker_pct)}, no surface pose (tags not seen or refused) {fmtPct(metrics.loss_registration_pct)}, pose too far ahead of the gaze {fmtPct(metrics.loss_freshness_pct)}"
      >
        <dt data-tone="neutral" data-tone-role="text" class="text-[9px] {TONE.text.neutral} uppercase tracking-wide font-medium">Data loss</dt>
        <dd class="text-sm font-mono font-semibold">
          {fmtPct(metrics.overall_data_loss_pct)}
        </dd>
      </div>
      <div
        data-testid="tile-fixations"
        data-tone="neutral"
        data-tone-role="tile"
        class="{TONE.tile.neutral} rounded-lg py-2"
        title="Fixations long enough to be matched to a target, of all fixations in the episode. Many more in all than matched points to looks away from the surface or refixations."
      >
        <dt data-tone="neutral" data-tone-role="text" class="text-[9px] {TONE.text.neutral} uppercase tracking-wide font-medium">Fixations</dt>
        <dd class="text-sm font-mono font-semibold">
          {metrics.n_eligible_fixations}/{metrics.n_fixations}
        </dd>
      </div>
    </dl>

    {#if conditionLines.length > 0}
      <Notice tone={noticeTone} data-testid="episode-conditions">
        <div class="text-[11px]">
          {#each conditionLines as line (line)}
            <p>{line}</p>
          {/each}
        </div>
      </Notice>
    {/if}

    <!-- Complete's warnings, kept after the toasts expire. -->
    {#if otherWarnings.length > 0}
      <details data-testid="episode-warnings" class="text-[11px] rounded border border-slate-200 bg-white px-2 py-1.5">
        <summary class="cursor-pointer font-medium text-slate-700">Warnings at completion ({otherWarnings.length})</summary>
        <ul class="mt-1 space-y-0.5 list-disc pl-4 text-slate-700 leading-relaxed">
          {#each otherWarnings as w, i (i)}
            <li>{w}</li>
          {/each}
        </ul>
      </details>
    {/if}

    <div data-testid="episode-timing" data-tone={timing.tone} data-tone-role="tile" data-card class="rounded-lg border-(length:--card-border) px-(--card-pad-x) py-2 {TONE.tile[timing.tone]}">
      <span class="text-[9px] uppercase tracking-wide font-medium">Timing (nodding)</span>
      <p class="text-[11px] mt-0.5 leading-snug">{timing.sentence}</p>
      {#if timing.detail}
        <p class="text-[10px] font-mono mt-1">{timing.detail}</p>
      {/if}
      {#if metrics.lag && metrics.lag.windows > 0}
        <p class="text-[10px] font-mono mt-1">
          {metrics.lag.windows} s on the point ({metrics.lag.rejected} samples off it) ·
          head {metrics.lag.head_motion_deg.toFixed(0)}° ·
          VOR gain {metrics.lag.vor_gain?.toFixed(2) ?? "–"}
        </p>
      {/if}
    </div>

    <div class="flex flex-wrap gap-5 items-start">
      <div class="min-w-0 flex-[2_1_18rem]">
        <div class="flex justify-start mb-1">
          <button
            onclick={copyTable}
            title="Copy the per-target table, tab-separated, for a spreadsheet"
            class="px-2 py-0.5 rounded border border-slate-300 hover:bg-slate-100 text-slate-700 text-[10px] font-medium transition-colors"
          >
            {copyState === "copied" ? "Copied" : copyState === "failed" ? "Copy failed" : "Copy table"}
          </button>
        </div>
        <!-- One grid (app.css `row-list`) for header and targets: each column starts at one x. Static table, so `auto`
         tracks sit numbers beside the widest label; the filler takes the rest. -->
        <div class="row-list gap-x-3 gap-y-0.5 grid-cols-[[target]_auto_[acc]_auto_[rms]_auto_[loss]_auto_[dwell]_auto_[fill]_minmax(0,1fr)]">
          <div class="row text-[9px] uppercase tracking-wide text-slate-500 font-medium px-1.5 mb-0.5">
            <span class="col-[target]">Target</span>
            <span class="col-[acc] text-right" title="Angular offset from the target: the median offset of the matched fixation's samples, per axis, combined">Accuracy</span>
            <span class="col-[rms] text-right" title="RMS sample-to-sample (RMS-S2S) over the matched fixation's samples">Precision</span>
            <span class="col-[loss] text-right" title="Share of samples lost within the matched fixation">Loss</span>
            <span class="col-[dwell] text-right" title="Duration of the matched fixation">Dwell ms</span>
          </div>
          {#each surface.validation_targets as target (target.label)}
            {@const m = metricsByLabel.get(target.label) ?? null}
            {@const state = stateFor(m)}
            <div
              data-testid="vd-row" data-label={target.label} data-state={state}
              title={state === "pass"
                ? `Within the ${fmtDeg(accThresholdDeg)} threshold`
                : state === "warn"
                  ? `Above the ${fmtDeg(accThresholdDeg)} threshold`
                  : state === "neutral"
                    ? "No threshold to judge this accuracy against"
                    : state === "unreliable"
                      ? "Matched, but this episode's verdict makes the match unreliable"
                    : m?.matched_fixation
                      ? "Matched, but no accuracy could be computed"
                    : "No fixation was matched to this target"}
              class="row px-1.5 py-1 rounded-md text-[11px] font-mono tabular-nums"
            >
              <span class="col-[target] min-w-0 text-slate-700 truncate flex items-center gap-1.5">
                <svg class="w-1.5 h-1.5 shrink-0 {TONE.icon[TARGET_TONE[state]]}" data-tone={TARGET_TONE[state]} data-tone-role="icon" viewBox="0 0 8 8" aria-hidden="true"><circle cx="4" cy="4" r="4" fill="currentColor" /></svg>
                {target.label}
              </span>
              <span class="col-[acc] text-right text-slate-700">{fmtDeg(m?.acc_deg ?? null)}</span>
              <span class="col-[rms] text-right text-slate-500">{fmtDeg(m?.rms_deg ?? null)}</span>
              <span class="col-[loss] text-right text-slate-500">{fmtPct(m?.data_loss_pct ?? null)}</span>
              <span class="col-[dwell] text-right text-slate-500">{fmtMs(m?.fixation_duration_ms ?? null)}</span>
            </div>
          {/each}
        </div>
      </div>

      <div class="min-w-0 flex-[3_1_18rem]">
        {#if plotRefused}
          <p data-testid="vd-plot-none" data-tone="neutral" data-tone-role="text" class="text-[11px] {TONE.text.neutral}">
            Targets closer than 1 mm: no plot. The table has every number.
          </p>
        {:else}
          <div class="flex flex-wrap items-baseline justify-between gap-x-3 text-[10px] font-mono text-slate-500 mb-1">
            <span>spatial pattern (target → measured)</span>
            <span data-testid="vd-legend">{legend}</span>
          </div>
          <div class="flex flex-wrap gap-x-3 text-[10px] font-mono text-slate-500 mb-1">
            {#each keys as s (s)}
              <span data-testid="vd-key" data-state={s} class="inline-flex items-center gap-1">
                <svg class="w-2 h-2 shrink-0 {TONE.icon[TARGET_TONE[s]]}" data-tone={TARGET_TONE[s]} data-tone-role="icon" viewBox="0 0 8 8" aria-hidden="true">
                  {#if s === "fail"}
                    <path d="M 0 4 H 8 M 4 0 V 8" fill="none" stroke="currentColor" stroke-width="1.5" />
                  {:else}
                    <circle cx="4" cy="4" r="3" fill="currentColor" />
                  {/if}
                </svg>
                {KEY_WORD[s]}
              </span>
            {/each}
          </div>
          <div class="rounded-lg border border-slate-100 bg-slate-50/50 p-3">
            <svg
              data-testid="vd-plot"
              viewBox="{view.x} {view.y} {view.w} {view.h}"
              class="w-full h-auto block max-h-[40vh]"
              style="aspect-ratio: {view.w} / {view.h}"
            >
              <rect
                data-testid="vd-surface"
                x="0" y="0" width={W} height={H}
                class="text-slate-300" fill="none" stroke="currentColor" stroke-width="1"
                vector-effect="non-scaling-stroke"
              />
              <!-- Pass 1, every target: ring, crosshair, label; nothing covers a measured dot. -->
              {#each marks as mk (mk.target.label)}
                {#if hasThreshold}
                  <circle
                    data-testid="vd-ring" data-label={mk.target.label}
                    cx={mk.tx} cy={mk.ty} r={ringR}
                    class="text-slate-300" fill="none" stroke="currentColor" stroke-width="1" stroke-dasharray="2 2"
                    vector-effect="non-scaling-stroke"
                  />
                {/if}
                <path
                  data-testid="vd-marker" data-label={mk.target.label}
                  d="M {mk.tx - R} {mk.ty} H {mk.tx + R} M {mk.tx} {mk.ty - R} V {mk.ty + R}"
                  class={mk.state === "fail" ? TONE.icon.bad : "text-slate-500"}
                  data-tone={mk.state === "fail" ? "bad" : undefined}
                  data-tone-role={mk.state === "fail" ? "icon" : undefined}
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.5"
                  vector-effect="non-scaling-stroke"
                />
                <text
                  data-testid="vd-label" data-label={mk.target.label}
                  x={mk.tx} y={mk.ty - ringR - GAP}
                  class="text-slate-500" text-anchor="middle" font-family="monospace" fill="currentColor"
                  font-size={FS}
                >
                  {mk.target.label}
                </text>
                {#if !mk.end && mk.m?.matched_fixation && finite(mk.m.acc_deg)}
                  <!-- No direction (older or foreign artefact): the number beside the crosshair. -->
                  {@const t = bareText(mk)}
                  <text
                    data-testid="vd-acc-text" data-label={mk.target.label}
                    x={t.x} y={t.y}
                    text-anchor={t.anchor} font-family="monospace"
                    class={TONE.text[TARGET_TONE[mk.state]]} data-tone={TARGET_TONE[mk.state]} data-tone-role="text"
                    fill="currentColor" font-size={FS}
                  >
                    {fmtDeg(mk.m.acc_deg)}
                  </text>
                {/if}
              {/each}
              <!-- Pass 2: vectors, then off-scale numbers. -->
              {#each marks as mk (mk.target.label)}
                {#if mk.end}
                  <line
                    data-testid="vd-vector" data-label={mk.target.label}
                    x1={mk.tx} y1={mk.ty} x2={mk.end.x} y2={mk.end.y}
                    class={TONE.icon[TARGET_TONE[mk.state]]} data-tone={TARGET_TONE[mk.state]} data-tone-role="icon"
                    stroke="currentColor" stroke-width="1.5"
                    vector-effect="non-scaling-stroke"
                  />
                {/if}
              {/each}
              {#each marks as mk (mk.target.label)}
                {#if mk.end?.capped}
                  {@const t = cappedText({ ...mk, end: mk.end })}
                  <text
                    data-testid="vd-acc-text" data-label={mk.target.label}
                    x={t.x} y={t.y} text-anchor={t.anchor} dominant-baseline={t.baseline}
                    font-family="monospace" class={TONE.text[TARGET_TONE[mk.state]]} data-tone={TARGET_TONE[mk.state]} data-tone-role="text"
                    fill="currentColor" font-size={FS}
                  >
                    {fmtDeg(mk.m?.acc_deg)}
                  </text>
                {/if}
              {/each}
              <!-- Pass 3: measured dots above everything; a capped dot is hollow (off scale) and still takes the pointer. Its title names
               the target: on a tight layout the label is too small to read. -->
              {#each marks as mk (mk.target.label)}
                {#if mk.end}
                  <circle
                    data-testid="vd-dot" data-label={mk.target.label} data-state={mk.state}
                    data-capped={mk.end.capped ? "" : undefined}
                    cx={mk.end.x} cy={mk.end.y} r={DOT_R}
                    class={TONE.icon[TARGET_TONE[mk.state]]} data-tone={TARGET_TONE[mk.state]} data-tone-role="icon"
                    fill={mk.end.capped ? "none" : "currentColor"}
                    stroke={mk.end.capped ? "currentColor" : "none"}
                    stroke-width="1.5" pointer-events="all"
                    vector-effect="non-scaling-stroke"
                  ><title>{`${mk.target.label} ${fmtDeg(mk.m?.acc_deg)}`}</title></circle>
                {/if}
              {/each}
            </svg>
          </div>
        {/if}
      </div>
    </div>
  </div>
</Modal>
