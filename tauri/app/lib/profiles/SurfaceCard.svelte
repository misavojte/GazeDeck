<script lang="ts">
  // One surface in the editor's Surfaces / Tags / Validation steps: a header (which surface, how far set up) and, expanded,
  // the step's form for it. At most one card is expanded; the header toggles it, so all can be folded.

  import type { Snippet } from "svelte";
  import type { Surface } from "$lib/types";

  let {
    index,
    surface,
    expanded,
    ok,
    problem = false,
    removeArmed = false,
    ontoggle,
    onremove,
    onmoveup,
    onmovedown,
    aside,
    children,
  }: {
    index: number;
    surface: Surface;
    expanded: boolean;
    /** Step complete for this surface (check on the badge); omitted read-only (the badge is then just the number). */
    ok?: boolean;
    /** The step was tried and this surface fails it. */
    problem?: boolean;
    /** Pressed once; the next press removes. */
    removeArmed?: boolean;
    /** Header click: expands a folded card, folds the expanded one. */
    ontoggle: () => void;
    /** Only where a surface may be removed (Surfaces step, > 1). */
    onremove?: () => void;
    /** Only where surfaces may be reordered (Surfaces step) and a neighbour exists. */
    onmoveup?: () => void;
    onmovedown?: () => void;
    /** Extra header control (the Validation step's radio). */
    aside?: Snippet;
    children?: Snippet;
  } = $props();

  let tagCount = $derived(Object.keys(surface.tag_layouts).length);
  /** The armed button says what goes with the surface. */
  let removeLabel = $derived.by(() => {
    const parts = [
      tagCount > 0 ? `${tagCount} tag${tagCount === 1 ? "" : "s"}` : null,
      (surface.validation_targets?.length ?? 0) > 0 ? "targets" : null,
    ].filter(Boolean);
    return parts.length > 0 ? `Remove, with its ${parts.join(" and ")}` : "Remove";
  });
  let summary = $derived(
    `index ${index} · ${surface.width_mm || 0} × ${surface.height_mm || 0} mm · ${tagCount} tag${tagCount === 1 ? "" : "s"}`
      + ((surface.validation_targets?.length ?? 0) > 0 ? " · validation" : ""),
  );
</script>

<section
  class="rounded-lg border bg-white transition-colors {expanded
    ? 'border-brand/40 shadow-sm'
    : 'border-slate-200 hover:border-slate-300'}"
>
  <div class="flex items-center gap-2 px-3 py-2">
    <button
      type="button"
      onclick={ontoggle}
      class="flex-1 min-w-0 flex items-center gap-2 text-left"
      aria-expanded={expanded}
    >
      <span
        class="shrink-0 w-5 h-5 rounded-full flex items-center justify-center text-[10px] font-semibold
          {problem ? 'bg-rose-500 text-white' : ok ? 'bg-emerald-500 text-white' : 'bg-slate-100 text-slate-500 border border-slate-300'}"
        >{problem ? "!" : ok ? "✓" : index + 1}</span
      >
      <span class="min-w-0">
        {#if surface.name.trim()}
          <span class="block text-[12px] font-medium text-slate-800 truncate">{surface.name}</span>
        {:else}
          <span class="block text-[12px] font-medium text-rose-600 italic truncate">Unnamed surface</span>
        {/if}
        <span class="block text-[10px] text-slate-500 font-mono truncate">{summary}</span>
      </span>
      <svg
        class="ml-auto shrink-0 w-3.5 h-3.5 text-slate-400 transition-transform {expanded ? 'rotate-180' : ''}"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        viewBox="0 0 24 24"
        aria-hidden="true"><path stroke-linecap="round" stroke-linejoin="round" d="M19 9l-7 7-7-7" /></svg
      >
    </button>
    {#if aside}{@render aside()}{/if}
    {#if onmoveup || onmovedown}
      <button
        type="button"
        onclick={onmoveup}
        disabled={!onmoveup}
        title="Move up"
        aria-label="Move {surface.name || `Surface ${index + 1}`} up"
        class="text-slate-400 hover:text-brand disabled:opacity-30 disabled:hover:text-slate-400 text-[11px] leading-none px-1"
        >▲</button
      >
      <button
        type="button"
        onclick={onmovedown}
        disabled={!onmovedown}
        title="Move down"
        aria-label="Move {surface.name || `Surface ${index + 1}`} down"
        class="text-slate-400 hover:text-brand disabled:opacity-30 disabled:hover:text-slate-400 text-[11px] leading-none px-1"
        >▼</button
      >
    {/if}
    {#if onremove}
      {#if removeArmed}
        <button
          type="button"
          onclick={onremove}
          class="px-2 py-0.5 rounded bg-rose-600 text-white text-[11px] font-medium whitespace-nowrap"
          >{removeLabel}</button
        >
      {:else}
        <button
          type="button"
          onclick={onremove}
          title="Remove surface"
          aria-label="Remove {surface.name || `Surface ${index + 1}`}"
          class="text-slate-400 hover:text-rose-600 font-bold text-base leading-none px-1"
          >×</button
        >
      {/if}
    {/if}
  </div>
  {#if expanded && children}
    <div class="px-3 pb-3 pt-1 border-t border-slate-100 space-y-3">
      {@render children()}
    </div>
  {/if}
</section>
