<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import SurfaceCard from "$lib/profiles/SurfaceCard.svelte";
  import { surfaceInSentence } from "$lib/profiles/surfaces";
  import Notice from "$lib/ui/Notice.svelte";
  import { TONE } from "$lib/tone";
  import { DEFAULT_ACCURACY_THRESHOLD_DEG } from "$lib/types";
  import StudySwitch from "./StudySwitch.svelte";
  import { mm } from "./tag-layout";
  import type { ProfileWizard } from "./wizard.svelte";

  let { wizard }: { wizard: ProfileWizard } = $props();
</script>

<header class="space-y-1">
  <h3 class="text-base font-semibold text-slate-800">
    Validation targets
  </h3>
</header>

<!-- Validation switch first. Off hides target editing; targets stay in the draft, so switching on restores them. -->
{#if profiles.draft}
  <StudySwitch
    bind:checked={profiles.draft.validation_enabled}
    label="Validation"
    hint="Checks accuracy and corrects timing, per tracker."
    testid="validation-enabled"
    offTestid="validation-off"
  >
    {#snippet off()}
      <ul class="list-disc pl-4 space-y-0.5">
        <li>Accuracy is not checked and timing is not corrected.</li>
        <li>Recordings note that validation was off.</li>
      </ul>
    {/snippet}
  </StudySwitch>
{/if}

{#if profiles.draft?.validation_enabled !== false}
<header class="space-y-1">
  <ul class="text-[12px] text-slate-500 leading-relaxed list-disc pl-5 space-y-0.5">
    <li>Points the participant looks at during validation; accuracy is reported in degrees.</li>
  </ul>
  <Notice tone="warn">
    <p class="text-[12px]">
      Mark these points on the real surface (dots or stickers), to the millimetre.
    </p>
  </Notice>
  {#if wizard.surfaces.length > 1}
    <ul class="text-[12px] text-slate-500 leading-relaxed list-disc pl-5">
      <li>Validation runs on one surface: the one participants look at most.</li>
    </ul>
  {/if}
</header>

<div class="space-y-2">
{#each wizard.surfaces as s, i (i)}
<SurfaceCard
  index={i}
  surface={s}
  expanded={wizard.isOpen(i)}
  ok={wizard.okAt(["targets"], i)}
  ontoggle={() => wizard.toggleSurface(i)}
>
  {#snippet aside()}
    {#if wizard.surfaces.length > 1}
      <label class="flex items-center gap-1 text-[11px] text-slate-600 cursor-pointer whitespace-nowrap">
        <input
          type="radio"
          name="validation-surface"
          checked={i === wizard.vIdx}
          onclick={(e) => { if (i !== wizard.vIdx) { e.preventDefault(); wizard.setValidationSurface(i); } }}
          aria-label="Validate on {s.name || `Surface ${i + 1}`}"
          class="accent-slate-700"
        />
        Validate here
      </label>
    {/if}
  {/snippet}
{#if wizard.pendingValidation === i}
  {@const losing = wizard.surfaces[wizard.vIdx]?.validation_targets?.length ?? 0}
  <Notice tone="warn">
    <div class="text-[11px] space-y-1.5">
      <p>
        Move validation to {surfaceInSentence(s.name, "this surface")}?
        {losing === 1 ? "The target" : `The ${losing} targets`} on
        {surfaceInSentence(wizard.surfaces[wizard.vIdx]?.name, "the current surface")} will be removed.
      </p>
      <div class="flex gap-2">
        <!-- The one toned button (warn action, >= 4.5:1 at rest and hovered); Keep is an achromatic secondary. -->
        <button type="button" onclick={() => wizard.setValidationSurface(i)}
          data-tone="warn" data-tone-role="action"
          class="px-2 py-0.5 rounded font-medium {TONE.action.warn}">Move validation</button>
        <button type="button" onclick={() => (wizard.pendingValidation = null)}
          class="px-2 py-0.5 rounded bg-white border border-slate-300 text-slate-700 hover:border-slate-400">Keep it where it is</button>
      </div>
    </div>
  </Notice>
{/if}
{#if i !== wizard.vIdx}
  <p class="text-[11px] text-slate-500 leading-relaxed">
    Not used for validation.
  </p>
{:else}
<!-- Presets. Auto recomputes the size-appropriate default (1 / 5-cross / 9-grid) via `compute_default_validation_targets`. -->
<div class="pt-2 space-y-2">
  <SectionLabel as="div">Presets</SectionLabel>
  <div class="flex flex-wrap gap-2">
    <button
      onclick={() => wizard.applyPreset("1")}
      class="px-3 py-1.5 text-[11px] font-medium text-slate-700 bg-slate-100 hover:bg-slate-200 rounded transition-colors"
      >1 center</button
    >
    <button
      onclick={() => wizard.applyPreset("5")}
      class="px-3 py-1.5 text-[11px] font-medium text-slate-700 bg-slate-100 hover:bg-slate-200 rounded transition-colors"
      >5-cross</button
    >
    <button
      onclick={() => wizard.applyPreset("9")}
      class="px-3 py-1.5 text-[11px] font-medium text-slate-700 bg-slate-100 hover:bg-slate-200 rounded transition-colors"
      >9-grid</button
    >
    <button
      onclick={() => wizard.applyPreset("auto")}
      class="px-3 py-1.5 text-[11px] font-medium text-slate-700 bg-slate-100 hover:bg-slate-200 rounded transition-colors"
      title="Pick the size-appropriate default for the current surface"
      >Auto from size</button
    >
  </div>
</div>

<!-- Manual entry, one target at a time; labels are auto-assigned by `relabel()`. -->
<div class="space-y-2 pt-2">

  <div class="grid grid-cols-[1fr_1fr_auto] gap-2 items-end">
    <label class="block">
      <span class="text-[10px] text-slate-500">X (mm)</span>
      <input
        type="number"
        min="0"
        max={wizard.widthMm}
        step="any"
        bind:value={wizard.newTargetXmm}
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <label class="block">
      <span class="text-[10px] text-slate-500">Y (mm)</span>
      <input
        type="number"
        min="0"
        max={wizard.heightMm}
        step="any"
        bind:value={wizard.newTargetYmm}
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <button
      onclick={() => wizard.addTarget()}
      disabled={wizard.limits !== null && wizard.targetCount >= wizard.limits.max_targets}
      class="h-[30px] px-3 bg-brand hover:bg-brand-dark text-white rounded text-[11px] font-medium transition-colors shadow-sm shadow-brand/10 disabled:opacity-40 disabled:cursor-not-allowed whitespace-nowrap"
      >Add target</button
    >
  </div>
  {#if wizard.targetAddError}
    <p class="text-[11px] text-rose-600">{wizard.targetAddError}</p>
  {/if}
  {#if wizard.targetsOnTags.length > 0}
    <!-- Warned, not blocked: a fatal check would stop an already-saved profile loading instead of prompting a quick fix. -->
    <p class="text-[11px] text-amber-600">
      {wizard.targetsOnTags.join(", ")}: marking it would break the tag. Move the target or use Auto.
    </p>
  {/if}
</div>

<!-- Pass threshold for the live result view. -->
<div class="space-y-1 pt-2">
  <label class="block max-w-[240px]">
    <span class="text-[10px] text-slate-500"
      >Accuracy threshold (°)</span
    >
    <input
      type="number"
      min="0.1"
      step="0.1"
      value={wizard.surface?.validation_accuracy_threshold_deg ?? DEFAULT_ACCURACY_THRESHOLD_DEG}
      oninput={(e) => {
        if (!profiles.draft) return;
        const v = parseFloat((e.target as HTMLInputElement).value);
        profiles.draft.surfaces[wizard.sel].validation_accuracy_threshold_deg =
          Number.isFinite(v) ? v : null;
      }}
      class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
    />
  </label>
  <p class="text-[11px] text-slate-500 leading-relaxed">
    Episodes with a median accuracy above it are flagged.
  </p>
</div>

{#if wizard.targetCount > 0}
  <div class="pt-3 space-y-1.5">
    <div class="flex items-baseline justify-between">
      <SectionLabel as="h4">Placed targets</SectionLabel>
      <span class="text-[10px] text-slate-400 font-mono"
        >{wizard.targetCount}{wizard.limits ? ` / ${wizard.limits.max_targets}` : ""}</span
      >
    </div>
    <div
      class="rounded-lg border border-slate-200 bg-white divide-y divide-slate-100 overflow-hidden"
    >
      {#each wizard.targets as t (t.label)}
        {@const xMm = t.x_norm * wizard.widthMm}
        {@const yMm = t.y_norm * wizard.heightMm}
        <div
          class="flex items-center justify-between text-[11px] px-3 py-1.5 font-mono"
        >
          <span class="text-slate-700 tabular-nums">
            {t.label}
            <span class="text-slate-400 ml-1">
              ({mm(xMm)}, {mm(yMm)}) mm
            </span>
          </span>
          <button
            onclick={() => wizard.removeTarget(t.label)}
            title="Remove target"
            aria-label="Remove target"
            class="text-slate-400 hover:text-rose-600 font-bold text-base leading-none"
            >×</button
          >
        </div>
      {/each}
    </div>
  </div>
{/if}

{#each wizard.problemsOf(["targets"], wizard.sel) as p}
  <p class="text-[11px] text-rose-600 pt-2">{p.sentence}</p>
{:else}
  {#if wizard.layoutReachMm !== null && wizard.closestPairMm !== null}
    <p class="text-[11px] text-slate-600 bg-slate-50 border border-slate-200 rounded px-2 py-1.5 mt-2 leading-relaxed">
      Works up to about {(wizard.layoutReachMm / 10).toFixed(0)} cm from the surface. Farther away, the closest targets ({wizard.closestPairMm.toFixed(0)} mm apart) can merge.
    </p>
  {/if}
{/each}
{#if wizard.surface && wizard.surface.validation_accuracy_threshold_deg !== null
  && wizard.surface.validation_accuracy_threshold_deg !== undefined
  && !(wizard.surface.validation_accuracy_threshold_deg > 0)}
  <p class="text-[11px] text-rose-600 pt-2">
    Accuracy threshold must be greater than 0°.
  </p>
{/if}
{/if}
</SurfaceCard>
{/each}
{#if wizard.movedValidationNote}
  <p class="text-[11px] text-amber-700">{wizard.movedValidationNote}</p>
{/if}
</div>
{/if}
