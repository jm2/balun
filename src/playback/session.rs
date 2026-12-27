//! Generation-owned playback session and serialized native pipeline teardown.
//!
//! Native calls run in-process and may block before timed waits are reached.
//! The teardown deadline cannot interrupt such a call or guarantee UI shutdown.

use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gst::prelude::*;
use gstreamer as gst;
use gtk::gdk;
use thiserror::Error;
use tokio::sync::watch;

use super::PlaybackRuntime;
use super::pipeline_failure::{self, PlaybackPipelineFailure};
use super::source_policy::SourcePolicy;
use super::transport::{PIPELINE_URI, STREAM_STARTED_MESSAGE, StreamTransport, TransportConfig};
use crate::controller::{OperationGeneration, StreamHandoff, StreamHandoffError, StreamSelection};
use crate::domain::ChannelKey;

mod media_observation;
mod presentation;
mod tune_timing;
use media_observation::{MEDIA_PROGRESS_MESSAGE, MediaObserver, MediaPhase, MediaTiming};
use presentation::PresentationWatch;
use tune_timing::{Outcome as TimingOutcome, Phase as TimingPhase, TuneTiming};

// Bounds later settlement/join waits after synchronous native calls return.
const PIPELINE_TEARDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// How long after its first body bytes a tune may go without usable media: a
/// decoded picture, or decoded sound for a stream without video. It covers a
/// slow tuner lock (up to about 1.5 s), the program tables, and a keyframe
/// missed by up to two long H.264 GOPs (about 2 s each), with room for
/// decoder startup on a slow machine. `docs/playback.md` gives the evidence.
const USABLE_MEDIA_DEADLINE: Duration = Duration::from_secs(8);

#[cfg(test)]
#[path = "native_failure_study.rs"]
mod native_failure_study;
const DEINTERLACE_PLAY_FLAG: &str = "deinterlace";
/// Balun has no subtitle presentation, so playbin must not render (burn in)
/// DVB or other subtitle streams.
const TEXT_PLAY_FLAG: &str = "text";
const PAINTABLE_ASPECT_PROPERTY: &str = "force-aspect-ratio";
const PLAYBIN_VOLUME_PROPERTY: &str = "volume";
const PLAYBIN_MUTE_PROPERTY: &str = "mute";

/// Process-local audio settings inherited by every successor tune.
///
/// Volume is a normalized user level in the inclusive range `0.0..=1.0` and
/// is converted to a cubic GStreamer gain at the private pipeline boundary.
/// Muting is independent, so adjusting volume while muted preserves the level
/// which will be restored when audio is unmuted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaybackAudioState {
    volume: f64,
    muted: bool,
}

impl PlaybackAudioState {
    /// Return the normalized volume in the inclusive range `0.0..=1.0`.
    #[must_use]
    pub const fn volume(self) -> f64 {
        self.volume
    }

    /// Return whether audio is muted independently of the retained volume.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        self.muted
    }
}

impl Default for PlaybackAudioState {
    fn default() -> Self {
        Self {
            volume: 1.0,
            muted: false,
        }
    }
}

/// Monotonic identity for one playback attempt.
///
/// Tune generations are independent from selected-lineup generations. A new
/// generation is assigned before Balun waits for the controller's private
/// stream response, so a late response or bus message cannot affect its
/// successor.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TuneGeneration(u64);

impl TuneGeneration {
    const INITIAL: Self = Self(0);

    /// Return the numeric generation for diagnostics and tests.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    const fn checked_next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(value) => Some(Self(value)),
            None => None,
        }
    }
}

/// Fixed, URL-free reason one tune attempt failed.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
#[non_exhaustive]
pub enum PlaybackSessionFailure {
    /// Required factories were absent from the startup capability snapshot.
    #[error("required playback components are unavailable")]
    ComponentsUnavailable,
    /// No further unique tune generation can be assigned safely.
    #[error("the playback generation is exhausted")]
    GenerationExhausted,
    /// Terminal shutdown was requested, so no future tune can be admitted.
    #[error("the playback session is shut down")]
    ShutDown,
    /// A mutating call was made without owning Balun's default main context.
    #[error("the default main context is not owned by the playback thread")]
    MainContextUnavailable,
    /// A native callback safely reentered an in-progress session mutation.
    #[error("the playback session is already handling another operation")]
    SessionBusy,
    /// A volume value was non-finite or outside the supported linear range.
    #[error("the playback volume must be between zero and one")]
    InvalidVolume,
    /// The controller rejected or lost the URL-private handoff.
    #[error("the controller rejected the stream handoff: {0}")]
    Handoff(StreamHandoffError),
    /// The response did not match the exact pending channel and selection.
    #[error("the stream handoff did not match the pending tune")]
    HandoffMismatch,
    /// The required paintable, sink, or `playbin3` video contract could not be built.
    #[error("the playback pipeline could not be constructed")]
    PipelineConstruction,
    /// The pipeline did not expose a message bus.
    #[error("the playback pipeline did not provide a message bus")]
    BusUnavailable,
    /// The generation-scoped local bus watch could not be installed.
    #[error("the playback message watch could not be installed")]
    BusWatch,
    /// GStreamer rejected the transition into active playback.
    #[error("the playback pipeline could not start")]
    PipelineStart,
    /// GStreamer reported a native pipeline failure. Native text is discarded.
    #[error("the playback pipeline failed: {0}")]
    Pipeline(PlaybackPipelineFailure),
    /// The exact predecessor did not settle to `NULL` inside the fixed bound.
    #[error("the playback pipeline did not stop cleanly")]
    PipelineTeardown,
}

/// URL-free, immutable state of the one owned tune lane.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PlaybackSessionState {
    /// No stream response or pipeline is retained.
    Stopped,
    /// One exact controller response is pending.
    Resolving {
        generation: TuneGeneration,
        channel_key: ChannelKey,
    },
    /// The pipeline was built and asked to enter `PLAYING`.
    Connecting {
        generation: TuneGeneration,
        channel_key: ChannelKey,
    },
    /// The active top-level pipeline reached `PLAYING`.
    Playing {
        generation: TuneGeneration,
        channel_key: ChannelKey,
    },
    /// The active pipeline published a bounded buffering percentage.
    Buffering {
        generation: TuneGeneration,
        channel_key: ChannelKey,
        percent: u8,
    },
    /// The current attempt failed. A teardown failure can retain one hidden,
    /// quarantined pipeline whose `NULL` settlement remains unproven.
    Failed {
        generation: TuneGeneration,
        channel_key: ChannelKey,
        failure: PlaybackSessionFailure,
    },
    /// Terminal shutdown was requested and future tune work is rejected.
    /// The shutdown call's result reports whether `NULL` was proven.
    ShutDown,
}

/// Single-use token joining an actor request to its tune generation.
///
/// This token is URL-free. Its constructor and fields are private so callers
/// cannot forge a response for another session attempt.
#[must_use = "the tune request must be resolved, cancelled, or deliberately dropped"]
pub struct TuneRequest {
    generation: TuneGeneration,
    selection: StreamSelection,
}

impl TuneRequest {
    /// Return the generation assigned before the controller wait begins.
    #[must_use]
    pub const fn generation(&self) -> TuneGeneration {
        self.generation
    }

    /// Return the URL-free controller selection to submit through the actor.
    #[must_use]
    pub const fn selection(&self) -> &StreamSelection {
        &self.selection
    }
}

impl fmt::Debug for TuneRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TuneRequest")
            .field("generation", &self.generation)
            .field("selection", &self.selection)
            .finish()
    }
}

/// Whether a completed controller response belonged to the current attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TuneCompletion {
    /// The response was applied to the current generation.
    Applied,
    /// A successor or Stop operation had already invalidated the response.
    Stale,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PipelineEvent {
    /// The transport pushed its first stream bytes; the live clock may start.
    StreamStarted,
    MediaProgress,
    /// `playbin3` selected the streams it will present; `video` is whether
    /// any of them is a video stream.
    StreamsSelected {
        video: bool,
    },
    /// The usable-media deadline armed at the first stream bytes passed.
    MediaDeadline,
    Playing,
    Buffering(u8),
    /// The stream's body ended and its buffered media drained. A live tuner
    /// stream never ends on its own, so this is reduced to a failure.
    EndOfStream,
    Error(PlaybackPipelineFailure),
}

type EventSink = Rc<dyn Fn(TuneGeneration, PipelineEvent)>;

enum PipelineStartError<P> {
    Clean(PlaybackSessionFailure),
    Quarantined(P),
}

trait PipelineBackend {
    type Active;

    fn start(
        &mut self,
        generation: TuneGeneration,
        handoff: StreamHandoff,
        audio: PlaybackAudioState,
        events: EventSink,
        timing: &mut TuneTiming,
    ) -> Result<Self::Active, PipelineStartError<Self::Active>>;

    fn set_audio(
        &mut self,
        active: &mut Self::Active,
        audio: PlaybackAudioState,
    ) -> Result<(), PlaybackSessionFailure>;

    /// Move a started pipeline from its paused hold to PLAYING. Called once,
    /// when the stream's first bytes exist, so the running clock starts with
    /// data rather than with the tuner request.
    fn play(&mut self, active: &mut Self::Active) -> Result<(), PlaybackSessionFailure>;

    /// Deliver [`PipelineEvent::MediaDeadline`] for `generation` once, after
    /// `delay`, unless `active` is stopped first.
    fn arm_media_deadline(
        &mut self,
        active: &mut Self::Active,
        generation: TuneGeneration,
        delay: Duration,
    );

    fn stop(&mut self, active: &mut Self::Active) -> Result<(), PlaybackSessionFailure>;
}

struct PendingTune {
    generation: TuneGeneration,
    channel_key: ChannelKey,
    selection_generation: OperationGeneration,
}

struct ActiveTune<P> {
    generation: TuneGeneration,
    channel_key: ChannelKey,
    pipeline: P,
    /// Whether the streams `playbin3` selected include video, once known.
    video_selected: Option<bool>,
}

struct SessionCore<B: PipelineBackend> {
    backend: B,
    audio: PlaybackAudioState,
    generation: TuneGeneration,
    pending: Option<PendingTune>,
    active: Option<ActiveTune<B::Active>>,
    timing: Option<TuneTiming>,
    state: PlaybackSessionState,
    state_sender: watch::Sender<PlaybackSessionState>,
    /// [`USABLE_MEDIA_DEADLINE`], shortened by tests.
    media_deadline: Duration,
    exhausted: bool,
    teardown_failed: bool,
    shut_down: bool,
}

impl<B: PipelineBackend> SessionCore<B> {
    fn new(backend: B) -> Self {
        let state = PlaybackSessionState::Stopped;
        let (state_sender, _state_receiver) = watch::channel(state.clone());
        Self {
            backend,
            audio: PlaybackAudioState::default(),
            generation: TuneGeneration::INITIAL,
            pending: None,
            active: None,
            timing: None,
            state,
            state_sender,
            media_deadline: USABLE_MEDIA_DEADLINE,
            exhausted: false,
            teardown_failed: false,
            shut_down: false,
        }
    }

    fn state(&self) -> &PlaybackSessionState {
        &self.state
    }

    fn subscribe_state(&self) -> watch::Receiver<PlaybackSessionState> {
        self.state_sender.subscribe()
    }

    fn publish_state(&mut self, state: PlaybackSessionState) {
        match &state {
            PlaybackSessionState::Failed { .. } => self.finish_timing(TimingOutcome::Failed),
            PlaybackSessionState::Stopped => self.finish_timing(TimingOutcome::Stopped),
            PlaybackSessionState::ShutDown => self.finish_timing(TimingOutcome::ShutDown),
            _ => {}
        }
        if self.state == state {
            return;
        }
        self.state = state.clone();
        self.state_sender.send_replace(state);
    }

    fn record_timing(&mut self, phase: TimingPhase) {
        if let Some(timing) = self.timing.as_mut() {
            timing.record(phase);
        }
    }

    fn finish_timing(&mut self, outcome: TimingOutcome) {
        if let Some(timing) = self.timing.take() {
            timing.finish(outcome);
        }
    }

    /// Record that the UI painted `generation`'s video, if that generation
    /// still owns the active pipeline. A retired or superseded generation's
    /// paint is not this tune's, so it records nothing.
    fn record_presented(&mut self, generation: TuneGeneration) {
        if self.shut_down || self.teardown_failed || self.generation != generation {
            return;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.generation == generation)
        {
            self.record_timing(TimingPhase::FramePresented);
        }
    }

    fn audio_state(&self) -> PlaybackAudioState {
        self.audio
    }

    fn set_volume(&mut self, volume: f64) -> Result<(), PlaybackSessionFailure> {
        if !volume.is_finite() || !(0.0..=1.0).contains(&volume) {
            return Err(PlaybackSessionFailure::InvalidVolume);
        }
        self.set_audio(PlaybackAudioState {
            volume,
            ..self.audio
        })
    }

    fn set_muted(&mut self, muted: bool) -> Result<(), PlaybackSessionFailure> {
        self.set_audio(PlaybackAudioState {
            muted,
            ..self.audio
        })
    }

    fn set_audio(&mut self, audio: PlaybackAudioState) -> Result<(), PlaybackSessionFailure> {
        if self.shut_down {
            return Err(PlaybackSessionFailure::ShutDown);
        }
        if self.teardown_failed {
            return Err(PlaybackSessionFailure::PipelineTeardown);
        }
        if self.audio == audio {
            return Ok(());
        }
        if let Some(active) = self.active.as_mut() {
            self.backend.set_audio(&mut active.pipeline, audio)?;
        }
        self.audio = audio;
        Ok(())
    }

    fn begin_tune(
        &mut self,
        selection: StreamSelection,
    ) -> Result<TuneRequest, PlaybackSessionFailure> {
        if self.shut_down {
            return Err(PlaybackSessionFailure::ShutDown);
        }
        tracing::info!(target: "balun::playback", channel = ?selection.channel_key(), "tune requested");
        if self.teardown_failed {
            return Err(PlaybackSessionFailure::PipelineTeardown);
        }
        if self.exhausted {
            return Err(PlaybackSessionFailure::GenerationExhausted);
        }

        let channel_key = selection.channel_key().clone();
        let Some(generation) = self.generation.checked_next() else {
            self.exhausted = true;
            self.pending = None;
            if let Err(failure) = self.retire_active() {
                self.publish_state(PlaybackSessionState::Failed {
                    generation: self.generation,
                    channel_key,
                    failure,
                });
                return Err(failure);
            }
            self.publish_state(PlaybackSessionState::Failed {
                generation: self.generation,
                channel_key,
                failure: PlaybackSessionFailure::GenerationExhausted,
            });
            return Err(PlaybackSessionFailure::GenerationExhausted);
        };
        // Publish the successor generation before touching the predecessor so
        // every callback from it is stale even during bounded teardown.
        self.finish_timing(TimingOutcome::Superseded);
        self.timing = Some(TuneTiming::new(generation));
        self.generation = generation;
        self.pending = None;
        if let Err(failure) = self.retire_active() {
            self.publish_state(PlaybackSessionState::Failed {
                generation,
                channel_key,
                failure,
            });
            return Err(failure);
        }

        self.record_timing(TimingPhase::PredecessorRetired);
        let selection_generation = selection.selection_generation();
        self.pending = Some(PendingTune {
            generation,
            channel_key: channel_key.clone(),
            selection_generation,
        });
        self.publish_state(PlaybackSessionState::Resolving {
            generation,
            channel_key,
        });
        Ok(TuneRequest {
            generation,
            selection,
        })
    }

