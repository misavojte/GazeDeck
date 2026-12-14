<script lang="ts">
  import { fmtEpisodeNumber } from "$lib/format";
  import { devices } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { recorder } from "$lib/recorder/recorder.svelte";
  import { validation, validationAsk } from "$lib/validation/validation.svelte";
  import { validationSurface } from "$lib/profiles/surfaces";
  // Operator mark and validation episodes: the ONLY place the operator interacts with validation (LiveCanvas is
  // display-only and mirrors the episode selected here). Rendered only while recording; the validation part
  // only when the profile has validation on. Validation is per device (the one selected above); a mark is
  // session-wide, one journal instant like a TTL pulse.
  import { tick, untrack } from "svelte";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import { fmtHms } from "$lib/time";
  import VerdictBadge from "$lib/validation/VerdictBadge.svelte";
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { lagView } from "$lib/validation/scene-timing";
  import { SELECTED, TONE, badgeClass, type Tone } from "$lib/tone";
  import { hintText } from "$lib/validation/episode-progress";
  import { completionSentence, validationHead } from "$lib/validation/episode-verdict";
  import { fmtLagMs } from "$lib/validation/scene-timing";
  import ValidationDetailModal from "$lib/validation/ValidationDetailModal.svelte";
  import Check from "$lib/ui/Check.svelte";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";

  let device = $derived(devices.selectedDevice);
  /** The tile action's rule too, so both say the same. */
  let startBlock = $derived(validation.startBlock(device?.device_id ?? null));
  const uid = $props.id();
  /** While the device has no usable validation, the start says what validation is for; a shown reason takes its
   *  place, a hidden one (an action in flight) does not, so the line does not flicker. Its description only while
   *  free: a blocked start is described by its reason alone. */
  let startHelp = $derived(
    device !== null && validationAsk(validation.validationStatus(device.device_id)) !== null && !startBlock?.shown,
  );
  let surfaceName = $derived(validationSurface(profiles.activeProfile)?.name ?? null);
  let active = $derived(validation.activeValidation);
  let episodes = $derived(
    devices.selectedDeviceId === null ? [] : validation.validationsFor(devices.selectedDeviceId),
  );

  /** Seconds since Start, off the store's 1 Hz clock. */
  let episodeElapsedS = $derived(
    active ? Math.max(0, Math.floor((validation.now - active.startedAt) / 1000)) : 0,
  );
  /** Complete stays disabled until nodding starts (the gate `completeValidation()` enforces, shown not toasted); counts down to the cap. */
  let completeGateRemainingS = $derived(
    active && active.nodStartedAt === null
      ? Math.max(1, Math.ceil(validation.nodDueInS(active.deviceId, validation.now) ?? 0))
      : 0,
  );

  let nodPhase = $derived(validation.nodPhase);

  /** The current step scrolls into view (nearest) on Start and when nodding starts. Keyed on this primitive, not on
   *  `active` (a new object at each 1 Hz nod poll), so an operator who scrolled away is not pulled back. */
  let pointsStep = $state<HTMLLIElement | null>(null);
  let nodStep = $state<HTMLLIElement | null>(null);
  let stepKey = $derived(active ? `${active.episodeId}:${nodPhase ? "nod" : "points"}` : "");
  $effect(() => {
    const key = stepKey;
    if (!key) return;
    // After the DOM update, and only if the step is still this run's.
    void tick().then(() => {
      if (stepKey !== key) return;
      (nodPhase ? nodStep : pointsStep)?.scrollIntoView({ block: "nearest" });
    });
  });
  let progress = $derived(validation.activeProgress);
  let targetLabels = $derived((validationSurface(profiles.activeProfile)?.validation_targets ?? []).map((t) => t.label));
  let pointsSeen = $derived(progress?.points_seen.length ?? 0);
  /** Shakes and nods the app asks for; 0 (no dots) until its first progress. */
  let perDirection = $derived(progress?.per_direction ?? 0);
  let shakes = $derived(progress?.shakes ?? 0);
  /** Nodding score so far; the episode completes itself once measured. */
  let timing = $derived(active?.timing ?? null);
  let nods = $derived(progress?.nods ?? 0);
  let nodsDone = $derived(!!progress && shakes >= perDirection && nods >= perDirection);
  let allDone = $derived(nodsDone && pointsSeen === targetLabels.length);
  /** ok when everything was seen, warn when not; no tone while the gate counts down. */
  let finishTone = $derived<Tone | null>(completeGateRemainingS > 0 ? null : allDone ? "ok" : "warn");
  const count = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;
  /** For the Complete tooltip. Never locks Complete: the camera may miss a nod the scorer still uses. */
  let missing = $derived(
    [
      pointsSeen < targetLabels.length ? count(targetLabels.length - pointsSeen, "point") : null,
      shakes < perDirection ? count(perDirection - shakes, "head shake") : null,
      nods < perDirection ? count(perDirection - nods, "nod") : null,
    ].filter(Boolean).join(", "),
  );

  /** Episode number on this screen, per episode id: a cancelled then restarted episode gets a new status text, so it is
   *  announced again (one flush that clears and re-sets the same text changes nothing in the DOM). */
  const ordinals = new Map<string, number>();
  let ordinal = $derived.by(() => {
    const id = active?.episodeId;
    if (!id) return 0;
    let n = untrack(() => ordinals.get(id));
    if (n === undefined) ordinals.set(id, (n = ordinals.size + 1));
    return n;
  });
  /** Steps only, never `nod_s` or `good_in_a_row`: the polite line is re-read on every change. */
  let statusText = $derived.by(() => {
    if (!devices.validates) return "";
    const name = device && devices.hasChoice ? device.label || device.name : null;
    if (!active) {
      // Only the episode that ended last on this screen: after a cancel or failed Complete an older result must not be re-read.
      const v = episodes.at(-1);
      if (!v || ordinals.get(v.episodeId) !== ordinals.size) return "";
      return completionSentence(v.number ?? ordinals.size, name, v.verdict, v.matched, v.total);
    }
    const head = validationHead(ordinal, name);
    if (!nodPhase) return `${head}: points step, look at each point.`;
    if (timing?.measured) return `${head}: timing measured, completing.`;
    return shakes >= perDirection ? `${head}: nodding step, nod as if saying yes.` : `${head}: nodding step, shake the head as if saying no.`;
  });
  toasts.announce("status", () => statusText);

  /** Detail modal of `validation.selectedValidation` (the row list's and canvas's episode, never another). */
  let detailOpen = $state(false);

  /** Fixed session time since Start, so the marks and episodes tables do not tick. */
  const sessionTime = (at: number) =>
    fmtHms(Math.max(0, at - (recorder.sessionStartTime ?? at)) / 1000);

  /** Keeps the newest mark in view. */
  let markList = $state<HTMLDivElement | null>(null);
  $effect(() => {
    const n = recorder.markLog.length;
    if (!n || !markList) return;
    void tick().then(() => markList?.scrollTo({ top: markList.scrollHeight }));
  });
