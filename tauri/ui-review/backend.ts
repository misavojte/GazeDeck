// A stateful stand-in for the Rust side of the Tauri shell, for the UI review
// harness only. It answers every command in `app/lib/api.ts` from fixtures and
// emits the events `lib/shell/shell.svelte.ts` listens to, so the real GUI code runs
// unchanged in a browser. Nothing here ships: the app never imports it.

import type { Page } from "@playwright/test";
import type { AnalysisRun, AppCommandMap, AppEventMap, MapperFailure, MapperWarning, BroadcasterStatus, EpisodeProgress, ClosedRecording, DeliveryDetail, DeviceLink, DeviceLiveState, DeviceScore, DeviceStatus, EpisodeVerdict, LastClosed, NodProgress, OutdatedCause, ProfileCheck, RecordedSessionInfo, RecordingStatus, RememberedAddress, SessionAnalysisStatus, StartFacts, StartReadiness, StudyProfile, SurfacePoseCounts, SystemStatus, ValidationEpisodeSummary, ValidationState, WindowPayload } from "../app/lib/types";
import * as fx from "./fixtures";
import { blank } from "./wire-blanks";
import { nodProgress } from "./wire-samples";
import { GAZEDECK_CLI, SHIM } from "./paths";
import { execFile } from "node:child_process";

export const FRAME_PORT = 47001;

type Handlers = {
  [K in keyof AppCommandMap]: (a: AppCommandMap[K]["args"]) => AppCommandMap[K]["ret"] | Promise<AppCommandMap[K]["ret"]>;
};

/** A second fixations refusal, unlike `FIXATIONS_UNREADABLE`: a manifest the run cannot read. */
export const FIXATIONS_MANIFEST_REFUSAL = "manifest.json lists no devices: ui-review mock";

/** An unreadable recording's fixations refusal as the app words it: path relative to the recording folder,
 *  never the folder (`dir_relative`; that test pins the wording, the device segment here is illustrative). */
export const FIXATIONS_UNREADABLE = "Pupil Neon 1/gazes.jsonl.zst cannot be read: ui-review mock";

export interface Scenario {
  profiles: StudyProfile[];
  activeProfileId: string | null;
  devices: DeviceStatus[];
  broadcaster: BroadcasterStatus;
  /** Answer of `get_build_commit`; null = a build with no recorded commit. */
  buildCommit: string | null;
  /** null: the backend cannot read the free space. */
  freeDiskBytes: number | null;
  /** The log folder is absent: the read came from an ancestor (an unmounted drive's mount point). */
  freeDiskFolderMissing: boolean;
  /** After this many answers `get_free_disk_space` never returns (a hung
   *  network share); null: it always answers. */
  freeDiskHangsAfter: number | null;
  recordings: fx.Sampled<RecordedSessionInfo>[];
  /** What `get_live_state` answers for an active device. */
  live: (deviceId: number) => DeviceLiveState;
  /** 1 Hz telemetry looks degraded (refusals, skipped frames). */
  degradedWindow: boolean;
  /** Applied to every 1 Hz window before it is pushed (a state the fixture lacks). */
  windowPatch: ((w: WindowPayload) => WindowPayload) | null;
  /** Each surface's own counts in a device's pose bins: `undefined` the
   *  fixture's default, `null` none (a backend before protocol 11). */
  windowSurfaces: (deviceId: number) => SurfacePoseCounts[] | null | undefined;
  /** Activation never reaches a decoded frame: the warm-up screen stays. */
  stuckInWarmup: boolean;
  /** `validation_nod_progress` reports the timing measured (the episode then completes itself). */
  nodMeasured: boolean;
  /** Written over the app's sampled `validation_nod_progress` answer (its `good_needed`). */
  nodProgress: Partial<NodProgress>;
  /** The link `get_live_state` reports while stuck in warm-up. */
  warmupLink: DeviceLink;
  /** `start_session` publishes its recording at once but its reply takes
   *  this long, so a Cancel can cross it (0: replies at once). */
  startReplyDelayMs: number;
  /** `start_session` stays in flight (cancellable) this long before any device is active (0: at once). */
  activationDelayMs: number;
  /** `set_active_profile` applies at once, its reply takes this long. */
  switchReplyDelayMs: number;
  /** `get_active_profile` replies after this long. */
  activeProfileReplyDelayMs: number;
  /** `check_start` replies after this long. */
  checkStartDelayMs: number;
  /** `check_start` rejects with this (null: answers). */
  checkStartError: string | null;
  /** `end_session` finds no recording open and returns null. */
  stopFindsNoRecording: boolean;
  /** `end_session` adds the folder it closed to the session list, as the real backend's footer write does. */
  stopListsRecording: boolean;
  /** `end_session` rejects once, as a close that failed (its footer.json could not be written): as the backend, the
   *  recording is ended anyway, devices stop, `last_closed` names the folder with the error. */
  endSessionRejectsOnce: boolean;
  /** `next_label` of the row `stopListsRecording` adds: the app's offer after the closed label (the mock computes no rule). */
  closedNextLabel: string | null;
  /** What `end_session` reports of the closed folder's listing entry: validation and quality, from one
   *  `listed_recording` call. This mock writes no folder, so a test names one catalogue row (`fx.closedListing`)
   *  and both come from it; `fx.qualityWith` only for sentinel sentences. */
  closed: fx.ClosedListing;
  /** The recording's failed disk writes while it records. */
  writeFailures: number;
  /** Per device id, its own failed disk writes while recording; absent = 0. The total stays `writeFailures`. */
  deviceWriteFailures: Record<number, number>;
  /** The backend records under no label whatever the client sent (a
   *  recording started without one). */
  recordsNoLabel: boolean;
  /** How long one recording's analysis takes, so a batch can be caught mid-run. */
  computeDelayMs: number;
  /** How long one recording of a gazeMapper batch or GazePlotter bundle takes, so its progress can be caught mid-run. */
  exportStepDelayMs: number;
  /** Non-null: `export_study_for_gazeplotter` throws (disk full) after stepping this many recordings. */
  studyExportFailsAfter: number | null;
  /** `set_active_profile` refuses, as the backend does during a session. */
  switchRefused: boolean;
  /** `connect_device_manual` rejects with this bare string, as Tauri invoke does; null = succeeds. */
  connectRefused: string | null;
  /** `SystemStatus.remembered`: remembered addresses no listed device holds, probed and failed. */
  remembered: RememberedAddress[];
  /** Why no profile opened at launch (the launch problem), or null. */
  profileProblem: string | null;
  /** A switch or create succeeds but settings.json cannot be written. */
  rememberFails: boolean;
  /** Folders moved or deleted outside GazeDeck: `open_session_folder`
   *  refuses them and the recording leaves the list. */
  goneFolders: string[];
  /** The folder new recordings are saved under (`session_dir`); a test sets
   *  one outside `fx.ROOT` for a log folder moved after recording. */
  savedRoot: string;
  /** What `validation_complete` judges, as the backend's `EpisodeVerdict`
   *  and its sentence in `warnings`; `conditions` defaults to the verdict
   *  alone, `condition_notes` to the catalogue's core sentence per condition,
   *  `device` to a good score; trust is the verdict's catalogue answer. */
  validationResult: { verdict: EpisodeVerdict; warnings: string[]; conditions?: EpisodeVerdict[]; condition_notes?: string[]; device?: DeviceScore; lag_usable?: boolean };
  /** `validation_complete` rejects, as the backend does when scoring
   *  fails; a test flips it back to see the retry. */
  validationCompleteRejects: boolean;
  /** What `get_session_validation_episodes` answers. */
  validationEpisodes: () => fx.Sampled<ValidationEpisodeSummary>[];
  /** What `get_session_delivery_detail` answers. */
  deliveryDetail: fx.Sampled<DeliveryDetail>;
  /** When set, `get_session_delivery_detail` rejects with it. */
  deliveryDetailRejects: string | null;
  /** Recording paths whose `compute_session_fixations` /
   *  `compute_session_delivery` rejects, as a run on an unreadable recording
   *  does; every other compute outside a session succeeds and its status reads current.
   *  Fixations: path -> what its rejection says. */
  fixationsRejects: Record<string, string>;
  /** Recording paths whose fixations report counts this many (a count of another width than the samples' four digits). */
  fixationCounts: Record<string, number>;
  /** Recording paths whose fixations report has no inside count (no surface size recorded). */
  fixationsNoInside: string[];
  /** Recording paths whose latency report reads outdated for these causes. */
  deliveryOutdated: Record<string, OutdatedCause[]>;
  /** Recording paths whose fixations report reads outdated for these causes. */
  fixationsOutdated: Record<string, OutdatedCause[]>;
  /** `export_study_for_gazeplotter` leaves these current recordings out: path -> the backend's reason (a cause the GUI cannot see before the click). */
  studyLeftOut: Record<string, string>;
  /** `get_sessions_analysis_status` rejects. */
  statusRejects: boolean;
  /** `get_sessions_analysis_status` answers no row for these paths (listed after the last read). */
  statusMissing: string[];
  deliveryRejectPaths: string[];
  /** `export_recordings_for_gazemapper`: recording path -> what its refusal says. */
  exportRejects: Record<string, string>;
  /** `export_recordings_for_gazemapper`: recording path -> device ("Neon", "G3 lab") -> its error; a listed "G3 lab" adds that device. Key "*": every path's default, a path's own entry wins per device. */
  exportDeviceErrors: Record<string, Record<string, string>>;
  /** `export_recordings_for_gazemapper`: recording path -> the Neon device's warnings. */
  exportDeviceWarnings: Record<string, string[]>;
  /** `export_recordings_for_gazemapper`: recording path -> a second, exported "G3 lab" device's warnings (a two-wearer recording). */
  exportG3Warnings: Record<string, string[]>;
  /** `export_study_for_gazeplotter` `warnings` after the shared-participant sentence (twin folders, notes, host_s), in the backend's order. */
  studyWarnings: string[];
  /** Each device's counts when the recording opens, by device id: episodes
   *  scored before this WebView loaded (a reload); none by default. */
  countsAtStart: Record<number, { completed: number; usable: number }>;
  /** The `number` each `validation_complete` answers, in call order (a journal gap,
   *  a refused journal row); past the end, the device's journal count of completes. */
  completeNumbers: (number | null)[];
  /** The first `get_system_status` after a `validation_complete` fails, as a
   *  poll lost in the IPC does. */
  statusFailsAfterComplete: boolean;
  /** What `import_profile` puts in its warning; null: none. */
  importWarning: string | null;
  /** `restore_profile_from_recording` refuses with this sentence; null: it
   *  restores the profile the recording names. */
  restoreRefusal: string | null;
  /** What `validation_complete` says of the timing the nod gave (null: no
   *  usable lag, "Timing not measured yet"). */
  lagAppliedMs: number | null;
  /** The next `start_session` refuses with this sentence, once; null: it
   *  starts. */
  startSessionRefusal: string | null;
  /** `validation_start` refuses with this sentence; null: it starts. */
  validationStartRefusal: string | null;
  /** What status reports as the open recording's age (`evidence.elapsed_s`): fixed, so captures stay deterministic. */
  elapsedS: number;
  /** `set_profile_fixations` passes its check but the profile write fails with
   *  this sentence; null: it writes. */
  offlineFixationWriteFails: string | null;
  /** `set_profile_excluded` refuses with this sentence (a locked or full disk); null: it saves into `profiles`. */
  excludedWriteFails: string | null;
  /** `create_profile` refuses with this sentence; null: it creates. */
  createProfileRefusal: string | null;
}

