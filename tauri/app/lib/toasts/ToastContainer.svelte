<script lang="ts">
  import { shell } from "$lib/shell/shell.svelte";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import ToastTile from "$lib/toasts/ToastTile.svelte";
  import { tick } from "svelte";

  /** A toast moving between the top-bar line and this stack is not new: only one younger than the slide plays it. */
  const fresh = (ts: number) => Date.now() - ts < 200;

  let stack = $state<HTMLDivElement>();

  /** From the keyboard, focus goes to the tile that took its place (or the new last), then a stable control, never the page body (WCAG 2.4.3). */
  async function dismiss(id: number) {
    const tiles = () => [...(stack?.querySelectorAll<HTMLElement>("[data-toast]") ?? [])];
    const kb = document.activeElement?.matches(":focus-visible") ?? false;
    const at = kb ? tiles().findIndex((el) => el === document.activeElement) : -1;
    toasts.dismissToast(id);
    if (at < 0) return;
    await tick();
    const left = tiles();
    (left[Math.min(at, left.length - 1)] ?? document.querySelector<HTMLElement>('[data-profile-chip]'))?.focus();
  }

  /** Errors stay, so the pile can outgrow the window: the stack scrolls, to the bottom (newest) on each new toast. */
  const newest = $derived(toasts.toasts.at(-1)?.id);
  $effect(() => {
    if (newest !== undefined && stack) stack.scrollTop = stack.scrollHeight;
  });
</script>

<!-- Float stack, off the live screen only (live uses the top-bar line). Not a live region: the layout's always-mounted
     announcer reads every toast. Bounded to the window and scrollable; pt-1, right-0 pr-4, pl-8, pb-12 leave room for
     the focus ring and shadow the scroller would clip; pointer-events-none keeps the gaps clickable. -->
{#if shell.toastPlace === "float"}
  <div bind:this={stack} class="absolute top-[3.25rem] right-0 pt-1 pr-4 pl-8 pb-12 max-h-[calc(100%-3.25rem)] overflow-y-auto overscroll-contain space-y-2 z-30 pointer-events-none" data-toast-float>
    {#each toasts.toasts as toast (toast.id)}
      <!-- Click dismisses (a toast can sit over controls). wrap-anywhere: a folder path has no spaces. -->
      <ToastTile
        {toast}
        place="float"
        fresh={fresh(toast.ts)}
        onclick={() => dismiss(toast.id)}
        title="Click to dismiss"
        class="block pointer-events-auto px-4 py-2.5 shadow-xl text-xs max-w-xs wrap-anywhere"
      >
        {toast.message}
      </ToastTile>
    {/each}
  </div>
{/if}
