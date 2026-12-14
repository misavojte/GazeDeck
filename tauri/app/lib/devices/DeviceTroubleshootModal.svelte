<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import ManualConnectForm from "$lib/devices/ManualConnectForm.svelte";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";
  import Notice from "$lib/ui/Notice.svelte";

  let { close }: { close: () => void } = $props();
</script>

{#snippet warningIcon()}
  <svg class="w-4 h-4 text-slate-500" fill="none" stroke="currentColor" stroke-width="2" viewBox="0 0 24 24">
    <path stroke-linecap="round" stroke-linejoin="round" d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z"/>
  </svg>
{/snippet}

<Modal {close} ariaLabel="Troubleshoot connection" dialogClass="w-[min(32rem,calc(100vw-2rem))]">
  <ModalHeader title="Troubleshoot connection" icon={warningIcon} {close} />

  <!-- A scrolling box with no control inside: tabindex makes it a tab stop so the keyboard can scroll it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div tabindex="0" role="region" aria-label="Troubleshooting steps, scrollable" class="p-6 max-h-[75vh] overflow-y-auto space-y-5 focus-visible:[outline-offset:-2px]">
    <div class="space-y-3.5">
      <SectionLabel as="h3">Troubleshooting steps</SectionLabel>
      <ol class="space-y-3.5">
        <li class="flex gap-3">
          <span class="flex-shrink-0 w-5 h-5 rounded-full bg-slate-100 text-slate-600 text-[11px] font-bold tabular-nums flex items-center justify-center">1</span>
          <div class="text-[12px] text-slate-600 leading-relaxed">
            <strong class="text-slate-800">Is the tracker on?</strong>
            <p class="mt-0.5">Neon: the Neon Companion app is open on its phone. Tobii Pro Glasses 3: the recording unit is powered on and has finished starting.</p>
          </div>
        </li>
        <li class="flex gap-3">
          <span class="flex-shrink-0 w-5 h-5 rounded-full bg-slate-100 text-slate-600 text-[11px] font-bold tabular-nums flex items-center justify-center">2</span>
          <div class="text-[12px] text-slate-600 leading-relaxed">
            <strong class="text-slate-800">Are the device and this computer on the same local network?</strong>
            <p class="mt-0.5">Double check that both are connected to the exact same Wi-Fi SSID or physical router.</p>
          </div>
        </li>
        <li class="flex gap-3">
          <span class="flex-shrink-0 w-5 h-5 rounded-full bg-slate-100 text-slate-600 text-[11px] font-bold tabular-nums flex items-center justify-center">3</span>
          <div class="text-[12px] text-slate-600 leading-relaxed">
            <strong class="text-slate-800">Does the current network permit mDNS discovery?</strong>
            <p class="mt-1">
              University, corporate, or public Wi-Fi networks typically disable multicast DNS (mDNS) traffic for security, which blocks automatic discovery.
            </p>
            <Notice tone="warn" glyph class="mt-2.5" data-testid="mdns-notice">
              <div class="text-[11px]">
                <strong>mDNS Restriction Workaround:</strong>
                <p class="mt-0.5">
                  Try creating a personal mobile hotspot from your phone and connecting both this computer and the tracker to it. Alternatively, use a dedicated, standalone local router to establish a private network.
                </p>
              </div>
            </Notice>
          </div>
        </li>
      </ol>
    </div>

    <div class="border-t border-slate-100 pt-5 space-y-3">
      <div class="space-y-1">
        <SectionLabel as="h3">Manual Connection</SectionLabel>
        <p class="text-[11px] text-slate-500 leading-relaxed">
          If automatic network discovery fails due to router restrictions, you can bypass discovery by entering the device's local IP address (or its web address) below:
        </p>
        <p class="text-[11px] text-slate-500 leading-relaxed">
          GazeDeck remembers an address you connect by and tries it at every launch; Remove on its row forgets it.
        </p>
      </div>
      <ManualConnectForm onConnected={close} />
    </div>
  </div>
</Modal>
