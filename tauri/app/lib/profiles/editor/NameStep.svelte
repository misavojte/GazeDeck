<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import type { ProfileWizard } from "./wizard.svelte";

  let { wizard }: { wizard: ProfileWizard } = $props();

  /** Focus with the caret at the end, so the name can be typed and Enter pressed without a click (a duplicate is prefilled "X (Copy)"). */
  function focusName(node: HTMLInputElement) {
    node.focus();
    node.setSelectionRange(node.value.length, node.value.length);
  }
</script>

{#if profiles.draft}
  <header class="space-y-1">
    <h3 class="text-base font-semibold text-slate-800">
      Name your profile
    </h3>
  </header>
  <label class="block pt-2">
    <SectionLabel as="span">Name</SectionLabel>
    <input
      type="text"
      bind:value={profiles.draft.name}
      use:focusName
      data-autofocus
      placeholder="e.g. Visual Search Study A"
      class="mt-1 w-full bg-white border border-slate-300 rounded px-3 py-2 text-[13px] text-slate-800 focus:border-brand"
      onkeydown={(e) => {
        if (e.key === "Enter") void wizard.nextWhenChecked();
      }}
    />
  </label>
  {#if wizard.nameTaken}
    <p class="text-[11px] text-amber-700">
      A profile named "{profiles.draft.name.trim()}" already exists. Use a different name.
    </p>
  {/if}
{/if}
