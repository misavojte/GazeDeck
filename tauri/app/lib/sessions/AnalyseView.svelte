<script lang="ts">
  import { onMount, tick } from "svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { devices } from "$lib/devices/devices.svelte";
  import { sessions } from "$lib/sessions/sessions.svelte";
  import { analysis, type ExportTarget } from "$lib/sessions/analysis.svelte";
  import RecordingRow from "$lib/sessions/RecordingRow.svelte";
  import RecordingDetails from "$lib/sessions/RecordingDetails.svelte";
  import OrphanedRecordings from "$lib/sessions/OrphanedRecordings.svelte";
  import ThresholdsDialog from "$lib/sessions/ThresholdsDialog.svelte";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";
  import ExportResultCard from "$lib/sessions/ExportResultCard.svelte";
  import { SEGMENT, TONE } from "$lib/tone";

  // The Analyse view: one table of the active profile's recordings, then what to do with a selection. The app
  // computes fixations and latency on its own; this view only shows where each recording stands and exports.

  let listed = $derived(analysis.listed);
  let picked = $derived(analysis.selection.length);
  // Select all toggles every row the study keeps; a row the study excludes is its decision, never ticked by it.
  let allKept = $derived(analysis.kept.length > 0 && analysis.kept.every((s) => analysis.isSelected(s)));
  let somePicked = $derived(picked > 0 && !allKept);
  let thresholdsOpen = $state(false);
  let elsewhere = $derived(sessions.recordedSessions.length - listed.length - sessions.orphanedSessions.length);

  // The hint is the only place an R or Python user learns the bundle holds every gaze sample.
  const TARGETS: { id: ExportTarget; name: string; hint: string }[] = [
    { id: "gazeplotter", name: "GazePlotter", hint: "One study folder for GazePlotter: fixations, notes and every gaze sample as CSV, for R or Python" },
    { id: "gazemapper", name: "gazeMapper", hint: "One folder per recording: scene video, gaze and surfaces for gazeMapper" },
  ];

  onMount(() => {
    analysis.watch(true);
    return () => analysis.watch(false);
  });

  // The table changed (profile switch, new list): statuses follow.
  $effect(() => {
    void listed.map((s) => s.path).join("|");
    void analysis.refreshStatus();
  });

  // The pinned Export is clicked far above the result: bring the result in view, never a silent success off screen.
  let barH = $state(0);
  let cardEl = $state<HTMLElement>();
  // Each target's result watched on its own, unscoped by profile (a profile switch is no new result): a result for the target not shown scrolls nothing.
  let seenPlotter: unknown = analysis.cards.gazeplotter;
  let seenMapper: unknown = analysis.cards.gazemapper;
  $effect(() => {
    const p = analysis.cards.gazeplotter;
    const m = analysis.cards.gazemapper;
    const plotter = analysis.target === "gazeplotter";
    const fresh = plotter ? p !== seenPlotter : m !== seenMapper;
    // Both, the hidden one too: a later switch to it must not replay its result as new.
    seenPlotter = p;
    seenMapper = m;
    // A target switch alone scrolls nothing.
    if (!fresh) return;
    void tick().then(() => cardEl?.scrollIntoView({ block: "nearest" }));
  });

  let exporting = $derived(sessions.exportRun);
  const th = "text-[11px] font-medium uppercase tracking-wide text-slate-500";
</script>

