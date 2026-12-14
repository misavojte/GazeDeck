// Analysis state of the active profile, as the Analyse table shows it: what each recording has on disk, the app's
// automatic run (`analysis:run`), the row selection and the two exports. The app computes; nothing here starts a run.
// Lives here, not in a screen: leaving the screen mid-run must keep its state current.
// Imports toasts, devices, profiles and sessions (`core/tests/layering.rs`).

import * as api from "../api";
import { devices } from "../devices/devices.svelte";
import { outdatedPhrase } from "../format";
import { profiles } from "../profiles/profiles.svelte";
import { toasts } from "../toasts/toasts.svelte";
import type { AnalysisRun, RecordedSessionInfo, SessionAnalysisStatus, StudyExportSummary } from "../types";
import { SESSION_LOCK_REASON, sessions } from "./sessions.svelte";

export type ExportTarget = "gazeplotter" | "gazemapper";

/** One export's result as its card says it, for either target. `complete` + `partial` of `total` selected recordings written (`partial`: some devices only). `losses` (recording or device not written) then `warnings`: one card line each, rows already named. Held for the profile that exported. */
export type ExportCard = { profileId: string; complete: number; partial: number; total: number; counts: string | null; dir: string | null; losses: string[]; warnings: string[]; next: string | null };

type Verdict = { word: LeftWord; cause: string };

/** Why a row is not in this export, one word each; order of the left-out line's counts. */
const LEFT_WORDS = ["failed", "other format", "outdated", "not analysed"] as const;
export type LeftWord = (typeof LEFT_WORDS)[number];

/** The fixations cell of a row. `other-format`: this build refuses its format; `outdated`: a report under other inputs and no run pending for it (a foreign CLI Stop closed it), its count kept; `not-analysed`: unreadable manifest, or no report and no run pending (also while its status is unread). A recording that did not close counts like any other once analysed. Export still sends those rows: the backend decides and its result names each (`Analysis.leftOut` only forecasts it). */
export type FixState =
  | { kind: "count"; n: number }
  | { kind: "outdated"; n: number; reason: string }
  | { kind: "computing" }
  | { kind: "waiting"; behind: string | null }
  | { kind: "failed"; reason: string }
  | { kind: "other-format"; reason: string }
  | { kind: "not-analysed"; reason: string };

// Only what an analysis-only laptop can do: no Stop there, and re-opening the active profile changes nothing.
const TRIGGERS = "when you next open Analyse, or after the next Stop.";
const AGAIN = `Analysed again ${TRIGGERS}`;
const NOT_YET = `Not analysed yet: it is analysed ${TRIGGERS}`;

const reasonOf = (e: unknown) => (e instanceof Error ? e.message : String(e));
const stop = (t: string) => (/[.!?]$/.test(t) ? t : `${t}.`);
/** Every target's loss line: the same fact reads the same on either card. */
const lossLine = (who: string, reason: string) => `${who} not exported: ${stop(reason)}`;

export const samePath = (a: string | null | undefined, b: string | null | undefined) =>
  a != null && b != null && a.replace(/\\/g, "/").replace(/\/+$/, "") === b.replace(/\\/g, "/").replace(/\/+$/, "");

class Analysis {
  /** Keyed by path. */
  status = $state<Record<string, SessionAnalysisStatus>>({});
  /** The app's latest run, of whichever profile; read through `runHere`. */
  run = $state<AnalysisRun | null>(null);
  /** Clicks of the active profile's `excluded` not saved yet; null: the profile's own set is current. */
  private pendingExcluded = $state<{ profileId: string; ids: string[] } | null>(null);
  /** Exclusion saves, one after another; Export waits for them. */
  private saving: Promise<void> = Promise.resolve();
  private queued = 0;
  /** Bumped by a failed save: saves queued behind it were computed from the state it took back. */
  private epoch = 0;
  /** Rows cleared by Select all, this launch only: a bulk pick (one recording for gazeMapper) is no study decision. */
  private held = $state<string[]>([]);
  target = $state<ExportTarget>("gazeplotter");
  /** What Export sent and the bundle says of it; rows the GUI left out before the click are the toolbar line's, not this. */
  cards = $state<Record<ExportTarget, ExportCard | null>>({ gazeplotter: null, gazemapper: null });
  /** Per target, rows its card names left out, each with the forecast word at the click: the toolbar line skips such a row only while its forecast still says that. */
  private cardNamed = $state<Record<ExportTarget, Record<string, LeftWord | null>>>({ gazeplotter: {}, gazemapper: {} });
  /** Status verdicts (outdated, not analysed) when the status last went stale: held until the read lands, so the line and Export (n) do not blink. */
  private heldVerdicts = $state.raw<Record<string, Verdict>>({});

