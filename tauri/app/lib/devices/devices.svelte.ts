// Backend system status, live states and telemetry, discovery, the selected device. Imports only toasts (`core/tests/layering.rs`).

import * as api from "../api";
import { fmtHms } from "../time";
import type { Tone } from "../tone";
import { toasts } from "../toasts/toasts.svelte";
import type { BroadcasterStatus, DeviceLink, DeviceLiveState, DeviceStatus, FreeDisk, GazeBinOut, PoseBinOut, ProbeStatusOut, RecordingStatus, RememberedAddress, SystemStatus, WindowPayload } from "../types";

/** `recovering` = no data, comes back without the operator; `failed` = stays down. */
type LinkClass = "up" | "starting" | "recovering" | "failed";

/** Record over every core variant: a new `DeviceLink` kind fails the type check until it gets a class, never reads 'not lost'. */
const LINK_CLASS: Record<DeviceLink["kind"], LinkClass> = {
  connecting: "starting",
  streaming: "up",
  silent: "recovering",
  reconnecting: "recovering",
  failed: "failed",
};

function linkClass(link: DeviceLink | undefined): LinkClass {
  return link ? LINK_CLASS[link.kind] : "starting";
}

export function describeLink(link: DeviceLink | undefined): string {
  switch (link?.kind) {
    case undefined:
    case "connecting":
      return "connecting";
    case "streaming":
      return "streaming";
    case "silent":
      return `no data for ${link.seconds} s`;
    case "reconnecting":
      return `reconnecting ${link.stream} (attempt ${link.attempt})${link.error ? `: ${link.error}` : ""}`;
    case "failed":
      return `${link.stream} failed: ${link.error}`;
  }
}

/** What the operator checks while a link recovers on its own; warm-up card and live banner say it alike. */
export const LINK_REMEDY = "Check the tracker and the Wi-Fi.";

export const writeFailuresText = (n: number) => `${n.toLocaleString()} disk writes failed`;

/** Link states not delivering data that need the network or the operator to recover. */
export function linkLost(link: DeviceLink | undefined): boolean {
  const c = linkClass(link);
  return c === "recovering" || c === "failed";
}

/** Lost link that comes back on its own: warm-up card and live banner show `LINK_REMEDY` on this one predicate. */
export function linkRecovers(link: DeviceLink | undefined): boolean {
  return linkClass(link) === "recovering";
}

/** Lost link whose gaze is still recorded (core decides, with hysteresis): only video, so mapping onto surfaces, is lost. */
export function gazeFlowing(link: DeviceLink | undefined): boolean {
  // A lost variant without the field reads no gaze: the safe side.
  return linkLost(link) && !!link && "gaze_flowing" in link && link.gaze_flowing;
}

/** Device row reading for both screens; `label` = `word` plus `: cause` when there is one (warm-up row, title). */
interface DeviceRowStatus {
  tone: Extract<Tone, "ok" | "info" | "bad">;
  label: string;
  /** Status word for the live tile's name line, so the name keeps its tail; non-lost unreachable rows add ' · last seen ...'. */
  word: string;
  cause: string | null;
}

function rowStatus(tone: DeviceRowStatus["tone"], word: string, cause: string | null = null): DeviceRowStatus {
  return { tone, word, cause, label: cause ? `${word}: ${cause}` : word };
}

const EMPTY_BROADCASTER: BroadcasterStatus = {
  running: false,
  error: null,
  host: "127.0.0.1",
  port: 8888,
  throughput: 0,
  client_count: 0,
  echo_count: 0,
  last_pong_rtt_ms: null,
  inbound_without_session: 0,
  echoing_clients: 0,
  consumer_lagged: 0,
  c_rt_ms_last: null,
  c_rt_ms_mean: null,
  c_rt_ms_max: null,
};

const EMPTY_EVIDENCE: RecordingStatus = {
  active: false,
  session_id: null,
  label: null,
  pose_rows: 0,
  gaze_rows: 0,
  session_dir: null,
  write_failures: 0,
  device_write_failures: [],
  validations: [],
  elapsed_s: 0,
  marks: 0,
  last_closed: null,
};

