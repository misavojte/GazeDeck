<script lang="ts">
  // Every modal's header: title (+ subtitle), an optional "←" back, and the "X" that fully dismisses.
  // `back` is a narrower dismiss than `close`: it returns to the list the modal was opened from. Omit it where there is none.
  import type { Snippet } from "svelte";

  let {
    title,
    subtitle,
    icon,
    back,
    backLabel = "Back",
    close,
  }: {
    title: string;
    subtitle?: string;
    /** Small icon before the title. */
    icon?: Snippet;
    back?: () => void;
    /** The back button's `aria-label` and `title`. */
    backLabel?: string;
    close: () => void;
  } = $props();
</script>

<header
  class="px-5 py-4 border-b border-slate-100 flex items-center justify-between gap-3 bg-slate-50/50"
>
  <div class="min-w-0 flex items-center gap-2">
    {#if back}
      <button
        onclick={back}
        class="text-slate-400 hover:text-slate-700 p-1 -ml-1 rounded transition-colors shrink-0"
        aria-label={backLabel}
        title={backLabel}
      >
        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
          <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M15 19l-7-7 7-7" />
        </svg>
      </button>
    {/if}
    <div class="min-w-0">
      <h2 class="text-sm font-semibold text-slate-800 truncate flex items-center gap-2">
        {#if icon}{@render icon()}{/if}
        {title}
      </h2>
      {#if subtitle}
        <p class="text-[11px] text-slate-500 truncate">{subtitle}</p>
      {/if}
    </div>
  </div>
  <button
    onclick={close}
    class="text-slate-400 hover:text-slate-700 p-1 rounded transition-colors shrink-0"
    aria-label="Close"
  >
    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
      <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 18L18 6M6 6l12 12" />
    </svg>
  </button>
</header>