  /** The table is on screen: statuses follow each run step. */
  private watching = false;
  private reading = false;
  private readAgain = false;
  /** Finished runs of the active profile seen, and how many of them the last landed status read was issued after: a run ends before its rows' reports are read, and the old reports would name the rows it just computed outdated. Step events need no count: rows still to come read waiting. */
  private runEvents = $state(0);
  private statusAt = $state(0);

  get listed(): RecordedSessionInfo[] {
    return sessions.activeProfileSessions;
  }

  /** Exports wait for the session to stop: they would slow live tracking. */
  get locked(): boolean {
    return devices.isSessionLocked;
  }

  /** The run of the active profile only: another profile's run shows nothing here. */
  get runHere(): AnalysisRun | null {
    const id = profiles.activeProfile?.id;
    return this.run && id && this.run.profile_id === id ? this.run : null;
  }

  /** Recordings the app recomputed under this build's rules, the earlier files kept beside, named in table order (up to 3, as the left-out line); null when none. */
  get setAsideSentence(): string | null {
    const aside = this.runHere?.set_aside;
    if (!aside?.length) return null;
    const n = aside.length;
    const rows = this.listed.filter((s) => aside.some((a) => samePath(a.path, s.path)));
    const gone = aside.filter((a) => !rows.some((s) => samePath(a.path, s.path))).map((a) => this.recordingName(a.path));
    const names = [...rows.map((s) => this.rowName(s)), ...gone];
    const files = [...new Set(aside.map((a) => a.revision))].sort((a, b) => a - b).map((r) => `fixations.rev${r}.csv`);
    // Excluded rows count: the run recomputes them too, their folders hold the earlier files as well.
    const which = n === 1 ? names[0] : gone.length === 0 && rows.length === this.listed.length ? `all ${n} recordings` : n <= 3 ? names.join(", ") : `${n} recordings`;
    const where = n === 1 ? "its folder" : "each folder";
    return `Fixations of ${which} recomputed under this build's rules. The earlier results stay in ${where} as ${files.join(", ")}.`;
  }

  fixState(s: RecordedSessionInfo): FixState {
    if (s.analysis_refusal) return { kind: s.other_format != null ? "other-format" : "not-analysed", reason: s.analysis_refusal };
    const fx = this.status[s.path]?.fixations;
    if (fx?.current) return { kind: "count", n: fx.n_fixations };
    const run = this.runHere;
    const failure = run?.failures.find((f) => samePath(f.path, s.path));
    if (failure) return { kind: "failed", reason: failure.error };
    if (run?.computing && samePath(run.computing, s.path)) return { kind: "computing" };
    // A run that returned early (second signal, unreadable folder) promises nothing: no Waiting without one pending.
    if (run && !run.finished) return { kind: "waiting", behind: run.waiting_for ? this.recordingName(run.waiting_for) : null };
    if (fx) {
      const why = outdatedPhrase(fx.outdated_causes, "fixation");
      return { kind: "outdated", n: fx.n_fixations, reason: `Outdated${why ? `: ${why}` : ""}. ${AGAIN}` };
    }
    return { kind: "not-analysed", reason: NOT_YET };
  }

  /** A folder as the operator knows it: the table row's name, else the folder name. */
  private recordingName(path: string): string {
    const row = this.listed.find((s) => samePath(s.path, path));
    if (row) return row.name;
    return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  }

  // ── Selection ──

  /** `session_id`s the active study leaves out of its exports: the profile's `excluded`, or clicks being saved. */
  private get excluded(): Set<string> {
    const p = profiles.activeProfile;
    if (!p) return new Set();
    const pending = this.pendingExcluded;
    return new Set(pending && pending.profileId === p.id ? pending.ids : p.excluded);
  }

  isExcluded(s: RecordedSessionInfo): boolean {
    return this.excluded.has(s.session_id);
  }

  /** Ticked rows of the active profile's table: what Export sends. Every row the study keeps, unless Select all cleared it, whatever the target: the backend names what it leaves out, so the bundle's manifest counts the whole study. */
  get selection(): RecordedSessionInfo[] {
    const excluded = this.excluded;
    return this.listed.filter((s) => !excluded.has(s.session_id) && !this.held.includes(s.path));
  }

  /** What Select all ticks: rows the study keeps. */
  get kept(): RecordedSessionInfo[] {
    const excluded = this.excluded;
    return this.listed.filter((s) => !excluded.has(s.session_id));
  }

