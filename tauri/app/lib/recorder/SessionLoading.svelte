<script lang="ts">
  import { devices, linkRecovers, LINK_REMEDY } from "$lib/devices/devices.svelte";
  import PinnedActions from "$lib/recorder/PinnedActions.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { recorder } from "$lib/recorder/recorder.svelte";
    import type { WarmupPayload } from "$lib/types";
import { fade, scale } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import type { DeviceStatus } from "$lib/types";
  import { TONE, type Tone } from "$lib/tone";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import type { DeviceLink } from "$lib/types";

  /** The trackers the start sent, not discovery's list. */
  let rows = $derived(recorder.warmupDevices);
  let warmups = $derived(recorder.deviceWarmups);
  /** The backend's rule (`session::Readiness`), as it reported it. */
  const ready = (w: WarmupPayload | undefined) => !!w && w.link && w.gaze && w.video;
  /** What a not-ready device still waits for, in arrival order (`Readiness::waiting_for`). The warm-up `link` is only
   *  streaming or not, so while down `deviceStatus` says start-up (info) or fault (bad): a failed, reconnecting link must not read as calm "Connecting". */
  function waitOf(device: DeviceStatus, w: WarmupPayload | undefined): { tone: Tone; word: string } {
    if (!w || !w.link) {
      const status = devices.deviceStatus(device);
      return status.tone === "bad" ? { tone: "bad", word: status.label } : { tone: "info", word: "Connecting..." };
    }
    return { tone: "info", word: !w.video ? "Waiting for video..." : "Waiting for gaze..." };
  }
  /** A row reads red for a link that recovers on its own: same inputs as the row's tone, so the remedy never stands beside a calm row.
   *  Any such row shows it, unlike the live banner (hidden once any lost link failed): this line promises no resumption, only names what to check. */
  let recovering = $derived(
    rows.some((d) => {
      const w = warmups[d.device_id];
      return waitOf(d, w).tone === "bad" && linkRecovers(devices.liveStates[d.device_id]?.link);
    }),
  );
  let timeoutS = $derived(Object.values(warmups)[0]?.timeout_s ?? null);

  let allReady = $derived(
    rows.length > 0 &&
      rows.every((d) => ready(warmups[d.device_id])),
  );

  /** Link state as one word, no counts or seconds: the status line is re-read on every change. */
  function linkWord(link: DeviceLink | undefined): string | null {
    switch (link?.kind) {
      case "silent":
        return "lost";
      case "reconnecting":
        return "reconnecting";
      case "failed":
        return "failed";
      case undefined:
      case "connecting":
      case "streaming":
        return null;
    }
  }
  let statusText = $derived.by(() => {
    if (recorder.cancellingStart) return "Cancelling…";
    if (rows.length === 0) return "";
    if (allReady) return devices.records ? "Trackers ready. Starting recording." : "Trackers ready. Starting broadcast.";
    const k = rows.filter((d) => ready(warmups[d.device_id])).length;
    const bad = rows
      .filter((d) => !ready(warmups[d.device_id]))
      .map((d) => {
        const word = linkWord(devices.liveStates[d.device_id]?.link);
        return word ? `; ${d.label || d.name}: ${word}` : "";
      })
      .join("");
    return `${k} of ${rows.length} tracker${rows.length === 1 ? "" : "s"} ready${bad}`;
  });
  toasts.announce("status", () => statusText);

  // Escape undoes the starting Enter (nothing recorded yet); never under an open dialog, which handles its own Escape.
  function onKeydown(e: KeyboardEvent) {
    if (e.key !== "Escape" || recorder.runScreen !== "preparing") return;
    if (document.querySelector('dialog[open]')) return;
    recorder.cancelStartSession();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<!-- Top-anchored in the start card's frame: Start keeps the card's top still, a row wrapping to its reason moves only what is below. -->
<PinnedActions
  frame="h-full flex justify-center items-start p-6 bg-slate-50/50 select-none"
  label="Preparing session"
  class="w-full max-h-full max-w-sm bg-white border border-slate-200/80 shadow-xl shadow-slate-200/40 rounded-2xl"
  body="px-7 pt-7 pb-4 text-center space-y-6"
  footer="px-7 pt-2 pb-7"
>

    <!-- Shown as typed, not upper-cased: the last look at the participant ID before data is written. -->
    <div class="flex items-center justify-center gap-1.5 text-[11px] font-medium text-slate-400 tracking-wide">
      <span class="text-slate-700 font-semibold font-mono">{recorder.sessionLabel || "Session"}</span>
      {#if profiles.activeProfile}
        <span class="text-slate-300">·</span>
        <span class="truncate max-w-[160px] text-slate-500">{profiles.activeProfile.name}</span>
      {/if}
    </div>

    <div class="py-2">
      <div class="relative w-14 h-14 mx-auto flex items-center justify-center">
        {#if allReady}
          <div
            in:scale={{ duration: 250, start: 0.8, easing: cubicOut }}
            out:fade={{ duration: 150 }}
            class="w-14 h-14 rounded-full bg-emerald-50 text-emerald-600 flex items-center justify-center ring-4 ring-emerald-500/10 transition-all duration-300"
          >
            <svg class="w-6 h-6" fill="none" stroke="currentColor" stroke-width="2.5" viewBox="0 0 24 24">
              <path stroke-linecap="round" stroke-linejoin="round" d="M5 13l4 4L19 7" />
            </svg>
          </div>
        {:else}
          <div
            in:fade={{ duration: 200 }}
            out:fade={{ duration: 150 }}
            class="relative w-14 h-14 rounded-full bg-slate-50 border border-slate-200/80 flex items-center justify-center shadow-xs"
          >
            <svg data-wait class="w-6 h-6 text-slate-700 animate-spin" fill="none" viewBox="0 0 24 24">
              <circle class="opacity-15" cx="12" cy="12" r="9" stroke="currentColor" stroke-width="2.5"></circle>
              <path class="opacity-80" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" d="M12 3a9 9 0 019 9"></path>
            </svg>
          </div>
        {/if}
      </div>

      <h1 class="text-base font-semibold text-slate-900 tracking-tight mt-4">
        {recorder.cancellingStart ? "Cancelling…" : allReady ? "Trackers ready" : "Preparing session"}
      </h1>
      <p class="text-xs text-slate-500 mt-1 max-w-xs mx-auto leading-relaxed">
        {allReady
          ? `Receiving gaze and video. ${devices.records ? "Starting recording" : "Starting broadcast"}...`
          : "Waiting for the first gaze sample and video frame..."}
      </p>
    </div>

    {#if rows.length > 0}
      <div>
      <div class="bg-slate-50/80 rounded-xl p-2 border border-slate-200/60 divide-y divide-slate-100">
        {#each rows as device (device.device_id)}
          {@const w = warmups[device.device_id]}
          {@const isReady = ready(w)}
          <div class="flex items-center justify-between gap-3 px-3 py-2 text-xs" data-warmup-row>
            <!-- shrink-0: a wrapping fault must not squeeze the name it belongs to. -->
            <span class="font-medium text-slate-700 truncate max-w-[180px] shrink-0" data-warmup-name>
              {device.label || device.name}
            </span>
            <div class="flex items-center gap-1.5 min-w-0">
              {#if isReady}
                <svg class="shrink-0 w-1.5 h-1.5 {TONE.icon.ok}" data-tone="ok" data-tone-role="icon" data-warmup-dot viewBox="0 0 8 8" aria-hidden="true"><circle cx="4" cy="4" r="4" fill="currentColor" /></svg>
                <span class="text-[11px] font-medium {TONE.text.ok}" data-tone="ok" data-tone-role="text" data-warmup-word>Ready</span>
              {:else}
                {@const wait = waitOf(device, w)}
                <svg class="shrink-0 w-1.5 h-1.5 {TONE.icon[wait.tone]}" data-tone={wait.tone} data-tone-role="icon" data-warmup-dot viewBox="0 0 8 8" aria-hidden="true"><circle cx="4" cy="4" r="4" fill="currentColor" /></svg>
                <!-- A fault wraps: its reason is the only one on this screen (no toast for link lines). -->
                <span class="text-[11px] font-medium {wait.tone === 'bad' ? 'min-w-0 break-words text-right' : 'truncate'} {TONE.text[wait.tone]}" data-tone={wait.tone} data-tone-role="text" data-warmup-word title={wait.tone === "bad" ? undefined : wait.word}>{wait.word}</span>
              {/if}
            </div>
          </div>
        {/each}
      </div>
      <!-- Untoned: the row carries the fault; this names what to check. Under the rows so it scrolls with them. -->
      {#if recovering}
        <p data-warmup-remedy class="mt-1 px-3 text-left text-[11px] text-slate-500">{LINK_REMEDY}</p>
      {/if}
      </div>
    {/if}

  {#snippet actions()}
    <div class="flex items-center justify-between">
      <span class="text-[11px] font-mono text-slate-400 tabular-nums">
        {#if recorder.connectElapsedS > 0 && timeoutS != null}
          <span title="Start gives up and names the tracker it waited for after {timeoutS} s">{recorder.connectElapsedS} s of {timeoutS} s</span>
        {/if}
      </span>

      <!-- Always on: the backend refuses to open a recording of a cancelled start. -->
      <button
        onclick={() => recorder.cancelStartSession()}
        aria-disabled={recorder.cancellingStart ? "true" : undefined}
        class="text-xs font-medium text-slate-600 hover:text-slate-800 py-1.5 px-3 rounded-lg hover:bg-slate-100 transition-colors cursor-pointer aria-disabled:cursor-default aria-disabled:hover:bg-transparent aria-disabled:hover:text-slate-600 aria-disabled:opacity-60"
      >
        {#if recorder.cancellingStart}
          Cancelling…
        {:else}
          Cancel <span class="text-[11px] font-normal opacity-70 ml-0.5">Esc</span>
        {/if}
      </button>
    </div>
  {/snippet}
</PinnedActions>