const GB = 1024 ** 3;
/** Fixture value, not the app's cap: specs set `progress` for the nodding step. */
const NOD_DUE_IN_S = 20;

/** `check_profile` as the app answers it: `gazedeck profile check -` on the draft (exit 1 = problems, still a line). */
function checkWithCli(draft: string): Promise<ProfileCheck> {
  return new Promise((resolve, reject) => {
    const child = execFile(GAZEDECK_CLI, ["profile", "check", "-"], (err, stdout, stderr) => {
      const line = stdout.split("\n").find((l) => l.includes("\"profile_check\""));
      if (line) resolve((JSON.parse(line) as { profile_check: ProfileCheck }).profile_check);
      else reject(`gazedeck profile check failed: ${stderr || err}`);
    });
    child.stdin?.end(draft);
  });
}

/** `check_start` as the app answers it: `gazedeck start check -` on the facts (exit 1 = blocked, still a line). */
function startCheckWithCli(facts: StartFacts): Promise<StartReadiness> {
  return new Promise((resolve, reject) => {
    const child = execFile(GAZEDECK_CLI, ["start", "check", "-"], (err, stdout, stderr) => {
      const line = stdout.split("\n").find((l) => l.includes("\"start_check\""));
      if (line) resolve((JSON.parse(line) as { start_check: StartReadiness }).start_check);
      else reject(`gazedeck start check failed: ${stderr || err}`);
    });
    child.stdin?.end(JSON.stringify(facts));
  });
}

export function scenario(over: Partial<Scenario> = {}): Scenario {
  return {
    profiles: [fx.profileReading, fx.profilePilot],
    activeProfileId: fx.profileReading.id,
    devices: [{ ...fx.neon }],
    broadcaster: fx.broadcasterConnected,
    buildCommit: "0123456789abcdef0123456789abcdef01234567",
    freeDiskBytes: 212 * GB,
    freeDiskFolderMissing: false,
    freeDiskHangsAfter: null,
    elapsedS: 0,
    recordings: fx.recordings(fx.profileReading, 14),
    live: () => fx.liveStreaming(),
    degradedWindow: false,
    windowPatch: null,
    windowSurfaces: () => undefined,
    stuckInWarmup: false,
    nodMeasured: false,
    nodProgress: {},
    warmupLink: { kind: "connecting" },
    startReplyDelayMs: 0,
    activationDelayMs: 0,
    switchReplyDelayMs: 0,
    activeProfileReplyDelayMs: 0,
    checkStartDelayMs: 0,
    checkStartError: null,
    stopFindsNoRecording: false,
    stopListsRecording: false,
    endSessionRejectsOnce: false,
    closedNextLabel: null,
    closed: fx.closedListing("reading"),
    writeFailures: 0,
    deviceWriteFailures: {},
    recordsNoLabel: false,
    computeDelayMs: 0,
    exportStepDelayMs: 0,
    studyExportFailsAfter: null,
    switchRefused: false,
    connectRefused: null,
    remembered: [],
    profileProblem: null,
    rememberFails: false,
    goneFolders: [],
    savedRoot: fx.ROOT,
    validationResult: { verdict: "all_matched", warnings: [] },
    validationCompleteRejects: false,
    completeNumbers: [],
    validationEpisodes: fx.validationEpisodes,
    deliveryDetail: fx.deliveryDetail,
    deliveryDetailRejects: null,
    fixationsRejects: {},
    fixationCounts: {},
    fixationsNoInside: [],
    deliveryOutdated: {},
    fixationsOutdated: {},
    studyLeftOut: {},
    statusRejects: false,
    statusMissing: [],
    exportRejects: {},
    exportDeviceErrors: {},
    exportDeviceWarnings: {},
    exportG3Warnings: {},
    studyWarnings: [],
    deliveryRejectPaths: [],
    countsAtStart: {},
    statusFailsAfterComplete: false,
    importWarning: null,
    restoreRefusal: null,
    lagAppliedMs: -22,
    startSessionRefusal: null,
    validationStartRefusal: null,
    offlineFixationWriteFails: null,
    excludedWriteFails: null,
    createProfileRefusal: null,
    ...over,
  };
}