  /** Selected rows the forecast says the export delivers: what `Export (n)` counts. Reads `leftOut`, never the line's rows: the line drops rows a card names, the export still loses them. */
  get delivering(): RecordedSessionInfo[] {
    return this.selection.filter((s) => !this.leftOut(s));
  }

  isSelected(s: RecordedSessionInfo): boolean {
    return this.selection.some((r) => r.path === s.path);
  }

  setSelected(s: RecordedSessionInfo, on: boolean) {
    this.held = this.held.filter((p) => p !== s.path);
    if (on && !this.excluded.has(s.session_id)) return;
    const ids = [...this.excluded].filter((id) => id !== s.session_id);
    this.saveExcluded(on ? ids : [...ids, s.session_id]);
  }

  /** Optimistic: the tick shows at once. A failed save shows the last saved set again, says so, and drops clicks queued behind it. */
  private saveExcluded(ids: string[]) {
    const p = profiles.activeProfile;
    if (!p) return;
    const profileId = p.id;
    const next = [...new Set(ids)].sort();
    this.pendingExcluded = { profileId, ids: next };
    const epoch = this.epoch;
    const mine = ++this.queued;
    this.saving = this.saving.then(async () => {
      if (epoch !== this.epoch) return;
      try {
        profiles.noteExcluded(profileId, await api.setProfileExcluded(profileId, next));
      } catch (e) {
        this.epoch++;
        this.pendingExcluded = null;
        toasts.pushToast("error", `Could not save which recordings this study leaves out: ${reasonOf(e)}`);
        return;
      }
      if (mine === this.queued) this.pendingExcluded = null;
    });
  }

  /** Never writes the study's `excluded`: only a row's own checkbox leaves a recording out, or takes it back. Clear holds every row. */
  setAllSelected(on: boolean) {
    this.held = on ? [] : this.listed.map((s) => s.path);
  }

  /** Forecast of why the current target will leave this row out, else null; the export result says what it did. Both read nothing from a refused recording; GazePlotter also needs current fixations (gazeMapper reads gaze, so a failed fixations analysis is no cause there: a device without exportable gaze fails in the result, by device). Unread status is no cause; a status read issued before the last finished run holds the verdict from before it. */
  leftOut(s: RecordedSessionInfo): Verdict | null {
    const f = this.fixState(s);
    if (s.analysis_refusal) return { word: f.kind === "other-format" ? "other format" : "not analysed", cause: s.analysis_refusal };
    if (this.target !== "gazeplotter") return null;
    if (f.kind === "failed") return { word: "failed", cause: `its analysis failed. ${f.reason}` };
    if (this.statusStale) return f.kind === "outdated" || f.kind === "not-analysed" ? (this.heldVerdicts[s.path] ?? null) : null;
    return this.statusVerdict(s, f);
  }

  private statusVerdict(s: RecordedSessionInfo, f: FixState): Verdict | null {
    if (f.kind === "outdated") return { word: "outdated", cause: f.reason };
    if (f.kind === "not-analysed" && this.status[s.path]) return { word: "not analysed", cause: f.reason };
    return null;
  }

  /** A row as every line names it: dated when another row shares its name (retakes); folder added when another also shares its start minute. */
  rowName(s: RecordedSessionInfo): string {
    const others = this.listed.filter((r) => r.path !== s.path && r.name === s.name);
    if (others.some((r) => r.started_label === s.started_label)) return `${s.name}, ${s.started_label}, ${s.dir_name}`;
    return others.length > 0 ? `${s.name}, ${s.started_label}` : s.name;
  }

  /** Rows the study keeps that the current target leaves out: the one site that says so before the click (Export still sends them; the result names them). Excluded rows are the study's decision, never named. A row the current card names drops out while its forecast is unchanged: one site per fact; a new cause shows again. */
  private get leftOutRows(): { s: RecordedSessionInfo; word: LeftWord }[] {
    const excluded = this.excluded;
    const named = Object.entries(this.cardNamed[this.target]);
    return this.listed.flatMap((s) => {
      if (excluded.has(s.session_id)) return [];
      const l = this.leftOut(s);
      if (!l || named.some(([p, w]) => samePath(p, s.path) && w === l.word)) return [];
      return [{ s, word: l.word }];
    });
  }

  get leftOutLine(): string | null {
    const left = this.leftOutRows;
    if (left.length === 0) return null;
    if (left.length <= 3) return `Left out of this export: ${left.map((l) => `${this.rowName(l.s)} (${l.word})`).join(", ")}.`;
    const counts = LEFT_WORDS.flatMap((w) => {
      const n = left.filter((l) => l.word === w).length;
      return n > 0 ? [`${n} ${w}`] : [];
    });
    return `Left out of this export: ${counts.join(", ")}. The Fixations column marks them.`;
  }

