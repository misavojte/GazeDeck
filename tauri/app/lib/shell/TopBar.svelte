<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { shell } from "$lib/shell/shell.svelte";
  import { SESSION_LOCK_REASON } from "$lib/sessions/sessions.svelte";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";
  import { SEGMENT } from "$lib/tone";
  import ProfileChip from "$lib/profiles/ProfileChip.svelte";
  import ToastLine from "$lib/toasts/ToastLine.svelte";
  import { shortCommit } from "$lib/format";

  // App bar: the study switcher, then the one mode switch, Record | Analyse (a segmented control: two modes of one
  // study). Analyse is blocked while a session runs: offline work would slow live tracking.
  const MODES = [
    { id: "recorder", label: "Record", mode: "record" },
    { id: "analysis", label: "Analyse", mode: "analyse" },
  ] as const;
</script>

<header
  class="h-11 bg-white border-b border-slate-200 flex items-center px-4 shrink-0 select-none justify-between gap-3"
  data-tauri-drag-region
>
  <div class="flex items-center gap-3 min-w-0">
    <span class="flex items-center gap-2 pr-3 border-r border-slate-200 shrink-0" aria-hidden="true">
      <span class="w-5 h-5 rounded-md bg-brand flex items-center justify-center">
        <span class="w-2 h-2 rounded-full bg-white"></span>
      </span>
      <span class="text-[13px] font-semibold tracking-tight text-slate-900">GazeDeck</span>
    </span>
    <ProfileChip />

    {#if profiles.activeProfile}
      <div class={SEGMENT.track} role="group" aria-label="Mode" data-segmented>
        {#each MODES as m (m.id)}
          {@const on = shell.activeScreen === m.id}
          <BlockedButton
            onclick={() => (shell.activeScreen = m.id)}
            reason={m.id === "analysis" && devices.isSessionLocked ? SESSION_LOCK_REASON : null}
            aria-current={on ? "page" : undefined}
            class="{SEGMENT.item} {on ? SEGMENT.on : SEGMENT.off}"
            data-mode={m.mode}
          >{m.label}</BlockedButton>
        {/each}
      </div>
    {/if}
  </div>

  <div class="h-full flex-1 flex items-center justify-end gap-3 min-w-0">
    <!-- One slot at the right end: the toast line while live shows, else the build. Nothing in the left group
         is conditional, so the study chip and mode switch never move. -->
    {#if shell.toastPlace === "line"}
      <ToastLine />
    {:else if shell.appVersion}
      <span class="font-mono text-[11px] text-slate-500 shrink-0" data-testid="build-id" title={shell.buildCommit ?? undefined}>{shell.appVersion}{shell.buildCommit ? ` · ${shortCommit(shell.buildCommit)}` : ""}</span>
    {/if}
  </div>
</header>
