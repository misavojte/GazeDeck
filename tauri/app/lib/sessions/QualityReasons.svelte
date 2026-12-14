<script lang="ts">
  import QualityBadge from "$lib/sessions/QualityBadge.svelte";
  import type { RecordingQuality } from "$lib/types";

  // A verdict's content, as the listing gives it: Analyse's row detail and the saved summary.
  // Per device only its word: its reasons repeat the recording-wide ones, and scoped reasons already name the device.
  let { q, class: cls = "" }: { q: RecordingQuality; class?: string } = $props();
</script>

<div class="space-y-3 {cls}">
  {#if q.devices.length > 1}
    <!-- Subgrid: the chips share one column whatever the names' lengths. -->
    <ul class="grid grid-cols-[max-content_max-content] gap-x-2 gap-y-1 items-baseline" aria-label="Quality per device" data-device-verdicts>
      {#each q.devices as d (d.device_id)}
        <li class="grid grid-cols-subgrid col-span-2 items-baseline" data-device-quality={d.device_id}><span>{d.device}:</span> <QualityBadge word={d.word} class="justify-self-start" /></li>
      {/each}
    </ul>
  {/if}
  <ul class="space-y-1" aria-label="Quality reasons" data-quality-reasons>
    {#each q.reasons as r, i (i)}<li>{r}</li>{/each}
  </ul>
</div>
