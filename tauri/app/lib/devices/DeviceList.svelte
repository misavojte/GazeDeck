<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { fmtEpisodeNumber, fmtSpan } from "$lib/format";
  import { devices, shownBins, writeFailuresText } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { recorder } from "$lib/recorder/recorder.svelte";
  import { validation, validationAsk } from "$lib/validation/validation.svelte";
  import { SURFACE_WORDS, surfaceRows } from "$lib/profiles/surfaces";
  // Two modes. `setup` (pre-flight): every discovered device with its reachability, Remove on unreachable rows, and the
  // troubleshoot link (manual connection by address). `live`: one tile per device; with more than one active the tiles
  // ARE the selector (`devices.selectedDeviceId`), each carrying link, tags / pose / rate and validation state as the
  // cross-device roll-up. No manual connection mid-recording.
  import { fmtHms } from "$lib/time";
  import VerdictBadge from "$lib/validation/VerdictBadge.svelte";
  import { fmtLagMs } from "$lib/validation/scene-timing";
  import { SELECTED, TONE, type Tone } from "$lib/tone";
  import { tick } from "svelte";
  import type { BatteryStatus, DeviceLiveState } from "$lib/types";
  import DeviceTroubleshootModal from "$lib/devices/DeviceTroubleshootModal.svelte";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";

  let { mode = "setup" }: { mode?: "setup" | "live" } = $props();
  // One per list, not per tile: tile ids add the device id.
  const uid = $props.id();

  let showTroubleshoot = $state(false);

  // A multi-click's later clicks (`detail > 1`) are ignored: starting scrolls the panel and can move another tile, or its
  // Validate action, under the pointer before the second click lands. A deliberate click elsewhere has detail 1.
  function validate(e: MouseEvent, deviceId: number) {
    if (e.detail > 1) return;
    validation.startValidation(deviceId);
  }
  function select(e: MouseEvent, deviceId: number) {
    // A pending stop ends this session: its tiles are held for show, not a choice.
    if (e.detail > 1 || validation.sessionBusy) return;
    devices.selectDevice(deviceId);
  }

  /** Live: only this recording's trackers (a tracker discovered mid-session is not recorded). */
  let shown = $derived(mode === "live" ? recorder.liveDevices : devices.devices);

  /** Selector tiles: live, active, only with a choice (a lone tile is no control: no ring, no tab stop). */
  let selectableIds = $derived(
    mode === "live" && devices.hasChoice ? shown.filter((d) => d.active).map((d) => d.device_id) : [],
  );

  /** A focused tile about to stop being a control would drop focus to `body` (next Tab restarts at the page top): hand
   *  focus to the list first. `$effect.pre`: after the swap the node is gone. */
  let root: HTMLDivElement | undefined = $state();
  let troubleshootBtn: HTMLButtonElement | undefined = $state();

  /** Keyboard focus stays in the list after a Remove: the Remove now in the removed one's place, else the one before,
   *  else "Cannot find your device?". Only when the press focused `btn` and its removal dropped focus: a mouse press
   *  in WebKit never focuses a button, and a failed Remove keeps its row, so a second Enter never forgets another. */
  async function remove(btn: HTMLElement, run: () => Promise<void>) {
    const had = document.activeElement === btn;
    const all = [...(root?.querySelectorAll<HTMLElement>("[data-remove]") ?? [])];
    const idx = all.indexOf(btn);
    await run();
    await tick();
    const lost = !document.activeElement || document.activeElement === document.body || !btn.isConnected;
    if (!had || !lost) return;
    const rest = [...(root?.querySelectorAll<HTMLElement>("[data-remove]") ?? [])].filter((b) => b !== btn);
    (rest[Math.min(idx, rest.length - 1)] ?? troubleshootBtn)?.focus();
  }
  $effect.pre(() => {
    const ids = selectableIds;
    const el = document.activeElement;
    if (!root || !(el instanceof HTMLElement) || !root.contains(el)) return;
    const id = el.dataset.deviceTile ?? el.dataset.tileAction;
    if (id !== undefined && !ids.includes(Number(id))) root.focus();
  });

  /** Pose bins the strip shows and live snapshot, named from the session's (locked) profile. */
  function rowsFor(deviceId: number, live?: DeviceLiveState) {
    return surfaceRows(profiles.activeProfile, live, shownBins(devices.windows[deviceId]?.pose ?? []));
  }

  /** Bad when gaze stops, else no judgement (detection skips are their own warn part). */
  function gazeTone(live?: DeviceLiveState): Tone {
    return (live?.gaze_throughput ?? 0) > 0 ? "neutral" : "bad";
  }

