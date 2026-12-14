# GazeDeck

A live runtime substrate for gaze-based interaction with head-worn eye-trackers: per-frame AprilTag (Tag36h11) surface registration, cross-vendor ingestion (Pupil Labs Neon, Tobii Pro Glasses 3), a multi-consumer WebSocket gaze broadcast, and per-session interaction-quality telemetry (pipeline latency, in-study spatial validation, data loss) recorded as evidence-session artefacts.

The desktop app (Rust + Tauri) is the shipping implementation.

## Projection model

The shipping pipeline is a **video-pose projection chain**: each 30 Hz scene-camera frame yields a planar-PnP pose for every surface in view, and each gaze sample (200 Hz on the Neon) is projected as a 3D ray against the pose at the sample's own device time, shifted by the gaze-to-scene lag the validation nodding task measures (zero until one is measured). When accepted poses on both sides of the sample have arrived, the anchor is interpolated between them. Otherwise the earlier pose is carried forward by the image motion measured since it, within a rotation budget, or held for at most the pose-age gate (default 50 ms; pinned per session in the evidence manifest); a pose from the sample's future is used only up to 5 ms ahead. There is no IMU compensation; its absence costs ≈3.3° between frames at 100°/s head rotation. Consequences:

1. The pose is camera-relative and refreshed per frame — slowly moving surfaces (hand-held tablet) work; error under motion is bounded by the camera–surface motion within one pose-age window.
2. Rapid head or surface motion degrades to data loss (stale-pose drops), not to silently wrong coordinates.

## WebSocket gaze stream (`gazedeck-gaze/1`)

GazeDeck serves gaze on a WebSocket, by default `ws://127.0.0.1:8888`. Host and port are profile settings. Set the host to `0.0.0.0` only when the experiment program runs on another computer: it then listens on every network interface. The server is up while a profile is active, so the experiment program can connect before recording starts and stays connected between participants.

Every gaze sample goes out, including the ones GazeDeck could not place on a surface. Silence never means "no pose".

### Hello

The first frame on every connection is one JSON text frame. It is the schema of every binary frame:

```json
{"type": "hello", "protocol": "gazedeck-gaze/1",
 "header": [{"name": "device_id", "unit": "id"}, {"name": "device_ts", "unit": "s"},
            {"name": "gaze_surface", "unit": "index"},
            {"name": "eye_h_deg", "unit": "deg"}, {"name": "eye_v_deg", "unit": "deg"}],
 "record": [{"name": "x_norm", "unit": "1"}, {"name": "y_norm", "unit": "1"},
            {"name": "status", "unit": "code"},
            {"name": "m_xx", "unit": "deg2/mm2"}, {"name": "m_xy", "unit": "deg2/mm2"}, {"name": "m_yy", "unit": "deg2/mm2"}],
 "echo": [{"name": "device_id", "unit": "id"}, {"name": "device_ts", "unit": "s"},
          {"name": "recv_ms", "unit": "ms"}, {"name": "done_ms", "unit": "ms"}],
 "status": {"1": "projected", "0": "the tracker marked the sample invalid ...", "-1": "stale ...",
            "-2": "no anchor ...", "-3": "lead ...", "-4": "ray missed ..."},
 "surfaces": [{"name": "Left monitor", "width_mm": 531.4, "height_mm": 298.9},
              {"name": "Right monitor", "width_mm": 531.4, "height_mm": 298.9}],
 "validation_surface": 1,
 "notes": "..."}
```

Take every field's position from `header` and `record` by name. Never hard-code an offset: new fields are appended to either list, and a program that reads by name keeps working. The protocol string changes only when an existing field changes meaning or position.

`surfaces` lists the active profile's surfaces in record order. A surface is its position in this list; its name is the handle that stays the same across profiles, so look your surface up by name once per hello. If the name is not there, the active profile does not have your surface: ignore the frames rather than read record 0. `validation_surface` is the index of the surface the validation targets are on.

When the operator activates another profile on the same host and port, every open connection receives the new hello, in order with the frames: frames already queued arrive first, then the hello, then frames in the new layout. Keep the latest one. A hello is sent again only when its text changes. A profile on another host or port closes every connection instead; reconnect to its address.

### Frame

