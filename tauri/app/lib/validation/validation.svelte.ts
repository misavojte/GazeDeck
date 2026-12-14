// Episodes in flight and completed this session, live checkmarks, nodding step, per-device status (tiles, Stop footer).
// Imports toasts, devices, profiles (`core/tests/layering.rs`). Session facts (busy, 1 Hz clock, status held at Stop) live here; the recorder writes them.

import * as api from "../api";
import { devices } from "../devices/devices.svelte";
import { profiles } from "../profiles/profiles.svelte";
import { surfaceInSentence, validationSurface, validationSurfaceIndex } from "../profiles/surfaces";
import { toasts } from "../toasts/toasts.svelte";
import { POSE_HOLD_MS } from "./episode-progress";
import { completionSentence } from "./episode-verdict";
import { lagView } from "./scene-timing";
import type { DeviceLiveState, DeviceScore, EpisodeProgress, DeviceStatus, DeviceValidations, EpisodeVerdict, NodProgress, SurfaceLiveState, TargetScore } from "../types";

interface CompletedValidation {
  episodeId: string;
  /** Episodes are per device. */
  deviceId: number;
  /** Date.now() at Complete; the "time since" column ticks from here. */
  completedAt: number;
  /** Targets matched / defined on this device. */
  matched: number;
  total: number;
  device: DeviceScore;
  /** The backend's verdict. */
  verdict: EpisodeVerdict;
  /** Every failed condition, worst first. */
  conditions: EpisodeVerdict[];
  /** The backend's sentence per condition, same order. */
  conditionNotes: string[];
  /** Matched targets' metrics are per-target evidence (`EpisodeVerdict::matches_trusted`). */
  matchesTrusted: boolean;
  /** This episode's Complete warnings, verbatim, in order; the toast lasts 4 s, the detail modal keeps them. */
  warnings: string[];
  /** Scene lag this episode applied to the live gaze, ms, or null. */
  lagAppliedMs: number | null;
  /** Is a validation at all (`EpisodeVerdict::usable`), from the answer. */
  usable: boolean;
  /** The nod's lag is usable (`LagScore::usable`), from the answer. */
  lagUsable: boolean;
  /** "Validation N" the backend numbered from the journal, as analysis will; null: not in the journal. */
  number: number | null;
}

/** A refused validation start: why, and whether the panel shows it as text. */
interface StartBlock {
  reason: string;
  shown: boolean;
}

interface ActiveValidation {
  episodeId: string;
  deviceId: number;
  targetCount: number;
  /** Date.now() at Start: drives the timer and the points-step cap. */
  startedAt: number;
  /** Date.now() at nodding start (`validationNodStart`); null during the points step. Complete waits for it. */
  nodStartedAt: number | null;
  /** Nodding score so far (`validationNodProgress`, polled each second); null until the first answer. */
  timing: NodProgress | null;
  /** Trackers active at Start; one activated later gets no tile action until this episode ends. */
  startedWith: number[];
}

/** One device's validation: tile and Stop footer read it.
 *  `unavailable`: the app says the profile does not validate, or does not list the device; nothing is said.
 *  `done`: newest episode this WebView completed; `verdict` is the backend's, `lagAppliedMs` the lag the live gaze
 *  carries now (newest episode that applied one), `usable` the backend count's word (null: not counted yet; unknown is never zero).
 *  `counted`: no local episode, but the backend count lists completed ones (WebView reload). */
type ValidationStatus =
  | { kind: "unavailable" }
  | { kind: "active"; elapsedS: number }
  | {
      kind: "done";
      n: number | null;
      matched: number;
      total: number;
      verdict: EpisodeVerdict;
      lagAppliedMs: number | null;
      usable: boolean | null;
    }
  | { kind: "counted"; completed: number; usable: number }
  | { kind: "none" };

/** Tile line asking for a validation, or null; the "Validate <device>" action shows exactly when it is not null.
 *  Null once the session counts failed disk writes: validation is refused then (`startBlock` names why). */
