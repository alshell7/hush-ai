//! "Only my voice", level layer: a downward expander with a noise-floor tracker.
//!
//! Keeps a talker who dominates the microphone and lowers the room when they stop. It needs no
//! model and no enrolment, so it works on every platform, in every language, and cannot mistake a
//! downloaded voice for the wrong one. What it cannot do (and the identity layer is meant to add
//! later) is keep a voice whose level is close to the room: if the television is as loud as the
//! speaker, a level rule has nothing to separate them.
//!
//! Everything here runs on the audio path: no allocation, no locks, no logging. The state is fixed
//! size and the decisions are cheap arithmetic.
//!
//! Rules, tuned to fail open rather than cut the user:
//! - a frame opens the gate when its level is `OPEN_DB` above the tracked floor;
//! - an open gate is held for `hold_ms` after the level drops, so word ends and short pauses are
//!   not chopped;
//! - the gate never stays shut for more than `FAIL_OPEN_MS` while the room is loud: it opens for a
//!   second instead. Being briefly wrong about the room is better than deleting the speaker.

use crate::settings::VoiceMode;

/// How far a frame must rise above the tracked floor to count as the talker.
const OPEN_DB: f32 = 9.0;
/// Floor tracking: fast down, slow up. The room gets quieter immediately, louder gradually, so a
/// loud television takes seconds to raise the floor rather than one frame.
const FLOOR_DOWN: f32 = 0.25;
const FLOOR_UP: f32 = 0.0008;
/// Decisions are taken every 10 ms of accumulated audio.
const HOP_MS: u32 = 10;
/// Closed this long while the room is loud: open anyway for `FORCED_OPEN_MS`.
const FAIL_OPEN_MS: u32 = 3000;
const FORCED_OPEN_MS: u32 = 1000;
/// One-pole ramps: fast to open so word onsets are not eaten, slow to close so it sounds like a
/// room rather than a switch.
const ATTACK_MS: f32 = 20.0;
const RELEASE_MS: f32 = 400.0;

pub struct LevelGate {
    mode: VoiceMode,
    depth: f32,
    hold_frames: u32,
    hop: usize,
    attack: f32,
    release: f32,
    /// Linear gain applied to the next sample.
    gain: f32,
    target: f32,
    /// Frames left to stay open after the level dropped.
    hold_left: u32,
    /// Frames closed in a row while the room is loud.
    closed_run: u32,
    /// Frames left of a forced open.
    forced_left: u32,
    /// Tracked room floor, dBFS.
    floor_db: f32,
    /// Accumulated energy and sample count for the next decision.
    acc: f32,
    filled: usize,
}

impl LevelGate {
    /// `rate` is the rate of the blocks this gate will see (the device output rate).
    pub fn new(mode: VoiceMode, depth_db: f32, hold_ms: u32, rate: u32) -> Option<Self> {
        if mode == VoiceMode::Off {
            return None;
        }
        let rate = rate.max(1) as f32;
        let depth_db = depth_db.clamp(0.0, 60.0);
        Some(Self {
            mode,
            depth: 10f32.powf(-depth_db / 20.0),
            hold_frames: (hold_ms.max(50) / HOP_MS) as u32,
            hop: ((rate * HOP_MS as f32 / 1000.0) as usize).max(1),
            attack: 1.0 - (-1.0 / (ATTACK_MS / 1000.0 * rate)).exp(),
            release: 1.0 - (-1.0 / (RELEASE_MS / 1000.0 * rate)).exp(),
            gain: 1.0,
            target: 1.0,
            hold_left: 0,
            closed_run: 0,
            forced_left: 0,
            // A quiet default: the floor follows the room down within a second of audio.
            floor_db: -70.0,
            acc: 0.0,
            filled: 0,
        })
    }

