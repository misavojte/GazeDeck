<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { surfacesLabel } from "$lib/profiles/surfaces";
  import { TONE } from "$lib/tone";
  import { PROFILE_LOCK_REASON, PROFILE_SWITCHING_REASON } from "$lib/sessions/sessions.svelte";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";

  // Top-bar pill; opens the profile manager, where every profile action lives.

  let active = $derived(profiles.activeProfile);
  let reason = $derived(devices.isSessionLocked ? PROFILE_LOCK_REASON : profiles.switching ? PROFILE_SWITCHING_REASON : null);
  // A blocked chip greys every word: its words then claim no tone.
  let role = $derived(reason === null ? "text" : undefined);
</script>

<div class="shrink-0">
  <BlockedButton
    onclick={() => (profiles.managerOpen = true)}
    data-profile-chip
    {reason}
    class="group inline-flex items-center gap-2 px-2.5 py-1.5 rounded-lg text-xs font-medium border border-slate-200 bg-slate-50 hover:bg-slate-100 transition-colors cursor-pointer"
    title="Switch study"
  >
    {#if active}
      <span class="text-slate-800 truncate max-w-[200px] font-semibold">{active.name}</span>
      <span class="text-slate-500 font-mono text-[10px] tabular-nums">
        {surfacesLabel(active)}
      </span>
      {#if devices.records && !devices.validates}
        <span class="{TONE.text.warn}" data-tone={role && "warn"} data-tone-role={role} data-profile-no-validation title="This profile runs no validation">no validation</span>
      {/if}
    {:else}
      <span class="text-slate-500">No profile</span>
    {/if}
    <svg class="w-3 h-3 text-slate-400 group-hover:text-slate-600 shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
      <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M19 9l-7 7-7-7"/>
    </svg>
  </BlockedButton>
</div>
