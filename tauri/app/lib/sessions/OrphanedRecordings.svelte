<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import { sessions, PROFILE_LOCK_REASON, type OrphanGroup } from "$lib/sessions/sessions.svelte";
  // Recordings whose profile is not on this computer (analysis laptop, reinstall, deletion): one line per named profile
  // with a count. Restorable ones (`profile_restore_refusal`) get one button, else the reason; restoring reuses the recorded id.
  import { TONE } from "$lib/tone";
  import BlockedButton from "$lib/ui/BlockedButton.svelte";
  import SectionLabel from "$lib/ui/SectionLabel.svelte";

  // Footer marks, as the Sessions rows read them (`complete`, `closed`); empty when none.
  const problems = (g: OrphanGroup) =>
    [g.incomplete ? `${g.incomplete} incomplete` : "", g.notClosed ? `${g.notClosed} not closed` : ""].filter(Boolean).join(", ");

  let groups = $derived(sessions.orphanGroups);
  let restoring = $state<string | null>(null);

  async function restore(key: string, path: string) {
    restoring = key;
    try {
      await sessions.restoreProfileFrom(path);
    } finally {
      restoring = null;
    }
  }
</script>

{#if groups.length > 0}
  <section class="bg-white rounded-xl border border-slate-200 overflow-hidden" data-testid="orphaned-recordings">
    <div class="px-5 py-3 border-b border-slate-100">
      <SectionLabel>Recordings of profiles not on this computer</SectionLabel>
      <p class="text-[11px] text-slate-500 mt-0.5">
        Their study profile was made elsewhere or deleted. Restore it from the recordings, or import its exported file, and they list under it again.
      </p>
    </div>
    <div class="row-list divide-y divide-slate-100 grid-cols-[[name]_minmax(0,1fr)_[count]_7rem_[action]_8rem_[end]]">
      {#each groups as g (g.key)}
        <div class="row px-5 py-2.5" data-testid="orphan-line">
          <div class="col-[name] min-w-0 text-[13px] text-slate-800">
            {#if g.name}
              <span class="font-medium break-all" data-orphan-name>{g.name}</span>
              {#if g.sameNameHere && g.profileId}
                <span class="text-[11px] text-slate-500">
                  (id <span class="font-mono">{g.profileId.slice(0, 8)}</span>, another study than the "{g.sameNameHere}" here)
                </span>
              {/if}
            {:else}
              <span class="text-slate-600">Recordings that name no profile</span>
            {/if}
          </div>
          <span class="col-[count] text-right text-[12px] text-slate-600 tabular-nums" data-orphan-count>
            {g.count} recording{g.count === 1 ? "" : "s"}{#if problems(g)}<span
                class="{TONE.text.warn} font-medium"
                data-tone="warn"
                data-tone-role="text"
                title="Recordings whose footer.json says incomplete, or that have no readable footer.json (did not close)."
              >, {problems(g)}</span>{/if}
          </span>
          <div class="col-[action] justify-self-end">
            {#if g.restorePath}
              {@const path = g.restorePath}
              <BlockedButton
                onclick={() => restore(g.key, path)}
                reason={devices.evidence.active ? PROFILE_LOCK_REASON : restoring !== null && restoring !== g.key ? "Another restore is running." : null}
                waiting={restoring === g.key}
                title="Rebuild this study profile from the newest of these recordings and make it the active profile."
                class="px-2 py-0.5 rounded border border-slate-300 hover:bg-slate-100 text-slate-700 text-[11px] font-medium whitespace-nowrap transition-colors"
              >
                {restoring === g.key ? "Restoring…" : "Restore profile"}
              </BlockedButton>
            {/if}
          </div>
          {#if g.refusal}
            <p class="col-[name/end] row-start-2 mt-1 text-[11px] text-slate-600" data-orphan-refusal>{g.refusal}</p>
          {/if}
        </div>
      {/each}
    </div>
  </section>
{/if}
