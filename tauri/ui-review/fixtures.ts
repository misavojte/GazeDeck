// Backend data for the UI review harness, typed against the generated wire types
// (`app/lib/types.ts`, from the Rust DTOs by tauri/src/app/ts_export/): `npm run ui:check`
// fails here when a Rust type changes shape. A literal of a wire type spreads its zero value
// (`blank`, wire-blanks.ts, generated) and sets only what the scene needs: a field added in Rust
// reaches no fixture by hand. Recorded sessions, their analysis status,
// validation episodes and report details are not written here: they are the app's readers'
// output over a catalogue of recordings (`session-samples.ts` reads app/tests/dto-samples).
//
// Geometry is one consistent scene: a 520 x 290 mm monitor with four tags in
// its corners, seen by a 1600 x 1200 Neon scene camera.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { BroadcasterStatus, DeliveryDetail, DetectedTag, DeviceLink, DeviceLiveState, DeviceScore, DeviceStatus, EpisodeVerdict, GazeBinOut, OfflineFixationSettings, OutdatedCause, PoseBinOut, QualityWord, RecordedSessionInfo, RecordingIntegrity, RecordingQuality, RecordingStatus, SessionAnalysisStatus, StudyProfile, Surface, SurfaceLiveState, SurfaceOverlay, SurfacePoseCounts, TargetScore, ValidationEpisodeSummary, ValidationSummary, ValidationTarget, WarmupPayload, WindowPayload } from "../app/lib/types";
import type { Scenario } from "./backend";
import { blank } from "./wire-blanks";
import { lagUsable } from "./wire-samples";
import * as S from "./session-samples";

/** The one wall-clock instant every capture is taken at. */
export const FIXED_NOW = new Date("2026-11-05T10:00:00+01:00");
export const FIXED_NOW_S = FIXED_NOW.getTime() / 1000;

export const FRAME_W = 1600;
export const FRAME_H = 1200;

// ── Profiles ────────────────────────────────────────────────────────────────

export const profileReading: StudyProfile = S.profiles.reading;
export const profilePilot: StudyProfile = S.profiles.pilot;
/** Broadcasts gaze, saves nothing: no session name, Start broadcast. */
export const broadcastOnlyProfile: StudyProfile = { ...profileReading, id: "bcast", name: "Broadcast only", record_evidence: false };
export const monitorSurface: Surface = profileReading.surfaces[0];
const TARGETS: ValidationTarget[] = monitorSurface.validation_targets;

// ── Devices ─────────────────────────────────────────────────────────────────

export const neon: DeviceStatus = {
  ...blank.DeviceStatus,
  device_id: 1,
  name: "Neon Companion",
  label: "Neon A",
  hardware_id: "5f2b9c1d7e8a4036",
  address: "192.168.1.21",
  port: 8080,
  device_type: "neon",
  reachable: true,
  calibration_source: "device",
  battery: { ...blank.BatteryStatus, level_pct: 76, band: "ok", age_s: 12 },
};

export const g3: DeviceStatus = {
  ...blank.DeviceStatus,
  device_id: 2,
  name: "TG03B-080200045981",
  label: "G3 lab",
  hardware_id: "TG03B-080200045981",
  address: "192.168.1.40",
  port: 80,
  device_type: "tobii_g3",
  reachable: true,
  manual: true,
  calibration_source: "device",
  battery: { ...blank.BatteryStatus, level_pct: 64, charging: false, band: "ok", age_s: 12 },
};

export const broadcasterIdle: BroadcasterStatus = {
  ...blank.BroadcasterStatus,
  running: true,
  host: "127.0.0.1",
  port: 8765,
};

export const broadcasterConnected: BroadcasterStatus = {
  ...broadcasterIdle,
  throughput: 200,
  client_count: 1,
  echo_count: 18240,
  last_pong_rtt_ms: 0.6,
  echoing_clients: 1,
  c_rt_ms_last: 1.1,
  c_rt_ms_mean: 1.0,
  c_rt_ms_max: 2.4,
};

export const broadcasterBindError: BroadcasterStatus = {
  ...broadcasterIdle,
  running: false,
  // The string a Windows machine produces (app/src/broadcast.rs passes core's
  // bind error through).
  error:
    "broadcaster bind failed on 127.0.0.1:8765: Only one usage of each socket address (protocol/network address/port) is normally permitted. (os error 10048)",
};

export const evidenceIdle: RecordingStatus = blank.RecordingStatus;

// ── Live geometry ───────────────────────────────────────────────────────────

/** Monitor corners in the frame, raw pixels, [TL, TR, BR, BL]. */
const QUAD: [number, number][] = [
  [380, 330],
  [1250, 360],
  [1230, 860],
  [400, 840],
];

/** Bilinear map from surface-normalised coordinates into the frame. */
function toFrame(u: number, v: number): [number, number] {
  const [a, b, c, d] = QUAD;
  const top = [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u];
  const bot = [d[0] + (c[0] - d[0]) * u, d[1] + (c[1] - d[1]) * u];
  return [top[0] + (bot[0] - top[0]) * v, top[1] + (bot[1] - top[1]) * v];
}

function tagCornersInFrame(s: Surface, id: string): DetectedTag["corners"] {
  const pts = s.tag_layouts[Number(id)].map(([x, y]) => toFrame(x / s.width_mm, y / s.height_mm));
  return [pts[0], pts[1], pts[2], pts[3]] as DetectedTag["corners"];
}

function centre(c: DetectedTag["corners"]): [number, number] {
  return [(c[0][0] + c[2][0]) / 2, (c[0][1] + c[2][1]) / 2];
}

export const detectedTags: DetectedTag[] = Object.keys(monitorSurface.tag_layouts).map((id) => {
  const corners = tagCornersInFrame(monitorSurface, id);
  return { tag_id: Number(id), corners, center: centre(corners) };
});

type OverlayPoint = SurfaceOverlay["outline"][number];

function outline(): OverlayPoint[] {
  const out: OverlayPoint[] = [];
  const n = 16;
  for (let i = 0; i < n; i++) out.push(toFrame(i / n, 0));
  for (let i = 0; i < n; i++) out.push(toFrame(1, i / n));
  for (let i = 0; i < n; i++) out.push(toFrame(1 - i / n, 1));
  for (let i = 0; i < n; i++) out.push(toFrame(0, 1 - i / n));
  return out;
}

