<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import SurfaceCard from "$lib/profiles/SurfaceCard.svelte";
  import { aspectLabel } from "./tag-layout";
  import type { ProfileWizard } from "./wizard.svelte";

  let { wizard }: { wizard: ProfileWizard } = $props();
</script>

{#if profiles.draft}
  <header class="space-y-1">
    <h3 class="text-base font-semibold text-slate-800">Surfaces</h3>
    <ul class="text-[12px] text-slate-500 leading-relaxed list-disc pl-5 space-y-0.5">
      <li>One surface per flat area the participant looks at (monitor, poster, map).</li>
      <li>Enter the visible stimulus area in millimetres.</li>
      <li>The order sets each surface's index in live gaze, from 0.</li>
    </ul>
  </header>

  <div class="pt-2 space-y-2">
  {#each wizard.surfaces as s, i (i)}
  <SurfaceCard
    index={i}
    surface={s}
    expanded={wizard.isOpen(i)}
    ok={wizard.okAt(["size"], i)}
    problem={wizard.maxVisitedStep > 2 && !wizard.okAt(["size"], i)}
    ontoggle={() => wizard.toggleSurface(i)}
    onremove={wizard.surfaces.length > 1 ? () => wizard.removeSurface(i) : undefined}
    onmoveup={i > 0 ? () => wizard.moveSurface(i, -1) : undefined}
    onmovedown={i < wizard.surfaces.length - 1 ? () => wizard.moveSurface(i, 1) : undefined}
    removeArmed={wizard.pendingRemove === i}
  >
  <div class="space-y-2">
    <label class="block">
      <SectionLabel as="span">Name</SectionLabel>
      <input
        type="text"
        bind:value={profiles.draft.surfaces[wizard.sel].name}
        placeholder="e.g. Left monitor"
        class="mt-1 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <div class="grid grid-cols-2 gap-2">
      <label class="block">
        <SectionLabel as="span">Width</SectionLabel>
        <div class="relative mt-1">
          <input
            type="number"
            min="1"
            max="9999"
            step="any"
            bind:value={profiles.draft.surfaces[wizard.sel].width_mm}
            class="w-full bg-white border border-slate-300 rounded px-2 py-1.5 pr-9 text-xs text-slate-800 focus:border-brand"
          />
          <span
            class="absolute right-2 top-1/2 -translate-y-1/2 text-[10px] text-slate-500 font-mono"
            >mm</span
          >
        </div>
      </label>
      <label class="block">
        <SectionLabel as="span">Height</SectionLabel>
        <div class="relative mt-1">
          <input
            type="number"
            min="1"
            max="9999"
            step="any"
            bind:value={profiles.draft.surfaces[wizard.sel].height_mm}
            class="w-full bg-white border border-slate-300 rounded px-2 py-1.5 pr-9 text-xs text-slate-800 focus:border-brand"
          />
          <span
            class="absolute right-2 top-1/2 -translate-y-1/2 text-[10px] text-slate-500 font-mono"
            >mm</span
          >
        </div>
      </label>
    </div>
    <p class="text-[10px] text-slate-500 font-mono">
      Aspect: {aspectLabel(wizard.widthMm, wizard.heightMm)}
    </p>
    {#if wizard.widthMm > 0 && wizard.heightMm > 0 && Math.max(wizard.widthMm, wizard.heightMm) < 100}
      <!-- A monitor typed in centimetres (53 × 30) is a valid size and would be accepted; only the units give it away. -->
      <p class="text-[10px] text-amber-700">
        Under 10 cm: check these are millimetres.
      </p>
    {/if}
  </div>
  </SurfaceCard>
  {/each}
  <!-- A disabled Next always says why; a sentence on a surface opens its card. -->
  {#each wizard.problemsOf(["surfaces", "size"]) as p}
    {#if p.surface !== null}
      {@const at = p.surface}
      <button
        type="button"
        onclick={() => wizard.selectSurface(at)}
        class="block text-left text-[11px] text-rose-600 hover:underline"
        >{p.sentence}</button
      >
    {:else}
      <p class="text-[11px] text-rose-600">{p.sentence}</p>
    {/if}
  {/each}
  {#if wizard.movedValidationNote}
    <p class="text-[11px] text-amber-700">{wizard.movedValidationNote}</p>
  {/if}
  <!-- Shown until the first check says the limit: Create waits on the check anyway. -->
  {#if !wizard.limits || wizard.surfaces.length < wizard.limits.max_surfaces}
    <button
      type="button"
      onclick={() => wizard.addSurface()}
      class="w-full rounded-lg border border-dashed border-slate-300 py-2 text-[12px] font-medium text-slate-600 hover:border-brand hover:text-brand transition-colors"
      >+ Add surface</button
    >
  {/if}
  </div>

  <!-- Measurement tip: a credit-card reference for piloting without a ruler. -->
  <div class="pt-2">
    <div
      class="flex items-start gap-3 rounded-md border border-slate-200 bg-slate-50 p-3"
    >
      <svg
        class="shrink-0 w-14 h-10 text-slate-400"
        viewBox="0 0 70 50"
        fill="none"
        aria-hidden="true"
      >
        <rect
          x="6"
          y="9"
          width="42"
          height="28"
          rx="2.5"
          stroke="currentColor"
          stroke-width="1.5"
          fill="white"
        />
        <line
          x1="11"
          y1="17"
          x2="20"
          y2="17"
          stroke="currentColor"
          stroke-width="1"
          opacity="0.6"
        />
        <rect
          x="11"
          y="22"
          width="14"
          height="5"
          rx="0.8"
          fill="currentColor"
          opacity="0.2"
        />
        <line
          x1="53"
          y1="9"
          x2="57"
          y2="9"
          stroke="currentColor"
          stroke-width="1"
        />
        <line
          x1="53"
          y1="37"
          x2="57"
          y2="37"
          stroke="currentColor"
          stroke-width="1"
        />
        <line
          x1="55"
          y1="9"
          x2="55"
          y2="37"
          stroke="currentColor"
          stroke-width="1"
        />
        <text
          x="60"
          y="26"
          font-size="8"
          font-family="ui-monospace, monospace"
          fill="currentColor">54 mm</text
        >
      </svg>
      <div class="min-w-0 flex-1">
        <p
          class="text-[11px] text-slate-700 font-medium leading-snug"
        >
          How to measure
        </p>
        <p class="text-[11px] text-slate-500 leading-relaxed mt-0.5">
          Without a ruler: the short side of an ID or bank card is 54 mm.
        </p>
        <div
          class="mt-1.5 flex items-center gap-1 text-[11px] text-slate-500"
        >
          <input
            type="text"
            bind:value={wizard.pilotingCards}
            onblur={() => {
              const parsed = parseFloat(wizard.pilotingCards);
              if (!isNaN(parsed)) {
                wizard.pilotingCards = parsed.toFixed(2);
              } else {
                wizard.pilotingCards = "0.00";
              }
            }}
            aria-label="Number of card short sides"
            class="w-12 bg-white border border-slate-300 rounded px-1.5 py-0.5 text-center font-mono text-[10px] text-slate-800 focus:border-brand"
          />
          <span class="text-slate-500">
            x 54 = {((parseFloat(wizard.pilotingCards) || 0) * 54).toFixed(
              2,
            )} mm</span
          >
        </div>
      </div>
    </div>
  </div>
{/if}
