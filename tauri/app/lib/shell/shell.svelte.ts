// App lifecycle (boot order, 1 Hz status poll, the one set of event listeners, auto discovery), the main screen, the DEV test hook.
// Top of the feature stores: imports every other, none imports it (`core/tests/layering.rs`).

import { getVersion } from "@tauri-apps/api/app";
import type { UnlistenFn } from "@tauri-apps/api/event";
import * as api from "../api";
import { devices, linkLost } from "../devices/devices.svelte";
import { profiles } from "../profiles/profiles.svelte";
import { recorder } from "../recorder/recorder.svelte";
import { sessions } from "../sessions/sessions.svelte";
import { analysis } from "../sessions/analysis.svelte";
import { toasts } from "../toasts/toasts.svelte";
import type { ConsumerLeftPayload, DeviceLiveState, EpisodeProgress } from "../types";
import { validation } from "../validation/validation.svelte";
import { testHook } from "./test-hook";
import type { Mode, Screen } from "./screen";

/** A stimulus program left a recording (core sends it only while one is open). Closed on purpose (1000, 1001) is news, a
 *  crash a warning; none left a sticky one, so an operator who looked away still sees it. Host only: a toast naming the
 *  ephemeral port would not replace its sticky repeat. */
function consumerLeftToast({ peer, remaining, close_code }: ConsumerLeftPayload) {
  const host = peer.replace(/:\d+$/, "");
  const deliberate = close_code === 1000 || close_code === 1001;
  const what = deliberate ? "closed its connection" : "disconnected";
  const rest =
    remaining === 0
      ? "no program is receiving gaze"
      : `${remaining} other program${remaining === 1 ? " is" : "s are"} still receiving gaze`;
  return {
    level: deliberate ? ("info" as const) : ("warn" as const),
    sticky: !deliberate && remaining === 0,
    message: `Stimulus program at ${host} ${what}. Recording continues; ${rest}.`,
  };
}

class Shell {
  logFolder = $state("");
  appVersion = $state("");
  /** Full commit the running build was made from; `null` when none was recorded. */
  buildCommit = $state<string | null>(null);
  /** The recorder (start, warm-up, live, summary) is home; Analyse & export opens over it and closes back to it. */
  activeScreen = $state<Mode>("recorder");

  private statusInterval: ReturnType<typeof setInterval> | null = null;
  /** A tick is pending: skip the next, so a hung volume holds one blocking read, not one per second. */
  private statusTicking = false;
  private unlisten: UnlistenFn[] = [];
  private started = false;

  /** `false` until the profile state is read: otherwise the first paint shows the first-time landing page
   *  to an operator with profiles (both stores start empty). Flipped after `loadProfiles` +
   *  `loadActiveProfile` only; the slower session list does not gate the first screen. */
  booted = $state(false);

  get screen(): Screen {
    if (this.activeScreen === "analysis" && profiles.activeProfile) return "analysis";
    if (recorder.runScreen === "saved") return "saved";
    if (!profiles.activeProfile && profiles.profiles.length === 0) return "landing";
    if (!profiles.activeProfile) return "no-profile";
    return recorder.runScreen; // ready, preparing, live
  }

  /** Top-bar line exactly while the live screen shows, else the float stack; derived from the screen, never a mount. */
  get toastPlace(): "line" | "float" {
    return this.screen === "live" ? "line" : "float";
  }

  /** Order matters: the loss count reads the previous link, then devices stores the state, then validation ticks. */
  /** `episode` undefined = the poll's reply, which carries no progress. */
  private noteLiveState(deviceId: number, state: DeviceLiveState, episode?: EpisodeProgress | null) {
    const wasLost = linkLost(devices.liveStates[deviceId]?.link);
    devices.noteLiveState(deviceId, state);
    recorder.noteLinkState(wasLost, state.link);
    validation.noteLiveState(deviceId, state, episode);
  }

  // ── Lifecycle ──────────────────────────────────────────────────────────