export function validationAsk(v: ValidationStatus | null): string | null {
  if (devices.writeFailed) return null;
  switch (v?.kind) {
    case "none":
      return "Not validated yet.";
    case "counted":
      return v.usable > 0 ? null : "None usable. Run validation again.";
    case "done":
      return v.lagAppliedMs != null ? null : "Timing not measured yet. Run validation again.";
    default:
      return null;
  }
}

class Validation {
  // ── Session facts written by the recorder ──
  /** A session start or stop is in flight. */
  sessionBusy = $state(false);
  /** 1 Hz wall clock for every "time since" readout; ticks only while live. */
  now = $state(Date.now());
  /** Each device's status as at the Stop click; tiles hold it until the summary opens, not the emptied local state. */
  stoppingStatus = $state<Record<number, ValidationStatus> | null>(null);

  // ── Episodes ──
  /** Newest frame with a validation-surface pose per device: a refused frame within POSE_HOLD_MS shows this one. */
  private validationPoseSeen = $state<Record<number, { at: number; surface: SurfaceLiveState }>>({});
  /** In flight, by device id (one wearer, one tracker, one score). */
  activeValidations = $state<Record<number, ActiveValidation>>({});
  /** Ended episodes by device: last status read sent at the end. Until a later read lands, the evidence predates the count. */
  private endedAtRead = $state<Record<number, number>>({});
  /** The app's progress per device, newest live state of the device's episode, with `Date.now()` on arrival. */
  private episodeProgress = $state<Record<number, { progress: EpisodeProgress; at: number }>>({});
  /** Completed this session, all devices, in completion order. `validationNumber` gives the per-device number
   *  the offline analysis uses (cancelled episodes consume none). Cleared by `clearSession`. */
  validations = $state<CompletedValidation[]>([]);
  /** Episode whose per-target results the canvas shows, only while its device is selected. Set by a row click only:
   *  the canvas stays free for the task after Complete; a new start clears it so an older episode never returns.
 *  One global: a start on any device clears it, harmless while only the selected device's episode shows. */
  selectedEpisodeId = $state<string | null>(null);
  get selectedValidation(): CompletedValidation | null {
    const id = this.selectedEpisodeId;
    if (id === null) return null;
    const v = this.validations.find((x) => x.episodeId === id) ?? null;
    return v && v.deviceId === devices.selectedDeviceId ? v : null;
  }
  get activeValidation(): ActiveValidation | null {
    const id = devices.selectedDeviceId;
    return id === null ? null : (this.activeValidations[id] ?? null);
  }
  get anyValidationActive(): boolean {
    return Object.keys(this.activeValidations).length > 0;
  }
  get validatingDevices(): DeviceStatus[] {
    return devices.activeDevices.filter((d) => d.device_id in this.activeValidations);
  }
  /** The app lists the device with no usable episode here; one in flight does not count, Stop cancels it. */
  lacksUsableValidation(deviceId: number): boolean {
    const b = this.backendValidation(deviceId);
    const ended = this.endedAtRead[deviceId];
    if (ended !== undefined && devices.statusRead <= ended) return false;
    return (b?.state === "none" || b?.state === "done" || b?.state === "in_progress") && b.usable === 0;
  }
  /** The app's word on the device in the open recording, or null (unknown). */
  private backendValidation(deviceId: number): DeviceValidations | null {
    if (!devices.evidence.active) return null;
    return devices.evidence.validations.find((v) => v.device_id === deviceId) ?? null;
  }

  /** Devices mid-episode with the link down (otherwise invisible while the episode keeps "recording"); the link
   *  distinguishes a stream still coming up from one that stopped. */
  get stalledDeviceLabels(): string[] {
    return devices.lostDevices
      .filter((d) => d.device_id in this.activeValidations)
      .map((d) => d.label);
  }