const monitorRegistered: SurfaceLiveState = {
  ...blank.SurfaceLiveState,
  distance_mm: 640,
  pose_valid: true,
  reprojection_error_px: 0.42,
  surface_overlay: {
    outline: outline(),
    expected_tags: detectedTags.map((t) => ({ tag_id: t.tag_id, corners: t.corners })),
    targets: TARGETS.map((t) => toFrame(t.x_norm, t.y_norm)),
  },
  rvec: [0.05, -0.12, 0.01],
};

const paperNotInView: SurfaceLiveState = {
  ...blank.SurfaceLiveState,
  pose_reject: { kind: "no_pose", tag_count: 0 },
};

const gazeNorm: [number, number] = [0.43, 0.38];

export function liveStreaming(link: DeviceLink = { kind: "streaming" }): DeviceLiveState {
  return {
    ...blank.DeviceLiveState,
    detected_tags: detectedTags,
    gaze_px: toFrame(gazeNorm[0], gazeNorm[1]),
    gaze_raw_norm: [0.49, 0.47],
    gaze_mm: [gazeNorm[0] * 520, gazeNorm[1] * 290],
    gaze_norm: gazeNorm,
    gaze_valid: true,
    frame_width: FRAME_W,
    frame_height: FRAME_H,
    surfaces: [monitorRegistered, paperNotInView],
    gaze_surface: 0,
    gaze_throughput: 200,
    detect_throughput: 30,
    link,
  };
}

/** As `liveStreaming`, gaze resting at surface-normalised `norm` on the
 *  monitor (crosshair, mm and 0-1 coordinates agree). */
export function liveGazeAt(norm: [number, number]): DeviceLiveState {
  const px = toFrame(norm[0], norm[1]);
  return {
    ...liveStreaming(),
    gaze_px: px,
    gaze_raw_norm: [px[0] / FRAME_W, px[1] / FRAME_H],
    gaze_mm: [norm[0] * monitorSurface.width_mm, norm[1] * monitorSurface.height_mm],
    gaze_norm: norm,
    gaze_surface: 0,
  };
}

/** A one-surface study (`profilePilot`): the monitor registered, gaze on it. */
export function liveOneSurface(): DeviceLiveState {
  return { ...liveStreaming(), surfaces: [monitorRegistered] };
}

/** Video arrives but no frame has been judged yet: no surface has a verdict. */
export function liveNothingJudged(): DeviceLiveState {
  const none: SurfaceLiveState = { ...paperNotInView, pose_reject: null };
  return { ...liveStreaming(), gaze_surface: null, surfaces: [none, none] };
}

/** A head turn: tags smeared, the pose refused on its residual. */
export function liveDegraded(): DeviceLiveState {
  const s = liveStreaming({ kind: "reconnecting", stream: "video", attempt: 2, error: "RTSP read timed out", gaze_flowing: true });
  return {
    ...s,
    detected_tags: detectedTags.slice(0, 2),
    gaze_mm: null,
    gaze_norm: null,
    gaze_surface: null,
    detect_throughput: 17,
    detect_skipped: 9,
    pose_lead_refusals: 3,
    pose_lead_worst_ms: 11.4,
    surfaces: [
      {
        ...monitorRegistered,
        pose_valid: false,
        pose_reject: { kind: "high_residual", reproj_err_px: 3.7, max_reproj_err_px: 2.0 },
        reprojection_error_px: 3.7,
      },
      paperNotInView,
    ],
  };
}

/** `device:warmup` for one device: everything delivered, or nothing yet. */
export function warmup(deviceId: number, ready: boolean): WarmupPayload {
  return { ...blank.WarmupPayload, device_id: deviceId, link: ready, gaze: ready, video: ready, timeout_s: 30 };
}

/** Activated, nothing decoded yet: what the warm-up screen waits on. */
export function liveConnecting(): DeviceLiveState {
  return {
    ...liveStreaming({ kind: "connecting" }),
    detected_tags: [],
    gaze_px: null,
    gaze_raw_norm: null,
    gaze_mm: null,
    gaze_norm: null,
    frame_width: 0,
    frame_height: 0,
    surfaces: [paperNotInView, paperNotInView],
    gaze_surface: null,
    gaze_throughput: 0,
    detect_throughput: 0,
  };
}

// ── 1 Hz telemetry ──────────────────────────────────────────────────────────

/** Each surface's own counts in a pose bin (Monitor, Answer sheet): the
 *  monitor registered, the answer sheet out of view; degraded, the monitor
 *  mostly refused on its residual and so no surface holds a pose. */
export function poseSurfaces(degraded = false): SurfacePoseCounts[] {
  const sheet = counts(30, 0, 30);
  return degraded ? [counts(30, 10, 4, 4, 3), sheet] : [counts(30, 29, 0), sheet];
}

/** One surface's counts in a pose bin, for a test's own case. */
export function counts(judged: number, accepted: number, rejected_no_pose: number, tracked = 0, blur = 0): SurfacePoseCounts {
  return { ...blank.SurfacePoseCounts, judged, accepted, accepted_tracked: tracked, accepted_forward_blur: blur, rejected_no_pose };
}

/** `surfaces` in each pose bin: `undefined` the default two-surface counts,
 *  `null` none (an older backend). */
