<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import SurfaceCard from "$lib/profiles/SurfaceCard.svelte";
  import { SEGMENT, TONE } from "$lib/tone";
  import { mm, px, py } from "./tag-layout";
  import type { ProfileWizard } from "./wizard.svelte";

  let { wizard }: { wizard: ProfileWizard } = $props();

  // Positions are mm from the surface top left, no pixel derivation: the field value is what the pipeline uses.
  const unitLabel = "mm";
  const TAG_MODES: [ProfileWizard["tagMode"], string][] = [
    ["auto", "Auto generate"],
    ["manual", "Manual"],
  ];
</script>

<header class="space-y-1">
  <h3 class="text-base font-semibold text-slate-800">Tag layout</h3>
  <ul class="text-[12px] text-slate-500 leading-relaxed list-disc pl-5 space-y-0.5">
    <li>Tag36h11 markers; positions in millimetres from the surface's top left.</li>
    <li>Use 4 or more per surface, so 3 stay in view when the head turns.</li>
    <li>Tags may sit outside the surface: left of or above it is negative.</li>
    {#if wizard.surfaces.length > 1}
      <li>A tag ID belongs to one surface only. Print each surface's tags with the IDs on its card.</li>
    {/if}
  </ul>
</header>

<div class="space-y-2">
{#each wizard.surfaces as s, i (i)}
<SurfaceCard
  index={i}
  surface={s}
  expanded={wizard.isOpen(i)}
  ok={wizard.tagsOk(i)}
  ontoggle={() => wizard.toggleSurface(i)}
>
<div class={SEGMENT.track} role="group" aria-label="Tag placement" data-segmented>
  {#each TAG_MODES as [id, name] (id)}
    {@const on = wizard.tagMode === id}
    <button type="button" onclick={() => (wizard.tagMode = id)} aria-pressed={on} class="{SEGMENT.item} {on ? SEGMENT.on : SEGMENT.off}">{name}</button>
  {/each}
</div>

{#if wizard.tagMode === "auto"}
  <div class="space-y-2 pt-2">
    <p class="text-[11px] text-slate-500 leading-relaxed">
      Generating replaces this surface's tags.
    </p>
    <div class="grid grid-cols-[1fr_1fr_1fr_auto] gap-2 items-end">
      <label class="block">
        <span class="text-[10px] text-slate-500">Tags</span>
        <select
          bind:value={wizard.genTagCount}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-[11px] text-slate-800 focus:border-brand"
        >
          <!-- Named by the corner left free (3L: bottom right, 3R: bottom left). -->
          <option value="3L">3, no bottom right</option>
          <option value="3R">3, no bottom left</option>
          <option value="4">4</option>
          <option value="6">6</option>
          <option value="8">8</option>
        </select>
      </label>
      <label class="block">
        <span class="text-[10px] text-slate-500">Start ID</span>
        <input
          type="number"
          min="0"
          max={wizard.limits?.max_tag_id}
          bind:value={wizard.genStartId}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <div></div>
      <div></div>

      <label class="block">
        <span class="text-[10px] text-slate-500"
          >Size ({unitLabel})</span
        >
        <input
          type="number"
          min="0"
          step="any"
          bind:value={wizard.genTagSize}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <label class="block">
        <span class="text-[10px] text-slate-500"
          >Margin Y ({unitLabel})</span
        >
        <input
          type="number"
          min="0"
          step="any"
          bind:value={wizard.genMarginY}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <label class="block">
        <span class="text-[10px] text-slate-500"
          >Margin X ({unitLabel})</span
        >
        <input
          type="number"
          min="0"
          step="any"
          bind:value={wizard.genMarginX}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <button
        onclick={() => wizard.generateTags()}
        disabled={wizard.genProblem !== null}
        class="h-[30px] px-3 bg-brand hover:bg-brand-dark text-white rounded text-[11px] font-medium transition-colors shadow-sm shadow-brand/10 disabled:opacity-40 disabled:cursor-not-allowed whitespace-nowrap"
        >Generate</button
      >
    </div>
    {#if wizard.genProblem}
      <p class="text-[10px] text-rose-600">{wizard.genProblem}</p>
    {/if}
    {#if wizard.genMarginWarning}
      <p class="text-[10px] {TONE.text.warn}" data-tone="warn" data-tone-role="text">{wizard.genMarginWarning}</p>
    {/if}
  </div>
{:else}
  <div class="space-y-2 pt-2">

    <div
      class="grid grid-cols-[60px_1fr_1fr_1fr_auto] gap-2 items-end"
    >
      <label class="block">
        <span class="text-[10px] text-slate-500">ID</span>
        <input
          type="number"
          min="0"
          max={wizard.limits?.max_tag_id}
          bind:value={wizard.newTagId}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <label class="block">
        <span class="text-[10px] text-slate-500"
          >X ({unitLabel})</span
        >
        <input
          type="number"
          step="any"
          bind:value={wizard.newTagX}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <label class="block">
        <span class="text-[10px] text-slate-500"
          >Y ({unitLabel})</span
        >
        <input
          type="number"
          step="any"
          bind:value={wizard.newTagY}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <label class="block">
        <span class="text-[10px] text-slate-500"
          >Size ({unitLabel})</span
        >
        <input
          type="number"
          min="0"
          step="any"
          bind:value={wizard.newTagSize}
          class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
        />
      </label>
      <!-- The same ID overwrites that tag's position, so the button says so. -->
      <button
        onclick={() => wizard.addTag()}
        class="h-[30px] px-3 bg-brand hover:bg-brand-dark text-white rounded text-[11px] font-medium transition-colors shadow-sm shadow-brand/10 whitespace-nowrap"
        >{String(wizard.newTagId) in (wizard.surface?.tag_layouts ?? {})
          ? `Replace tag ${wizard.newTagId}`
          : "Add tag"}</button
      >
    </div>
  </div>
{/if}

{#if wizard.tagCount > 0}
  <div class="pt-3 space-y-1.5">
    <div class="flex items-baseline justify-between">
      <SectionLabel as="h4">Placed tags</SectionLabel>
      <span class="text-[10px] text-slate-400 font-mono"
        >{wizard.tagCount}</span
      >
    </div>
    <div
      class="rounded-lg border border-slate-200 bg-white divide-y divide-slate-100 overflow-hidden"
    >
      {#each wizard.tagEntries as [id, corners]}
        {@const tlxMm = px(corners[0])}
        {@const tlyMm = py(corners[0])}
        {@const brxMm = px(corners[2])}
        {@const sizeMm = Math.abs(brxMm - tlxMm)}
        <div
          class="flex items-center justify-between text-[11px] px-3 py-1.5 font-mono"
        >
          <span class="text-slate-700 tabular-nums">
            #{id}
            <span class="text-slate-500 ml-1">
              ({mm(tlxMm)}, {mm(tlyMm)}) · {mm(sizeMm)}
              {unitLabel}
            </span>
          </span>
          <button
            onclick={() => wizard.removeTag(Number(id))}
            title="Remove tag"
            aria-label="Remove tag"
            class="text-slate-400 hover:text-rose-600 font-bold text-base leading-none"
            >×</button
          >
        </div>
      {/each}
    </div>
    {#if wizard.tagsShortOfQuiet.length > 0}
      <!-- Warned, not blocked: it depends on what lies beyond the edge, which the profile does not record. Measured: at a
           1.8 mm margin under a 3.375 mm quiet zone on a page inside a dark border, the four corner tags never decoded and
           the two surviving mid-edge tags were collinear: a pose passing both gates that puts gaze 3° out once the head turns. -->
      <p class="text-[11px] {TONE.text.warn} leading-relaxed" data-tone="warn" data-tone-role="text">
        Tag {wizard.tagsShortOfQuiet.join(", ")}: its white border runs past the surface edge. It will not decode unless the surround is light.
      </p>
    {/if}
  </div>
{/if}
{#each wizard.problemsOf(["tags"], i) as p}
  <p class="text-[11px] text-rose-600">{p.sentence}</p>
{/each}
</SurfaceCard>
{/each}
<!-- Problems of a closed card, such as a shared tag the app names on the later surface: each opens its card. -->
{#each wizard.problemsOf(["tags"]).filter((p) => p.surface !== null && !wizard.isOpen(p.surface)) as p}
  {@const at = p.surface ?? 0}
  <button
    type="button"
    onclick={() => wizard.selectSurface(at)}
    class="block text-left text-[11px] text-rose-600 hover:underline"
    >{p.sentence}</button
  >
{/each}
</div>
