<script lang="ts">
  // The body scrolls, the primary actions stay at the bottom edge (Start, Stop, "Start New Session" on screen at any size).
  // While the body overflows a hairline marks where it ends, and while more is below a fade overlays its bottom edge
  // (overlay scrollbars show nothing); both take no space.
  // The fade is a sibling over the scroller, never a mask or filter on it: those confine `position: fixed`
  // descendants, and a Modal opened from the body must cover the window.
  // While overflowing the body is a named focusable region (keyboard scroll) and a wheel over the footer scrolls it.
  // With `frame` the area around the column is drawn and a wheel there scrolls the body: one scroller per screen.

  import type { Snippet } from "svelte";

  let {
    children,
    actions,
    class: cls = "",
    body = "",
    footer = "",
    fade = "from-white",
    label,
    frame,
  }: {
    children: Snippet;
    /** The primary actions and the lines that qualify them. */
    actions: Snippet;
    class?: string;
    /** Body content classes; keep >= 16 px bottom padding so the fade falls on padding. */
    body?: string;
    footer?: string;
    /** Gradient start class: the colour behind the body. */
    fade?: string;
    /** Accessible name of the body while it scrolls. */
    label: string;
    /** Area around the column whose wheel scrolls the body; it must not scroll itself (the column is at most its height). */
    frame?: string;
  } = $props();

  let overflowing = $state(false);
  let moreBelow = $state(false);
  /** Kept while focused, so a resize ending the overflow does not drop focus to the page. */
  let focused = $state(false);
  /** Classic scrollbar width, left uncovered by the fade. */
  let bar = $state(0);
  let scroller: HTMLElement | undefined = $state();
  let lastWheel: WheelEvent | null = null;

  /** Scrolls the body by a wheel outside it; one event applies once however many handlers it bubbles through; ctrl+wheel is a zoom. */
  function wheel(e: WheelEvent) {
    if (!scroller || e.ctrlKey || e === lastWheel || scroller.contains(e.target as Node)) return;
    lastWheel = e;
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? scroller.clientHeight : 1;
    scroller.scrollBy({ top: e.deltaY * unit });
  }

  // Observe both: the body resizes with the window, the content with what it shows.
  function watchOverflow(node: HTMLElement) {
    const update = () => {
      overflowing = node.scrollHeight > node.clientHeight + 1;
      moreBelow = node.scrollTop + node.clientHeight < node.scrollHeight - 1;
      bar = node.offsetWidth - node.clientWidth;
    };
    let lastHeight = node.clientHeight;
    // A shorter body must not hide the field being typed in; one the operator scrolled away from stays where they left it.
    const resized = () => {
      const el = document.activeElement;
      if (node.clientHeight < lastHeight && el instanceof HTMLElement && el !== node && node.contains(el)) {
        const top = el.getBoundingClientRect().top - node.getBoundingClientRect().top;
        if (top >= 0 && top + el.offsetHeight <= lastHeight) el.scrollIntoView({ block: "nearest" });
      }
      lastHeight = node.clientHeight;
      update();
    };
    const ro = new ResizeObserver(resized);
    ro.observe(node);
    if (node.firstElementChild) ro.observe(node.firstElementChild);
    node.addEventListener("scroll", update, { passive: true });
    update();
    return {
      destroy: () => {
        ro.disconnect();
        node.removeEventListener("scroll", update);
      },
    };
  }
</script>

{#snippet column()}
<div class="flex flex-col min-h-0 {cls}" onwheel={wheel}>
  <div class="relative flex-auto min-h-0 flex flex-col">
    <!-- A scrollable region must be reachable by keyboard (WCAG 2.1.1);
         it takes a tab stop only while it scrolls (or holds focus).
         scroll-pb-4: keyboard scrolling stops above the fade. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div
      bind:this={scroller}
      use:watchOverflow
      onfocus={() => (focused = true)}
      onblur={() => (focused = false)}
      role={overflowing || focused ? "region" : undefined}
      aria-label={overflowing || focused ? label : undefined}
      tabindex={overflowing || focused ? 0 : undefined}
      class="flex-auto min-h-0 overflow-y-auto scroll-pb-4 focus-visible:-outline-offset-2"
    >
      <div class={body}>
        {@render children()}
      </div>
    </div>
    {#if moreBelow}
      <div aria-hidden="true" data-pinned-fade style:right="{bar}px" class="pointer-events-none absolute left-0 bottom-0 h-4 bg-gradient-to-t {fade} to-transparent"></div>
    {/if}
  </div>
  <div
    data-pinned-actions
    class="shrink-0 {overflowing ? 'shadow-[inset_0_1px_0_var(--color-slate-200)]' : ''} {footer}"
  >
    {@render actions()}
  </div>
</div>
{/snippet}

{#if frame}
  <div data-pinned-frame class={frame} onwheel={wheel}>
    {@render column()}
  </div>
{:else}
  {@render column()}
{/if}
