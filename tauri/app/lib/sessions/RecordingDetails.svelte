<script lang="ts">
  import { analysis } from "$lib/sessions/analysis.svelte";
  import { details } from "$lib/sessions/recording-details.svelte";
  import { outdatedPhrase } from "$lib/format";
  import DeliveryStatsModal from "$lib/sessions/DeliveryStatsModal.svelte";
  import ValidationDetailModal from "$lib/validation/ValidationDetailModal.svelte";
  import ValidationEpisodesModal from "$lib/validation/ValidationEpisodesModal.svelte";

  // The detail dialogs a recording row's chips open (latency percentiles, validation episodes), for any screen
  // listing recordings. A single episode skips the list; several show ValidationEpisodesModal first.

</script>

{#if details.latency}
  {@const ds = analysis.status[details.latency.path]?.delivery}
  <DeliveryStatsModal
    path={details.latency.path}
    outdated={ds == null ? null : outdatedPhrase(ds.outdated_causes, "latency")}
    label={details.latency.name}
    close={() => (details.latency = null)}
  />
{/if}

{#if details.validation?.selected}
  <ValidationDetailModal
    metrics={details.validation.selected.device}
    matched={details.validation.selected.matched}
    total={details.validation.selected.total}
    verdict={details.validation.selected.verdict}
    conditions={details.validation.selected.conditions}
    conditionNotes={details.validation.selected.condition_notes}
    matchesTrusted={details.validation.selected.matches_trusted}
    verdictGiven={details.validation.selected.verdict_given}
    accuracyThresholdDeg={details.validation.selected.accuracy_threshold_deg}
    thresholdRecorded={details.validation.selected.accuracy_threshold_source === "recorded"}
    episodeNumber={details.validation.selected.number}
    surface={details.validation.selected.surface}
    completedAt={details.validation.selected.completed_at}
    lagAppliedMs={details.validation.selected.lag_applied_ms}
    lagUsable={details.validation.selected.lag_usable}
    back={details.validation.episodes.length > 1 ? () => details.validation && (details.validation.selected = null) : undefined}
    close={() => (details.validation = null)}
  />
{:else if details.validation}
  <ValidationEpisodesModal
    label={details.validation.session.name}
    episodes={details.validation.episodes}
    onSelect={(ep) => details.validation && (details.validation.selected = ep)}
    close={() => (details.validation = null)}
  />
{/if}
