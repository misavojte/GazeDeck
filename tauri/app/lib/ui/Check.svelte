<script lang="ts">
  // The app's one checkmark, so the panel and the canvas tick alike.
  let { cls = "w-3 h-3" }: { cls?: string } = $props();
</script>

<svg class="{cls} stroke-[3] inline-block" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
  <path stroke-linecap="round" stroke-linejoin="round" d="M5 13l4 4L19 7" />
</svg>
