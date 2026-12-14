<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import * as api from "$lib/api";
  import type { DeviceType } from "$lib/types";
  import { TONE } from "$lib/tone";
  import { tick } from "svelte";

  let { onConnected }: { onConnected?: () => void } = $props();

  let manualConnecting = $state(false);
  let manualError = $state("");
  let ipInput: HTMLInputElement | undefined = $state();
  let submitButton: HTMLButtonElement | undefined = $state();
  const tone = $derived(manualError ? "bad" : "neutral");

  async function onSubmit(e: SubmitEvent) {
    e.preventDefault();
    const fd = new FormData(e.currentTarget as HTMLFormElement);
    manualError = "";
    manualConnecting = true;
    try {
      // The app reads the address (port, URL form, refusals); the text goes as typed.
      await api.connectDeviceManual(fd.get("deviceType") as DeviceType, String(fd.get("address") ?? ""));
      await devices.refreshStatus();
      onConnected?.();
    } catch (e: any) {
      manualError = typeof e === "string" && e ? e : (e instanceof Error && e.message) || "Connection failed";
      manualConnecting = false;
      await tick();
      // Focus fell with the disabled controls; an operator who moved to another live control keeps it.
      const a = document.activeElement;
      const dlg = ipInput?.closest("dialog, [role=dialog]");
      if (!a || a === document.body || a === dlg || a === submitButton || !dlg || !dlg.contains(a)) ipInput?.focus();
      return;
    }
    manualConnecting = false;
  }
</script>

<div class="w-full bg-white rounded-xl px-(--card-pad-x) py-4 border-(length:--card-border) border-slate-200 shadow-sm" data-card>
  <form onsubmit={onSubmit} class="flex items-end gap-3">
    <label class="block w-28 shrink-0">
      <span class="text-[10px] text-slate-500">Device</span>
      <select
        name="deviceType"
        disabled={manualConnecting}
        class="mt-0.5 w-full bg-white border border-slate-300 rounded px-2 py-1.5 text-xs text-slate-800 font-mono disabled:opacity-40"
      >
        <option value="neon">Neon</option>
        <option value="tobii_g3">Tobii G3</option>
      </select>
    </label>
    <label class="block flex-1">
      <span class="text-[10px] text-slate-500">Address</span>
      <input
        name="address" type="text" placeholder="192.168.1.100 or 192.168.1.100:port"
        required disabled={manualConnecting}
        bind:this={ipInput}
        aria-invalid={!!manualError}
        aria-describedby={manualError ? "manual-connect-error" : undefined}
        data-tone={tone} data-tone-role="field"
        class="mt-0.5 w-full border rounded px-3 py-1.5 text-xs font-mono disabled:opacity-40 {TONE.field[tone]}"
      />
    </label>
    <button
      type="submit"
      bind:this={submitButton}
      disabled={manualConnecting}
      class="flex items-center justify-center gap-2 bg-brand hover:bg-brand-dark text-white rounded px-4 py-1.5 text-xs font-medium active:scale-[0.98] transition-colors disabled:opacity-50 shadow-sm shadow-brand/10 h-[30px] mb-[1px] shrink-0"
    >
      {#if manualConnecting}
        <svg data-wait class="animate-spin h-3 w-3" viewBox="0 0 24 24" fill="none">
          <circle cx="12" cy="12" r="10" stroke="currentColor" stroke-width="3" opacity="0.25"/>
          <path d="M4 12a8 8 0 018-8" stroke="currentColor" stroke-width="3" stroke-linecap="round"/>
        </svg>
        Connecting…
      {:else}
        Connect
      {/if}
    </button>
  </form>
  {#if manualError}
    <p id="manual-connect-error" role="alert" data-tone="bad" data-tone-role="text" class="mt-2 text-[11px] font-medium {TONE.text.bad}">{manualError}</p>
  {/if}
</div>