Every other frame is binary: one per gaze sample per eye tracker, all little-endian float64. First the header fields, then one record per surface, in the order of `surfaces`. A frame is `8 * (len(header) + len(record) * len(surfaces))` bytes: today 88 bytes with one surface, 184 with three. Ignore a frame of any other length.

Header, once per sample:

| Field | Meaning |
| :---- | :------ |
| `device_id` | Numeric id of the eye tracker the sample came from. |
| `device_ts` | The gaze sample's own timestamp, Unix seconds on that eye tracker's clock. Each tracker has its own clock, so do not compare the timestamps of two trackers live; exported `gaze.csv` `host_s` puts every tracker on one host time base, left empty near a step of the tracker's clock probe (see the study bundle below). |
| `gaze_surface` | Index of the surface the gaze is on; `-1` when it is on none. `-1` while every record has status `1` means the participant looks beside every surface. |
| `eye_h_deg`, `eye_v_deg` | Where the eye points relative to the scene camera's optical axis, degrees, right and up positive. NaN when the sample is invalid. It moves when the eye moves in the head, so a "fixate the target and turn the head" gesture shows here while `x_norm` stays put. |

Record, once per surface:

| Field | Meaning |
| :---- | :------ |
| `x_norm`, `y_norm` | The gaze relative to this surface: `(0, 0)` top left, `(1, 1)` bottom right. Values outside `[0, 1]` are off this surface, on its plane, and are not clamped. Millimetres are `x_norm * width_mm` and `y_norm * height_mm`. NaN unless `status` is `1`. |
| `status` | `1` projected. `0` the tracker marked the sample invalid. `-1` stale: no pose of this surface recent enough, or the head swept too far since it. `-2` no pose of this surface yet. `-3` the only pose was too far ahead of the sample. `-4` the gaze ray missed the plane. Read `status` first. The hello's `status` object is the definition; codes `≤ 0` may be added. |
| `m_xx`, `m_xy`, `m_yy` | The local metric at the gaze point, degrees² per mm². A step of `(dx, dy)` mm on the surface is `sqrt(m_xx*dx² + 2*m_xy*dx*dy + m_yy*dy²)` degrees of visual angle. It works on tilted and rotated surfaces, where millimetres per degree differ by direction: use it for velocities in °/s, dwell zones of constant visual angle, and targets of equal angular size. Measured from the scene camera, not the eye, and valid within a few degrees of the gaze point. NaN unless `status` is `1`. |

Every record is filled on every frame, so a program tied to one surface knows where the gaze is relative to it even while the participant looks at another surface.

What status `0` means depends on the tracker:

- **Pupil Labs Neon**: the headset's wear detection, that is, whether the glasses are on a face. A blink does not clear it, so samples during a blink are valid and their position can jump.
- **Tobii Pro Glasses 3**: whether the sample has a gaze point (`gaze2d`). A blink usually reads `0`.

During a blink the gaze point can jump. In your experiment program, require gaze to stay on a target for longer than a blink before acting on it, e.g. 600 ms.

To consume this in Python (with the `websockets` package):

```python
import json, struct
from websockets.sync.client import connect

MY_SURFACE = "Left monitor"
layout = None
with connect("ws://127.0.0.1:8888") as ws:
    for message in ws:
        if isinstance(message, str):                  # the hello, sent again when it changes
            hello = json.loads(message)
            if hello.get("type") != "hello":
                continue
            header = [f["name"] for f in hello["header"]]
            record = [f["name"] for f in hello["record"]]
            names = [s["name"] for s in hello["surfaces"]]
            if MY_SURFACE not in names:
                layout = None                          # not in this profile
                continue
            i = names.index(MY_SURFACE)
            H, S = len(header), len(record)
            layout = dict(n=H + S * len(names), surface=hello["surfaces"][i],
                          x=H + S * i + record.index("x_norm"),
                          y=H + S * i + record.index("y_norm"),
                          status=H + S * i + record.index("status"))
            continue
        if layout is None or len(message) != 8 * layout["n"]:
            continue                                   # not described by the hello
        f = struct.unpack(f"<{layout['n']}d", message)
        if f[layout["status"]] != 1.0:
            continue                                   # x and y are NaN here
        s = layout["surface"]
        x_mm, y_mm = f[layout["x"]] * s["width_mm"], f[layout["y"]] * s["height_mm"]
```