  /** Called after `devices.noteLiveState` has stored the state. `episode` undefined = a poll reply, which carries no
   *  progress: the shown progress stays. */
  noteLiveState(deviceId: number, state: DeviceLiveState, episode?: EpisodeProgress | null) {
    const ap = profiles.activeProfile;
    const vi = ap ? validationSurfaceIndex(ap.surfaces) : -1;
    const vsl = state.surfaces?.[vi];
    if (vsl?.pose_valid) this.validationPoseSeen = { ...this.validationPoseSeen, [deviceId]: { at: Date.now(), surface: vsl } };
    const active = this.activeValidations[deviceId];
    if (!active || episode?.episode_id !== active.episodeId) return;
    const now = Date.now();
    this.episodeProgress = { ...this.episodeProgress, [deviceId]: { progress: episode, at: now } };
    this.maybeStartNod(deviceId, now);
  }

  /** Seconds until the app's cap makes nodding due, counted down from its last word; null before one arrived. */
  nodDueInS(deviceId: number, now: number): number | null {
    const seen = this.episodeProgress[deviceId];
    if (!seen) return null;
    return seen.progress.nod_due ? 0 : Math.max(0, seen.progress.nod_due_in_s - (now - seen.at) / 1000);
  }

  /** Recorder's 1 Hz tick: the cap holds even when a device stops sending live states. */
  tick(now: number) {
    for (const id of Object.keys(this.activeValidations)) {
      this.maybeStartNod(Number(id), now);
      this.pollNodTiming(Number(id));
    }
  }

  /** Starts nodding once the app says it is due, and marks it in the recording (targets score before the mark, lag after).
   *  The 1 Hz tick counts the app's last `nod_due_in_s` down, so a stalled event stream still reaches the cap. */
  private maybeStartNod(deviceId: number, now: number) {
    const active = this.activeValidations[deviceId];
    if (!active || active.nodStartedAt !== null) return;
    if (this.nodDueInS(deviceId, now) !== 0) return;
    this.activeValidations = { ...this.activeValidations, [deviceId]: { ...active, nodStartedAt: now } };
    api.validationNodStart(active.episodeId).catch((e) => {
      toasts.pushToast("error", `${devices.deviceLabel(deviceId)}: nodding step not marked: ${e}`);
    });
  }

  get activeProgress(): EpisodeProgress | null {
    const a = this.activeValidation;
    return a ? (this.episodeProgress[a.deviceId]?.progress ?? null) : null;
  }

  private noteEnded(deviceId: number) {
    this.endedAtRead = { ...this.endedAtRead, [deviceId]: devices.statusIssued };
  }

  private dropActiveValidation(deviceId: number) {
    const next = { ...this.activeValidations };
    delete next[deviceId];
    this.activeValidations = next;
    const progress = { ...this.episodeProgress };
    delete progress[deviceId];
    this.episodeProgress = progress;
  }

  /** Cleared when a stop succeeded: a stale list would overlay the next canvas. */
  clearSession() {
    this.activeValidations = {};
    this.episodeProgress = {};
    this.validations = [];
    this.selectedEpisodeId = null;
  }

  /** The selected device's episode is in its nodding step. */
  get nodPhase(): boolean {
    const a = this.activeValidation;
    return !!a && a.nodStartedAt !== null;
  }

  /** Target the gaze is on by the app's word (matcher's radius), or null (canvas highlight). That device's gaze
   *  only: another tracker's gaze is not its episode's, so its canvas shows no cue. */
  gazeTargetOf(deviceId: number | null): string | null {
    if (deviceId === null) return null;
    return this.episodeProgress[deviceId]?.progress.gaze_target ?? null;
  }

  /** Target held while nodding, the app's (the point the lag score holds). */
  get nodTargetLabel(): string | null {
    return this.activeProgress?.hold_target ?? null;
  }

  /** Guards double-fired invokes (a double-click on Complete would error the second call); reactive, disables the tiles' Validate actions. */
  private busyAction = $state(false);
  get validationBusy(): boolean {
    return this.busyAction;
  }

