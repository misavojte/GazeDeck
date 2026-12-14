<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { recorder } from "$lib/recorder/recorder.svelte";
  import { shell } from "$lib/shell/shell.svelte";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import { validation } from "$lib/validation/validation.svelte";
  import { attentionLine, detailId, freeDiskText, levelTone, passLine, preflightChecks } from "$lib/recorder/preflight";
  import { TONE } from "$lib/tone";
  import { PROFILE_SWITCHING_REASON } from "$lib/sessions/sessions.svelte";

  import { fade } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import DeviceList from "$lib/devices/DeviceList.svelte";
  import LiveCanvas from "$lib/devices/LiveCanvas.svelte";
  import NoProfileState from "$lib/profiles/NoProfileState.svelte";
  import PinnedActions from "$lib/recorder/PinnedActions.svelte";
  import SessionControls from "$lib/recorder/SessionControls.svelte";
  import SessionLoading from "$lib/recorder/SessionLoading.svelte";
  import SessionSummary from "$lib/recorder/SessionSummary.svelte";
  import OrphanedRecordings from "$lib/sessions/OrphanedRecordings.svelte";
  import AnalyseView from "$lib/sessions/AnalyseView.svelte";
  import TelemetryStrip from "$lib/devices/TelemetryStrip.svelte";
  import Notice from "$lib/ui/Notice.svelte";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";
  import SectionLabel from "$lib/ui/SectionLabel.svelte";

  // Run shell. The manager and editor modals are mounted at the layout level.

  // The app decides every check (`check_start`); asked again on any change of what the screen shows.
  $effect(() => recorder.refreshReadiness());
  let checks = $derived(preflightChecks(recorder.readiness));
  // Only problems are tiles; a pass is one fact, not a panel.
  let problems = $derived(checks.filter((c) => c.level !== "ok"));
  let passes = $derived(passLine(checks));
  // A switch pending: Start would record under the profile being replaced.
  let attention = $derived(attentionLine(checks));
  let blocked = $derived(profiles.switching ? PROFILE_SWITCHING_REASON : attention?.level === "block" ? attention.text : null);
  // Warns never block, so Enter in the name field starts past them: named under Start, which stays in view.
  let warnLine = $derived(blocked === null && !validation.sessionBusy && attention?.level === "warn" ? attention.text : null);
  let ws = $derived(`ws://${devices.broadcaster.host}:${devices.broadcaster.port}`);
  let wsCopied = $state(false);
  async function copyWs() {
    try {
      await navigator.clipboard.writeText(ws);
      wsCopied = true;
      setTimeout(() => (wsCopied = false), 1500);
    } catch (e) {
      toasts.pushToast("error", `Could not copy the address: ${e}`);
    }
  }
  // Open pre-flight details by check key. A key whose check lost its detail is dropped, so a later failure opens
  // closed (its tile stays short enough to clear the pinned fade).
  let open = $state<string[]>([]);
  function toggleDetail(key: string) {
    open = open.includes(key) ? open.filter((k) => k !== key) : [...open, key];
  }
  $effect(() => {
    const live = new Set(checks.filter((c) => c.detail !== undefined).map((c) => c.key as string));
    const kept = open.filter((k) => live.has(k));
    if (kept.length !== open.length) open = kept;
  });
  // No reply yet: Start reads checking (blocked, no reason).
  let canStart = $derived(!!profiles.activeProfile && recorder.readiness !== null && blocked === null);


  // Start promises "↲ Enter", which works only from the name field: focus it on open (caret at the end), never under an open dialog.
  // Broadcast-only has no name field: Start itself takes focus, so Enter still starts.
  // Attach once on mount: an attachment that re-arms on a readiness reply would pull focus back to Start.
  function focusOnOpen(node: HTMLElement) {
    if (document.querySelector('dialog[open]')) return;
    if (node instanceof HTMLInputElement) {
      if (node.disabled) return;
      node.focus();
      node.setSelectionRange(node.value.length, node.value.length);
    } else node.focus({ focusVisible: true } as FocusOptions);
  }

  // Tick, triangle, crossed circle: the level reads without colour.
  const ICON = {
    ok: "M5 13l4 4L19 7",
    warn: "M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z",
    block: "M10 14l2-2m0 0l2-2m-2 2l-2-2m2 2l2 2m7-2a9 9 0 11-18 0 9 9 0 0118 0z",
  };
