//! YM2610 register interface, timers, SSG and ADPCM decoders. The mixer works
//! in integer master clocks so chunking the scheduler does not change samples.

use crate::fm::Channel;

pub const SAMPLE_RATE: u32 = 48000;

// The YM2610 runs at one third of the board's master clock.
const ADDRESS_WRITE_WAIT: u32 = 17 * 3;
const DATA_WRITE_WAIT: u32 = 83 * 3;

const ADPCM_A_UNITY_GAIN: i32 = 1 << 18;
const ADPCM_A_GAIN: [i32; 63 + 31 + 1] = {
    // YM2610 manual: total and channel attenuation add in 0.75 dB steps.
    // Generate fixed-point gains at compile time using 10^(-0.75 / 20) per step.
    let mut gains = [0; 63 + 31 + 1];
    let mut gain = ADPCM_A_UNITY_GAIN as f64;
    let mut step = 0;
    while step < gains.len() {
        gains[step] = (gain + 0.5) as i32;
        gain *= 0.917_275_935_389_779_6;
        step += 1;
    }
    gains
};

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Adpcm {
    nibble: usize,
    end: usize,
    value: i32,
    step: i32,
    active: bool,
}

impl Adpcm {
    fn start(&mut self, start: usize, end: usize, step: i32) {
        *self = Self {
            nibble: start * 512,
            end: (end + 1) * 512,
            value: 0,
            step,
            active: start <= end,
        };
    }

    fn next(&mut self, rom: &[u8]) -> Option<i32> {
        if !self.active || self.nibble >= self.end {
            return None;
        }
        let byte = *rom.get(self.nibble / 2)?;
        let code = (byte >> (4 * (1 - self.nibble % 2))) & 15;
        self.nibble += 1;
        Some(i32::from(code))
    }

    fn decode_a(&mut self, code: i32) {
        const STEPS: [i32; 49] = [
            16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107,
            118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544,
            598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552,
        ];
        let magnitude = (2 * (code & 7) + 1) * STEPS[self.step as usize] / 8;
        self.value += if code & 8 == 0 { magnitude } else { -magnitude };
        self.value = ((self.value + 2048) & 4095) - 2048;
        self.step = (self.step + [-1, -1, -1, -1, 2, 5, 7, 9][(code & 7) as usize]).clamp(0, 48);
    }

