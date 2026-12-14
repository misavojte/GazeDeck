<script lang="ts">
  // The latency chip's detail: percentiles from `delivery.report.json`, read straight through (nothing recomputed here).
  // Per device two stacked bars of means, gaze (transit | B) and pose (transit | queue | decode | mailbox | detect |
  // handoff), one legend, then the mean/p50/p95/p99 table; per consumer the round trip and, where it echoed its clock,
  // the one-way legs and its processing time.
  //
  // Means because only means stack (the p50 of a sum is not the sum of p50s). The table carries the mean beside the
  // percentiles, so each band reads back as a number; the pose bar sums "pose · transit" and "pose · host total".
  // Names and colours from `chart-series.ts`, shared with the live strip.
  import type { ConsumerDeliveryDetail, DeliveryDetail, DeviceDeliveryDetail, PercentilesDto } from "$lib/types";
  import { onMount } from "svelte";
  import * as api from "$lib/api";
  import { fmtMs } from "$lib/format";
  import { SEGMENTS, GAZE_PATH, POSE_PATH, type Series, type SegmentId } from "$lib/devices/chart-series";
  import { TONE } from "$lib/tone";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";
  import ReportProvenance from "$lib/sessions/ReportProvenance.svelte";
  import Notice from "$lib/ui/Notice.svelte";

  let {
    path,
    label,
    outdated = null,
    close,
  }: {
    path: string;
    label: string;
    /** Why the report no longer stands ("GazeDeck's latency rules changed", `outdatedPhrase`); null when current. The chip says "outdated", so must its numbers. */
    outdated?: string | null;
    close: () => void;
  } = $props();

  /** `undefined` while loading, `null` when nothing has been computed yet. */
  let detail = $state<DeliveryDetail | null | undefined>(undefined);
  let error = $state<string | null>(null);

  onMount(async () => {
    try {
      detail = await api.getSessionDeliveryDetail(path);
    } catch (e) {
      error = String(e);
      detail = null;
    }
  });

  type Row = { name: string; hint: string; p: PercentilesDto };
  type Band = { id: SegmentId; seg: Series; ms: number };

  function deviceRows(d: DeviceDeliveryDetail): Row[] {
    const rows: Row[] = [];
    if (d.a_ms) rows.push({ name: "A · glasses → GazeDeck", hint: "glasses + phone compute + network", p: d.a_ms });
    if (d.b_ms) rows.push({ name: "B · GazeDeck only", hint: "ingress → emission inside GazeDeck", p: d.b_ms });
    const pose = d.pose;
    if (pose && pose.rows_with_latency > 0) {
      const seg = (id: SegmentId, p: PercentilesDto | null) => {
        if (p) rows.push({ name: `pose · ${SEGMENTS[id].label}`, hint: SEGMENTS[id].hint, p });
      };
      seg("transit", pose.a_ms);
      seg("queue", pose.queue_ms);
      seg("decode", pose.decode_ms);
      seg("mailbox", pose.mailbox_ms);
      seg("detect", pose.detect_ms);
      seg("handoff", pose.handoff_ms);
      if (pose.total_ms)
        rows.push({
          name: "pose · host total",
          hint: "host arrival → received by the live flow: queue + decode + mailbox + detect + handoff; transit is not in it",
          p: pose.total_ms,
        });
    }
    return rows;
  }

  /** Bands in path order. Empty when nothing was measured or a measured stage has no mean (older report): a missing band would draw a short total. */
  function bands(parts: [SegmentId, PercentilesDto | null][]): Band[] {
    const present = parts.filter(([, p]) => p !== null) as [SegmentId, PercentilesDto][];
    if (present.some(([, p]) => p.mean === null)) return [];
    return present.map(([id, p]) => ({ id, seg: SEGMENTS[id], ms: p.mean! }));
  }

  const gazeBands = (d: DeviceDeliveryDetail) =>
    bands([
      ["transit", d.a_ms],
      ["gazeB", d.b_ms],
    ]);

  function poseBands(d: DeviceDeliveryDetail): Band[] {
    const p = d.pose;
    if (!p || p.rows_with_latency === 0) return [];
    return bands([
      ["transit", p.a_ms],
      ["queue", p.queue_ms],
      ["decode", p.decode_ms],
      ["mailbox", p.mailbox_ms],
      ["detect", p.detect_ms],
      ["handoff", p.handoff_ms],
    ]);
  }

  /** One legend under both bars: every drawn stage once, in path order. */
  function legend(gaze: Band[], pose: Band[]): Series[] {
    const drawn = new Set([...gaze, ...pose].map((b) => b.id));
    const order: SegmentId[] = [...GAZE_PATH, ...POSE_PATH.filter((id) => !GAZE_PATH.includes(id))];
    return order.filter((id) => drawn.has(id)).map((id) => SEGMENTS[id]);
  }

  const total = (b: Band[]) => b.reduce((a, x) => a + x.ms, 0);

  function consumerRows(c: ConsumerDeliveryDetail): Row[] {
    const rows: Row[] = [];
    if (c.c_rt_ms) rows.push({ name: "round trip", hint: "emission → echo arrival, host clock both ends", p: c.c_rt_ms });
    if (c.c_fwd_ms) rows.push({ name: "→ consumer", hint: "one-way, GazeDeck → consumer", p: c.c_fwd_ms });
    if (c.c_back_ms) rows.push({ name: "→ GazeDeck", hint: "one-way return leg, consumer → GazeDeck", p: c.c_back_ms });
    if (c.d1_ms) rows.push({ name: "consumer processing", hint: "consumer's own receive → done", p: c.d1_ms });
    if (c.ping_rtt_ms) rows.push({ name: "ping", hint: "WebSocket ping/pong round trip", p: c.ping_rtt_ms });
    return rows;
  }

  let deviceSections = $derived(
    (detail?.devices ?? [])
      .map((d) => {
        const gaze = gazeBands(d);
        const pose = poseBands(d);
        return { d, rows: deviceRows(d), gaze, pose, legend: legend(gaze, pose) };
      })
      .filter((s) => s.rows.length > 0),
  );
  /** One scale for every bar, so "the pose path is slower" reads as a length. */
  let barScale = $derived(
    Math.max(1, ...deviceSections.flatMap((s) => [total(s.gaze), total(s.pose)])),
  );
  let consumerSections = $derived(
    (detail?.consumers ?? []).map((c) => ({ c, rows: consumerRows(c) })).filter((s) => s.rows.length > 0),
  );
  let hasData = $derived(deviceSections.length > 0 || consumerSections.length > 0);

  // Every table as tab-separated text (pastes as columns): full precision, ms, an absent mean = empty cell. Store-free: a failure shows in the button.
  let copyState = $state<"idle" | "copied" | "failed">("idle");
  async function copyTables() {
    const line = (who: string, r: Row) =>
      [who, r.name, r.p.n, r.p.mean ?? "", r.p.p50, r.p.p95, r.p.p99, r.p.min, r.p.max].join("\t");
    const lines = [
      ["source", "segment", "n", "mean_ms", "p50_ms", "p95_ms", "p99_ms", "min_ms", "max_ms"].join("\t"),
      ...deviceSections.flatMap(({ d, rows }) => rows.map((r) => line(d.label, r))),
      ...consumerSections.flatMap(({ c, rows }) => rows.map((r) => line(c.peer, r))),
    ];
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      copyState = "copied";
    } catch {
      copyState = "failed";
    }
    setTimeout(() => (copyState = "idle"), 1500);
  }

  const COLS = "grid grid-cols-[1fr_44px_44px_44px_44px] gap-1";
