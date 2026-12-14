<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { sessions } from "$lib/sessions/sessions.svelte";
  import { surfacesLabel, totalTags } from "$lib/profiles/surfaces";
  import { SELECTED } from "$lib/tone";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";

  // Every locked profile (a profile left off the scrolling list could not be activated), plus three creation paths:
  // new, duplicate, import from JSON. No edit affordance, by design.

  let fileInput: HTMLInputElement | null = null;

  let recent = $derived(profiles.profiles);

  function close() {
    profiles.managerOpen = false;
  }

  function activate(id: string) {
    // The active row just closes (no toast for a switch that did not happen), unless its broadcaster failed to bind: re-selecting retries the bind.
    if (profiles.activeProfile?.id !== id || !devices.broadcaster.running) profiles.switchProfile(id);
    close();
  }

  function duplicate(p: typeof profiles.profiles[number]) {
    profiles.startDraft(p);
    close();
  }

  function exportFile(p: typeof profiles.profiles[number]) {
    profiles.exportProfile(p.id);
  }

  function inspect(p: typeof profiles.profiles[number]) {
    profiles.openInspector(p.id);
  }

  // The picker stays open under the editor (Escape or Cancel steps back); saving closes both (`commitDraft`).
  function startNew() {
    profiles.startDraft();
  }

  function triggerImport() {
    fileInput?.click();
  }

  async function onFileChosen(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = ""; // so picking the same file twice still fires
    if (!file) return;
    const text = await file.text();
    await profiles.importProfileFromJson(text);
  }

</script>

<Modal {close} ariaLabel="Study profile picker" dialogClass="w-[min(28rem,calc(100vw-2rem))]">
  <ModalHeader title="Study profile" {close} />

  <div class="max-h-[55vh] overflow-y-auto">
    {#if recent.length === 0}
      <div class="px-5 py-8 text-center text-[12px] text-slate-500">
        No profiles yet. Create one or import a JSON.
      </div>
    {:else}
      <!-- Rows are inset (mx-2) and 4 px apart so the active row's 2 px SELECTED ring stays in the scroll box, unpainted by neighbours. -->
      <div class="space-y-1 py-1">
        {#each recent as p (p.id)}
          {@const isActive = profiles.activeProfile?.id === p.id}
          {@const tagCount = totalTags(p)}
          <!-- Tells the study from its pilots and copies. -->
          {@const recCount = sessions.recordingsOf(p).length}
          <!-- Row = container, no role (a `role=button` row holding buttons is axe nested-interactive). Activate is its own
               button spanning the row; the actions are siblings over its right pad. The overlay passes pointer events through
               its gaps, so a click between icons still activates. -->
          <div data-profile-entry class="relative group mx-2">
            <button
              data-testid="profile-row"
              aria-current={isActive ? "true" : undefined}
              onclick={() => activate(p.id)}
              class="w-full rounded-lg flex items-center px-3 pr-[6.75rem] py-2.5 text-left group-hover:bg-slate-50 transition-colors cursor-pointer focus-visible:bg-slate-50 focus-visible:-outline-offset-2 {isActive ? SELECTED : ''}"
            >
              <div class="flex-1 min-w-0">
                <div class="text-[13px] text-slate-800 font-medium truncate" title={p.name}>{p.name}</div>
                <div class="text-[10px] text-slate-500 font-mono mt-0.5 tabular-nums">
                  {surfacesLabel(p)} · {tagCount} tag{tagCount === 1 ? "" : "s"}
                  · {recCount} recording{recCount === 1 ? "" : "s"}
                </div>
              </div>
            </button>
            <div class="absolute inset-y-0 right-3 flex items-center pointer-events-none">
              <!-- Revealed on row hover or focus. Tab order: activate, Export, Duplicate, View details. -->
              <div class="flex items-center opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity">
                <button
                  onclick={() => exportFile(p)}
                  title="Export to a file, for another computer: importing it there keeps this profile's recordings together"
                  aria-label="Export"
                  data-testid="profile-export"
                  class="pointer-events-auto p-1.5 rounded text-slate-400 hover:text-slate-700 hover:bg-slate-100 transition-colors"
                >
                  <svg class="w-4 h-4" fill="none" stroke="currentColor" stroke-width="1.5" viewBox="0 0 24 24">
                    <path stroke-linecap="round" stroke-linejoin="round" d="M4 16v2a2 2 0 002 2h12a2 2 0 002-2v-2M17 9l-5 5m0 0l-5-5m5 5V3"/>
                  </svg>
                </button>
                <button
                  onclick={() => duplicate(p)}
                  title="Duplicate this profile"
                  aria-label="Duplicate"
                  class="pointer-events-auto p-1.5 rounded text-slate-400 hover:text-slate-700 hover:bg-slate-100 transition-colors"
                >
                  <svg class="w-4 h-4" fill="none" stroke="currentColor" stroke-width="1.5" viewBox="0 0 24 24">
                    <path stroke-linecap="round" stroke-linejoin="round"
                      d="M8 7v8a2 2 0 002 2h6M8 7V5a2 2 0 012-2h4.586a1 1 0 01.707.293l4.414 4.414a1 1 0 01.293.707V15a2 2 0 01-2 2h-2M8 7H6a2 2 0 00-2 2v10a2 2 0 002 2h8a2 2 0 002-2v-2"/>
                  </svg>
                </button>
              </div>
              <!-- Always shown: inspecting is the only path to Delete. Slate text is >= 4.5:1 on white and the lightest slate. -->
              <button
                onclick={() => inspect(p)}
                title="View details"
                aria-label="View details"
                class="pointer-events-auto p-1.5 rounded text-slate-500 hover:text-slate-700 hover:bg-slate-100 transition-colors"
              >
                <svg class="w-4 h-4" fill="none" stroke="currentColor" stroke-width="1.5" viewBox="0 0 24 24">
                  <path stroke-linecap="round" stroke-linejoin="round"
                    d="M13 16h-1v-4h-1m1-4h.01M21 12a9 9 0 11-18 0 9 9 0 0118 0z"/>
                </svg>
              </button>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </div>

  <footer class="px-5 py-3 border-t border-slate-100 flex items-center justify-between bg-slate-50">
    <button
      onclick={triggerImport}
      class="text-[12px] text-slate-700 hover:text-slate-900 font-medium inline-flex items-center gap-1.5 transition-colors"
    >
      <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" stroke-width="1.5" viewBox="0 0 24 24">
        <path stroke-linecap="round" stroke-linejoin="round" d="M4 16v2a2 2 0 002 2h12a2 2 0 002-2v-2M7 10l5-5m0 0l5 5m-5-5v12"/>
      </svg>
      Import from file
    </button>
    <button
      onclick={startNew}
      class="px-3 py-1.5 rounded-md text-[12px] font-medium text-white bg-brand hover:bg-brand-dark transition-colors shadow-sm shadow-brand/10"
    >
      New profile
    </button>
  </footer>
</Modal>

<input
  bind:this={fileInput}
  type="file"
  accept="application/json,.json"
  onchange={onFileChosen}
  class="hidden"
/>