  /** Every device mid-episode has a valid pose; devices not validated do not count (a second participant looking away must not alarm). */
  get validatingPosesValid(): boolean {
    return this.validatingDevices.every((d) => this.validationPoseValid(d.device_id));
  }

  /** The validation surface has a pose on the newest frame or within POSE_HOLD_MS (one refused frame
   *  must not raise the warning; projection and score interpolate over it). Another surface does not count. */
  validationPoseValid(deviceId: number): boolean {
    const i = profiles.activeProfile ? validationSurfaceIndex(profiles.activeProfile.surfaces) : -1;
    if (devices.liveStates[deviceId]?.surfaces?.[i]?.pose_valid === true) return true;
    const seen = this.validationPoseSeen[deviceId];
    return !!seen && Date.now() - seen.at < POSE_HOLD_MS;
  }

  /** State to draw targets from: newest frame's, or the last posed one within POSE_HOLD_MS (markers do not blink out). */
  validationSurfaceShown(deviceId: number | null): SurfaceLiveState | undefined {
    if (deviceId === null) return undefined;
    const i = profiles.activeProfile ? validationSurfaceIndex(profiles.activeProfile.surfaces) : -1;
    const now = devices.liveStates[deviceId]?.surfaces?.[i];
    if (now?.pose_valid) return now;
    const seen = this.validationPoseSeen[deviceId];
    return seen && Date.now() - seen.at < POSE_HOLD_MS ? seen.surface : now;
  }

  /** One score request at a time per device. */
  private nodPolling = new Set<number>();

  /** Scores nodding once a second; once timing is measured the episode completes itself, so the wearer nods only as long
   *  as needed. */
  private pollNodTiming(deviceId: number) {
    const active = this.activeValidations[deviceId];
    if (!active || active.nodStartedAt === null || this.nodPolling.has(deviceId)) return;
    this.nodPolling.add(deviceId);
    api
      .validationNodProgress(active.episodeId)
      .then((p) => {
        const now = this.activeValidations[deviceId];
        if (!now || now.episodeId !== p.episode_id) return;
        this.activeValidations = { ...this.activeValidations, [deviceId]: { ...now, timing: p } };
        if (p.measured) {
          void this.completeValidation(deviceId);
        }
      })
      .catch(() => {
        // Completed or cancelled meanwhile.
      })
      .finally(() => this.nodPolling.delete(deviceId));
  }

  validationsFor(deviceId: number): CompletedValidation[] {
    return this.validations.filter((v) => v.deviceId === deviceId);
  }

  validationNumber(v: CompletedValidation): number | null {
    return v.number;
  }

  validationStatus(deviceId: number): ValidationStatus {
    const held = this.stoppingStatus?.[deviceId];
    if (held) return held;
    const count = this.backendValidation(deviceId);
    if (!count || count.state === "unavailable") return { kind: "unavailable" };
    const active = this.activeValidations[deviceId];
    if (active) {
      return {
        kind: "active",
        elapsedS: Math.max(0, Math.floor((this.now - active.startedAt) / 1000)),
      };
    }
    const done = this.validationsFor(deviceId);
    const last = done[done.length - 1];
    if (!last) {
      return count.completed > 0 ? { kind: "counted", completed: count.completed, usable: count.usable } : { kind: "none" };
    }
    // An episode whose nod gave no usable lag leaves the previous one in force.
    const lagAppliedMs = done.reduce<number | null>((lag, v) => v.lagAppliedMs ?? lag, null);
    return {
      kind: "done",
      n: last.number,
      matched: last.matched,
      total: last.total,
      verdict: last.verdict,
      lagAppliedMs,
      // A count behind this WebView's scored episodes (failed poll) is unknown unless one of them was usable; never zero.
      usable: count.completed >= done.length ? count.usable > 0 : done.some((v) => v.usable) ? true : null,
    };
  }