    fn complete_tune(
        &mut self,
        request: TuneRequest,
        response: Result<StreamHandoff, StreamHandoffError>,
        events: EventSink,
    ) -> Result<TuneCompletion, PlaybackSessionFailure> {
        if self.shut_down || !self.request_is_current(&request) {
            drop(response);
            return Ok(TuneCompletion::Stale);
        }

        let pending = self
            .pending
            .take()
            .expect("a current request must retain its pending tune");
        let handoff = match response {
            Ok(handoff) => handoff,
            Err(error) => {
                let failure = PlaybackSessionFailure::Handoff(error);
                self.fail_pending(pending, failure);
                return Err(failure);
            }
        };
        if handoff.channel_key() != &pending.channel_key
            || handoff.selection_generation() != pending.selection_generation
        {
            let failure = PlaybackSessionFailure::HandoffMismatch;
            self.fail_pending(pending, failure);
            return Err(failure);
        }

        let generation = pending.generation;
        let channel_key = pending.channel_key;
        self.record_timing(TimingPhase::HandoffAccepted);
        let timing = self
            .timing
            .as_mut()
            .expect("a current tune retains its timing");
        let pipeline = match self
            .backend
            .start(generation, handoff, self.audio, events, timing)
        {
            Ok(pipeline) => pipeline,
            Err(PipelineStartError::Clean(failure)) => {
                self.publish_state(PlaybackSessionState::Failed {
                    generation,
                    channel_key,
                    failure,
                });
                return Err(failure);
            }
            Err(PipelineStartError::Quarantined(pipeline)) => {
                let failure = PlaybackSessionFailure::PipelineTeardown;
                self.teardown_failed = true;
                self.active = Some(ActiveTune {
                    generation,
                    channel_key: channel_key.clone(),
                    pipeline,
                    video_selected: None,
                });
                self.publish_state(PlaybackSessionState::Failed {
                    generation,
                    channel_key,
                    failure,
                });
                return Err(failure);
            }
        };
        self.active = Some(ActiveTune {
            generation,
            channel_key: channel_key.clone(),
            pipeline,
            video_selected: None,
        });
        self.publish_state(PlaybackSessionState::Connecting {
            generation,
            channel_key,
        });
        Ok(TuneCompletion::Applied)
    }

    fn cancel_tune(&mut self, request: TuneRequest) -> bool {
        if !self.request_is_current(&request) {
            return false;
        }
        self.pending = None;
        self.finish_timing(TimingOutcome::Cancelled);
        self.publish_state(PlaybackSessionState::Stopped);
        true
    }

    fn stop(&mut self) -> Result<(), PlaybackSessionFailure> {
        if self.teardown_failed {
            return Err(PlaybackSessionFailure::PipelineTeardown);
        }
        if self.shut_down {
            return Ok(());
        }
        if let Some(next) = self.generation.checked_next() {
            self.generation = next;
        } else {
            self.exhausted = true;
        }
        self.pending = None;
        let channel_key = self
            .active
            .as_ref()
            .map(|active| active.channel_key.clone());
        if let Err(failure) = self.retire_active() {
            if let Some(channel_key) = channel_key {
                self.publish_state(PlaybackSessionState::Failed {
                    generation: self.generation,
                    channel_key,
                    failure,
                });
            }
            return Err(failure);
        }
        self.publish_state(PlaybackSessionState::Stopped);
        Ok(())
    }

    fn shut_down(&mut self) -> Result<(), PlaybackSessionFailure> {
        if self.shut_down {
            return if self.teardown_failed {
                Err(PlaybackSessionFailure::PipelineTeardown)
            } else {
                Ok(())
            };
        }
        self.shut_down = true;
        self.pending = None;
        let prior_teardown_failure = self.teardown_failed;
        let result = self.retire_active();
        if result.is_err() || prior_teardown_failure {
            self.finish_timing(TimingOutcome::Failed);
        }
        self.publish_state(PlaybackSessionState::ShutDown);
        if prior_teardown_failure && result.is_ok() {
            Err(PlaybackSessionFailure::PipelineTeardown)
        } else {
            result
        }
    }

    fn handle_event(&mut self, generation: TuneGeneration, event: PipelineEvent) {
        if self.shut_down || self.teardown_failed || self.exhausted || self.generation != generation
        {
            return;
        }
        let Some(active) = self.active.as_ref() else {
            return;
        };
        if active.generation != generation {
            return;
        }
        let channel_key = active.channel_key.clone();
        tracing::debug!(target: "balun::playback", ?event, generation = generation.get(), "pipeline event");
        match event {
            PipelineEvent::StreamStarted => {
                self.record_timing(TimingPhase::StreamNoticeReceived);
                // The deadline counts from the reader's first body bytes,
                // which precede this notice's main-context reduction.
                let delay = self
                    .timing
                    .as_ref()
                    .and_then(TuneTiming::body_received_at)
                    .map_or(self.media_deadline, |body| {
                        (body + self.media_deadline).saturating_duration_since(Instant::now())
                    });
                let Some(active) = self.active.as_mut() else {
                    return;
                };
                if let Err(failure) = self.backend.play(&mut active.pipeline) {
                    let failure = if self.retire_active().is_ok() {
                        failure
                    } else {
                        PlaybackSessionFailure::PipelineTeardown
                    };
                    self.publish_state(PlaybackSessionState::Failed {
                        generation,
                        channel_key,
                        failure,
                    });
                } else {
                    self.backend
                        .arm_media_deadline(&mut active.pipeline, generation, delay);
                }
            }
            PipelineEvent::StreamsSelected { video } => {
                if let Some(active) = self.active.as_mut() {
                    active.video_selected = Some(video);
                }
            }
            PipelineEvent::MediaDeadline => {
                let video_selected = self
                    .active
                    .as_ref()
                    .and_then(|active| active.video_selected);
                let media = self.timing.as_ref().map(TuneTiming::media);
                if media
                    .as_deref()
                    .is_none_or(|media| has_usable_media(media, video_selected))
                {
                    return;
                }
                tracing::warn!(
                    target: "balun::playback",
                    deadline_ms = u64::try_from(self.media_deadline.as_millis()).unwrap_or(u64::MAX),
                    video_selected = ?video_selected,
                    "no usable media before the deadline"
                );
                let failure = if self.retire_active().is_ok() {
                    PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::NoUsableMedia)
                } else {
                    PlaybackSessionFailure::PipelineTeardown
                };
                self.publish_state(PlaybackSessionState::Failed {
                    generation,
                    channel_key,
                    failure,
                });
            }
            PipelineEvent::Playing => {
                self.record_timing(TimingPhase::PlayingNoticeReceived);
                self.publish_state(PlaybackSessionState::Playing {
                    generation,
                    channel_key,
                });
            }
            PipelineEvent::MediaProgress => {
                if let Some(timing) = self.timing.as_mut() {
                    timing.flush();
                }
            }
            PipelineEvent::Buffering(percent) => {
                self.publish_state(PlaybackSessionState::Buffering {
                    generation,
                    channel_key,
                    percent: percent.min(100),
                });
            }
            PipelineEvent::EndOfStream => {
                // The appsrc ends only when the tuner closes the body cleanly,
                // for example after the tuner is reclaimed or the device
                // reboots. That is not a Stop, so report the stream as
                // unavailable once its buffered media has played out.
                tracing::warn!(target: "balun::playback", "live stream ended");
                let failure = if self.retire_active().is_ok() {
                    PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Offline)
                } else {
                    PlaybackSessionFailure::PipelineTeardown
                };
                self.publish_state(PlaybackSessionState::Failed {
                    generation,
                    channel_key,
                    failure,
                });
            }
            PipelineEvent::Error(pipeline_failure) => {
                let failure = if self.retire_active().is_ok() {
                    PlaybackSessionFailure::Pipeline(pipeline_failure)
                } else {
                    PlaybackSessionFailure::PipelineTeardown
                };
                self.publish_state(PlaybackSessionState::Failed {
                    generation,
                    channel_key,
                    failure,
                });
            }
        }
    }

    fn request_is_current(&self, request: &TuneRequest) -> bool {
        self.generation == request.generation
            && self.pending.as_ref().is_some_and(|pending| {
                pending.generation == request.generation
                    && pending.channel_key == *request.selection.channel_key()
                    && pending.selection_generation == request.selection.selection_generation()
            })
    }

    fn fail_pending(&mut self, pending: PendingTune, failure: PlaybackSessionFailure) {
        self.publish_state(PlaybackSessionState::Failed {
            generation: pending.generation,
            channel_key: pending.channel_key,
            failure,
        });
    }

    fn retire_active(&mut self) -> Result<(), PlaybackSessionFailure> {
        let Some(active) = self.active.as_mut() else {
            return Ok(());
        };
        let result = self.backend.stop(&mut active.pipeline);
        if result.is_err() {
            // Once NULL settlement is unproven, this process must never open a
            // successor pipeline. Retain the quarantined owner so terminal
            // shutdown and Drop can issue another fail-safe NULL request.
            self.teardown_failed = true;
        } else {
            self.active.take();
        }
        result
    }
}

/// Whether a tune has produced usable media: a decoded picture, or decoded
/// sound unless the selected streams include video. A picture or sound that
/// reached its sink was decoded too. A missing observation proves nothing,
/// so an observer that could not watch every decoder and sink always passes.
fn has_usable_media(media: &MediaTiming, video_selected: Option<bool>) -> bool {
    let video = media.observed(MediaPhase::VideoDecoderOutput)
        || media.observed(MediaPhase::VideoSinkBuffer);
    let audio = media.observed(MediaPhase::AudioDecoderOutput)
        || media.observed(MediaPhase::AudioSinkBuffer);
    media.observed(MediaPhase::ObserverIncomplete)
        || video
        || (audio && video_selected != Some(true))
}

impl<B: PipelineBackend> Drop for SessionCore<B> {
    fn drop(&mut self) {
        self.finish_timing(TimingOutcome::Dropped);
        self.pending = None;
        if let Some(mut active) = self.active.take() {
            let _ = self.backend.stop(&mut active.pipeline);
        }
    }
}

struct GstreamerBackend {
    _runtime: PlaybackRuntime,
    main_context: gst::glib::MainContext,
    sinks: PipelineSinks,
}

/// The sinks a [`GstreamerBackend`] builds for every tune.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PipelineSinks {
    /// Production: `gtk4paintablesink` for video, whose GTK paintable, with
    /// aspect preservation forced on, is what the session publishes, and
    /// `playbin3`'s own audio sink. A video sink without a paintable fails
    /// the tune.
    Gtk,
    /// Display-free sinks, so tests can drive the production backend without
    /// a display: video into the named factory, which has no paintable, so
    /// the session publishes none and observes no paintable invalidation;
    /// audio into the named factory when one is given, else `playbin3`'s own.
    #[cfg(test)]
    Headless {
        video: &'static str,
        audio: Option<&'static str>,
    },
}

impl PipelineSinks {
    /// Build the video sink and, for the GTK sink, its configured paintable.
    fn video(self) -> Result<(gst::Element, Option<gdk::Paintable>), PlaybackSessionFailure> {
        match self {
            Self::Gtk => {
                let video_sink = gst::ElementFactory::make("gtk4paintablesink")
                    .build()
                    .map_err(|_| PlaybackSessionFailure::PipelineConstruction)?;
                if !video_sink.has_property("paintable") {
                    return Err(PlaybackSessionFailure::PipelineConstruction);
                }
                let paintable = video_sink
                    .property_value("paintable")
                    .get::<gdk::Paintable>()
                    .map_err(|_| PlaybackSessionFailure::PipelineConstruction)?;
                configure_paintable_aspect(&paintable)?;
                Ok((video_sink, Some(paintable)))
            }
            #[cfg(test)]
            Self::Headless { video, .. } => make_sink(video).map(|video_sink| (video_sink, None)),
        }
    }

    /// Build the audio sink to set before the URI, or `None` for `playbin3`'s
    /// own.
    fn audio(self) -> Result<Option<gst::Element>, PlaybackSessionFailure> {
        match self {
            Self::Gtk => Ok(None),
            #[cfg(test)]
            Self::Headless { audio, .. } => audio.map(make_sink).transpose(),
        }
    }
}

#[cfg(test)]
fn make_sink(factory: &str) -> Result<gst::Element, PlaybackSessionFailure> {
    gst::ElementFactory::make(factory)
        .build()
        .map_err(|_| PlaybackSessionFailure::PipelineConstruction)
}

struct GstreamerPipeline {
    source_policy: SourcePolicy,
    unjoined_transport: Option<StreamTransport>,
    pipeline: gst::Pipeline,
    paintable: Option<gdk::Paintable>,
    bus_watch: Option<gst::bus::BusWatchGuard>,
    media_observer: Option<MediaObserver>,
    /// Watches the UI's picture for the first paint of `paintable`.
    presentation: Option<PresentationWatch>,
    /// Delivers this generation's events, such as the usable-media deadline.
    events: EventSink,
    /// The armed usable-media deadline.
    media_deadline: Option<gst::glib::JoinHandle<()>>,
    armed: bool,
}

impl GstreamerPipeline {
    fn stop(&mut self) -> Result<(), PlaybackSessionFailure> {
        let deadline = Instant::now() + PIPELINE_TEARDOWN_TIMEOUT;
        // Detach callbacks before requesting NULL so teardown messages cannot
        // mutate the settled generation.
        self.bus_watch.take();
        self.media_observer.take();
        self.presentation.take();
        if let Some(media_deadline) = self.media_deadline.take() {
            media_deadline.abort();
        }
        // Cancel the private HTTP request first so the device connection
        // starts closing while the pipeline settles. The transport is joined
        // only after NULL, because a flushing appsrc is what unblocks a feeder
        // waiting on the bounded byte limit.
        let mut transport = self
            .source_policy
            .retire()
            .or_else(|| self.unjoined_transport.take());
        // Silence the owned stream before the potentially blocking NULL wait.
        // This is a fail-safe pipeline action and does not alter the retained
        // process-local mute preference inherited by a successor.
        self.pipeline.set_property(PLAYBIN_MUTE_PROPERTY, true);
        pipeline_failure::log_teardown_diagnostics(self.pipeline.upcast_ref());
        let request = self.pipeline.set_state(gst::State::Null);
        let (transition, current, pending) = self.pipeline.state(clock_time_until(deadline));
        let settled = request.is_ok()
            && transition.is_ok()
            && current == gst::State::Null
            && pending == gst::State::VoidPending;
        let joined = match transport.as_mut() {
            Some(transport) => transport.join(deadline).is_ok(),
            None => true,
        };
        if settled && joined {
            self.armed = false;
            Ok(())
        } else {
            // Retain an unjoined transport so a later retry can prove that the
            // device connection was released, not merely requested closed.
            if !joined {
                self.unjoined_transport = transport;
            }
            Err(PlaybackSessionFailure::PipelineTeardown)
        }
    }
}

impl Drop for GstreamerPipeline {
    fn drop(&mut self) {
        self.bus_watch.take();
        self.media_observer.take();
        self.presentation.take();
        if let Some(media_deadline) = self.media_deadline.take() {
            media_deadline.abort();
        }
        if let Some(transport) = self.source_policy.retire() {
            drop(transport);
        }
        self.unjoined_transport.take();
        if self.armed {
            let _ = self.pipeline.set_state(gst::State::Null);
            self.armed = false;
        }
    }
}