export function windowEvent(
  deviceId: number,
  nowS: number,
  degraded = false,
  surfaces?: SurfacePoseCounts[] | null,
): WindowPayload {
  const gaze: GazeBinOut[] = [];
  const pose: PoseBinOut[] = [];
  for (let i = 59; i >= 0; i--) {
    const t = Math.floor(nowS) - i;
    const bad = degraded && i < 6;
    // One older second holding every outcome (a frame out of order, two skipped): each legend entry has its mark.
    const odd = !bad && i === 20;
    gaze.push({
      ...blank.GazeBinOut,
      t,
      seen: 200,
      projected: bad ? 92 : odd ? 192 : 197,
      tracker_invalid: 2,
      refused_stale: bad ? 98 : 1,
      refused_lead: bad || odd ? 3 : 0,
      no_pose: bad ? 5 : odd ? 2 : 0,
      a_ms_mean: 18 + (i % 5),
      a_ms_max: 31 + (i % 7),
      b_ms_mean: 0.4,
      b_ms_max: 1.3,
      pose_age_ms_mean: bad ? 61 : 28,
      pose_age_ms_max: bad ? 140 : 47,
    });
    pose.push({
      ...blank.PoseBinOut,
      t,
      frames: odd ? 28 : 30,
      accepted: bad ? 12 : odd ? 22 : 29,
      superseded: odd ? 1 : 0,
      rejected_underdetermined: odd ? 1 : 0,
      rejected_out_of_order: odd ? 1 : 0,
      accepted_tracked: bad ? 4 : odd ? 2 : 0,
      accepted_forward_blur: bad || odd ? 3 : 0,
      rejected_no_pose: bad ? 6 : odd ? 1 : 0,
      rejected_high_residual: bad ? 5 : 1,
      skipped: bad ? 9 : odd ? 2 : 0,
      residual_max: bad ? 3.9 : 0.9,
      residual_mean: bad ? 2.1 : 0.4,
      tags_min: bad ? 1 : 4,
      proc_ms_max: 14,
      proc_ms_mean: 9,
      a_ms_mean: 41,
      a_ms_max: 55,
      latency_ms_mean: 16,
      latency_ms_max: 24,
      queue_ms_mean: 0.8,
      queue_ms_max: 2.1,
      decode_ms_mean: 4.2,
      decode_ms_max: 6.8,
      mailbox_ms_mean: 1.1,
      mailbox_ms_max: 4.0,
      handoff_ms_mean: 0.2,
      handoff_ms_max: 0.6,
      ...(surfaces === null ? ({} as { surfaces: SurfacePoseCounts[] }) : { surfaces: surfaces ?? poseSurfaces(bad) }),
    });
  }
  return {
    ...blank.WindowPayload,
    device_id: deviceId,
    gaze,
    pose,
    max_reproj_err_px: 2.0,
    max_pose_age_ms: 50,
    probe: { ...blank.ProbeStatusOut, offset_ms: -3.4, rtt_ms: 2.1, age_s: 4, fresh: true },
  };
}

// ── Recordings ──────────────────────────────────────────────────────────────

/** The sessions folder every fixture recording lives in; the mock's
 *  `open_session_folder` refuses it and anything outside it (backend.ts).
 *  Rust's is `<log_folder>\sessions`: the name `recordings` here is a
 *  deliberate, cosmetic drift. */
export const ROOT = S.SAMPLE_ROOT;

/** What marks a value as the app's reader output: a private field, which an object
 *  spread drops, so a helper's result rewritten by `{ ...r, closed: false }` is no longer one. */
class Sample {
  readonly #sampled = true;
  static is(v: object): boolean {
    return #sampled in v;
  }
}
export type Sampled<T> = Sample & Readonly<T>;

function sampled<T extends object>(v: T): Sampled<T> {
  const out = Object.assign(new Sample(), structuredClone(v)) as Sampled<T>;
  if (!Sample.is(out)) throw new Error("not a sample");
  return out;
}

function must<T>(v: T | null | undefined, what: string): T {
  if (v == null) throw new Error(`${what} is null in the sample`);
  return v;
}

/** A recording row may differ from its sample in identity alone. The profile keys are not
 *  here: the restore refusal is derived from them, so each group picks the case that names its profile. */
type RecordingIdentity = Partial<Pick<RecordedSessionInfo, "session_id" | "label" | "started_at" | "name" | "started_label" | "dir_name" | "path" | "next_label">>;

export function asRecording(sample: Readonly<RecordedSessionInfo>, id: RecordingIdentity = {}): Sampled<RecordedSessionInfo> {
  return sampled({ ...sample, ...id });
}

/** Sentinel: `r` with `problems` replaced (and, when given, its integrity flags made those
 *  of a whole recording), a row no backend sends. Only to prove the GUI shows the listing's
 *  `problems` verbatim and derives nothing from the flags. */
export function withProblems(r: Sampled<RecordedSessionInfo>, problems: string[], cleanFlags = false): Sampled<RecordedSessionInfo> {
  const integrity = r.integrity && cleanFlags
    ? {
        ...r.integrity,
        devices: r.integrity.devices.map((d) => ({ ...d, io_failures: 0, truncated_streams: [], writer_panicked: false, lost_before_writing: 0 })),
        journal_complete: true, journal_io_failures: 0, journal_truncated: false, consumer_complete: true,
      }
    : r.integrity;
  return sampled({ ...r, integrity, problems });
}

/** `r`'s identity keys, to build a sibling row that keeps them. */
export function identity(r: RecordedSessionInfo): Required<RecordingIdentity> {
  return { session_id: r.session_id, label: r.label ?? "", started_at: r.started_at ?? "", name: r.name, started_label: r.started_label, dir_name: r.dir_name, path: r.path, next_label: r.next_label };
}

/** An analysis row differs from its sample in its path alone. */
export function asAnalysis(sample: Readonly<SessionAnalysisStatus>, at: Pick<SessionAnalysisStatus, "path">): Sampled<SessionAnalysisStatus> {
  return sampled({ ...sample, ...at });
}

export const asDeliveryDetail = (sample: Readonly<DeliveryDetail>): Sampled<DeliveryDetail> => sampled(sample);

/** Recording `i` of a study: its numbered identity, with the name and date the listing gives it (literals, as the app sends). */
function stamp(i: number) {
  const label = `P${String(i).padStart(2, "0")}`;
  const day = String(1 + (i % 27)).padStart(2, "0");
  const minute = String(10 + i).padStart(2, "0");
  return { label, day, name: label, started_at: `2026-10-${day}T10:${minute}:00+02:00`, started_label: `2026-10-${day} 10:${minute}` };
}

/** `base` with the validation and quality the app listed for analysed case `src`. Throws when
 *  `src` is not `base` but for its validation: a row Rust cannot produce. */
