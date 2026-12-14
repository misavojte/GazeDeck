<script lang="ts">
  // A study-level on/off panel (label, hint, switch on one row); switched off it turns warn-toned and lists what is lost, so the warning
  // sits with the control.
  import type { Snippet } from "svelte";
  import Notice from "$lib/ui/Notice.svelte";

  let {
    checked = $bindable(),
    label,
    hint,
    testid,
    offTestid,
    off,
  }: {
    checked: boolean;
    label: string;
    hint: string;
    testid: string;
    offTestid: string;
    off: Snippet;
  } = $props();
</script>

{#snippet row()}
  <label class="flex items-center gap-3 cursor-pointer">
    <span class="flex-1 min-w-0">
      <span class="block text-xs font-medium text-slate-800">{label}</span>
      <span class="block text-[11px] text-slate-500">{hint}</span>
    </span>
    <input type="checkbox" role="switch" bind:checked data-testid={testid} class="sr-only peer" />
    <span
      aria-hidden="true"
      class="relative h-5 w-9 shrink-0 rounded-full {checked ? 'bg-slate-700' : 'bg-slate-300'} peer-focus-visible:ring-2 peer-focus-visible:ring-slate-400 peer-focus-visible:ring-offset-1"
    >
      <span class="absolute top-0.5 left-0.5 h-4 w-4 rounded-full bg-white shadow-sm {checked ? 'translate-x-4' : ''}"></span>
    </span>
  </label>
{/snippet}

{#if checked}
  <!-- Same inset as the Notice it flips to: label and switch stay under the pointer. -->
  <div class="rounded-lg border-(length:--card-border) border-slate-200 bg-white px-(--card-pad-x) py-2" data-card>
    {@render row()}
  </div>
{:else}
  <Notice tone="warn" data-testid={offTestid}>
    {@render row()}
    <div class="mt-1.5 pt-1.5 border-t border-current/15 text-[11px]">
      {@render off()}
    </div>
  </Notice>
{/if}
