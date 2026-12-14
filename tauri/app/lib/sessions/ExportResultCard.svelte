<script lang="ts">
  import type { ExportCard } from "$lib/sessions/analysis.svelte";
  import Check from "$lib/ui/Check.svelte";
  import Notice from "$lib/ui/Notice.svelte";
  import { TONE, type Tone } from "$lib/tone";

  // Every export target's result: one headline form, one tone rule, one line form, so a target cannot drift.
  let {
    card,
    testid,
    el = $bindable(),
    openDir,
  }: { card: ExportCard | null; testid: string; el?: HTMLElement; openDir: (dir: string) => void } = $props();

  // One tone for the well and every line: a loss is amber while anything was written, rose only when nothing was.
  let tone: Tone = $derived(!card ? "ok" : card.complete + card.partial === 0 ? "bad" : card.losses.length + card.warnings.length > 0 ? "warn" : "ok");
  let lines = $derived(card ? [...card.losses.map((text) => ({ text, kind: "loss" })), ...card.warnings.map((text) => ({ text, kind: "warning" }))] : []);
</script>

<!-- Status region mounted empty before the first export: screen readers announce changes, often not a region inserted already filled. -->
<section class={card ? "bg-white rounded-xl border-(length:--card-border) border-slate-200 px-(--card-pad-x) py-4 flex gap-4" : "contents"} data-card={card || undefined} bind:this={el} data-testid={testid}>
  {#if card}
    <span class="w-9 h-9 rounded-full flex items-center justify-center shrink-0 {TONE.well[tone]}" data-tone={tone} data-tone-role="well">
      {#if tone === "ok"}<Check cls="w-4 h-4" />{:else}<span aria-hidden="true" class="font-bold">!</span>{/if}
    </span>
  {/if}
  <div class="min-w-0 space-y-1.5">
    <div class="space-y-1.5" role="status">
      {#if card}
        <!-- Total from the result: what Export sent, whatever the selection is now. -->
        <p class="text-xs text-slate-700">
          {card.complete} of {card.total} selected recording{card.total === 1 ? "" : "s"} exported{card.partial > 0 ? ` in full, ${card.partial} in part` : ""}{card.counts ? `, ${card.counts}` : ""}{#if card.dir}{@const dir = card.dir}, in
            <button
              type="button"
              onclick={() => openDir(dir)}
              class="font-mono text-slate-800 underline decoration-slate-300 hover:decoration-slate-600 break-all text-left"
              title="Open the export folder"
            >{dir}</button>{/if}
        </p>
        {#each lines as l, i (i)}
          <!-- A device error may carry an unbroken folder path. The card is each line's one site, no toast. -->
          <p class="text-[11px] break-words {TONE.text[tone]}" data-tone={tone} data-tone-role="text" data-testid="result-{l.kind}">{l.text}</p>
        {/each}
      {/if}
    </div>
    {#if card?.next}
      <Notice tone="neutral" class="text-[11px]">{card.next}</Notice>
    {/if}
  </div>
</section>