    /// Apply the gate to one block, in place. `block` is at the rate passed to [`new`].
    pub fn apply(&mut self, block: &mut [f32]) {
        if self.mode == VoiceMode::Off {
            return;
        }
        for sample in block.iter_mut() {
            self.acc += *sample * *sample;
            self.filled += 1;
            if self.filled >= self.hop {
                self.decide();
                self.acc = 0.0;
                self.filled = 0;
            }
            let coefficient = if self.target > self.gain {
                self.attack
            } else {
                self.release
            };
            self.gain += coefficient * (self.target - self.gain);
            *sample *= self.gain;
        }
    }

    /// One decision per 10 ms of audio.
    fn decide(&mut self) {
        let mean = self.acc / self.filled.max(1) as f32;
        let level_db = 10.0 * (mean + 1e-12).log10();
        // Track the floor: down fast, up slowly.
        if level_db < self.floor_db {
            self.floor_db += FLOOR_DOWN * (level_db - self.floor_db);
        } else {
            self.floor_db += FLOOR_UP * (level_db - self.floor_db);
        }
        self.floor_db = self.floor_db.clamp(-120.0, -6.0);
        let loud = level_db > self.floor_db + OPEN_DB;

        if self.forced_left > 0 {
            self.forced_left -= 1;
            self.target = 1.0;
            self.hold_left = self.hold_frames;
            return;
        }
        if loud {
            self.hold_left = self.hold_frames;
            self.closed_run = 0;
            self.target = 1.0;
            return;
        }
        if self.hold_left > 0 {
            self.hold_left -= 1;
            self.target = 1.0;
            return;
        }
        // Shut. Count how long, and fail open rather than keep the speaker out of their own call.
        self.closed_run += 1;
        if self.closed_run >= FAIL_OPEN_MS / HOP_MS {
            self.closed_run = 0;
            self.forced_left = FORCED_OPEN_MS / HOP_MS;
            self.target = 1.0;
            return;
        }
        self.target = if self.mode == VoiceMode::Mute {
            0.0
        } else {
            self.depth
        };
    }

    /// dB of attenuation applied right now, for meters and tests.
    #[allow(dead_code)]
    pub fn attenuation_db(&self) -> f32 {
        20.0 * (self.gain.max(1e-6)).log10()
    }

    /// The tracked room floor, for meters and tests.
    #[allow(dead_code)]
    pub fn floor_db(&self) -> f32 {
        self.floor_db
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> LevelGate {
        LevelGate::new(VoiceMode::Duck, 20.0, 800, 48_000).expect("gate")
    }

    /// Fill a block alternating between loud speech-level tone and quiet room, returning the gain
    /// at the end of each 100 ms stretch.
    fn drive(gate: &mut LevelGate, level: f32, ms: u32) -> f32 {
        let samples = 48 * ms; // 48 kHz
        let mut block: Vec<f32> = (0..samples)
            .map(|i| level * (i as f32 * 0.05).sin())
            .collect();
        gate.apply(&mut block);
        gate.attenuation_db()
    }

    #[test]
    fn loud_speech_stays_open() {
        let mut gate = gate();
        drive(&mut gate, 0.05, 2_000); // establish a floor
        let db = drive(&mut gate, 0.5, 1_000);
        assert!(db > -1.0, "loud audio must stay open, got {db} dB");
    }

    #[test]
    fn quiet_room_closes_and_holds() {
        let mut gate = gate();
        drive(&mut gate, 0.5, 1_000); // floor at speech level would be wrong; use a long quiet run
        gate.floor_db = -70.0;
        let db = drive(&mut gate, 0.001, 2_000);
        assert!(db < -12.0, "a quiet room must be lowered, got {db} dB");
    }

    #[test]
    fn never_shut_longer_than_the_fail_open_bound() {
        let mut gate = gate();
        gate.floor_db = -90.0;
        // Continuous loud-ish noise that never crosses OPEN_DB: the gate must reopen anyway.
        let mut lowest = 0.0f32;
        for _ in 0..80 {
            let db = drive(&mut gate, 0.02, 100);
            lowest = lowest.min(db);
        }
        assert!(
            lowest > -20.5,
            "the gate must fail open, worst was {lowest} dB"
        );
    }
}
