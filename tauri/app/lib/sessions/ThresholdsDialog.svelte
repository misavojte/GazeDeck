<script lang="ts">
  import { onMount } from "svelte";
  import * as api from "$lib/api";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import { TONE } from "$lib/tone";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";
  import type { I2mcConfig, OfflineFixationSettings } from "$lib/types";
  import { FIELDS, isFieldModified } from "./thresholds";

  // The active profile's fixation thresholds. Saving recomputes that profile's recordings at once (the app does it).
  let { close }: { close: () => void } = $props();

  let loaded = $state<OfflineFixationSettings | null>(null);
  let draft = $state<I2mcConfig | null>(null);
  let error = $state<string | null>(null);
  let saving = $state(false);
  const profileId = profiles.activeProfile?.id ?? "";

  onMount(async () => {
    try {
      loaded = await api.getProfileFixations(profileId);
      draft = { ...loaded.config.i2mc };
    } catch (e) {
      error = String(e);
    }
  });

  const entered = (v: unknown) => typeof v === "number" && Number.isFinite(v);
  let modified = $derived(loaded != null && draft != null && FIELDS.some((f) => isFieldModified(draft![f.key], loaded!.config.i2mc[f.key])));
  let missing = $derived(draft == null ? [] : FIELDS.filter((f) => !entered(draft![f.key])));
  let atReference = $derived(loaded != null && draft != null && !FIELDS.some((f) => isFieldModified(draft![f.key], loaded!.reference.i2mc[f.key])));
  const withLabels = (err: string) => FIELDS.reduce((m, f) => m.replaceAll(f.key, f.label), err);
  let refused = $derived(
    new Set(FIELDS.filter((f) => error != null && (error.startsWith(`${f.key} must `) || error.includes(`. ${f.key} must `))).map((f) => f.key)),
  );

  async function save() {
    if (!loaded || !draft || saving) return;
    saving = true;
    try {
      await api.setProfileFixations(profileId, { ...loaded.config, i2mc: { ...$state.snapshot(draft) } });
      toasts.pushToast("info", "Fixation thresholds saved");
      // A template copy of this profile carries what was just saved.
      void profiles.loadActiveProfile();
      close();
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  function reset() {
    if (!loaded) return;
    draft = { ...loaded.reference.i2mc };
    error = null;
  }

  const secondary = "px-3 py-1.5 rounded-lg border border-slate-300 bg-white hover:bg-slate-50 text-slate-700 text-xs font-medium transition-colors disabled:opacity-40 disabled:cursor-not-allowed";
</script>

<Modal {close} ariaLabel="Fixation thresholds" dialogClass="w-[min(32rem,calc(100vw-2rem))]">
  <ModalHeader title="Fixation thresholds" subtitle={profiles.activeProfile?.name} {close} />
  <div class="px-5 py-4 space-y-3" data-thresholds>
    {#if draft && loaded}
      <div class="grid grid-cols-2 gap-3">
        {#each FIELDS as f (f.key)}
          {@const edited = isFieldModified(draft[f.key], loaded.config.i2mc[f.key])}
          {@const tone = !entered(draft[f.key]) || refused.has(f.key) ? "bad" : edited ? "warn" : "neutral"}
          <label class="space-y-1 block">
            <span class="text-[11px] text-slate-500">{f.label} ({f.hint})</span>
            <input
              type="number"
              step="any"
              bind:value={draft[f.key]}
              oninput={() => (error = null)}
              aria-invalid={tone === "bad"}
              data-tone={tone}
              data-tone-role="field"
              class="w-full border {TONE.field[tone]} rounded-lg px-2.5 py-1.5 text-xs font-mono"
            />
          </label>
        {/each}
      </div>
      {#if missing.length > 0}
        <p class="text-[11px] {TONE.text.bad}" data-tone="bad" data-tone-role="text">Enter a number in {missing.map((f) => f.label).join(", ")}.</p>
      {/if}
    {/if}
    {#if error}
      <p role="alert" class="text-[11px] {TONE.text.bad}" data-tone="bad" data-tone-role="text">Not saved: {withLabels(error)}</p>
    {/if}
    <div class="flex items-center gap-2 pt-1">
      <button
        type="button"
        onclick={save}
        disabled={!modified || missing.length > 0 || saving}
        class="px-3.5 py-1.5 rounded-lg text-white text-xs font-semibold shadow-xs bg-slate-800 hover:bg-slate-900 disabled:opacity-40 disabled:cursor-not-allowed"
        data-action="save-thresholds"
      >{saving ? "Saving…" : "Save"}</button>
      <button type="button" onclick={reset} disabled={atReference} class={secondary} data-action="reset-thresholds">Reset to reference</button>
    </div>
  </div>
</Modal>
