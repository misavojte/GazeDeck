<script lang="ts">
  import { profiles } from "$lib/profiles/profiles.svelte";
  import StudySwitch from "./StudySwitch.svelte";
  import type { ProfileWizard } from "./wizard.svelte";

  let { wizard }: { wizard: ProfileWizard } = $props();
</script>

{#if profiles.draft}
  <header class="space-y-1">
    <h3 class="text-base font-semibold text-slate-800">
      WebSocket broadcasting
    </h3>
  </header>
  <StudySwitch
    bind:checked={profiles.draft.record_evidence}
    label="Record each session"
    hint="Saves gaze, surface poses, scene video and validations."
    testid="record-evidence"
    offTestid="record-evidence-off"
  >
    {#snippet off()}
      <ul class="list-disc pl-4 space-y-0.5">
        <li>Sessions only broadcast gaze; nothing is saved.</li>
        <li>The command line's record refuses this profile.</li>
      </ul>
    {/snippet}
  </StudySwitch>
  <header class="space-y-1 pt-2">
    <ul class="text-[12px] text-slate-500 leading-relaxed list-disc pl-5 space-y-0.5">
      <li>Gaze streams to programs on this WebSocket (protocol gazedeck-gaze/1).</li>
      <li>The first message is a JSON hello naming the surfaces and every field; read fields by name, not by offset.</li>
      <li>Then one binary message per sample: x_norm and y_norm run 0 to 1 across each surface; status 1 means projected.</li>
      <li>It listens while this profile is active, so a program can connect before the session starts.</li>
      <li>Gaze can jump during a blink: require a dwell longer than a blink before acting.</li>
    </ul>
  </header>
  <div class="grid grid-cols-2 gap-2 pt-2">
    <label class="block">
      <span class="text-[10px] text-slate-500">Host</span>
      <input
        type="text"
        bind:value={profiles.draft.bcast_host}
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs font-mono text-slate-800 focus:border-brand"
      />
      <span class="block mt-1 text-[10px] text-slate-500">
        0.0.0.0 only if the experiment runs on another computer.
      </span>
    </label>
    <label class="block">
      <span class="text-[10px] text-slate-500">Port</span>
      <input
        type="number"
        min={wizard.limits?.min_port}
        max={wizard.limits?.max_port}
        bind:value={profiles.draft.bcast_port}
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs font-mono text-slate-800 focus:border-brand"
      />
    </label>
  </div>
  {#each wizard.problemsOf(["broadcast"]) as p}
    <p class="text-[11px] text-rose-600">{p.sentence}</p>
  {/each}
{/if}