  /** Why Export is off, else null. Computing and waiting rows block it: `Export (n)` counts what the forecast says the export delivers (it still sends every selected row). */
  get exportBlock(): string | null {
    if (this.locked) return SESSION_LOCK_REASON;
    const picked = this.selection;
    // An empty study shows no toolbar: some row exists to tick here.
    if (picked.length === 0) return "Select at least one recording.";
    if (this.delivering.length === 0) return "Every selected recording is left out of this export.";
    const states = picked.map((s) => this.fixState(s));
    const behind = states.flatMap((f) => (f.kind === "waiting" && f.behind ? [f.behind] : []));
    if (behind.length > 0) {
      const n = behind.length;
      // Cause and action first: a one-line toolbar cuts only the folder's tail. No other GazeDeck on an analysis laptop: a copy grows the same.
      return `To export ${n} selected ${n === 1 ? "recording" : "recordings"}, wait for the recording or copy in progress to finish: ${behind[0]}`;
    }
    const pending = states.filter((f) => f.kind === "computing" || f.kind === "waiting").length;
    if (pending > 0) return `${pending} selected ${pending === 1 ? "recording is" : "recordings are"} still being analysed.`;
    if (this.statusStale) return "Reading the results of the analysis run.";
    return null;
  }

  private get statusStale(): boolean {
    return this.statusAt < this.runEvents;
  }

  // ── Status ──

  async refreshStatus() {
    if (this.reading) {
      this.readAgain = true;
      return;
    }
    this.reading = true;
    try {
      do {
        this.readAgain = false;
        const at = this.runEvents;
        const paths = this.listed.map((s) => s.path);
        if (paths.length === 0) {
          this.status = {};
          this.statusAt = at;
          continue;
        }
        try {
          const rows = await api.getSessionsAnalysisStatus(paths);
          this.status = Object.fromEntries(rows.map((r) => [r.path, r]));
          this.statusAt = at;
        } catch (e) {
          // Said, and no longer awaited: unread is no cause, the backend decides.
          this.statusAt = at;
          toasts.pushToast("error", `Could not read analysis status: ${e}`);
        }
      } while (this.readAgain);
    } finally {
      this.reading = false;
    }
  }

  /** The Analyse table is mounted or unmounted. Opening it analyses what the listing lacks (folders copied in while the app was open); a run in flight keeps going. */
  watch(on: boolean) {
    this.watching = on;
    if (!on) return;
    void (async () => {
      // Listing first: the run's steps land on the rows just listed.
      await sessions.loadRecordedSessions();
      await api.openAnalysis().catch(() => {});
      await api.getAnalysisRun().then((r) => this.applyRun(r), () => {});
    })();
  }

  /** `analysis:run`: one per recording step and at every exit of a run. */
  applyRun(run: AnalysisRun) {
    if (run.finished && run.profile_id === profiles.activeProfile?.id) {
      // Before the run lands: the verdicts the last landed read gave.
      if (!this.statusStale) this.heldVerdicts = this.statusVerdicts();
      this.runEvents++;
    }
    this.run = run;
    if (this.watching) void this.refreshStatus();
  }

  private statusVerdicts(): Record<string, Verdict> {
    return Object.fromEntries(
      this.listed.flatMap((s) => {
        const v = this.statusVerdict(s, this.fixState(s));
        return v ? [[s.path, v]] : [];
      }),
    );
  }

  // ── Exports ──

  /** The target's card while the profile that exported is active: another profile's export is not this study's result. */
  card(target: ExportTarget): ExportCard | null {
    const c = this.cards[target];
    return c && c.profileId === profiles.activeProfile?.id ? c : null;
  }

  /** A recording as every line names it: its row in the list Export sent, else its path; devices after it. */
  private whoIn(list: RecordedSessionInfo[], path: string, devices: string[] = []): string {
    const s = list.find((x) => samePath(x.path, path));
    return (s ? this.rowName(s) : path) + (devices.length > 0 ? ` (${devices.join(", ")})` : "");
  }