/** One device's telemetry rings; bins keyed by device time (`GazeBinOut.t`), not arrival. */
interface DeviceWindows {
  gaze: GazeBinOut[];
  pose: PoseBinOut[];
  maxReprojErrPx: number;
  /** Stale side of the pose-freshness gate in force, ms. */
  maxPoseAgeMs: number;
  /** Newest two-way probe batch, as of the last tick; `null` until one. */
  probe: ProbeStatusOut | null;
  /** Newest bin key and host arrival time; the chart edge advances on host time so a stalled stream shows empty bins, not a frozen trace. */
  newestT: number;
  newestArrivedAt: number;
}

/** Bins kept per device (device-seconds). */
const WINDOW_KEEP = 120;
/** Device-seconds the strip draws; a tile's surface reason holds over the same span. */
export const WINDOW_SHOW_S = 60;

/** Bins with device-second `t` inside the shown span before the newest (by `t`, not count: a stalled scene leaves gaps). */
export function shownBins<B extends { t: number }>(bins: B[]): B[] {
  if (bins.length === 0) return bins;
  const newest = bins[bins.length - 1].t;
  return bins.filter((b) => b.t > newest - WINDOW_SHOW_S);
}

/** Merges ascending `incoming` into `have`, same-key bins replaced, trimmed to `WINDOW_KEEP`. */
function upsertBins<B extends { t: number }>(have: B[], incoming: B[]): B[] {
  if (incoming.length === 0) return have;
  const byT = new Map<number, B>();
  for (const b of have) byT.set(b.t, b);
  for (const b of incoming) byT.set(b.t, b);
  const out = [...byT.values()].sort((a, b) => a.t - b.t);
  return out.length > WINDOW_KEEP ? out.slice(out.length - WINDOW_KEEP) : out;
}

class Devices {
  /** Written by `refreshStatus` and `discoverNow`. */
  devices = $state<DeviceStatus[]>([]);
  /** Written by `noteLiveState`, cleared by `resetActivation` (recorder). */
  liveStates = $state<Record<number, DeviceLiveState>>({});
  discovering = $state(false);
  /** Written by `refreshStatus` only. */
  broadcaster = $state<BroadcasterStatus>({ ...EMPTY_BROADCASTER });
  /** The open recording's evidence; `refreshStatus` writes it with devices and broadcaster, so a late older reply is dropped whole. */
  evidence = $state<RecordingStatus>({ ...EMPTY_EVIDENCE });
  /** The app's answers for the active profile (`SystemStatus`): it records; it records and can validate. Written by `refreshStatus` only. */
  records = $state(true);
  validates = $state(false);
  /** Remembered addresses no listed device holds whose last probe failed (`SystemStatus.remembered`). Written by `refreshStatus` only. */
  remembered = $state<RememberedAddress[]>([]);
  /** `SystemStatus.session_locked`: the app's lock. Written by `refreshStatus` only. */
  sessionLocked = $state(false);
  /** Written by `refreshStatus` only. null: unknown. */
  freeDisk = $state<FreeDisk | null>(null);

  /** Order of `refreshStatus` calls and of the last reply applied. */
  private statusSeq = 0;
  private statusApplied = $state(0);
  private discoveryInterval: ReturnType<typeof setInterval> | null = null;

  // ── Live screen: selected device, preview ports, telemetry windows ─────
  /** Operator's pick; `applyDevices` latches it so an arriving device never takes the view. */
  private pickedDeviceId = $state<number | null>(null);
  /** The open recording lost rows to failed disk writes (devices, journal or consumer stream). One predicate for the
   *  pill, the Stop line (says it) and the validation refusal (description only, because the Stop line says it). */
  get writeFailed(): boolean {
    return this.evidence.write_failures > 0;
  }

  /** This device's failed disk writes in the open recording; 0 when absent or none open. */
  writeFailuresOf(deviceId: number): number {
    return this.evidence.device_write_failures.find((d) => d.device_id === deviceId)?.write_failures ?? 0;
  }

