// Wording of the app's episode progress (`EpisodeProgress` on `device:live_state`); the app counts points, swings and hints.
import type { NodHint } from "../types";
import { surfaceInSentence } from "../profiles/surfaces";

/** A shorter pose gap neither raises the canvas's pose-loss warning nor drops its last posed frame (markers hold).
 *  Separate from the app's own grace for its 'view' hint (`episode_progress.rs`). */
export const POSE_HOLD_MS = 500;

/** Spoken text per hint; `surface` = validation surface name. */
export function hintText(hint: NodHint, surface?: string | null): string {
  switch (hint) {
    case "slower":
      return "Slower, please";
    case "bigger":
      return "A little bigger";
    case "smaller":
      return "Smaller, please";
    case "eyes":
      return "Keep your eyes on the middle point";
    case "view":
      return `Keep ${surfaceInSentence(surface)} in front of you`;
  }
}