    fn decode_b(&mut self, code: i32) {
        let magnitude = (2 * (code & 7) + 1) * self.step / 8;
        self.value =
            (self.value + if code & 8 == 0 { magnitude } else { -magnitude }).clamp(-32768, 32767);
        self.step = (self.step * [57, 57, 57, 57, 77, 102, 128, 153][(code & 7) as usize] / 64)
            .clamp(127, 24576);
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Ym2610 {
    registers: [Vec<u8>; 2],
    select: [usize; 2],
    timers: [u32; 2],
    flags: u8,
    busy: u32,
    eos: u8,
    a: [Adpcm; 6],
    b: Adpcm,
    a_clock: u32,
    b_clock: u32,
    ssg_clock: [u32; 3],
    noise_clock: u32,
    noise: u32,
    envelope_clock: u32,
    envelope_steps: u32,
    sample_clock: u32,
    pub samples: Vec<i16>,
    fm: [Channel; 4],
}

impl Default for Ym2610 {
    fn default() -> Self {
        Self {
            registers: [vec![0; 256], vec![0; 256]],
            select: [0; 2],
            timers: [0; 2],
            flags: 0,
            busy: 0,
            eos: 0,
            a: [Adpcm::default(); 6],
            b: Adpcm::default(),
            a_clock: 0,
            b_clock: 0,
            ssg_clock: [0; 3],
            noise_clock: 0,
            noise: 1,
            envelope_clock: 0,
            envelope_steps: 0,
            sample_clock: 0,
            samples: Vec::with_capacity(2048),
            fm: std::array::from_fn(|_| Channel::default()),
        }
    }
}

impl Ym2610 {
    pub fn read(&self, port: u16) -> u8 {
        match port & 3 {
            0 => self.flags | if self.busy > 0 { 128 } else { 0 },
            1 if self.select[0] < 14 => self.registers[0][self.select[0]],
            2 => self.eos,
            _ => 0,
        }
    }

    pub fn irq(&self) -> bool {
        self.flags != 0
    }

    pub fn write(&mut self, port: u16, value: u8) {
        if self.busy != 0 {
            return;
        }
        let bank = usize::from((port & 2) >> 1);
        if port & 1 == 0 {
            self.select[bank] = usize::from(value);
            self.busy = ADDRESS_WRITE_WAIT;
            return;
        }
        let register = self.select[bank];
        self.busy = DATA_WRITE_WAIT;
        if (0xa0..=0xaf).contains(&register) && register & 3 != 3 {
            // Normal and channel-three frequencies have separate high-byte latches
            // shared across the port banks. Store them after the addressable bytes
            // so older snapshots retain their committed pitches and register layout.
            let latch = 256 + ((register >> 3) & 1);
            if register & 4 != 0 {
                self.registers[0].resize(258, 0xff);
                self.registers[0][latch] = value & 0x3f;
            } else {
                if let Some(&high) = self.registers[0].get(latch).filter(|&&high| high != 0xff) {
                    self.registers[bank][register + 4] = high;
                }
                self.registers[bank][register] = value;
            }
            return;
        }
        let previous = std::mem::replace(&mut self.registers[bank][register], value);
        match (bank, register) {
            (0, 0x0d) => {
                self.envelope_clock = 0;
                self.envelope_steps = 0;
            }
            (0, 0x10) => {
                // Clearing REPEAT with START still set lets the current pass finish.
                let finishing_repeat = self.b.active && previous & 0x10 != 0 && value & 0x10 == 0;
                if value & 0x80 == 0 || value & 1 != 0 {
                    self.b.active = false;
                } else if !finishing_repeat {
                    self.start_b();
                }
            }
            (0, 0x1c) => self.eos &= !value,
            (0, 0x27) => {
                self.flags &= !(value >> 4 & 3);
                for timer in 0..2 {
                    let bit = 1 << timer;
                    if value & bit == 0 {
                        self.timers[timer] = 0;
                    } else if previous & bit == 0 {
                        self.timers[timer] = self.period(timer);
                    }
                }
            }
            (0, 0x28) => {
                if let Some(channel) = [1, 2, 5, 6].iter().position(|&code| code == value & 7) {
                    self.fm[channel].key(value >> 4);
                }
            }
            (1, 0) => {
                let regs = &self.registers[1];
                for i in 0..6 {
                    if value & (1 << i) == 0 {
                        continue;
                    }
                    if value & 128 != 0 {
                        self.a[i].active = false;
                    } else {
                        self.a[i].start(
                            address(regs[0x10 + i], regs[0x18 + i]),
                            address(regs[0x20 + i], regs[0x28 + i]),
                            0,
                        );
                    }
                }
            }
            _ => {}
        }
    }

    fn period(&self, timer: usize) -> u32 {
        let r = &self.registers[0];
        if timer == 0 {
            432 * (1024 - (u32::from(r[0x24]) * 4 + u32::from(r[0x25] & 3)))
        } else {
            6912 * (256 - u32::from(r[0x26]))
        }
    }

    fn start_b(&mut self) {
        let regs = &self.registers[0];
        self.b.start(
            address(regs[0x12], regs[0x13]),
            address(regs[0x14], regs[0x15]),
            127,
        );
        self.b_clock = 0;
    }

    pub fn tick(&mut self, mut clocks: u32, master: u32, va: &[u8], vb: &[u8]) {
        while clocks > 0 {
            let to_sample = (master - self.sample_clock).div_ceil(SAMPLE_RATE);
            let step = clocks.min(to_sample);
            self.advance(step, va, vb);
            self.sample_clock += step * SAMPLE_RATE;
            if self.sample_clock >= master {
                self.sample_clock -= master;
                self.mix(master);
            }
            clocks -= step;
        }
    }

    fn advance(&mut self, clocks: u32, va: &[u8], vb: &[u8]) {
        self.busy = self.busy.saturating_sub(clocks);
        for timer in 0..2 {
            let remaining = self.timers[timer];
            if remaining == 0 {
                continue;
            }
            self.timers[timer] = if clocks < remaining {
                remaining - clocks
            } else {
                if self.registers[0][0x27] & (4 << timer) != 0 {
                    self.flags |= 1 << timer;
                }
                let reload = self.period(timer);
                reload - (clocks - remaining) % reload
            };
        }
        let regs = &self.registers[0];
        for (channel, phase) in self.ssg_clock.iter_mut().enumerate() {
            let period = u32::from(address(regs[channel * 2], regs[channel * 2 + 1] & 15) as u16)
                .max(1)
                * 96;
            *phase = (*phase + clocks) % period;
        }
        let noise_period = u32::from(regs[6] & 31).max(1) * 96;
        self.noise_clock += clocks;
        while self.noise_clock >= noise_period {
            self.noise_clock -= noise_period;
            self.noise = (self.noise >> 1) | (((self.noise ^ (self.noise >> 3)) & 1) << 16);
        }
        let envelope_period = (address(regs[11], regs[12]) as u32).max(1) * 48;
        self.envelope_clock += clocks;
        self.envelope_steps = self
            .envelope_steps
            .saturating_add(self.envelope_clock / envelope_period);
        self.envelope_clock %= envelope_period;

        self.a_clock += clocks;
        while self.a_clock >= 1296 {
            self.a_clock -= 1296;
            for (i, voice) in self
                .a
                .iter_mut()
                .enumerate()
                .filter(|(_, voice)| voice.active)
            {
                if let Some(code) = voice.next(va) {
                    voice.decode_a(code);
                } else {
                    voice.active = false;
                    self.eos |= (1 << i) & !regs[0x1c];
                }
            }
        }
        if self.b.active {
            let delta = address(regs[0x19], regs[0x1a]) as u32;
            self.b_clock += delta * clocks;
            while self.b_clock >= 432 * 65536 {
                self.b_clock -= 432 * 65536;
                if let Some(code) = self.b.next(vb) {
                    self.b.decode_b(code);
                } else if self.registers[0][0x10] & 16 != 0 && self.b.nibble >= self.b.end {
                    self.start_b();
                } else {
                    self.b.active = false;
                    self.eos |= 128 & !self.registers[0][0x1c];
                    break;
                }
            }
        }
    }

    fn mix(&mut self, master: u32) {
        let regs = &self.registers[0];
        let mut ssg = 0;
        for channel in 0..3 {
            let period =
                (address(regs[channel * 2], regs[channel * 2 + 1] & 15) as u32).max(1) * 96;
            let tone = regs[7] & (1 << channel) != 0 || self.ssg_clock[channel] < period / 2;
            let noise = regs[7] & (8 << channel) != 0 || self.noise & 1 != 0;
            let volume = regs[8 + channel];
            let level = if volume & 16 != 0 {
                self.envelope()
            } else {
                u32::from(volume & 15) * 2
            };
            // Integer approximation of the SSG output attenuation curve.
            let amplitude = (level * level) as i32 * 2;
            ssg += if tone && noise { amplitude } else { -amplitude };
        }
        let mut left = ssg;
        let mut right = ssg;
        for (channel, voice) in self.a.iter().enumerate().filter(|(_, voice)| voice.active) {
            let control = self.registers[1][8 + channel];
            let attenuation =
                usize::from(63 - (self.registers[1][1] & 63)) + usize::from(31 - (control & 31));
            let output = voice.value * 2 * ADPCM_A_GAIN[attenuation] / ADPCM_A_UNITY_GAIN;
            if control & 128 != 0 {
                left += output;
            }
            if control & 64 != 0 {
                right += output;
            }
        }
        if self.b.active {
            let output = self.b.value * i32::from(regs[0x1b]) / 1024;
            if regs[0x11] & 128 != 0 {
                left += output;
            }
            if regs[0x11] & 64 != 0 {
                right += output;
            }
        }
        for (index, channel) in self
            .fm
            .iter_mut()
            .enumerate()
            .filter(|(_, channel)| channel.active())
        {
            let regs = &self.registers[index / 2];
            let slot = 1 + index % 2;
            let special = index == 1 && regs[0x27] & 0x40 != 0;
            let value = channel.sample(regs, slot, master, special);
            let pan = regs[0xb4 + slot];
            if pan & 128 != 0 {
                left += value;
            }
            if pan & 64 != 0 {
                right += value;
            }
        }
        let clipping = |value: i32| value.clamp(i16::MIN.into(), i16::MAX.into()) as i16;
        self.samples.extend([clipping(left), clipping(right)]);
    }

    fn envelope(&self) -> u32 {
        let shape = self.registers[0][13] & 15;
        let cycle = self.envelope_steps / 32;
        let step = self.envelope_steps % 32;
        let attack = shape & 4 != 0;
        if cycle != 0 {
            if shape & 8 == 0 {
                return 0;
            }
            if shape & 1 != 0 {
                return if attack != (shape & 2 != 0) { 31 } else { 0 };
            }
        }
        if attack != (cycle & 1 != 0 && shape & 2 != 0) {
            step
        } else {
            31 - step
        }
    }
}

fn address(low: u8, high: u8) -> usize {
    usize::from(u16::from_le_bytes([low, high]))
}

impl Ym2610 {
    pub fn valid_state(&self, master: u32) -> bool {
        self.registers[1].len() == 256
            && match self.registers[0].get(256..) {
                Some([]) => true,
                Some([normal, special]) => {
                    [normal, special].iter().all(|&&v| v <= 0x3f || v == 0xff)
                }
                _ => false,
            }
            && self.select.iter().all(|&reg| reg < 256)
            && self.a.iter().all(|voice| {
                (0..=48).contains(&voice.step) && (-2048..=2047).contains(&voice.value)
            })
            && (-32768..=32767).contains(&self.b.value)
            && (0..=24576).contains(&self.b.step)
            && self
                .a
                .iter()
                .chain([&self.b])
                .all(|voice| voice.end <= 0x2000000 && voice.nibble <= 0x2000000)
            && self.a_clock < 1296
            && self.b_clock < 432 * 65536
            && self.ssg_clock.iter().all(|&phase| phase < 4096 * 96)
            && self.noise_clock < 32 * 96
            && self.noise < 0x20000
            && self.envelope_clock < 65536 * 48
            && self.sample_clock < master
            && self.samples.len() <= 1632
            && self.samples.len().is_multiple_of(2)
            && self.fm.iter().all(Channel::valid_state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(chip: &mut Ym2610, register: u8, value: u8) {
        set_port(chip, 4, register, value);
    }

    fn set_port(chip: &mut Ym2610, port: u16, register: u8, value: u8) {
        chip.tick(chip.busy, 24_000_000, &[], &[]);
        chip.write(port, register);
        chip.tick(ADDRESS_WRITE_WAIT, 24_000_000, &[], &[]);
        chip.write(port + 1, value);
    }

    #[test]
    fn writes_during_the_ym2610_wait_windows_have_no_effect() {
        let mut chip = Ym2610::default();
        chip.write(4, 0x31);
        chip.tick(17 * 3, 24_000_000, &[], &[]);
        chip.write(5, 1);
        assert_eq!(chip.read(4), 0x80);

        chip.tick(36 * 3, 24_000_000, &[], &[]);
        chip.write(4, 0x51);
        chip.tick(18 * 3, 24_000_000, &[], &[]);
        chip.write(5, 31);
        assert_eq!(chip.registers[0][0x51], 0);
        assert_eq!(chip.registers[0][0x31], 1);
        assert_eq!(chip.select[0], 0x31);

        chip.tick(29 * 3 - 1, 24_000_000, &[], &[]);
        assert_eq!(chip.read(4), 0x80);
        chip.write(6, 0x08);
        assert_eq!(chip.select[1], 0);
        chip.tick(1, 24_000_000, &[], &[]);
        assert_eq!(chip.read(4), 0);
        chip.write(6, 0x08);
        chip.tick(17 * 3 - 1, 24_000_000, &[], &[]);
        chip.write(7, 0xdf);
        assert_eq!(chip.registers[1][0x08], 0);
        chip.tick(1, 24_000_000, &[], &[]);
        chip.write(7, 0xdf);
        assert_eq!(chip.registers[1][0x08], 0xdf);
    }

    #[test]
    fn timer_a_sets_sticky_status_after_144_chip_clocks() {
        let mut chip = Ym2610::default();
        set(&mut chip, 0x24, 255);
        set(&mut chip, 0x25, 3);
        set(&mut chip, 0x27, 5);
        chip.tick(431, 24_000_000, &[], &[]);
        assert!(!chip.irq());
        chip.tick(1, 24_000_000, &[], &[]);
        assert!(chip.irq());
        assert_eq!(chip.read(4), 1);
        set(&mut chip, 0x27, 0x15);
        assert!(!chip.irq());
        chip.tick(432, 24_000_000, &[], &[]);
        assert!(chip.irq());
    }

    #[test]
    fn ssg_tone_period_is_one_millisecond_at_register_250() {
        let mut chip = Ym2610::default();
        set(&mut chip, 0, 250);
        set(&mut chip, 7, 0x3e);
        set(&mut chip, 8, 15);
        chip.tick(24_000, 24_000_000, &[], &[]);
        // Setup ends at master clock 651. The first sample (clock 500) is silent.
        let want: Vec<i16> = [0, 1800, -1800, 1800]
            .into_iter()
            .zip([2, 44, 48, 4])
            .flat_map(|(value, count)| std::iter::repeat_n(value, count))
            .collect();
        assert_eq!(chip.samples, want);
    }

    #[test]
    fn adpcm_a_and_b_use_different_predictor_and_step_widths() {
        let mut a = Adpcm::default();
        a.start(0, 0, 0);
        let mut b = Adpcm::default();
        b.start(0, 0, 127);
        for (want_a, want_b) in [(30, 238), (7, 49)] {
            let ca = a.next(&[0x7a]).unwrap();
            let cb = b.next(&[0x7a]).unwrap();
            a.decode_a(ca);
            b.decode_b(cb);
            assert_eq!(a.value, want_a);
            assert_eq!(b.value, want_b);
        }
    }

    #[test]
    fn adpcm_a_total_and_channel_levels_attenuate_in_three_quarter_db_steps() {
        let peak = |total: u8, channel: u8| {
            let mut chip = Ym2610::default();
            for (register, value) in [(1, total), (8, 0xc0 | channel), (0, 1)] {
                set_port(&mut chip, 6, register, value);
            }
            chip.tick(100_000, 24_000_000, &[0x77; 256], &[]);
            chip.samples
                .iter()
                .map(|sample| sample.abs())
                .max()
                .unwrap()
        };
        let full = peak(63, 31);
        assert!(full > 3000);
        for (total, channel, steps) in [(62, 31, 1), (63, 30, 1), (62, 30, 2), (59, 27, 8)] {
            let attenuated = peak(total, channel);
            let expected = f64::from(full) * 10.0_f64.powf(-0.75 * f64::from(steps) / 20.0);
            assert!(
                (f64::from(attenuated) - expected).abs() <= 3.0,
                "total {total}, channel {channel}: peak {attenuated} from {full}, expected {expected:.1}"
            );
        }
    }

    #[test]
    fn clearing_adpcm_b_start_silences_playback_before_sample_end() {
        let mut chip = Ym2610::default();
        let rom = [0x11; 256];
        set(&mut chip, 0x11, 0xc0);
        set(&mut chip, 0x1a, 0x80);
        set(&mut chip, 0x1b, 0xff);
        set(&mut chip, 0x10, 0x80);
        chip.tick(10_000, 24_000_000, &[], &rom);
        assert!(chip.samples.iter().any(|&sample| sample != 0));
        assert_eq!(chip.read(2), 0);

        chip.write(4, 0x10);
        chip.tick(ADDRESS_WRITE_WAIT, 24_000_000, &[], &rom);
        chip.write(5, 0);
        chip.samples.clear();
        chip.tick(10_000, 24_000_000, &[], &rom);
        assert_eq!(chip.samples, [0; 40]);
        assert_eq!(chip.read(2), 0);
    }

    #[test]
    fn cancelling_adpcm_b_repeat_finishes_the_current_pass() {
        let mut chip = Ym2610::default();
        let rom = [0x11; 512];
        // One nibble per 864 master clocks. Play the second 256-byte block.
        set(&mut chip, 0x1a, 0x80);
        set(&mut chip, 0x12, 1);
        set(&mut chip, 0x14, 1);
        set(&mut chip, 0x10, 0x90);
        chip.tick(9 * 864 + 100, 24_000_000, &[], &rom);
        assert_eq!(chip.b.nibble, 521);
        chip.write(4, 0x10);
        chip.tick(ADDRESS_WRITE_WAIT, 24_000_000, &[], &rom);
        let decoder = (chip.b.value, chip.b.step, chip.b_clock);

        chip.write(5, 0x80);
        assert_eq!(chip.b.nibble, 521);
        assert_eq!((chip.b.value, chip.b.step, chip.b_clock), decoder);
        assert!(chip.b.active);
        chip.tick(
            (512 - 9) * 864 - 100 - ADDRESS_WRITE_WAIT,
            24_000_000,
            &[],
            &rom,
        );
        assert_eq!(chip.b.nibble, 1024);
        assert_eq!(chip.read(2), 0);
        chip.tick(864, 24_000_000, &[], &rom);
        assert!(!chip.b.active);
        assert_eq!(chip.b.nibble, 1024);
        assert_eq!(chip.read(2), 0x80);
        chip.tick(864, 24_000_000, &[], &rom);
        assert!(!chip.b.active);
        assert_eq!(chip.b.nibble, 1024);
    }

    #[test]
    fn fm_pitch_changes_only_when_the_low_frequency_byte_is_written() {
        for (port, key) in [(4, 0x11), (6, 0x15)] {
            let mut chip = Ym2610::default();
            for (register, value) in [
                (0xa5, 0x2a),
                (0xa1, 0x08),
                (0xb1, 7),
                (0xb5, 0x80),
                (0x31, 1),
                (0x51, 31),
            ] {
                set_port(&mut chip, port, register, value);
            }
            set(&mut chip, 0x28, key);
            let crossings = |chip: &mut Ym2610| {
                chip.samples.clear();
                chip.tick(2_400_000, 24_000_000, &[], &[]);
                chip.samples
                    .windows(3)
                    .step_by(2)
                    .filter(|samples| samples[0] <= 0 && samples[2] > 0)
                    .count()
            };
            let initial = crossings(&mut chip);
            set_port(&mut chip, port, 0xa5, 0x32);
            let latched = crossings(&mut chip);
            set_port(&mut chip, port, 0xa1, 0x08);
            let committed = crossings(&mut chip);
            assert!(
                (43..=45).contains(&initial)
                    && (43..=45).contains(&latched)
                    && (87..=89).contains(&committed),
                "port {port}: {initial}, {latched}, {committed} crossings"
            );
        }
    }

    #[test]
    fn fm_frequency_latches_survive_restore_and_keep_the_two_groups_separate() {
        let mut chip = Ym2610::default();
        // Model a snapshot from before the latch was stored. A low-byte
        // update can still use its committed high byte until a new high write.
        chip.registers[0][0xa5] = 0x2a;
        let restore = |chip: &Ym2610| -> Ym2610 {
            let restored = bincode::deserialize(&bincode::serialize(chip).unwrap()).unwrap();
            assert!(Ym2610::valid_state(&restored, 24_000_000));
            restored
        };
        let mut chip = restore(&chip);
        set(&mut chip, 0xa1, 0x08);
        assert_eq!(chip.registers[0][0xa5], 0x2a);
        set(&mut chip, 0xa5, 0xf2);
        set(&mut chip, 0xac, 0x29);
        let mut chip = restore(&chip);

        // The low register selects the destination, including the port bank.
        set_port(&mut chip, 6, 0xa2, 0x0a);
        assert_eq!(&chip.registers[1][0xa2..=0xa6], &[0x0a, 0, 0, 0, 0x32]);
        assert_eq!(chip.registers[0][0xa5], 0x2a);
        set(&mut chip, 0xa9, 0x0b);
        assert_eq!(chip.registers[0][0xa9], 0x0b);
        assert_eq!(chip.registers[0][0xad], 0x29);
    }

    #[test]
    fn fm_uses_the_key_envelope_frequency_and_stereo_route() {
        let mut chip = Ym2610::default();
        set(&mut chip, 0xa5, 0x2a);
        set(&mut chip, 0xa1, 0x08);
        set(&mut chip, 0xb1, 7);
        set(&mut chip, 0xb5, 0x80);
        set(&mut chip, 0x31, 1);
        set(&mut chip, 0x51, 31);
        set(&mut chip, 0x81, 15);
        set(&mut chip, 0x28, 0x11);
        chip.tick(2_400_000, 24_000_000, &[], &[]);
        let left: Vec<_> = chip
            .samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|stereo| {
                assert_eq!(stereo[1], 0);
                stereo[0]
            })
            .collect();
        let positive_crossings = left
            .windows(2)
            .filter(|samples| samples[0] <= 0 && samples[1] > 0)
            .count();
        assert!(
            (43..=45).contains(&positive_crossings),
            "{positive_crossings}"
        );
        assert!(left.iter().max().unwrap() > &900);
        set(&mut chip, 0x28, 1);
        chip.samples.clear();
        chip.tick(2_400_000, 24_000_000, &[], &[]);
        assert_eq!(&chip.samples[chip.samples.len() - 200..], &[0; 200]);
    }
}