type LiveIn = Omit<AppEventMap["device:live_state"], "episode"> & { episode?: EpisodeProgress | null };
type EmitPayload<K extends keyof AppEventMap> = K extends "device:live_state" ? LiveIn : AppEventMap[K];

export class MockBackend {
  private evidence = { ...fx.evidenceIdle };
  /** `Session::last_closed`: survives the end of a recording, as the backend's. */
  private lastClosed: LastClosed | null = null;
  /** Folder of a stop teardown in flight (`beginStopTeardown`): a failing `end_session` names it as the backend does. */
  private tearingDown: string | null = null;
  /** While set, every `get_system_status` fails (an IPC that stays broken for a while). */
  statusReadsFail = false;
  /** Free-disk reads waiting for `releaseDisk` (a hung volume that answers late). */
  private heldDisk: (() => void)[] = [];
  /** The next `get_free_disk_space` rejects, once. */
  diskRejectsOnce = false;
  /** The next `forget_address` rejects, once. */
  forgetAddressRejectsOnce = false;
  /** While set, each `get_free_disk_space` waits for `releaseDisk`. */
  holdDisk = false;
  /** Answer every held free-disk read with the scenario's current value and stop holding. */
  /** Each path's analysis status; a recording computed in this run reads as this build wrote it. */
  private statusRows(paths: string[]): SessionAnalysisStatus[] {
    return paths.map((p, i) => {
      // Sample fixed at a path's first read (the whole table): a later read of a subset (an export, a shrunk table) sees the same file.
      if (!this.statusPos.has(p)) this.statusPos.set(p, i + 1);
      const computed = fx.asComputed(fx.analysisStatus(p, this.statusPos.get(p)!), this.computedFixations.has(p), this.computedDelivery.has(p));
      const n = this.s.fixationCounts[p];
      const counted = n != null && computed.fixations ? fx.withFixationCount(computed, n) : computed;
      const st = this.s.fixationsNoInside.includes(p) ? fx.withNoInsideCount(counted) : counted;
      const owner = this.s.recordings.find((r) => r.path === p)?.profile_id;
      const out = owner && this.thresholdsChanged.has(owner) && !this.computedFixations.has(p) ? fx.withThresholdsChanged(st) : st;
      const causes = this.s.deliveryOutdated[p];
      const late = causes ? fx.withDeliveryOutdated(out, causes) : out;
      const fixCauses = this.s.fixationsOutdated[p];
      return fixCauses ? fx.withFixationsOutdated(late, fixCauses) : late;
    });
  }

  releaseDisk() {
    this.holdDisk = false;
    for (const answer of this.heldDisk.splice(0)) answer();
  }
  /** The next `get_system_status` fails, as a read lost in the IPC (a reload whose first status is lost). */
  failNextStatusRead() {
    this.failNextStatus = true;
  }
  /** End the session as the backend does when a start fails at `CONNECT_TIMEOUT`: no folder, devices stopped, the start's
   *  promise rejected (in a reloaded window nobody holds it). */
  failStart() {
    this.cancelStart?.();
    this.cancelStart = null;
    this.finishStart = null;
    for (const d of this.s.devices) d.active = false;
  }
  /** A stop's teardown, phase 1 (`stop_recording`): the recording is detached, devices still active. `finishStopTeardown`
   *  ends it as the stop would (footer written, devices stopped). */
  beginStopTeardown(): string | null {
    const dir = this.evidence.session_dir;
    this.evidence = { ...fx.evidenceIdle };
    this.openEpisodes.clear();
    this.tearingDown = dir;
    return dir;
  }
  /** `problems` as the backend's `LastClosed::of`: the closed recording's incomplete parts, empty when complete. */
  finishStopTeardown(dir: string | null, problems: string[] = []) {
    this.tearingDown = null;
    this.lastClosed = dir === null ? null : { dir, problems };
    for (const d of this.s.devices) d.active = false;
  }
  /** Resolves a stuck start as the backend does once every device is ready (`publishStart`). */
  private finishStart: (() => void) | null = null;
  /** A start stuck in warm-up gets its devices ready: the recording publishes and the start resolves. */
  publishStart() {
    const go = this.finishStart;
    this.finishStart = null;
    this.cancelStart = null;
    go?.();
  }
  /** `start_recording`'s publish; a profile that records nothing opens none (`open_broadcast_only`). */
  private publish(label: string | null) {
    if (!this.answers().records) return;
    this.counts.clear();
    this.journalNumbers.clear();
    // Zeroed at publish, as `Session::marks`.
    this.marks = 0;
    this.recorded = this.activeIds();
    for (const [id, c] of Object.entries(this.s.countsAtStart)) {
      this.counts.set(Number(id), { ...c });
      this.journalNumbers.set(Number(id), c.completed);
    }
    this.evidence = {
      active: true,
      session_id: "0b1d9999-0000-4000-8000-00000000abcd",
      label: this.s.recordsNoLabel ? null : label,
      // Fixed counts (a minute of Neon) so captures are deterministic.
      pose_rows: 1800,
      gaze_rows: 12000,
      write_failures: this.s.writeFailures,
      device_write_failures: [],
      validations: [],
      session_dir: `${this.s.savedRoot}${this.s.savedRoot.includes("/") ? "/" : "\\"}2026-11-05_10-00-00_${label ?? "session"}`,
      elapsed_s: 0,
      marks: 0,
      last_closed: this.lastClosed,
    };
  }
  /** A tracker activated after Start: it streams, but the open recording made no writer for it. */
  activateLate(device: DeviceStatus) {
    this.s.devices.push({ ...device, active: true });
    this.startStreaming(device.device_id);
  }
  /** The open recording's disk starts refusing writes: `total` is the session sum, `device` that device's own share. */
  failWrites(total: number, device: Record<number, number> = {}) {
    this.s.writeFailures = total;
    this.s.deviceWriteFailures = device;
    this.evidence = { ...this.evidence, write_failures: total };
  }
  /** Recording open in the mock (`Session::evidence`). */
  get recordingOpen(): boolean {
    return this.evidence.active;
  }
  /** Rejects a `start_session` still waiting, as `end_session` does. */
  private cancelStart: (() => void) | null = null;
  private timers: ReturnType<typeof setInterval>[] = [];
  /** `ProfileChoice.warning`, as `study_profile::remember` words it. */
  private rememberWarning(p: StudyProfile): string | null {
    if (!this.s.rememberFails) return null;
    return `"${p.name}" is selected, but the next launch may open another profile: writing settings.json: Access is denied.`;
  }
  /** Commands the GUI sent that this mock does not know. Fails the run. */
  readonly unknown = new Set<string>();
  /** Every command the GUI sent, with its arguments, in order; `answered` once its reply (or rejection) went out. */
  readonly calls: { cmd: string; args: Record<string, any>; answered: boolean }[] = [];
  private offlineFixations = structuredClone(fx.offlineFixations);
  /** Recordings a compute succeeded on in this run: their status reads current. */
  private computedFixations = new Set<string>();
  /** Profiles whose thresholds were saved with new values: their reports computed before read outdated. */
  private thresholdsChanged = new Set<string>();
  /** The app's automatic run, as `GazeDeck::analysis_run`. */
  private run: AnalysisRun = { profile_id: "", total: 0, done: 0, computing: null, failures: [], finished: true, waiting_for: null, set_aside: [] };
  private runGen = 0;
  /** `open_analysis` calls: client launch and each Analyse opening. */
  openAnalysisCalls = 0;
  /** Known failures, as `AutoAnalysis::failed`: kept until the profile's thresholds change. */
  private knownFailures = new Map<string, { profileId: string; error: string }>();
  private computedDelivery = new Set<string>();
  /** The device each started validation episode runs on. */
  private episodeDevices = new Map<string, number>();
  /** The device the mock started episode `id` on; undefined for an id it never started. */
  deviceOfEpisode(id: string): number | undefined {
    return this.episodeDevices.get(id);
  }
  /** Devices with an episode in flight, as `Session::validation`. */
  private openEpisodes = new Set<number>();
  /** What the app's tracker says of the episode in flight on every live state that carries none of its own; reset
   *  by `validation_start`. The mock counts nothing: specs set what the app would have counted. */
  progress: Partial<EpisodeProgress> = {};
  /** Per device, over `progress`: two episodes the app counts apart. Dropped when the device's episode ends. */
  progressOf = new Map<number, Partial<EpisodeProgress>>();
  /** Operator marks in this run, as `Session::marks`. */
  private marks = 0;
  /** Devices whose writers the open recording made, fixed at open as `Recording::device_writers`. */
  private recorded: number[] = [];
  /** Each device's scored episodes in the open recording, as
   *  `Session::validation_counts`: a complete counts, a cancel does not. */
  private counts = new Map<number, { completed: number; usable: number }>();
  /** Each device's journaled completes, as `ValidationEpisode::completed` numbers them:
   *  a failed scoring still used its number. */
  private journalNumbers = new Map<number, number>();
  private completesAnswered = 0;
  /** While set, `get_system_status` replies wait for `releaseStatus`, each
   *  with the status as it was when asked (a poll the IPC delayed). */
  holdStatus = false;
  /** Set by a complete under `statusFailsAfterComplete`. */
  private failNextStatus = false;
  /** Commands whose replies wait for `release` (a slow `end_session`, a
   *  sessions folder that takes long to read). */
  readonly held = new Set<string>();
  private heldReplies: { cmd: string; answer: () => void }[] = [];
  /** Answer every held call of `cmd` and stop holding it. */
  release(cmd: string) {
    this.held.delete(cmd);
    const go = this.heldReplies.filter((h) => h.cmd === cmd);
    this.heldReplies = this.heldReplies.filter((h) => h.cmd !== cmd);
    for (const h of go) h.answer();
  }
  /** Set one device's count in the open recording, as episodes scored
   *  before this WebView loaded would (the tile's "counted" lines). */
  setCount(deviceId: number, completed: number, usable: number) {
    this.counts.set(deviceId, { completed, usable });
  }
  private heldStatus: (() => void)[] = [];
  private readonly statusPos = new Map<string, number>();
  get heldStatusCount(): number {
    return this.heldStatus.length;
  }
  /** Answer every held `get_system_status`, in the order they were asked. */
  releaseStatus() {
    for (const answer of this.heldStatus.splice(0)) answer();
  }

