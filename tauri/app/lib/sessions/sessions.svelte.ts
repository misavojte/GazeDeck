// Recorded sessions scoped to the active profile, orphans and their restore, Sessions-screen work in flight.
// Imports toasts and profiles (`core/tests/layering.rs`).

import * as api from "../api";
import { profiles } from "../profiles/profiles.svelte";
import { toasts } from "../toasts/toasts.svelte";
import type { RecordedSessionInfo, StudyProfile } from "../types";

/** Why an offline job (compute, export) waits during a session; one sentence on every such control. */
export const SESSION_LOCK_REASON = "Waits until the session stops: it would slow live tracking.";

/** Why the profile cannot change during a session; chip and Restore say the same. */
export const PROFILE_LOCK_REASON = "The profile cannot change while a session runs.";

/** Why the profile chip waits while a switch reply is pending. */
export const PROFILE_SWITCHING_REASON = "A profile switch is finishing.";

export interface OrphanGroup {
  key: string;
  name: string | null;
  profileId: string | null;
  count: number;
  /** Footer says incomplete (`complete === false`). */
  incomplete: number;
  /** No readable footer.json (`closed === false`). */
  notClosed: number;
  restorePath: string | null;
  refusal: string | null;
  sameNameHere: string | null;
}

/** The one rule for "made under that profile" (manifest profile id), shared by list, counts and orphans.
 *  Ids compare exactly, as in the Rust listing: a different letter case is an orphan whose `profile_restore_refusal` says so. */
function belongsTo(s: RecordedSessionInfo, p: StudyProfile): boolean {
  return s.profile_id === p.id;
}

class Sessions {
  recordedSessions = $state<RecordedSessionInfo[]>([]);
  /** Study export in flight (GazePlotter bundle, or gazeMapper over every recording); kept here so leaving the
   *  screen mid-export keeps both export buttons off. `done`/`total` count recordings (gazeMapper only). */
  exportRun = $state<{ job: "gazeplotter" | "gazemapper"; done: number; total: number } | null>(null);
  /** Strictly the active profile's recordings: list, count chip and batch analyses are all profile-scoped, so a
   *  recording of no profile goes to `orphanedSessions`, never under whichever profile is active. */
  get activeProfileSessions(): RecordedSessionInfo[] {
    const active = profiles.activeProfile;
    if (!active) return [];
    return this.recordedSessions.filter((s) => belongsTo(s, active));
  }

  /** Recordings no profile on disk claims (manifest names none or a deleted one). Listed apart, never counted or analysed with a study. */
  get orphanedSessions(): RecordedSessionInfo[] {
    // `activeProfile` loads separately from `profiles`: include it so a momentary disagreement never lists a recording twice.
    const known = profiles.activeProfile ? [...profiles.profiles, profiles.activeProfile] : profiles.profiles;
    return this.recordedSessions.filter((s) => !known.some((p) => belongsTo(s, p)));
  }

  /** One group per named profile (id, else name), newest first; restores from its newest restorable recording
   *  (`profile_restore_refusal` null), else `refusal` is the newest one's sentence. Unnamed recordings form one group that never restores.
   *  `sameNameHere`: a profile here of that name is another study. */
  get orphanGroups(): OrphanGroup[] {
    const groups = new Map<string, RecordedSessionInfo[]>();
    for (const s of this.orphanedSessions) {
      const key = s.profile_id ? `id:${s.profile_id}` : s.profile_name ? `name:${s.profile_name}` : "none";
      const list = groups.get(key);
      if (list) list.push(s);
      else groups.set(key, [s]);
    }
    return [...groups.entries()].map(([key, sessions]) => {
      const named = key !== "none";
      // Prefer a closed recording: one without its footer may have lost its end.
      const restorable = named
        ? (sessions.find((s) => !s.profile_restore_refusal && s.closed) ?? sessions.find((s) => !s.profile_restore_refusal))
        : undefined;
      const name = sessions[0].profile_name?.trim() || null;
      const here = name ? profiles.profiles.find((p) => p.name.trim().toLowerCase() === name.toLowerCase()) : undefined;
      return {
        key,
        name,
        profileId: sessions[0].profile_id ?? null,
        count: sessions.length,
        incomplete: sessions.filter((s) => s.complete === false).length,
        notClosed: sessions.filter((s) => !s.closed).length,
        restorePath: restorable?.path ?? null,
        refusal: restorable
          ? null
          : named
            ? (sessions[0].profile_restore_refusal ?? "This recording names no study profile, so its profile cannot be restored.")
            : "These recordings name no study profile, or cannot be read, so no profile can be restored from them.",
        sameNameHere: here?.name ?? null,
      };
    });
  }

  recordingsOf(p: StudyProfile): RecordedSessionInfo[] {
    return this.recordedSessions.filter((s) => belongsTo(s, p));
  }

  /** A refusal (folder moved or deleted outside GazeDeck) is said and the list reloaded. */
  async openFolder(path: string) {
    try {
      await api.openSessionFolder(path);
    } catch (e) {
      toasts.pushToast("error", String(e));
      await this.loadRecordedSessions();
    }
  }

  async loadRecordedSessions() {
    try {
      this.recordedSessions = await api.getRecordedSessions();
    } catch (e) {
      console.error(e);
    }
  }

  /** Rebuilds an orphan's profile and activates it. A refusal (another process may have restored it) reloads the lists.
   *  Here, not in profiles: it reloads this list between apply and announcement. */
  async restoreProfileFrom(path: string) {
    try {
      const restored = await api.restoreProfileFromRecording(path);
      await profiles.loadProfiles();
      const suffix = profiles.applyActiveProfile(restored.profile);
      await this.loadRecordedSessions();
      profiles.announceProfile("Restored profile", restored, suffix);
    } catch (e: any) {
      toasts.pushToast("error", `Restore failed: ${e}`);
      await profiles.loadProfiles();
      await this.loadRecordedSessions();
    }
  }
}

export const sessions = new Sessions();