  /** The device the live screen shows; never an inactive one. */
  get selectedDeviceId(): number | null {
    const active = this.activeDevices;
    if (active.length === 0) return null;
    const picked = this.pickedDeviceId;
    return picked !== null && active.some((d) => d.device_id === picked)
      ? picked
      : active[0].device_id;
  }
  get selectedDevice(): DeviceStatus | null {
    const id = this.selectedDeviceId;
    return id === null ? null : (this.devices.find((d) => d.device_id === id) ?? null);
  }
  selectDevice(deviceId: number) {
    this.pickedDeviceId = deviceId;
  }
  /** Only with more than one device is a tile a selector and a panel label names its device. */
  get hasChoice(): boolean {
    return this.activeDevices.length > 1;
  }
  /** Every write of `devices`: keeps the shown device while active, else the first active. Latched here, not in the getter,
   *  so a returning device that sorts first never takes the view. */
  private applyDevices(list: DeviceStatus[]) {
    const shown = this.selectedDeviceId;
    this.devices = list;
    const active = this.activeDevices;
    const picked = this.pickedDeviceId;
    if (picked !== null && active.some((d) => d.device_id === picked)) return;
    this.pickedDeviceId =
      shown !== null && active.some((d) => d.device_id === shown) ? shown : (active[0]?.device_id ?? null);
  }
  /** Raw-frame WebSocket port per device (`device:frame_server`), one server per activation. */
  frameWsPorts = $state<Record<number, number>>({});
  get frameWsPort(): number | null {
    const id = this.selectedDeviceId;
    return id === null ? null : (this.frameWsPorts[id] ?? null);
  }
  /** Fed by the 1 Hz `device:window` event. */
  windows = $state<Record<number, DeviceWindows>>({});
  /** Folded by default: the engineering view is one click away. */
  telemetryCollapsed = $state(true);

  // ── Derived getters ────────────────────────────────────────────────────

  get activeDevices(): DeviceStatus[] {
    return this.devices.filter((d) => d.active);
  }

  get reachableDevices(): DeviceStatus[] {
    return this.devices.filter((d) => d.reachable);
  }

  /** Removes an inactive device (mDNS ones also expire on their own; hand-entered ones only leave this way). */
  async forgetDevice(deviceId: number) {
    try {
      await api.forgetDevice(deviceId);
      await this.refreshStatus();
    } catch (e) {
      toasts.pushToast("error", `Remove failed: ${e}`);
    }
  }

  /** Forgets a remembered address (its setup row's Remove): GazeDeck stops trying it. */
  async forgetAddress(address: string, port: number) {
    try {
      await api.forgetAddress(address, port);
      await this.refreshStatus();
    } catch (e) {
      toasts.pushToast("error", `Remove failed: ${e}`);
    }
  }

  get unreachableDevices(): DeviceStatus[] {
    return this.devices.filter((d) => !d.reachable);
  }

  get lostDevices(): DeviceStatus[] {
    return this.activeDevices.filter((d) => linkLost(this.liveStates[d.device_id]?.link));
  }

  /** Inactive: the discovery ping's verdict. Active: the link reported each second. */
  deviceStatus(d: DeviceStatus): DeviceRowStatus {
    if (!d.active) {
      if (d.reachable) return rowStatus("ok", "reachable");
      const ago = d.unreachable_for_s != null ? ` · last seen ${fmtHms(d.unreachable_for_s)} ago` : "";
      return rowStatus("bad", `unreachable${ago}`);
    }
    const link = this.liveStates[d.device_id]?.link;
    switch (linkClass(link)) {
      case "up":
        return rowStatus("ok", "streaming");
      case "starting":
        // A failed attempt becomes reconnecting or failed (bad), so this never stays calm on a fault.
        return rowStatus("info", "connecting…");
      case "recovering":
      case "failed":
        return rowStatus("bad", "connection lost", describeLink(link));
    }
  }

  /** Start pressed, no applied locked reply yet (the recorder writes it): covers Start press until a status reply says
   *  locked, a failed or cancelled start unwound, or Stop closed or failed. A locked poll mid-start may clear it early: `sessionLocked`
   *  then carries the lock, and opens it only once the app reports unlocked. */
  startInFlight = $state(false);

  get isSessionLocked(): boolean {
    return this.startInFlight || this.sessionLocked;
  }

  deviceLabel(deviceId: number): string {
    const d = this.devices.find((x) => x.device_id === deviceId);
    return d ? d.label || d.name : `device ${deviceId}`;
  }

  // ── Backend reads ──────────────────────────────────────────────────────

  /** A status read was sent; before the first, startup's own read is still to come. */
  get statusRequested(): boolean {
    return this.statusSeq > 0;
  }

  /** Last status read sent; a later `statusRead` above it reflects everything before. */
  get statusIssued(): number {
    return this.statusSeq;
  }

  /** The status read last applied. */
  get statusRead(): number {
    return this.statusApplied;
  }

