<script lang="ts">
  // When and by which build a report was computed (version, commit, rules revision); a missing one says so, never filled from this build.
  import { fmtDateTime, shortCommit } from "$lib/format";

  let {
    generatedAt,
    version,
    commit,
    revision,
  }: {
    generatedAt: string;
    version: string;
    /** `null`: the build was not recorded (not a clean build). */
    commit: string | null;
    /** `null`: the report predates the field. */
    revision: number | null;
  } = $props();
</script>

<p class="text-[10px] text-slate-500 leading-relaxed" data-report-provenance>
  Computed {fmtDateTime(generatedAt)} by GazeDeck {version},
  {#if commit}build <span class="font-mono" title={commit}>{shortCommit(commit)}</span>{:else}build not recorded{/if},
  rules revision {revision ?? "not recorded"}.
</p>