export function graft(base: Readonly<RecordedSessionInfo>, src: Readonly<RecordedSessionInfo>): RecordedSessionInfo {
  const same = (f: (r: Readonly<RecordedSessionInfo>) => unknown) => JSON.stringify(f(base)) === JSON.stringify(f(src));
  const unlike = (["closed", "complete", "datasheet_calibration", "problems", "devices"] as const)
    .filter((k) => !same((r) => (k === "devices" ? r.devices.map((d) => d.label) : r[k])));
  const ownCause = (base.quality?.reasons ?? []).filter((r) => !r.startsWith("Not validated"));
  if (unlike.length > 0 || ownCause.length > 0) {
    throw new Error(`cannot graft ${src.dir_name}'s verdict onto ${base.dir_name}: ${[...unlike, ...ownCause].join("; ")}`);
  }
  return { ...base, validation: src.validation, quality: src.quality };
}

/** Recordings P`n` down to P01 of a study. Reading: list position k (1 = newest) is analysed case
 *  p<k> (wrapping at 14, as `analysisStatus`), with that case's validation and quality; its sample
 *  follows the case's devices (two devices at p04, p08, p12; p13 a G3 on datasheet values). Pilot:
 *  its own sample, never validated. */
export function recordings(p: StudyProfile, n: number): Sampled<RecordedSessionInfo>[] {
  const out: Sampled<RecordedSessionInfo>[] = [];
  // The app's `next_label` over P01..Pn: every row's bump is taken up to Pn, so each offers the same (a literal, as the app sends).
  const next_label = stamp(n + 1).label;
  for (let i = n; i >= 1; i--) {
    const { label, day, name, started_at, started_label } = stamp(i);
    const dir = `2026-10-${day}_10-${String(10 + i).padStart(2, "0")}-00_${label}`;
    const key = `p${String(((n - i) % 14) + 1).padStart(2, "0")}` as keyof typeof S.listed;
    const src = S.listed[key];
    let base: Readonly<RecordedSessionInfo>;
    if (p.id === profileReading.id) {
      base = key === "p13" ? S.recordings.datasheet_g3 : src.devices.length === 2 ? S.recordings.reading_two_devices : S.recordings.reading;
      if (src.validation) base = graft(base, src);
    } else if (p.id === profilePilot.id) base = S.recordings.pilot;
    else throw new Error(`no recording sample for profile ${p.name}`);
    out.push(asRecording(base, { session_id: `0b1d${String(i).padStart(4, "0")}-0000-4000-8000-00000000abcd`, label, name, started_at, started_label, dir_name: dir, path: `${ROOT}\\${dir}`, next_label }));
  }
  return out;
}

/** The refusal `profile_restore_refusal` carries for an older recording
 *  without tag layouts, as the backend words it. */
export const RESTORE_REFUSAL_5_1 = must(S.recordings.lab2_no_tag_layouts.profile_restore_refusal, "lab2_no_tag_layouts refusal");

/** The refusal for an older recording whose manifest names no profile id. */
export const RESTORE_REFUSAL_3_7 = must(S.recordings.old_pilot_no_id.profile_restore_refusal, "old_pilot_no_id refusal");

/** The letter-case refusal for a recording of `profileReading`'s id in upper case. */
export const RESTORE_REFUSAL_CASE = must(S.recordings.reading_case_only.profile_restore_refusal, "reading_case_only refusal");

/** Recordings of profiles not on this computer: "Reading, lab 2"
 *  (3 recordings; the newest without tag layouts, so it refuses, the
 *  next two restore), "Pilot 2025" (2 recordings, all without tag layouts),
 *  "Old pilot" (2 recordings with no profile id, grouped by name) and "Reading, upper
 *  case" (2 recordings naming the Reading profile's id in upper case). */
const LAB2 = [S.recordings.lab2_no_tag_layouts, S.recordings.lab2_restorable, S.recordings.lab2_restorable];

function orphans(cases: Readonly<RecordedSessionInfo>[], idPrefix: string, day: string): Sampled<RecordedSessionInfo>[] {
  return cases.map((c, k) => {
    const dir = `2026-${day}_0${k}-00-00_O${k}`;
    const { label, name, started_at, started_label } = stamp(cases.length - k);
    return asRecording(c, { session_id: `${idPrefix}${String(k).padStart(4, "0")}-0000-4000-8000-0000000000aa`, label, name, started_at, started_label, dir_name: dir, path: `${ROOT}\\${dir}` });
  });
}

export function orphanRecordings(): Sampled<RecordedSessionInfo>[] {
  return [
    ...orphans(LAB2, "4c1e", "11-03"),
    ...orphans([S.recordings.pilot2025_no_tag_layouts, S.recordings.pilot2025_no_tag_layouts], "9a7b", "09-14"),
    ...orphans([S.recordings.old_pilot_no_id, S.recordings.old_pilot_no_id], "0000", "03-02"),
    ...orphans([S.recordings.reading_case_only, S.recordings.reading_case_only], profileReading.id.toUpperCase().slice(0, 4), "02-11"),
  ];
}

/** Three recordings of an id neither saved profile has, named like the Pilot. */
export function twinOrphans(): Sampled<RecordedSessionInfo>[] {
  return orphans([S.recordings.lab2_named_like_pilot, S.recordings.lab2_named_like_pilot, S.recordings.lab2_named_like_pilot], "4c1e", "11-03");
}

/** "Reading, lab 2" with a recording whose footer says it is incomplete and one never closed. */
export function orphanIncomplete(): Sampled<RecordedSessionInfo>[] {
  return orphans([LAB2[0], S.recordings.lab2_incomplete, S.recordings.lab2_unclosed], "4c1e", "11-03");
}

/** Last battery readings, newest first: closed (Neon A at 4 % read 25 s before stop, G3 lab none), not closed with a reading, not closed with the journal cut short, and an unreadable journal. */
export function batteryRecordings(): Sampled<RecordedSessionInfo>[] {
  const cases = [S.recordings.battery_closed, S.recordings.battery_unclosed, S.recordings.battery_lost, S.recordings.battery_unreadable];
  return cases.map((c, k) => {
    const { started_at, started_label } = stamp(20 - k);
    const dir = `2026-10-${20 - k}_10-00-00_B${k}`;
    return asRecording(c, { session_id: `ba77${String(k).padStart(4, "0")}-0000-4000-8000-0000000000bb`, label: `B${k + 1}`, name: `B${k + 1}`, started_at, started_label, dir_name: dir, path: `${ROOT}\\${dir}` });
  });
}

