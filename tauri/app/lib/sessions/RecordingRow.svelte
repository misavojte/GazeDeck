<script lang="ts">
  import { tick } from "svelte";
  import { analysis } from "$lib/sessions/analysis.svelte";
  import { sessions } from "$lib/sessions/sessions.svelte";
  import { details } from "$lib/sessions/recording-details.svelte";
  import QualityBadge from "$lib/sessions/QualityBadge.svelte";
  import QualityReasons from "$lib/sessions/QualityReasons.svelte";
  import { validationTitle } from "$lib/validation/validation-summary";
  import { fmtInside, outdatedPhrase } from "$lib/format";
  import { batteryLines } from "$lib/sessions/battery";
  import { TONE } from "$lib/tone";
  import type { RecordedSessionInfo } from "$lib/types";

  // One recording of the Analyse table: fixed tracks (`AnalyseView`), one word of quality, the fixations cell,
  // and a disclosure: quality reasons, fixed slots (fixations, validation, latency, folder), battery lines. Owns only whether its detail is open.
  let { s }: { s: RecordedSessionInfo } = $props();

  let open = $state(false);
  const id = $props.id();
  // The app's verdict as given (`offline::recording_quality`); the GUI words nothing of its own.
  let st = $derived(analysis.status[s.path]);
  let q = $derived(s.quality);
  let fix = $derived(analysis.fixState(s));
  let left = $derived(analysis.leftOut(s));
  let excluded = $derived(analysis.isExcluded(s));
  let who = $derived(`${s.name}, ${s.started_label}`);
  let dl = $derived(st?.delivery);
  let vs = $derived(s.validation);
  let vt = $derived(vs ? validationTitle(vs) : null);
  let battery = $derived(batteryLines(s));

  // The sticky toolbar covers the table's bottom edge: the detail's own scroll-margin clears it (`--bar-h` set by Analyse, else 0).
  async function toggle() {
    open = !open;
    if (!open) return;
    await tick();
    document.getElementById(`${id}-detail`)?.scrollIntoView({ block: "nearest" });
  }

  function duration(sec: number): string {
    const m = Math.floor(sec / 60);
    const h = Math.floor(m / 60);
    if (h > 0) return `${h} h ${String(m % 60).padStart(2, "0")} min`;
    if (m > 0) return `${m} min ${String(Math.round(sec % 60)).padStart(2, "0")} s`;
    return `${Math.round(sec)} s`;
  }
</script>