/// Reduce one bus message of the exact pipeline to a session event. Native
/// text is never read; failures close to the fixed categories.
fn pipeline_event(message: &gst::Message, pipeline: &gst::Pipeline) -> Option<PipelineEvent> {
    let from_pipeline = message
        .src()
        .is_some_and(|source| source == pipeline.upcast_ref::<gst::Object>());
    match message.view() {
        gst::MessageView::Eos(_) => Some(PipelineEvent::EndOfStream),
        gst::MessageView::Application(application)
            if from_pipeline
                && application
                    .structure()
                    .is_some_and(|structure| structure.name() == STREAM_STARTED_MESSAGE) =>
        {
            Some(PipelineEvent::StreamStarted)
        }
        gst::MessageView::Application(application)
            if from_pipeline
                && application
                    .structure()
                    .is_some_and(|structure| structure.name() == MEDIA_PROGRESS_MESSAGE) =>
        {
            Some(PipelineEvent::MediaProgress)
        }
        gst::MessageView::Error(_)
        | gst::MessageView::Element(_)
        | gst::MessageView::Application(_) => {
            pipeline_failure::classify_pipeline_message(message, pipeline).map(PipelineEvent::Error)
        }
        gst::MessageView::Buffering(buffering) => {
            let percent = buffering.percent().clamp(0, 100) as u8;
            Some(PipelineEvent::Buffering(percent))
        }
        gst::MessageView::StreamsSelected(selected) => Some(PipelineEvent::StreamsSelected {
            video: selected
                .streams()
                .any(|stream| stream.stream_type().contains(gst::StreamType::VIDEO)),
        }),
        gst::MessageView::StateChanged(state_changed)
            if from_pipeline && state_changed.current() == gst::State::Playing =>
        {
            Some(PipelineEvent::Playing)
        }
        _ => None,
    }
}

fn clock_time_until(deadline: Instant) -> gst::ClockTime {
    let remaining = deadline.saturating_duration_since(Instant::now());
    gst::ClockTime::from_nseconds(remaining.as_nanos().min(u128::from(u64::MAX)) as u64)
}

impl PipelineBackend for GstreamerBackend {
    type Active = GstreamerPipeline;

    fn start(
        &mut self,
        generation: TuneGeneration,
        handoff: StreamHandoff,
        audio: PlaybackAudioState,
        events: EventSink,
        timing: &mut TuneTiming,
    ) -> Result<Self::Active, PipelineStartError<Self::Active>> {
        let (video_sink, paintable) = self.sinks.video().map_err(PipelineStartError::Clean)?;
        let pipeline = gst::ElementFactory::make("playbin3")
            .build()
            .map_err(|_| PipelineStartError::Clean(PlaybackSessionFailure::PipelineConstruction))?
            .downcast::<gst::Pipeline>()
            .map_err(|_| PipelineStartError::Clean(PlaybackSessionFailure::PipelineConstruction))?;
        configure_playbin_video(&pipeline, &video_sink).map_err(PipelineStartError::Clean)?;
        if let Some(audio_sink) = self.sinks.audio().map_err(PipelineStartError::Clean)? {
            pipeline.set_property("audio-sink", &audio_sink);
        }
        configure_playbin_audio(&pipeline, audio).map_err(PipelineStartError::Clean)?;

        let bus = pipeline.bus().ok_or(PipelineStartError::Clean(
            PlaybackSessionFailure::BusUnavailable,
        ))?;
        let pipeline_events = Rc::clone(&events);
        let watched_pipeline = pipeline.clone();
        let watch = move |_: &gst::Bus, message: &gst::Message| {
            pipeline_failure::log_pipeline_message(message);
            let event = pipeline_event(message, &watched_pipeline);
            if matches!(event, Some(PipelineEvent::Playing)) {
                pipeline_failure::log_playing_diagnostics(watched_pipeline.upcast_ref());
            }
            let terminal = matches!(
                event,
                Some(PipelineEvent::EndOfStream | PipelineEvent::Error(_))
            );
            if let Some(PipelineEvent::Error(failure)) = event {
                tracing::warn!(target: "balun::playback", category = %failure, "playback failed");
            }
            if let Some(event) = event {
                events(generation, event);
            }
            if terminal {
                gst::glib::ControlFlow::Break
            } else {
                gst::glib::ControlFlow::Continue
            }
        };
        let bus_watch = self
            .main_context
            .with_thread_default(|| bus.add_watch_local(watch))
            .map_err(|_| PipelineStartError::Clean(PlaybackSessionFailure::BusWatch))?
            .map_err(|_| PipelineStartError::Clean(PlaybackSessionFailure::BusWatch))?;
        // Every fallible structural check precedes this point. GStreamer only
        // ever receives the constant endpoint-free URI; the authorized handoff
        // moves into the source policy's private state and is consumed by the
        // transport when playbin3 delivers its exact appsrc during start.
        let source_policy = SourcePolicy::install(
            &pipeline,
            handoff,
            TransportConfig::PRODUCTION,
            Some(timing.transport()),
        )
        .map_err(|_| PipelineStartError::Clean(PlaybackSessionFailure::PipelineConstruction))?;
        pipeline.set_property("uri", PIPELINE_URI);
        if pipeline.property::<Option<String>>("uri").as_deref() != Some(PIPELINE_URI) {
            return Err(PipelineStartError::Clean(
                PlaybackSessionFailure::PipelineConstruction,
            ));
        }
        let media_observer =
            MediaObserver::install(&pipeline, &video_sink, paintable.as_ref(), timing.media());
        let mut active = GstreamerPipeline {
            source_policy,
            unjoined_transport: None,
            pipeline,
            paintable,
            bus_watch: Some(bus_watch),
            media_observer: Some(media_observer),
            presentation: None,
            events: pipeline_events,
            media_deadline: None,
            armed: true,
        };
        timing.record(TimingPhase::GraphPrepared);
        // Hold at PAUSED: a live source reaches it without preroll, the
        // transport starts fetching, and PLAYING (which fixes the running
        // clock's base time) waits for the first stream bytes. Otherwise the
        // tuner lock and connection time eat the demuxer's live latency budget
        // and every later buffer arrives late, which the audio sink renders as
        // clipped, stuttering sound until the next tune.
        let start_result = active.pipeline.set_state(gst::State::Paused);
        timing.record(TimingPhase::PausedRequestReturned);
        let source_rejected = active.source_policy.is_rejected();
        let start_failure = if source_rejected {
            PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Internal)
        } else {
            PlaybackSessionFailure::PipelineStart
        };
        if start_result.is_err() || source_rejected {
            return match active.stop() {
                Ok(()) => Err(PipelineStartError::Clean(start_failure)),
                Err(_) => Err(PipelineStartError::Quarantined(active)),
            };
        }
        Ok(active)
    }

    fn set_audio(
        &mut self,
        active: &mut Self::Active,
        audio: PlaybackAudioState,
    ) -> Result<(), PlaybackSessionFailure> {
        configure_playbin_audio(&active.pipeline, audio)
    }

    fn play(&mut self, active: &mut Self::Active) -> Result<(), PlaybackSessionFailure> {
        active
            .pipeline
            .set_state(gst::State::Playing)
            .map(|_| ())
            .map_err(|_| PlaybackSessionFailure::PipelineStart)
    }

    fn arm_media_deadline(
        &mut self,
        active: &mut Self::Active,
        generation: TuneGeneration,
        delay: Duration,
    ) {
        let events = Rc::clone(&active.events);
        let task = self.main_context.spawn_local(async move {
            gst::glib::timeout_future(delay).await;
            events(generation, PipelineEvent::MediaDeadline);
        });
        if let Some(previous) = active.media_deadline.replace(task) {
            previous.abort();
        }
    }

    fn stop(&mut self, active: &mut Self::Active) -> Result<(), PlaybackSessionFailure> {
        active.stop()
    }
}

/// Set the deinterlace flag, clear the subtitle flag, and apply forced aspect
/// preservation and the exact video sink, reading every setting back. Shared
/// with the packaged probe.
pub(super) fn configure_playbin_video(
    pipeline: &gst::Pipeline,
    video_sink: &gst::Element,
) -> Result<(), PlaybackSessionFailure> {
    if ["flags", "force-aspect-ratio", "uri", "video-sink"]
        .into_iter()
        .any(|property| !pipeline.has_property(property))
    {
        return Err(PlaybackSessionFailure::PipelineConstruction);
    }

    let flags = pipeline.property_value("flags");
    let flags_class = gst::glib::FlagsClass::with_type(flags.type_())
        .ok_or(PlaybackSessionFailure::PipelineConstruction)?;
    let flags = flags_class
        .builder_with_value(flags)
        .and_then(|builder| {
            builder
                .set_by_nick(DEINTERLACE_PLAY_FLAG)
                .unset_by_nick(TEXT_PLAY_FLAG)
                .build()
        })
        .ok_or(PlaybackSessionFailure::PipelineConstruction)?;
    pipeline.set_property("flags", flags);
    pipeline.set_property("force-aspect-ratio", true);
    pipeline.set_property("video-sink", video_sink);

    let configured_flags = pipeline.property_value("flags");
    let configured_sink = pipeline.property::<Option<gst::Element>>("video-sink");
    if !flags_class.is_set_by_nick(&configured_flags, DEINTERLACE_PLAY_FLAG)
        || flags_class.is_set_by_nick(&configured_flags, TEXT_PLAY_FLAG)
        || !pipeline.property::<bool>("force-aspect-ratio")
        || configured_sink.as_ref() != Some(video_sink)
    {
        return Err(PlaybackSessionFailure::PipelineConstruction);
    }
    super::deinterlace::install(pipeline)
}

fn configure_playbin_audio(
    pipeline: &gst::Pipeline,
    audio: PlaybackAudioState,
) -> Result<(), PlaybackSessionFailure> {
    let volume_property = pipeline
        .find_property(PLAYBIN_VOLUME_PROPERTY)
        .filter(|property| property.value_type() == f64::static_type())
        .filter(|property| {
            property
                .flags()
                .contains(gst::glib::ParamFlags::READABLE | gst::glib::ParamFlags::WRITABLE)
        });
    let mute_property = pipeline
        .find_property(PLAYBIN_MUTE_PROPERTY)
        .filter(|property| property.value_type() == bool::static_type())
        .filter(|property| {
            property
                .flags()
                .contains(gst::glib::ParamFlags::READABLE | gst::glib::ParamFlags::WRITABLE)
        });
    if volume_property.is_none() || mute_property.is_none() {
        return Err(PlaybackSessionFailure::PipelineConstruction);
    }

    let gain = playback_gain(audio.volume());
    pipeline.set_property(PLAYBIN_VOLUME_PROPERTY, gain);
    pipeline.set_property(PLAYBIN_MUTE_PROPERTY, audio.is_muted());
    if pipeline.property::<f64>(PLAYBIN_VOLUME_PROPERTY) != gain
        || pipeline.property::<bool>(PLAYBIN_MUTE_PROPERTY) != audio.is_muted()
    {
        return Err(PlaybackSessionFailure::PipelineConstruction);
    }
    Ok(())
}

fn playback_gain(volume: f64) -> f64 {
    volume * volume * volume
}

fn configure_paintable_aspect(paintable: &gdk::Paintable) -> Result<(), PlaybackSessionFailure> {
    if !paintable.has_property(PAINTABLE_ASPECT_PROPERTY) {
        return Err(PlaybackSessionFailure::PipelineConstruction);
    }
    paintable.set_property(PAINTABLE_ASPECT_PROPERTY, true);
    if !paintable.property::<bool>(PAINTABLE_ASPECT_PROPERTY) {
        return Err(PlaybackSessionFailure::PipelineConstruction);
    }
    Ok(())
}

fn queue_main_context_work(
    main_context: &gst::glib::MainContext,
    mut work: impl FnMut() -> bool + 'static,
) {
    // The local bus watch is attached to this exact context, so its callback
    // owns the context and can safely attach a non-Send future here. Always
    // defer reduction until after the native callback returns. If a nested
    // main loop dispatches the future while a public method still owns the
    // core borrow, retry on the same context instead of panicking or losing a
    // terminal event after the bus watch has returned Break.
    let task = main_context.spawn_local(async move {
        loop {
            if work() {
                return;
            }
            gst::glib::timeout_future(Duration::from_millis(1)).await;
        }
    });
    drop(task);
}

/// Default-main-context owner for one serialized playback lane.
///
/// The session is deliberately neither `Send` nor `Sync`. It owns the runtime,
/// exact active pipeline, and generation-tagged local bus watch. Dropping the
/// session performs a final fail-safe `NULL` request; normal window shutdown
/// should call [`Self::shut_down`] so settlement or failure is observable.
/// Synchronous native calls can block before its timed settlement waits.
pub struct PlaybackSession {
    inner: Rc<RefCell<SessionCore<GstreamerBackend>>>,
    main_context: gst::glib::MainContext,
    foundation_ready: bool,
}

impl PlaybackSession {
    /// Construct the one playback owner without opening a URI or pipeline.
    #[must_use]
    pub fn new(runtime: PlaybackRuntime) -> Self {
        Self::with_sinks(runtime, PipelineSinks::Gtk)
    }

    /// The production session, except that every pipeline renders into
    /// display-free sinks: video into `video`, which has no paintable, so
    /// [`Self::paintable`] reports none, and audio into `audio` when given.
    #[cfg(test)]
    pub(super) fn headless(
        runtime: PlaybackRuntime,
        video: &'static str,
        audio: Option<&'static str>,
    ) -> Self {
        Self::with_sinks(runtime, PipelineSinks::Headless { video, audio })
    }

    /// Fail tunes without usable media after `deadline` instead of the
    /// production bound.
    #[cfg(test)]
    pub(super) fn set_usable_media_deadline(&self, deadline: Duration) {
        self.inner.borrow_mut().media_deadline = deadline;
    }

    fn with_sinks(runtime: PlaybackRuntime, sinks: PipelineSinks) -> Self {
        let foundation_ready = runtime.capabilities().is_foundation_ready();
        let main_context = gst::glib::MainContext::default();
        Self {
            inner: Rc::new(RefCell::new(SessionCore::new(GstreamerBackend {
                _runtime: runtime,
                main_context: main_context.clone(),
                sinks,
            }))),
            main_context,
            foundation_ready,
        }
    }

    /// The active pipeline, for evidence such as sink statistics and caps
    /// that the library boundary never exposes.
    #[cfg(test)]
    pub(super) fn active_pipeline(&self) -> Option<gst::Pipeline> {
        self.inner
            .try_borrow()
            .ok()?
            .active
            .as_ref()
            .map(|active| active.pipeline.pipeline.clone())
    }

    /// Whether the active tune's usable-media deadline is armed.
    #[cfg(test)]
    pub(super) fn media_deadline_armed(&self) -> bool {
        self.inner.try_borrow().is_ok_and(|inner| {
            inner
                .active
                .as_ref()
                .is_some_and(|active| active.pipeline.media_deadline.is_some())
        })
    }

    /// Return whether the startup capability snapshot permits a tune attempt.
    #[must_use]
    pub const fn is_foundation_ready(&self) -> bool {
        self.foundation_ready
    }