  constructor(
    private page: Page,
    readonly s: Scenario,
  ) {}

  /** A `device:live_state` without `episode` gets the app's progress for the device's episode in flight (`progress`), null without one. */
  async emit<K extends keyof AppEventMap>(event: K, payload: EmitPayload<K>) {
    const full = event === "device:live_state" ? await this.withEpisode(payload as LiveIn) : payload;
    await this.page
      .evaluate(([e, p]) => (window as any).__uiReviewEmit(e, p), [event, full] as const)
      .catch(() => {});
  }

  private async withEpisode(p: LiveIn): Promise<AppEventMap["device:live_state"]> {
    if (p.episode !== undefined) return { ...p, episode: p.episode };
    const open = [...this.episodeDevices].filter(([, d]) => d === p.device_id && this.openEpisodes.has(d)).pop();
    if (!open) return { ...p, episode: null };
    return {
      ...p,
      episode: {
        ...blank.EpisodeProgress,
        per_direction: 3,
        hold_target: "C",
        nod_due: false,
        nod_due_in_s: NOD_DUE_IN_S,
        ...this.progress,
        ...this.progressOf.get(p.device_id),
        episode_id: open[0],
        device_id: p.device_id,
      },
    };
  }

  stop() {
    for (const t of this.timers) clearInterval(t);
    this.timers = [];
  }

  /** Mirrors `GazeDeck::refuse_while_live`: the predicate is `isSessionLocked`'s (a device streaming or a recording open), so warm-up refuses too. */
  private refuseWhileLive() {
    if (this.evidence.active || this.activeIds().length > 0) {
      throw "Not available during a session: it would slow live tracking. Stop the session first.";
    }
  }

  private publishRun(change: Partial<AnalysisRun>) {
    this.run = { ...this.run, ...change };
    void this.emit("analysis:run", this.run);
  }

  private failuresOf(profileId: string) {
    return [...this.knownFailures].filter(([, k]) => k.profileId === profileId).map(([path, k]) => ({ path, kind: "fixations", error: k.error }));
  }

  /** As `AutoAnalysis`: computes the profile's stale, readable recordings (closed or not) one by one; stops before the next
   *  one when a session is live or a newer run began; every exit publishes the final state. */
  startRun(profileId: string) {
    const gen = ++this.runGen;
    this.publishRun({ profile_id: profileId, total: 0, done: 0, computing: null, failures: this.failuresOf(profileId), finished: false });
    void (async () => {
      // Statuses are read for the whole table, as the GUI reads them: a sample is picked by position.
      const table = this.s.recordings.filter((r) => r.profile_id === profileId);
      const mine = table.filter((r) => !r.analysis_refusal);
      const rows = this.statusRows(table.map((r) => r.path));
      const todo = mine.map((r) => r.path).filter((p) => !rows.find((x) => x.path === p)?.fixations?.current && !this.knownFailures.has(p));
      this.publishRun({ total: todo.length });
      for (const path of todo) {
        if (gen !== this.runGen || this.evidence.active || this.activeIds().length > 0) break;
        this.publishRun({ computing: path });
        if (this.s.computeDelayMs > 0) await new Promise((r) => setTimeout(r, this.s.computeDelayMs));
        const why = this.s.fixationsRejects[path];
        if (why) this.knownFailures.set(path, { profileId, error: why });
        else {
          this.computedFixations.add(path);
          this.computedDelivery.add(path);
        }
        if (gen === this.runGen) this.publishRun({ computing: null, done: this.run.done + 1, failures: this.failuresOf(profileId) });
      }
      if (gen === this.runGen) this.publishRun({ computing: null, finished: true });
    })();
  }

  private activeIds(): number[] {
    return this.s.devices.filter((d) => d.active).map((d) => d.device_id);
  }

  /** `Orchestrator::records` and `validates`. */
  private answers(): { records: boolean; validates: boolean } {
    const p = this.s.profiles.find((x) => x.id === this.s.activeProfileId);
    const records = p?.record_evidence !== false;
    const validates = !!p && records && p.validation_enabled && p.surfaces.some((s) => s.validation_targets.length > 0);
    return { records, validates };
  }