Optional: after using a frame, send back 32 bytes, four float64 `[device_id, device_ts, recv_ms, done_ms]`, with `device_ts` copied unchanged from the frame and the two times read from your own clock in milliseconds (NaN for a time you did not take). GazeDeck records the delivery latency in the session. Any JSON text frame of up to 4 KiB you send is stored in the session as a note; a longer one is counted as malformed and not stored.

Notes are exported as `notes.csv` (gazeMapper export: one per device folder; GazePlotter study bundle: one joined file with two more columns, below), columns `participant,time_s,clock,wall_ts,peer,raw`: `time_s` is the note's arrival at GazeDeck on the device clock (the same seconds as `gaze.csv` `time_s`, so it includes your program's send delay), `clock` names what placed it (`two_way_probe`, or `gaze_arrival`, which lands up to a few frames early), and `raw` is your JSON as sent; for frame-exact onsets put the frame's `device_ts` inside the note. Notes are not tied to a device: each device's `notes.csv` lists all of them on that device's clock, so put a device id in the note to tell wearers apart. The `peer` column is `ip:port` of the sender; the port changes when your program reconnects, so tell programs apart by ip or by a field inside the note.
For the gazeMapper files, which count ms from t0, convert with ms = (time_s - t0) * 1000, t0 in `gazedeck_export.json` (`t0_device_s`).