  /** Row click shows that episode's results on the canvas; again hides them. */
  toggleSelectedValidation(episodeId: string) {
    this.selectedEpisodeId = this.selectedEpisodeId === episodeId ? null : episodeId;
  }

  /** Why a start on `deviceId` is refused now, or null: the one rule the panel button, the tile action and
   *  `startValidation` share. `shown`: nothing else on screen says it; false = passing state, or said elsewhere
   *  (write-failed: the Stop line); read as the button's description only. */
  startBlock(deviceId: number | null): StartBlock | null {
    if (!devices.validates) {
      return { reason: "This study does not validate: validation is off, the study does not record, or no surface has targets. Change it in the profile to validate.", shown: true };
    }
    if (deviceId === null || !devices.activeDevices.some((d) => d.device_id === deviceId)) {
      return { reason: "This tracker is not active in this session. Select another to validate.", shown: true };
    }
    // Session-wide and permanent: ahead of the lost link, whose reason promises a start once it is back. Not shown:
    // the Stop line says it (`recorder.stopConsequences`, same `devices.writeFailed`, same `sessionBusy` gate).
    if (!this.sessionBusy && devices.writeFailed) {
      return { reason: "This recording lost rows to failed disk writes: validate in a new recording.", shown: false };
    }
    if (devices.lostDevices.some((d) => d.device_id === deviceId)) {
      return { reason: "This tracker's connection is lost. Start validation once it is back.", shown: true };
    }
    if (this.sessionBusy) return { reason: "The session is stopping. Validation cannot start now.", shown: false };
    if (this.busyAction) {
      return { reason: "Another validation action is still running. Validate once it has finished.", shown: false };
    }
    if (this.activeValidations[deviceId]) return { reason: "This tracker's validation episode is already running.", shown: false };
    return null;
  }

  /** Starts an episode and shows its device. A refused start changes nothing, so it never moves the selection. */
  async startValidation(deviceId: number) {
    // Defensive: both buttons already refuse through `startBlock`; a start from elsewhere must too.
    if (this.startBlock(deviceId)) return;
    const label = devices.deviceLabel(deviceId);
    devices.selectDevice(deviceId);
    const startedWith = devices.activeDevices.map((d) => d.device_id);
    this.busyAction = true;
    try {
      const res = await api.validationStart(deviceId);
      this.activeValidations = {
        ...this.activeValidations,
        [res.device_id]: {
          episodeId: res.episode_id,
          deviceId: res.device_id,
          targetCount: res.target_count,
          startedAt: Date.now(),
          nodStartedAt: null,
          timing: null,
          startedWith,
        },
      };
      // The operator moved on: an earlier episode's rings must not return when this one completes.
      this.selectedEpisodeId = null;
      // The steps show before the first live state carries progress (a stalled stream counts down from here).
      this.episodeProgress = { ...this.episodeProgress, [res.device_id]: { progress: res.progress, at: Date.now() } };
      // Again after the reply: a click on another tile meanwhile must not hide this episode.
      devices.selectDevice(deviceId);
      if (!this.validationPoseValid(deviceId)) {
        const vs = validationSurface(profiles.activeProfile);
        toasts.pushToast(
          "warn",
          `${label}: ${surfaceInSentence(vs?.name, "the validation surface")} is not currently detected. Validation records data loss until the camera sees its tags.`,
        );
      }
    } catch (e) {
      toasts.pushToast("error", `${label}: validation start failed: ${e}`);
    }
    this.busyAction = false;
  }

  getTargetMetrics(label: string): TargetScore | null {
    const sel = this.selectedValidation;
    if (!sel) return null;
    return sel.device.targets.find((t) => t.label === label) ?? null;
  }

