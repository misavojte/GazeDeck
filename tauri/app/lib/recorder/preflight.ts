import type { CalibrationMiss, StartLevel, StartReadiness } from "../types";
import type { Tone } from "../tone";

/** `block` disables Start; `warn` never blocks. A tile's colour is its level. */
export type PreflightLevel = StartLevel;

export function levelTone(level: PreflightLevel): Tone {
  return level === "block" ? "bad" : level;
}

export interface PreflightCheck {
  key: "tags" | "trackers" | "name" | "format" | "disk" | "consumer" | "validation" | `calibration-${string}` | `battery-${string}`;
  level: PreflightLevel;
  text: string;
  /** Visible line under the text: what to do. */
  remedy?: string;
  /** The check's lower-case phrase in the line under Start (`attentionLine`); else its text. */
  reason?: string;
  /** Why, shown on demand (Details): an OS error, a calibration reason, a retake's reason. Never in the tile line (its length must not set the layout). */
  detail?: string;
}

const READ_AT_START = "Start reads the calibration again. Until then surface coordinates carry the datasheet's error.";

/** The visible remedy and the on-demand reason for one tracker on datasheet values, by miss. */
function datasheetHelp(miss: CalibrationMiss | null): { remedy: string; detail?: string } {
  if (miss === null) return { remedy: READ_AT_START, detail: "The camera calibration was not read from this unit." };
  if (miss === "nothing_to_read") {
    return { remedy: "Its card holds no recording. Make one short recording on the glasses; Start then reads the calibration again." };
  }
  if (miss.other_head_unit !== undefined) {
    const { recorded, attached } = miss.other_head_unit;
    return {
      remedy: "Make one short recording with these glasses; Start then reads the calibration again.",
      detail: `The newest recording on the card was made with head unit ${recorded}; these glasses carry head unit ${attached}.`,
    };
  }
  if (miss.not_read !== undefined) return { remedy: READ_AT_START, detail: `Not read: ${miss.not_read}.` };
  const unknown: never = miss;
  return unknown;
}

/** Free bytes as the disk tile and the Stop line word them. */
export function freeDiskText(bytes: number): string {
  const gb = bytes / 1024 ** 3;
  return gb >= 1 ? `${gb.toFixed(1)} GB free` : `${(bytes / 1024 ** 2).toFixed(0)} MB free`;
}