/** The build and the rules revisions the samples' reports name. */
export const BUILD_COMMIT = must(S.analysis.p04.fixations?.build_commit, "build_commit");
export const DELIVERY_REVISION = must(S.delivery_detail.current.analysis_revision, "analysis_revision");

/** Recording 2's fixation report predates this build's rules (its settings
 *  are today's); recording 5's delivery report too. Neither states
 *  a revision or a build, as a report from before the fields reads. */
export const RULES_OUTDATED_FIXATIONS = 2;
export const RULES_OUTDATED_DELIVERY = 5;

/** Fixture recordings p01..p14 whose fixations are missing or not current (p02, p03, p04, p06, p08, p09, p12): the
 *  analysis computes exactly these when it opens. */
export const NOT_CURRENT_FIXATIONS = Object.keys(S.analysis)
  .filter((k) => /^p\d\d$/.test(k))
  .filter((k) => !S.analysis[k as keyof typeof S.analysis].fixations?.current).length;

/** List positions (`recordings`): the newest episode rushed (`points_step_short`,
 *  1 of 2 usable); a passed tracker beside one with no validation; an older
 *  `all_matched` with no accuracy (not usable); a rushed tracker beside one
 *  with no validation. Cases without validation read check, not validated. */
export const RUSHED_NEWEST_VALIDATION = 2;
export const ONE_UNVALIDATED_TRACKER = 8;
export const OLD_NOT_USABLE_VALIDATION = 10;
export const RUSHED_AND_UNVALIDATED = 12;

/** The fixture session analysed for fixations alone (no latency report). */
export const FIXATIONS_ONLY = 7;

/** What `end_session` read of the folder it closed: the listing entry's validation and quality, one row. */
export interface ClosedListing {
  validation: ValidationSummary | null;
  quality: RecordingQuality | null;
  /** Its integrity sentences (`listing_problems`), as Stop's `problems`. */
  problems: string[];
  /** Its footer integrity, as Stop's flags; null or a missing field: complete. */
  integrity: Partial<RecordingIntegrity> | null;
}

/** The closed recording as catalogue row `key` (`listed`, else `recordings`) lists it: both fields Rust-written. */
export function closedListing(key: keyof typeof S.listed | keyof typeof S.recordings): ClosedListing {
  const row = must(S.listed[key] ?? S.recordings[key], `catalogue row ${key}`);
  return { validation: row.validation && sampled(row.validation), quality: row.quality && sampled(row.quality), problems: [...row.problems], integrity: row.integrity && sampled(row.integrity) };
}

/** A quality no catalogue row has: sentinel sentences that only the backend could have sent. */
export function qualityWith(word: QualityWord, reasons: string[]): ClosedListing {
  return { validation: null, quality: { word, reasons, devices: [] }, problems: [], integrity: null };
}

/** A closed recording whose listing entry could not be read at Stop. */
export const QUALITY_UNREAD: ClosedListing = { validation: null, quality: null, problems: [], integrity: null };

/** What the Sessions list reads of recording `i` (1 to 14, then they wrap), at `path`. */
export function analysisStatus(path: string, i: number): Sampled<SessionAnalysisStatus> {
  const key = `p${String(((i - 1) % 14) + 1).padStart(2, "0")}` as keyof typeof S.analysis;
  return asAnalysis(S.analysis[key], { path });
}

/** A recording whose fixation and latency analyses were both just run. */
const computedAnalysis = S.analysis.computed;

/** Row `st` after this run computed its fixation or latency report: each one as this build writes it. */
export function asComputed(st: Readonly<SessionAnalysisStatus>, fixations: boolean, delivery: boolean): Sampled<SessionAnalysisStatus> {
  return sampled({ ...st, fixations: fixations ? computedAnalysis.fixations : st.fixations, delivery: delivery ? computedAnalysis.delivery : st.delivery });
}

/** Row `st` whose fixations report counts `n`. */
export function withFixationCount(st: Readonly<SessionAnalysisStatus>, n: number): Sampled<SessionAnalysisStatus> {
  const f = st.fixations;
  return sampled({ ...st, fixations: f && { ...f, n_fixations: n } });
}

/** Row `st` whose fixations report counts none inside: the profile recorded no surface size. */
export function withNoInsideCount(st: Readonly<SessionAnalysisStatus>): Sampled<SessionAnalysisStatus> {
  const f = st.fixations;
  return sampled({ ...st, fixations: f && { ...f, n_fixations_inside: null } });
}

/** Row `st` after the saved thresholds changed: its fixations report no longer matches them. */
export function withThresholdsChanged(st: Readonly<SessionAnalysisStatus>): Sampled<SessionAnalysisStatus> {
  const f = st.fixations;
  return sampled({ ...st, fixations: f && { ...f, config_matches_current: false, current: false, outdated_causes: [...new Set([...f.outdated_causes, "settings" as const])] } });
}

/** Row `st` whose fixations report reads outdated for `causes`. */
export function withFixationsOutdated(st: Readonly<SessionAnalysisStatus>, causes: OutdatedCause[]): Sampled<SessionAnalysisStatus> {
  const f = st.fixations ?? computedAnalysis.fixations;
  return sampled({ ...st, fixations: f && { ...f, current: false, outdated_causes: causes } });
}

/** Row `st` whose latency report reads outdated for `causes` (a computed report when it had none). */
export function withDeliveryOutdated(st: Readonly<SessionAnalysisStatus>, causes: OutdatedCause[]): Sampled<SessionAnalysisStatus> {
  const d = st.delivery ?? computedAnalysis.delivery;
  return sampled({ ...st, delivery: d && { ...d, current: false, outdated_causes: causes } });
}

/** What `compute_session_fixations` answers for the folder at `path`: the counts of the computed case. */
export function fixationsComputed(path: string) {
  const c = must(computedAnalysis.fixations, "computed fixations");
  return {
    csv: `${path}\\fixations.csv`, samples_csv: `${path}\\fixation_samples.csv`, report_path: `${path}\\fixations.report.json`, n_rows: 2948,
    n_fixations: c.n_fixations, n_fixations_inside: c.n_fixations_inside, stimuli: c.stimuli, is_reference: c.is_reference,
    analysis_revision: must(c.analysis_revision, "analysis_revision"), build_commit: must(c.build_commit, "build_commit"),
  };
}

