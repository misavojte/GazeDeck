<script lang="ts">
  // The one toned panel (note, caveat, warning). Colours only from `TONE.tile`; padding, radius and border are decided
  // here. Font size is inherited, no emphasis of its own. No live-region role (a panel already on screen is not
  // re-announced); its text is its whole accessible content (the glyph is hidden from assistive technology).
  import type { Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";
  import { TONE, type Tone } from "$lib/tone";

  // `class` only places it (margins, grid track). Other attributes pass through; `style` does not, so no inline colour bypasses `TONE.tile`.
  let {
    tone,
    glyph = false,
    class: cls = "",
    children,
    ...rest
  }: { tone: Tone; glyph?: boolean; class?: string; children: Snippet } & Omit<HTMLAttributes<HTMLDivElement>, "class" | "children" | "style"> = $props();
</script>

<div
  {...rest}
  data-notice
  data-tone={tone}
  data-tone-role="tile"
  data-card
  class="rounded-lg border-(length:--card-border) px-(--card-pad-x) py-2 leading-relaxed {glyph ? 'flex gap-2.5' : ''} {TONE.tile[tone]} {cls}"
>
  {#if glyph}
    <svg
      aria-hidden="true"
      focusable="false"
      data-tone={tone}
      data-tone-role="icon"
      class="w-4 h-4 shrink-0 mt-0.5 {TONE.icon[tone]}"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      viewBox="0 0 24 24"
    >
      <path stroke-linecap="round" stroke-linejoin="round" d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z" />
    </svg>
    <div class="min-w-0">{@render children()}</div>
  {:else}
    {@render children()}
  {/if}
</div>