  private status(): SystemStatus {
    return {
      devices: this.s.devices,
      remembered: this.s.remembered,
      active_device_ids: this.activeIds(),
      broadcaster: this.s.broadcaster,
      evidence: this.evidenceNow(),
      ...this.answers(),
      // After the spread: `is_session_active`, a start in flight (`cancelStart`) included.
      session_locked: this.cancelStart !== null || this.evidence.active || this.activeIds().length > 0,
    };
  }

  /** The recording's status with each active device's validation, as `Orchestrator::validation_counts`. */
  private evidenceNow(): RecordingStatus {
    if (!this.evidence.active) return { ...this.evidence, last_closed: this.lastClosed };
    const { validates } = this.answers();
    const validations = this.activeIds().map((device_id) => {
      const c = this.counts.get(device_id) ?? { completed: 0, usable: 0 };
      const state: ValidationState =
        !validates ? "unavailable"
        : this.openEpisodes.has(device_id) ? "in_progress"
        : c.completed > 0 ? "done"
        : "none";
      const episode = [...this.episodeDevices].filter(([, d]) => d === device_id).pop();
      const episode_id = this.openEpisodes.has(device_id) && episode ? episode[0] : null;
      return { device_id, ...c, state, episode_id };
    });
    // One entry per recorded device, as `Recording::device_write_failures`.
    const device_write_failures = this.recorded.map((device_id) => ({ device_id, write_failures: this.s.deviceWriteFailures[device_id] ?? 0 }));
    return { ...this.evidence, validations, device_write_failures, elapsed_s: this.s.elapsedS, marks: this.marks, last_closed: this.lastClosed };
  }

  private liveFor(id: number): DeviceLiveState {
    return this.s.stuckInWarmup ? { ...fx.liveConnecting(), link: this.s.warmupLink } : this.s.live(id);
  }

  /** Telemetry and live state the backend pushes while a device is active. */
  private startStreaming(id: number) {
    if (this.s.stuckInWarmup) return;
    void this.emit("device:frame_server", { device_id: id, port: FRAME_PORT });
    const tick = () => {
      const w = fx.windowEvent(id, fx.FIXED_NOW_S, this.s.degradedWindow, this.s.windowSurfaces(id));
      void this.emit("device:window", this.s.windowPatch ? this.s.windowPatch(w) : w);
    };
    tick();
    this.timers.push(setInterval(tick, 1000));
  }

  /** How many times the GUI sent `cmd`. */
  count(cmd: string): number {
    return this.calls.filter((c) => c.cmd === cmd).length;
  }

  /** How many of those the mock has answered (resolved or rejected); a held one is sent, not answered. */
  answered(cmd: string): number {
    return this.calls.filter((c) => c.cmd === cmd && c.answered).length;
  }

