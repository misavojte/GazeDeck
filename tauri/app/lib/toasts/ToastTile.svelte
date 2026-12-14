<script lang="ts">
  import type { Toast } from "$lib/toasts/toast-queue";
  import type { Snippet } from "svelte";
  import type { HTMLButtonAttributes } from "svelte/elements";
  import { LEVEL_TONE, TONE } from "$lib/tone";
  import { toasts } from "$lib/toasts/toasts.svelte";

  // One tile for float stack, top-bar line and the line's list. It owns the look (tone, border, radius) and data
  // attributes; `class` only lays it out. It holds every toast's expiry under pointer or keyboard focus
  // (WCAG 2.2.1) as two holders, so one ending never ends the other.
  type Place = "float" | "line" | "list";

  let {
    toast,
    place,
    fresh = false,
    class: layout = "",
    ref = $bindable(),
    children,
    ...rest
  }: {
    toast: Toast;
    place: Place;
    /** Plays the slide-in (new to the float stack). */
    fresh?: boolean;
    class?: string;
    ref?: HTMLButtonElement;
    children: Snippet;
  } & Omit<HTMLButtonAttributes, "class" | "children" | "onpointerenter" | "onpointerleave" | "onfocus" | "onblur"> = $props();

  const hover = {};
  const focus = {};
  // Keyboard focus only: Chromium focuses a clicked button, which would freeze expiry until a click elsewhere.
  function onFocus(e: FocusEvent) {
    if ((e.currentTarget as HTMLElement).matches(":focus-visible")) toasts.holdToasts(focus, true);
  }
  // A tile removed under pointer or focus fires no leave or blur.
  $effect(() => () => {
    toasts.holdToasts(hover, false);
    toasts.holdToasts(focus, false);
  });

  // Float radius is larger; the line and list match the top bar. Their rings are inset (the line sits 2.5 px under
  // the window top, and a list row at the list's edge is clipped).
  const PLACE: Record<Place, string> = {
    float: "rounded-lg",
    line: "rounded-md [--focus-offset:-2px]",
    list: "rounded-md [--focus-offset:-2px]",
  };
</script>

<button
  bind:this={ref}
  {...rest}
  onpointerenter={() => toasts.holdToasts(hover, true)}
  onpointerleave={() => toasts.holdToasts(hover, false)}
  onfocus={onFocus}
  onblur={() => toasts.holdToasts(focus, false)}
  data-toast
  data-toast-place={place}
  data-level={toast.level}
  data-tone={LEVEL_TONE[toast.level]}
  data-tone-role="tile"
  class="text-left border font-medium cursor-pointer {PLACE[place]} {layout} {TONE.tile[LEVEL_TONE[toast.level]]}"
  class:animate-slide-in={fresh}
>
  {@render children()}
</button>

<style>
  @keyframes slide-in {
    from { opacity: 0; transform: translateX(16px); }
    to   { opacity: 1; transform: translateX(0); }
  }
  .animate-slide-in { animation: slide-in 0.2s ease-out; }
</style>