  async start() {
    if (this.started) return;
    this.started = true;

    await profiles.loadProfiles();
    await profiles.loadActiveProfile();
    // Before the first paint of Start: a reload mid-session shows that session, never a Start the backend would refuse. The
    // session list (it walks every manifest) is not needed for it.
    // Disk awaited too: an in-flight read painted 'Disk space unknown'. Bounded 2 s by the backend, never throws. Must stay
    // before the status interval below: its read would set the latch and this await return at once.
    const before = devices.statusIssued;
    await Promise.all([devices.refreshStatus(), devices.refreshFreeDiskSpace()]);
    // A lost first read: the first newer poll resumes (`noteStatus`), no Start press needed.
    recorder.noteBootRead(before);
    await recorder.resumeOpenSession();
    this.booted = true;
    await sessions.loadRecordedSessions();
    // The app catches up on the active profile's reports; the Analyse table only shows it.
    void api.openAnalysis().catch(() => {});
    // Continues numbering after a restart unless the operator already typed; a resumed session keeps its label.
    if (recorder.runScreen === "ready") recorder.seedLabel();

    try {
      this.logFolder = await api.getLogFolder();
    } catch {}
    try {
      this.appVersion = await getVersion();
    } catch {}
    try {
      this.buildCommit = await api.getBuildCommit();
    } catch {}

    // 1 Hz status + live-state refresh: fallback if the event stream stalls.
    this.statusInterval = setInterval(async () => {
      // Own latch: a hung volume never holds the status tick.
      devices.tickFreeDiskSpace();
      if (this.statusTicking) return;
      this.statusTicking = true;
      try {
        await devices.refreshStatus();
        recorder.noteStatus();
        for (const d of devices.devices) {
          if (d.active) {
            try {
              const ls = await api.getLiveState(d.device_id);
              this.noteLiveState(d.device_id, ls);
            } catch {}
          }
        }
      } finally {
        this.statusTicking = false;
      }
    }, 1000);

    // Every AppEvent listener lives here; features get method calls.
    this.unlisten.push(
      await api.listenEvent("analysis:run", (run) => analysis.applyRun(run)),
      await api.listenEvent("export:gazemapper", (step) => analysis.applyExportStep("gazemapper", step)),
      await api.listenEvent("export:gazeplotter", (step) => analysis.applyExportStep("gazeplotter", step)),
      await api.listenEvent("device:connected", () => devices.refreshStatus()),
      await api.listenEvent("device:disconnected", () => devices.refreshStatus()),
      await api.listenEvent("device:live_state", ({ device_id, state, episode }) => {
        this.noteLiveState(device_id, state, episode);
      }),
      await api.listenEvent("device:log", ({ level, message, topic }) => {
        // By level and topic, every screen; core decides what is news (`device/supervisor.rs`). One home per topic:
        // a toast only where no persistent site says it.
        switch (topic) {
          case "general":
            break;
          case "link":
            return; // device row (warm-up and live) + live banner, both with the reason
          case "write_failures":
            return; // recording pill (count) + Stop line (advice, alert)
          default: {
            const unknown: never = topic;
            return unknown;
          }
        }
        if (level === "ERROR") toasts.pushToast("error", message);
        else if (level === "WARN") toasts.pushToast("warn", message);
      }),
      await api.listenEvent("consumer:left", (c) => {
        const t = consumerLeftToast(c);
        toasts.pushToast(t.level, t.message, { sticky: t.sticky });
      }),
      await api.listenEvent("device:warmup", (w) => recorder.noteWarmup(w)),
      await api.listenEvent("device:frame_server", ({ device_id, port }) => {
        devices.noteFrameServer(device_id, port);
      }),
      await api.listenEvent("device:window", (w) => {
        devices.noteWindow(w);
      }),
    );

    devices.startAutoDiscovery();
  }

  async stop() {
    if (!this.started) return;
    this.started = false;

    if (this.statusInterval) {
      clearInterval(this.statusInterval);
      this.statusInterval = null;
    }
    recorder.stopClock();
    devices.stopAutoDiscovery();
    for (const fn of this.unlisten) fn();
    this.unlisten = [];
  }
}

export const shell = new Shell();

// ui-review only (dev server; dropped in production). The target forwards to the owning store, never a snapshot.
if (import.meta.env.DEV) {
  Object.assign(globalThis, {
    __gazedeckTest: testHook({
      get toasts() {
        return toasts.toasts;
      },
      get toastPlace() {
        return shell.toastPlace;
      },
      get activeScreen() {
        return shell.activeScreen;
      },
      set activeScreen(screen) {
        shell.activeScreen = screen;
      },
      get runScreen() {
        return recorder.runScreen;
      },
      get warmupDeviceIds() {
        return recorder.warmupDevices.map((d) => d.device_id);
      },
      pushToast: (level, message, opts) => toasts.pushToast(level, message, opts),
      dismissToast: (id) => toasts.dismissToast(id),
      holdToasts: (holder, on) => toasts.holdToasts(holder, on),
      startValidation: (deviceId) => validation.startValidation(deviceId),
    }),
  });
}