  /** One answer per command, typed by the generated `AppCommandMap`: a changed or added command fails `npm run check`. */
  private readonly handlers: Handlers = {
    get_build_commit: () => this.s.buildCommit,
    get_system_status: () => {
      if (this.failNextStatus || this.statusReadsFail) {
        this.failNextStatus = false;
        throw "status poll failed: ui-review mock";
      }
      const now = this.status();
      if (!this.holdStatus) return now;
      return new Promise((resolve) => this.heldStatus.push(() => resolve(now)));
    },
    get_live_state: (a) => this.liveFor(a.deviceId),
    discover_devices: () => this.s.devices,
    connect_device_manual: () => {
      if (this.s.connectRefused) throw this.s.connectRefused;
      return fx.g3;
    },
    forget_device: (a) => {
      this.s.devices = this.s.devices.filter((x) => x.device_id !== a.deviceId);
    },
    forget_address: (a) => {
      if (this.forgetAddressRejectsOnce) {
        this.forgetAddressRejectsOnce = false;
        throw "the settings file is read-only: ui-review mock";
      }
      this.s.remembered = this.s.remembered.filter((r) => !(r.address === a.address && r.port === a.port));
    },
    rename_device_label: (a) => {
      const d = this.s.devices.find((x) => x.device_id === a.deviceId);
      if (d) d.label = a.label;
    },
    get_profiles: () => this.s.profiles,
    get_active_profile: () => {
      const p = this.s.profiles.find((x) => x.id === this.s.activeProfileId) ?? null;
      if (this.s.activeProfileReplyDelayMs <= 0) return p;
      return new Promise((resolve) => setTimeout(() => resolve(p), this.s.activeProfileReplyDelayMs));
    },
    get_profile_problem: () => this.s.profileProblem,
    set_active_profile: (a) => {
      // A start in flight locks as a live session does (`is_session_active`).
      if (this.s.switchRefused || this.cancelStart) throw "Cannot switch profile while a session is active.";
      const p = this.s.profiles.find((x) => x.id === a.id);
      if (!p) throw "Profile not found";
      this.s.activeProfileId = a.id;
      this.startRun(a.id);
      const choice = { profile: p, warning: this.rememberWarning(p) };
      if (this.s.switchReplyDelayMs <= 0) return choice;
      return new Promise((resolve) => setTimeout(() => resolve(choice), this.s.switchReplyDelayMs));
    },
    check_profile: (a) => checkWithCli(a.draft),
    check_start: async (a) => {
      if (this.s.checkStartDelayMs > 0) await new Promise((r) => setTimeout(r, this.s.checkStartDelayMs));
      if (this.s.checkStartError) throw this.s.checkStartError;
      return startCheckWithCli(a.facts);
    },
    create_profile: (a) => {
      if (this.s.createProfileRefusal) throw this.s.createProfileRefusal;
      const p = { ...a.profile, id: `7f3c2a10-0000-4000-8000-${String(this.s.profiles.length + 1).padStart(12, "0")}`, is_locked: true };
      this.s.profiles = [...this.s.profiles, p];
      this.s.activeProfileId = p.id;
      return { profile: p, warning: this.rememberWarning(p) };
    },
    import_profile: (a) => {
      // The backend keeps a free id; the mock keeps the file's id always.
      const parsed = JSON.parse(a.json as string) as StudyProfile;
      const p = { ...parsed, is_locked: true };
      this.s.profiles = [...this.s.profiles.filter((x) => x.id !== p.id), p];
      this.s.activeProfileId = p.id;
      return { profile: p, warning: this.s.importWarning };
    },
    restore_profile_from_recording: (a) => {
      if (this.s.restoreRefusal) throw this.s.restoreRefusal;
      const rec = this.s.recordings.find((r) => r.path === a.path);
      if (!rec?.profile_id) throw "ui-review mock: no recording at that path";
      const p: StudyProfile = { ...fx.profilePilot, id: rec.profile_id, name: rec.profile_name ?? "Restored" };
      this.s.profiles = [...this.s.profiles, p];
      this.s.activeProfileId = p.id;
      return { profile: p, warning: "The broadcast address is not recorded, so it is set to 127.0.0.1:8888." };
    },
    export_profile: (a) => `C:\\Users\\operator\\AppData\\Roaming\\gazedeck\\profile-exports\\${a.id}.json`,
    reveal_profile_export: () => {},
    delete_profile: (a) => {
      this.s.profiles = this.s.profiles.filter((p) => p.id !== a.id);
      if (this.s.activeProfileId === a.id) this.s.activeProfileId = null;
    },
    compute_default_validation_targets: () => fx.monitorSurface.validation_targets,
    start_session: (a) => {
      const refusal = this.s.startSessionRefusal;
      if (refusal) {
        this.s.startSessionRefusal = null;
        throw refusal;
      }
      // `start.rs` refusals, in its order.
      if (this.cancelStart) throw "A session is already starting.";
      if (this.evidence.active) throw "A recording is already running.";
      if (this.s.activationDelayMs > 0) {
        return new Promise((resolve, reject) => {
          const t = setTimeout(() => {
            this.cancelStart = null;
            for (const id of a.deviceIds as number[]) {
              const d = this.s.devices.find((x) => x.device_id === id);
              if (d) {
                d.active = true;
                this.startStreaming(id);
              }
            }
            this.publish(a.label);
            resolve(undefined);
          }, this.s.activationDelayMs);
          this.cancelStart = () => {
            clearTimeout(t);
            reject("session start cancelled");
          };
        });
      }
      for (const id of a.deviceIds as number[]) {
        const d = this.s.devices.find((x) => x.device_id === id);
        if (!d) throw `no device ${id}`;
        d.active = true;
        this.startStreaming(id);
      }
      // `GazeDeck::start_session`: a warm-up row per device on each change,
      // then the recording; a stuck start rejects only when cancelled.
      const ready = !this.s.stuckInWarmup;
      for (const id of a.deviceIds as number[]) {
        void this.emit("device:warmup", fx.warmup(id, ready));
      }
      if (!ready) {
        return new Promise((resolve, reject) => {
          this.cancelStart = () => reject("session start cancelled");
          this.finishStart = () => {
            this.publish(a.label);
            resolve(undefined);
          };
        });
      }
      this.publish(a.label);
      if (this.s.startReplyDelayMs > 0) {
        return new Promise((resolve) => setTimeout(resolve, this.s.startReplyDelayMs));
      }
    },
    end_session: () => {
      // As `GazeDeck::end_session`: the recording it closed (folder and
      // footer integrity), null when none was open (a cancelled start
      // leaves no folder).
      if (this.s.endSessionRejectsOnce) {
        this.s.endSessionRejectsOnce = false;
        // The start in flight is cancelled before the close that fails.
        this.cancelStart?.();
        this.cancelStart = null;
        const error = "footer.json could not be written: ui-review mock";
        // As `stop_recording`: the recording is detached before any I/O, so a failed close still ends it, and
        // `LastClosed::of` names its folder with the error. Then `GazeDeck::end_session` stops every device.
        const dir = this.evidence.active ? this.evidence.session_dir : this.tearingDown;
        if (dir) this.lastClosed = { dir, problems: [error] };
        this.tearingDown = null;
        this.evidence = { ...fx.evidenceIdle };
        this.counts.clear();
        this.openEpisodes.clear();
        for (const d of this.s.devices) d.active = false;
        throw error;
      }
      const dir = this.evidence.active && !this.s.stopFindsNoRecording ? this.evidence.session_dir : null;
      const closed: ClosedRecording | null = dir
        ? {
            ...blank.ClosedRecording,
            dir,
            devices: this.s.devices
              .filter((d) => d.active)
              .map((d) => ({ ...blank.DeviceIntegrity, device_id: d.device_id, label: d.label, complete: true })),
            journal_complete: true,
            consumer_complete: true,
            // One listing row, as the backend reads it: flags and sentences cannot disagree.
            ...this.s.closed.integrity,
            validation: this.s.closed.validation,
            quality: this.s.closed.quality,
            problems: [...this.s.closed.problems],
          }
        : null;
      this.cancelStart?.();
      this.cancelStart = null;
      // One source with the reply's `problems`, as the backend's.
      if (dir) this.lastClosed = { dir, problems: [...this.s.closed.problems] };
      if (dir && this.s.stopListsRecording) {
        const dirName = dir.split(/[\\/]/).pop()!;
        // The mock's runs are labelled: the listing names them by it. An unlabelled run would be
        // named by its session id in the app, which the mock does not derive.
        const label = this.evidence.label;
        if (!label) throw new Error("mock stop: an unlabelled run cannot be listed");
        const id = { path: dir, dir_name: dirName, label, name: label, session_id: this.evidence.session_id ?? undefined, next_label: this.s.closedNextLabel };
        // Recorded under the active profile, as the backend's manifest.
        this.s.recordings = [fx.asRecording({ ...this.s.recordings[0], profile_id: this.s.activeProfileId }, id), ...this.s.recordings];
      }
      this.evidence = { ...fx.evidenceIdle };
      this.counts.clear();
      this.openEpisodes.clear();
      for (const d of this.s.devices) d.active = false;
      return closed ?? null;
    },
    validation_start: async (a) => {
      if (this.s.validationStartRefusal) throw this.s.validationStartRefusal;
      // As `GazeDeck::validation_start`: the session total (`evidence.write_failures`), not one device's count.
      if ((this.evidence.write_failures ?? 0) > 0) {
        throw `Cannot start validation: this recording lost rows to failed disk writes (${this.evidence.write_failures}), so it cannot be validated. Stop, free disk space and start a new recording.`;
      }
      // One id per episode, each on the device it started on; the first
      // keeps the plain id the screens were made with.
      const n = this.episodeDevices.size;
      const id = n === 0 ? "ep-live" : `ep-live-${n + 1}`;
      this.episodeDevices.set(id, a.deviceId);
      this.openEpisodes.add(a.deviceId);
      this.progress = {};
      const progress = { ...blank.EpisodeProgress, episode_id: id, device_id: a.deviceId, per_direction: 3, hold_target: "C", nod_due_in_s: NOD_DUE_IN_S };
      return { ...blank.ValidationStartResult, episode_id: id, device_id: a.deviceId, target_count: 5, progress };
    },
    validation_nod_start: () => {},
    validation_cancel: (a) => {
      const device = this.episodeDevices.get(a.episodeId) ?? -1;
      this.openEpisodes.delete(device);
      this.progressOf.delete(device);
    },
    mark: () => {
      this.marks += 1;
      return this.marks;
    },
    open_session_folder: (a) => {
      // As `GazeDeck::open_recording_folder` (app/src/offline/listing.rs
      // `checked_folder`), in its order and with its sentences: a missing
      // folder is gone, then the sessions folder itself is refused, then
      // anything not inside it; case-insensitive, as Windows compares.
      // Rust tests: opening_a_missing_folder_refuses_and_creates_nothing,
      // opening_the_sessions_root_is_refused,
      // opening_a_folder_outside_the_sessions_root_is_refused.
      const path = a.path;
      if (typeof path !== "string" || path === "") throw `ui-review mock: open_session_folder without a path`;
      if (this.s.goneFolders.includes(path)) {
        this.s.recordings = this.s.recordings.filter((r) => r.path !== path);
        throw `The folder ${path} is gone; it was moved or deleted outside GazeDeck.`;
      }
      const folded = path.toLowerCase();
      const root = fx.ROOT.toLowerCase();
      if (folded === root || folded === `${root}\\`) {
        throw `GazeDeck opens one recording's folder, never the sessions folder ${fx.ROOT}: it holds every profile's recordings.`;
      }
      if (!folded.startsWith(`${root}\\`)) throw `${path} is not inside the sessions folder ${fx.ROOT}.`;
    },
    set_log_folder: () => {},
    set_profile_fixations: (a) => {
      // The backend's rule and message (`app/src/study_profile.rs`
      // `set_profile_fixations`), so a refusal renders as it would.
      // Rust test: offline_fixation_refusal_reads_plainly.
      const i2mc: Record<string, unknown> = a.config.i2mc;
      const refused: string[] = [];
      for (const k of ["threshold_n_std", "merge_gap_ms", "merge_dist_deg", "min_dur_ms", "max_disp_deg"]) {
        const v = i2mc[k];
        if (typeof v !== "number" || !Number.isFinite(v)) refused.push(`${k} must be a number; got ${v}`);
        else if (v <= 0) refused.push(`${k} must be greater than 0; got ${v}`);
      }
      if (refused.length > 0) throw refused.join(". ");
      if (this.s.offlineFixationWriteFails) throw this.s.offlineFixationWriteFails;
      // New thresholds outdate the profile's fixations reports, and its known failures are tried again.
      if (JSON.stringify(a.config.i2mc) !== JSON.stringify(this.offlineFixations.config.i2mc)) {
        this.thresholdsChanged.add(a.profileId);
        for (const r of this.s.recordings.filter((x) => x.profile_id === a.profileId)) {
          this.computedFixations.delete(r.path);
          this.knownFailures.delete(r.path);
        }
      }
      this.offlineFixations = { ...this.offlineFixations, config: a.config };
      this.startRun(a.profileId);
    },
    set_profile_excluded: (a) => {
      if (this.s.excludedWriteFails) throw this.s.excludedWriteFails;
      const p = this.s.profiles.find((x) => x.id === a.profileId);
      if (!p) throw `no profile with id ${a.profileId}`;
      const saved = [...new Set(a.sessionIds)].sort();
      this.s.profiles = this.s.profiles.map((x) => (x.id === p.id ? { ...x, excluded: saved } : x));
      return saved;
    },
    get_analysis_run: () => this.run,
    // As `GazeDeck::open_analysis`: none during a session, a run of the profile in flight keeps going.
    open_analysis: () => {
      this.openAnalysisCalls++;
      const id = this.s.activeProfileId;
      if (!id || this.evidence.active || this.activeIds().length > 0) return;
      if (this.run.profile_id === id && !this.run.finished) return;
      this.startRun(id);
    },
    validation_nod_progress: (a) => {
      const merged: NodProgress = { ...nodProgress, episode_id: a.episodeId, device_id: 1, nod_s: 6, ...this.s.nodProgress };
      // Never measured below the count it needs, as `nod_progress.rs`.
      return { ...merged, measured: this.s.nodMeasured, good_in_a_row: this.s.nodMeasured ? merged.good_needed : (this.s.nodProgress.good_in_a_row ?? 1) };
    },
    validation_complete: (a) => {
      const deviceId = this.episodeDevices.get(a.episodeId) ?? 1;
      // Cleared before scoring, as the backend's phase 1: a failed score leaves no episode in flight.
      this.openEpisodes.delete(deviceId);
      this.progressOf.delete(deviceId);
      const journaled = (this.journalNumbers.get(deviceId) ?? 0) + 1;
      this.journalNumbers.set(deviceId, journaled);
      const forced = this.s.completeNumbers[this.completesAnswered++];
      const number = forced === undefined ? journaled : forced;
      if (this.s.validationCompleteRejects) throw "scoring the episode failed: ui-review mock";
      // Counted before the answer, as the backend's phase 3 does.
      // A forced verdict gets a score core could give it: none_matched
      // has no matched target.
      const { verdict } = this.s.validationResult;
      const device =
        this.s.validationResult.device
        ?? (verdict === "none_matched" ? fx.noneMatchedMetrics("Neon A") : fx.deviceMetrics("Neon A", true));
      const conditions =
        this.s.validationResult.conditions ?? (verdict === "all_matched" ? [] : [verdict]);
      const trust = fx.trust(verdict);
      const c = this.counts.get(deviceId) ?? { completed: 0, usable: 0 };
      this.counts.set(deviceId, { completed: c.completed + 1, usable: c.usable + (trust.usable ? 1 : 0) });
      if (this.s.statusFailsAfterComplete) this.failNextStatus = true;
      return {
        episode_id: a.episodeId,
        device_id: deviceId,
        target_count: 5,
        number,
        device,
        verdict,
        ...trust,
        conditions,
        condition_notes: this.s.validationResult.condition_notes ?? conditions.map(fx.coreNote),
        artefact_path: "C:\\recordings\\validation\\ep-live.json",
        warnings: this.s.validationResult.warnings,
        lag_applied_ms: this.s.lagAppliedMs,
        lag_usable: this.s.validationResult.lag_usable ?? fx.lagUsableOf(device.lag),
      };
    },
    get_log_folder: () => "C:\\Users\\operator\\Documents\\GazeDeck\\recordings",
    get_free_disk_space: () => {
      // A hung volume: the read never returns once this many have.
      if (this.s.freeDiskHangsAfter !== null && this.count("get_free_disk_space") > this.s.freeDiskHangsAfter) {
        return new Promise(() => {});
      }
      if (this.diskRejectsOnce) {
        this.diskRejectsOnce = false;
        throw "the free space read timed out: ui-review mock";
      }
      const answer = () => {
        if (this.s.freeDiskBytes === null) throw "cannot read the free space";
        // Whole bytes, as the app's u64: a fractional fixture (1.2 GB) would not parse in `check_start`.
        const missing = this.s.freeDiskFolderMissing;
        return {
          bytes: Math.floor(this.s.freeDiskBytes),
          // One OS family: only Unix walks up onto another volume when a drive is gone.
          measured_dir: missing ? "/Volumes" : "/Volumes/Lab/GazeDeck/sessions",
          log_folder_missing: missing,
        };
      };
      if (this.holdDisk) return new Promise((resolve, reject) => this.heldDisk.push(() => { try { resolve(answer()); } catch (e) { reject(e); } }));
      return answer();
    },
    get_recorded_sessions: () => this.s.recordings,
    get_sessions_analysis_status: (a) => {
      if (this.s.statusRejects) throw "reading the analysis status failed (ui-review mock)";
      return this.statusRows(a.paths as string[]).filter((r) => !this.s.statusMissing.includes(r.path));
    },
    get_profile_fixations: () => this.offlineFixations,
    export_study_for_gazeplotter: async (a) => {
      // As `export_study_for_gazeplotter` (app/src/offline/study_export.rs): recordings with current fixations join, the rest are left out; one step per selected path.
      // No profile refusal (`Study::admit`): the GUI selects only the active profile's recordings by id (`belongsTo`), so none reaches here (spec `analyse: export sends only the active profile recordings`).
      this.refuseWhileLive();
      const paths = a.paths as string[];
      // The export reads the disk itself: an unread or missing status row in the GUI changes nothing here.
      const rows = this.statusRows(paths);
      const refusal = (path: string) => this.s.recordings.find((x) => x.path === path)?.analysis_refusal ?? null;
      const joins = (r: SessionAnalysisStatus) => r.fixations?.current && !refusal(r.path) && !(r.path in this.s.studyLeftOut);
      const included = rows.filter(joins);
      const left_out = rows
        .filter((r) => !joins(r))
        .map((r) => ({ ...blank.LeftOutRecording, path: r.path, reason: this.s.studyLeftOut[r.path] ?? (refusal(r.path) ? refusal(r.path)!.replace(/\.$/, "").replace(/^./, (c) => c.toLowerCase()) : r.fixations ? "its fixations do not match its profile thresholds or this build rules" : "it has no fixations yet") }));
      // As study_export.rs: each left-out folder with its reason.
      if (included.length === 0) throw `Nothing to export: no recording has current fixations (${left_out.map((l) => `${l.path.split(/[\\/]/).pop()}: ${l.reason}`).join("; ")}).`;
      for (const i of paths.keys()) {
        if (this.s.exportStepDelayMs > 0) await new Promise((w) => setTimeout(w, this.s.exportStepDelayMs));
        if (i === this.s.studyExportFailsAfter) throw "study/gaze.csv could not be written: No space left on device (os error 28)";
        await this.emit("export:gazeplotter", { done: i + 1, total: paths.length });
      }
      // As the backend's shared-participant sentence over the joined recordings: one label in two of them; first in `warnings`.
      const byLabel = new Map<string, string[]>();
      for (const r of included) {
        const label = this.s.recordings.find((x) => x.path === r.path)?.label ?? "";
        byLabel.set(label, [...(byLabel.get(label) ?? []), r.path.split(/[\\/]/).pop() ?? r.path]);
      }
      const shared = [...byLabel].filter(([, names]) => names.length > 1).map(([p, names]) => `${p} in ${names.join(", ")}`);
      return {
        ...blank.StudyExportSummary,
        // Named after the included recordings' profile, as `write_bundle`.
        dir: `${fx.ROOT}\\..\\exports\\gazeplotter\\${this.s.recordings.find((x) => x.path === included[0].path)?.profile_name ?? "study"} 2026-11-15 101500`,
        recordings: included.length,
        rows: included.reduce((n, r) => n + (r.fixations?.n_fixations ?? 0), 0),
        // One 10 min Neon wearer per recording.
        gaze_rows: included.length * 120000,
        left_out,
        warnings: [...(shared.length > 0 ? [`Recordings share a participant (${shared.join("; ")}): GazePlotter pools them as one person. Label a retake distinctly (P14b) or leave one out.`] : []), ...this.s.studyWarnings],
      };
    },
    open_export_folder: () => {},
    get_session_delivery_detail: () => {
      if (this.s.deliveryDetailRejects !== null) throw this.s.deliveryDetailRejects;
      return this.s.deliveryDetail;
    },
    get_session_validation_episodes: () => this.s.validationEpisodes(),
    // As `GazeDeck::export_recordings_for_gazemapper`: refused whole while live, each distinct path once, one step per path, the app's fold.
    export_recordings_for_gazemapper: async (a) => {
      this.refuseWhileLive();
      const paths = [...new Set(a.paths)];
      const total = paths.length;
      const r = { ...blank.MapperRunSummary, total, failed: [] as MapperFailure[], trackers: [] as string[], warnings: [] as MapperWarning[] };
      for (const [i, path] of paths.entries()) {
        if (this.s.exportStepDelayMs > 0) await new Promise((w) => setTimeout(w, this.s.exportStepDelayMs));
        // As `RecordedSession::open`: a refused format fails the recording with the gate's sentence, without the listing's ` It was recorded by ...` (pinned by `gazemapper_export_of_other_format_says_its_refusal`).
        const row = this.s.recordings.find((x) => x.path === path);
        const why = this.s.exportRejects[path] ?? (row?.other_format != null ? row.analysis_refusal?.replace(/ It was recorded by .*$/, "") ?? null : null);
        const errs = { ...this.s.exportDeviceErrors["*"], ...this.s.exportDeviceErrors[path] };
        const g3 = errs["G3 lab"] ?? null;
        const devices = why != null ? [] : [{
          ...blank.ExportDeviceResult, device: "Neon", eye_tracker_name: "GazeDeck Neon", dir: `${path}\\export\\neon`,
          frames: 9000, gaze_rows: 60000, episodes: 1, planes: 1, error: errs.Neon ?? null, warnings: this.s.exportDeviceWarnings[path] ?? [],
        }, ...(g3 == null && !(path in this.s.exportG3Warnings) ? [] : [{
          ...blank.ExportDeviceResult, device: "G3 lab", eye_tracker_name: "GazeDeck Tobii Glasses 3", error: g3, warnings: this.s.exportG3Warnings[path] ?? [],
        }])];
        if (why != null) r.failed.push({ path, device: null, error: why });
        for (const d of devices) {
          r.warnings.push(...d.warnings.map((warning) => ({ path, device: d.device, warning })));
          if (d.error != null) r.failed.push({ path, device: d.device, error: d.error });
          else if (!r.trackers.includes(d.eye_tracker_name)) r.trackers.push(d.eye_tracker_name);
        }
        // As `MapperRunSummary::add`: every device written = complete, some = partial, none or refused = neither.
        const written = devices.filter((d) => d.error == null).length;
        if (written > 0 && written === devices.length) r.complete += 1;
        else if (written > 0) r.partial += 1;
        await this.emit("export:gazemapper", { done: i + 1, total, session: path, devices, error: why ?? null });
      }
      return r;
    },
  };

