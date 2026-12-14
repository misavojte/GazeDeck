<script module lang="ts">
  import type { QualityWord } from "$lib/types";

  /** The one map from the backend's quality word to a tone: Sessions rows, per-device words and the saved summary. */
  export const QUALITY_TONE: Record<QualityWord, "ok" | "warn" | "bad"> = { usable: "ok", check: "warn", problem: "bad" };
</script>

<script lang="ts">
  import { badgeClass } from "$lib/tone";

  // Word only: its reasons are shown as text (`QualityReasons`), never as a hover title. `class` places it only.
  let { word, size = "sm", class: cls = "" }: { word: QualityWord; size?: "sm" | "lg"; class?: string } = $props();
</script>

<span class="{badgeClass(QUALITY_TONE[word], size)} {cls}" data-quality={word} data-tone={QUALITY_TONE[word]} data-tone-role="badge">{word}</span>