    fn require_main_context(&self) -> Result<(), PlaybackSessionFailure> {
        if self.main_context.is_owner() {
            Ok(())
        } else {
            Err(PlaybackSessionFailure::MainContextUnavailable)
        }
    }

    /// Assign a successor generation, then settle its invalidated predecessor
    /// before the caller submits the URL-free selection to the controller.
    pub fn begin_tune(
        &self,
        selection: StreamSelection,
    ) -> Result<TuneRequest, PlaybackSessionFailure> {
        if !self.foundation_ready {
            return Err(PlaybackSessionFailure::ComponentsUnavailable);
        }
        self.require_main_context()?;
        self.inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .begin_tune(selection)
    }

    /// Apply one controller result and start `playbin3` with a library-owned
    /// GTK paintable sink. A superseded response is dropped and zeroized.
    pub fn complete_tune(
        &self,
        request: TuneRequest,
        response: Result<StreamHandoff, StreamHandoffError>,
    ) -> Result<TuneCompletion, PlaybackSessionFailure> {
        self.require_main_context()?;
        let weak: Weak<RefCell<SessionCore<GstreamerBackend>>> = Rc::downgrade(&self.inner);
        let main_context = self.main_context.clone();
        let events: EventSink = Rc::new(move |generation, event| {
            let weak = weak.clone();
            queue_main_context_work(&main_context, move || {
                let Some(inner) = weak.upgrade() else {
                    return true;
                };
                match inner.try_borrow_mut() {
                    Ok(mut inner) => {
                        inner.handle_event(generation, event);
                        true
                    }
                    Err(_) => false,
                }
            });
        });
        self.inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .complete_tune(request, response, events)
    }

    /// Return the current URI-opaque GTK paintable, if a pipeline is active.
    ///
    /// The native sink and pipeline never cross the library boundary, so a
    /// desktop caller cannot traverse GStreamer parents to read its URI.
    pub fn paintable(&self) -> Result<Option<gdk::Paintable>, PlaybackSessionFailure> {
        self.require_main_context()?;
        let inner = self
            .inner
            .try_borrow()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?;
        if inner.teardown_failed {
            return Ok(None);
        }
        Ok(inner
            .active
            .as_ref()
            .and_then(|active| active.pipeline.paintable.clone()))
    }

    /// Time the first paint of the current tune's video in `picture`.
    ///
    /// The first frame-clock paint in which `picture` is drawable and shows
    /// the active tune's paintable with a frame records that tune's
    /// presented-frame phase, once. A later call for the same tune replaces
    /// the watch, and retiring the tune removes it, so a predecessor's paint
    /// is never recorded for its successor. Returns whether a tune with a
    /// paintable was active to watch.
    pub fn observe_presentation(
        &self,
        picture: &gtk::Picture,
    ) -> Result<bool, PlaybackSessionFailure> {
        self.require_main_context()?;
        let mut inner = self
            .inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?;
        if inner.teardown_failed || inner.shut_down {
            return Ok(false);
        }
        let Some(active) = inner.active.as_mut() else {
            return Ok(false);
        };
        let Some(paintable) = active.pipeline.paintable.clone() else {
            return Ok(false);
        };
        let generation = active.generation;
        let weak = Rc::downgrade(&self.inner);
        active.pipeline.presentation =
            Some(PresentationWatch::install(picture, &paintable, move || {
                let Some(inner) = weak.upgrade() else {
                    return true;
                };
                // A paint inside another session call retries at the next.
                let Ok(mut inner) = inner.try_borrow_mut() else {
                    return false;
                };
                inner.record_presented(generation);
                true
            }));
        Ok(true)
    }

    /// Cancel a pending request after controller admission failed.
    pub fn cancel_tune(&self, request: TuneRequest) -> Result<bool, PlaybackSessionFailure> {
        self.require_main_context()?;
        Ok(self
            .inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .cancel_tune(request))
    }

    /// Return the process-local audio settings inherited by successor tunes.
    pub fn audio_state(&self) -> Result<PlaybackAudioState, PlaybackSessionFailure> {
        self.require_main_context()?;
        Ok(self
            .inner
            .try_borrow()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .audio_state())
    }

    /// Set linear volume for the current pipeline and every successor tune.
    ///
    /// The accepted range is finite `0.0..=1.0`. Muting remains independent,
    /// so changing this value while muted selects the later unmuted level.
    pub fn set_volume(&self, volume: f64) -> Result<(), PlaybackSessionFailure> {
        self.require_main_context()?;
        self.inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .set_volume(volume)
    }

    /// Set mute for the current pipeline and every successor tune.
    pub fn set_muted(&self, muted: bool) -> Result<(), PlaybackSessionFailure> {
        self.require_main_context()?;
        self.inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .set_muted(muted)
    }

    /// Invalidate pending work and settle the active pipeline to `NULL`.
    pub fn stop(&self) -> Result<(), PlaybackSessionFailure> {
        self.require_main_context()?;
        self.inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .stop()
    }

    /// Perform terminal, idempotent teardown for window or process shutdown.
    pub fn shut_down(&self) -> Result<(), PlaybackSessionFailure> {
        self.require_main_context()?;
        self.inner
            .try_borrow_mut()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .shut_down()
    }

    /// Subscribe to the latest URL-free state of this playback lane.
    ///
    /// State is published only by mutations which own Balun's default main
    /// context. The initial value is the exact current state, and later
    /// generation-scoped bus transitions replace it without retaining native
    /// message text or stream endpoint data.
    pub fn subscribe_state(
        &self,
    ) -> Result<watch::Receiver<PlaybackSessionState>, PlaybackSessionFailure> {
        self.require_main_context()?;
        Ok(self
            .inner
            .try_borrow()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .subscribe_state())
    }

    /// Clone the URL-free current session state.
    pub fn state(&self) -> Result<PlaybackSessionState, PlaybackSessionFailure> {
        self.require_main_context()?;
        Ok(self
            .inner
            .try_borrow()
            .map_err(|_| PlaybackSessionFailure::SessionBusy)?
            .state()
            .clone())
    }
}

impl fmt::Debug for PlaybackSession {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("PlaybackSession");
        debug.field("foundation_ready", &self.foundation_ready);
        match self.inner.try_borrow() {
            Ok(inner) => {
                debug.field("state", inner.state());
            }
            Err(_) => {
                debug.field("state", &"<busy>");
            }
        }
        debug.finish()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;

    use std::sync::Arc;

    use super::*;
    use crate::domain::{DeviceId, GuideNumber};
    use crate::playback::test_support::{
        DecoderRankGuard, FIXTURE_BYTES, FixtureStreamServer, StreamBehavior, fixture_response,
        hold_decoder_selection, http_response, mpeg2_decoder_available,
        prefer_software_mpeg2_decoders, rendered_buffers, require_gst_factories,
    };
    use gtk::prelude::*;

    #[derive(Clone, Debug, Eq, PartialEq)]
    enum Call {
        Start(TuneGeneration, ChannelKey),
        Play(usize),
        Stop(usize),
    }

    #[derive(Clone, Copy)]
    enum FakeStartFailure {
        Clean,
        Quarantined,
    }

    #[derive(Default)]
    struct FakeShared {
        calls: Vec<Call>,
        events: BTreeMap<TuneGeneration, EventSink>,
        start_audio: BTreeMap<TuneGeneration, PlaybackAudioState>,
        audio_updates: Vec<(Option<usize>, PlaybackAudioState)>,
        deadlines: Vec<(usize, TuneGeneration, Duration)>,
        next_pipeline: usize,
        fail_start: Option<FakeStartFailure>,
        fail_audio: bool,
        fail_play: bool,
        fail_stop: bool,
        event_during_start: Option<PipelineEvent>,
        event_during_stop: Option<PipelineEvent>,
    }

    #[derive(Clone, Default)]
    struct FakeControl(Rc<RefCell<FakeShared>>);

    impl FakeControl {
        fn backend(&self) -> FakeBackend {
            FakeBackend(self.clone())
        }

        fn calls(&self) -> Vec<Call> {
            self.0.borrow().calls.clone()
        }

        fn emit(&self, generation: TuneGeneration, event: PipelineEvent) {
            let sink = self
                .0
                .borrow()
                .events
                .get(&generation)
                .cloned()
                .expect("the fake pipeline generation must exist");
            sink(generation, event);
        }
    }

    struct FakeBackend(FakeControl);

    impl PipelineBackend for FakeBackend {
        type Active = usize;

        fn start(
            &mut self,
            generation: TuneGeneration,
            handoff: StreamHandoff,
            audio: PlaybackAudioState,
            events: EventSink,
            _timing: &mut TuneTiming,
        ) -> Result<Self::Active, PipelineStartError<Self::Active>> {
            let mut shared = self.0.0.borrow_mut();
            if matches!(shared.fail_start, Some(FakeStartFailure::Clean)) {
                return Err(PipelineStartError::Clean(
                    PlaybackSessionFailure::PipelineStart,
                ));
            }
            let pipeline = shared.next_pipeline;
            shared.next_pipeline += 1;
            shared
                .calls
                .push(Call::Start(generation, handoff.channel_key().clone()));
            shared.start_audio.insert(generation, audio);
            shared.events.insert(generation, events);
            drop(handoff);
            let start_failure = shared.fail_start;
            let synchronous_event = shared.event_during_start;
            let event_sink = shared.events.get(&generation).cloned();
            drop(shared);
            if let (Some(event_sink), Some(event)) = (event_sink, synchronous_event) {
                event_sink(generation, event);
            }
            if matches!(start_failure, Some(FakeStartFailure::Quarantined)) {
                Err(PipelineStartError::Quarantined(pipeline))
            } else {
                Ok(pipeline)
            }
        }

        fn set_audio(
            &mut self,
            active: &mut Self::Active,
            audio: PlaybackAudioState,
        ) -> Result<(), PlaybackSessionFailure> {
            let mut shared = self.0.0.borrow_mut();
            if shared.fail_audio {
                return Err(PlaybackSessionFailure::PipelineConstruction);
            }
            shared.audio_updates.push((Some(*active), audio));
            Ok(())
        }

        fn play(&mut self, active: &mut Self::Active) -> Result<(), PlaybackSessionFailure> {
            let mut shared = self.0.0.borrow_mut();
            if shared.fail_play {
                return Err(PlaybackSessionFailure::PipelineStart);
            }
            shared.calls.push(Call::Play(*active));
            Ok(())
        }

        fn arm_media_deadline(
            &mut self,
            active: &mut Self::Active,
            generation: TuneGeneration,
            delay: Duration,
        ) {
            self.0
                .0
                .borrow_mut()
                .deadlines
                .push((*active, generation, delay));
        }