<div class="min-h-full bg-slate-50" data-screen="analysis" data-recordings={sessions.recordedSessions.length}>
  <div class="max-w-5xl mx-auto px-8 py-6 space-y-4">
    <h1 class="sr-only">Analyse</h1>

    {#if listed.length === 0}
      <section class="bg-white rounded-xl border border-slate-200 px-8 py-14 text-center space-y-3" data-testid="study-empty">
        <h2 class="text-sm font-semibold text-slate-800">{devices.records ? `No recordings in ${profiles.activeProfile?.name} yet` : `${profiles.activeProfile?.name} broadcasts gaze and saves nothing`}</h2>
        {#if elsewhere > 0}
          <p class="text-xs text-slate-500">
            {elsewhere === 1 ? "1 recording belongs to another profile." : `${elsewhere} recordings belong to other profiles.`}
          </p>
        {/if}
      </section>
    {:else}
      {#if analysis.setAsideSentence}
        <p role="status" data-testid="rules-set-aside" class="text-xs text-slate-600">{analysis.setAsideSentence}</p>
      {/if}
      <section class="bg-white rounded-xl border border-slate-200 overflow-hidden" style="--bar-h: {barH}px" data-step="recordings">
        <div
          role="table"
          aria-label="Recordings of {profiles.activeProfile?.name}"
          class="row-list [&_:is(input,button,a,[tabindex])]:scroll-mb-[calc(var(--bar-h)+0.5rem)] divide-y divide-slate-100 grid-cols-[[detail]_3rem_[pick]_1.5rem_[name]_minmax(0,12rem)_[date]_8rem_[dur]_6.5rem_[dev]_4.75rem_[quality]_7.25rem_[fix]_6.25rem_[rest]_minmax(0,1fr)] gap-x-3"
          data-session-list
        >
          <div class="row px-5 py-2.5 bg-slate-50/60" role="row">
            <div role="columnheader" class="col-[detail] sr-only">Details</div>
            <div role="columnheader" class="col-[pick]">
              <input
                type="checkbox"
                checked={allKept}
                indeterminate={somePicked}
                onchange={(e) => {
                  analysis.setAllSelected(!allKept);
                  // The click already flipped the box; Svelte skips a write equal to its last, so the box would keep the browser's state.
                  e.currentTarget.checked = allKept;
                  e.currentTarget.indeterminate = somePicked;
                }}
                disabled={analysis.kept.length === 0}
                aria-label="Select all recordings"
                class="w-4 h-4 accent-slate-700"
                data-include-all
              />
            </div>
            <div role="columnheader" class="col-[name] {th}">Participant</div>
            <div role="columnheader" class="col-[date] {th}">Date</div>
            <div role="columnheader" class="col-[dur] {th} text-right">Duration</div>
            <div role="columnheader" class="col-[dev] {th} text-right">Devices</div>
            <div role="columnheader" class="col-[quality] {th} text-right">Quality</div>
            <div role="columnheader" class="col-[fix] {th} text-right">Fixations</div>
          </div>
          {#each listed as s (s.dir_name)}
            <RecordingRow {s} />
          {/each}
        </div>
      </section>

      <div class="sticky bottom-0 z-10 bg-slate-50 py-3 flex flex-wrap items-center gap-3" bind:clientHeight={barH} data-toolbar>
        <div role="group" aria-label="Export for" aria-describedby="export-target-hint" class={SEGMENT.track} data-segmented>
          {#each TARGETS as t (t.id)}
            {@const on = analysis.target === t.id}
            <button
              type="button"
              onclick={() => (analysis.target = t.id)}
              aria-pressed={on}
              class="{SEGMENT.item} {on ? SEGMENT.on : SEGMENT.off}"
              data-export={t.id}
            >{t.name}</button>
          {/each}
        </div>
        <!-- Divider: a blocked Export shares the track's grey fill and height; without it, it reads as a third segment. -->
        <span aria-hidden="true" class="w-px self-stretch bg-slate-300" data-toolbar-divider></span>
        <BlockedButton
          onclick={() => analysis.runExport()}
          reason={analysis.exportBlock}
          waiting={exporting != null}
          reasonClass="flex-1 basis-0 min-w-48 truncate text-[11px] text-slate-600"
          reasonTruncates
          class="px-4 py-1.5 rounded-lg bg-brand hover:bg-brand-dark text-white text-xs font-semibold shadow-xs transition-colors"
          data-export-button={analysis.target}
        >
          {exporting ? `Exporting ${exporting.done} / ${exporting.total}` : `Export (${analysis.delivering.length})`}
        </BlockedButton>
        <button
          type="button"
          onclick={() => (thresholdsOpen = true)}
          class="ml-auto px-3 py-1.5 rounded-lg border border-slate-300 bg-white hover:bg-slate-50 text-slate-700 text-xs font-medium transition-colors"
          data-action="thresholds"
        >Thresholds</button>
        {#if analysis.leftOutLine}
          <!-- In the sticky bar: on a long table the rows it names are off screen. -->
          <p class="basis-full text-[11px] {TONE.text.warn}" data-tone="warn" data-tone-role="text" data-testid="export-left-out">{analysis.leftOutLine}</p>
        {/if}
      </div>
      <!-- Visible text, not a hover title, so keyboard and touch users read it; outside the sticky bar so the bar stays short. -->
      <p id="export-target-hint" class="text-xs text-slate-600">{TARGETS.find((t) => t.id === analysis.target)?.hint}</p>

      <!-- Keyed: a target switch mounts the other card's region already filled, so it is not announced as news. -->
      {#key `${analysis.target}:${profiles.activeProfile?.id}`}
        <ExportResultCard card={analysis.card(analysis.target)} testid="{analysis.target}-result" bind:el={cardEl} openDir={(dir) => analysis.openExportFolder(dir)} />
      {/key}
    {/if}

    <OrphanedRecordings />
  </div>
</div>

{#if thresholdsOpen}
  <ThresholdsDialog close={() => (thresholdsOpen = false)} />
{/if}

<RecordingDetails />
