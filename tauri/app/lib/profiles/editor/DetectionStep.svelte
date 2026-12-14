<script lang="ts">
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { TONE } from "$lib/tone";
  import type { ProfileWizard } from "./wizard.svelte";

  let { wizard }: { wizard: ProfileWizard } = $props();
</script>

{#if profiles.draft}
  <header class="space-y-2">
    <h3 class="text-base font-semibold text-slate-800">
      AprilTag detection
    </h3>
    <ul
      class="text-[12px] text-slate-500 leading-relaxed list-disc pl-5 space-y-0.5"
    >
      <li>The defaults suit most setups.</li>
      <li><span class="font-medium text-slate-700">Decimate</span>: higher is faster but misses small or distant tags. Lower it if tags are far away.</li>
      <li><span class="font-medium text-slate-700">Sharpen</span>: raise only if tags are missed in dim light.</li>
      <li><span class="font-medium text-slate-700">Threads</span>: little gain past 4.</li>
      <li><span class="font-medium text-slate-700">Max pose age</span>: a gaze sample this long after the newest surface position is dropped. 50 ms is the reference.</li>
      <li><span class="font-medium text-slate-700">Motion budget</span> (fixed): how far the head may turn while the last surface position is carried forward.</li>
    </ul>
  </header>
  <div class="grid grid-cols-5 gap-2 pt-2">
    <label class="block">
      <span class="text-[10px] text-slate-500">Decimate</span>
      <input
        type="number"
        min="0.5"
        max="4"
        step="0.5"
        bind:value={
          profiles.draft.detection_config.quad_decimate
        }
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <label class="block">
      <span class="text-[10px] text-slate-500">Sharpen</span>
      <input
        type="number"
        min="0"
        max="1"
        step="0.05"
        bind:value={
          profiles.draft.detection_config.decode_sharpening
        }
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <label class="block">
      <span class="text-[10px] text-slate-500">Threads</span>
      <input
        type="number"
        min="1"
        max="16"
        bind:value={profiles.draft.detection_config.nthreads}
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <label class="block">
      <span class="text-[10px] text-slate-500">Max pose age (ms)</span>
      <input
        type="number"
        min="5"
        max="500"
        step="5"
        bind:value={
          profiles.draft.detection_config.max_pose_age_ms
        }
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 focus:border-brand"
      />
    </label>
    <!-- Shown, not set: the rule above needs its number. -->
    <div class="block">
      <span class="text-[10px] text-slate-500">Motion budget</span>
      <div class="mt-0.5 w-full bg-slate-50 border border-slate-200 rounded px-2 py-1.5 text-xs text-slate-500">
        {profiles.draft.detection_config.motion_budget_deg}°
      </div>
    </div>
  </div>
  {#each wizard.problemsOf(["detection"]) as p}
    <p class="text-[11px] {TONE.text.bad}">{p.sentence}</p>
  {/each}
{/if}
