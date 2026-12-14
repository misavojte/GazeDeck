// Every series the charts draw: one name, ink and hint each. Bars, lines and legends read from here, so a legend
// cannot drift from what is painted, and the live strip and the delivery modal cannot drift from each other.
// Inks live in `tone.ts` (stage vs status sets).

import { CHART_STAGE, CHART_STATUS } from "$lib/tone";

export interface Series {
  label: string;
  ink: string;
  /** Legend tooltip: for a stage, where it starts and ends. */
  hint?: string;
  /** Drawn as a line (thin legend swatch) or a band. */
  kind: "band" | "line";
  /** Opacity it is drawn at; its legend swatch uses the same. */
  opacity?: number;
}

const band = (label: string, ink: string, hint?: string): Series => ({ label, ink, hint, kind: "band" });
/** A stage always says where it starts and ends. */
const stage = (label: string, ink: string, hint: string) => ({ label, ink, hint, kind: "band" as const });
const line = (label: string, ink: string, opacity?: number, hint?: string): Series => ({ label, ink, hint, kind: "line", opacity });

export const SEGMENTS = {
  transit: stage("transit", CHART_STAGE.transit, "capture → host arrival: glasses, phone and network"),
  gazeB: stage("B in GazeDeck", CHART_STAGE.gazeB, "gaze sample ingress → surface-coordinate emission, inside GazeDeck"),
  queue: stage("queue", CHART_STAGE.queue, "pump queue, batch drain, depacketise"),
  decode: stage("decode", CHART_STAGE.decode, "inside the H.264 decoder call"),
  mailbox: stage("mailbox", CHART_STAGE.mailbox, "latest-wins publication → the detection worker's pick-up"),
  detect: stage("detect", CHART_STAGE.detect, "AprilTag detection and pose solve"),
  handoff: stage("handoff", CHART_STAGE.handoff, "registration returned → received by the live flow"),
} as const satisfies Record<string, Series>;

export type SegmentId = keyof typeof SEGMENTS;

export const GAZE_PATH: readonly SegmentId[] = ["transit", "gazeB"];
/** The pose path, in frame order. Stages after transit are on the host; their means sum to the host total. */
export const POSE_PATH: readonly SegmentId[] = ["transit", "queue", "decode", "mailbox", "detect", "handoff"];

/** Fate of each gaze sample, in stack order. */
export const GAZE_OUTCOMES = {
  projected: band("projected", CHART_STATUS.ok),
  noEstimate: band("no estimate", CHART_STATUS.noEstimate),
  noPose: band("no pose", CHART_STATUS.noPose),
  stale: band("stale", CHART_STATUS.warn),
  lead: band("lead", CHART_STATUS.lead),
} as const satisfies Record<string, Series>;

/** Fate of each scene frame, in stack order. */
export const POSE_OUTCOMES = {
  tags: band("tags", CHART_STATUS.ok),
  oneTag: band("one tag", CHART_STATUS.oneTag),
  forwardBlur: band("forward blur", CHART_STATUS.warn),
  superseded: band("superseded", CHART_STATUS.superseded),
  noPose: band("no pose", CHART_STATUS.noPose),
  residual: band("residual", CHART_STATUS.residual),
  fewTags: band("few tags", CHART_STATUS.fewTags),
  outOfOrder: band("out of order", CHART_STATUS.outOfOrder),
  skipped: band("skipped", CHART_STATUS.skipped),
} as const satisfies Record<string, Series>;

export const RESIDUAL_GATE = line("residual gate", CHART_STATUS.gate, 0.7);
export const MAX_RESIDUAL = line("max residual px", CHART_STAGE.maxResidual);
export const FRESHNESS_GATE = line("freshness gate", CHART_STATUS.gate, 0.7);
export const FRAME_BUDGET = line("frame interval", CHART_STAGE.frameBudget, 0.5, "the camera's frame interval: detection slower than this falls behind");
export const HOST_TOTAL_MAX = line("host total max", CHART_STAGE.hostTotalMax, 0.5, "slowest frame of the second, arrival → live flow, inside GazeDeck");
/** A skipped frame has no latency: its whole column is shaded instead. */
export const SKIPPED_COLUMN = { ...band("skipped", CHART_STATUS.skipped, "a frame skipped this second: no pose, so no latency"), opacity: 0.5 } as const;
/** Headline field and chart legend say the same. */
export const POSE_AGE_HINT = "How old the surface pose was when a gaze sample was projected with it. Mean of the last complete second";
export const POSE_AGE = line("pose age at use", CHART_STAGE.poseAge, undefined, POSE_AGE_HINT);
