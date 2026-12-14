<script module lang="ts">
  import { toasts } from "$lib/toasts/toasts.svelte";
  // Open dialogs, oldest first: only the last mirrors toasts for assistive technology (the page behind is inert).
  let stack = $state<symbol[]>([]);
  // Control last pressed with a pointer: WKWebView does not focus a clicked button, so this is the opener. A key press clears it.
  let lastPressed: HTMLElement | null = null;
  if (typeof document !== "undefined") {
    document.addEventListener(
      "pointerdown",
      (e) => {
        const t = e.target;
        lastPressed =
          t instanceof Element
            ? t.closest<HTMLElement>("button, a[href], input, select, textarea, summary, [tabindex]")
            : null;
      },
      true,
    );
    document.addEventListener("keydown", () => (lastPressed = null), true);
    // Escape with focus on body (an inner step removed the focused control): no dialog sees it and the browser would close the whole stack. Route it to the top one.
    document.addEventListener("keydown", (e) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const dismissTop = dismissers.get(stack[stack.length - 1]);
      if (!dismissTop) return;
      e.preventDefault();
      dismissTop();
    });
  }
  const dismissers = new Map<symbol, () => void>();
  // Focus return targets per dialog: [control focused at mount, opener of the dialog it sat in].
  const openers = new WeakMap<HTMLDialogElement, HTMLElement[]>();

  const FOCUSABLE =
    'a[href], button, input, select, textarea, summary, [tabindex], [contenteditable=""], [contenteditable="true"]';

  function shown(el: HTMLElement): boolean {
    return el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden";
  }

  /** Tab stops in DOM order: focusable controls plus a scrolling box with no control (Chromium makes it a stop; the selector would miss it). */
  function tabStops(root: HTMLElement): HTMLElement[] {
    const stops = new Set<HTMLElement>();
    for (const el of root.querySelectorAll<HTMLElement>(FOCUSABLE)) {
      if (el.tabIndex < 0 || el.matches(":disabled") || el.closest("[inert]")) continue;
      if (el instanceof HTMLInputElement && el.type === "hidden") continue;
      if (shown(el)) stops.add(el);
    }
    for (const el of root.querySelectorAll<HTMLElement>("*")) {
      if (el.scrollHeight <= el.clientHeight || stops.has(el)) continue;
      const o = getComputedStyle(el).overflowY;
      if (o !== "auto" && o !== "scroll") continue;
      if ([...stops].some((s) => el.contains(s)) || !shown(el)) continue;
      stops.add(el);
    }
    return [...stops].sort((a, b) =>
      a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1,
    );
  }
</script>