  /** The whole selection as one GazePlotter bundle; null on failure (said). `named`: paths its card names not exported. */
  async exportForGazeplotter(list: RecordedSessionInfo[], profileId: string): Promise<{ card: ExportCard; named: string[] } | null> {
    if (sessions.exportRun || this.locked) return null;
    sessions.exportRun = { job: "gazeplotter", done: 0, total: list.length };
    try {
      const r: StudyExportSummary = await api.exportStudyForGazeplotter(list.map((s) => s.path));
      const card: ExportCard = {
        profileId,
        complete: r.recordings,
        partial: 0,
        total: r.recordings + r.left_out.length,
        counts: `${r.rows.toLocaleString()} fixation rows, ${r.gaze_rows.toLocaleString()} gaze rows`,
        dir: r.dir,
        losses: r.left_out.map((l) => lossLine(this.whoIn(list, l.path), l.reason)),
        // The bundle's gazeplotter.json warnings, backend order (action first).
        warnings: r.warnings,
        next: null,
      };
      return { card, named: r.left_out.map((l) => l.path) };
    } catch (e) {
      toasts.pushToast("error", `Export for GazePlotter failed: ${e}`);
      return null;
    } finally {
      sessions.exportRun = null;
    }
  }

  /** Each selected recording as a glassesTools Generic folder (`export/` inside it); the app tallies the batch. */
  async exportForGazemapper(list: RecordedSessionInfo[], profileId: string): Promise<{ card: ExportCard; named: string[] } | null> {
    if (sessions.exportRun || this.locked) return null;
    sessions.exportRun = { job: "gazemapper", done: 0, total: list.length };
    try {
      const r = await api.exportRecordingsForGazemapper(list.map((s) => s.path), null);
      const whoOf = (path: string, devices: string[]) => this.whoIn(list, path, devices);
      const losses = r.failed.map((f) => lossLine(whoOf(f.path, f.device ? [f.device] : []), f.error));
      // A study-wide cause (a setting off on every recording) repeats per device: one line, else it buries a one-off. Counted per recording, each device once (tracker-level warnings repeat on every device).
      const byText = new Map<string, Map<string, Set<string>>>();
      for (const w of r.warnings) {
        const at = byText.get(w.warning) ?? new Map<string, Set<string>>();
        const devices = at.get(w.path) ?? new Set<string>();
        if (w.device) devices.add(w.device);
        byText.set(w.warning, at.set(w.path, devices));
      }
      const warnings = [...byText].map(([text, at]) => {
        const who = [...at].map(([path, devices]) => whoOf(path, [...devices]));
        if (who.length === 1) return `${who[0]}: ${stop(text)}`;
        if (who.length <= 3) return `${stop(text)} ${who.join("; ")}.`;
        return `${stop(text)} ${who.length} recordings.`;
      });
      const refused = r.failed.flatMap((f) => (f.device == null ? [f.path] : []));
      const next = r.trackers.length > 0 ? `Next: in gazeMapper, add ${r.trackers.map((t) => `"${t}"`).join(" and ")} under Registered custom eye trackers, then import each recording's export/ folder.` : null;
      const card: ExportCard = { profileId, complete: r.complete, partial: r.partial, total: r.total, counts: null, dir: null, losses, warnings, next };
      return { card, named: refused };
    } catch (e) {
      toasts.pushToast("error", `Export for gazeMapper failed: ${reasonOf(e)}`);
      return null;
    } finally {
      sessions.exportRun = null;
    }
  }

  /** Progress of the export in flight; a late step of another job or an earlier export (other total, or none in flight) is ignored. */
  applyExportStep(job: ExportTarget, step: { done: number; total: number }) {
    const run = sessions.exportRun;
    if (run?.job !== job || step.total !== run.total) return;
    run.done = step.done;
  }

  async runExport() {
    // The bundle refuses an excluded recording: a tick still saving must land first.
    await this.saving;
    const list = this.selection;
    const target = this.target;
    const words = new Map(list.map((s) => [s.path, this.leftOut(s)?.word ?? null]));
    const named = (paths: string[]) => Object.fromEntries(paths.map((p) => [p, words.get(list.find((s) => samePath(s.path, p))?.path ?? "") ?? null]));
    const profileId = profiles.activeProfile?.id;
    if (profileId == null) return; // Analyse lists no rows without a profile, so unreachable from the UI
    const r = target === "gazeplotter" ? await this.exportForGazeplotter(list, profileId) : await this.exportForGazemapper(list, profileId);
    if (!r) return;
    this.cards = { ...this.cards, [target]: r.card };
    this.cardNamed = { ...this.cardNamed, [target]: named(r.named) };
  }

  async openExportFolder(dir: string) {
    try {
      await api.openExportFolder(dir);
    } catch (e) {
      toasts.pushToast("error", String(e));
    }
  }
}

export const analysis = new Analysis();