/** The one list Start, its Enter shortcut, the tiles and the line under Start read: the app's checks (`check_start`) worded, in app order (blocks, warns, passes; the app sorts, never this). `null` (no reply yet): none. */
export function preflightChecks(readiness: StartReadiness | null): PreflightCheck[] {
  if (readiness === null) return [];
  const s = (n: number) => (n === 1 ? "" : "s");
  // The app emits not_recording iff the profile saves nothing, in the same reply as the consumer fact.
  const records = !readiness.checks.some((c) => c.fact.code === "not_recording");
  const seen = new Set<string>();
  // Two trackers may share a label: each tile keeps its own key.
  const uniqueKey = (base: `calibration-${string}` | `battery-${string}`): PreflightCheck["key"] => {
    let key: PreflightCheck["key"] = base;
    for (let n = 2; seen.has(key); n++) key = `${base}-${n}`;
    seen.add(key);
    return key;
  };
  return readiness.checks.flatMap(({ level, fact }) => tile(level, fact));

  function tile(level: PreflightLevel, f: StartReadiness["checks"][number]["fact"]): PreflightCheck | [] {
    switch (f.code) {
      case "no_profile_tags":
        return { key: "tags", level, text: "No tags in layout", reason: "add tags to this profile (Change)" };
      case "tags":
        return { key: "tags", level, text: `${f.count} tag${s(f.count)} configured` };
      case "no_tracker":
        return { key: "trackers", level, text: "Connect eye tracker", reason: "connect an eye tracker" };
      case "unreachable": {
        const names = f.labels.join(", ");
        const one = f.labels.length === 1;
        return {
          key: "trackers",
          level,
          text: `${names} unreachable`,
          remedy: one ? "Reconnect it or remove it." : "Reconnect them or remove them.",
          // Twin of Rust `StartFact::Unreachable` Display (start_check.rs): the CLI prints that sentence.
          reason: `reconnect ${names} or remove ${one ? "it" : "them"} from the list`,
        };
      }
      case "trackers":
        return { key: "trackers", level, text: `${f.count} tracker${s(f.count)} reachable` };
      case "datasheet":
        return { key: uniqueKey(`calibration-${f.label}`), level, text: `${f.label}: datasheet camera calibration`, reason: `${f.label} uses datasheet camera calibration`, ...datasheetHelp(f.miss) };
      case "battery": {
        const soon = f.band === "critical" ? " It may run out within minutes." : "";
        return {
          key: uniqueKey(`battery-${f.label}`),
          level,
          text: `${f.label}: battery ${f.level_pct} %`,
          reason: `${f.label} battery at ${f.level_pct} %`,
          remedy: `Charge or swap it before the participant.${soon}`,
        };
      }
      case "not_recording":
        // Not a tile: the start screen replaces the session name with its own notice (`+page.svelte`, `not-recording-start`).
        // Its presence still words the no_consumer remedy (`records` above).
        // Its info tone is presentation: the mode was chosen, the app's warn only says "not ok".
        return [];
      case "validation_off":
        return {
          key: "validation",
          level,
          text: "Validation off in this profile",
          remedy: "Accuracy is not checked and the gaze-to-video timing is not corrected. The recording says validation was off on purpose.",
        };
      case "no_name":
        return { key: "name", level, text: "Enter session name", reason: "enter a session name" };
      case "name_set":
        return { key: "name", level, text: "Session name set" };
      case "name_taken":
        return {
          key: "name",
          level,
          text: `${f.label} already recorded`,
          remedy: f.retake ? `Use ${f.retake} for a retake.` : "Give a retake its own ID.",
          detail: `This profile already has a recording named ${f.label}. Recording again keeps both, and their exports name the same participant, which GazePlotter pools as one person.`,
        };
      case "other_format": {
        const many = f.count !== 1;
        return {
          key: "format",
          level,
          text: "Other format",
          reason: `${f.count} earlier recording${many ? "s" : ""} in another format`,
          remedy: `Export with the GazeDeck version ${many ? "each one's row" : "its row"} in Analyse names.`,
          detail: `${f.count} earlier recording${many ? "s" : ""} of this profile ${many ? "are" : "is"} format ${f.formats.join(" and ")}, which this build cannot analyse or export. An exported recording stops counting here: export into the recording's own folder, without --out.`,
        };
      }
      case "disk_unknown":
        return {
          key: "disk",
          level,
          text: "Disk space unknown",
          reason: "free disk space unknown",
          remedy: "Could not read free space on the recordings drive. Check it has room.",
        };
      case "disk_folder_missing":
        return {
          key: "disk",
          level,
          text: "Recordings folder not found",
          reason: "recordings folder not found",
          remedy: "Start creates it. If the log folder is on a removable or network drive, connect it first.",
          // A path is unbounded: never on the tile line.
          detail: `Free space was read on ${f.measured_dir}.`,
        };
      case "disk": {
        const free = freeDiskText(f.free_bytes);
        if (f.band === "normal") return { key: "disk", level, text: free };
        if (f.band === "low") return { key: "disk", level, text: `Disk: ${free}`, reason: `disk has ${free}`, remedy: "Little free space on the recordings drive." };
        return { key: "disk", level, text: `Disk: only ${free}`, reason: `disk has only ${free}`, remedy: "A long recording may run out. Free some space first." };
      }
      case "port_unavailable":
        return {
          key: "consumer",
          level,
          // The OS message (unbounded, localised) goes to `detail`. A non-local host is named: the address is the likely cause.
          text: `${localHost(f.host) ? "Port " + f.port : `${f.host}:${f.port}`} unavailable`,
          detail: f.error ?? undefined,
          remedy: "Close the program using it.",
          reason: `free ws://${f.host}:${f.port} or choose the profile again`,
        };
      case "no_consumer":
        return {
          key: "consumer",
          level,
          text: `No consumer on ws://${f.host}:${f.port}`,
          reason: `no consumer on ws://${f.host}:${f.port}`,
          remedy: records
            ? "Point the stimulus program at this address. Recording works without one."
            : "Point the stimulus program at this address. Nothing receives or saves gaze until a program connects.",
        };
      case "consumers":
        // No-break space: a wrap never leaves '·' alone at a line end.
        return { key: "consumer", level, text: `${f.count} consumer${s(f.count)} connected${f.echoing > 0 ? " ·\u00a0echoing" : ""}` };
      default: {
        const unknown: never = f;
        return unknown;
      }
    }
  }
}

/** Passed checks folded into one quiet line, app order. Trackers and session name dropped: the device list and the filled field already say so. */
export function passLine(checks: PreflightCheck[]): PreflightCheck[] {
  return checks.filter((c) => c.level === "ok" && c.key !== "trackers" && c.key !== "name");
}

/** Loopback or unspecified: the bind address is this machine. */
function localHost(host: string): boolean {
  const h = host.replace(/^\[|\]$/g, "").toLowerCase();
  return h === "localhost" || h === "::1" || h === "::" || h === "0.0.0.0" || h.startsWith("127.");
}

/** Id of a check's detail paragraph. An IDREF list splits on whitespace and keys carry tracker labels: every char outside `[A-Za-z0-9-]` (`_` too) is written `_<hex>_`, so distinct keys stay distinct. */
export function detailId(key: string): string {
  return `preflight-detail-${key.replace(/[^A-Za-z0-9-]/gu, (ch) => `_${ch.codePointAt(0)?.toString(16)}_`)}`;
}

/** Line under Start: every block (Start disabled), else every warn; null when neither. In app order, as the tiles. */
export function attentionLine(checks: PreflightCheck[]): { level: "block" | "warn"; text: string } | null {
  const phrases = (cs: PreflightCheck[]) => cs.map((c) => c.reason ?? c.text).join("; ");
  const blocks = checks.filter((c) => c.level === "block");
  if (blocks.length > 0) return { level: "block", text: `Cannot start: ${phrases(blocks)}` };
  // Validation off is the study's choice, warned every session: amber for it here would teach operators to skip
  // this line. Its tile names it.
  const warns = checks.filter((c) => c.level === "warn" && c.key !== "validation");
  if (warns.length === 0) return null;
  return { level: "warn", text: `Check before starting: ${phrases(warns)}` };
}