<script lang="ts">
  // Shared dialog chrome: a native modal `<dialog>` (top layer, inert page behind), dim `::backdrop`, Escape and
  // backdrop-press dismissal, Tab wrap, first focus on the box, focus return to the opener. Thin on purpose:
  // header/body/footer stay with the caller as `children`.
  import { onMount, untrack } from "svelte";
  import type { Toast } from "$lib/toasts/toast-queue";
  import type { Snippet } from "svelte";

  let {
    close,
    ariaLabel,
    dialogClass,
    children,
  }: {
    /** Called by backdrop press and Escape: may differ from the visible close button (the inspector's X backs up to the
     *  manager, Escape fully closes). A caller may refuse (the profile editor asks first). */
    close: () => void;
    ariaLabel: string;
    /** Size and layout only; a caller's max-width/max-height wins over the reset in app.css. */
    dialogClass: string;
    children: Snippet;
  } = $props();

  let dialog: HTMLDialogElement | undefined = $state();
  /** No `showModal` (WebKit before 15.4): opens in place, fixed, dim shadow and Tab wrap, page behind stays live. */
  let fallback = $state(false);
  const id = Symbol();
  const isTop = $derived(stack[stack.length - 1] === id);
  /** Highest toast id already read out: those shown while this dialog was not on top, before mount included (`onMount`
   *  stacks it, so the first run is not on top): the root region or the top dialog read them. Ids only grow (`ToastQueue`). */
  let seen = 0;
  /** The polite region holds the newest toast only while no newer one was shown: an older toast coming back to the
   *  top (newest expired or dismissed) is not re-inserted, so not re-read. */
  let mirror = $state<Toast | null>(null);
  $effect.pre(() => {
    const t = toasts.toasts.at(-1);
    if (!isTop) {
      seen = Math.max(seen, t?.id ?? 0);
      mirror = null;
    } else if (t && t.id > seen) {
      seen = t.id;
      mirror = t;
    } else if (t?.id !== untrack(() => mirror?.id)) mirror = null;
  });
  let destroyed = false;

  onMount(() => {
    const d = dialog!;
    const active = document.activeElement as HTMLElement | null;
    const opener = active && active !== document.body ? active : lastPressed;
    const host = opener?.closest("dialog");
    const chain = host ? (openers.get(host) ?? []) : [];
    openers.set(d, [...(opener ? [opener] : []), ...chain]);
    stack = [...stack, id];
    dismissers.set(id, dismiss);
    if (typeof d.showModal === "function") d.showModal();
    else {
      d.setAttribute("open", "");
      fallback = true;
    }
    const first = d.querySelector<HTMLElement>("[data-autofocus]");
    if (first) {
      first.focus();
      if (first instanceof HTMLInputElement) first.setSelectionRange(first.value.length, first.value.length);
    } else d.focus();

    return () => {
      destroyed = true;
      stack = stack.filter((s) => s !== id);
      dismissers.delete(id);
      // Svelte removes the dialog before teardown, so `activeElement` is already body: the only test. Never robs a newly opened dialog or moved focus.
      const a = document.activeElement;
      if (a && a !== document.body) return;
      for (const el of openers.get(d) ?? []) {
        if (el.isConnected) {
          el.focus();
          return;
        }
      }
    };
  });

  function dismiss() {
    if (!destroyed) close();
  }

  function onKey(e: KeyboardEvent) {
    const d = dialog!;
    if (e.key === "Escape") {
      e.preventDefault();
      dismiss();
    } else if (e.key === "Tab") {
      const stops = tabStops(d);
      const a = document.activeElement;
      if (stops.length === 0) {
        e.preventDefault();
        d.focus();
      } else if (e.shiftKey && (a === d || a === stops[0])) {
        e.preventDefault();
        stops[stops.length - 1].focus();
      } else if (!e.shiftKey && a === stops[stops.length - 1]) {
        e.preventDefault();
        stops[0].focus();
      }
    }
  }

  // Outside = the press targets the dialog itself beyond its rect (the box's own padding also targets it).
  function outsideBox(e: MouseEvent): boolean {
    const d = dialog!;
    if (e.target !== d) return false;
    const r = d.getBoundingClientRect();
    return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
  }
  // Dismiss on the click completing a backdrop press, not the press itself: its default focus action runs after pointerdown and would take focus back from the restored opener.
  let pressedBackdrop = false;
  function onPointer(e: PointerEvent) {
    pressedBackdrop = outsideBox(e);
  }
  function onClick(e: MouseEvent) {
    const was = pressedBackdrop;
    pressedBackdrop = false;
    if (was && outsideBox(e)) dismiss();
  }

  // Other close requests and a refused native close: ask the caller, reopen if it stayed mounted.
  function onCancel(e: Event) {
    e.preventDefault();
    dismiss();
  }
  function onClose() {
    const d = dialog!;
    if (destroyed) return;
    const had = document.activeElement;
    close();
    queueMicrotask(() => {
      if (destroyed || d.open || typeof d.showModal !== "function") return;
      d.showModal();
      if (had instanceof HTMLElement && d.contains(had)) had.focus();
      else d.focus();
    });
  }
</script>

<!-- A dialog owns Escape, the Tab wrap and a backdrop press. -->
<!-- ManualConnectForm's focus restore finds this element via `closest("dialog, [role=dialog]")`. -->
<!-- Only the top dialog dims: its backdrop covers the lower one, which clears the browser default dim. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<!-- svelte-ignore a11y_click_events_have_key_events -->
<dialog
  bind:this={dialog}
  tabindex="-1"
  aria-label={ariaLabel}
  onkeydown={onKey}
  onpointerdown={onPointer}
  onclick={onClick}
  oncancel={onCancel}
  onclose={onClose}
  class="modal-box bg-white rounded-xl shadow-2xl border border-slate-200 overflow-hidden p-0 m-auto animate-fade-in {isTop ? (fallback ? 'ring-[100vmax] ring-slate-900/40' : 'backdrop:bg-slate-900/40 backdrop:backdrop-blur-[8px]') : 'backdrop:bg-transparent'} {dialogClass}"
  class:fallback
>
  {@render children()}
  {#if isTop}
    <div class="sr-only" role="status" aria-live="polite">
      {#each mirror ? [mirror] : [] as toast (toast.id)}
        <p>{toast.message}</p>
      {/each}
    </div>
  {/if}
</dialog>

<style>
  @keyframes fade-in {
    from { opacity: 0; }
    to   { opacity: 1; }
  }
  .animate-fade-in { animation: fade-in 0.12s ease-out; }
  /* A caller's `flex` utility would show a closed dialog (unlayered wins over utilities), and focus would land in it before showModal(). */
  dialog:not([open]) { display: none; }
  /* Dim and blur are the `backdrop:` classes (a raw colour here fails tone_vocabulary); the fallback's dim is its 100vmax ring. */
  dialog::backdrop { animation: fade-in 0.12s ease-out; }
  dialog.fallback {
    position: fixed;
    z-index: 50;
    inset: 0;
  }
</style>