<div class="row px-5 py-1.5" role="row" data-session-row>
  <div role="cell" class="col-[detail]">
    <button
      type="button"
      onclick={toggle}
      aria-expanded={open}
      aria-controls="{id}-detail"
      aria-label="Details of {who}"
      class="w-6 h-6 inline-flex items-center justify-center rounded-lg text-slate-500 hover:text-slate-800 hover:bg-slate-100 transition-colors"
      data-disclosure
    >
      <svg class="w-3.5 h-3.5 transition-transform {open ? 'rotate-90' : ''}" fill="none" stroke="currentColor" stroke-width="2.5" viewBox="0 0 24 24" aria-hidden="true">
        <path stroke-linecap="round" stroke-linejoin="round" d="M9 5l7 7-7 7" />
      </svg>
    </button>
  </div>
  <!-- Any row ticks: the export names what it leaves out. The title forecasts the cause, also while unticked, so the operator sees what attrition an untick turns into a study exclusion. -->
  <div role="cell" class="col-[pick]" title={left ? `${excluded ? "Left out of this study; not" : "Not"} in this export: ${left.cause}` : undefined}>
    <input
      type="checkbox"
      checked={analysis.isSelected(s)}
      onchange={(e) => analysis.setSelected(s, e.currentTarget.checked)}
      aria-label="Select {who}"
      class="w-4 h-4 accent-slate-700"
      data-include
    />
  </div>
  <div role="cell" class="col-[name] min-w-0 text-sm font-medium font-mono text-slate-800 truncate" title="{s.name} · folder {s.dir_name}" data-session-name>{s.name}</div>
  <div role="cell" class="col-[date] text-xs text-slate-600 tabular-nums whitespace-nowrap" data-date>{s.started_label}</div>
  <div role="cell" class="col-[dur] text-xs tabular-nums text-right whitespace-nowrap {s.duration_s == null ? 'text-slate-500' : 'text-slate-600'}" title={s.duration_s != null ? undefined : s.closed ? "Duration unknown: the footer has no stop time." : "Duration unknown: the recording has not closed (still recording, or stopped by a crash)."} data-duration>
    {#if s.duration_s == null}<span aria-hidden="true">&ndash;</span><span class="sr-only">unknown</span>{:else}{duration(s.duration_s)}{/if}
  </div>
  <div role="cell" class="col-[dev] text-xs text-slate-600 tabular-nums text-right" data-devices>{s.device_count}</div>
  <!-- Right edge: the badge sits next to the count it qualifies, the track's slack parts it from the device count. -->
  <!-- Flex: an inline-block badge sits on the strut baseline, below the row's text line. -->
  <div role="cell" class="col-[quality] flex items-center justify-end">
    {#if q}
      <QualityBadge word={q.word} />
    {/if}
  </div>
  <div role="cell" class="col-[fix] min-w-0 text-xs text-right whitespace-nowrap" data-fixations={fix.kind}>
    {#if fix.kind === "count"}
      <span class="font-mono tabular-nums text-slate-700" title="{fix.n} fixations in the whole session.">{fix.n.toLocaleString()}</span>
    {:else if fix.kind === "computing"}
      <span class="text-slate-700" title="Computing fixations and latency.">Computing</span>
    {:else if fix.kind === "waiting"}
      <!-- One word: the blocking folder is the toolbar's, said once, not repeated in a number track. -->
      <span class="text-slate-500" title={fix.behind ? `Waiting for the recording or copy in progress to finish: ${fix.behind}` : "Analysed after the recording in progress."}>Waiting</span>
    {:else if fix.kind === "failed"}
      <span class="{TONE.text.bad} font-medium" title={fix.reason} data-tone="bad" data-tone-role="text">Failed</span>
    {:else if fix.kind === "outdated"}
      <!-- Digits mono, word in the text face: the whole phrase in mono overflows the track at 5 digits. -->
      <span class="text-slate-500" title={fix.reason}><span class="font-mono tabular-nums">{fix.n.toLocaleString()}</span> outdated</span>
    {:else if fix.kind === "other-format"}
      <span class="text-slate-500" title={fix.reason}>Other format</span>
    {:else}
      <span class="text-slate-500" title={fix.reason}>Not analysed</span>
    {/if}
  </div>
  {#if open}
    <div id="{id}-detail" role="cell" class="col-[name/-1] grid-cols-subgrid [&>*]:col-span-full scroll-mb-[calc(var(--bar-h,0px)+0.5rem)] pt-2 pb-1 grid gap-y-1 text-xs text-slate-600" data-row-detail>
      {#if q}
        <!-- Own line: the cause of the row's word, before the facts. -->
        <QualityReasons {q} class="text-slate-700" />
      {:else}
        <!-- Not judged (another format, or no journal): its facts still said, as the CLI's problems, without a word. -->
        {#each s.problems as p (p)}
          <p class="text-slate-700" data-row-problem>{p}</p>
        {/each}
      {/if}
      {#if "reason" in fix && !q?.reasons.includes(fix.reason)}
        <!-- The cell's word without hover; a refusal already among the quality reasons is not said twice. -->
        <p class="text-slate-700" data-fixations-reason>{fix.kind === "failed" ? `Analysis failed: ${fix.reason}` : fix.reason}</p>
      {/if}
      <!-- Facts on the table's tracks, each under its column; no own gap (it would shift every slot off its header). items-start: a wrapped sentence keeps the other facts on its first line. -->
      <div class="grid grid-cols-subgrid items-start justify-items-start" data-detail-facts data-row-group="detail-facts">
        {#if fix.kind === "count" && st?.fixations}
          {@const said = `${fix.n.toLocaleString()} fixations, ${fmtInside(st.fixations.n_fixations_inside, true)}`}
          <span class="col-[name/dur] justify-self-stretch min-w-0 break-words" data-detail="fixations">{said}</span>
        {:else if fix.kind === "outdated"}
          <!-- The row cell's count, muted: the reason line above says why. -->
          <span class="col-[name/dur] text-slate-500" data-detail="fixations">{fix.n.toLocaleString()} fixations, outdated</span>
        {:else}
          <!-- One element: the screen-reader text never takes a track of its own. -->
          <span class="col-[name/dur] text-slate-500" data-detail="fixations"><span aria-hidden="true">&ndash;</span><span class="sr-only">no fixation count</span></span>
        {/if}
        {#if vs && vt && vs.episode_count > 0}
          <!-- No verdict badge: the quality reason above names the newest verdict once. -->
          <button type="button" onclick={() => details.openValidation(s)} title={vt} class="col-[dur/quality] underline decoration-slate-300 hover:decoration-slate-600" data-detail="validation">{vs.episode_count} validation{vs.episode_count === 1 ? "" : "s"}</button>
        {:else}
          <!-- The unreadable files are the quality reasons' to say. -->
          <span class="col-[dur/quality] text-slate-500" title={vt ?? undefined} data-detail-missing="validation">No validation</span>
        {/if}
        {#if dl}
          <button
            type="button"
            onclick={() => details.openLatency(s)}
            title="{dl.n_echoes.toLocaleString()} consumer echoes over {dl.n_devices} device{dl.n_devices === 1 ? '' : 's'}{dl.current ? '' : `; ${outdatedPhrase(dl.outdated_causes, 'latency')}`}."
            class="col-[quality] underline decoration-slate-300 hover:decoration-slate-600"
            data-detail="latency"
          >Latency</button>
        {:else}
          <span class="col-[quality] text-slate-500" data-detail-missing="latency">No latency yet</span>
        {/if}
        <button type="button" onclick={() => sessions.openFolder(s.path)} class="col-[fix/-1] underline decoration-slate-300 hover:decoration-slate-600" data-detail="folder">Open folder</button>
      </div>
      {#if battery.length}
        <!-- Own lines: a device sentence is wider than any slot. -->
        <div class="flex flex-col items-start gap-y-1">
          {#each battery as line, i (i)}
            <span data-detail="battery">{line}</span>
          {/each}
        </div>
      {/if}
    </div>
  {/if}
</div>
