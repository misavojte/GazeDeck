<script lang="ts">
  // List step before ValidationDetailModal, shown only for several episodes (with one, SessionsView skips to the detail).
  // Rows mirror SessionControls' episode list plus the device and time that list omits (it is scoped to one device).
  import type { ValidationEpisodeSummary } from "$lib/types";
  import { fmtDateTime, fmtEpisodeNumber } from "$lib/format";
  import VerdictBadge from "$lib/validation/VerdictBadge.svelte";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";

  let {
    label,
    episodes,
    onSelect,
    close,
  }: {
    label: string;
    episodes: ValidationEpisodeSummary[];
    onSelect: (episode: ValidationEpisodeSummary) => void;
    close: () => void;
  } = $props();


</script>

<Modal {close} ariaLabel="Validation episodes" dialogClass="w-[min(28rem,calc(100vw-2rem))]">
  <ModalHeader title="Validation episodes" subtitle={label} {close} />

  <!-- Shared tracks (app.css `row-list`): number, device, time, accuracy and verdict start at one x. -->
  <div class="p-3 max-h-[75vh] overflow-y-auto row-list gap-y-1 gap-x-2 content-start grid-cols-[[n]_auto_[device]_minmax(0,1fr)_[time]_auto_[acc]_auto_[verdict]_auto]">
    {#each episodes as ep (ep.episode_id)}
      {@const acc = ep.device.median_acc_deg}
      <button
        onclick={() => onSelect(ep)}
        title="Open this episode's full detail"
        class="row px-2.5 py-1.5 rounded-lg border text-[12px] text-left transition-colors
          bg-white border-slate-200 text-slate-600 hover:border-slate-300 hover:bg-slate-50"
      >
        <span class="col-[n] font-semibold tabular-nums text-right">{fmtEpisodeNumber(ep.number)}</span>
        <span class="col-[device] min-w-0 text-slate-700 truncate">{ep.device.device_label}</span>
        <span class="col-[time] font-mono tabular-nums text-[10px] text-slate-500 whitespace-nowrap">{fmtDateTime(ep.completed_at)}</span>
        <span
          title="median accuracy"
          class="col-[acc] font-mono tabular-nums text-right text-slate-700 whitespace-nowrap"
        >
          {acc == null ? "–" : `${acc.toFixed(2)}°`}
        </span>
        <VerdictBadge class="col-[verdict]" verdict={ep.verdict} matched={ep.matched} total={ep.total} />
      </button>
    {/each}
  </div>
</Modal>