</script>

{#snippet battery(b: BatteryStatus | null)}
  {#if b}
    <!-- Tone = the start check's battery level (`warns`; warns, never blocks), as its pre-flight row; urgency in words. -->
    {@const tone = b.warns ? "warn" : "neutral"}
    {@const text = `Battery ${b.level_pct} %${b.charging === true ? " · charging" : ""}${b.stale ? ` · read ${fmtSpan(b.age_s)} ago` : ""}`}
    <!-- Title repeats the text: a narrow line truncates the charging and age cues. -->
    <span
      class="shrink-0 max-w-full text-[10px] truncate {TONE.text[tone]} {b.warns ? 'font-medium' : ''}"
      data-tone={tone}
      data-tone-role="text"
      data-battery={b.band}
      title="{text}: the tracker's battery as last read{b.warns ? '; charge or swap it before the participant' : ''}"
    >{text}</span>
  {:else}
    <span class="shrink-0 max-w-full text-[10px] truncate text-slate-500" data-battery="none" title="This tracker has not reported its battery">Battery not reported</span>
  {/if}
{/snippet}

<!-- Remembered addresses no listed tracker holds, once a try failed: setup only, so a dead address can be seen and forgotten. -->
{#snippet rememberedRows()}
  {#if mode === "setup" && devices.remembered.length > 0}
    <ul class="row-list w-full min-w-0 gap-y-1 text-[10px] leading-4 grid-cols-[[what]_minmax(0,1fr)_[act]_max-content]" aria-label="Remembered addresses" data-remembered-list>
      {#each devices.remembered as r (`${r.address}:${r.port}`)}
        {@const tone = r.refused ? "bad" : "neutral"}
        {@const where = `${r.device_type === "neon" ? "Neon" : "Tobii G3"} · ${r.address}:${r.port}`}
        <li class="row pl-0.5 pr-(--tile-action-inset)" data-remembered="{r.address}:{r.port}">
          <span class="col-[what] min-w-0 text-slate-500 [overflow-wrap:anywhere]">{where} · <span class={TONE.text[tone]} data-tone={tone} data-tone-role="text" data-remembered-state>{r.refused ?? "not answering"}</span></span>
          <!-- -my-0.5: 24 px target (WCAG 2.5.8) on a 16 px row without spacing the rows; overhang stays in the row gap. -->
          <button
            onclick={(e) => remove(e.currentTarget, () => devices.forgetAddress(r.address, r.port))}
            title="Forget this address: GazeDeck stops trying it"
            aria-label="Remove {r.address}:{r.port}"
            data-remove
            class="col-[act] ml-2 -my-0.5 px-2 py-1 rounded-md text-[10px] font-medium text-slate-500 hover:text-slate-700 hover:bg-slate-100 border border-transparent hover:border-slate-200 transition-colors"
          >
            Remove
          </button>
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

<!-- Tile inset parts in one place: row Remove and live Validate end where the tile's name line ends (before the well). Card pad and border are the app.css card token; the rest set on this root only. -->
<div
  class="w-full space-y-2"
  style="--tile-well: 1.25rem; --tile-gap: 0.5rem; --tile-action-w: 4rem; --tile-action-inset: calc(var(--card-border) + var(--card-pad-x) + var(--tile-well) + var(--tile-gap))"
  tabindex="-1"
  data-device-list
  bind:this={root}
>
  <SectionLabel>
    {mode === "live" ? (devices.records ? "Recording from" : "Broadcasting from") : "Device"}
  </SectionLabel>

  <div class="w-full space-y-1.5">
    {#if shown.length === 0}
      <div class="flex items-center gap-3 py-1 px-0.5 select-none text-slate-400">
        <div class="shrink-0 w-6 h-6 flex items-center justify-center">
          <svg data-wait class="w-5 h-5 text-slate-400" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24">
            <path stroke-linecap="round" stroke-linejoin="round" d="M12 21v-4M10 22h4" />
            <circle cx="12" cy="15" r="1" fill="currentColor" stroke="none" />
            <path class="signal-wave-1 transition-opacity duration-300" stroke-linecap="round" d="M9 12a4 4 0 0 1 6 0" />
            <path class="signal-wave-2 transition-opacity duration-300" stroke-linecap="round" d="M6.5 9.5a7.5 7.5 0 0 1 11 0" />
            <path class="signal-wave-3 transition-opacity duration-300" stroke-linecap="round" d="M4 7a11 11 0 0 1 16 0" />
          </svg>
        </div>
        <div class="flex flex-col min-w-0 leading-tight text-[10px]">
          <span class="text-slate-400">Looking for trackers on this network...</span>
          <span class="text-slate-400/80 mt-0.5">Tracker on, on the same Wi-Fi as this computer</span>
        </div>
      </div>
      {@render rememberedRows()}
    {:else}
      {#each shown as device (device.device_id)}
        {@const status = devices.deviceStatus(device)}
        {@const live = devices.liveStates[device.device_id]}
        {@const selectable = selectableIds.includes(device.device_id)}
        {@const selected = selectable && devices.selectedDeviceId === device.device_id}
        {@const vstate = mode === "live" ? validation.validationStatus(device.device_id) : null}
        {@const rows = mode === "live" && device.active ? rowsFor(device.device_id, live) : null}
        {@const linkWord = mode === "live" && status.tone !== "ok"}
        {@const ask = validationAsk(vstate)}
        {@const identity = `${device.device_type === "neon" ? "Pupil Labs Neon" : "Tobii Pro Glasses 3"} · ${device.hardware_id} · ${device.address}:${device.port}`}
        <!-- The selector's description: link status, validation line(s) without the ticking clock, calibration warning. -->
        {@const tid = `${uid}-${device.device_id}`}
        <!-- `-val` only when its line renders: a hidden ask (write failures) leaves no empty reference. -->
        {@const valLine = vstate !== null && (vstate.kind === "active" || (vstate.kind === "done" && vstate.lagAppliedMs != null) || (vstate.kind === "counted" && vstate.usable > 0) || ask !== null)}
        {@const valIds = !rows || !vstate ? [] : [...(vstate.kind === "done" || vstate.kind === "counted" ? [`${tid}-valn`] : []), ...(valLine ? [`${tid}-val`] : [])]}
        {@const wf = devices.writeFailuresOf(device.device_id)}
        <!-- One device: the pill's total is its count, the toast says it; a tile line would say it a third time. -->
        {@const showWf = wf > 0 && devices.evidence.device_write_failures.length > 1}
        {@const describedBy = [mode === "live" ? `${tid}-status` : null, ...valIds, device.calibration_source === "spec_default" ? `${tid}-cal` : null, rows && showWf ? `${tid}-wf` : null, ...(rows ?? []).flatMap((r, i) => (r.reason ? [`${tid}-sr${i}`] : []))].filter(Boolean).join(" ")}
        <!-- "Validate <device>" action: only for a streaming link, a line that asks for validation (targets exist, no episode
             here) and no Stop in flight. It overlays the name line's right end so showing it moves no tile. Not on a tracker
             activated while any listed device's episode runs (the operator chose that episode with no other in view),
             whichever tile is selected; trackers active at its start keep it, disabled while that episode's Complete or
             Cancel is in flight. An episode whose device left the list blocks nothing: its Cancel is out of reach. Terms here
             beyond `startBlock` are placement (the link word owns this spot; the screen is leaving), not refusals: every
             refusal is `startBlock`'s, so a refusal added there shows here as a blocked action with its reason. -->
        {@const arrivedMidEpisode = !validation.validationBusy && validation.validatingDevices.some((d) => !validation.activeValidations[d.device_id].startedWith.includes(device.device_id))}
        {@const tileAction = selectable && !selected && status.tone === "ok" && ask !== null && !validation.sessionBusy && !arrivedMidEpisode}
        <!-- Link well at the right end of the name line, so the name starts at the tile's left edge. -->
        {#snippet well()}
          <!-- Fill follows the tone; the branch picks only the glyph. h-5 = name line leading-5, not --tile-well: change both together. -->
          <span data-tone={status.tone} data-tone-role="well" class="shrink-0 w-(--tile-well) h-5 rounded-full {TONE.well[status.tone]} flex items-center justify-center">
            {#if status.tone === "ok"}
              <svg class="w-3 h-3" fill="currentColor" viewBox="0 0 20 20">
                <path fill-rule="evenodd" d="M16.707 5.293a1 1 0 010 1.414l-8 8a1 1 0 01-1.414 0l-4-4a1 1 0 011.414-1.414L8 12.586l7.293-7.293a1 1 0 011.414 0z" clip-rule="evenodd"/>
              </svg>
            {:else if status.tone === "info"}
              <!-- Connecting is the one wait here, and the only spinner. -->
              <svg data-wait class="w-3 h-3 animate-spin" fill="none" viewBox="0 0 24 24">
                <circle class="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" stroke-width="4"></circle>
                <path class="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4z"></path>
              </svg>
            {:else}
              <svg class="w-3 h-3" fill="none" stroke="currentColor" stroke-width="2.5" viewBox="0 0 24 24">
                <path stroke-linecap="round" stroke-linejoin="round" d="M6 18L18 6M6 6l12 12" />
              </svg>
            {/if}
          </span>
        {/snippet}
        {#snippet tile()}
          <div class="min-w-0 flex-1 flex flex-col">
            <!-- Name line at the well's height (leading-5 = h-5), so the well sits on it whatever follows. Live: the link word
                 at its right end, so a flapping link never changes the tile's height. A streaming link is the well's alone
                 (its word is for assistive tech). -->
            <span class="flex items-center gap-(--tile-gap) min-w-0 leading-5" data-name-line>
              <!-- The word is short (cause in title, toast, banner), so the name keeps the rest of the line. -->
              <!-- Tile action overlays this line's right end: the margin reserves its fixed width plus a gap. -->
              <span class="min-w-0 flex-1 {tileAction ? 'mr-[calc(var(--tile-action-w)+var(--tile-gap))]' : ''} text-xs leading-5 font-semibold text-slate-800 truncate" id="{tid}-name" data-device-name title="{device.label || device.name} · {identity}">
                {device.label || device.name}
              </span>
              {#if mode === "live"}
                {#if !linkWord}
                  <span id="{tid}-status" class="sr-only">{status.label}</span>
                {:else}
                  <!-- Visible word in its own child; assistive tech reads the full label from the sr-only sibling (an
                       out-of-flow cause alone would read "connection lost : ..."), no aria-label. -->
                  <span
                    class="shrink-0 whitespace-nowrap text-right text-[10px] leading-5 font-medium {TONE.text[status.tone]}"
                    data-tone={status.tone}
                    data-tone-role="text"
                    data-link-word id="{tid}-status"
                    title={status.label}
                  ><span data-link-word-text aria-hidden={status.cause ? "true" : undefined}>{status.word}</span>{#if status.cause}<span class="sr-only">{status.label}</span>{/if}</span>
                {/if}
              {/if}
              {#if mode === "setup" && !device.active && !device.reachable}
                <!-- On the name line so the body keeps full width (battery, well at one x on every tile). Neutral: an action,
                     not a status. h-6 -my-0.5: 24 px target (WCAG 2.5.8) in the 20 px line; overhang stays in the tile padding. -->
                <button
                  onclick={(e) => remove(e.currentTarget, () => devices.forgetDevice(device.device_id))}
                  aria-label="Remove {device.label || device.name}"
                  data-remove
                  title={device.manual
                    ? "Remove this device and forget its address (entered by address, so it will not leave on its own)"
                    : "Remove this device from the list now (it leaves on its own after a few scans without an answer)"}
                  class="shrink-0 h-6 -my-0.5 px-2 inline-flex items-center leading-none rounded-md text-[10px] font-medium text-slate-500 hover:text-slate-700 hover:bg-slate-100 border border-transparent hover:border-slate-200 transition-colors"
                >
                  Remove
                </button>
              {/if}
              <span class="ml-auto shrink-0 flex">{@render well()}</span>
            </span>
            {#if mode === "setup"}
              <!-- Identity line in setup only: live keeps the sidebar for the validation script (name title carries it). -->
              <span class="text-[9px] text-slate-500 font-mono tracking-tight mt-0.5 truncate" title={identity} data-identity>{identity}</span>
              <!-- The battery shares the status line so the pre-flight stays above the fold at 1440x900. -->
              <span class="mt-0.5 min-w-0 flex items-baseline gap-2">
                <span
                  class="min-w-0 flex-1 text-[10px] truncate font-medium {TONE.text[status.tone]}"
                  data-tone={status.tone}
                  data-tone-role="text"
                  title={status.label}
                >
                  {status.label}
                </span>
                {@render battery(device.battery)}
              </span>
            {/if}
            {#if device.calibration_source === "spec_default"}
              <span
                class="text-[10px] mt-0.5 truncate font-medium {TONE.text.warn}"
                data-tone="warn"
                data-tone-role="text"
                title="Running on datasheet camera values, not this unit's calibration: surface coordinates carry the datasheet's error"
                data-calibration="spec_default"
                id="{tid}-cal"
              >
                Datasheet camera calibration
              </span>
            {/if}
            {#if mode === "live" && !rows}
              <span class="mt-0.5 min-w-0 flex">{@render battery(device.battery)}</span>
            {/if}
            {#if mode === "live" && device.active && rows}
              <!-- Tally (is data arriving; tags are counted per surface below) and battery share one line, as siblings:
                   the battery is no arrival fact. It truncates first; Hz and det are the live signal. -->
              {@const hzTone = gazeTone(live)}
              <span class="mt-1 min-w-0 flex items-center gap-1.5">
              <span class="shrink-0 text-[10px] font-mono text-slate-500 flex items-center gap-1.5" data-tally>
                <span class={TONE.text[hzTone]} data-tone={hzTone} data-tone-role="text" title="Gaze samples received in the last second">
                  {live?.gaze_throughput ?? 0} Hz
                </span>
                {#if (live?.detect_skipped ?? 0) > 0}
                  <span class="text-slate-300">·</span>
                  <span
                    class={TONE.text.warn}
                    data-tone="warn"
                    data-tone-role="text"
                    title="Tag detection finished {live?.detect_throughput} of {(live?.detect_throughput ?? 0) + (live?.detect_skipped ?? 0)} video frames in the last second and skipped the rest to stay on the newest image. If this lasts, the profile's Detection settings are too heavy for this computer."
                  >det {live?.detect_throughput}/{(live?.detect_throughput ?? 0) + (live?.detect_skipped ?? 0)} fps</span>
                {/if}
              </span>
              <span class="ml-auto min-w-0 flex justify-end">{@render battery(device.battery)}</span>
              </span>
              <!-- One row per study surface: is it in this camera's view. Micro-bar = shares of the last second's frames; the word
                   carries the state. Shared tracks (app.css `row-list`): count, bar, word and gaze dot start at one x even when a row
                   lacks the bar or dot. Fixed count and dot tracks (an auto track would resize at 30 Hz); the word track is
                   max-content of every word's sizer, in every row (a fixed rem overflowed wider faces). The count shows the number
                   alone ("tags" is in the title and accessible text) so the name keeps its width. -->
              <span
                class="mt-0.5 row-list w-full min-w-0 text-[10px] leading-4 grid-cols-[[name]_minmax(0,1fr)_[tags]_1.75rem_[bar]_auto_[word]_max-content_[gaze]_0.625rem]"
                data-surface-list
              >
                {#each rows as row, i (i)}
                  <span data-surface-row class="row min-w-0" title={row.title}>
                    <span class="col-[name] truncate min-w-0 text-slate-700">{row.name}</span>
                    <span
                      class="col-[tags] pl-1 text-right font-mono tabular-nums text-slate-500"
                      data-surface-tags
                      title="{row.tags} tag{row.tags === 1 ? '' : 's'} of this surface on the newest frame"
                    >{row.tags}<span class="sr-only">{` tag${row.tags === 1 ? "" : "s"}`}</span></span>
                    {#if row.bar}
                      <span class="col-[bar] ml-1 inline-flex w-8 h-1.5 rounded-[1px] overflow-hidden bg-slate-200" aria-hidden="true">
                        {#each row.bar as part}
                          <span class="h-full {TONE.fill[part.tone]}" style="width: {part.pct}%" data-tone={part.tone} data-tone-role="fill"></span>
                        {/each}
                      </span>
                    {/if}
                    <span class="col-[word] pl-1 grid whitespace-nowrap font-medium">
                      <span class="[grid-area:1/1] {TONE.text[row.tone]}" data-tone={row.tone} data-tone-role="text" data-surface-word>{row.word}</span>
                      <!-- Sizers: pseudo-element text, so the accessible name holds only the visible word. -->
                      {#each SURFACE_WORDS as w (w)}
                        <span class="[grid-area:1/1] invisible after:content-[attr(data-w)]" data-w={w} aria-hidden="true"></span>
                      {/each}
                    </span>
                    {#if row.gaze}
                      <span class="col-[gaze] pl-1 inline-flex items-center" data-gaze-marker title="The newest gaze sample is on this surface">
                        <span class="w-1.5 h-1.5 rounded-full bg-slate-700" aria-hidden="true"></span><span class="sr-only">gaze</span>
                      </span>
                    {/if}
                    {#if row.reason}
                      <!-- Inside its row (full-width second line), so it belongs to that surface. One line, held while any shown
                           second was refused, so Mark and the tiles below do not move per second. Full text in the title and (as the
                           text node) in the tile's description. -->
                      <span id="{tid}-sr{i}" class="col-span-full block truncate {TONE.text[row.reasonTone]}" data-surface-reason data-tone={row.reasonTone} data-tone-role="text" title={row.reason}>{row.reason}</span>
                    {/if}
                  </span>
                {/each}
              </span>
              {#if vstate?.kind === "active"}
                <!-- Word only (a dot would clash with the gaze marker above). One line as tall as the "Not validated yet" line
                     it replaces, so the tiles below do not move. -->
                <span class="text-[10px] h-4 leading-4 mt-0.5 font-medium {TONE.text.info}" data-tone="info" data-tone-role="text" data-validating-line>
                  <span id="{tid}-val">validating</span>
                  <!-- A pending stop freezes the clock: no time beside 'Stopping...'. -->
                  {#if !validation.sessionBusy}<span class="font-mono tabular-nums">{fmtHms(vstate.elapsedS)}</span>{/if}
                </span>
              {:else if vstate?.kind === "done"}
                <!-- The badge never shrinks: the episode number truncates, never the verdict's word. -->
                <span id="{tid}-valn" class="text-[10px] mt-0.5 font-medium text-slate-600 flex items-center gap-1.5 min-w-0" data-usable={vstate.usable === null ? "unknown" : String(vstate.usable)}>
                  <span class="truncate">validation {fmtEpisodeNumber(vstate.n)}</span>
                  <VerdictBadge verdict={vstate.verdict} matched={vstate.matched} total={vstate.total} />
                </span>
                <!-- Each activation starts uncorrected; only a usable nod changes that. "Validated" only when the backend
                     passed the newest episode (accuracy threshold included). -->
                {#if vstate.lagAppliedMs != null}
                  <!-- One predicate for word and colour: emerald only beside "Validated.". -->
                  {@const passed = vstate.verdict === "all_matched"}
                  {@const lineTone = passed ? "ok" : "neutral"}
                  <span id="{tid}-val" class="text-[10px] mt-0.5 {TONE.text[lineTone]}" data-tone={lineTone} data-tone-role="text">{passed ? "Validated. " : ""}Timing corrected ({fmtLagMs(vstate.lagAppliedMs)}).</span>
                {:else if ask}
                  <span id="{tid}-val" class="text-[10px] mt-0.5 {TONE.text.warn}" data-tone="warn" data-tone-role="text" data-validation-ask>{ask}</span>
                {/if}
              {:else if vstate?.kind === "counted"}
                <!-- Episodes this WebView did not see (reload): only what the count knows (no verdict, no timing). -->
                <span id="{tid}-valn" class="text-[10px] mt-0.5 font-medium text-slate-600 truncate" data-validation-count>{vstate.completed} {vstate.completed === 1 ? "validation" : "validations"}</span>
                {#if vstate.usable > 0}
                  <span id="{tid}-val" class="text-[10px] mt-0.5 {TONE.text.ok}" data-tone="ok" data-tone-role="text">{vstate.usable} usable</span>
                {:else if ask}
                  <span id="{tid}-val" class="text-[10px] mt-0.5 {TONE.text.warn}" data-tone="warn" data-tone-role="text" data-validation-ask>{ask}</span>
                {/if}
              {:else if vstate?.kind === "none" && ask}
                <!-- `unavailable` says nothing (SessionControls says why). One short line, as tall as the "validating" line.
                     Neutral: a state, not a result (warn is a result's caveat); the consequence is Stop's line (neutral). -->
                <span id="{tid}-val" class="text-[10px] h-4 leading-4 mt-0.5 {TONE.text.neutral}" data-tone="neutral" data-tone-role="text" data-validation-ask>{ask}</span>
              {/if}
              {#if showWf}
                <!-- At the tile's end, so the tally and surface rows stay one group; this device's rows only (the pill keeps the total). -->
                <span id="{tid}-wf" class="text-[10px] mt-0.5 font-mono font-semibold truncate {TONE.text.bad}" data-tone="bad" data-tone-role="text" data-device-write-failures>{writeFailuresText(wf)}</span>
              {/if}
            {/if}
          </div>
        {/snippet}
        {#if selectable}
          <div class="relative">
          <button
            onclick={(e) => select(e, device.device_id)}
            aria-pressed={selected}
            aria-disabled={validation.sessionBusy || undefined}
            aria-labelledby="{tid}-name"
            aria-describedby={describedBy || undefined}
            data-device-tile={device.device_id}
            data-tone={status.tone}
            data-tone-role="frame"
            data-card
            class="w-full flex items-start gap-3 px-(--card-pad-x) py-3 rounded-xl border-(length:--card-border) shadow-sm transition-all text-left {TONE.frame[status.tone]} {selected ? SELECTED : ''}"
          >
            {@render tile()}
          </button>
          {#if tileAction}
            <BlockedButton
              onclick={(e) => validate(e, device.device_id)}
              reason={validation.startBlock(device.device_id)?.reason ?? null}
              title="Select this tracker and start its validation episode"
              aria-label="Validate {device.label || device.name}"
              data-tile-action={device.device_id}
              class="absolute top-2 right-(--tile-action-inset) h-6 w-(--tile-action-w) px-1 rounded-md border border-slate-300 bg-white text-[10px] leading-none font-medium text-slate-700 hover:border-slate-400 hover:bg-slate-50 whitespace-nowrap"
            >Validate</BlockedButton>
          {/if}
          </div>
        {:else}
          <div
            data-device-tile={device.device_id}
            data-tone={status.tone}
            data-tone-role="frame"
            data-card
            class="w-full flex items-start gap-3 px-(--card-pad-x) py-3 rounded-xl border-(length:--card-border) shadow-sm transition-all text-left {TONE.frame[status.tone]}"
          >
            {@render tile()}
          </div>
        {/if}
      {/each}
      {@render rememberedRows()}
    {/if}
  </div>

  {#if mode === "setup"}
    <button
      bind:this={troubleshootBtn}
      onclick={() => (showTroubleshoot = true)}
      class="text-[10px] text-slate-500 hover:text-slate-700 underline underline-offset-2 block text-left mt-1"
    >
      Cannot find your device?
    </button>
  {/if}
</div>

{#if showTroubleshoot}
  <DeviceTroubleshootModal close={() => (showTroubleshoot = false)} />
{/if}

<style>
  @keyframes signal-pulse {
    0%, 100% {
      opacity: 0.15;
    }
    10% {
      opacity: 1;
    }
    45% {
      opacity: 1;
    }
    60% {
      opacity: 0.15;
    }
  }

  .signal-wave-1 {
    animation: signal-pulse 1.8s infinite ease-in-out;
    animation-delay: 0s;
  }
  .signal-wave-2 {
    animation: signal-pulse 1.8s infinite ease-in-out;
    animation-delay: 0.3s;
  }
  .signal-wave-3 {
    animation: signal-pulse 1.8s infinite ease-in-out;
    animation-delay: 0.6s;
  }
</style>