  async handle(cmd: string, a: Record<string, any> = {}): Promise<unknown> {
    const call = { cmd, args: a, answered: false };
    this.calls.push(call);
    try {
      return await this.reply(cmd, a);
    } finally {
      call.answered = true;
    }
  }

  private async reply(cmd: string, a: Record<string, any>): Promise<unknown> {
    if (this.held.has(cmd)) await new Promise<void>((answer) => this.heldReplies.push({ cmd, answer }));
    if (cmd === "plugin:app|name") return "GazeDeck";
    if (cmd === "plugin:app|version") return "0.1.0";
    if (!Object.hasOwn(this.handlers, cmd)) {
      this.unknown.add(cmd);
      throw `ui-review mock: unknown command ${cmd}`;
    }
    const answer = await (this.handlers[cmd as keyof AppCommandMap] as (a: unknown) => unknown)(a);
    // As `GazeDeck::end_session`: a closed recording starts the profile's run.
    if (cmd === "end_session" && answer && this.s.activeProfileId) this.startRun(this.s.activeProfileId);
    return answer;
  }
}

/** Grey 8-bit scene frame for the preview socket: `u16 w, u16 h` then pixels.
 *  The monitor is a lighter quad with dark tag squares, matching the fixture
 *  overlay, so the canvas shows image and overlay in register. */
