// Type-level check of the mock backend's typed emit. Never run: ui:check
// fails when one of these stops being a type error.
import type { MockBackend } from "./backend";

declare const b: MockBackend;

/** @public type-level check, never run */
export async function emitTypeChecks() {
  // @ts-expect-error device:warmup without timeout_s
  await b.emit("device:warmup", { device_id: 1, link: true, gaze: true, video: true });
  // @ts-expect-error level is a string
  await b.emit("device:log", { device_id: 1, level: 1, message: "m", topic: "general" });
  // @ts-expect-error misspelled key (prob for probe)
  await b.emit("device:window", { device_id: 1, gaze: [], pose: [], max_reproj_err_px: 2, max_pose_age_ms: 50, prob: null });
  // @ts-expect-error unknown event name
  await b.emit("device:nope", {});
}