</script>

<div class="relative h-full w-full overflow-hidden">
  {#key shell.screen}
    <div
      in:fade={{ duration: 200, delay: 50, easing: cubicOut }}
      out:fade={{ duration: 150, easing: cubicOut }}
      class="absolute inset-0 w-full h-full overflow-y-auto"
    >
        {#if shell.screen === "analysis"}
  <AnalyseView />
{:else if recorder.runScreen === "saved"}
  <SessionSummary />
{:else if !profiles.activeProfile}
  <NoProfileState />
  <div class="max-w-3xl mx-auto px-6 pb-6"><OrphanedRecordings /></div>
{:else if recorder.runScreen === "ready"}
  <!-- The card is at most the window's height: its content scrolls, Start stays. Anchored to the top: a check
       changing height moves only what sits below it. -->
    <PinnedActions
      frame="h-full flex justify-center items-start p-6 bg-slate-50/60"
      label="Session setup"
      class="w-full max-h-full max-w-xl bg-white border border-slate-200/80 shadow-xl shadow-slate-200/40 rounded-2xl"
      body="px-8 pt-6 pb-4 space-y-6"
      footer="px-8 pt-4 pb-6 space-y-3"
    >

      <!-- Screen readers only: the header's Record segment and Start say it visibly; the room goes to the checks. -->
      <h1 class="sr-only">Start a New Session</h1>

      <DeviceList />

      {#if devices.records}
      <div class="space-y-1.5">
        <SectionLabel as="label" for="session-id-input" class="block">Session Name / ID</SectionLabel>
        <input
          id="session-id-input"
          type="text"
          bind:value={recorder.sessionLabel}
          oninput={() => recorder.labelTyped()}
          {@attach focusOnOpen}
          placeholder="e.g. S01"
          aria-describedby="session-id-hint"
          disabled={devices.evidence.active}
          onkeydown={(e) => {
            // Not on the shown reply: the start asks about the name as typed now (`startSession`).
            if (e.key === "Enter" && recorder.readiness !== null && !validation.sessionBusy && !profiles.switching) recorder.startSession();
          }}
          class="w-full bg-slate-50 border border-slate-300 rounded-xl px-4 py-3 text-lg font-mono text-slate-800 focus:bg-white focus:border-brand placeholder:text-slate-300 transition-all disabled:opacity-50"
        />
        <p id="session-id-hint" class="text-[11px] text-slate-500">
          The participant ID: every export names the participant by it.
        </p>
      </div>
      {:else}
        <!-- Instead of the name: a broadcast-only profile has no session to name (`check_start` asks none). -->
        <!-- Info: the profile chose this mode; amber here every session would teach operators to skip amber. -->
        <Notice tone="info" glyph class="text-left text-sm" data-testid="not-recording-start">
          <span class="font-medium">GazeDeck saves nothing with this profile.</span>
          Gaze is only broadcast on {ws}: no session folder, nothing to analyse or export. The program receiving the
          gaze must save what the study needs.
        </Notice>
      {/if}

      <div class="space-y-2">
        <SectionLabel>Pre-flight Checks</SectionLabel>
        {#if problems.length > 0}
        <!-- gap-1.5: five tiles, one wrapping under the fixed button track, still fit 1440x900 without scrolling. -->
        <div class="grid grid-cols-1 gap-1.5 text-xs font-mono">
          <!-- Keyed: an open Details follows its check. `relative` keeps the sr-only level word inside the scrolling body. -->
          {#each problems as c (c.key)}
            {@const tone = levelTone(c.level)}
            {@const isOpen = c.detail !== undefined && open.includes(c.key)}
            <div
              class="relative grid grid-cols-[1rem_minmax(0,1fr)_3.5rem] items-start gap-x-2 px-2 py-1.5 rounded-lg border {TONE.tile[tone]}"
              data-check={c.key}
              data-check-level={c.level}
              data-tone={tone}
              data-tone-role="tile"
            >
              <svg data-tone={tone} data-tone-role="icon" class="w-4 h-4 shrink-0 {TONE.icon[tone]}" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24" aria-hidden="true">
                <path stroke-linecap="round" stroke-linejoin="round" d={ICON[c.level]} />
              </svg>
              <!-- Fixed tracks: icon, fact, button (kept empty when absent), so every row's fact ends and button sits on one x.
                   Remedy runs on after the fact (a full stop between, also spoken) and wraps under the fact's start. -->
              <span data-check-body class="col-start-2 min-w-0 [overflow-wrap:anywhere]"><span data-check-text>{#if c.level !== "ok"}<span class="sr-only">{c.level === "block" ? "Blocks Start: " : "Warning: "}</span>{/if}{c.text}</span>{#if c.remedy}<span data-check-stop class="font-sans">{". "}</span><span data-check-remedy class="font-sans">{c.remedy}</span>{/if}</span>
              {#if c.key === "consumer" && c.level === "warn"}
                <button
                  onclick={copyWs}
                  class="col-start-3 justify-self-end h-6 -my-1 px-2 py-0 leading-none rounded border border-slate-300 hover:bg-white text-[11px] font-sans font-medium transition-colors"
                  title="Copy {ws} for the stimulus program"
                >
                  {wsCopied ? "Copied" : "Copy"}
                </button>
              {/if}
              {#if c.detail !== undefined}
                <button
                  onclick={() => toggleDetail(c.key)}
                  aria-expanded={isOpen}
                  aria-controls={isOpen ? detailId(c.key) : undefined}
                  aria-label="Details: {c.text}"
                  class="col-start-3 justify-self-end h-6 -my-1 px-2 py-0 leading-none rounded border border-current/30 hover:bg-white/60 text-[11px] font-sans font-medium transition-colors"
                >
                  Details
                </button>
              {/if}
              <!-- h-6 -my-1: 24 px target (WCAG 2.5.8) in the 16 px text line, so a row with a button keeps the pitch of one without.
                   Detail on its own line under the fact; neutral, so the warn remedy above stays the line to act on. -->
              {#if isOpen}
                <p id={detailId(c.key)} data-check-detail data-tone="neutral" data-tone-role="text" class="col-start-2 col-span-2 mt-1 min-w-0 leading-tight [overflow-wrap:anywhere] font-sans {TONE.text.neutral}">{c.detail}</p>
              {/if}
            </div>
          {/each}
        </div>
        {/if}
        {#if passes.length > 0}
          <!-- Passes: untoned, one glyph; px-2 + transparent border put glyph and text on the tiles' columns. One entry per line: the consumer text holds a middot. -->
          <div data-check-passes class="flex items-start gap-x-2 px-2 border border-transparent text-xs font-mono {TONE.text.neutral}">
            <svg data-tone="ok" data-tone-role="icon" class="w-4 h-4 shrink-0 {TONE.icon.ok}" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24" aria-hidden="true">
              <path stroke-linecap="round" stroke-linejoin="round" d={ICON.ok} />
            </svg>
            <ul aria-label="Passed checks" class="min-w-0">
              {#each passes as p (p.key)}
                <li data-check-pass={p.key} class="whitespace-nowrap">{p.text}</li>
              {/each}
            </ul>
          </div>
        {/if}
      </div>

      {#snippet actions()}
        <!-- The reason renders in the footer so it stays in view when tiles scroll under the fade. -->
        <BlockedButton
          {@attach devices.records ? null : focusOnOpen}
          onclick={() => recorder.startSession()}
          reason={validation.sessionBusy ? null : blocked}
          waiting={!canStart || validation.sessionBusy}
          reasonClass="block text-xs leading-snug"
          aria-describedby={warnLine ? "start-attention" : undefined}
          reasonTone="bad"
          data-tone={canStart && !validation.sessionBusy ? "ok" : undefined}
          data-tone-role={canStart && !validation.sessionBusy ? "action" : undefined}
          class="w-full py-4 rounded-xl font-semibold text-lg transition-all flex items-center justify-center gap-2
            {canStart && !validation.sessionBusy
              ? `${TONE.action.ok} shadow-lg active:scale-[0.99] cursor-pointer`
              : ''}"
        >
          {#if validation.sessionBusy}
            <svg data-wait class="w-5 h-5 animate-spin" fill="none" viewBox="0 0 24 24">
              <circle class="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" stroke-width="4"></circle>
              <path class="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z"></path>
            </svg>
            <span>
              <!-- Cancelling first: the catch path returns to ready while sessionPhase still reads the start. -->
              {#if recorder.cancellingStart}
                Cancelling…
              {:else if recorder.sessionPhase === "activating"}
                Connecting to trackers…
              {:else if recorder.sessionPhase === "connecting"}
                Waiting for gaze and video… ({recorder.connectElapsedS}s)
              {:else}
                {devices.records ? "Starting recording…" : "Starting broadcast…"}
              {/if}
            </span>
          {:else}
            <span>{devices.records ? "Start recording" : "Start broadcast"}</span>
            <!-- Enter works from the name field only, and a broadcast-only profile has none. -->
            {#if canStart && devices.records}
              <span class="text-xs font-normal ml-1">↲ Enter</span>
            {/if}
          {/if}
        </BlockedButton>
        <!-- Start's description, not a live region (as the block line). -->
        {#if warnLine}
          <p id="start-attention" data-tone="warn" data-tone-role="text" class="block text-xs leading-snug {TONE.text.warn}">{warnLine}</p>
        {/if}
      {/snippet}
    </PinnedActions>
{:else if recorder.runScreen === "preparing"}
  <SessionLoading />
{:else if recorder.runScreen === "live"}
  <!-- Live layout: the device list is the selector; the centre shows the selected device (video + overlay above, 60 s telemetry below). -->
  <div class="h-full flex">
    <aside class="w-[320px] shrink-0 border-r border-slate-200 bg-slate-50 flex flex-col" aria-labelledby="live-heading">
      <h1 id="live-heading" class="sr-only">{devices.records ? "Recording" : "Broadcasting"}</h1>
      <!-- Tiles and controls scroll; Stop and what it would cancel stay at the bottom. -->
      <PinnedActions class="flex-1" body="p-4 flex flex-col gap-4" footer="p-4" fade="from-slate-50" label={devices.records ? "Trackers and session controls" : "Trackers"}>
        {#if !devices.records}
          <Notice tone="info" glyph class="text-[12px]" data-testid="not-recording">
            <span class="font-medium">Not recording.</span> Gaze is broadcast only; this profile saves nothing.
          </Notice>
        {/if}
        <DeviceList mode="live" />
        {#if devices.records}
          <div class="pt-2">
            <SessionControls />
          </div>
        {/if}
      {#snippet actions()}
        <button
          onclick={() => recorder.endSession()}
          disabled={validation.sessionBusy}
          class="w-full py-4 rounded-xl font-medium text-base transition-all active:scale-[0.98] shadow-sm {validation.sessionBusy ? 'bg-slate-300 text-slate-700' : TONE.action.bad}"
          data-tone={validation.sessionBusy ? undefined : "bad"}
          data-tone-role={validation.sessionBusy ? undefined : "action"}
        >
          {validation.sessionBusy ? "Stopping…" : devices.records ? "Stop recording" : "Stop broadcast"}
        </button>
        <!-- What Stop does, said before the click: episodes it cancels, devices it leaves unvalidated; or, after failed disk writes, why to stop. -->
        {#each recorder.stopConsequences as c (c.kind)}
          <p
            data-testid={c.kind === "unvalidated" ? "stop-no-validation" : c.kind === "write-failed" ? "stop-write-failed" : "stop-cancels-validation"}
            data-tone={c.tone}
            data-tone-role="text"
            role={c.kind === "write-failed" ? "alert" : undefined}
            class="mt-1.5 text-[11px] text-center {TONE.text[c.tone]}"
          >{c.text}</p>
        {/each}
        {#if recorder.diskBand === "critical" && recorder.diskFreeBytes !== null}
          <p data-tone="warn" data-tone-role="text" class="mt-1.5 text-[11px] {TONE.text.warn} text-center font-medium">
            Disk: {freeDiskText(recorder.diskFreeBytes)}. A full disk cuts the recording short.
          </p>
        {/if}
      {/snippet}
      </PinnedActions>
    </aside>

    <section class="flex-1 min-w-0 flex flex-col overflow-hidden">
      <div class="flex-1 min-h-0 relative overflow-hidden">
        <LiveCanvas />
      </div>
      <TelemetryStrip />
    </section>
  </div>
{/if}
    </div>
  {/key}
</div>