export function sceneFrame(live: DeviceLiveState): Buffer {
  const w = fx.FRAME_W;
  const h = fx.FRAME_H;
  const buf = Buffer.alloc(4 + w * h);
  buf.writeUInt16LE(w, 0);
  buf.writeUInt16LE(h, 2);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) buf[4 + y * w + x] = 70 + ((x >> 5) + (y >> 5)) % 2 * 6;
  }
  const fillQuad = (q: [number, number][], v: number) => {
    const xs = q.map((p) => p[0]);
    const ys = q.map((p) => p[1]);
    for (let y = Math.floor(Math.min(...ys)); y <= Math.max(...ys); y++) {
      for (let x = Math.floor(Math.min(...xs)); x <= Math.max(...xs); x++) {
        let inside = true;
        for (let i = 0; i < 4; i++) {
          const [ax, ay] = q[i];
          const [bx, by] = q[(i + 1) % 4];
          if ((bx - ax) * (y - ay) - (by - ay) * (x - ax) < 0) inside = false;
        }
        if (inside && x >= 0 && y >= 0 && x < w && y < h) buf[4 + y * w + x] = v;
      }
    }
  };
  const ov = live.surfaces[0]?.surface_overlay;
  if (ov) {
    const n = ov.outline.length / 4;
    const c = [0, n, 2 * n, 3 * n].map((i) => ov.outline[i]!) as [number, number][];
    fillQuad(c, 205);
  }
  for (const t of live.detected_tags) fillQuad(t.corners as [number, number][], 15);
  return buf;
}

/** Wire the page to `backend` before the app's first script runs. */
export async function install(page: Page, backend: MockBackend) {
  await page.exposeFunction("__uiReviewInvoke", async (cmd: string, args: Record<string, any>) => {
    try {
      return { ok: true, value: (await backend.handle(cmd, args)) ?? null };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  });
  await page.addInitScript({ path: SHIM });
  const frame = sceneFrame(backend.s.live(1));
  await page.routeWebSocket(`ws://127.0.0.1:${FRAME_PORT}/`, (ws) => {
    ws.send(frame);
  });
}
