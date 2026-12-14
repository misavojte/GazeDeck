//! `gazedeck-core`: the hardware-agnostic gaze projection engine.
//!
//! Subsystems in data-flow order. Layout ratchet:
//! `tests/code_layout.rs`, `tests/hot_path.rs`.
//!
//! # Glossary: one word, one meaning, crate-wide
//!
//! Each entry says what the word means and what it does not. Names with another
//! dominant meaning are renamed or listed with the rival denied.
//!
//! - **tracker**: a model of eye-tracking hardware (Neon, G3). Not an object or issue tracker.
//! - **device**: one connected tracker instance. Not the model (**tracker**), not a compute device.
//! - **surface**: the physical plane carrying AprilTags that gaze is projected onto. Never a render
//!   surface.
//! - **on / inside a surface**: a sample or fixation is *on* the surface the rank
//!   assigned it to (`projection::SurfaceRank`), however far it misses; *inside*
//!   when within `[0, width] x [0, height]` mm, no margin (`SurfaceSize::contains`;
//!   a fixation by the majority of its samples). Not the same test.
//!   *Off-surface*: the gaze ray meets the surface's plane but the point is not
//!   inside, 0-1 coordinates beyond `[0, 1]`, never clamped. The negation of
//!   *inside*, not of *on*: an off-surface sample is still on its ranked surface.
//!   Never `OffPlane` (ray misses the plane: no point, not off-surface), never a
//!   sample without a usable pose (registration failed: no surface point at all).
//! - **registration**: finding the surface's pose in a scene frame (computer vision). Never user
//!   registration.
//! - **projection / projected**: intersecting the gaze ray with the registered
//!   plane; a projected sample got a surface point. Not sensor fusion: no IMU here.
//! - **activation**: the app's decision to connect a discovered device and stream it
//!   (`gazedeck-app` `devices::activation`); the engine's connect-and-stream loop is
//!   `device::stream_loop`. Not an activation function.
//! - **recording**: the session directory being written; `recording_format` is
//!   its on-disk contract. Not one file, not the act of
//!   pressing record.
//! - **live**: the per-device flow while a device streams; opposite of
//!   **offline** (over a finished recording). Not a liveness check.
//! - **egress**: what leaves the process over the network (broadcaster, preview
//!   socket); pairs with `host_ingress` on a gaze sample. Not disk writes (**recording**).
//! - **stage**: one step of processing: gaze, scene, decode, registration, projection. Not a build
//!   stage.
//! - **stream**: one RTP media of a tracker: `StreamSpec`, `StreamLink`,
//!   `DeviceStreams`. Not a futures `Stream` or I/O stream.
//! - **media**: SDP's noun for an `m=` line; what a `media_id` indexes. Not a media file.
//! - **kind**: which signal a packet carries: gaze or scene. Not a Rust type kind.
//!   `operator_segments[].kind` is a second use, the operator's **segment** label, as the journal's
//!   `SegmentStart { kind }` names it.
//! - **session**: the RTSP session (wire term, only under `rtsp/`) and the study
//!   session in progress (`gazedeck_app`). Never a login session, never the files (**recording**).
//! - **footer**: `footer.json`, the per-session summary written at stop. A file name, hence kept.
//!   Not a page footer.
//! - **spec**: a tracker's static description as data (`TrackerSpec`). Not a test file.
//! - **probe**: only qualified: `clock_probe` (two-way clock exchange),
//!   `probe_model` (clock model fitted to it). Never a bare network or hardware probe.
//! - **battery**: a tracker's power source as last read (`device::Battery`, whole
//!   percent, charging when the tracker says). Its **band** (ok, low, critical)
//!   is GazeDeck's one rule for every tracker; never the vendor's own state.
//! - **level**: in `level_pct`, a tracker's battery charge 0-100 %, as last read. Not a log level.
//! - **aperture**: the eyelid opening, `eyelid_aperture_mm`. Not a lens aperture (`camera` does not
//!   model it).
//! - **pupil diameter**: the eye's pupil diameter in mm, `pupil_diameter_mm` (per
//!   eye, in `EyeState` beside the eyelid aperture), as the tracker sent it.
//!   Recorded only, never a gate. Not the vendor Pupil Labs, which only `trackers/` names.
//! - **stimulus**: a time slice of the recording an offline run classifies
//!   fixations over: `Session` (whole recording), then `Validation 1`, `Validation 2`, ... per
//!   device
//!   (`Stimulus` (`gazedeck_analysis::fixations::stimuli::Stimulus`)). Not what is shown to the
//!   participant.
//! - **participant**: the person wearing one device in one recording, named in
//!   every export by
//!   `RecordedSession::participant` (`gazedeck_analysis::recorded_session::RecordedSession::participant`):
//!   the session label, or the first 8 characters of `session_id`, plus
//!   ` / <device label>` when the recording has more than one device. Not a
//!   device: two recordings on one device are two participants.
//! - **episode**: one validation run of one device, from its `ValidationStart`
//!   journal row to its complete or cancel row (a later reject keeps it), keyed by `episode_id`
//!   ([`JournalEvent::ValidationStart`](crate::recording_format::JournalEvent::ValidationStart),
//!   [`ValidationArtefact`](crate::validation::ValidationArtefact)). Not a recording; not a
//!   **segment** (the operator's span).
//! - **segment / segments**: a span the operator marks with `segment_start` /
//!   `segment_end` journal rows, labelled by `kind` (`free_use`, `trial`)
//!   (`OperatorSegment` (`gazedeck_analysis::fixations::stimuli::OperatorSegment`),
//!   [`JournalEvent::SegmentStart`](crate::recording_format::JournalEvent::SegmentStart)).
//!   Not a **stimulus** (no fixations classified per segment), not the numbered
//!   latency spans (outputs name those by column: `queue_ms`, `decode_ms`).
//! - **scene lag / lag**: seconds added to every gaze stamp before its pose is
//!   chosen, so the anchor sits at `device_ts + lag`
//!   ([`SceneLag`](crate::projection::SceneLag),
//!   `ReprojectGates::scene_lag` (`gazedeck_analysis::reproject::ReprojectGates::scene_lag`)).
//!   Positive: the matching scene frame carries a later stamp than the sample.
//!   The validation artefact's `lag.lag_ms` is the same quantity and sign from a
//!   second estimator fitted on the held target ([`TargetLag`](crate::projection::TargetLag));
//!   `scene_lag_ms` comes from [`SceneLag`](crate::projection::SceneLag). Not a
//!   network or display lag. Other sign conventions are not comparable without flipping.
//! - **data loss / loss**: share of the device-time grid (rows at the
//!   gaze **rate** from first to last received row) with no usable surface point:
//!   **missing** rows plus received rows lost, two scopes. Per target,
//!   `data_loss_pct`, over the target's matched fixation span only, NaN when unmatched
//!   ([`TargetScore::data_loss_pct`](crate::validation::TargetScore::data_loss_pct)).
//!   Per episode, `overall_data_loss_pct`, split into exclusive causes in
//!   priority order tracker, freshness, registration as `loss_tracker_pct`,
//!   `loss_freshness_pct`, `loss_registration_pct`
//!   ([`DeviceScore`](crate::validation::DeviceScore)). `loss_freshness_pct` is
//!   the lead side of the **freshness** gate only (pose only ahead, past
//!   `max_pose_lead`); a stale sample (nothing within `max_pose_age`) counts
//!   under `loss_registration_pct`, with no-anchor and off-plane refusals
//!   ([`DeviceScore::loss_freshness_pct`](crate::validation::DeviceScore::loss_freshness_pct)).
//!   `loss_missing_pct` is the **missing** share; `loss_of_received_pct` is lost
//!   over received rows. Not **TrackingLoss** or **SurfaceLoss** rows: those are
//!   fixations.csv durations over a whole stimulus, not a percentage of a validation window.
//! - **rate**: a gaze stream's realised sampling rate from its device timestamps
//!   ([`GazeRate`](crate::validation::gaze_rate::GazeRate), `gaze_rate_hz`); never the
//!   configured rate. `classifier_rate_hz` is its snap to an I2MC schedule. Not a
//!   delivery or frame rate.
//! - **missing**: rows absent from the device-time grid: device or link drops,
//!   refused packets, host drops (the host side is counted in the footer
//!   `integrity`). Never "never received": GazeDeck may have received and dropped them.
//! - **usable**: always qualified. A usable sample, a surface's
//!   `n_samples_usable` in the fixation report: one the offline classifier did
//!   not lose (tracker-valid and anchored to a recorded pose), on that surface.
//!   A result's `n_samples` counts every sample of the stimulus, lost included,
//!   so the surfaces' usable counts plus the lost are `n_samples`
//!   (`SurfaceResult` (`gazedeck_analysis::fixations::SurfaceResult`)). Not the
//!   complement of **data loss**: that is scored on what the live gates
//!   delivered in a validation window, while usable is after offline
//!   re-anchoring over all recorded poses, which recovers samples the live
//!   freshness gate refused. A usable episode, the CLI's `validations[].usable`:
//!   `EpisodeVerdict::usable`, a scored episode with trusted matches and a finite median accuracy.
//!   A usable recording: `QualityWord::Usable`, the app's `recording_quality` rule, `quality.word`
//!   in the listing, the study bundle and `gazedeck_export.json`.
//! - **validation_number**: the `n` of a `Validation n` stimulus in the fixation
//!   report, the order that device's episodes completed (journal order), also on a rejected one;
//!   the same `number` the live Complete answer and the session episode list carry;
//!   null on `Session`. What stimulus order reads, never the name. Not an episode id
//!   (no order).
//! - **accuracy / acc**: `acc_x_deg`, `acc_y_deg` are medians of signed per-axis
//!   angular offsets of samples from the target; `acc_deg` is the length of that
//!   median offset vector
//!   ([`TargetScore::acc_deg`](crate::validation::TargetScore::acc_deg)). Not
//!   the mean, not the median of per-sample angular distances (which holds the
//!   noise: a symmetric cloud on the target reads 0 here, its spread there).
//!   `median_acc_deg` is a second median across matched targets with a finite
//!   accuracy ([`accuracy_median`](crate::validation::accuracy_median));
//!   unmatched or fully lost targets are left out, never counted as zero.
//! - **precision / rms**: RMS-S2S, root mean square of sample-to-sample angular
//!   distances, `rms_deg`, `rms_x_deg`, `rms_y_deg`
//!   ([`TargetScore::rms_deg`](crate::validation::TargetScore::rms_deg)). Not the `std_*` columns:
//!   different measure.
//! - **std**: standard deviation of per-sample offsets (ddof 0), `std_deg`,
//!   `std_x_deg`, `std_y_deg`
//!   ([`TargetScore::std_deg`](crate::validation::TargetScore::std_deg)): a
//!   second precision measure beside RMS-S2S. Not what unqualified "precision" means, not a Rust
//!   `std`.
//! - **anchor / unanchored**: the pose a gaze sample is projected against,
//!   chosen by time
//!   ([`GazeRow::used_pose_device_ts`](crate::recording_format::GazeRow::used_pose_device_ts),
//!   `AnchorDelivery` (`gazedeck_analysis::delivery::AnchorDelivery`)). One of
//!   bracketed, held, carried, lead, or `none` (unanchored: no surface point).
//!   Not a tag, not a calibration anchor point.
//! - **bracket / bracketed / interpolated**: a sample between two poses, its
//!   plane interpolated between them; the reproject report counts these as `interpolated`
//!   ([`GazeRow::interpolated_to_device_ts`](crate::recording_format::GazeRow::interpolated_to_device_ts)).
//!   No freshness gate applies. Not I2MC's `interp_*` gap filling, not a held sample with a later
//!   pose in reach.
//! - **hold / held**: a zero-order hold, one pose used as measured
//!   ([`ProjectionStage::project_gaze`](crate::projection::ProjectionStage::project_gaze)).
//!   In `gaze.csv` `held` is an earlier pose and **lead** a later one; the
//!   reproject report's `held` counts both. Not "held back" or delayed.
//! - **carry / carried**: a held pose rotated by the image motion measured since
//!   its frame, `carried_deg` the rotation
//!   ([`GazeRow::carried_deg`](crate::recording_format::GazeRow::carried_deg)).
//!   Not "carried forward" as measured (**held**).
//! - **lead**: a pose from after the sample, within `max_pose_lead`
//!   ([`Refusal::Lead`](crate::projection::Refusal::Lead)); also names the lead
//!   side of the **freshness** gate and the refusal past it. Not the leader sense, not a lead time.
//! - **freshness / stale**: the two-sided gate on a hold: older than
//!   `max_pose_age` is stale, further ahead than `max_pose_lead` is a lead
//!   refusal ([`Refusal::Stale`](crate::projection::Refusal::Stale)). Not a
//!   cache's freshness. In the validation loss split `loss_freshness_pct` holds
//!   the lead side only; stale samples are registration loss (see **data loss**).
//! - **global shift / shift**: one translation bringing the fixation cloud's
//!   median onto the target constellation's mean before fixations are assigned
//!   to targets; `do_global_shift` asks for it, `global_shift_applied` says it
//!   ran, `min_fixations_for_shift` is its guard
//!   ([`MatchingConfig::do_global_shift`](crate::validation::matching::MatchingConfig::do_global_shift)).
//!   Not a metric correction: accuracy, precision and data loss use the raw, unshifted positions.
//! - **tracked**: a pose from the tracking fallback (1-tag planar lock),
//!   following earlier corners instead of a fresh detection
//!   ([`PoseRow::tracked`](crate::recording_format::PoseRow::tracked)). Not tracked by the
//!   **tracker**.
//! - **fixation / fixations**: a run of samples I2MC classified as one look, a
//!   `Fixation` row of fixations.csv
//!   (`EyeMovementType::Fixation` (`gazedeck_analysis::fixations::EyeMovementType::Fixation`),
//!   [`Fixation`](crate::validation::Fixation)). Not the fixation cross shown to a participant.
//! - **NotClassified / not_classified**: a valid, projected sample outside any fixation
//!   (`EyeMovementType::NotClassified` (`gazedeck_analysis::fixations::EyeMovementType::NotClassified`)).
//!   Not a saccade: no velocity classifier ran.
//! - **TrackingLoss / tracking_loss**: a fixations.csv row where the tracker
//!   gave no valid gaze, or no row arrived
//!   (`EyeMovementType::TrackingLoss` (`gazedeck_analysis::fixations::EyeMovementType::TrackingLoss`)).
//!   Not a lost tag track (**SurfaceLoss**).
//! - **SurfaceLoss / surface_loss**: a fixations.csv row with valid gaze but no
//!   usable pose: registration failed, stale or past the lead gate
//!   (`EyeMovementType::SurfaceLoss` (`gazedeck_analysis::fixations::EyeMovementType::SurfaceLoss`)).
//!   Not a lost or deleted surface, not **data loss**.
//! - **offset**: by unit, a gaze-to-target offset (deg or mm, validation) or a
//!   clock offset (s or ms, `o = device - host`,
//!   `OffsetSeries` (`gazedeck_analysis::delivery::OffsetSeries`)). Not a byte or file offset.
//! - **A / B / c_rt / c_fwd / c_back / o_k / K / d1 / a_ms / a_rows / a_negative_rows / b_ms / ms_k**: latency legs.
//!   `A` capture to host arrival, `B` host arrival to
//!   emission (`a_ms`/`b_ms` their summaries, `a_rows`/`a_negative_rows` the rows behind `A`, `ms_k` ms on `K`'s clock), `c_rt` emission to consumer echo on the host clock, `K` the
//!   consumer, `o_k` its clock minus the host's, `c_fwd`/`c_back` the legs
//!   `c_rt` splits into, `d1` the consumer's own processing
//!   (`ConsumerDelivery` (`gazedeck_analysis::delivery::ConsumerDelivery`),
//!   `DeviceDelivery` (`gazedeck_analysis::delivery::DeviceDelivery`)). Not letters or indices.
//! - **unclosed**: a recording folder with no `footer.json` (crashed, or still written);
//!   `recording_unclosed` on a report = analysed so, outdated once the footer appears.
//!   Not **incomplete** (a footer's integrity saying rows were lost).
//!
//! Banned as module or file names anywhere (`tests/code_layout.rs`):
//! pipeline, fusion, schema, output, slot, archive, sync, window, emitter,
//! util, helpers, misc, common, types.
//! Retired in string literals (`tests/code_layout.rs`): evidence.

// ── leaves: reach nothing ───────────────────────────────────────────────────
pub mod error;
pub mod logging; // reporting channels 2 and 3
pub mod clock; // which clock a number came from
pub mod current; // the replaceable holder read per event
pub mod recording_format; // the on-disk contract, versioned

// ── the domain model ────────────────────────────────────────────────────────
pub mod camera; // optics: world → pinhole → sensor pixel
pub mod surface; // the physical plane gaze lands on

// ── from the tracker to a scene frame and a gaze sample ─────────────────────
pub mod rtsp; // the transport both trackers speak
pub mod telemetry; // what a device's stages count, drained into the footer
pub mod device; // the tracker seam
pub mod trackers; // one folder per vendor
pub mod decode; // H.264 → grayscale frame

// ── from a scene frame to a surface pose, and gaze onto it ──────────────────
pub mod vision; // scene frame in, surface pose out
pub mod projection; // gaze ray × registered plane

// ── the per-device flow, and what leaves the process ────────────────────────
pub mod live; // the per-device flow while a device streams
pub mod egress; // what leaves the process over the network

// ── what is written down, and what is read back ─────────────────────────────
pub mod recording; // the session directory being written
pub mod validation; // live spatial validation