</script>

<div class="rounded-xl border-(length:--card-border) border-slate-200 bg-white px-(--card-pad-x) py-3 space-y-3" data-card>
  <!-- Marks: one journal instant per click; a table like the episodes, each row at its fixed session time, so nothing ticks. -->
  <div>
    <div class="flex items-center gap-2 mb-1.5">
      <SectionLabel as="div" class="flex-1 min-w-0 flex items-baseline gap-1">
        <h2>Marks</h2>
        <span role="status" data-mark-count class="normal-case tracking-normal font-normal min-w-0 truncate">· {recorder.marks === 0 ? "none yet" : `${recorder.marks}`}</span>
      </SectionLabel>
      <button
        onclick={() => recorder.mark()}
        data-testid="mark"
        title="Put a mark at this instant in the recording"
        class="py-1 px-4 rounded-lg text-[12px] font-medium border bg-white border-slate-200 text-slate-700 hover:border-slate-300"
      >
        Mark
      </button>
    </div>
    {#if recorder.markLog.length < recorder.marks}
      <!-- After a reload the count comes from the backend; the rows only from this window. -->
      <p data-testid="marks-earlier" class="text-[11px] text-slate-500 mb-1">Earlier marks are in the journal.</p>
    {/if}
    {#if recorder.markLog.length > 0}
      <div bind:this={markList} class="max-h-40 overflow-y-auto">
        <div class="row-list gap-y-1 gap-x-1.5 grid-cols-[[n]_auto_[time]_minmax(0,1fr)]">
          {#each recorder.markLog as m (m.n)}
            <div data-testid="mark-row" class="row px-2.5 py-1 rounded-lg border bg-white border-slate-200 text-[12px] text-slate-600">
              <span class="col-[n] font-semibold tabular-nums text-right">#{m.n}</span>
              <span class="col-[time] font-mono tabular-nums text-[11px] whitespace-nowrap" title="session time of this mark">{sessionTime(m.at)}</span>
            </div>
          {/each}
        </div>
      </div>
    {/if}
  </div>
  {#if devices.validates}
  <div>
    <SectionLabel as="div" class="mb-1.5 flex items-baseline gap-1.5 min-w-0">
      <h2>Validation</h2>
      <!-- Named only with a choice of devices. -->
      {#if device && devices.hasChoice}
        <!-- Title: a long label truncates, and with two trackers the name is the card's only cue to whose validation runs. -->
        <span class="normal-case tracking-normal text-slate-500 truncate" title={device.label || device.name} data-validation-device>· {device.label || device.name}</span>
      {/if}
    </SectionLabel>
    {#if active}
      <!-- Status on its own line: the word never truncates, the timer gives way first. -->
      <p class="text-[12px] text-slate-600 flex items-center gap-1.5 min-w-0" data-validating-row>
        <svg class="w-2 h-2 shrink-0 {TONE.icon.info}" data-tone="info" data-tone-role="icon" viewBox="0 0 8 8" aria-hidden="true"><circle cx="4" cy="4" r="4" fill="currentColor" /></svg>
        <span class="shrink-0 font-medium {TONE.text.info}" data-tone="info" data-tone-role="text" data-validating-line>Validating</span>
        <span class="min-w-0 truncate font-mono tabular-nums text-slate-500" data-validating-timer>{fmtHms(episodeElapsedS)}</span>
      </p>
      <div class="mt-1.5 flex items-center gap-1.5">
        <BlockedButton
          onclick={() => validation.completeValidation()}
          reason={completeGateRemainingS > 0
            ? `The nodding step starts when every point is ticked (at most ${completeGateRemainingS} s). Complete waits for it.`
            : null}
          title={allDone ? "Everything was seen: finish the episode" : `Not seen yet: ${missing}. You can still finish.`}
          data-tone={finishTone ?? undefined}
          data-tone-role={finishTone ? "action" : undefined}
          data-finish
          class="flex-1 min-w-0 truncate py-1.5 px-3 rounded-lg text-[12px] font-medium transition-colors
            {finishTone ? TONE.action[finishTone] : 'bg-slate-200 text-slate-700'}"
        >
          {completeGateRemainingS > 0 ? `Complete (${completeGateRemainingS}s)` : allDone ? "Complete" : "Finish early"}
        </BlockedButton>
        <button
          onclick={() => validation.cancelValidation("operator cancelled")}
          title="Discard this episode: no accuracy or timing result. The recording continues."
          class="py-1.5 px-2 rounded-lg text-[12px] font-medium bg-white border border-slate-200 text-slate-500 hover:border-slate-300"
        >
          Cancel
        </button>
      </div>
      <ol class="mt-1.5 space-y-2 text-[11px] leading-snug">
        <li bind:this={pointsStep} data-step="points" class="flex gap-1.5 {nodPhase ? 'text-slate-500' : 'text-slate-700'}">
          <span class="font-semibold w-3 shrink-0 {pointsSeen === targetLabels.length ? TONE.text.ok : ''}" data-tone={pointsSeen === targetLabels.length ? "ok" : undefined} data-tone-role={pointsSeen === targetLabels.length ? "text" : undefined}>
            {#if pointsSeen === targetLabels.length}<Check />{:else}1{/if}
          </span>
          <span class="flex-1 space-y-0.5">
            <span class="flex items-center gap-1.5">
              <span class="font-medium">Points</span>
              {#each targetLabels as label}
                {@const seen = progress?.points_seen.includes(label)}
                <span
                  title={seen ? `point ${label} looked at` : `point ${label} not looked at yet`}
                  class="w-4 h-4 rounded-full text-[9px] font-mono flex items-center justify-center border
                    {seen ? TONE.ring.ok : 'border-slate-300 text-slate-500'}"
                  data-tone={seen ? "ok" : undefined}
                  data-tone-role={seen ? "ring" : undefined}
                >{#if seen}<Check cls="w-2.5 h-2.5" />{:else}{label}{/if}</span>
              {/each}
            </span>
            {#if !nodPhase}
              <span class="block italic text-slate-600">
                Say: "Please look at each point, one after another, for a moment each. Keep your head still."
              </span>
            {/if}
          </span>
        </li>
        <li bind:this={nodStep} data-step="nod" class="flex gap-1.5 {nodPhase ? 'text-slate-700' : 'text-slate-500'}">
          <span class="font-semibold w-3 shrink-0 {nodsDone ? TONE.text.ok : ''}" data-tone={nodsDone ? "ok" : undefined} data-tone-role={nodsDone ? "text" : undefined}>
            {#if nodsDone}<Check />{:else}2{/if}
          </span>
          <span class="flex-1 space-y-0.5">
            <span class="flex items-center gap-1.5 flex-wrap">
              <span class="font-medium">Nodding at the middle point</span>
              <!-- One unit: the pair wraps together, never one counter per line. -->
              <span class="flex items-center gap-1.5 whitespace-nowrap" data-nod-counters>
                {#each [["No", shakes], ["Yes", nods]] as [word, n]}
                  <span class="flex items-center gap-0.5" data-nod-counter={word} title="{word}: {n} of {perDirection} head movements seen">
                    <span class="text-slate-500">{word}</span>
                    {#each Array(perDirection) as _, k}
                      <span class="w-2.5 h-2.5 rounded-full border {k < (n as number) ? TONE.ring.ok : 'border-slate-300'}" data-tone={k < (n as number) ? "ok" : undefined} data-tone-role={k < (n as number) ? "ring" : undefined}></span>
                    {/each}
                  </span>
                {/each}
              </span>
            </span>
            {#if nodPhase}
              <span class="block italic text-slate-600">
                Say: "{shakes >= perDirection
                  ? "Now nod the same way, small and quick, as if saying yes."
                  : "Keep your eyes on the point in the middle. Shake your head small and quick, as if saying no."}"
              </span>
              <span class="block text-[10px] font-mono {timing?.measured ? TONE.text.ok : 'text-slate-500'}" data-tone={timing?.measured ? "ok" : undefined} data-tone-role={timing?.measured ? "text" : undefined}
                title={`The timing is measured once it scores good ${timing ? `${timing.good_needed} times` : "enough times"} in a row; the episode then completes by itself.`}>
                {#if !timing}
                  Timing: measuring…
                {:else if timing.measured}
                  Timing measured ({fmtLagMs(timing.lag.lag_ms ?? 0)}), completing…
                {:else}
                  Timing: {timing.nod_s.toFixed(0)} s, {timing.good_in_a_row > 0 ? `good ${timing.good_in_a_row} of ${timing.good_needed}` : "keep nodding"}
                {/if}
              </span>
              {#if progress?.hint}
                <span class="mt-0.5 {badgeClass('warn')}" data-testid="hint-chip" data-tone="warn" data-tone-role="badge">
                  {hintText(progress.hint, surfaceName)}
                </span>
              {/if}
            {/if}
          </span>
        </li>
      </ol>
    {:else}
      <!-- One slot under the start, shown reason or help line, two lines tall whatever it holds: a flapping link or an
           action in flight moves nothing below. Failed writes are permanent for the recording, reason hidden: no reserve. -->
      <div class="grid {devices.writeFailed ? 'grid-rows-[auto]' : 'grid-rows-[auto_minmax(2.25rem,auto)]'}" data-start-slot>
      <BlockedButton
        onclick={() => device && validation.startValidation(device.device_id)}
        reason={startBlock?.reason ?? null}
        reasonClass={startBlock?.shown ? "block mt-1 text-[11px] leading-snug text-slate-600" : undefined}
        aria-describedby={startHelp && !startBlock ? `${uid}-help` : undefined}
        class="w-full py-2 px-3 rounded-lg text-[13px] font-semibold {startBlock?.reason == null ? TONE.action.ok : ''} active:scale-[0.99] shadow-sm transition-all flex items-center justify-center gap-2 min-w-0"
        data-tone={startBlock?.reason == null ? "ok" : undefined}
        data-tone-role={startBlock?.reason == null ? "action" : undefined}
      >
        <svg class="w-4 h-4 shrink-0" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" d="M9 12l2 2 4-4m6 2a9 9 0 11-18 0 9 9 0 0118 0z" />
        </svg>
        <span class="truncate">Start validation{device ? ` on ${device.label || device.name}` : ""}</span>
      </BlockedButton>
      {#if startHelp}
        <span id="{uid}-help" class="block mt-1 text-[11px] leading-snug text-slate-600" data-start-help>Validation checks accuracy and timing. Run it before the task.</span>
      {/if}
      </div>
    {/if}
    {#if validation.stalledDeviceLabels.length > 0}
      <p class="text-[11px] {TONE.text.warn} mt-1 font-medium" data-tone="warn" data-tone-role="text">
        ⚠ {validation.stalledDeviceLabels.join(", ")} stopped streaming: the episode has a data gap.
      </p>
    {/if}
  </div>

  <!-- The selected device's completed episodes; whether a device is validated is its tile's to say. -->
  {#if episodes.length > 0}
    <!-- Shared tracks (app.css `row-list`): number, age, timing chip and verdict start at one x. -->
    <div class="row-list gap-y-1 gap-x-1.5 grid-cols-[[n]_auto_[age]_minmax(0,1fr)_[timing]_auto_[verdict]_auto]">
      {#each episodes as v (v.episodeId)}
        {@const timing = lagView(v.device.lag, v.lagUsable, v.lagAppliedMs, surfaceName, v.verdict === "all_matched")}
        <button
          data-testid="episode-row"
          onclick={() => validation.toggleSelectedValidation(v.episodeId)}
          aria-pressed={validation.selectedEpisodeId === v.episodeId}
          title={validation.selectedEpisodeId === v.episodeId
            ? "Hide this episode's results from the canvas"
            : `Show this episode's per-target results on the canvas, its full detail${v.verdict === "all_matched" ? "" : " and why it failed"}`}
          class="row px-2.5 py-1.5 rounded-lg border bg-white border-slate-200 text-[12px] transition-colors text-left
            {validation.selectedEpisodeId === v.episodeId
              ? `${SELECTED} text-slate-800`
              : 'text-slate-600 hover:border-slate-300'}"
        >
          <span class="col-[n] font-semibold tabular-nums text-right">{fmtEpisodeNumber(validation.validationNumber(v))}</span>
          <span class="col-[age] font-mono tabular-nums text-[11px] whitespace-nowrap" title="session time when this episode completed">
            {sessionTime(v.completedAt)}
          </span>
          {#if timing.chip}
            <span
              title={timing.sentence}
              data-testid="timing-chip"
              data-tone={timing.tone}
              data-tone-role="badge"
              class="col-[timing] whitespace-nowrap tabular-nums {badgeClass(timing.tone)}"
            >
              {timing.chip}
            </span>
          {/if}
          <VerdictBadge class="col-[verdict]" verdict={v.verdict} matched={v.matched} total={v.total} />
        </button>
      {/each}
    </div>

    <!-- One affordance for the selected episode, not a repeated per-row icon. -->
    {#if validation.selectedValidation}
      <button
        data-testid="episode-detail"
        onclick={() => (detailOpen = true)}
        class="w-full mt-1.5 flex items-center justify-center gap-1.5 py-1.5 rounded-lg border border-slate-300 bg-white text-slate-700 text-[12px] font-medium hover:bg-slate-50 transition-colors"
      >
        <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" d="M3.75 3.75v4.5m0-4.5h4.5m-4.5 0L9 9M3.75 20.25v-4.5m0 4.5h4.5m-4.5 0L9 15M20.25 3.75h-4.5m4.5 0v4.5m0-4.5L15 9M20.25 20.25h-4.5m4.5 0v-4.5m0 4.5L15 15" />
        </svg>
        Episode {fmtEpisodeNumber(validation.validationNumber(validation.selectedValidation))}: full detail
      </button>
    {/if}
  {/if}
  {/if}
</div>

{#if detailOpen && validation.selectedValidation && validationSurface(profiles.activeProfile)}
  <ValidationDetailModal
    metrics={validation.selectedValidation.device}
    matched={validation.selectedValidation.matched}
    total={validation.selectedValidation.total}
    verdict={validation.selectedValidation.verdict}
    conditions={validation.selectedValidation.conditions}
    conditionNotes={validation.selectedValidation.conditionNotes}
    matchesTrusted={validation.selectedValidation.matchesTrusted}
    warnings={validation.selectedValidation.warnings}
    episodeNumber={validation.validationNumber(validation.selectedValidation)}
    lagAppliedMs={validation.selectedValidation.lagAppliedMs}
    lagUsable={validation.selectedValidation.lagUsable}
    surface={validationSurface(profiles.activeProfile)!}
    close={() => (detailOpen = false)}
  />
{/if}
