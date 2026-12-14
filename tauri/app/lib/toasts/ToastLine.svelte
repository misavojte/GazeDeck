<script lang="ts">
  import { toasts } from "$lib/toasts/toasts.svelte";
  import { tick } from "svelte";
  import { LEVEL_TONE, TONE } from "$lib/tone";
  import type { Toast } from "$lib/toasts/toast-queue";
  import ToastTile from "$lib/toasts/ToastTile.svelte";

  // Live-screen toasts: one top-bar line, never over the video or controls. The newest in its level's tone; the others
  // behind "+N more" (worst hidden level). A click opens the list; it never opens by itself. The open list holds
  // expiry ("list"); each tile holds it under pointer or keyboard focus (`ToastTile`).

  const RANK: Record<Toast["level"], number> = { info: 0, warn: 1, error: 2 };
  const WORD: Record<Toast["level"], [string, string]> = { info: ["", ""], warn: ["warning", "warnings"], error: ["error", "errors"] };

  let root = $state<HTMLDivElement>();
  let lineButton = $state<HTMLButtonElement>();
  let open = $state(false);
  /** Rows as at open, newest first: a toast arriving meanwhile shifts none under the pointer. */
  let rowIds = $state<number[]>([]);
  let hadFocus = false;

  let newest = $derived(toasts.toasts.at(-1));
  let hidden = $derived(toasts.toasts.slice(0, -1));
  let worst = $derived(hidden.reduce<Toast["level"]>((w, t) => (RANK[t.level] > RANK[w] ? t.level : w), "info"));
  let worstCount = $derived(hidden.filter((t) => t.level === worst).length);
  let more = $derived(
    hidden.length === 0
      ? ""
      : `+${hidden.length} more${worst === "info" ? "" : ` · ${worstCount} ${WORD[worst][worstCount === 1 ? 0 : 1]}`}`,
  );
  let rows = $derived(rowIds.map((id) => toasts.toasts.find((t) => t.id === id)).filter((t): t is Toast => !!t));

  function openList() {
    rowIds = toasts.toasts.map((t) => t.id).reverse();
    open = true;
    toasts.holdToasts("list", true);
  }

  function closeList(refocus: boolean) {
    open = false;
    toasts.holdToasts("list", false);
    if (refocus) lineButton?.focus();
  }

  /** The line empties under a keyboard user: focus goes to a stable control, not the page body (WCAG 2.4.3). */
  function focusFallback() {
    document.querySelector<HTMLElement>('[data-profile-chip]')?.focus();
  }

  async function dismissRow(id: number) {
    const last = rows.length === 1;
    const at = rows.findIndex((t) => t.id === id);
    const focusInList = root?.contains(document.activeElement) ?? false;
    toasts.dismissToast(id);
    if (!last) {
      // Focus in the list (also after a click: no ring then) stays there, on the row that took the dismissed one's place (or the new last), never the body.
      if (!focusInList) return;
      await tick();
      const left = root?.querySelectorAll<HTMLElement>('[data-toast-place="list"]');
      left?.[Math.min(at, left.length - 1)]?.focus();
      return;
    }
    closeList(false);
    await tick();
    if (lineButton) lineButton.focus();
    else focusFallback();
  }

  // An emptied list closes.
  $effect(() => {
    if (open && rows.length === 0) closeList(false);
  });

  // The last toast expired while the line held focus.
  $effect(() => {
    if (toasts.toasts.length === 0 && hadFocus && document.activeElement === document.body) {
      hadFocus = false;
      focusFallback();
    }
  });

  // Leaving live unmounts the line: its list must not keep toasts paused.
  $effect(() => () => toasts.holdToasts("list", false));

  function onKey(e: KeyboardEvent) {
    if (open && e.key === "Escape") closeList(true);
  }

  function onPointer(e: PointerEvent) {
    if (open && root && !root.contains(e.target as Node)) closeList(false);
  }

  function onFocusOut(e: FocusEvent) {
    // A real move away clears it; a removed (disconnected) element keeps it.
    const to = e.relatedTarget as Node | null;
    if (to ? !root?.contains(to) : (e.target as Node).isConnected) hadFocus = false;
    // Tab past the last row (or Shift+Tab before the line) closes the list; a null target does not (pointerdown and `dismissRow` own those).
    if (open && to && !root?.contains(to)) closeList(false);
  }
</script>

<svelte:window onkeydown={onKey} onpointerdown={onPointer} />

<div
  bind:this={root}
  class="relative min-w-0 flex-1 h-full flex items-center justify-end"
  data-toast-line
  onfocusin={() => (hadFocus = true)}
  onfocusout={onFocusOut}
>
  {#if newest}
    <!-- 14 px leading: two lines (28 px) plus border and py-1 fit the fixed 44 px bar, which would clip a third. -->
    <ToastTile
      bind:ref={lineButton}
      toast={newest}
      place="line"
      onclick={() => (open ? closeList(false) : openList())}
      title={newest.message}
      aria-expanded={open}
      class="min-w-0 max-w-[40rem] flex items-center gap-2 px-2.5 py-1 text-[11px] leading-[14px]"
    >
      <span class="min-w-0 line-clamp-2 wrap-anywhere" data-toast-text>{newest.message}</span>
      {#if more}
        <!-- Outside the clamped box so a long message never clips it. -->
        <span
          class="shrink-0 whitespace-nowrap px-1.5 rounded-full border text-[10px] {TONE.caption[LEVEL_TONE[worst]]}"
          data-toast-more
          data-tone={LEVEL_TONE[worst]}
          data-tone-role="caption"
        >{more}</span>
      {/if}
    </ToastTile>
  {/if}

  {#if open}
    <div
      class="absolute right-0 top-full mt-1 z-[45] w-[min(24rem,calc(100vw-2rem))] max-h-[70vh] overflow-y-auto scroll-py-1.5 p-1.5 space-y-1.5 rounded-lg bg-white border border-slate-200 shadow-xl"
      role="group"
      aria-label="Messages"
      data-toast-list
    >
      {#each rows as toast (toast.id)}
        <ToastTile
          {toast}
          place="list"
          onclick={() => dismissRow(toast.id)}
          title="Click to dismiss"
          class="block w-full px-3 py-2 text-xs wrap-anywhere"
        >
          {toast.message}
        </ToastTile>
      {/each}
    </div>
  {/if}
</div>