export const offlineFixations: OfflineFixationSettings = (() => {
  const config = {
    ...blank.OfflineFixationConfig,
    i2mc: {
      ...blank.OfflineFixationConfig.i2mc,
      window_ms: 200,
      step_ms: 20,
      downsample_factors: [2, 5, 10],
      threshold_n_std: 2,
      merge_gap_ms: 30,
      merge_dist_deg: 0.7,
      min_dur_ms: 40,
      max_interp_gap_ms: 100,
      interp_edge_samples: 3,
      max_disp_deg: 1.5,
      onoffset_thresh: 3,
    },
    reproject: true,
  };
  return { ...blank.OfflineFixationSettings, config, reference: config, is_reference: true };
})();

export const deliveryDetail = asDeliveryDetail(S.delivery_detail.current);

/** A recording whose pose rows carry no latency stamp,
 *  and no two-way probe was recorded, so A rests on Sender Reports. */
export const deliveryDetailOld = asDeliveryDetail(S.delivery_detail.old_pose);

/** The current report, its consumer on the host clock. */
export const deliveryDetailHostClock = asDeliveryDetail({
  ...S.delivery_detail.current,
  consumers: S.delivery_detail.current.consumers.map((c) => ({ ...c, same_clock: true })),
});

/** A report with no revision or build (no anchor block): read as older
 *  rules, so this build's latency rules are newer. */
export const deliveryDetailNoProvenance = asDeliveryDetail(S.delivery_detail.no_provenance);

/** An older report written without means reads: every mean absent. */
export const deliveryDetailOldNoMeans = asDeliveryDetail(S.delivery_detail.old_pose_no_means);

/** Core's verdict list, written by core's test `verdict_rules_file_is_cores`;
 *  trust itself comes from the catalogue (`trust`). */
const VERDICT_RULES = JSON.parse(
  readFileSync(fileURLToPath(new URL("./verdict-rules.json", import.meta.url)), "utf8"),
) as Record<EpisodeVerdict, { matches_trusted: boolean }>;

/** Every verdict core has, in its declaration order. */
export const VERDICTS = Object.keys(VERDICT_RULES) as EpisodeVerdict[];

/** The backend's `matches_trusted` and `usable` for `verdict`: core's reader's
 *  answer on the catalogue episode of that verdict, so no usable rule lives
 *  here. A scene's forced device or conditions do not change it. */
export function trust(verdict: EpisodeVerdict): { matches_trusted: boolean; usable: boolean } {
  const e = S.validation_episodes.every_verdict.find((x) => x.verdict === verdict);
  if (!e) throw new Error(`no catalogue episode has verdict ${verdict}`);
  return { matches_trusted: e.matches_trusted, usable: e.usable };
}

/** The backend's `lag_usable` for `lag`: `LagScore::usable` per status, sampled from Rust. */
export function lagUsableOf(lag: DeviceScore["lag"] | undefined): boolean {
  return lag ? lagUsable[lag.status] : false;
}

/** A score with no matched target, as core scores a none_matched episode. */
export function noneMatchedMetrics(label: string): DeviceScore {
  const d = deviceMetrics(label, true);
  return {
    ...d,
    targets: d.targets.map((t) => ({
      ...t, acc_x_deg: null, acc_y_deg: null, acc_deg: null, matched_fixation: false, match_distance_mm: null, fixation_duration_ms: null,
    })),
    median_acc_deg: null,
    median_n: 0,
  };
}

export function deviceMetrics(label: string, good: boolean): DeviceScore {
  const targets = TARGETS.map((t, k) => {
      const miss = !good && k === 3;
      const acc = good ? 0.4 + k * 0.12 : 0.9 + k * 0.35;
      return {
        ...blank.TargetScore,
        label: t.label,
        acc_x_deg: miss ? null : acc * 0.7,
        acc_y_deg: miss ? null : acc * 0.6,
        acc_deg: miss ? null : acc,
        rms_x_deg: miss ? null : 0.08,
        rms_y_deg: miss ? null : 0.09,
        rms_deg: miss ? null : 0.12,
        std_x_deg: miss ? null : 0.15,
        std_y_deg: miss ? null : 0.17,
        std_deg: miss ? null : 0.23,
        data_loss_pct: miss ? null : 1.2 + k,
        matched_fixation: !miss,
        match_distance_mm: miss ? null : acc * 11,
        fixation_duration_ms: miss ? null : 820 - k * 40,
        offset_x_mm: miss ? null : acc * 8,
        offset_y_mm: miss ? null : -acc * 6,
      };
    });
  // The backend's median over the matched targets that have an accuracy.
  const accs = targets.flatMap((t) => (t.matched_fixation && t.acc_deg !== null ? [t.acc_deg] : [])).sort((a, b) => a - b);
  const mid = Math.floor(accs.length / 2);
  return {
    ...blank.DeviceScore,
    device_id: 1,
    device_label: label,
    targets,
    // Bad: 200 Hz, a fifth of the grid never captured, then the received rows' causes.
    overall_data_loss_pct: good ? 2.4 : 29.8,
    loss_missing_pct: good ? 0 : 20,
    loss_tracker_pct: good ? 1.1 : 2.0,
    loss_freshness_pct: good ? 0.9 : 5.3,
    loss_registration_pct: good ? 0.4 : 2.5,
    loss_of_received_pct: good ? 2.4 : 12.25,
    n_samples: 4000,
    n_expected_samples: good ? 4000 : 5000,
    gaze_rate_hz: 200,
    classifier_rate_hz: 200,
    n_fixations: 14,
    n_eligible_fixations: 9,
    dist_lim_mm: 38,
    classifier_distance_mm: 640,
    layout_max_distance_mm: 2100,
    layout_min_angle_deg: 9.4,
    layout_needed_angle_deg: 4.76,
    classifier_distance_measured: true,
    accuracy_threshold_deg: 1.5,
    median_acc_deg: accs.length % 2 ? accs[mid] : (accs[mid - 1] + accs[mid]) / 2,
    median_n: accs.length,
    lag: {
      ...blank.LagScore,
      status: good ? "good" : "imprecise",
      lag_ms: good ? -22 : -40,
      ci_low_ms: good ? -28 : -90,
      ci_high_ms: good ? -16 : 10,
      vor_gain: good ? 0.96 : 0.81,
      windows: good ? 9 : 3,
      rejected: good ? 2 : 11,
      head_motion_deg: good ? 31 : 7,
    },
    nod_boundary: "marked",
    points_window: [1793000000, 1793000014],
    nod_window: [1793000014, 1793000024],
  };
}