</script>

{#snippet statTable(name: string, rows: Row[])}
  <div role="table" aria-label="{name}, milliseconds">
    <div role="row" class="{COLS} text-[9px] uppercase tracking-wide text-slate-500 font-semibold pb-1 border-b border-slate-200">
      <span role="columnheader">segment (ms)</span>
      <span role="columnheader" class="text-right">mean</span>
      <span role="columnheader" class="text-right">p50</span>
      <span role="columnheader" class="text-right">p95</span>
      <span role="columnheader" class="text-right">p99</span>
    </div>
    {#each rows as row (row.name)}
      <div
        role="row"
        class="{COLS} items-baseline text-[11px] font-mono py-1 border-b border-slate-50 last:border-0"
        title="{row.hint} · n={row.p.n} · {fmtMs(row.p.min)} to {fmtMs(row.p.max)} ms"
      >
        <span role="rowheader" class="text-slate-700 truncate">{row.name}</span>
        <span role="cell" class="text-right text-slate-600">{fmtMs(row.p.mean)}</span>
        <span role="cell" class="text-right text-slate-800 font-medium">{fmtMs(row.p.p50)}</span>
        <span role="cell" class="text-right text-slate-600">{fmtMs(row.p.p95)}</span>
        <span role="cell" class="text-right text-slate-500">{fmtMs(row.p.p99)}</span>
      </div>
    {/each}
  </div>
{/snippet}

{#snippet meanBar(name: string, bars: Band[])}
  {@const sum = total(bars)}
  <div class="flex items-center gap-2 mb-1">
    <span class="text-[10px] font-mono text-slate-600 w-9 shrink-0">{name}</span>
    <!-- A 2px surface gap, not a border, separates bands so a thin segment still reads as a block. -->
    <div
      class="flex-1 flex h-3 rounded-sm overflow-hidden gap-[2px]"
      role="img"
      aria-label="{name}, mean by stage: {bars.map((b) => `${b.seg.label} ${fmtMs(b.ms)} ms`).join(', ')}"
    >
      {#each bars as b (b.id)}
        <div
          data-band={b.seg.label}
          style="width:{(100 * b.ms) / barScale}%;background:{b.seg.ink}"
          title="{b.seg.label}: {fmtMs(b.ms)} ms mean"
        ></div>
      {/each}
      <div style="width:{(100 * (barScale - sum)) / barScale}%"></div>
    </div>
    <span class="text-[11px] font-mono text-slate-700 tabular-nums w-14 text-right shrink-0" data-bar-total={name}>
      {fmtMs(sum)} ms
    </span>
  </div>
{/snippet}

<Modal {close} ariaLabel="Delivery latency" dialogClass="w-[min(28rem,calc(100vw-2rem))]">
  <ModalHeader title="Delivery latency" subtitle={label} {close} />

  <div class="p-5 max-h-[75vh] overflow-y-auto space-y-4">
    {#if detail === undefined}
      <p class="text-xs text-slate-500 text-center py-10">Loading…</p>
    {:else if error}
      <p class="text-xs {TONE.text.bad} text-center py-10" data-tone="bad" data-tone-role="text">{error}</p>
    {:else if detail === null}
      <p class="text-xs text-slate-500 text-center py-10">No delivery data yet.</p>
    {/if}
    {#if detail && outdated}
      <Notice tone="warn" data-delivery-outdated>
        <p class="text-[11px]">
          Outdated: {outdated}. They update when no session runs.
        </p>
      </Notice>
    {/if}
    {#if !detail}
      <!-- Loading, failed or nothing yet: said above. -->
    {:else if !hasData}
      <!-- Computed, but nothing in it: recomputing will not change that. -->
      <p class="text-xs text-slate-500 text-center py-10 leading-relaxed">
        Computed, but this recording holds nothing to measure latency from.
      </p>
    {:else}
      <div class="flex justify-end -mb-2">
        <button
          onclick={copyTables}
          title="Copy every table below, tab-separated, for a spreadsheet"
          class="px-2 py-0.5 rounded border border-slate-300 hover:bg-slate-100 text-slate-700 text-[10px] font-medium transition-colors"
        >
          {copyState === "copied" ? "Copied" : copyState === "failed" ? "Copy failed" : "Copy tables"}
        </button>
      </div>
      {#each deviceSections as { d, rows, gaze, pose, legend: keys } (d.label)}
        <section>
          <div class="flex items-center gap-1.5 mb-1">
            <h3 class="text-[10px] uppercase tracking-wider text-slate-700 font-semibold truncate">{d.label}</h3>
            {#if d.a_ms && d.offset_source === "two_way_probe"}
              <span class="text-[9px] {TONE.text.ok} font-medium" data-tone="ok" data-tone-role="text" title="A rests on the device's clock read two-way (Neon Time Echo, G3 system.time): error under ~2 ms">two-way probe</span>
            {:else if d.a_ms && d.offset_source === "sender_reports"}
              <span class="text-[9px] {TONE.text.warn} font-medium" data-tone="warn" data-tone-role="text" title="no two-way clock probe recorded: the device↔host offset is a one-way lower bound from Sender Report arrivals, so A is underestimated by the reports' transit delay">Sender Reports · A low</span>
            {/if}
          </div>
          <!-- Stacked means on one scale: which path is slower and which stage owns it, before any number. -->
          {#if gaze.length > 0 || pose.length > 0}
            <p class="text-[9px] uppercase tracking-wide text-slate-500 font-semibold mb-1">Mean by stage (ms)</p>
            <div>
              {#if gaze.length > 0}{@render meanBar("gaze", gaze)}{/if}
              {#if pose.length > 0}{@render meanBar("pose", pose)}{/if}
            </div>
            <ul class="flex flex-wrap gap-x-2.5 text-[9px] font-mono text-slate-600 mb-1.5" aria-label="Stages">
              {#each keys as s (s.label)}
                <li title={s.hint}><i class="inline-block w-2 h-2 rounded-sm align-middle mr-1" style="background:{s.ink}"></i>{s.label}</li>
              {/each}
            </ul>
          {:else if rows.some((r) => r.p.mean === null)}
            <p class="text-[10px] text-slate-500 mb-1.5">
              No bars: this report was written by an older GazeDeck and holds no means.
            </p>
          {/if}
          {#if d.pose && d.pose.rows > 0 && d.pose.rows_with_latency === 0}
            <p class="text-[10px] text-slate-500 mb-1.5">
              No pose latency recorded.
            </p>
          {/if}
          {@render statTable(d.label, rows)}
        </section>
      {/each}

      {#each consumerSections as { c, rows } (c.peer)}
        <section>
          <div class="flex items-center gap-1.5 mb-1">
            <h3 class="text-[10px] uppercase tracking-wider text-slate-700 font-semibold truncate">{c.peer}</h3>
            {#if c.same_clock === true}
              <span class="text-[9px] {TONE.text.ok} font-medium" data-tone="ok" data-tone-role="text">host clock</span>
            {:else if c.same_clock === false}
              <span class="text-[9px] {TONE.text.warn} font-medium" data-tone="warn" data-tone-role="text" title="one-way legs rest on the symmetric-floor assumption">own clock</span>
            {/if}
          </div>
          {@render statTable(c.peer, rows)}
        </section>
      {/each}

    {/if}

    <!-- After the sections (or alone): the flags say why a segment is missing. -->
    {#if detail && detail.flags.length > 0}
      <Notice tone="warn">
        <div class="text-[11px] space-y-1">
          {#each detail.flags as flag (flag)}
            <p>{flag}</p>
          {/each}
        </div>
      </Notice>
    {/if}
    {#if detail}
      <ReportProvenance
        generatedAt={detail.generated_at}
        version={detail.gazedeck_version}
        commit={detail.build_commit}
        revision={detail.analysis_revision}
      />
    {/if}
  </div>
</Modal>
