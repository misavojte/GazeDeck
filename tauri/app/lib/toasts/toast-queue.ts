export interface Toast {
  id: number;
  level: "error" | "warn" | "info";
  message: string;
  ts: number;
  /** Stays until clicked. Every error is sticky. */
  sticky?: boolean;
}

/** Time source (fake in tests). Pass arrow wrappers: a bare `setTimeout` called as `clock.setTimeout` throws Illegal invocation. */
export interface ToastClock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

/** Life of a non-sticky toast, ms. Errors never expire (a disk losing rows must not vanish). */
const LIFE: Record<Exclude<Toast["level"], "error">, number> = { info: 4000, warn: 4000 };

/** Toasts and expiry. While any holder holds (list open, tile hovered or focused) nothing expires; the last
 *  release resumes each with its remaining time. A sticky repeat (same level and message) replaces the shown
 *  one. Plain TS, no runes, so tests skip the Svelte compiler. */
export class ToastQueue {
  private list: Toast[] = [];
  private counter = 0;
  private timers = new Map<number, { handle?: unknown; left: number; since: number }>();
  /** Expiry is paused while non-empty. Hover and focus are separate holders. */
  private holders = new Set<unknown>();

  /** `onChange` gets a new array each time (a reused one could be missed by the state proxy). */
  constructor(
    private clock: ToastClock,
    private onChange: (toasts: Toast[]) => void,
  ) {}

  push(level: Toast["level"], message: string, sticky = false): number {
    const id = ++this.counter;
    const keep = sticky || level === "error";
    // A repeat moves to the newest place under a new id: announced again.
    const rest = keep ? this.list.filter((t) => !(t.sticky && t.level === level && t.message === message)) : this.list;
    this.set([...rest, { id, level, message, ts: this.clock.now(), sticky: keep }]);
    if (level !== "error" && !keep) {
      this.timers.set(id, { left: LIFE[level], since: 0 });
      if (this.holders.size === 0) this.arm(id);
    }
    return id;
  }

  dismiss(id: number) {
    const t = this.timers.get(id);
    if (t) this.clock.clearTimeout(t.handle);
    this.timers.delete(id);
    if (this.list.some((x) => x.id === id)) this.set(this.list.filter((x) => x.id !== id));
  }

  /** First hold pauses each timer keeping its remainder; last release resumes. */
  hold(holder: unknown, on: boolean) {
    const was = this.holders.size > 0;
    if (on) this.holders.add(holder);
    else this.holders.delete(holder);
    const held = this.holders.size > 0;
    if (held === was) return;
    for (const [id, t] of this.timers) {
      if (held) {
        this.clock.clearTimeout(t.handle);
        t.left = Math.max(0, t.left - (this.clock.now() - t.since));
      } else this.arm(id);
    }
  }

  private arm(id: number) {
    const t = this.timers.get(id);
    if (!t) return;
    t.since = this.clock.now();
    t.handle = this.clock.setTimeout(() => this.dismiss(id), t.left);
  }

  private set(next: Toast[]) {
    this.list = next;
    this.onChange(next);
  }
}
