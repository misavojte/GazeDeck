// Run screen (ready, preparing, live, saved), session label, start, cancel, warm-up, marks, Stop, saved summary.
// Imports every store below it (`core/tests/layering.rs`); writes validation's session facts (`sessionBusy`, `now`, `stoppingStatus`) downward.

import * as api from "../api";
import type { RunScreen } from "./run-screen";
import { devices, linkLost } from "../devices/devices.svelte";
import { profiles } from "../profiles/profiles.svelte";
import { sessions } from "../sessions/sessions.svelte";
import { fmtHms } from "../time";
import type { Tone } from "../tone";
import { toasts } from "../toasts/toasts.svelte";
import type { BroadcasterStatus, DeviceLink, DeviceStatus, RecordingQuality, StartFacts, StartReadiness, WarmupPayload } from "../types";
import { untimedDevices } from "../validation/validation-summary";
import { validation } from "../validation/validation.svelte";

interface StopConsequence {
  kind: "cancel" | "unvalidated" | "write-failed";
  tone: Tone;
  text: string;
}

/** 'A', 'A and B', 'A, B and C': a ', ' join next to a second list read as one list. */
function nameList(ds: DeviceStatus[]): string {
  const names = ds.map((d) => devices.deviceLabel(d.device_id));
  return names.length < 2 ? names.join("") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

/** Status members that move without any change of state (reading age, counters, round trips). The app's checks read none,
 *  so facts differing only in these ask nothing new: a 1 Hz status tick must not re-ask. Rust test
 *  `check_start_ignores_every_field_the_gui_dedupe_blanks` (app/src/start_check_tests.rs) holds the same list and fails if a check reads one. */
function steadyFacts(f: StartFacts): string {
  const devices = f.devices.map((d) => ({ ...d, unreachable_for_s: null, battery: d.battery && { ...d.battery, age_s: 0 } }));
  const counters: Partial<Record<keyof BroadcasterStatus, null>> = {
    throughput: null, echo_count: null, last_pong_rtt_ms: null, inbound_without_session: null,
    consumer_lagged: null, c_rt_ms_last: null, c_rt_ms_mean: null, c_rt_ms_max: null,
  };
  return JSON.stringify({ ...f, devices, broadcaster: { ...f.broadcaster, ...counters } });
}

class Recorder {
  runScreen = $state<RunScreen>("ready");
  sessionLabel = $state("");
  /** The app's pre-flight checks (`check_start`) for the latest facts answered; `null` before the first reply. Shown while a newer ask is in flight; Start acts only on the reply for the facts as they are then. */
  readiness = $state<StartReadiness | null>(null);
  private readinessKey: string | null = null;
  /** Last failure toasted; the same failure again stays silent until a check succeeds (error toasts are sticky). */
  private readinessError: string | null = null;
  private readinessSeq = 0;
  private readinessAnswered = 0;
  private readinessAsk: Promise<unknown> = Promise.resolve();
  /** Last label the app put in the name field; while the field holds it the app may replace it (`ownsLabel`). */
  private appLabel = "";
  /** The operator has typed since the app last filled the field. */
  private labelEdited = false;

  constructor() {
    // Active-id change: leave the summary and reseed an app-filled label, never while starting or live
    // (the backend refuses a switch then). The toast suffix compares the label before and after.
    profiles.setActiveChangeReaction(() => {
      // `records` and `validates` are the app's answers for the new profile. Not at startup: the session list reads first.
      if (devices.statusRequested) {
        void devices.refreshStatus();
        // The new profile may record to another volume.
        void devices.refreshFreeDiskSpace();
      }
      if (this.runScreen === "preparing" || this.runScreen === "live") return null;
      if (this.runScreen === "saved") this.runScreen = "ready";
      const before = this.sessionLabel.trim();
      this.seedLabel();
      const label = this.sessionLabel.trim();
      if (label === before) return null;
      return label ? `, next session ${label}` : ". Enter a name for the next session";
    });
  }

  /** What the Start screen shows, as the app's `check_start` takes it: every listed tracker unfiltered. */
  private startFacts(): StartFacts {
    return {
      profile: profiles.activeProfile,
      devices: devices.devices,
      broadcaster: devices.broadcaster,
      records: devices.records,
      validates: devices.validates,
      label: this.sessionLabel,
      recorded_labels: sessions.activeProfileSessions.map((s) => s.label ?? ""),
      other_format: sessions.activeProfileSessions.flatMap((s) => (s.counts_at_start && s.other_format != null ? [s.other_format] : [])),
      free_disk: devices.freeDisk,
    };
  }

  /** Asks the app about the facts as they are now, unless already asked (latest wins). Reads every fact: an `$effect` calling it re-runs on any change. */
  refreshReadiness() {
    const facts = this.startFacts();
    const key = steadyFacts(facts);
    if (key === this.readinessKey) return;
    this.readinessKey = key;
    const seq = ++this.readinessSeq;
    this.readinessAsk = api
      .checkStart($state.snapshot(facts) as StartFacts)
      .then((r) => {
        if (seq !== this.readinessSeq) return;
        this.readiness = r;
        this.readinessAnswered = seq;
        this.readinessError = null;
      })
      .catch((e) => {
        if (seq !== this.readinessSeq) return;
        this.readiness = null;
        // Asked again on the next change; never an earlier reply in its place.
        this.readinessKey = null;
        const text = String(e);
        if (text !== this.readinessError) toasts.pushToast("error", `Pre-flight check failed: ${text}`);
        this.readinessError = text;
      });
  }

  /** The reply for the facts as they are now (asked first if not yet), or `null` when it failed. */
  private async currentReadiness(): Promise<StartReadiness | null> {
    this.refreshReadiness();
    let p: Promise<unknown>;
    do {
      p = this.readinessAsk;
      await p;
    } while (p !== this.readinessAsk);
    return this.readinessAnswered === this.readinessSeq ? this.readiness : null;
  }

  /** The disk band the app decided, `null` when unread or not recording. */
  get diskBand(): "normal" | "low" | "critical" | null {
    return this.diskFact?.band ?? null;
  }

  /** Free bytes of the app's disk fact, `null` when unread or not recording. */
  get diskFreeBytes(): number | null {
    return this.diskFact?.free_bytes ?? null;
  }

  private get diskFact() {
    const fact = this.readiness?.checks.find((c) => c.fact.code === "disk")?.fact;
    return fact?.code === "disk" ? fact : null;
  }

  labelTyped() {
    this.labelEdited = true;
  }

  /** Untouched since filled, or typed back to the filled value. A field the operator emptied is theirs. */
  private get ownsLabel(): boolean {
    if (!this.labelEdited) return true;
    return this.appLabel !== "" && this.sessionLabel === this.appLabel;
  }

  private fillLabel(label: string) {
    this.sessionLabel = this.appLabel = label;
    this.labelEdited = false;
  }

  /** While the app owns the field: the app's next label of the profile's newest recording, else empty (another study's label never carries over). */
  seedLabel() {
    if (!this.ownsLabel) return;
    this.fillLabel(sessions.activeProfileSessions[0]?.next_label ?? "");
  }

  sessionStartTime = $state<number | null>(null);
  sessionElapsed = $state("00:00:00");
  /** For the Start button label. */
  sessionPhase = $state<"idle" | "activating" | "connecting">("idle");
  /** Seconds since Start was pressed. */
  connectElapsedS = $state(0);
  private startSessionAborted = $state(false);
  /** From Cancel until the start has unwound and the Cancel's `endSession` returned. */
  get cancellingStart(): boolean {
    return this.startSessionAborted;
  }
  /** `device:warmup` per device while a start waits. */
  deviceWarmups = $state<Record<number, WarmupPayload>>({});
  private elapsedInterval: ReturnType<typeof setInterval> | null = null;

  // Saved summary
  savedLabel = $state("");
  savedDuration = $state("");
  /** Rows handed to the writer, failed disk writes included: gaze samples and pose attempts (per detected frame and surface). */
  savedGazeRows = $state(0);
  savedPoseRows = $state(0);
  savedDir = $state("");
  /** Stop closed a recording. */
  savedClosed = $state(false);
  /** The listing's verdict for the closed folder, as the backend read it at Stop; `null` when none closed or the read failed. */
  savedQuality = $state<RecordingQuality | null>(null);
  /** footer.json's incomplete parts, shown only when the quality could not be read (otherwise they are among its reasons). */
  savedProblems = $state<string[]>([]);
  /** Trackers no nod corrected; `null` when no validation completed or the profile does not validate. */
  savedUntimed = $state<string[] | null>(null);
  /** Link losses (silent, reconnecting, failed) while recording. */
  private connectionLosses = $state(0);
  savedConnectionLosses = $state(0);
  /** The stopped session was resumed after a reload: its loss count starts at the reload. */
  savedResumed = $state(false);

  /** Newest mark's number as the backend numbered it; 0 before the first. */
  marks = $state(0);
  /** Date.now() of the newest mark. */
  lastMarkAt = $state<number | null>(null);
  /** Every mark, oldest first: number and Date.now() of the reply, shown at its fixed session time. */
  markLog = $state<{ n: number; at: number }[]>([]);

  /** Held as at the Stop click until the summary opens (the stop deactivates them before the list is read). */
  private stoppingDevices = $state<DeviceStatus[] | null>(null);
  get liveDevices(): DeviceStatus[] {
    return this.stoppingDevices ?? devices.activeDevices;
  }

  /** What Stop does, in order: episodes it cancels, then devices left with no usable validation (both from
   *  `validationStatus`). Unknown is never zero: it names nobody. Empty while a stop is pending. A recording that lost
   *  rows to failed writes is replaced, not validated (the backend refuses a start): Stop is then the advice, alone, and
   *  the only visible reason validation is refused (`startBlock` hides its own). Unvalidated is neutral: said from
   *  second 0 of every recording, it is a fact, not a warning. */
  get stopConsequences(): StopConsequence[] {
    if (validation.sessionBusy) return [];
    if (devices.writeFailed) {
      return [{ kind: "write-failed", tone: "bad", text: "Rows lost to failed disk writes: stop, free disk space, record again. Validation is off until then." }];
    }
    const active = devices.activeDevices;
    const one = active.length === 1;
    const inFlight = active.filter((d) => validation.validationStatus(d.device_id).kind === "active");
    const unvalidated = active.filter((d) => validation.lacksUsableValidation(d.device_id));
    // One click, one sentence: two lines read as two separate consequences and the second named only part of the devices.
    const who = one ? "this recording" : nameList(unvalidated);
    if (inFlight.length > 0) {
      const cancel = one
        ? "cancels the validation in progress"
        : `cancels the validation${inFlight.length === 1 ? "" : "s"} on ${nameList(inFlight)}`;
      const leave = unvalidated.length > 0 ? `, leaving ${who} without a usable validation` : "";
      return [{ kind: "cancel", tone: "warn", text: `Stopping now ${cancel}${leave}.` }];
    }
    if (unvalidated.length > 0) {
      return [{ kind: "unvalidated", tone: "neutral", text: `Stopping now leaves ${who} without a usable validation.` }];
    }
    return [];
  }

  /** `wasLost`: the link before this state, read by the shell before `devices.noteLiveState` writes. */
  noteLinkState(wasLost: boolean, link: DeviceLink) {
    if (devices.evidence.active && linkLost(link) && !wasLost) {
      this.connectionLosses++;
    }
  }

  noteWarmup(w: WarmupPayload) {
    if (this.runScreen !== "preparing") return;
    this.deviceWarmups = { ...this.deviceWarmups, [w.device_id]: w };
    this.sessionPhase = "connecting";
  }

  stopClock() {
    if (this.elapsedInterval) {
      clearInterval(this.elapsedInterval);
      this.elapsedInterval = null;
    }
  }

  /** Session time counts from `startMs`; mark rows read their fixed time against it. */
  private startClock(startMs: number) {
    this.stopClock();
    this.sessionStartTime = startMs;
    validation.now = Date.now();
    this.sessionElapsed = fmtHms(Math.max(0, validation.now - startMs) / 1000);
    this.elapsedInterval = setInterval(() => {
      validation.now = Date.now();
      if (this.sessionStartTime) {
        this.sessionElapsed = fmtHms(Math.max(0, validation.now - this.sessionStartTime) / 1000);
      }
      validation.tick(validation.now);
    }, 1000);
  }

  /** The backend's publish, not this window's Start, so a fresh start and a reload read one session time. Stream-only (no
   *  recording published) counts from now. */
  private clockFromEvidence() {
    const ev = devices.evidence;
    this.startClock(Date.now() - (ev.active ? ev.elapsed_s : 0) * 1000);
  }

  // ── Reload ─────────────────────────────────────────────────────────────

  /** The live screen was rebuilt from the backend after a WebView reload; this window did not press its Start. */
  private resumed = false;
  /** `devices.statusIssued` before a resume check whose read failed: the first applied read newer than it tries the resume. */
  private resumeAfterRead: number | null = null;
  /** The resumed session had a published recording when last adopted (else warm-up, stream-only or a stop tearing down). */
  private resumedPublished = false;
  /** `evidence.last_closed.dir` at resume: a different one later is a recording that closed without this window's Stop. */
  private resumedLastClosed: string | null = null;
  /** Status read issued at this session's publish (or before the read a resume adopted): evidence applied from a later read is
   *  this session's, an earlier one may name the previous participant's folder. */
  private liveEvidenceAfter: number | null = null;

  /** Live state lives in the backend; a reloaded window rebuilds the live screen from status. Runs before the start screen
   *  accepts Start (`Shell.start`) and after a Start the backend refused (a recording already open). */
  async resumeOpenSession() {
    if (this.runScreen !== "ready" || validation.sessionBusy || !devices.isSessionLocked) return;
    this.resumed = true;
    this.resumedLastClosed = devices.evidence.last_closed?.dir ?? null;
    this.liveEvidenceAfter = devices.statusRead - 1;
    this.connectionLosses = 0;
    this.lastMarkAt = null;
    this.markLog = [];
    this.adoptEvidence();
    this.runScreen = "live";
    await validation.cancelOrphanedEpisodes();
  }

  /** Label, marks and clock from the backend. Again once a resumed warm-up publishes: before it, label and age are empty. */
  private adoptEvidence() {
    const ev = devices.evidence;
    this.resumedPublished = ev.active;
    if (ev.active) {
      // App-owned, so Stop's `fillLabel` uses it up as after a Start.
      this.fillLabel(ev.label ?? "");
      this.marks = ev.marks;
    }
    this.clockFromEvidence();
  }

  /** Boot's resume check (`Shell.start`): its read failed when nothing newer than `before` applied. */
  noteBootRead(before: number) {
    if (devices.statusRead <= before) this.resumeAfterRead = before;
  }

  /** After each status read (`Shell`). A resume check that had no fresh read retries on the first newer one. Else only a resumed
   *  screen: its Start promise, which would report the end, died with the page. */
  noteStatus() {
    // Before the resumed-only return: this window has not resumed yet.
    if (this.resumeAfterRead !== null && devices.statusRead > this.resumeAfterRead && this.runScreen === "ready" && !validation.sessionBusy) {
      this.resumeAfterRead = null;
      void this.resumeOpenSession();
      return;
    }
    if (!this.resumed || this.runScreen !== "live" || validation.sessionBusy) return;
    if (!devices.isSessionLocked) void this.resumedSessionEnded();
    else if (devices.evidence.active && !this.resumedPublished) this.adoptEvidence();
  }

  /** The resumed session ended without this window's Stop: the start failed (nothing recorded) or the reload landed in a stop's
   *  teardown (`last_closed` names its folder and problems). Never a saved summary: this window holds no closed recording. */
  private async resumedSessionEnded() {
    this.leaveLive();
    const last = devices.evidence.last_closed;
    const closed = last !== null && last.dir !== this.resumedLastClosed ? last : null;
    if (closed && closed.problems.length > 0) {
      // Not "saved": a failed or incomplete close changes how the recording is read.
      const text = `The recording ended while the window reloaded, with problems: ${closed.problems.join("; ")}. Folder: ${closed.dir}`;
      toasts.pushToast("error", text, { sticky: true });
      this.fillLabel(this.sessionLabel);
    } else if (closed) {
      toasts.pushToast("warn", `The recording ended while the window reloaded: ${closed.dir}. Open it in Analyse for its quality.`, { sticky: true });
      this.fillLabel(this.sessionLabel);
    } else {
      toasts.pushToast("warn", "Start did not complete; nothing recorded. Start again when the trackers are ready.");
    }
    await sessions.loadRecordedSessions();
    this.seedLabel();
  }

  // ── Session lifecycle ──────────────────────────────────────────────────

  /** Start, Enter included: only on the app's reply for the facts as they are now (a name typed or cleared just before counts). */
  async startSession() {
    if (validation.sessionBusy) return;
    const readiness = await this.currentReadiness();
    // A switch pending (Start shows its reason) or chosen during the readiness read would record under the new profile with the old label.
    if (readiness === null || readiness.blocked || !profiles.activeProfile || validation.sessionBusy || profiles.switching) return;
    validation.sessionBusy = true;
    this.resumeAfterRead = null;
    this.startSessionAborted = false;
    this.runScreen = "preparing";
    this.sessionPhase = "activating";
    this.connectElapsedS = 0;
    this.resetWarmup();
    this.resumed = false;
    this.connectionLosses = 0;
    this.marks = 0;
    this.lastMarkAt = null;
    this.markLog = [];
    const t0 = Date.now();
    const tick = setInterval(() => {
      this.connectElapsedS = Math.floor((Date.now() - t0) / 1000);
    }, 1000);
    let fresh = false;

    try {
      // One backend call (`GazeDeck::start_session`, as the CLI); progress as `device:warmup`. A failure has
      // already ended the session; Cancel (`endSession`) makes this reject promptly.
      const ids = devices.devices.map((d) => d.device_id);
      if (ids.length === 0) throw new Error("no eye tracker listed");
      this.startedDevices = devices.devices.map((d) => ({ ...d }));
      devices.startInFlight = true;
      await api.startSession(ids, this.sessionLabel || null);
      this.liveEvidenceAfter = devices.statusIssued;
      // A Cancel that crossed the reply stops the recording that just opened: do not show it live.
      if (this.startSessionAborted) throw new Error("cancelled by operator");

      await profiles.loadActiveProfile();
      await profiles.loadProfiles();
      await devices.refreshStatus();
      // A Cancel during these reads ends this recording: do not go live under it.
      if (this.startSessionAborted) throw new Error("cancelled by operator");

      this.clockFromEvidence();
      this.runScreen = "live";
    } catch (e: any) {
      // An aborted start is reported by `cancelStartSession`.
      if (!this.startSessionAborted) {
        toasts.pushToast("error", `Session start failed: ${e?.message ?? e}`);
      }
      this.resetWarmup();
      this.runScreen = "ready";
    } finally {
      clearInterval(tick);
      this.sessionPhase = "idle";
      // Held until the backend start unwound and a Cancel's `endSession` returned: no Start under a rollback.
      if (this.cancelling) await this.cancelling;
      this.cancelling = null;
      if (this.runScreen === "ready") {
        // The resume below reads status sent after every backend change this start caused, a Cancel's close included.
        const before = devices.statusIssued;
        await devices.refreshStatus();
        // A failed read leaves a reply from before the close applied: no resume on it; the next poll newer than `before` tries.
        fresh = devices.statusRead > before;
        if (!fresh) this.resumeAfterRead = before;
      }
      // Failed or cancelled start: released after the status read above. Live: the next applied locked reply or Stop
      // releases it (`refreshStatus`, `endSession`); a failed live read must not open the chip over the live screen.
      if (this.runScreen === "ready") devices.startInFlight = false;
      validation.sessionBusy = false;
      this.startSessionAborted = false;
    }
    // A refusal because a session is already open (a Start pressed before a reload's resume) shows that session, not Start.
    if (fresh) await this.resumeOpenSession();
  }

  /** Trackers the newest start sent, as listed at the click; replaced whole by each Start. */
  private startedDevices = $state<DeviceStatus[]>([]);
  /** Warm-up rows: the trackers the start waits for. One that aged out of discovery keeps its snapshot, judged
   *  active so its row reads its link (a failing link is a fault, never "Connecting"). */
  get warmupDevices(): DeviceStatus[] {
    // None outside the warm-up: `startedDevices` outlives a cancelled or failed start.
    if (this.runScreen !== "preparing") return [];
    if (this.startedDevices.length === 0) return devices.activeDevices;
    return this.startedDevices.map(
      (snap) => devices.devices.find((d) => d.device_id === snap.device_id) ?? { ...snap, active: true },
    );
  }

  /** The Cancel's `endSession` while it runs; `startSession` holds Start busy until it returns. */
  private cancelling: Promise<void> | null = null;

  /** Per-activation state: a stale entry would read `streaming` before the new task's first tick. */
  private resetWarmup() {
    devices.resetActivation();
    this.deviceWarmups = {};
  }

  /** The backend stops every device; `startSession` then rejects back to ready. */
  async cancelStartSession() {
    if (!validation.sessionBusy || this.runScreen !== "preparing" || this.startSessionAborted) return;
    this.startSessionAborted = true;
    const closedBefore = devices.evidence.last_closed?.dir ?? null;
    this.cancelling = (async () => {
      try {
        // A folder back means the start published just before the Cancel: closed and kept (a cancelled start leaves none).
        const kept = await api.endSession();
        if (kept) {
          // Sticky: the only place the kept folder is named.
          toasts.pushToast("info", `The recording had already started; it was stopped and kept: ${kept.dir}`, { sticky: true });
          await sessions.loadRecordedSessions();
        } else {
          toasts.pushToast("info", "Session start cancelled");
        }
      } catch (e) {
        // A failed close still ends a published recording (`stop_recording` detaches first): name its folder.
        await devices.refreshStatus();
        const kept = this.closedSince(closedBefore);
        if (kept) {
          this.sayKept(kept);
          await sessions.loadRecordedSessions();
        } else {
          toasts.pushToast("error", `Cancel failed: ${e}`);
        }
      }
    })();
    await this.cancelling;
  }

  /** The backend journals and numbers it; the count is the acknowledgement. */
  async mark() {
    try {
      this.marks = await api.mark();
      this.lastMarkAt = Date.now();
      this.markLog.push({ n: this.marks, at: this.lastMarkAt });
    } catch (e) {
      toasts.pushToast("error", `Mark failed: ${e}`);
    }
  }

  async endSession() {
    if (validation.sessionBusy) return;
    validation.stoppingStatus = Object.fromEntries(devices.activeDevices.map((d) => [d.device_id, validation.validationStatus(d.device_id)]));
    this.stoppingDevices = devices.activeDevices;
    validation.sessionBusy = true;
    // No recording: no summary, Stop returns to start. No validation: no Validation block.
    const records = devices.records;
    const validates = devices.validates;
    // A `last_closed` folder other than this one closed during this Stop, whatever the reply says.
    let closedBefore: string | null = null;
    // The folder live at Stop, from a read since this session's publish only: a failed close keeps it.
    let openDir: string | null = null;

    try {
      this.savedLabel = this.sessionLabel || devices.evidence.label || "unlabelled";
      this.savedGazeRows = devices.evidence.gaze_rows;
      this.savedPoseRows = devices.evidence.pose_rows;
      this.savedDuration = this.sessionElapsed;
      this.savedConnectionLosses = this.connectionLosses;
      this.savedResumed = this.resumed;
      closedBefore = devices.evidence.last_closed?.dir ?? null;
      const fresh = this.liveEvidenceAfter !== null && devices.statusRead > this.liveEvidenceAfter;
      openDir = fresh && devices.evidence.active ? devices.evidence.session_dir : null;

      // The backend closes segments and episodes (every client) and stops devices. App Err = session ended anyway
      // (`GazeDeck::end_session`): the catch always leaves live.
      // Folder = what the backend closed, not the last polled status; null = none open.
      const closed = await api.endSession();
      // The app closed the session: its lock is the truth now, even if no locked reply applied while live.
      devices.startInFlight = false;
      this.savedDir = closed?.dir ?? "";
      this.savedClosed = closed !== null;
      this.savedQuality = closed?.quality ?? null;
      this.savedProblems = closed?.problems ?? [];
      this.savedUntimed = validates && closed ? untimedDevices(closed.validation) : null;

      // Session-scoped: a stale list would overlay the next canvas.
      validation.clearSession();
      this.marks = 0;
      this.lastMarkAt = null;
      this.markLog = [];

      await devices.refreshStatus();
      await sessions.loadRecordedSessions();

      this.stopClock();
      this.sessionStartTime = null;
      this.resumed = false;
      if (closed) {
        // The label is used up: the app fills the next (Start New Session or the new study's seed).
        this.fillLabel(this.sessionLabel);
        this.runScreen = "saved";
      } else {
        // A profile that records closes nothing only when no recording was open: no summary with an empty folder.
        const kept = this.closedSince(closedBefore);
        if (kept) this.sayKept(kept);
        else if (records) toasts.pushToast("warn", "No recording was open, so nothing was saved.");
        this.runScreen = "ready";
        // A window resumed mid-start never showed Start, so never seeded the name.
        this.seedLabel();
      }
    } catch (e: any) {
      // First: only a locked reply clears it, and none comes after the app ended the session.
      devices.startInFlight = false;
      await devices.refreshStatus();
      await this.failedStopEnded(closedBefore, openDir, `${e}`);
    }
    validation.stoppingStatus = null;
    this.stoppingDevices = null;
    validation.sessionBusy = false;
  }

  /** The `last_closed` that appeared since `before`: a recording closed (maybe with problems) during this Stop. */
  private closedSince(before: string | null) {
    const last = devices.evidence.last_closed;
    return last !== null && last.dir !== before ? last : null;
  }

  /** A closed folder named with its problems, never "saved" when it has some. */
  private sayKept(kept: { dir: string; problems: string[] }) {
    if (kept.problems.length > 0) {
      toasts.pushToast("error", `The recording did not close cleanly: ${kept.problems.join("; ")}. Its folder is kept: ${kept.dir}`, { sticky: true });
    } else {
      toasts.pushToast("info", `The recording was saved: ${kept.dir}. Open it in Analyse for its quality.`, { sticky: true });
    }
  }

  /** Session-scoped state cleared, start screen. */
  private leaveLive() {
    this.stopClock();
    this.sessionStartTime = null;
    this.resumed = false;
    validation.clearSession();
    this.marks = 0;
    this.lastMarkAt = null;
    this.markLog = [];
    this.runScreen = "ready";
  }

  /** Stop failed and the app ended the session anyway (a failed close ends the recording, devices stop): leave live, name
   *  the folder it kept (`last_closed`, else the folder live at Stop when the status read failed). Never a saved summary:
   *  the reply carried no closed recording. */
  private async failedStopEnded(closedBefore: string | null, openDir: string | null, error: string) {
    this.leaveLive();
    const kept = this.closedSince(closedBefore) ?? (openDir ? { dir: openDir, problems: [error] } : null);
    if (kept) this.sayKept(kept);
    else toasts.pushToast("error", `Session stop failed: ${error}`);
    // The label is used up: the app fills the next.
    this.fillLabel(this.sessionLabel);
    await sessions.loadRecordedSessions();
    this.seedLabel();
  }

  /** The app's next label of the closed folder's row. Matched by folder name: `savedDir` is a host path (`\` on Windows). */
  get nextSessionLabel(): string {
    const folder = this.savedDir.split(/[\\/]/).pop();
    if (!folder) return "";
    return sessions.activeProfileSessions.find((s) => s.dir_name === folder)?.next_label ?? "";
  }

  newSession() {
    this.fillLabel(this.nextSessionLabel);
    this.runScreen = "ready";
  }
}

export const recorder = new Recorder();
