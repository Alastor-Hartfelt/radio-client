//! Short original synthesized cues for the isolated preview. These are not
//! Minecraft samples, positional audio, or a complete game sound registry.

use std::f32::consts::TAU;

pub const SAMPLE_RATE: u32 = 22_050;
pub const MAX_SINGLE_GAIN: f32 = 0.22;
const MIN_PLAYBACK_RATE: f32 = 0.5;
const MAX_PLAYBACK_RATE: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewCue {
    StoneBreak,
    GrassPlace,
    PigAmbient,
}

/// Match explicit names only; numeric registry positions belong to the caller.
/// A custom namespace or an unknown cue must not play a substitute.
pub fn cue_for_key(key: &str) -> Option<PreviewCue> {
    match key {
        "minecraft:block.stone.break" => Some(PreviewCue::StoneBreak),
        "minecraft:block.grass.place" => Some(PreviewCue::GrassPlace),
        "minecraft:entity.pig.ambient" => Some(PreviewCue::PigAmbient),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackParams {
    gain: f32,
    rate: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackParamsError {
    InvalidVolume,
    InvalidPitch,
}

impl PlaybackParams {
    pub fn new(volume: f32, pitch: f32) -> Result<Self, PlaybackParamsError> {
        if !volume.is_finite() || volume < 0.0 {
            return Err(PlaybackParamsError::InvalidVolume);
        }
        if !pitch.is_finite() || pitch < 0.0 {
            return Err(PlaybackParamsError::InvalidPitch);
        }
        Ok(Self {
            gain: volume.min(1.0) * MAX_SINGLE_GAIN,
            rate: pitch.clamp(MIN_PLAYBACK_RATE, MAX_PLAYBACK_RATE),
        })
    }

    pub fn gain(self) -> f32 {
        self.gain
    }

    pub fn rate(self) -> f32 {
        self.rate
    }
}

/// Deterministic mono PCM at SAMPLE_RATE. No file, asset, or network access.
pub fn synthesize(cue: PreviewCue) -> Vec<f32> {
    let (duration_ms, attack_ms, release_ms, start_hz, end_hz, seed) = match cue {
        PreviewCue::StoneBreak => (116, 4, 85, 580.0, 185.0, 0x2cb9_813b),
        PreviewCue::GrassPlace => (78, 6, 50, 235.0, 128.0, 0x548e_3a1d),
        PreviewCue::PigAmbient => (220, 13, 128, 162.0, 113.0, 0xe3a8_12d5),
    };
    let frames = (SAMPLE_RATE * duration_ms / 1000) as usize;
    let attack = SAMPLE_RATE as f32 * attack_ms as f32 / 1000.0;
    let release = SAMPLE_RATE as f32 * release_ms as f32 / 1000.0;
    let mut state = seed;
    let mut low_noise = 0.0;
    let mut phase = 0.0;
    let mut samples = Vec::with_capacity(frames);
    for i in 0..frames {
        let t = i as f32 / (frames - 1) as f32;
        let frequency = start_hz + (end_hz - start_hz) * t;
        phase += TAU * frequency / SAMPLE_RATE as f32;
        let noise = next_noise(&mut state);
        low_noise += (noise - low_noise) * 0.19;
        let envelope = smooth((i as f32 / attack).min(1.0))
            * smooth(((frames - 1 - i) as f32 / release).min(1.0));
        let signal = match cue {
            PreviewCue::StoneBreak => {
                0.48 * noise + 0.24 * (phase * 1.9).sin() + 0.19 * phase.sin()
            }
            PreviewCue::GrassPlace => 0.59 * low_noise + 0.26 * phase.sin(),
            PreviewCue::PigAmbient => {
                let flutter = 0.82 + 0.18 * (TAU * 11.0 * i as f32 / SAMPLE_RATE as f32).sin();
                flutter * (0.47 * phase.sin() + 0.25 * (phase * 2.0).sin() + 0.11 * low_noise)
            }
        };
        samples.push(signal * envelope);
    }
    samples
}

fn smooth(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

fn next_noise(state: &mut u32) -> f32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    (*state >> 8) as f32 * (2.0 / 16_777_215.0) - 1.0
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use super::{synthesize, PlaybackParams, PlaybackParamsError, PreviewCue, SAMPLE_RATE};
    use js_sys::Promise;
    use wasm_bindgen::JsValue;
    use web_sys::{
        AudioBuffer, AudioBufferSourceNode, AudioContext, AudioContextState,
        AudioScheduledSourceNode, Event, GainNode,
    };

    const MAX_VOICES: usize = 4;
    const MIN_START_GAP_SECONDS: f64 = 0.055;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum AudioState {
        Disabled,
        Locked,
        Ready,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PlayOutcome {
        Played,
        Disabled,
        Locked,
        Muted,
        RateLimited,
    }

    #[derive(Debug)]
    pub enum PlayError {
        InvalidParams(PlaybackParamsError),
        Browser(JsValue),
    }

    impl From<JsValue> for PlayError {
        fn from(value: JsValue) -> Self {
            Self::Browser(value)
        }
    }

    struct Voice {
        source: AudioBufferSourceNode,
        gain: GainNode,
        ends_at: f64,
    }

    impl Voice {
        fn disconnect(&self) {
            let _ = self.source.disconnect();
            let _ = self.gain.disconnect();
        }
    }

    /// No browser API is called by Default or while disabled. An owner can
    /// bind enable_from_gesture to an explicit Enable sound button.
    #[derive(Default)]
    pub struct PreviewAudio {
        context: Option<AudioContext>,
        buffers: [Option<AudioBuffer>; 3],
        voices: Vec<Voice>,
        last_start: Option<f64>,
    }

    impl PreviewAudio {
        pub fn state(&self) -> AudioState {
            match self.context.as_ref().map(AudioContext::state) {
                None => AudioState::Disabled,
                Some(AudioContextState::Running) => AudioState::Ready,
                Some(_) => AudioState::Locked,
            }
        }

        /// Call synchronously from a trusted click or keydown, before awaiting
        /// any other work. The returned promise reports resume; browsers can
        /// still prevent playback, so inspect state() before issuing a cue.
        pub fn enable_from_gesture(&mut self, event: &Event) -> Result<Promise, JsValue> {
            if !event.is_trusted() || !matches!(event.type_().as_str(), "click" | "keydown") {
                return Err(JsValue::from_str(
                    "Sound requires a trusted enable gesture.",
                ));
            }
            if self
                .context
                .as_ref()
                .is_some_and(|ctx| ctx.state() == AudioContextState::Closed)
            {
                self.clear_voice_state();
                self.context = None;
            }
            if self.context.is_none() {
                self.context = Some(AudioContext::new()?);
            }
            self.context
                .as_ref()
                .expect("audio context initialized")
                .resume()
        }

        /// Stop and detach active voices, release buffers and close the context.
        /// Callers may observe/await the optional browser close promise.
        pub fn disable(&mut self) -> Result<Option<Promise>, JsValue> {
            self.clear_voice_state();
            self.context
                .take()
                .map(|context| context.close())
                .transpose()
        }

        /// No queued cues: events that arrive while disabled, locked, or rate
        /// limited are discarded instead of playing later in a burst.
        pub fn play(
            &mut self,
            cue: PreviewCue,
            volume: f32,
            pitch: f32,
        ) -> Result<PlayOutcome, PlayError> {
            match self.state() {
                AudioState::Disabled => return Ok(PlayOutcome::Disabled),
                AudioState::Locked => return Ok(PlayOutcome::Locked),
                AudioState::Ready => {}
            }
            let params = PlaybackParams::new(volume, pitch).map_err(PlayError::InvalidParams)?;
            if params.gain() == 0.0 {
                return Ok(PlayOutcome::Muted);
            }
            let context = self.context.as_ref().expect("ready audio context");
            let now = context.current_time();
            self.voices.retain(|voice| {
                if now >= voice.ends_at {
                    voice.disconnect();
                    false
                } else {
                    true
                }
            });
            if self.voices.len() >= MAX_VOICES
                || self
                    .last_start
                    .is_some_and(|last| now - last < MIN_START_GAP_SECONDS)
            {
                return Ok(PlayOutcome::RateLimited);
            }

            let index = match cue {
                PreviewCue::StoneBreak => 0,
                PreviewCue::GrassPlace => 1,
                PreviewCue::PigAmbient => 2,
            };
            if self.buffers[index].is_none() {
                let samples = synthesize(cue);
                let buffer = context.create_buffer(1, samples.len() as u32, SAMPLE_RATE as f32)?;
                buffer.copy_to_channel(&samples, 0)?;
                self.buffers[index] = Some(buffer);
            }
            let buffer = self.buffers[index]
                .as_ref()
                .expect("preview buffer initialized");
            let source = context.create_buffer_source()?;
            let gain = context.create_gain()?;
            source.set_buffer(Some(buffer));
            source.playback_rate().set_value(params.rate());
            gain.gain().set_value(params.gain());
            let voice = Voice {
                source,
                gain,
                ends_at: now + buffer.duration() / f64::from(params.rate()) + 0.025,
            };
            let start = (|| -> Result<(), JsValue> {
                voice.source.connect_with_audio_node(&voice.gain)?;
                voice.gain.connect_with_audio_node(&context.destination())?;
                voice.source.start()
            })();
            if let Err(error) = start {
                voice.disconnect();
                return Err(error.into());
            }
            self.last_start = Some(now);
            self.voices.push(voice);
            Ok(PlayOutcome::Played)
        }

        fn clear_voice_state(&mut self) {
            for voice in self.voices.drain(..) {
                let _ = AudioScheduledSourceNode::stop(&voice.source);
                voice.disconnect();
            }
            self.buffers = Default::default();
            self.last_start = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_names_only_no_numeric_assumptions_or_namespace_fallback() {
        for (key, cue) in [
            ("minecraft:block.stone.break", PreviewCue::StoneBreak),
            ("minecraft:block.grass.place", PreviewCue::GrassPlace),
            ("minecraft:entity.pig.ambient", PreviewCue::PigAmbient),
        ] {
            assert_eq!(cue_for_key(key), Some(cue));
        }
        for key in [
            "block.stone.break",
            "custom:block.stone.break",
            "minecraft:entity.pig.hurt",
            "0",
            "",
        ] {
            assert_eq!(cue_for_key(key), None);
        }
    }

    #[test]
    fn synth_is_audible_candidate_bounded_and_soft_at_both_edges() {
        let mut lengths = Vec::new();
        for (cue, milliseconds) in [
            (PreviewCue::StoneBreak, 116),
            (PreviewCue::GrassPlace, 78),
            (PreviewCue::PigAmbient, 220),
        ] {
            let samples = synthesize(cue);
            let length = samples.len();
            lengths.push(length);
            assert_eq!(length, (SAMPLE_RATE * milliseconds / 1000) as usize);
            assert_eq!(
                samples,
                synthesize(cue),
                "procedural PCM must be reproducible"
            );
            assert!(samples
                .iter()
                .all(|sample| sample.is_finite() && sample.abs() < 1.0));
            assert_eq!(samples[0], 0.0);
            assert_eq!(samples[length - 1], 0.0);
            assert!(samples[1].abs() < 0.01);
            assert!(samples[length - 2].abs() < 0.01);
            let rms = (samples.iter().map(|v| v * v).sum::<f32>() / length as f32).sqrt();
            assert!(rms > 0.02 && rms < 0.5, "unexpected signal energy: {rms}");
        }
        lengths.sort_unstable();
        lengths.dedup();
        assert_eq!(lengths.len(), 3);
    }

    #[test]
    fn hostile_parameters_never_produce_nonfinite_or_loud_playback() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.01] {
            assert_eq!(
                PlaybackParams::new(bad, 1.0),
                Err(PlaybackParamsError::InvalidVolume)
            );
            assert_eq!(
                PlaybackParams::new(1.0, bad),
                Err(PlaybackParamsError::InvalidPitch)
            );
        }
        let loud = PlaybackParams::new(f32::MAX, f32::MAX).unwrap();
        assert_eq!(loud.gain(), MAX_SINGLE_GAIN);
        assert_eq!(loud.rate(), MAX_PLAYBACK_RATE);
        let quiet = PlaybackParams::new(0.0, 0.0).unwrap();
        assert_eq!(quiet.gain(), 0.0);
        assert_eq!(quiet.rate(), MIN_PLAYBACK_RATE);
        assert!(MAX_SINGLE_GAIN * 4.0 < 1.0);
    }
}
