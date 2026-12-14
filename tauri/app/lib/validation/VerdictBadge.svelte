<script lang="ts">
  // The one display of a verdict (`validation::EpisodeVerdict`): fraction matched, a word per verdict, its tone. The
  // sentence is on hover, the word is in the text (accessible name). Self-contained colours keep AA contrast over any background.
  import type { EpisodeVerdict } from "$lib/types";
  import { verdictTitle, verdictTone, verdictWord } from "$lib/validation/episode-verdict";
  import { badgeClass } from "$lib/tone";

  // `class` places it in a list track.
  let { verdict, matched, total, class: cls = "" }: { verdict: EpisodeVerdict; matched: number; total: number; class?: string } = $props();

  const tone = $derived(verdictTone(verdict));
</script>

<span
  data-testid="verdict-badge"
  data-tone={tone}
  data-tone-role="badge"
  title={verdictTitle(verdict, matched, total)}
  class="shrink-0 whitespace-nowrap {badgeClass(tone)} {cls}"
>
  <!-- Fixed digit width in the chip's own face: a second family or weight would outrank the word. -->
  <span class="tabular-nums">{matched}/{total}</span>
  <span aria-hidden="true">·</span>
  <span>{verdictWord(verdict)}</span>
</span>