  async refreshStatus() {
    try {
      // Poll and completion refresh overlap: an older reply landing late is dropped whole (it would restore a stale count).
      const seq = ++this.statusSeq;
      const s: SystemStatus = await api.getSystemStatus();
      if (seq < this.statusApplied) return;
      this.statusApplied = seq;
      this.applyDevices(s.devices);
      this.remembered = s.remembered;
      this.broadcaster = s.broadcaster;
      this.evidence = s.evidence;
      this.records = s.records;
      this.validates = s.validates;
      this.sessionLocked = s.session_locked;
      if (s.session_locked) this.startInFlight = false;
    } catch (e) {
      console.error(e);
    }
    // No session-list reload here: this runs at 1 Hz and the list walks every recording's manifest.
    // No disk read either: a slow volume would hold every caller (a validation verdict, Stop) behind it.
  }

  /** A free-disk read is pending; `diskReadSkips` counts 1 Hz ticks it held (other callers would age it faster than time). */
  private diskReadPending = false;
  private diskReadSkips = 0;

  /** The 1 Hz status tick's read: a pending read past the backend's 2 s bound (3 ticks) is unknown, not the last good number. */
  tickFreeDiskSpace() {
    if (this.diskReadPending && ++this.diskReadSkips >= 3) this.freeDisk = null;
    void this.refreshFreeDiskSpace();
  }

  /** One read at a time: a hung volume holds one blocking backend thread, not one per call. */
  async refreshFreeDiskSpace() {
    if (this.diskReadPending) return;
    this.diskReadPending = true;
    this.diskReadSkips = 0;
    try {
      this.freeDisk = await api.getFreeDiskSpace();
    } catch (e) {
      // A failed read is unknown, not the last good number.
      this.freeDisk = null;
      console.error(e);
    } finally {
      this.diskReadPending = false;
    }
  }

  noteLiveState(deviceId: number, state: DeviceLiveState) {
    this.liveStates = { ...this.liveStates, [deviceId]: state };
  }

  noteFrameServer(deviceId: number | null, port: number | null) {
    if (port && deviceId != null) {
      this.frameWsPorts = { ...this.frameWsPorts, [deviceId]: port };
    }
  }

  /** Upserts a `device:window` tick's bins by key: a bin arrives while filling and again complete, and a late gaze burst corrects one already drawn. */
  noteWindow(ev: WindowPayload) {
    const prev = this.windows[ev.device_id];
    const gaze = upsertBins(prev?.gaze ?? [], ev.gaze);
    const pose = upsertBins(prev?.pose ?? [], ev.pose);
    const newestT = Math.max(
      prev?.newestT ?? Number.NEGATIVE_INFINITY,
      gaze.length ? gaze[gaze.length - 1].t : Number.NEGATIVE_INFINITY,
      pose.length ? pose[pose.length - 1].t : Number.NEGATIVE_INFINITY,
    );
    const advanced = prev === undefined || newestT > prev.newestT;
    this.windows = {
      ...this.windows,
      [ev.device_id]: {
        gaze,
        pose,
        maxReprojErrPx: ev.max_reproj_err_px,
        maxPoseAgeMs: ev.max_pose_age_ms,
        probe: ev.probe ?? null,
        newestT,
        newestArrivedAt: advanced ? Date.now() : prev!.newestArrivedAt,
      },
    };
  }

  /** Per-activation state: a stale entry would read `streaming` before the new task's first tick. Called at each start. */
  resetActivation() {
    this.liveStates = {};
    this.windows = {};
    this.frameWsPorts = {};
  }

  // ── Discovery ──────────────────────────────────────────────────────────

  async discoverNow() {
    // Skip if running (not cancel): a scan can outlast the 10 s interval (sequential 5 s HTTP probes), and
    // overlapping scans insert the same device under two ids (the known-check and insert straddle an await).
    if (this.discovering) return;
    this.discovering = true;
    try {
      this.applyDevices(await api.discoverDevices());
    } catch (e) {
      // Console, not a toast: unattended every 10 s, toasts are for operator actions.
      console.error(e);
    } finally {
      // `finally`: a throw (even from an effect fired by the `devices` write) must not leave the flag set.
      this.discovering = false;
    }
  }

  startAutoDiscovery() {
    if (this.discoveryInterval) return;
    this.discoverNow();
    this.discoveryInterval = setInterval(() => this.discoverNow(), 10000);
  }

  stopAutoDiscovery() {
    if (this.discoveryInterval) {
      clearInterval(this.discoveryInterval);
      this.discoveryInterval = null;
    }
  }
}

export const devices = new Devices();