        fn stop(&mut self, active: &mut Self::Active) -> Result<(), PlaybackSessionFailure> {
            let mut shared = self.0.0.borrow_mut();
            shared.calls.push(Call::Stop(*active));
            let fail_stop = shared.fail_stop;
            let synchronous_event = shared.event_during_stop;
            let event_sink = shared
                .events
                .last_key_value()
                .map(|(generation, sink)| (*generation, Rc::clone(sink)));
            drop(shared);
            if let (Some((generation, event_sink)), Some(event)) = (event_sink, synchronous_event) {
                event_sink(generation, event);
            }
            if fail_stop {
                Err(PlaybackSessionFailure::PipelineTeardown)
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn startup_timings_exclude_stale_events_and_survive_playing_until_stop() {
        let output = tune_timing::tests::capture(|| {
            let control = FakeControl::default();
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            let first = core
                .borrow_mut()
                .begin_tune(selection(&first_key(), 11))
                .unwrap();
            let first_generation = first.generation();
            core.borrow_mut()
                .complete_tune(first, Ok(handoff(&first_key(), 11)), events_for(&core))
                .unwrap();
            let retired_media = core.borrow().timing.as_ref().unwrap().media();
            let second = core
                .borrow_mut()
                .begin_tune(selection(&second_key(), 11))
                .unwrap();
            let second_generation = second.generation();
            control.emit(first_generation, PipelineEvent::StreamStarted);
            control.emit(first_generation, PipelineEvent::Playing);
            core.borrow_mut()
                .complete_tune(second, Ok(handoff(&second_key(), 11)), events_for(&core))
                .unwrap();
            for _ in 0..2 {
                control.emit(second_generation, PipelineEvent::StreamStarted);
                control.emit(second_generation, PipelineEvent::Buffering(25));
                control.emit(second_generation, PipelineEvent::Playing);
            }
            assert!(core.borrow().timing.is_some());
            assert!(!retired_media.record(media_observation::MediaPhase::AudioSinkBuffer));
            let current_media = core.borrow().timing.as_ref().unwrap().media();
            assert!(current_media.record(media_observation::MediaPhase::VideoSinkBuffer));
            control.emit(first_generation, PipelineEvent::MediaProgress);
            control.emit(second_generation, PipelineEvent::MediaProgress);
            control.emit(second_generation, PipelineEvent::MediaProgress);
            core.borrow_mut().stop().unwrap();
            assert!(!current_media.record(media_observation::MediaPhase::AudioSinkBuffer));
            control.emit(second_generation, PipelineEvent::MediaProgress);
            control.emit(second_generation, PipelineEvent::Playing);
            assert!(core.borrow().timing.is_none());
        });
        let lines: Vec<_> = output.lines().collect();
        // FakeBackend does not claim the two native-only phases.
        assert_eq!(lines.len(), 11, "{output}");
        assert_eq!(output.matches("phase=\"video_sink_buffer\"").count(), 1);
        assert!(!output.contains("audio_sink_buffer"));
        assert_eq!(output.matches("outcome=\"superseded\"").count(), 1);
        assert_eq!(output.matches("outcome=\"stopped\"").count(), 1);
        assert_eq!(
            output.matches("phase=\"stream_notice_received\"").count(),
            1
        );
        for line in &lines[..4] {
            assert!(line.contains("generation=1"), "{line}");
            assert!(!line.contains("notice_received"), "{line}");
        }
        for line in &lines[4..] {
            assert!(line.contains("generation=2"), "{line}");
        }
        for private_value in ["192.0.2.10", "105A1232", "http:", "5.1", "7.1", "auto/v"] {
            assert!(!output.contains(private_value), "{output}");
        }
    }

    #[test]
    fn stale_handoffs_do_not_end_the_current_startup_measurement() {
        let output = tune_timing::tests::capture(|| {
            let control = FakeControl::default();
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            let first = core
                .borrow_mut()
                .begin_tune(selection(&first_key(), 11))
                .unwrap();
            let second = core
                .borrow_mut()
                .begin_tune(selection(&second_key(), 11))
                .unwrap();
            assert_eq!(
                core.borrow_mut().complete_tune(
                    first,
                    Ok(handoff(&first_key(), 11)),
                    events_for(&core)
                ),
                Ok(TuneCompletion::Stale)
            );
            assert!(core.borrow().timing.is_some());
            assert!(core.borrow_mut().cancel_tune(second));
            core.borrow_mut().shut_down().unwrap();
            assert!(core.borrow().timing.is_none());
        });
        assert_eq!(output.lines().count(), 6, "{output}");
        assert!(!output.contains("handoff_accepted"));
        assert_eq!(output.matches("outcome=\"superseded\"").count(), 1);
        assert_eq!(output.matches("outcome=\"cancelled\"").count(), 1);
    }

    #[test]
    fn teardown_failure_ends_successor_timing_without_claiming_retirement() {
        let output = tune_timing::tests::capture(|| {
            let control = FakeControl::default();
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            let request = core
                .borrow_mut()
                .begin_tune(selection(&first_key(), 11))
                .unwrap();
            core.borrow_mut()
                .complete_tune(request, Ok(handoff(&first_key(), 11)), events_for(&core))
                .unwrap();
            control.0.borrow_mut().fail_stop = true;
            assert!(
                core.borrow_mut()
                    .begin_tune(selection(&second_key(), 11))
                    .is_err()
            );
            assert!(core.borrow().timing.is_none());
            assert!(core.borrow_mut().shut_down().is_err());
        });
        let successor: Vec<_> = output
            .lines()
            .filter(|line| line.contains("generation=2"))
            .collect();
        assert_eq!(successor.len(), 2, "{output}");
        assert!(successor[0].contains("phase=\"requested\""));
        assert!(successor[1].contains("outcome=\"failed\""));
        assert!(
            !successor
                .iter()
                .any(|line| line.contains("predecessor_retired"))
        );
    }

    #[test]
    fn presented_frames_are_timed_once_and_only_for_the_owning_generation() {
        let output = tune_timing::tests::capture(|| {
            let control = FakeControl::default();
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            let first = core
                .borrow_mut()
                .begin_tune(selection(&first_key(), 11))
                .unwrap();
            let first_generation = first.generation();
            // Nothing is painted for a tune that is still resolving.
            core.borrow_mut().record_presented(first_generation);
            core.borrow_mut()
                .complete_tune(first, Ok(handoff(&first_key(), 11)), events_for(&core))
                .unwrap();
            core.borrow_mut().record_presented(first_generation);
            core.borrow_mut().record_presented(first_generation);
            let second = core
                .borrow_mut()
                .begin_tune(selection(&second_key(), 11))
                .unwrap();
            let second_generation = second.generation();
            // The predecessor's picture painting late is not the successor's.
            core.borrow_mut().record_presented(first_generation);
            core.borrow_mut()
                .complete_tune(second, Ok(handoff(&second_key(), 11)), events_for(&core))
                .unwrap();
            core.borrow_mut().record_presented(first_generation);
            core.borrow_mut().record_presented(second_generation);
            core.borrow_mut().stop().unwrap();
            core.borrow_mut().record_presented(second_generation);
            core.borrow_mut().shut_down().unwrap();
            core.borrow_mut().record_presented(second_generation);
        });
        let presented: Vec<_> = output
            .lines()
            .filter(|line| line.contains("phase=\"video_frame_presented\""))
            .collect();
        assert_eq!(presented.len(), 2, "{output}");
        assert!(presented[0].contains("generation=1"), "{output}");
        assert!(presented[1].contains("generation=2"), "{output}");
        let first_generation_lines: Vec<_> = output
            .lines()
            .filter(|line| line.contains("generation=1"))
            .collect();
        assert!(
            first_generation_lines
                .last()
                .is_some_and(|line| line.contains("outcome=\"superseded\"")),
            "{output}"
        );
    }

    #[test]
    fn failed_or_abandoned_tunes_end_their_startup_measurements() {
        let output = tune_timing::tests::capture(|| {
            for failure in [FakeStartFailure::Clean, FakeStartFailure::Quarantined] {
                let control = FakeControl::default();
                control.0.borrow_mut().fail_start = Some(failure);
                let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
                let request = core
                    .borrow_mut()
                    .begin_tune(selection(&first_key(), 11))
                    .unwrap();
                assert!(
                    core.borrow_mut()
                        .complete_tune(request, Ok(handoff(&first_key(), 11)), events_for(&core))
                        .is_err()
                );
                assert!(core.borrow().timing.is_none());
            }
            for action in 0..3 {
                let mut core = SessionCore::new(FakeControl::default().backend());
                let _request = core.begin_tune(selection(&first_key(), 11)).unwrap();
                match action {
                    0 => core.stop().unwrap(),
                    1 => core.shut_down().unwrap(),
                    _ => {} // Drop must end the remaining pending measurement.
                }
            }
        });
        assert_eq!(output.matches("outcome=\"failed\"").count(), 2, "{output}");
        for outcome in ["stopped", "shut_down", "dropped"] {
            assert_eq!(output.matches(&format!("outcome=\"{outcome}\"")).count(), 1);
        }
        assert!(!output.contains("playing_notice"));
    }

    fn first_key() -> ChannelKey {
        ChannelKey::new(
            DeviceId::new(0x105A_1232).unwrap(),
            GuideNumber::new("5.1").unwrap(),
        )
    }

    fn second_key() -> ChannelKey {
        ChannelKey::new(
            DeviceId::new(0x105A_1232).unwrap(),
            GuideNumber::new("7.1").unwrap(),
        )
    }

    fn selection(key: &ChannelKey, generation: u64) -> StreamSelection {
        StreamSelection::new(key.clone(), OperationGeneration::new(generation))
    }

    fn handoff(key: &ChannelKey, generation: u64) -> StreamHandoff {
        StreamHandoff::test_fixture(
            key.clone(),
            OperationGeneration::new(generation),
            "http://192.0.2.10:5004/auto/v5.1",
        )
    }

    fn events_for<B: PipelineBackend + 'static>(core: &Rc<RefCell<SessionCore<B>>>) -> EventSink {
        let weak = Rc::downgrade(core);
        Rc::new(move |generation, event| {
            if let Some(core) = weak.upgrade() {
                core.borrow_mut().handle_event(generation, event);
            }
        })
    }

    fn queued_events_for<B: PipelineBackend + 'static>(
        main_context: &gst::glib::MainContext,
        core: &Rc<RefCell<SessionCore<B>>>,
    ) -> EventSink {
        let main_context = main_context.clone();
        let weak = Rc::downgrade(core);
        Rc::new(move |generation, event| {
            let weak = weak.clone();
            queue_main_context_work(&main_context, move || {
                let Some(core) = weak.upgrade() else {
                    return true;
                };
                match core.try_borrow_mut() {
                    Ok(mut core) => {
                        core.handle_event(generation, event);
                        true
                    }
                    Err(_) => false,
                }
            });
        })
    }