  /** The selected device's episode, or `deviceId`'s. */
  async completeValidation(deviceId?: number) {
    const active = deviceId === undefined ? this.activeValidation : (this.activeValidations[deviceId] ?? null);
    if (!active || this.validationBusy) return;
    // Every Complete entry point funnels here: nodding must have started, so an instant click never journals an empty episode.
    if (active.nodStartedAt === null) {
      const dueS = this.nodDueInS(active.deviceId, Date.now());
      const atMost = dueS === null ? "" : ` (${Math.max(1, Math.ceil(dueS))} s at most)`;
      toasts.pushToast("warn", `Points first: the nodding step starts once every point is ticked${atMost}, or Cancel.`);
      return;
    }
    this.busyAction = true;
    try {
      const res = await api.validationComplete(active.episodeId);
      // Read the backend count before the device leaves the in-flight set, or the Stop line names it for a poll; a failed read holds the line until one lands.
      this.noteEnded(active.deviceId);
      await devices.refreshStatus();
      this.dropActiveValidation(active.deviceId);
      const label = devices.deviceLabel(res.device_id);

      for (const w of res.warnings) toasts.pushToast("warn", `${label}: ${w}`);

      const matched = res.device.targets.filter((t) => t.matched_fixation).length;
      const total = res.device.targets.length;
      this.validations = [
        ...this.validations,
        {
          episodeId: res.episode_id,
          deviceId: res.device_id,
          completedAt: Date.now(),
          matched,
          total,
          device: res.device,
          verdict: res.verdict,
          conditions: res.conditions,
          conditionNotes: res.condition_notes,
          matchesTrusted: res.matches_trusted,
          warnings: [...res.warnings],
          lagAppliedMs: res.lag_applied_ms,
          usable: res.usable,
          lagUsable: res.lag_usable,
          number: res.number,
        },
      ];
      const passed = res.verdict === "all_matched";
      const timing = lagView(res.device.lag, res.lag_usable, res.lag_applied_ms, validationSurface(profiles.activeProfile)?.name, passed);
      // Tile badge, row chip and status line show the rest; a warn is the operator's cue to run it again.
      if (timing.tone === "neutral") toasts.pushToast("warn", `${label}: ${timing.sentence}`);
      // The status line follows the selected device only: another device's result needs its own announcement.
      if (res.device_id !== devices.selectedDeviceId) {
        toasts.pushToast("info", completionSentence(res.number, label, res.verdict, matched, total));
      }
    } catch (e) {
      toasts.pushToast("error", `Validation complete failed: ${e}`);
      // A refused or failed complete has ended the episode in the backend (`validation_complete`).
      this.noteEnded(active.deviceId);
      await devices.refreshStatus();
      this.dropActiveValidation(active.deviceId);
    }
    this.busyAction = false;
  }

  /** After a reload: an episode the backend holds and this window did not start lost its points and nod state, so Complete
   *  would score blind. Cancelled (journal names the reload); the operator starts it again. */
  async cancelOrphanedEpisodes() {
    const orphans = devices.evidence.validations.filter((v) => v.episode_id && !this.activeValidations[v.device_id]);
    if (orphans.length === 0) return;
    for (const v of orphans) {
      const label = devices.deviceLabel(v.device_id);
      try {
        await api.validationCancel(v.episode_id!, "the GazeDeck window reloaded during the episode");
        toasts.pushToast("warn", `${label}: validation cancelled when the window reloaded; start it again`);
      } catch (e) {
        // Stop still closes it in the journal.
        toasts.pushToast("error", `${label}: the validation running before the reload could not be cancelled: ${e}`);
      }
    }
    await devices.refreshStatus();
  }

  async cancelValidation(reason: string) {
    const active = this.activeValidation;
    if (!active || this.validationBusy) return;
    this.busyAction = true;
    try {
      await api.validationCancel(active.episodeId, reason);
      this.dropActiveValidation(active.deviceId);
      toasts.pushToast("warn", `${devices.deviceLabel(active.deviceId)}: validation episode cancelled`);
    } catch (e) {
      toasts.pushToast("error", `Validation cancel failed: ${e}`);
    }
    this.busyAction = false;
  }
}

export const validation = new Validation();