The GazePlotter study bundle (`gazedeck export ... --gazeplotter`) is one folder of five files: `fixations.csv`, `fixation_samples.csv`, `notes.csv`, `gaze.csv` and `gazeplotter.json`; it holds no `gazedeck_export.json`, so `t0_device_s` does not apply to it. Its `fixations.csv` `timestamp` counts ms from the first gaze row of that device in that recording (`participants[].time_origin_device_ts` in `gazeplotter.json`), and its last column `recording` names the recording folder (as `recordings[].folder`). Bundle `notes.csv` adds the two columns `recording,timestamp` (so `timestamp` is its last), where `timestamp` is the note in the same ms as `fixations.csv` (negative before the first gaze row, empty when `time_s` is or when that device recorded no gaze rows). A note falls in a fixation row when participant and recording are equal and `timestamp <= note timestamp < timestamp + duration`. Rows tile as printed: both `timestamp` columns are the row start or note time rounded once to one decimal (Rust `{:.1}`), and `duration` is the row's rounded end minus its rounded start, so a row's `timestamp + duration` is exactly the next row's `timestamp` and a note inside the family's time span (not before its first row or after its last row's end) falls in exactly one row of it. Add in tenths, or use `round(timestamp + duration, 1)`, or test `note < next row's timestamp`: a plain float sum such as `10.1 + 10.0` can land just above or below `20.1` and count a boundary note twice or not at all. No lookup in `gazeplotter.json` is needed. Join within one stimulus family: `Session` and `Session (<surface>)` for the task; `Validation n` rows repeat the same samples, so a join across families counts a note twice. `gazeplotter.json` `warnings` lists what the folder's reader must know (notes files cut short or unreadable, recordings sharing a participant or a folder name). A study leaves recordings out of its exports by `session_id` (Analyse rows unticked; the `profiles` line lists them per profile as `excluded`), in any recording format: the bundle refuses, before writing anything, when a given folder is one of them, naming each such folder as given beside its participant, so a script drops those folders and runs again; `--include-excluded` exports them anyway. `gazeplotter.json` `excluded` lists the study's exclusions as `{folder, participants, in_bundle}`: those found beside the sent folders (`in_bundle` false) and, with `--include-excluded`, the sent ones (`in_bundle` true when the bundle holds their rows, false when left out); one `warnings` sentence names the in-bundle ones: drop their rows by `recording` in `fixations.csv`, `fixation_samples.csv`, `notes.csv` and `gaze.csv` (bundle `fixation_samples.csv` ends with `recording`, as `fixations.csv`). `gazedeck export --gazeplotter --profile <id|name>` sends exactly the study's recordings in the sessions folder minus its exclusions, so it never hits this refusal. Two folders holding one recording (one `session_id`) are refused too, both named, whatever their formats: move one folder out of the sessions folder. A recording in another format is not judged: its `quality` in the `recordings` line is `null`, its refusal in `analysis_refusal` and its damage (not closed, incomplete device) in `problems`.

Bundle `gaze.csv` holds every gaze sample of every included recording, for R or Python without a gazeMapper export (it needs no scene video): the per-recording `gaze.csv` columns (with `participant` as in `fixations.csv`), then `recording` (folder), `stimulus` and `segment`. Its rows are as delivered live (`anchor`, `refusal`, surface as live ranked them); `fixations.csv` comes from the offline analysis, which may re-anchor a sample onto another surface. `time_s` is the same text as `fixation_samples.csv` `device_ts`, so the two join exactly on participant, recording and that column. `stimulus` is `Validation n` (` (rejected)` as in `fixations.csv`) for a sample inside that episode's sample span on its own device, else `Session`, one name per sample: so `Session` here excludes validation samples, while `fixations.csv` `Session` spans the whole recording including them; take all rows of a recording to match it. `fixations.csv` adds ` (<surface>)` to `stimulus` when a study has more than one surface; `gaze.csv` does not (surface is its own column), so join on `time_s`, or on `stimulus` plus `surface`. `segment` names the operator segments (`segment start <kind>` ... `segment end <kind>`) holding the sample on its own device's clock, `|` between overlapping ones in start order (a kind nested inside itself appears once; a kind containing `|` reads ambiguously), empty outside every segment; a segment never ended holds that device's samples through its last one. Each journal stamp is placed on the device clock once, so back-to-back segments (`segment end picture_1`, `segment start picture_2` at one instant) share their boundary: every sample there carries exactly one of the two. Near a device clock step a segment's edges may move by up to ~75 ms, and a segment shorter than that can label no samples. `fixations.csv` segments (report `operator_segments`) use wall time and, for a segment never ended, the first device's last sample; `gaze.csv` `segment` is per device. A recording whose gaze file no longer opens, or holds fewer rows than its analysis read (a copy cut short), is left out of all five files with the reason, naming the device and its folder.

Both `gaze.csv` files (bundle and gazeMapper export) write numbers with fixed decimals (mm and degrees 3, `x_norm`/`y_norm` 6, `m_xx`/`m_xy`/`m_yy` 8) and end the per-recording columns with `host_s`: the sample's `time_s` on the host wall clock, Unix seconds with 6 decimals, placed through that device's two-way clock probe. Compare `host_s` across trackers, never `time_s`; a fixation's start in host time: join `fixation_samples.csv` `device_ts` to `gaze.csv` `time_s` and take `host_s`; with the probe the error is at most half the probe round trip per device (about 2 to 3 ms on Neon). `gazeplotter.json` `participants[].host_clock` says what placed it: `two_way_probe`; `gaze_arrival` (no usable probe): `host_s` then runs late by that device's delivery delay, tens of ms (measured p50 19 to 75 ms) and drifting, so a cross-tracker comparison needs `two_way_probe` on both (GazeDeck warns on the device during the session when its clock probe fails twice in a row, and a multi-tracker recording reads `check` for a device with no probe reading); `two_way_probe_partial`: the probe, but `host_s` is empty up to about 20 s either side of a probe clock step over 3 ms (arrival would place those samples late by that delay), so a join on `host_s` drops those rows (R reads them as `NA`); `participants[].host_s_empty_rows` counts them out of `gaze_rows`, so compare it across conditions before a join. Every non-empty `host_s` is placed through the probe and never steps back. Past the probe's last reading the offset is held flat, so clock drift goes uncorrected there (about 11 to 22 ms over 40 min). The gazeMapper export's `gazedeck_export.json` counts them too (`clock.host_s_empty_rows`); both exports warn of a stepping or long-silent probe, and of a probe that starts more than 10 s after the gaze begins or stops more than 10 s before it ends. The bundle also carries that coverage per wearer: `participants[].probe_starts_late_s` and `probe_stops_early_s` (seconds, null within 10 s), meaningful only when `host_clock` starts `two_way_probe`; `clock_probe_error` says why a probe placed nothing (file unreadable, or contradicted by the gaze timestamps), null otherwise.

When a GazeDeck update changes the fixation rules, the next analysis keeps each recording's earlier `fixations.csv`, `fixation_samples.csv` and `fixations.report.json` beside the new ones as `fixations.rev<N>.csv`, `fixation_samples.rev<N>.csv` and `fixations.rev<N>.report.json` (N = the earlier rules revision); Analyse says how many recordings this happened to. A script reading the session folder should open `fixations.csv` by its exact name, never a `fixations*` pattern, which would also pick up the kept files; to keep a finished analysis, point it at `fixations.rev<N>.csv`.

## Evidence sessions

Recording a session produces `sessions/{ts}_{label}_{uuid}/` with `manifest.json` (format version in `schema_version`; GazeDeck reads only recordings in its current format: devices, surfaces, validation targets, host machine spec, pipeline parameters), per-device `gazes.jsonl.zst` / `poses.jsonl.zst` / raw H.264 video, `journal.jsonl.zst` (validation episodes + operator segment markers), per-episode validation artefacts under `validation/`, and `footer.json` with per-device Q1 latency percentiles (p50/p95/p99) and Q3 data-loss counters (tracker-invalid, registration-failed, pipeline-dropped).

### Scene video

`video.h264` is the device's own bitstream, recorded byte-for-byte and never transcoded: the source is already lossy, and a second encode would put GazeDeck's encoder between you and the frames the accuracy numbers rest on. A raw Annex B stream carries no presentation time, so the per-frame timing lives beside it in `video_index.jsonl.zst`: one row per access unit giving its byte range, device-clock timestamp, keyframe flag, and whether the recording spliced there.

To get a file that plays anywhere, run `gazedeck export <session-dir>` (or **Export for gazeMapper** in the Sessions view). It takes the session folder, not a device folder, and writes `worldCamera.mp4` per device: the recorded bytes in an MP4, no re-encode, with each frame's exact device timestamp (also listed in `frameTimestamps.tsv`). Time 0 of the MP4 is the first keyframe, at device time `t0_device_s` in `gazedeck_export.json`. To overlay `gazes.jsonl.zst` on the video, subtract `t0_device_s` from each gaze `device_ts`; the first index row and the `start_time` in `recording_info.json` are not that anchor. The export reads only the byte ranges the index lists, so any bytes a failed write left in `video.h264` are skipped. After a gap from network or recording loss, the frames up to the next keyframe cannot be decoded: they are left out, and the export warnings say how many.

Export reads only recordings made in the current format; export each session before updating GazeDeck, or keep the build a study was recorded with. For a whole study, pass its profile instead of folders: `gazedeck export --profile "<study>"` exports every recording of that profile in the sessions folder this build reads, minus the ones the study excludes (`--include-excluded` adds them); `gazedeck export --gazeplotter --profile "<study>"` makes its bundle, and `gazedeck analyse --profile "<study>"` re-runs the analyses after an update (excluded ones too). The same command works in PowerShell, cmd and bash: no shell glob needed. A device whose video has B-frames is refused ("the scene video has B-frames ... the export cannot write them"); none are seen on the Neon, and the Tobii Glasses 3 is untested. For such a device, `ffmpeg -r <fps> -i devices/<id>/video.h264 -c copy out.mp4` gives a playable file, where `<fps>` is the frame count divided by the time span in `video_index`. Without `-r`, ffmpeg stamps 25 fps and the video runs slow against Neon's ~30 Hz. The timing stays a constant-rate guess, so do not overlay gaze on that file.

For gazeMapper, the same export writes each device as a glassesTools Generic recording: that MP4 with the exact per-frame timestamps, gaze, the camera calibration, one plane per surface and the validation episodes as coding. Register the tracker name it gives in gazeMapper before importing.

## Layout

Three crates in this workspace:

- `core/` (`gazedeck-core`): the pipeline. Device drivers, RTSP, decode, vision, projection, recording, egress.
- `app/` (`gazedeck-app`, plus the `gazedeck` CLI binary): the application layer. Holds every session decision: discover, activate, record, validate, re-analyse.
- `tauri/`: Tauri 2 backend (`src/`) and SvelteKit frontend (`app/`).

`gazedeck-gui` (this app) and `gazedeck` (the CLI) are both clients of `gazedeck-app`. Neither is privileged; the application logic lives in one place.

## Build

Cargo commands run from the repo root. npm commands run from `tauri/`.

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo build -p gazedeck-app --bin gazedeck

cd tauri
npm install
npm run tauri dev      # development
npm run bundle         # release installer, GUI + CLI
```

## Requirements

For building from source; the installer needs none of these.

- Rust toolchain (rustup).
- Node.js 18 or later, for the `tauri/` frontend.
- On Windows: the MSVC compiler, linker and Windows SDK, which Rust needs to link and to compile the bundled C (libapriltag, openh264). Build Tools alone are enough, no Visual Studio IDE; open a new terminal after installing:
  ```
  winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64 --add Microsoft.VisualStudio.Component.Windows11SDK.22621"
  winget install NASM.NASM
  ```
- An x86 build needs `nasm` for openh264's SIMD paths, or set `OPENH264_NO_ASM=1` to skip it.
- Scene video decode uses libavcodec when it is present (`GAZEDECK_FFMPEG_DIR`, or a copy placed beside the executable). Build it with `bash tools/ffmpeg-min/build.sh`. Without it, decode falls back to openh264.

## CLI

The installer puts `gazedeck` beside the GUI (Windows: `%LOCALAPPDATA%\GazeDeck\gazedeck.exe`). Call it by full path or add that folder to `PATH`. It is the same build as the GUI, so both read each other's recordings and share analysis results. A self-built `cargo build -p gazedeck-app --bin gazedeck` is for development: it has no libavcodec beside it unless copied there. Close a running `gazedeck` before updating.

```bash
gazedeck devices
gazedeck profiles
gazedeck analyse <session-dir>... | --profile <id|name>
gazedeck export <session-dir>... | --profile <id|name> [--out <dir>] [--include-excluded]   # glassesTools Generic recordings for gazeMapper
gazedeck export <session-dir>... | --profile <id|name> --gazeplotter [--study <name>] [--include-excluded]   # one GazePlotter study bundle
gazedeck recordings                               # the recordings in the sessions folder
gazedeck record --profile "Wall study" --label pilot --duration 600
```

stdout is one JSON object per line; stderr carries diagnostics. `gazedeck help` prints every command and option.

The first line of every command is the `version` line. Its `protocol` and `protocol_minor` are JSON integers. `protocol` changes only when an existing field, value or line is renamed, removed, retyped or changes meaning; new fields, values and line kinds arrive under the same `protocol`, and `protocol_minor` counts them (informational). Pin `protocol`, read fields by name, and ignore unknown fields, values and line kinds.

The `profiles` line names the folder whose free disk it measured in `free_disk_measured_dir`. It differs from `sessions_dir` when the sessions folder does not exist yet: the nearest existing parent was measured, so compare the two before trusting `free_disk_bytes` for a drive that may not be connected. A failed read leaves `free_disk_bytes` null and `free_disk_error` names the folder it was for.

`gazedeck record` reads control lines on stdin: `segment start <kind>`, `segment end <kind>`, `mark` (journals one operator mark), `validation start <device>`, `validation nod <episode>` (the nodding step starts: accuracy is scored before it, the lag after it; unmarked episodes split 2 s per target after the start), `validation progress <episode>` (the nodding step's lag so far; complete once `measured` is true), `validation complete <episode>`, `validation cancel <episode> <reason>`, `status`, `stop`.

`gazedeck record --device neon@IP[:port]` (or `g3@IP[:port]`; ports 8080 and 80 by default; the device's web address `http://IP:port/` works too, as in the GUI's Address field) connects a tracker the network does not announce. The address is remembered in `settings.json`, so both the CLI and the GUI try it at every launch without retyping. An address no listed tracker holds shows on the GUI's setup screen as its own row (`not answering`, or why it was refused) once a try failed; Remove on that row, Remove on the tracker's tile, or `gazedeck forget neon@IP[:port]` forgets it.

## Trackers

Pupil Labs Neon and Tobii Pro Glasses 3. Adding a tracker means vendor facts plus two parsers under `core/src/trackers/`.

## Methods and references

- Fixation classification for validation: I2MC, ported from Hessels, Niehorster, Kemner & Hooge (2017), *Behavior Research Methods* 49(5): 1802–1823, in the plane-space parameterisation of glassesTools. `tools/i2mc_reference.py` runs I2MC_Python 2.2.8 stage by stage; `core/src/validation/i2mc_reference_tests.rs` holds the port to its outputs.
- Validation design and angular thresholds (1.91°, 4.76°): glassesValidator, Niehorster et al. (2023), *Behavior Research Methods* 56: 1476.
- Gaze–scene lag from a nodding task, and the export format: gazeMapper and glassesTools (Niehorster et al. 2025).
- Gaze–scene offset of the Tobii Pro Glasses 3: Hessels et al. (2025), *Cognition* 263: 106174.
- Motion-blur pose refinement: Park, Lepetit & Woo (ISMAR 2009).
