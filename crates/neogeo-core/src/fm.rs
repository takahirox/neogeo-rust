//! Four YM2610 FM channels. This models phase modulation and operator
//! routing with sample-rate envelopes, without analog or ROM-level accuracy.

use crate::SAMPLE_RATE;
use std::sync::LazyLock;

static SINE: LazyLock<[i32; 1024]> = LazyLock::new(|| {
    std::array::from_fn(|index| {
        ((index as f64 * std::f64::consts::TAU / 1024.0).sin() * 4095.0).round() as i32
    })
});

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Channel {
    ops: [Operator; 4],
    feedback: [i32; 2],
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Operator {
    phase: u32,
    envelope: u32,
    stage: Stage,
    key: bool,
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
enum Stage {
    #[default]
    Off,
    Attack,
    Decay,
    Sustain,
    Release,
}

impl Channel {
    pub fn key(&mut self, mask: u8) {
        for (index, op) in self.ops.iter_mut().enumerate() {
            let key = mask & (1 << index) != 0;
            match (op.key, key) {
                (false, true) => {
                    op.phase = 0;
                    op.stage = Stage::Attack;
                }
                (true, false) if !matches!(op.stage, Stage::Off) => op.stage = Stage::Release,
                _ => {}
            }
            op.key = key;
        }
    }

    pub fn active(&self) -> bool {
        self.ops.iter().any(|op| !matches!(op.stage, Stage::Off))
    }

    pub fn sample(&mut self, registers: &[u8], slot: usize, master: u32, special: bool) -> i32 {
        let configuration = registers[0xb0 + slot];
        let feedback = (configuration >> 3) & 7;
        let mut feedback_sample = 0;
        if feedback != 0 {
            feedback_sample = ((self.feedback[0] + self.feedback[1]) << feedback) / 32;
        }
        let mut operator = |index, modulation| {
            let offsets = [0, 8, 4, 12];
            let offset = offsets[index] + slot;
            let frequency_register = if special && index != 0 {
                0xa7 + index
            } else {
                0xa0 + slot
            };
            let block_and_fnum = registers[frequency_register + 4];
            let block = u32::from((block_and_fnum >> 3) & 7);
            let fnum =
                u32::from(block_and_fnum & 7) * 256 + u32::from(registers[frequency_register]);
            let rate = ((u64::from(fnum << block) * u64::from(master) * 2048)
                / (432 * u64::from(SAMPLE_RATE))) as u32;
            let op: &mut Operator = &mut self.ops[index];
            op.sample(registers, offset, rate, modulation)
        };

        let a = operator(0, feedback_sample);
        self.feedback = [a, self.feedback[0]];
        let result = match configuration & 7 {
            0 => {
                let b = operator(1, a);
                let c = operator(2, b);
                operator(3, c)
            }
            1 => {
                let b = operator(1, 0);
                let c = operator(2, a + b);
                operator(3, c)
            }
            2 => {
                let b = operator(1, 0);
                let c = operator(2, b);
                operator(3, a + c)
            }
            3 => {
                let b = operator(1, a);
                let c = operator(2, 0);
                operator(3, b + c)
            }
            4 => {
                operator(1, a) + {
                    let c = operator(2, 0);
                    operator(3, c)
                }
            }
            5 => operator(1, a) + operator(2, a) + operator(3, a),
            6 => operator(1, a) + operator(2, 0) + operator(3, 0),
            _ => a + operator(1, 0) + operator(2, 0) + operator(3, 0),
        };
        result / 4
    }

    pub fn valid_state(&self) -> bool {
        self.ops.iter().all(|op| op.envelope <= 65535)
            && self
                .feedback
                .iter()
                .all(|&level| (-4095..=4095).contains(&level))
    }
}

impl Operator {
    fn sample(&mut self, r: &[u8], slot: usize, frequency: u32, modulation: i32) -> i32 {
        let sustain = r[0x80 + slot];
        let speed = match self.stage {
            Stage::Off => return 0,
            Stage::Attack => {
                let rate = u32::from(r[0x50 + slot] & 31);
                self.envelope = (self.envelope + rate * rate * rate / 8).min(65535);
                if self.envelope == 65535 {
                    self.stage = Stage::Decay;
                }
                0
            }
            Stage::Decay => {
                if self.envelope <= 65535 >> (sustain >> 4).div_ceil(2) {
                    self.stage = Stage::Sustain;
                    0
                } else {
                    u32::from(r[0x60 + slot] & 31)
                }
            }
            Stage::Sustain => u32::from(r[0x70 + slot] & 31),
            Stage::Release => u32::from(sustain & 15) * 2 + 1,
        };
        self.envelope = self
            .envelope
            .saturating_sub(speed * speed / 2 + u32::from(speed != 0));
        if self.envelope == 0 && !matches!(self.stage, Stage::Attack) {
            self.stage = Stage::Off;
        }
        let detune_and_mul = r[0x30 + slot];
        let multiplier = u32::from(detune_and_mul & 15) * 2;
        let detune = i32::from((detune_and_mul >> 4) & 3) * 16384;
        let detune = if detune_and_mul & 64 == 0 {
            detune
        } else {
            -detune
        };
        self.phase = self
            .phase
            .wrapping_add((u64::from(frequency) * u64::from(multiplier.max(1)) / 2) as u32)
            .wrapping_add_signed(detune);
        let level = 127 - u32::from(r[0x40 + slot] & 127);
        let amplitude = (level * level * self.envelope) / (127 * 127);
        let phase = self
            .phase
            .wrapping_add_signed(modulation.wrapping_mul(524288));
        SINE[(phase >> 22) as usize] * amplitude as i32 / 65535
    }
}
