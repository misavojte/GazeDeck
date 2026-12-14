import type { Toast } from "../toasts/toast-queue";
import type { RunScreen } from "../recorder/run-screen";
import type { Mode } from "./screen";

/** Store surface the hook reaches, declared here so the ui-review compiler (no `$lib`, no runes) follows no store import. */
interface HookTarget {
  toasts: Toast[];
  readonly toastPlace: "line" | "float";
  activeScreen: Mode;
  readonly runScreen: RunScreen;
  readonly warmupDeviceIds: number[];
  pushToast(level: Toast["level"], message: string, opts?: { sticky?: boolean }): void;
  dismissToast(id: number): void;
  holdToasts(holder: unknown, on: boolean): void;
  startValidation(deviceId: number): Promise<void>;
}

/** DEV-only `globalThis.__gazedeckTest`: the toast and screen controls ui-review needs. */
export interface GazedeckTestHook {
  pushToast(level: Toast["level"], message: string, sticky?: boolean): void;
  clearToasts(): void;
  /** Pauses toast expiry (the queue's own holder mechanism) so a shot never races the 4 s life. */
  holdToasts(on: boolean): void;
  toastPlace(): "line" | "float";
  showScreen(screen: Mode): void;
  runScreen(): RunScreen;
  /** Trackers the warm-up would list now; read off the warm-up screen too. */
  warmupDeviceIds(): number[];
  /** A start request straight to the store, past both buttons' own refusal. */
  startValidation(deviceId: number): Promise<void>;
}

const HOLDER = "ui-review";

export function testHook(s: HookTarget): GazedeckTestHook {
  return {
    pushToast: (level, message, sticky = false) => s.pushToast(level, message, { sticky }),
    clearToasts: () => {
      for (const t of [...s.toasts]) s.dismissToast(t.id);
    },
    holdToasts: (on) => s.holdToasts(HOLDER, on),
    toastPlace: () => s.toastPlace,
    showScreen: (screen) => {
      s.activeScreen = screen;
    },
    runScreen: () => s.runScreen,
    warmupDeviceIds: () => s.warmupDeviceIds,
    startValidation: (deviceId) => s.startValidation(deviceId),
  };
}