/** The recorded episode list of catalogue case `key`, as `get_session_validation_episodes` reads it. */
export function validationEpisodes(key: keyof typeof S.validation_episodes = "recorded"): Sampled<ValidationEpisodeSummary>[] {
  return S.validation_episodes[key].map((e) => sampled(e));
}

/** The `recorded` list with the journal's numbers replaced, in list order: a gap (an
 *  artefact write failed) or null (an episode the journal does not pair). */
export function numberedEpisodes(numbers: (number | null)[]): Sampled<ValidationEpisodeSummary>[] {
  return validationEpisodes().map((e, i) => Object.assign(e, { number: numbers[i] ?? null }));
}

// ── The validation plot in degrees ─────────────────────────────────────

/** One plot target's metrics: `acc` and the per-axis angles as given (null
 *  for none, `undefined` drops the keys, as an older or foreign artefact
 *  may), `mm` the residual offset, deliberately not the angles' direction. */
function plotTarget(
  label: string,
  acc: number | null,
  axes: [number, number] | null | undefined,
  mm: [number, number] | null,
  matched = true,
): TargetScore {
  const t: TargetScore = {
    ...blank.TargetScore,
    label,
    acc_x_deg: axes ? axes[0] : null,
    acc_y_deg: axes ? axes[1] : null,
    acc_deg: matched ? acc : null,
    rms_x_deg: matched ? 0.08 : null,
    rms_y_deg: matched ? 0.09 : null,
    rms_deg: matched ? 0.12 : null,
    std_x_deg: matched ? 0.15 : null,
    std_y_deg: matched ? 0.17 : null,
    std_deg: matched ? 0.23 : null,
    data_loss_pct: matched ? 1.5 : null,
    matched_fixation: matched,
    match_distance_mm: mm ? Math.hypot(mm[0], mm[1]) : null,
    fixation_duration_ms: matched ? 640 : null,
    offset_x_mm: mm ? mm[0] : null,
    offset_y_mm: mm ? mm[1] : null,
  };
  if (axes === undefined) {
    delete (t as Partial<TargetScore>).acc_x_deg;
    delete (t as Partial<TargetScore>).acc_y_deg;
  }
  return t;
}

function plotDevice(targets: TargetScore[], threshold: number | null): DeviceScore {
  const accs = targets.flatMap((t) => (t.matched_fixation && t.acc_deg !== null ? [t.acc_deg] : [])).sort((a, b) => a - b);
  const mid = Math.floor(accs.length / 2);
  return {
    ...deviceMetrics("Neon A", true),
    targets,
    accuracy_threshold_deg: threshold,
    median_acc_deg: accs.length % 2 ? accs[mid] : (accs[mid - 1] + accs[mid]) / 2,
    median_n: accs.length,
  };
}

/** A 9-grid (0.1/0.5/0.9) on a 600 x 340 mm surface under a 1.5 deg
 *  threshold. A near perfect; B 1.4 deg whose mm offset would exceed an mm
 *  ring; C 2.0 warn; D 6.0 on the top row pointing out; E unmatched; F
 *  matched with no per-axis values; G matched with no accuracy; H at the
 *  boundary (acc 1.4996, axes' hypot 1.5002); I 6.0 on the left column
 *  pointing out. Every matched mm offset disagrees with its angles. */
export const PLOT_DEG_TARGETS: TargetScore[] = S.validation_episodes.plot_degrees[0].device.targets;

/** The monitor layout with TL at 6 deg pointing straight down at BL, and
 *  J (BR's place) matched with its per-axis keys absent. */
export const PLOT_CAP_TARGETS: TargetScore[] = S.validation_episodes.plot_cap[0].device.targets;

/** P and Q 25 mm apart, P at 6 deg pointing at Q, N 1.7 deg warn. */
export const PLOT_TIGHT_TARGETS: TargetScore[] = S.validation_episodes.plot_tight[0].device.targets;

/** The tight layout's targets with P and Q 2 mm apart. */
export const PLOT_CROWDED_TARGETS: TargetScore[] = S.validation_episodes.plot_crowded[0].device.targets;

/** Step 1 of the plot test: the 9-grid episode. */
export function plotDegreesEpisode(): Sampled<ValidationEpisodeSummary> {
  return sampled(S.validation_episodes.plot_degrees[0]);
}

/** Step 2: the monitor's layout, TL capped toward BL. */
export function plotCapEpisode(): Sampled<ValidationEpisodeSummary> {
  return sampled(S.validation_episodes.plot_cap[0]);
}

/** Step 2b: the tight layout. */
export function plotTightEpisode(): Sampled<ValidationEpisodeSummary> {
  return sampled(S.validation_episodes.plot_tight[0]);
}

/** Step 2c: the crowded layout. */
export function plotCrowdedEpisode(): Sampled<ValidationEpisodeSummary> {
  return sampled(S.validation_episodes.plot_crowded[0]);
}

/** Step 3: a live score with no threshold on the monitor's own targets,
 *  one of them 6 deg off (capped). */
export function plotLiveNoThreshold(): DeviceScore {
  return plotDevice([
    plotTarget("C", 0.6, [0.36, 0.48], [3, 4]),
    plotTarget("TL", 6.0, [0, 6], [0, -40]),
    plotTarget("TR", 0.8, [-0.48, 0.64], [-4, 5]),
    plotTarget("BR", 2.0, [1.2, 1.6], [4, 4]),
    plotTarget("BL", 0.7, [0.42, -0.56], [3, -4]),
  ], null);
}

// Scenario data shared by two or more screen groups (`screens/*.spec.ts`).

// One episode per verdict in a recorded list. Each reads its own word.
type EpisodeVerdictName = ReturnType<typeof validationEpisodes>[number]["verdict"];