    fn drive_context_until(
        main_context: &gst::glib::MainContext,
        mut complete: impl FnMut() -> bool,
    ) {
        for _ in 0..100 {
            while main_context.pending() {
                main_context.iteration(false);
            }
            if complete() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("the queued main-context work did not settle");
    }

    #[test]
    fn available_playbin_contract_enables_video_and_applies_audio_before_uri() {
        if !require_gst_factories(&["playbin3"]) {
            return;
        }
        let pipeline = gst::ElementFactory::make("playbin3")
            .build()
            .unwrap()
            .downcast::<gst::Pipeline>()
            .unwrap();
        let video_sink = gst::Bin::new().upcast::<gst::Element>();
        let initial_flags = pipeline.property_value("flags");
        let initial_flags_class = gst::glib::FlagsClass::with_type(initial_flags.type_()).unwrap();
        assert!(
            initial_flags_class.is_set_by_nick(&initial_flags, TEXT_PLAY_FLAG),
            "playbin3 renders subtitles by default"
        );
        let without_deinterlace = initial_flags_class
            .builder_with_value(initial_flags)
            .unwrap()
            .unset_by_nick(DEINTERLACE_PLAY_FLAG)
            .build()
            .unwrap();
        pipeline.set_property("flags", without_deinterlace);
        assert!(
            !initial_flags_class
                .is_set_by_nick(&pipeline.property_value("flags"), DEINTERLACE_PLAY_FLAG)
        );

        configure_playbin_video(&pipeline, &video_sink).unwrap();
        let audio = PlaybackAudioState {
            volume: 0.35,
            muted: true,
        };
        configure_playbin_audio(&pipeline, audio).unwrap();

        let flags = pipeline.property_value("flags");
        let flags_class = gst::glib::FlagsClass::with_type(flags.type_()).unwrap();
        assert!(flags_class.is_set_by_nick(&flags, DEINTERLACE_PLAY_FLAG));
        assert!(!flags_class.is_set_by_nick(&flags, TEXT_PLAY_FLAG));
        assert!(flags_class.is_set_by_nick(&flags, "buffering"));
        for kept in ["video", "audio", "soft-volume"] {
            assert!(flags_class.is_set_by_nick(&flags, kept), "{kept}");
        }
        assert!(pipeline.property::<bool>("force-aspect-ratio"));
        assert_eq!(
            pipeline.property::<Option<gst::Element>>("video-sink"),
            Some(video_sink)
        );
        assert_eq!(
            pipeline.property::<Option<gst::Element>>("video-filter"),
            None
        );
        assert_eq!(pipeline.property::<Option<String>>("uri"), None);
        assert_eq!(
            pipeline.property::<f64>(PLAYBIN_VOLUME_PROPERTY),
            playback_gain(0.35)
        );
        assert!(pipeline.property::<bool>(PLAYBIN_MUTE_PROPERTY));
        assert_eq!(playback_gain(0.0), 0.0);
        assert_eq!(playback_gain(0.5), 0.125);
        assert_eq!(playback_gain(1.0), 1.0);

        let propertyless_pipeline = gst::Pipeline::new();
        assert_eq!(
            configure_playbin_audio(&propertyless_pipeline, PlaybackAudioState::default()),
            Err(PlaybackSessionFailure::PipelineConstruction)
        );
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display- and codec-dependent production proof.
    ///
    /// The checked-in fixture is served by a loopback HTTP listener, so the
    /// real production session exercises the private transport, the exact
    /// `appsrc` feed, decoding into the URI-opaque paintable, the finite
    /// body's end reported as the stream becoming unavailable, and joined
    /// teardown without any external network or tuner.
    #[test]
    #[ignore = "requires the isolated display and complete playback runtime supplied by scripts/test-desktop-lifecycle.sh"]
    fn active_production_session_exposes_opaque_paintable_and_shuts_down() {
        // Decoding autoplugs from the shared registry; hold the selection lock
        // through shutdown so a concurrent rank override cannot be observed.
        let _decoder_selection = hold_decoder_selection();
        adw::init().expect("initialize libadwaita for active-session presentation proof");
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire the default main context for active-session proof");
        let runtime = PlaybackRuntime::initialize()
            .expect("initialize the complete production playback runtime");
        assert!(
            runtime.capabilities().is_foundation_ready(),
            "the lifecycle harness must install Balun's complete playback foundation"
        );
        let session = PlaybackSession::new(runtime);
        assert_eq!(
            session.audio_state().unwrap(),
            PlaybackAudioState::default()
        );
        session.set_volume(0.35).unwrap();
        session.set_muted(true).unwrap();
        assert_eq!(
            session.audio_state().unwrap(),
            PlaybackAudioState {
                volume: 0.35,
                muted: true,
            }
        );
        let channel_key = first_key();
        let selection_generation = OperationGeneration::new(23);
        let mut states = session
            .subscribe_state()
            .expect("subscribe to the URL-free session state");
        let request = session
            .begin_tune(StreamSelection::new(
                channel_key.clone(),
                selection_generation,
            ))
            .expect("begin one generation-owned loopback fixture tune");
        let server = FixtureStreamServer::start(fixture_response(), StreamBehavior::Close);
        let handoff = StreamHandoff::test_fixture(
            channel_key.clone(),
            selection_generation,
            &server.stream_url(),
        );

        let request_generation = request.generation();
        let media = session.inner.borrow().timing.as_ref().unwrap().media();
        assert_eq!(
            session.complete_tune(request, Ok(handoff)),
            Ok(TuneCompletion::Applied)
        );
        assert!(matches!(
            session.state().unwrap(),
            PlaybackSessionState::Connecting {
                channel_key: active,
                ..
            } if active == channel_key
        ));
        let paintable = session
            .paintable()
            .expect("read the URI-opaque active paintable")
            .expect("an applied production pipeline must publish a paintable");
        assert!(paintable.property::<bool>(PAINTABLE_ASPECT_PROPERTY));

        let picture = gtk::Picture::for_paintable(&paintable);
        picture.set_content_fit(gtk::ContentFit::Contain);
        let window = gtk::Window::builder()
            .title("Balun active-session presentation proof")
            .default_width(320)
            .default_height(192)
            .child(&picture)
            .build();
        window.present();
        assert_eq!(picture.paintable().as_ref(), Some(&paintable));
        assert_eq!(picture.content_fit(), gtk::ContentFit::Contain);

        session.set_volume(0.65).unwrap();
        session.set_muted(false).unwrap();
        assert_eq!(
            session.audio_state().unwrap(),
            PlaybackAudioState {
                volume: 0.65,
                muted: false,
            }
        );

        // Drive the default main context so the generation-scoped bus watch
        // reduces the real Playing transition and the fixture's EOS. A live
        // tuner stream never ends, so the finite body's end is a failure.
        let ended = PlaybackSessionState::Failed {
            generation: request_generation,
            channel_key: channel_key.clone(),
            failure: PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Offline),
        };
        let mut observed_playing = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            while main_context.pending() {
                main_context.iteration(false);
            }
            if states.has_changed().unwrap_or(false) {
                match states.borrow_and_update().clone() {
                    PlaybackSessionState::Playing { generation, .. } => {
                        assert_eq!(generation, request_generation);
                        observed_playing = true;
                    }
                    state if state == ended => break,
                    PlaybackSessionState::Stopped => {
                        panic!("the end of a live stream must not look like Stop");
                    }
                    PlaybackSessionState::Failed { failure, .. } => {
                        panic!("the loopback fixture tune failed: {failure}");
                    }
                    _ => {}
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the loopback fixture must reach EOS through the production session"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            observed_playing,
            "the production session must publish PLAYING from the appsrc feed"
        );
        assert!(media.observed(media_observation::MediaPhase::VideoDecoderOutput));
        assert!(media.observed(media_observation::MediaPhase::VideoSinkBuffer));
        assert!(media.observed(media_observation::MediaPhase::PaintableInvalidated));
        assert!(!media.observed(media_observation::MediaPhase::ObserverIncomplete));
        assert_eq!(session.state().unwrap(), ended);
        assert!(
            session.paintable().unwrap().is_none(),
            "EOS retirement settles the exact pipeline and its paintable"
        );
        assert!(server.request(Duration::from_secs(3)).is_some());

        picture.set_paintable(gtk::gdk::Paintable::NONE);
        assert!(picture.paintable().is_none());
        session
            .shut_down()
            .expect("settle the production session after EOS");
        assert_eq!(session.state().unwrap(), PlaybackSessionState::ShutDown);
        assert!(session.paintable().unwrap().is_none());
        window.close();
    }

    /// Run through `scripts/test-desktop-lifecycle.sh`; ordinary unit jobs
    /// compile but skip this display- and runtime-dependent contract.
    ///
    /// The production session's video, decoded into the real
    /// `gtk4paintablesink`, is timed as presented only once a window's picture
    /// paints it with a frame: not while the picture shows another image, as
    /// it does while a held frame stands in for the successor.
    #[test]
    #[ignore = "requires the isolated display and complete playback runtime supplied by scripts/test-desktop-lifecycle.sh"]
    fn production_session_times_the_first_paint_of_its_video() {
        let _decoder_selection = hold_decoder_selection();
        adw::init().expect("initialize libadwaita for the presented-frame proof");
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("acquire the default main context for the presented-frame proof");
        let runtime = PlaybackRuntime::initialize()
            .expect("initialize the complete production playback runtime");
        assert!(
            runtime.capabilities().is_foundation_ready(),
            "the lifecycle harness must install Balun's complete playback foundation"
        );
        let session = PlaybackSession::new(runtime);
        // The stream stays open after the fixture, so its last frame stays
        // in the paintable and the tune stays current.
        let server = FixtureStreamServer::start(
            http_response(
                "200 OK",
                &[("Content-Type", "video/mpeg".to_owned())],
                FIXTURE_BYTES,
            ),
            StreamBehavior::Hold,
        );
        let still: gdk::Texture = gdk::MemoryTexture::new(
            4,
            4,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &gst::glib::Bytes::from_owned(vec![255_u8; 64]),
            16,
        )
        .upcast();
        let picture = gtk::Picture::for_paintable(&still);
        let window = gtk::Window::builder()
            .title("Balun presented-frame proof")
            .default_width(320)
            .default_height(192)
            .child(&picture)
            .build();
        window.present();
        let presented = || {
            session
                .inner
                .borrow()
                .timing
                .as_ref()
                .is_some_and(|timing| timing.recorded(TimingPhase::FramePresented))
        };
        let pump_until = |what: &str, done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(Instant::now() < deadline, "{what} within the bound");
                while main_context.pending() {
                    main_context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        let output = tune_timing::tests::capture(|| {
            assert_eq!(
                session.observe_presentation(&picture),
                Ok(false),
                "nothing to watch before a tune"
            );
            let request = session
                .begin_tune(selection(&first_key(), 24))
                .expect("begin one loopback fixture tune");
            let generation = request.generation();
            let handoff = StreamHandoff::test_fixture(
                first_key(),
                OperationGeneration::new(24),
                &server.stream_url(),
            );
            assert_eq!(
                session.complete_tune(request, Ok(handoff)),
                Ok(TuneCompletion::Applied)
            );
            assert_eq!(session.observe_presentation(&picture), Ok(true));
            let paintable = session
                .paintable()
                .unwrap()
                .expect("the production sink publishes a paintable");
            let media = session.inner.borrow().timing.as_ref().unwrap().media();
            // The paintable has video while the picture still shows the
            // still image: decoded and rendered, but not painted.
            pump_until("the fixture's video reaches the paintable", &|| {
                media.observed(media_observation::MediaPhase::PaintableInvalidated)
                    && matches!(
                        session.state(),
                        Ok(PlaybackSessionState::Playing { generation: playing, .. })
                            if playing == generation
                    )
            });
            // Keep the window painting, as other widgets would.
            let until = Instant::now() + Duration::from_millis(300);
            while Instant::now() < until {
                picture.queue_draw();
                while main_context.pending() {
                    main_context.iteration(false);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(paintable.intrinsic_width() > 0);
            assert!(
                !presented(),
                "a picture showing another image paints nothing of the tune"
            );

            picture.set_paintable(Some(&paintable));
            pump_until("the picture paints the tune's video", &presented);
            assert!(media.observed(media_observation::MediaPhase::VideoDecoderOutput));

            picture.set_paintable(gdk::Paintable::NONE);
            session.stop().expect("stop the presented tune");
            assert_eq!(session.state(), Ok(PlaybackSessionState::Stopped));
            assert_eq!(
                session.observe_presentation(&picture),
                Ok(false),
                "a stopped tune has nothing to watch"
            );
        });
        assert!(server.request(Duration::from_secs(3)).is_some());
        assert!(
            server.client_disconnected_within(Duration::from_secs(5)),
            "Stop closes the connection"
        );
        let offset = |phase: &str| -> u64 {
            let line = output
                .lines()
                .find(|line| line.contains(&format!("phase=\"{phase}\"")))
                .unwrap_or_else(|| panic!("{phase} must be recorded: {output}"));
            line.rsplit("elapsed_us=").next().unwrap().parse().unwrap()
        };
        assert_eq!(
            output.matches("phase=\"video_frame_presented\"").count(),
            1,
            "{output}"
        );
        assert!(offset("video_decoder_output") <= offset("video_sink_buffer"));
        assert!(offset("video_sink_buffer") <= offset("video_paintable_invalidated"));
        assert!(offset("video_paintable_invalidated") < offset("video_frame_presented"));
        assert!(output.contains("outcome=\"stopped\""), "{output}");

        session
            .shut_down()
            .expect("settle the production session after the presented-frame proof");
        window.close();
    }

    #[test]
    fn audio_defaults_and_invalid_volume_fail_without_mutation() {
        let control = FakeControl::default();
        let mut core = SessionCore::new(control.backend());
        assert_eq!(core.audio_state(), PlaybackAudioState::default());

        for invalid in [-0.01, 1.01, f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
            assert_eq!(
                core.set_volume(invalid),
                Err(PlaybackSessionFailure::InvalidVolume)
            );
            assert_eq!(core.audio_state(), PlaybackAudioState::default());
        }
        assert!(control.0.borrow().audio_updates.is_empty());
    }

    #[test]
    fn audio_settings_apply_to_the_exact_owner_and_every_successor() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));

        core.borrow_mut().set_volume(0.4).unwrap();
        core.borrow_mut().set_muted(true).unwrap();
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 41))
            .unwrap();
        let first_generation = first.generation();
        core.borrow_mut()
            .complete_tune(first, Ok(handoff(&first_key(), 41)), events_for(&core))
            .unwrap();
        assert_eq!(
            control.0.borrow().start_audio.get(&first_generation),
            Some(&PlaybackAudioState {
                volume: 0.4,
                muted: true,
            })
        );

        // Volume remains independent while muted, and both updates target only
        // the currently active pipeline.
        core.borrow_mut().set_volume(0.65).unwrap();
        core.borrow_mut().set_muted(false).unwrap();
        assert_eq!(
            core.borrow().audio_state(),
            PlaybackAudioState {
                volume: 0.65,
                muted: false,
            }
        );
        assert_eq!(
            control.0.borrow().audio_updates,
            vec![
                (
                    Some(0),
                    PlaybackAudioState {
                        volume: 0.65,
                        muted: true,
                    }
                ),
                (
                    Some(0),
                    PlaybackAudioState {
                        volume: 0.65,
                        muted: false,
                    }
                ),
            ]
        );

        core.borrow_mut().stop().unwrap();
        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 41))
            .unwrap();
        let second_generation = second.generation();
        core.borrow_mut()
            .complete_tune(second, Ok(handoff(&second_key(), 41)), events_for(&core))
            .unwrap();
        assert_eq!(
            control.0.borrow().start_audio.get(&second_generation),
            Some(&PlaybackAudioState {
                volume: 0.65,
                muted: false,
            })
        );
    }

    #[test]
    fn rejected_audio_update_preserves_settings_and_shutdown_blocks_controls() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 17))
            .unwrap();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 17)), events_for(&core))
            .unwrap();
        control.0.borrow_mut().fail_audio = true;

        assert_eq!(
            core.borrow_mut().set_volume(0.5),
            Err(PlaybackSessionFailure::PipelineConstruction)
        );
        assert_eq!(core.borrow().audio_state(), PlaybackAudioState::default());
        control.0.borrow_mut().fail_audio = false;
        core.borrow_mut().shut_down().unwrap();
        assert_eq!(
            core.borrow_mut().set_muted(true),
            Err(PlaybackSessionFailure::ShutDown)
        );
        assert_eq!(core.borrow().audio_state(), PlaybackAudioState::default());
    }

    #[test]
    fn late_resolution_is_dropped_after_a_successor_begins() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 11))
            .unwrap();
        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 11))
            .unwrap();

        assert_eq!(
            core.borrow_mut().complete_tune(
                first,
                Ok(handoff(&first_key(), 11)),
                events_for(&core),
            ),
            Ok(TuneCompletion::Stale)
        );
        assert!(control.calls().is_empty());
        assert_eq!(
            core.borrow_mut().complete_tune(
                second,
                Ok(handoff(&second_key(), 11)),
                events_for(&core),
            ),
            Ok(TuneCompletion::Applied)
        );
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(2), second_key())]
        );
    }

    #[test]
    fn current_cancel_settles_while_stale_cancel_cannot_cancel_a_successor() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let current = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 11))
            .unwrap();
        assert!(core.borrow_mut().cancel_tune(current));
        assert_eq!(core.borrow().state(), &PlaybackSessionState::Stopped);

        let stale = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 12))
            .unwrap();
        let successor = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 12))
            .unwrap();
        assert!(!core.borrow_mut().cancel_tune(stale));
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Resolving {
                generation: successor.generation(),
                channel_key: second_key(),
            }
        );
        assert_eq!(
            core.borrow_mut().complete_tune(
                successor,
                Ok(handoff(&second_key(), 12)),
                events_for(&core),
            ),
            Ok(TuneCompletion::Applied)
        );
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(3), second_key())]
        );
    }

    #[test]
    fn replacement_stops_the_exact_predecessor_before_starting_successor() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 3))
            .unwrap();
        core.borrow_mut()
            .complete_tune(first, Ok(handoff(&first_key(), 3)), events_for(&core))
            .unwrap();
        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 3))
            .unwrap();
        core.borrow_mut()
            .complete_tune(second, Ok(handoff(&second_key(), 3)), events_for(&core))
            .unwrap();

        assert_eq!(
            control.calls(),
            vec![
                Call::Start(TuneGeneration(1), first_key()),
                Call::Stop(0),
                Call::Start(TuneGeneration(2), second_key()),
            ]
        );
    }

    #[test]
    fn failed_predecessor_teardown_blocks_successor_construction() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 3))
            .unwrap();
        core.borrow_mut()
            .complete_tune(first, Ok(handoff(&first_key(), 3)), events_for(&core))
            .unwrap();
        control.0.borrow_mut().fail_stop = true;

        assert!(matches!(
            core.borrow_mut().begin_tune(selection(&second_key(), 3)),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(1), first_key()), Call::Stop(0),]
        );
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Failed {
                generation: TuneGeneration(2),
                channel_key: second_key(),
                failure: PlaybackSessionFailure::PipelineTeardown,
            }
        );
        control.0.borrow_mut().fail_stop = false;
        assert!(matches!(
            core.borrow_mut().begin_tune(selection(&second_key(), 3)),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(1), first_key()), Call::Stop(0),]
        );
        assert!(matches!(
            core.borrow_mut().shut_down(),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
        assert_eq!(
            control.calls(),
            vec![
                Call::Start(TuneGeneration(1), first_key()),
                Call::Stop(0),
                Call::Stop(0),
            ]
        );
        assert!(matches!(
            core.borrow_mut().shut_down(),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
    }

    #[test]
    fn failed_start_cleanup_permanently_blocks_later_construction() {
        let control = FakeControl::default();
        control.0.borrow_mut().fail_start = Some(FakeStartFailure::Quarantined);
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 3))
            .unwrap();

        assert_eq!(
            core.borrow_mut()
                .complete_tune(first, Ok(handoff(&first_key(), 3)), events_for(&core),),
            Err(PlaybackSessionFailure::PipelineTeardown)
        );
        control.0.borrow_mut().fail_start = None;
        assert!(matches!(
            core.borrow_mut().begin_tune(selection(&second_key(), 3)),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(1), first_key())]
        );
        assert_eq!(
            core.borrow_mut().set_muted(true),
            Err(PlaybackSessionFailure::PipelineTeardown)
        );
        assert!(matches!(
            core.borrow_mut().shut_down(),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(1), first_key()), Call::Stop(0),]
        );
        assert!(matches!(
            core.borrow_mut().stop(),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
    }

    #[test]
    fn clean_start_failure_allows_a_successor() {
        let control = FakeControl::default();
        control.0.borrow_mut().fail_start = Some(FakeStartFailure::Clean);
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 3))
            .unwrap();

        assert_eq!(
            core.borrow_mut()
                .complete_tune(first, Ok(handoff(&first_key(), 3)), events_for(&core),),
            Err(PlaybackSessionFailure::PipelineStart)
        );
        assert!(control.calls().is_empty());

        control.0.borrow_mut().fail_start = None;
        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 3))
            .unwrap();
        assert_eq!(
            core.borrow_mut().complete_tune(
                second,
                Ok(handoff(&second_key(), 3)),
                events_for(&core),
            ),
            Ok(TuneCompletion::Applied)
        );
        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(2), second_key())]
        );
    }

    #[test]
    fn explicit_context_work_retries_after_a_reentrant_borrow() {
        let main_context = gst::glib::MainContext::new();
        let _owner = main_context.acquire().unwrap();
        let value = Rc::new(RefCell::new(0_u8));
        let held_borrow = value.borrow_mut();
        let queued_value = Rc::clone(&value);

        queue_main_context_work(&main_context, move || {
            let Ok(mut value) = queued_value.try_borrow_mut() else {
                return false;
            };
            *value = 1;
            true
        });
        assert!(main_context.iteration(false));
        assert_eq!(*held_borrow, 0);
        drop(held_borrow);

        drive_context_until(&main_context, || *value.borrow() == 1);
        assert_eq!(*value.borrow(), 1);
    }

    #[test]
    fn the_first_stream_bytes_release_the_paused_hold_before_playing() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let mut states = core.borrow().subscribe_state();
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 71))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 71)), events_for(&core))
            .unwrap();
        assert!(
            !control
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Play(_)))
        );

        control.emit(generation, PipelineEvent::StreamStarted);
        assert!(matches!(control.calls().last(), Some(Call::Play(0))));
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Connecting {
                generation,
                channel_key: first_key(),
            }
        );

        control.emit(generation, PipelineEvent::Playing);
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Playing {
                generation,
                channel_key: first_key(),
            }
        );
        // A stale notice for a retired generation is ignored.
        core.borrow_mut().stop().unwrap();
        control.emit(generation, PipelineEvent::StreamStarted);
        assert_eq!(
            control
                .calls()
                .iter()
                .filter(|call| matches!(call, Call::Play(_)))
                .count(),
            1
        );
    }

    #[test]
    fn a_failed_play_retires_the_pipeline_and_reports_the_start_failure() {
        let control = FakeControl::default();
        control.0.borrow_mut().fail_play = true;
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let mut states = core.borrow().subscribe_state();
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 71))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 71)), events_for(&core))
            .unwrap();

        control.emit(generation, PipelineEvent::StreamStarted);
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Failed {
                generation,
                channel_key: first_key(),
                failure: PlaybackSessionFailure::PipelineStart,
            }
        );
        assert!(matches!(control.calls().last(), Some(Call::Stop(0))));
        assert!(core.borrow().active.is_none());
    }

    /// Begin and complete one mock tune of `first_key()` whose stream bytes
    /// have arrived, so its usable-media deadline is armed.
    fn started_tune(
        control: &FakeControl,
        core: &Rc<RefCell<SessionCore<FakeBackend>>>,
    ) -> TuneGeneration {
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 91))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 91)), events_for(core))
            .unwrap();
        control.emit(generation, PipelineEvent::StreamStarted);
        control.emit(generation, PipelineEvent::Playing);
        generation
    }

    fn current_media(core: &Rc<RefCell<SessionCore<FakeBackend>>>) -> Arc<MediaTiming> {
        core.borrow().timing.as_ref().unwrap().media()
    }

    #[test]
    fn bytes_without_usable_media_by_the_deadline_fail_and_retire_the_owner() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        assert_eq!(core.borrow().media_deadline, Duration::from_secs(8));
        core.borrow_mut().media_deadline = Duration::from_millis(1_500);
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 91))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 91)), events_for(&core))
            .unwrap();
        assert!(
            control.0.borrow().deadlines.is_empty(),
            "nothing is armed before the stream's first bytes"
        );
        control.emit(generation, PipelineEvent::StreamStarted);
        // The mock records no body time, so the whole bound remains.
        assert_eq!(
            control.0.borrow().deadlines,
            [(0, generation, Duration::from_millis(1_500))]
        );
        control.emit(generation, PipelineEvent::Playing);
        control.emit(generation, PipelineEvent::StreamsSelected { video: true });
        control.emit(generation, PipelineEvent::MediaDeadline);
        let failed = PlaybackSessionState::Failed {
            generation,
            channel_key: first_key(),
            failure: PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::NoUsableMedia),
        };
        assert_eq!(core.borrow().state(), &failed);
        assert_eq!(
            control.calls(),
            [
                Call::Start(generation, first_key()),
                Call::Play(0),
                Call::Stop(0)
            ],
            "the failure releases the tuner like any other"
        );
        assert!(core.borrow().active.is_none());
        assert!(
            core.borrow().timing.is_none(),
            "the failure ends the timing"
        );
        // A late repeat of the deadline changes nothing.
        control.emit(generation, PipelineEvent::MediaDeadline);
        assert_eq!(core.borrow().state(), &failed);
        assert_eq!(control.calls().len(), 3);
        // The next tune is admitted as usual.
        let next = started_tune(&control, &core);
        assert!(matches!(
            core.borrow().state(),
            PlaybackSessionState::Playing { generation, .. } if *generation == next
        ));
    }

    #[test]
    fn the_usable_media_deadline_counts_from_the_first_body_bytes() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let bound = core.borrow().media_deadline;
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 91))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 91)), events_for(&core))
            .unwrap();
        core.borrow()
            .timing
            .as_ref()
            .unwrap()
            .transport()
            .record(crate::playback::transport_timing::TransportPhase::BodyReceived);
        let waited = Instant::now();
        std::thread::sleep(Duration::from_millis(40));
        control.emit(generation, PipelineEvent::StreamStarted);
        let armed = control.0.borrow().deadlines[0].2;
        assert!(armed <= bound - Duration::from_millis(40), "{armed:?}");
        assert!(
            armed + waited.elapsed() >= bound - Duration::from_millis(5),
            "{armed:?}"
        );
    }

    #[test]
    fn a_decoded_picture_or_sound_without_video_meets_the_usable_media_deadline() {
        use media_observation::MediaPhase::{
            AudioDecoderOutput, AudioSinkBuffer, ObserverIncomplete, PaintableInvalidated,
            VideoDecoderOutput, VideoSinkBuffer,
        };
        for (case, phases, video_selected, usable) in [
            (
                "a decoded picture",
                &[VideoDecoderOutput][..],
                Some(true),
                true,
            ),
            (
                "a decoded picture before selection",
                &[VideoDecoderOutput],
                None,
                true,
            ),
            (
                "a picture at the sink",
                &[VideoSinkBuffer],
                Some(true),
                true,
            ),
            (
                "decoded sound without video",
                &[AudioDecoderOutput],
                Some(false),
                true,
            ),
            (
                "sound at the sink without video",
                &[AudioSinkBuffer],
                Some(false),
                true,
            ),
            (
                "decoded sound beside undecoded video",
                &[AudioDecoderOutput],
                Some(true),
                false,
            ),
            (
                "decoded sound before selection",
                &[AudioDecoderOutput],
                None,
                true,
            ),
            ("nothing decoded", &[], Some(true), false),
            ("nothing decoded or selected", &[], None, false),
            ("nothing decoded without video", &[], Some(false), false),
            (
                "an invalidation alone",
                &[PaintableInvalidated],
                Some(true),
                false,
            ),
            (
                "an incomplete observer",
                &[ObserverIncomplete],
                Some(true),
                true,
            ),
        ] {
            let control = FakeControl::default();
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            let generation = started_tune(&control, &core);
            if let Some(video) = video_selected {
                control.emit(generation, PipelineEvent::StreamsSelected { video });
            }
            let media = current_media(&core);
            for phase in phases {
                assert!(media.record(*phase), "{case}");
            }
            control.emit(generation, PipelineEvent::MediaDeadline);
            let state = core.borrow().state().clone();
            if usable {
                assert_eq!(
                    state,
                    PlaybackSessionState::Playing {
                        generation,
                        channel_key: first_key(),
                    },
                    "{case}"
                );
                assert!(core.borrow().active.is_some(), "{case}");
            } else {
                assert_eq!(
                    state,
                    PlaybackSessionState::Failed {
                        generation,
                        channel_key: first_key(),
                        failure: PlaybackSessionFailure::Pipeline(
                            PlaybackPipelineFailure::NoUsableMedia
                        ),
                    },
                    "{case}"
                );
                assert!(core.borrow().active.is_none(), "{case}");
            }
        }
    }

    #[test]
    fn superseded_stopped_or_failed_tunes_never_report_the_usable_media_deadline() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = started_tune(&control, &core);

        // Superseded: the predecessor's deadline cannot fail its successor,
        // whose own deadline is armed only by its own first bytes.
        let request = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 91))
            .unwrap();
        let second = request.generation();
        control.emit(first, PipelineEvent::MediaDeadline);
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&second_key(), 91)), events_for(&core))
            .unwrap();
        control.emit(first, PipelineEvent::MediaDeadline);
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Connecting {
                generation: second,
                channel_key: second_key(),
            }
        );
        assert_eq!(control.0.borrow().deadlines.len(), 1);
        control.emit(second, PipelineEvent::StreamStarted);
        assert_eq!(control.0.borrow().deadlines.len(), 2);
        assert!(current_media(&core).record(media_observation::MediaPhase::VideoDecoderOutput));
        control.emit(second, PipelineEvent::MediaDeadline);
        assert!(matches!(
            core.borrow().state(),
            PlaybackSessionState::Connecting { generation, .. } if *generation == second
        ));

        // Stopped: Stop retires the owner, and its deadline is stale.
        core.borrow_mut().stop().unwrap();
        control.emit(second, PipelineEvent::MediaDeadline);
        assert_eq!(core.borrow().state(), &PlaybackSessionState::Stopped);

        // Failed for another reason first: that failure stands.
        let third = started_tune(&control, &core);
        control.emit(
            third,
            PipelineEvent::Error(PlaybackPipelineFailure::Offline),
        );
        control.emit(third, PipelineEvent::MediaDeadline);
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Failed {
                generation: third,
                channel_key: first_key(),
                failure: PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Offline),
            }
        );

        // Shut down: nothing is reduced any more.
        let fourth = started_tune(&control, &core);
        core.borrow_mut().shut_down().unwrap();
        control.emit(fourth, PipelineEvent::MediaDeadline);
        assert_eq!(core.borrow().state(), &PlaybackSessionState::ShutDown);
        let stops = control
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::Stop(_)))
            .count();
        assert_eq!(stops, 4, "each owner was retired exactly once");
    }

    #[test]
    fn state_watch_starts_current_and_publishes_owned_transitions() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let mut states = core.borrow().subscribe_state();

        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Stopped
        );
        assert!(!states.has_changed().unwrap());

        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 71))
            .unwrap();
        let generation = request.generation();
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Resolving {
                generation,
                channel_key: first_key(),
            }
        );

        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 71)), events_for(&core))
            .unwrap();
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Connecting {
                generation,
                channel_key: first_key(),
            }
        );

        control.emit(generation, PipelineEvent::Buffering(37));
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Buffering {
                generation,
                channel_key: first_key(),
                percent: 37,
            }
        );

        control.emit(generation, PipelineEvent::Playing);
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Playing {
                generation,
                channel_key: first_key(),
            }
        );

        core.borrow_mut().stop().unwrap();
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Stopped
        );
        core.borrow_mut().stop().unwrap();
        assert!(!states.has_changed().unwrap());

        core.borrow_mut().shut_down().unwrap();
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::ShutDown
        );
        core.borrow_mut().shut_down().unwrap();
        assert!(!states.has_changed().unwrap());
    }

    #[test]
    fn queued_state_watch_ignores_stale_generation_events() {
        let main_context = gst::glib::MainContext::new();
        let _owner = main_context.acquire().unwrap();
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));

        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 72))
            .unwrap();
        let first_generation = first.generation();
        core.borrow_mut()
            .complete_tune(
                first,
                Ok(handoff(&first_key(), 72)),
                queued_events_for(&main_context, &core),
            )
            .unwrap();

        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 72))
            .unwrap();
        let second_generation = second.generation();
        core.borrow_mut()
            .complete_tune(
                second,
                Ok(handoff(&second_key(), 72)),
                queued_events_for(&main_context, &core),
            )
            .unwrap();
        let mut states = core.borrow().subscribe_state();
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Connecting {
                generation: second_generation,
                channel_key: second_key(),
            }
        );

        control.emit(
            first_generation,
            PipelineEvent::Error(PlaybackPipelineFailure::Internal),
        );
        let stale_drained = Rc::new(Cell::new(false));
        let stale_drained_task = Rc::clone(&stale_drained);
        queue_main_context_work(&main_context, move || {
            stale_drained_task.set(true);
            true
        });
        drive_context_until(&main_context, || stale_drained.get());
        assert!(!states.has_changed().unwrap());
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Connecting {
                generation: second_generation,
                channel_key: second_key(),
            }
        );

        control.emit(second_generation, PipelineEvent::Buffering(48));
        drive_context_until(&main_context, || {
            matches!(
                core.borrow().state(),
                PlaybackSessionState::Buffering {
                    generation,
                    percent: 48,
                    ..
                } if *generation == second_generation
            )
        });
        assert_eq!(
            states.borrow_and_update().clone(),
            PlaybackSessionState::Buffering {
                generation: second_generation,
                channel_key: second_key(),
                percent: 48,
            }
        );
    }

    #[test]
    fn synchronous_backend_events_are_deferred_without_overwriting_stop() {
        let main_context = gst::glib::MainContext::new();
        let _owner = main_context.acquire().unwrap();
        let control = FakeControl::default();
        control.0.borrow_mut().event_during_start = Some(PipelineEvent::Playing);
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 9))
            .unwrap();
        let generation = request.generation();

        core.borrow_mut()
            .complete_tune(
                request,
                Ok(handoff(&first_key(), 9)),
                queued_events_for(&main_context, &core),
            )
            .unwrap();
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Connecting {
                generation,
                channel_key: first_key(),
            }
        );
        drive_context_until(&main_context, || {
            matches!(core.borrow().state(), PlaybackSessionState::Playing { .. })
        });

        control.0.borrow_mut().event_during_stop =
            Some(PipelineEvent::Error(PlaybackPipelineFailure::Internal));
        core.borrow_mut().stop().unwrap();
        while main_context.pending() {
            main_context.iteration(false);
        }
        assert_eq!(core.borrow().state(), &PlaybackSessionState::Stopped);
        assert_eq!(
            control.calls(),
            vec![Call::Start(generation, first_key()), Call::Stop(0)]
        );
    }

    #[test]
    fn late_predecessor_bus_events_cannot_settle_the_successor() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 4))
            .unwrap();
        let first_generation = first.generation();
        core.borrow_mut()
            .complete_tune(first, Ok(handoff(&first_key(), 4)), events_for(&core))
            .unwrap();
        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 4))
            .unwrap();
        let second_generation = second.generation();
        core.borrow_mut()
            .complete_tune(second, Ok(handoff(&second_key(), 4)), events_for(&core))
            .unwrap();

        control.emit(
            first_generation,
            PipelineEvent::Error(PlaybackPipelineFailure::Internal),
        );
        control.emit(first_generation, PipelineEvent::EndOfStream);
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Connecting {
                generation: second_generation,
                channel_key: second_key(),
            }
        );
        control.emit(second_generation, PipelineEvent::Playing);
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Playing {
                generation: second_generation,
                channel_key: second_key(),
            }
        );
    }

    #[test]
    fn stop_shutdown_and_drop_retire_each_pipeline_once() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let first = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 1))
            .unwrap();
        core.borrow_mut()
            .complete_tune(first, Ok(handoff(&first_key(), 1)), events_for(&core))
            .unwrap();
        core.borrow_mut().stop().unwrap();
        core.borrow_mut().stop().unwrap();

        let second = core
            .borrow_mut()
            .begin_tune(selection(&second_key(), 1))
            .unwrap();
        core.borrow_mut()
            .complete_tune(second, Ok(handoff(&second_key(), 1)), events_for(&core))
            .unwrap();
        core.borrow_mut().shut_down().unwrap();
        core.borrow_mut().shut_down().unwrap();
        drop(core);

        assert_eq!(
            control.calls(),
            vec![
                Call::Start(TuneGeneration(1), first_key()),
                Call::Stop(0),
                Call::Start(TuneGeneration(4), second_key()),
                Call::Stop(1),
            ]
        );
    }

    #[test]
    fn dropping_an_active_owner_retires_its_exact_pipeline() {
        let control = FakeControl::default();
        {
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            let request = core
                .borrow_mut()
                .begin_tune(selection(&first_key(), 1))
                .unwrap();
            core.borrow_mut()
                .complete_tune(request, Ok(handoff(&first_key(), 1)), events_for(&core))
                .unwrap();
        }

        assert_eq!(
            control.calls(),
            vec![Call::Start(TuneGeneration(1), first_key()), Call::Stop(0),]
        );
    }

    #[test]
    fn buffering_is_generation_scoped_and_clamped() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 8))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 8)), events_for(&core))
            .unwrap();

        core.borrow_mut().handle_event(
            TuneGeneration(generation.get() + 1),
            PipelineEvent::Buffering(7),
        );
        assert!(matches!(
            core.borrow().state(),
            PlaybackSessionState::Connecting { .. }
        ));
        control.emit(generation, PipelineEvent::Buffering(u8::MAX));
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Buffering {
                generation,
                channel_key: first_key(),
                percent: 100,
            }
        );
    }

    #[test]
    fn terminal_events_settle_the_current_owner_once() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 8))
            .unwrap();
        let generation = request.generation();
        core.borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 8)), events_for(&core))
            .unwrap();

        control.emit(
            generation,
            PipelineEvent::Error(PlaybackPipelineFailure::Internal),
        );
        control.emit(generation, PipelineEvent::EndOfStream);
        assert_eq!(
            control
                .calls()
                .iter()
                .filter(|call| **call == Call::Stop(0))
                .count(),
            1
        );
        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Failed {
                generation,
                channel_key: first_key(),
                failure: PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Internal),
            }
        );
    }

    #[test]
    fn audio_settings_survive_error_and_end_of_stream_retirement() {
        for terminal in [
            PipelineEvent::Error(PlaybackPipelineFailure::Internal),
            PipelineEvent::EndOfStream,
        ] {
            let control = FakeControl::default();
            let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
            core.borrow_mut().set_volume(0.45).unwrap();
            core.borrow_mut().set_muted(true).unwrap();
            let first = core
                .borrow_mut()
                .begin_tune(selection(&first_key(), 51))
                .unwrap();
            let first_generation = first.generation();
            core.borrow_mut()
                .complete_tune(first, Ok(handoff(&first_key(), 51)), events_for(&core))
                .unwrap();
            control.emit(first_generation, terminal);

            assert_eq!(
                core.borrow().audio_state(),
                PlaybackAudioState {
                    volume: 0.45,
                    muted: true,
                }
            );
            let successor = core
                .borrow_mut()
                .begin_tune(selection(&second_key(), 51))
                .unwrap();
            let successor_generation = successor.generation();
            core.borrow_mut()
                .complete_tune(successor, Ok(handoff(&second_key(), 51)), events_for(&core))
                .unwrap();
            assert_eq!(
                control.0.borrow().start_audio.get(&successor_generation),
                Some(&PlaybackAudioState {
                    volume: 0.45,
                    muted: true,
                })
            );
        }
    }

    #[test]
    fn the_end_of_a_live_stream_is_offline_rather_than_stop() {
        let output = tune_timing::tests::capture(|| {
            for fail_stop in [false, true] {
                let control = FakeControl::default();
                let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
                let mut states = core.borrow().subscribe_state();
                let request = core
                    .borrow_mut()
                    .begin_tune(selection(&first_key(), 61))
                    .unwrap();
                let generation = request.generation();
                core.borrow_mut()
                    .complete_tune(request, Ok(handoff(&first_key(), 61)), events_for(&core))
                    .unwrap();
                control.emit(generation, PipelineEvent::StreamStarted);
                control.emit(generation, PipelineEvent::Playing);
                control.0.borrow_mut().fail_stop = fail_stop;

                control.emit(generation, PipelineEvent::EndOfStream);
                let failure = if fail_stop {
                    PlaybackSessionFailure::PipelineTeardown
                } else {
                    PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Offline)
                };
                assert_eq!(
                    states.borrow_and_update().clone(),
                    PlaybackSessionState::Failed {
                        generation,
                        channel_key: first_key(),
                        failure,
                    }
                );
                // The retired or quarantined owner ignores a repeated end.
                control.emit(generation, PipelineEvent::EndOfStream);
                assert!(!states.has_changed().unwrap());
                assert_eq!(
                    control.calls(),
                    vec![
                        Call::Start(generation, first_key()),
                        Call::Play(0),
                        Call::Stop(0)
                    ]
                );
                assert_eq!(core.borrow().active.is_some(), fail_stop);
            }
        });
        assert_eq!(output.matches("outcome=\"failed\"").count(), 2, "{output}");
        assert!(!output.contains("outcome=\"stopped\""), "{output}");
    }

    /// The production backend with a display-free `fakesink` for video. The
    /// runtime is initialized while the test briefly owns the default main
    /// context; the decoder-selection lock behind `_decoders` serializes that
    /// ownership and the runtime's decoder rank change with every other such
    /// test. The bus watch then runs on `main_context`, which the calling test
    /// owns and iterates.
    fn headless_backend(
        main_context: &gst::glib::MainContext,
        _decoders: &DecoderRankGuard,
    ) -> GstreamerBackend {
        let runtime = {
            let default_context = gst::glib::MainContext::default();
            let _owner = default_context
                .acquire()
                .expect("no other unit test owns the default main context");
            PlaybackRuntime::initialize().expect("initialize the playback runtime")
        };
        GstreamerBackend {
            _runtime: runtime,
            main_context: main_context.clone(),
            sinks: PipelineSinks::Headless {
                video: "fakesink",
                audio: None,
            },
        }
    }

    /// Iterate `main_context` until `until` holds for the published session
    /// state, collecting every state seen on the way.
    fn pump_until(
        main_context: &gst::glib::MainContext,
        states: &mut watch::Receiver<PlaybackSessionState>,
        published: &mut Vec<PlaybackSessionState>,
        until: impl Fn(&PlaybackSessionState) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if states.has_changed().unwrap() {
                published.push(states.borrow_and_update().clone());
            }
            if until(&states.borrow()) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the session must settle within the bound: {published:?}"
            );
            if !main_context.iteration(false) {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// A live tuner stream never ends, so a body that ends cleanly after data
    /// must fail as offline instead of settling like Stop. The production
    /// backend, with a display-free video sink in place of the GTK one, drives
    /// a real `playbin3` through the PAUSED hold, its bus watch, the media
    /// observer and tune timing: the finite fixture's frames render first,
    /// then its end retires the exact owner, joining the transport, and
    /// reports the failure.
    #[test]
    fn playbin3_paused_hold_reports_a_clean_end_after_data_as_offline() {
        gst::init().expect("initialize GStreamer");
        assert!(
            mpeg2_decoder_available(),
            "the clean-end regression requires an MPEG-2 decoder"
        );
        let decoders = prefer_software_mpeg2_decoders();
        let main_context = gst::glib::MainContext::new();
        let _owner = main_context.acquire().unwrap();
        let server = FixtureStreamServer::start(fixture_response(), StreamBehavior::Close);
        let core = Rc::new(RefCell::new(SessionCore::new(headless_backend(
            &main_context,
            &decoders,
        ))));
        let mut states = core.borrow().subscribe_state();
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 81))
            .unwrap();
        let generation = request.generation();
        let handoff = StreamHandoff::test_fixture(
            first_key(),
            OperationGeneration::new(81),
            &server.stream_url(),
        );
        // Record each event the production bus watch reduces, with the frames
        // the sink had rendered by then, before the session handles it.
        let video_sink = Rc::new(RefCell::new(None::<gst::Element>));
        let reduced = Rc::new(RefCell::new(Vec::new()));
        let events: EventSink = {
            let forward = queued_events_for(&main_context, &core);
            let video_sink = Rc::clone(&video_sink);
            let reduced = Rc::clone(&reduced);
            Rc::new(move |event_generation, event| {
                let rendered = video_sink.borrow().as_ref().map_or(0, rendered_buffers);
                reduced.borrow_mut().push((event, rendered));
                forward(event_generation, event);
            })
        };

        let mut published = Vec::new();
        let mut playbin = None;
        let output = tune_timing::tests::capture(|| {
            assert_eq!(
                core.borrow_mut()
                    .complete_tune(request, Ok(handoff), events),
                Ok(TuneCompletion::Applied)
            );
            let pipeline = {
                let core = core.borrow();
                let active = &core.active.as_ref().expect("an applied tune").pipeline;
                assert!(
                    active.paintable.is_none(),
                    "a display-free sink has no paintable to publish"
                );
                active.pipeline.clone()
            };
            assert_eq!(pipeline.state(gst::ClockTime::ZERO).1, gst::State::Paused);
            assert!(!pipeline.property::<bool>(PLAYBIN_MUTE_PROPERTY));
            *video_sink.borrow_mut() = Some(pipeline.property::<gst::Element>("video-sink"));
            playbin = Some(pipeline);
            pump_until(&main_context, &mut states, &mut published, |state| {
                matches!(
                    state,
                    PlaybackSessionState::Failed { .. } | PlaybackSessionState::Stopped
                )
            });
        });
        let playbin = playbin.unwrap();
        let reduced = reduced.borrow();

        assert_eq!(
            core.borrow().state(),
            &PlaybackSessionState::Failed {
                generation,
                channel_key: first_key(),
                failure: PlaybackSessionFailure::Pipeline(PlaybackPipelineFailure::Offline),
            }
        );
        assert!(
            reduced
                .iter()
                .any(|(event, _)| *event == PipelineEvent::StreamStarted),
            "{reduced:?}"
        );
        let rendered_at_end = reduced.last().and_then(|(event, rendered)| {
            (*event == PipelineEvent::EndOfStream).then_some(*rendered)
        });
        assert!(
            published.iter().any(|state| matches!(
                state,
                PlaybackSessionState::Playing { generation: playing, .. } if *playing == generation
            )),
            "{published:?}"
        );
        assert!(!published.contains(&PlaybackSessionState::Stopped));
        assert!(
            rendered_at_end.is_some_and(|frames| frames >= 2),
            "the buffered frames must play out before the failure: {reduced:?}"
        );
        assert!(core.borrow().active.is_none(), "the end retires the owner");
        assert!(!core.borrow().teardown_failed, "the transport must join");
        assert_eq!(playbin.state(gst::ClockTime::ZERO).1, gst::State::Null);
        assert!(
            playbin.property::<bool>(PLAYBIN_MUTE_PROPERTY),
            "teardown silences the stream before NULL"
        );
        assert!(server.request(Duration::from_secs(3)).is_some());
        // The media observer timed the real decoder's output and the
        // display-free sink, and nothing claimed a paintable that does not
        // exist or a frame that nothing painted.
        assert!(
            output.contains("phase=\"video_decoder_output\""),
            "{output}"
        );
        assert!(output.contains("phase=\"video_sink_buffer\""), "{output}");
        assert!(!output.contains("video_paintable_invalidated"), "{output}");
        assert!(!output.contains("video_frame_presented"), "{output}");
        assert!(!output.contains("audio_decoder_output"), "{output}");
        assert!(output.contains("outcome=\"failed\""), "{output}");
    }

    /// Stop on a stream that stays open, through the public session API, as
    /// the live-hardware proofs drive it: the production session with
    /// display-free video and audio sinks reaches PLAYING through the
    /// PAUSED hold, reports no paintable, applies audio changes to its real
    /// pipeline, and Stop silences it, settles it to `NULL`, joins the
    /// transport, and closes the device connection.
    #[test]
    fn playbin3_paused_hold_plays_an_open_stream_until_stop_releases_it() {
        gst::init().expect("initialize GStreamer");
        assert!(
            mpeg2_decoder_available(),
            "the stop regression requires an MPEG-2 decoder"
        );
        // The decoder-selection lock also serializes default-context owners.
        let _decoders = prefer_software_mpeg2_decoders();
        let main_context = gst::glib::MainContext::default();
        let _owner = main_context
            .acquire()
            .expect("no other unit test owns the default main context");
        let session = PlaybackSession::headless(
            PlaybackRuntime::initialize().expect("initialize the playback runtime"),
            "fakesink",
            Some("fakesink"),
        );
        let server = FixtureStreamServer::start(
            http_response(
                "200 OK",
                &[("Content-Type", "video/mpeg".to_owned())],
                FIXTURE_BYTES,
            ),
            StreamBehavior::Hold,
        );
        let mut states = session.subscribe_state().unwrap();
        let request = session.begin_tune(selection(&first_key(), 82)).unwrap();
        let generation = request.generation();
        let handoff = StreamHandoff::test_fixture(
            first_key(),
            OperationGeneration::new(82),
            &server.stream_url(),
        );
        assert_eq!(
            session.complete_tune(request, Ok(handoff)),
            Ok(TuneCompletion::Applied)
        );
        let playbin = session.active_pipeline().expect("an applied tune");
        assert_eq!(playbin.state(gst::ClockTime::ZERO).1, gst::State::Paused);
        for property in ["video-sink", "audio-sink"] {
            let sink = playbin.property::<gst::Element>(property);
            assert_eq!(
                sink.factory().map(|factory| factory.name().to_string()),
                Some(String::from("fakesink")),
                "{property}"
            );
        }
        assert_eq!(
            session.paintable(),
            Ok(None),
            "a display-free sink has no paintable"
        );

        let mut published = Vec::new();
        pump_until(&main_context, &mut states, &mut published, |state| {
            !matches!(
                state,
                PlaybackSessionState::Connecting { .. } | PlaybackSessionState::Buffering { .. }
            )
        });
        assert_eq!(
            session.state(),
            Ok(PlaybackSessionState::Playing {
                generation,
                channel_key: first_key(),
            })
        );
        assert_eq!(playbin.state(gst::ClockTime::ZERO).1, gst::State::Playing);
        assert_eq!(session.paintable(), Ok(None));

        session.set_volume(0.25).unwrap();
        session.set_muted(true).unwrap();
        assert_eq!(
            playbin.property::<f64>(PLAYBIN_VOLUME_PROPERTY),
            playback_gain(0.25)
        );
        assert!(playbin.property::<bool>(PLAYBIN_MUTE_PROPERTY));
        session.set_muted(false).unwrap();
        assert!(!playbin.property::<bool>(PLAYBIN_MUTE_PROPERTY));

        assert_eq!(session.stop(), Ok(()));
        assert_eq!(session.state(), Ok(PlaybackSessionState::Stopped));
        assert!(session.active_pipeline().is_none());
        assert_eq!(playbin.state(gst::ClockTime::ZERO).1, gst::State::Null);
        assert!(
            playbin.property::<bool>(PLAYBIN_MUTE_PROPERTY),
            "Stop silences the stream before NULL"
        );
        assert!(
            !session.audio_state().unwrap().is_muted(),
            "the fail-safe mute is not the user's mute preference"
        );
        assert!(server.request(Duration::from_secs(3)).is_some());
        assert!(
            server.client_disconnected_within(Duration::from_secs(5)),
            "Stop must close the device connection"
        );
        assert_eq!(session.shut_down(), Ok(()));
    }

    #[test]
    fn mismatched_handoff_fails_without_constructing_a_pipeline() {
        let control = FakeControl::default();
        let core = Rc::new(RefCell::new(SessionCore::new(control.backend())));
        let request = core
            .borrow_mut()
            .begin_tune(selection(&first_key(), 2))
            .unwrap();

        assert_eq!(
            core.borrow_mut().complete_tune(
                request,
                Ok(handoff(&second_key(), 2)),
                events_for(&core),
            ),
            Err(PlaybackSessionFailure::HandoffMismatch)
        );
        assert!(control.calls().is_empty());
    }

    #[test]
    fn generation_exhaustion_is_terminal_and_retires_the_owner() {
        let control = FakeControl::default();
        let mut core = SessionCore::new(control.backend());
        core.generation = TuneGeneration(u64::MAX - 1);
        let request = core.begin_tune(selection(&first_key(), 6)).unwrap();
        let isolated = Rc::new(RefCell::new(core));
        isolated
            .borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 6)), events_for(&isolated))
            .unwrap();

        assert!(matches!(
            isolated
                .borrow_mut()
                .begin_tune(selection(&second_key(), 6)),
            Err(PlaybackSessionFailure::GenerationExhausted)
        ));
        assert_eq!(
            isolated.borrow().state(),
            &PlaybackSessionState::Failed {
                generation: TuneGeneration(u64::MAX),
                channel_key: second_key(),
                failure: PlaybackSessionFailure::GenerationExhausted,
            }
        );
        assert_eq!(
            control.calls(),
            vec![
                Call::Start(TuneGeneration(u64::MAX), first_key()),
                Call::Stop(0),
            ]
        );
    }

    #[test]
    fn same_generation_events_cannot_overwrite_failed_exhausted_teardown() {
        let control = FakeControl::default();
        let mut core = SessionCore::new(control.backend());
        core.generation = TuneGeneration(u64::MAX - 1);
        let request = core.begin_tune(selection(&first_key(), 6)).unwrap();
        let generation = request.generation();
        let isolated = Rc::new(RefCell::new(core));
        isolated
            .borrow_mut()
            .complete_tune(request, Ok(handoff(&first_key(), 6)), events_for(&isolated))
            .unwrap();
        control.0.borrow_mut().fail_stop = true;

        assert!(matches!(
            isolated
                .borrow_mut()
                .begin_tune(selection(&second_key(), 6)),
            Err(PlaybackSessionFailure::PipelineTeardown)
        ));
        let poisoned = isolated.borrow().state().clone();
        control.emit(generation, PipelineEvent::Playing);
        control.emit(
            generation,
            PipelineEvent::Error(PlaybackPipelineFailure::Internal),
        );
        assert_eq!(isolated.borrow().state(), &poisoned);
        assert_eq!(
            control.calls(),
            vec![
                Call::Start(TuneGeneration(u64::MAX), first_key()),
                Call::Stop(0),
            ]
        );
    }
}
