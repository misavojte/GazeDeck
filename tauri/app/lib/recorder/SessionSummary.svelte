<script lang="ts">
  import { recorder } from "$lib/recorder/recorder.svelte";
  import { sessions } from "$lib/sessions/sessions.svelte";
  import PinnedActions from "$lib/recorder/PinnedActions.svelte";
  import QualityBadge, { QUALITY_TONE } from "$lib/sessions/QualityBadge.svelte";
  import QualityReasons from "$lib/sessions/QualityReasons.svelte";
  import { TONE } from "$lib/tone";

  const quality = $derived(recorder.savedQuality);
  const untimed = $derived(recorder.savedUntimed);
  // The backend's word alone judges the recording; no word, no verdict.
  const tone = $derived(quality ? QUALITY_TONE[quality.word] : "neutral");
</script>

<!-- The summary scrolls in a short window, the next-session button stays. The scroller spans the window (wheel works over
     the margins, the shadow is not clipped); the footer is the card's width (max-w-lg less px-5 a side) so its hairline ends where the card does. -->
<div class="h-full flex flex-col">
<PinnedActions
  class="w-full max-h-full"
  body="max-w-lg mx-auto px-5 pt-16 pb-4 flex flex-col items-center"
  footer="w-[calc(100%-2.5rem)] max-w-[29.5rem] mx-auto pt-2 pb-8 space-y-3"
  fade="from-slate-100"
  label="Session summary"
>
  <div class="w-14 h-14 rounded-full {TONE.well[tone]} flex items-center justify-center mb-5" data-tone={tone} data-tone-role="well" data-saved-well>
    {#if tone === "ok"}
      <svg class="w-7 h-7" fill="currentColor" viewBox="0 0 20 20" aria-hidden="true" data-glyph="tick">
        <path fill-rule="evenodd" d="M16.707 5.293a1 1 0 010 1.414l-8 8a1 1 0 01-1.414 0l-4-4a1 1 0 011.414-1.414L8 12.586l7.293-7.293a1 1 0 011.414 0z" clip-rule="evenodd"/>
      </svg>
    {:else}
      <svg class="w-7 h-7" fill="currentColor" viewBox="0 0 20 20" aria-hidden="true" data-glyph="exclamation">
        <path fill-rule="evenodd" d="M18 10a8 8 0 11-16 0 8 8 0 0116 0zm-8-5a1 1 0 00-1 1v4a1 1 0 102 0V6a1 1 0 00-1-1zm0 9a1 1 0 100-2 1 1 0 000 2z" clip-rule="evenodd"/>
      </svg>
    {/if}
  </div>

  <h1 class="text-lg font-medium text-slate-800 mb-3">Session saved</h1>
  <!-- The listing's verdict for the closed folder, as Analyse shows it. Reasons span the card's width, from its left edge. -->
  {#if recorder.savedClosed}
    <div class="w-full flex flex-col items-center mb-6" data-saved-quality>
      {#if quality}
        <QualityBadge word={quality.word} size="lg" />
        <QualityReasons q={quality} class="w-full text-left text-sm text-slate-700 mt-4" />
      {:else}
        <ul class="w-full text-left text-sm text-slate-700 space-y-1.5" data-saved-reasons>
          <li class="{TONE.text.warn} font-medium" data-tone="warn" data-tone-role="text" data-quality-unread>Quality not read: open this recording in Analyse.</li>
          {#each recorder.savedProblems as p, i (i)}<li data-saved-problem>{p}</li>{/each}
        </ul>
      {/if}
    </div>
  {/if}

  <div class="w-full bg-white rounded-xl px-(--card-pad-x) py-5 border-(length:--card-border) border-slate-200 shadow-sm mb-2 space-y-3 text-xs" data-saved-card data-card>
    <div class="flex justify-between">
      <span class="text-slate-500">Label</span>
      <span class="text-slate-800 font-mono font-medium">{recorder.savedLabel}</span>
    </div>
    <div class="flex justify-between">
      <span class="text-slate-500">Duration</span>
      <span class="text-slate-800 font-mono font-medium">{recorder.savedDuration}</span>
    </div>
    <div class="flex justify-between">
      <span class="text-slate-500" title="Every gaze sample the recording received, including any whose disk write failed">Gaze samples received</span>
      <span class="text-slate-800 font-mono font-medium">{recorder.savedGazeRows.toLocaleString()}</span>
    </div>
    <div class="flex justify-between">
      <span class="text-slate-500" title="One per detected video frame and surface: the surface's position, or why there was none">Surface pose attempts</span>
      <span class="text-slate-800 font-mono font-medium">{recorder.savedPoseRows.toLocaleString()}</span>
    </div>
    {#if untimed}
      <!-- A fact, not a verdict: the quality word judges the recording. -->
      <div class="flex justify-between gap-4" data-saved-timing>
        <span class="text-slate-500 shrink-0" title="Whether a validation's nodding step measured and corrected the gaze-to-video timing">Timing corrected</span>
        {#if untimed.length === 0}
          <span class="text-slate-800 font-medium">yes</span>
        {:else}
          <span class="text-slate-800 font-medium text-right" title="No usable nod on these trackers, so their gaze and video timing was not corrected">not on {untimed.join(", ")}</span>
        {/if}
      </div>
    {/if}
    <div class="flex justify-between">
      <span class="text-slate-500" title="Times a tracker's connection was lost while recording (the warning over the video). Those stretches may lack gaze or video.">{recorder.savedResumed ? "Connection losses since reload" : "Connection losses"}</span>
      {#if recorder.savedConnectionLosses > 0}
        <span class="{TONE.text.warn} font-mono font-medium" data-tone="warn" data-tone-role="text" data-saved-losses>{recorder.savedConnectionLosses}</span>
      {:else}
        <span class="text-slate-800 font-medium" data-saved-losses>none</span>
      {/if}
    </div>
    {#if recorder.savedDir}
      <div class="flex justify-between gap-4">
        <span class="text-slate-500 shrink-0">Output</span>
        <button
          onclick={() => sessions.openFolder(recorder.savedDir)}
          class="text-slate-500 font-mono text-[10px] text-right break-all underline decoration-slate-300 hover:decoration-slate-600 hover:text-slate-700"
          title="Open the session folder"
        >{recorder.savedDir}</button>
      </div>
    {/if}
    <p class="text-slate-500 leading-relaxed pt-3 border-t border-slate-100">
      Saved: gaze on the surface (mm and 0 to 1), surface poses, the scene video as received, validations.
      The tracker's own recording was not started.
    </p>
  </div>

  {#snippet actions()}
    <button
      onclick={() => recorder.newSession()}
      class="w-full py-4 rounded-xl font-medium text-base bg-brand hover:bg-brand-dark text-white shadow-md shadow-brand/20 active:scale-[0.98] transition-all"
    >
      Start New Session
      {#if recorder.nextSessionLabel.trim()}
        <span class="font-mono text-sm ml-1">{recorder.nextSessionLabel}</span>
      {/if}
    </button>

  {/snippet}
</PinnedActions>
</div>