export const freshProfile = {
  ...profilePilot,
  id: "7f3c2a10-0000-4000-8000-000000000003",
  name: "Fresh study",
  bcast_port: 8767,
};

/** Neon A and G3 lab, both recording. */
export const twoTrackers = () => ({ devices: [{ ...neon }, { ...g3 }] });

export const NOT_VALIDATED = "Not validated yet.";

/** Core's sentence for `condition`, as the reader wrote it over the catalogue's one episode per verdict: the mock's
 *  `condition_notes` when a scene sets none. */
export function coreNote(condition: EpisodeVerdict): string {
  for (const e of S.validation_episodes.every_verdict) {
    const i = e.conditions.indexOf(condition);
    if (i >= 0) return must(e.condition_notes[i], `${condition}'s note`);
  }
  throw new Error(`no catalogue episode has ${condition}`);
}

// The backend judges a validation episode (`EpisodeVerdict`); the GUI only
// shows it, through one `VerdictBadge` per site: fraction, a word of its
// own, the tone as `data-tone`. This episode matched 5/5 over a 14 s points
// window, which looks complete: the backend says the step
// was short. Core's own sentences, so a reworded note reaches the specs.
export const SHORT_STEP = coreNote("points_step_short");

// Accuracy is the backend's verdict too. Every target matched, but the
// median is above the study's threshold: amber, never "Validated.".
export const OVER = coreNote("accuracy_over_threshold");

const rgbOf = (hex: string) => `rgb(${[1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16)).join(", ")})`;

/** Each stage's ink, as the browser computes it: the strip legend, the modal legend and its bands all paint these. */
export const STAGE_RGB: Readonly<Record<string, string>> = Object.fromEntries(
  Object.entries({
    transit: "#9078ff",
    "B in GazeDeck": "#9421bc",
    queue: "#685589",
    decode: "#ae80c3",
    mailbox: "#7440f8",
    detect: "#a0b6d3",
    handoff: "#935fba",
  }).map(([k, v]) => [k, rgbOf(v)]),
);

/** Gaze B's colour, as the browser computes it. */
export const GAZE_B_RGB = STAGE_RGB["B in GazeDeck"];

/** Outcome and gate inks of the strip's first two panels, by legend label: their meanings stay put. */
export const GAZE_OUTCOME_RGB: Readonly<Record<string, string>> = Object.fromEntries(
  Object.entries({ projected: "#34d399", "no estimate": "#64748b", "no pose": "#fb7185", stale: "#fbbf24", lead: "#a78bfa" }).map(([k, v]) => [k, rgbOf(v)]),
);
export const POSE_OUTCOME_RGB: Readonly<Record<string, string>> = Object.fromEntries(
  Object.entries({
    tags: "#34d399",
    "one tag": "#38bdf8",
    "forward blur": "#fbbf24",
    superseded: "#475569",
    "no pose": "#fb7185",
    residual: "#e11d48",
    "few tags": "#ea580c",
    "out of order": "#94a3b8",
    skipped: "#7f1d1d",
    "residual gate": "#f43f5e",
    "max residual px": "#67e8f9",
  }).map(([k, v]) => [k, rgbOf(v)]),
);
export const FRESHNESS_GATE_RGB = rgbOf("#f43f5e");

/** A recording still running, as the list shows it: the folder the mock
 *  backend opens for the label P15. */
export function runningRecording(): Sampled<RecordedSessionInfo> {
  return asRecording(S.recordings.unclosed, {
    session_id: "0b1d9999-0000-4000-8000-00000000abcd",
    label: "P15",
    name: "P15",
    started_at: "2026-11-05T10:00:00+01:00",
    started_label: "2026-11-05 10:00",
    dir_name: "2026-11-05_10-00-00_P15",
    path: "C:\\Users\\operator\\Documents\\GazeDeck\\recordings\\2026-11-05_10-00-00_P15",
  });
}

export const EVERY_VERDICT: [EpisodeVerdictName, number, "ok" | "warn" | "bad"][] = [
  ["all_matched", 5, "ok"],
  ["accuracy_over_threshold", 5, "warn"],
  ["some_unmatched", 4, "bad"],
  ["beyond_layout_reach", 5, "bad"],
  ["points_step_short", 5, "bad"],
  ["points_step_truncated", 5, "bad"],
  ["none_matched", 0, "bad"],
];

/** One episode per verdict, in `EVERY_VERDICT`'s order, each a score the reader judges so. */
export const everyVerdictEpisodes = () => validationEpisodes("every_verdict");

/** Reading (P01..P14), Pilot (P01..P03, paths of its own), Fresh (none). */
export function threeStudies(over: Partial<Scenario> = {}): Partial<Scenario> {
  const pilot = recordings(profilePilot, 3).map((r) =>
    asRecording(r, { session_id: r.session_id.replace("0b1d", "0b1e"), dir_name: `${r.dir_name}_pilot`, path: `${r.path}_pilot` }),
  );
  return {
    profiles: [profileReading, profilePilot, freshProfile],
    recordings: [...recordings(profileReading, 14), ...pilot],
    ...over,
  };
}

export const NARROW = { width: 1024, height: 700 };

/** The profile's 14 recordings, the oldest in a format this build refuses (never exported): Start warns Other format. */
export function withOlderFormat(rows: Sampled<RecordedSessionInfo>[]): Sampled<RecordedSessionInfo>[] {
  const oldest = rows[rows.length - 1];
  return [...rows.slice(0, -1), asRecording(S.recordings.export_old_format, identity(oldest))];
}

export const BLOCKED_04: Partial<Scenario> = {
  devices: [{ ...neon, reachable: false, unreachable_for_s: 42 }, { ...g3 }],
  broadcaster: broadcasterBindError,
  freeDiskBytes: 1.2 * 1024 ** 3,
};

// The window sizes an operator meets: the two capture widths, Tauri's
// default window (960x720, no minimum) and a short one.
export const ACTION_SIZES = [
  { width: 1440, height: 900 },
  { width: 1024, height: 700 },
  { width: 960, height: 720 },
  { width: 960, height: 540 },
];

export const neonB = () => ({ ...neon, device_id: 3, label: "Neon B", hardware_id: "7a1c4e9b2d3f5068", address: "192.168.1.22" });
