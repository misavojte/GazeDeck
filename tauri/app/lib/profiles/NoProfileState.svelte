<script lang="ts">
  import { profiles } from "$lib/profiles/profiles.svelte";
  import Notice from "$lib/ui/Notice.svelte";

  let fileInput = $state<HTMLInputElement | null>(null);

  function triggerImport() {
    fileInput?.click();
  }

  async function onFileChosen(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = "";
    if (!file) return;
    const text = await file.text();
    await profiles.importProfileFromJson(text);
  }
</script>

{#if profiles.profiles.length === 0}
  <!-- First-time landing: no profile on disk. -->
  <div class="h-full flex items-center justify-center px-8 bg-slate-50">
    <div class="max-w-md text-center">
      <div class="w-14 h-14 mx-auto mb-5 rounded-xl bg-brand/10 text-brand flex items-center justify-center">
        <svg class="w-7 h-7" viewBox="0 0 48 48" fill="none" stroke="currentColor" stroke-width="1.5">
          <rect x="6" y="10" width="36" height="28" rx="2"/>
          <rect x="9" y="13" width="6" height="6" fill="currentColor" stroke="none" opacity="0.25"/>
          <rect x="33" y="13" width="6" height="6" fill="currentColor" stroke="none" opacity="0.25"/>
          <rect x="33" y="29" width="6" height="6" fill="currentColor" stroke="none" opacity="0.25"/>
          <rect x="9" y="29" width="6" height="6" fill="currentColor" stroke="none" opacity="0.25"/>
        </svg>
      </div>
      <h2 class="text-base font-semibold text-slate-800 mb-2">
        No profile. Create one to begin.
      </h2>
      <p class="text-[12px] text-slate-500 leading-relaxed mb-6">
        A study profile is the immutable blueprint for your experiment.
        It defines your surfaces (one or more), their AprilTag layout, the
        validation targets and the broadcast settings, then locks at creation
        so every session uses the same geometry.
      </p>
      <div class="flex items-center justify-center gap-2.5">
        <button
          onclick={() => profiles.startDraft()}
          class="px-5 py-2.5 rounded-md bg-brand hover:bg-brand-dark text-white text-[13px] font-medium shadow-sm shadow-brand/10 transition-colors cursor-pointer"
        >
          Create profile
        </button>
        <button
          onclick={triggerImport}
          class="px-5 py-2.5 rounded-md bg-white border border-slate-300 hover:bg-slate-50 text-slate-700 text-[13px] font-medium shadow-sm transition-colors cursor-pointer"
        >
          Import from file
        </button>
      </div>
    </div>

    <input
      bind:this={fileInput}
      type="file"
      accept="application/json,.json"
      onchange={onFileChosen}
      class="hidden"
    />
  </div>
{:else}
  <!-- Profiles exist, none is selected. -->
  <div class="h-full flex flex-col items-center justify-center text-center p-8 bg-slate-50">
    <p class="text-sm text-slate-700 font-medium mb-1">No profile selected</p>
    {#if profiles.profileProblem}
      <Notice tone="warn" class="max-w-xl mb-3 text-xs break-words" data-testid="profile-problem">
        {profiles.profileProblem}
      </Notice>
    {/if}
    <p class="text-xs text-slate-500 mb-5">
      Pick one of your existing profiles, or create another.
    </p>
    <button
      onclick={() => (profiles.managerOpen = true)}
      class="px-5 py-2.5 rounded-lg bg-brand hover:bg-brand-dark text-white text-xs font-medium shadow-sm shadow-brand/10 transition-colors cursor-pointer"
    >
      Choose profile
    </button>
  </div>
{/if}
