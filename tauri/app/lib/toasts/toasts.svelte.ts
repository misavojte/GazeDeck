// The one queue features report outcomes through; imports no other store (`core/tests/layering.rs`).

import { untrack } from "svelte";
import { ToastQueue, type Toast } from "./toast-queue";

class Toasts {
  toasts = $state<Toast[]>([]);
  /** Expiry pauses while the list is open or a tile has pointer/focus. Arrow wrappers: a bare global timer called as a method throws Illegal invocation. */
  private toastQueue = new ToastQueue(
    { now: () => Date.now(), setTimeout: (f, ms) => setTimeout(f, ms), clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>) },
    (t) => (this.toasts = t),
  );

  #slots = $state({ status: "", alert: "" });
  /** The current screen's polite status sentence; per-second counts never enter it (each change is read out). */
  get status(): string {
    return this.#slots.status;
  }
  /** Data-loss sentence for the root role=alert region. */
  get alert(): string {
    return this.#slots.alert;
  }

  /** The only writer of a slot. Call during component init: the effect lives and dies with the component. On
   *  teardown or a new text it clears the slot only if it still holds this writer's text, so a screen torn down
   *  after its successor mounted does not wipe the successor's line. */
  announce(slot: "status" | "alert", text: () => string) {
    $effect(() => {
      const mine = text();
      if (!mine) return;
      untrack(() => (this.#slots[slot] = mine));
      return () => untrack(() => {
        if (this.#slots[slot] === mine) this.#slots[slot] = "";
      });
    });
  }

  pushToast(level: Toast["level"], message: string, opts: { sticky?: boolean } = {}) {
    this.toastQueue.push(level, message, opts.sticky === true);
  }

  dismissToast(id: number) {
    this.toastQueue.dismiss(id);
  }

  /** Expiry is paused while any holder holds. */
  holdToasts(holder: unknown, on: boolean) {
    this.toastQueue.hold(holder, on);
  }
}

export const toasts = new Toasts();
