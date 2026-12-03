//! Cartridge machine and master-clock scheduler.

use crate::m68k::{Bus, CpuFault, M68k};
use crate::rom::{
    Bios, Cartridge, MAX_PROGRAM_BANK_OFFSET, Mode, PROGRAM_BANK_MASK, PROGRAM_BANK_SIZE,
};
use crate::video::{ACTIVE_START, LINES, VBLANK, Video};
use crate::ym2610::Ym2610;
use crate::z80::{self, Z80, Z80Fault};
use std::fmt;

const MASTER_PER_LINE: u32 = 1536;
pub const MASTER_PER_FRAME: u32 = MASTER_PER_LINE * LINES as u32;
const WATCHDOG: u32 = 3_090_288;
pub const CARD_LEN: usize = 2048;
pub const BACKUP_LEN: usize = 65536;

#[derive(Clone, Copy, Default, Debug)]
pub struct Input {
    /// Active-high Up, Down, Left, Right, A, B, C, D.
    pub players: [u8; 2],
    /// Active-high P1 Start, P1 Select, P2 Start, P2 Select.
    pub starts: u8,
    /// Active-high Coin 1, Coin 2, Service, Test (MVS only).
    pub cabinet: u8,
}

#[derive(Debug)]
pub enum MachineError {
    MainCpu(CpuFault),
    SoundCpu(Z80Fault),
    InvalidPersistence,
    InvalidState,
}

impl fmt::Display for MachineError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MainCpu(error) => error.fmt(output),
            Self::SoundCpu(error) => error.fmt(output),
            Self::InvalidState => output.write_str("invalid or incompatible Neo Geo save state"),
            Self::InvalidPersistence => {
                output.write_str("persistent data size or machine mode mismatch")
            }
        }
    }
}

impl std::error::Error for MachineError {}

impl From<CpuFault> for MachineError {
    fn from(error: CpuFault) -> Self {
        Self::MainCpu(error)
    }
}

impl From<Z80Fault> for MachineError {
    fn from(error: Z80Fault) -> Self {
        Self::SoundCpu(error)
    }
}

pub struct Machine {
    main: M68k,
    sound: Z80,
    board: Board,
    frame: u64,
    main_time: u64,
    sound_time: u64,
    video_time: u64,
    watchdog_resets: u64,
}

struct Board {
    cart: Cartridge,
    bios: Bios,
    work: Vec<u8>,
    backup: Vec<u8>,
    card: Vec<u8>,
    backup_enabled: bool,
    card_lock1: bool,
    card_lock2: bool,
    card_registers: bool,
    cart_vectors: bool,
    cart_graphics: bool,
    program_bank: usize,
    watchdog: u32,
    external_reset: bool,
    sound_bus: SoundBus,
    video: Video,
    line: u16,
    input: Input,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct SoundBus {
    command: u8,
    reply: u8,
    request: bool,
    nmi_enabled: bool,
    nmi_edge: bool,
    ram: Vec<u8>,
    bank: [usize; 4],
    chip: Ym2610,
}

impl Default for SoundBus {
    fn default() -> Self {
        Self {
            command: 0,
            reply: 0,
            request: false,
            nmi_enabled: false,
            nmi_edge: false,
            ram: vec![0; 2048],
            bank: [0xf000, 0xe000, 0xc000, 0x8000],
            chip: Ym2610::default(),
        }
    }
}

impl Machine {
    pub fn new(cart: Cartridge, bios: Bios) -> Result<Self, MachineError> {
        let mut board = Board {
            cart,
            bios,
            work: vec![0; 65536],
            backup: vec![0xff; BACKUP_LEN],
            card: vec![0xff; CARD_LEN],
            backup_enabled: false,
            card_lock1: true,
            card_lock2: true,
            card_registers: false,
            cart_vectors: false,
            cart_graphics: false,
            program_bank: 0,
            watchdog: WATCHDOG,
            external_reset: false,
            sound_bus: SoundBus::default(),
            video: Video::default(),
            line: 0,
            input: Input::default(),
        };
        let main = M68k::reset(&mut board)?;
        Ok(Self {
            main,
            sound: Z80::default(),
            board,
            frame: 0,
            main_time: 0,
            sound_time: 0,
            video_time: 0,
            watchdog_resets: 0,
        })
    }

    pub fn mode(&self) -> Mode {
        self.board.bios.mode()
    }
    pub fn master_hz(&self) -> u32 {
        match self.mode() {
            Mode::Aes => 24_167_829,
            Mode::Mvs => 24_000_000,
        }
    }
    pub fn cartridge_identity(&self) -> [u8; 32] {
        self.board.cart.identity()
    }
    pub fn bios_identity(&self) -> [u8; 32] {
        self.board.bios.identity()
    }
    pub fn frame(&self) -> u64 {
        self.frame
    }
    pub fn pc(&self) -> u32 {
        self.main.pc
    }
    pub fn sound_pc(&self) -> u16 {
        self.sound.pc
    }
    pub fn watchdog_resets(&self) -> u64 {
        self.watchdog_resets
    }
    pub fn work_ram(&self) -> &[u8] {
        &self.board.work
    }
    pub fn framebuffer(&self) -> &[u32] {
        &self.board.video.pixels
    }
    pub fn audio(&self) -> &[i16] {
        &self.board.sound_bus.chip.samples
    }
    pub fn card(&self) -> &[u8] {
        &self.board.card
    }

    pub fn backup(&self) -> Option<&[u8]> {
        (self.mode() == Mode::Mvs).then_some(&self.board.backup)
    }

    pub fn set_card(&mut self, data: &[u8]) -> Result<(), MachineError> {
        if data.len() != CARD_LEN {
            return Err(MachineError::InvalidPersistence);
        }
        self.board.card.copy_from_slice(data);
        Ok(())
    }

    pub fn set_backup(&mut self, data: &[u8]) -> Result<(), MachineError> {
        if data.len() != BACKUP_LEN || self.mode() != Mode::Mvs {
            return Err(MachineError::InvalidPersistence);
        }
        self.board.backup.copy_from_slice(data);
        Ok(())
    }

    pub fn reset(&mut self) -> Result<(), MachineError> {
        self.reset_devices()?;
        self.board.work.fill(0);
        self.board.input = Input::default();
        self.board.line = 0;
        self.frame = 0;
        self.main_time = 0;
        self.sound_time = 0;
        self.video_time = 0;
        self.watchdog_resets = 0;
        Ok(())
    }

    fn reset_devices(&mut self) -> Result<(), MachineError> {
        self.reset_peripherals();
        self.main = M68k::reset(&mut self.board)?;
        Ok(())
    }

    fn reset_peripherals(&mut self) {
        let board = &mut self.board;
        board.cart_vectors = false;
        board.cart_graphics = false;
        board.backup_enabled = false;
        board.card_lock1 = true;
        board.card_lock2 = true;
        board.card_registers = false;
        board.program_bank = 0;
        board.watchdog = WATCHDOG;
        board.external_reset = false;
        board.sound_bus = SoundBus::default();
        board.video = Video::default();
        self.sound = Z80::default();
    }

    pub fn run_frame(&mut self, input: Input) -> Result<(), MachineError> {
        self.board.input = input;
        self.board.sound_bus.chip.samples.clear();
        let master = self.master_hz();
        for _ in 0..LINES {
            let next_line = self.video_time + u64::from(MASTER_PER_LINE);
            while self.main_time.min(self.sound_time) < next_line {
                if self.main_time <= self.sound_time {
                    let irq = match self.board.video.irq {
                        irq if irq & 1 != 0 => 3,
                        irq if irq & 2 != 0 => 2,
                        irq if irq & 4 != 0 => 1,
                        _ => 0,
                    };
                    let cycles = self.main.step(&mut self.board, irq)? * 2;
                    self.main_time += u64::from(cycles);
                    if self.board.external_reset {
                        self.reset_peripherals();
                    }
                    self.board.video.tick(cycles);
                    self.board.watchdog = self.board.watchdog.saturating_sub(cycles);
                    if self.board.watchdog == 0 {
                        self.reset_devices()?;
                        self.watchdog_resets += 1;
                    }
                } else {
                    let nmi = std::mem::take(&mut self.board.sound_bus.nmi_edge);
                    let irq = self.board.sound_bus.chip.irq();
                    let cycles = self.sound.step(&mut self.board, nmi, irq)? * 6;
                    self.sound_time += u64::from(cycles);
                    let cart = &self.board.cart;
                    let vb = if cart.samples_b.is_empty() {
                        &cart.samples_a
                    } else {
                        &cart.samples_b
                    };
                    let chip = &mut self.board.sound_bus.chip;
                    chip.tick(cycles, master, &cart.samples_a, vb);
                }
            }
            let line = self.board.line;
            if (ACTIVE_START..VBLANK).contains(&line) {
                let fix = if self.board.cart_graphics {
                    &self.board.cart.fix
                } else {
                    &self.board.bios.fix
                };
                self.board
                    .video
                    .render(line, &self.board.cart.sprites, fix, &self.board.bios.zoom);
            }
            self.board.line = (line + 1) % LINES;
            if self.board.line == VBLANK {
                self.board.video.vblank();
            }
            self.video_time = next_line;
        }
        self.frame += 1;
        Ok(())
    }
}

impl Board {
    fn rom_byte(data: &[u8], index: usize) -> u8 {
        data.get(index).copied().unwrap_or(0xff)
    }

    fn select_bank(&mut self, value: u8) {
        let offset = (usize::from(value & PROGRAM_BANK_MASK) + 1) * PROGRAM_BANK_SIZE;
        self.program_bank = if offset < self.cart.program.len() {
            offset
        } else {
            PROGRAM_BANK_SIZE
        };
    }

    fn system_write(&mut self, address: u32) {
        match address & 31 {
            0x01 | 0x11 => self.video.shadow = address & 16 != 0,
            0x03 | 0x13 => self.cart_vectors = address & 16 != 0,
            0x05 | 0x15 => self.card_lock1 = address & 16 != 0,
            0x07 | 0x17 => self.card_lock2 = address & 16 == 0,
            0x09 | 0x19 => self.card_registers = address & 16 == 0,
            0x0b | 0x1b => self.cart_graphics = address & 16 != 0,
            0x0d | 0x1d => self.backup_enabled = address & 16 != 0,
            0x0f | 0x1f => self.video.bank = ((address >> 4) & 1) as usize,
            _ => {}
        }
    }
}

impl Bus for Board {
    fn reset_peripherals(&mut self) {
        self.external_reset = true;
    }

    fn read_byte(&mut self, address: u32) -> u8 {
        let index = address as usize;
        let mvs = self.bios.mode() == Mode::Mvs;
        match address {
            0..=0x7f if !self.cart_vectors => self.bios.program[index],
            0..=0x0fffff => Self::rom_byte(&self.cart.program, index % self.cart.program.len()),
            0x100000..=0x1fffff => self.work[index & 0xffff],
            0x200000..=0x2fffff => {
                let base = if self.cart.program.len() <= PROGRAM_BANK_SIZE {
                    0
                } else {
                    self.program_bank.max(PROGRAM_BANK_SIZE)
                };
                Self::rom_byte(
                    &self.cart.program,
                    base + (index % PROGRAM_BANK_SIZE) % self.cart.program.len(),
                )
            }
            0x300000..=0x31ffff if address & 1 == 0 => !self.input.players[0],
            0x300000..=0x31ffff if address & 0x81 == 0x81 && mvs => {
                if self.input.cabinet & 8 != 0 {
                    0x7f
                } else {
                    0xff
                }
            }
            0x320000..=0x33ffff if address & 1 == 0 => self.sound_bus.reply,
            0x320000..=0x33ffff if mvs => !(self.input.cabinet & 7),
            0x340000..=0x35ffff if address & 1 == 0 => !self.input.players[1],
            0x380000..=0x39ffff if address & 1 == 0 => {
                let mask = if mvs { 5 } else { 15 };
                (!(self.input.starts & mask) & 15) | if mvs { 128 } else { 0 }
            }
            0x3c0000..=0x3dffff if address & 1 == 0 => {
                (self.video.register(address, self.line) >> 8) as u8
            }
            0x400000..=0x7fffff => self.video.palette_word(address).to_be_bytes()[index & 1],
            0xc00000..=0xcfffff => self.bios.program[index & 0x1ffff],
            0xd00000..=0xdfffff if mvs => self.backup[index & 0xffff],
            _ => 0xff,
        }
    }

    fn read_word(&mut self, address: u32) -> u16 {
        match address {
            0x3c0000..=0x3dffff => self.video.register(address, self.line),
            0x400000..=0x7fffff => self.video.palette_word(address),
            0x800000..=0xbfffff if !self.card_registers => {
                0xff00
                    | u16::from(Self::rom_byte(
                        &self.card,
                        (address as usize - 0x800000) / 2,
                    ))
            }
            _ => u16::from_be_bytes([self.read_byte(address), self.read_byte(address + 1)]),
        }
    }

    fn write_byte(&mut self, address: u32, value: u8) {
        let index = address as usize;
        match address {
            0x100000..=0x1fffff => self.work[index & 0xffff] = value,
            // The PORT latch sees the lower byte lane of both byte and word writes.
            0x200000..=0x2fffff if address & 1 != 0 => self.select_bank(value),
            0x300000..=0x31ffff if address & 0x81 == 1 => self.watchdog = WATCHDOG,
            0x320000..=0x33ffff if address & 1 == 0 => {
                self.sound_bus.command = value;
                self.sound_bus.nmi_edge |= !self.sound_bus.request && self.sound_bus.nmi_enabled;
                self.sound_bus.request = true;
            }
            0x3a0000..=0x3bffff if address & 1 != 0 => self.system_write(address),
            0x3c0000..=0x3dffff if address & 1 == 0 => self
                .video
                .write_register(address, u16::from_be_bytes([value, value])),
            0x400000..=0x7fffff => {
                let mut bytes = self.video.palette_word(address).to_be_bytes();
                bytes[index & 1] = value;
                self.video.palette_write(address, u16::from_be_bytes(bytes));
            }
            0xd00000..=0xdfffff if self.bios.mode() == Mode::Mvs && self.backup_enabled => {
                self.backup[index & 0xffff] = value
            }
            _ => {}
        }
    }

    fn write_word(&mut self, address: u32, value: u16) {
        match address {
            0x3c0000..=0x3dffff => self.video.write_register(address, value),
            0x400000..=0x7fffff => self.video.palette_write(address, value),
            0x800000..=0x800fff if !self.card_registers && !self.card_lock1 && !self.card_lock2 => {
                self.card[(address as usize - 0x800000) / 2] = value as u8;
            }
            _ => {
                let [high, low] = value.to_be_bytes();
                self.write_byte(address, high);
                self.write_byte(address + 1, low);
            }
        }
    }
}

impl z80::Bus for Board {
    fn read(&mut self, address: u16) -> u8 {
        let index = usize::from(address);
        let sound = &self.sound_bus;
        if index >= 0xf800 {
            return sound.ram[index & 2047];
        }
        let rom = if self.bios.mode() == Mode::Aes || self.cart_graphics {
            &self.cart.sound
        } else {
            &self.bios.sound
        };
        let (bank, mask) = match index {
            0..=0x7fff => return rom[index],
            0x8000..=0xbfff => (3, 0x3fff),
            0xc000..=0xdfff => (2, 0x1fff),
            0xe000..=0xefff => (1, 0x0fff),
            _ => (0, 0x07ff),
        };
        rom[(sound.bank[bank] + (index & mask)) & (rom.len() - 1)]
    }

    fn write(&mut self, address: u16, value: u8) {
        if address >= 0xf800 {
            self.sound_bus.ram[usize::from(address & 2047)] = value;
        }
    }

    fn input(&mut self, port: u16) -> u8 {
        let sound = &mut self.sound_bus;
        match port & 12 {
            0 => {
                sound.request = false;
                sound.nmi_edge = false;
                sound.command
            }
            4 => sound.chip.read(port),
            8 => {
                let bank = usize::from(port & 3);
                sound.bank[bank] = usize::from(port >> 8) << (11 + bank);
                0
            }
            _ => 0xff,
        }
    }

    fn output(&mut self, port: u16, value: u8) {
        let sound = &mut self.sound_bus;
        match port & 12 {
            0 => sound.command = 0,
            4 => sound.chip.write(port, value),
            8 => {
                let enabled = port & 16 == 0;
                sound.nmi_edge |= enabled && !sound.nmi_enabled && sound.request;
                sound.nmi_enabled = enabled;
            }
            _ => sound.reply = value,
        }
    }
}

const STATE_VERSION: &[u8; 8] = b"NGSTATE\x01";
pub const MAX_STATE_SIZE: usize = 768 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct Snapshot {
    main: M68k,
    sound: Z80,
    frame: u64,
    main_time: u64,
    sound_time: u64,
    video_time: u64,
    watchdog_resets: u64,
    work: Vec<u8>,
    backup_enabled: bool,
    card_lock1: bool,
    card_lock2: bool,
    card_registers: bool,
    cart_vectors: bool,
    cart_graphics: bool,
    program_bank: usize,
    watchdog: u32,
    sound_bus: SoundBus,
    video: Video,
}

impl Machine {
    /// Capture volatile machine state at a frame boundary. The card and
    /// cabinet retain their current contents when a snapshot is restored.
    pub fn save_state(&self) -> Result<Vec<u8>, MachineError> {
        use bincode::Options;
        use sha2::{Digest, Sha256};

        let board = &self.board;
        let state = Snapshot {
            main: self.main,
            sound: self.sound.clone(),
            frame: self.frame,
            main_time: self.main_time,
            sound_time: self.sound_time,
            video_time: self.video_time,
            watchdog_resets: self.watchdog_resets,
            work: board.work.clone(),
            backup_enabled: board.backup_enabled,
            card_lock1: board.card_lock1,
            card_lock2: board.card_lock2,
            card_registers: board.card_registers,
            cart_vectors: board.cart_vectors,
            cart_graphics: board.cart_graphics,
            program_bank: board.program_bank,
            watchdog: board.watchdog,
            sound_bus: board.sound_bus.clone(),
            video: board.video.clone(),
        };
        if !state.valid(self.master_hz()) || board.line != 0 {
            return Err(MachineError::InvalidState);
        }
        let mut bytes = Vec::new();
        bytes.extend(STATE_VERSION);
        bytes.extend(self.cartridge_identity());
        bytes.extend(self.bios_identity());
        bincode::DefaultOptions::new()
            .with_limit(MAX_STATE_SIZE as u64)
            .serialize_into(&mut bytes, &state)
            .map_err(|_| MachineError::InvalidState)?;
        let checksum = Sha256::digest(&bytes);
        bytes.extend(checksum);
        if bytes.len() > MAX_STATE_SIZE {
            return Err(MachineError::InvalidState);
        }
        Ok(bytes)
    }

    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), MachineError> {
        use bincode::Options;
        use sha2::{Digest, Sha256};

        if !(104..=MAX_STATE_SIZE).contains(&bytes.len())
            || &bytes[..8] != STATE_VERSION
            || bytes[8..40] != self.cartridge_identity()
            || bytes[40..72] != self.bios_identity()
        {
            return Err(MachineError::InvalidState);
        }
        let (body, checksum) = bytes.split_at(bytes.len() - 32);
        if Sha256::digest(body).as_slice() != checksum {
            return Err(MachineError::InvalidState);
        }
        let state: Snapshot = bincode::DefaultOptions::new()
            .with_limit(MAX_STATE_SIZE as u64)
            .deserialize(&body[72..])
            .map_err(|_| MachineError::InvalidState)?;
        if !state.valid(self.master_hz()) {
            return Err(MachineError::InvalidState);
        }
        self.main = state.main;
        self.sound = state.sound;
        self.frame = state.frame;
        self.main_time = state.main_time;
        self.sound_time = state.sound_time;
        self.video_time = state.video_time;
        self.watchdog_resets = state.watchdog_resets;
        self.board.work = state.work;
        self.board.external_reset = false;
        self.board.backup_enabled = state.backup_enabled;
        self.board.card_lock1 = state.card_lock1;
        self.board.card_lock2 = state.card_lock2;
        self.board.card_registers = state.card_registers;
        self.board.cart_vectors = state.cart_vectors;
        self.board.cart_graphics = state.cart_graphics;
        self.board.program_bank = state.program_bank;
        self.board.watchdog = state.watchdog;
        self.board.sound_bus = state.sound_bus;
        self.board.video = state.video;
        self.board.line = 0;
        self.board.input = Input::default();
        Ok(())
    }
}

impl Snapshot {
    fn valid(&self, master: u32) -> bool {
        self.frame < u64::MAX / u64::from(MASTER_PER_FRAME) - 1
            && self.frame * u64::from(MASTER_PER_FRAME) == self.video_time
            && (0..=512).contains(&self.main_time.wrapping_sub(self.video_time))
            && (0..=512).contains(&self.sound_time.wrapping_sub(self.video_time))
            && self.work.len() == 65536
            && self.sound_bus.ram.len() == 2048
            && self.program_bank <= MAX_PROGRAM_BANK_OFFSET
            && self.program_bank.is_multiple_of(PROGRAM_BANK_SIZE)
            && self.sound_bus.bank.iter().all(|&bank| bank <= 255 << 14)
            && (1..=WATCHDOG).contains(&self.watchdog)
            && self.video.valid_state()
            && self.sound_bus.chip.valid_state(master)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rom::tests::{cart, firmware};
    use crate::z80::Bus as SoundPort;

    #[test]
    fn board_latches_switch_vectors_banks_and_saved_devices() {
        let mut machine = Machine::new(cart(), firmware(Mode::Mvs)).unwrap();
        assert_eq!(machine.pc(), 0xc00500);
        let board = &mut machine.board;
        assert_eq!(board.read_byte(0), 0);
        board.write_byte(0x3a0013, 0);
        assert_eq!(board.read_byte(0), 0x77);
        assert_eq!(board.read_byte(0x200000), 0x31);
        board.write_byte(0x2b92f1, 1);
        assert_eq!(board.read_byte(0x200000), 0x43);
        board.write_byte(0x2b92f0, 0);
        assert_eq!(board.read_byte(0x200000), 0x43);
        board.write_word(0x200000, 0x0100);
        assert_eq!(board.read_byte(0x200000), 0x31);
        board.write_word(0x100000, 0x1234);
        assert_eq!(board.read_word(0x110000), 0x1234);
        board.write_word(0x800000, 0x007b);
        assert_eq!(board.read_word(0x800000), 0xffff);
        board.write_byte(0x3a0005, 0);
        board.write_byte(0x3a0017, 0);
        board.write_word(0x800000, 0x007b);
        assert_eq!(board.read_word(0x800000), 0xff7b);
        board.write_word(0xd00000, 0x45e0);
        assert_eq!(board.read_word(0xd00000), 0xffff);
        board.write_byte(0x3a001d, 0);
        board.write_word(0xd00000, 0x45e0);
        assert_eq!(board.read_word(0xd00000), 0x45e0);
        machine.reset().unwrap();
        assert_eq!(machine.card()[0], 0x7b);
        assert_eq!(&machine.backup().unwrap()[..2], &[0x45, 0xe0]);
    }

    #[test]
    fn progbk1_latches_only_the_two_low_data_bits() {
        let mut cartridge = cart();
        cartridge.program.resize(5 << 20, 0);
        cartridge.program[3 << 20] = 0x54;
        cartridge.program[4 << 20] = 0x65;
        let mut machine = Machine::new(cartridge, firmware(Mode::Mvs)).unwrap();
        let board = &mut machine.board;
        assert_eq!(board.read_byte(0x200000), 0x31);
        for (bank, marker) in [0x31, 0x43, 0x54, 0x65].into_iter().enumerate() {
            for alias in (0..=0xfc).step_by(4) {
                let value = bank as u8 | alias;
                board.write_byte(0x2b92f1, value);
                assert_eq!(board.read_byte(0x200000), marker, "byte 0x{value:02x}");
                board.write_byte(0x2b92f1, (bank as u8 + 1) & 3);
                board.write_word(0x200000, 0xa500 | u16::from(value));
                assert_eq!(board.read_byte(0x200000), marker, "word 0xa5{value:02x}");
            }
        }
    }

    #[test]
    fn sound_command_ack_and_bank_port_control_the_board() {
        let mut machine = Machine::new(cart(), firmware(Mode::Aes)).unwrap();
        let board = &mut machine.board;
        board.write_byte(0x320000, 0x81);
        assert!(!board.sound_bus.nmi_edge);
        board.output(8, 0);
        assert!(board.sound_bus.nmi_edge);
        assert_eq!(board.input(0), 0x81);
        assert!(!board.sound_bus.request);
        assert!(!board.sound_bus.nmi_edge);
        board.output(0x0c, 0x98);
        assert_eq!(board.read_byte(0x320000), 0x98);
        board.write_byte(0x3a001b, 0);
        assert_eq!(SoundPort::read(board, 0x8000), 0x52);
        board.input(0x10b);
        assert_eq!(SoundPort::read(board, 0x8000), 0x93);
    }

    #[test]
    fn sound_rom_mapping_uses_sm1_only_on_mvs_before_cartridge_selection() {
        for (mode, power_on) in [(Mode::Aes, 0), (Mode::Mvs, 0x76)] {
            let mut machine = Machine::new(cart(), firmware(mode)).unwrap();
            let board = &mut machine.board;
            assert_eq!(SoundPort::read(board, 0), power_on);
            board.write_byte(0x3a001b, 0);
            assert_eq!(SoundPort::read(board, 0), 0);
            assert_eq!(SoundPort::read(board, 0x8000), 0x52);
            board.write_byte(0x3a000b, 0);
            assert_eq!(SoundPort::read(board, 0), power_on);
        }
    }

    #[test]
    fn run_frame_advances_one_video_period_and_watchdog_restarts_stalled_guest() {
        let mut machine = Machine::new(cart(), firmware(Mode::Aes)).unwrap();
        machine.board.watchdog = 24;
        machine.run_frame(Input::default()).unwrap();
        assert_eq!(machine.frame, 1);
        assert_eq!(machine.video_time, u64::from(MASTER_PER_FRAME));
        assert_eq!(machine.board.line, 0);
        assert_eq!(machine.watchdog_resets(), 1);
        assert!(machine.main_time - machine.video_time < 20);
        assert!(machine.sound_time - machine.video_time < 24);
    }

    #[test]
    fn wrong_mode_state_is_rejected_atomically() {
        let other = Machine::new(cart(), firmware(Mode::Mvs)).unwrap();
        let mut machine = Machine::new(cart(), firmware(Mode::Aes)).unwrap();
        let before = machine.save_state().unwrap();
        assert!(machine.load_state(&other.save_state().unwrap()).is_err());
        assert_eq!(machine.save_state().unwrap(), before);
    }
    #[test]
    fn reset_instruction_resets_peripherals_and_continues_current_cpu() {
        let mut rom = firmware(Mode::Aes);
        rom.program[0x500..0x504].copy_from_slice(&[0x4e, 0x70, 0x60, 0xfe]); // RESET; BRA ...
        let mut machine = Machine::new(cart(), rom).unwrap();
        machine.board.write_byte(0x2ffff1, 1);
        machine.board.video.bank = 1;
        machine.board.write_word(0x100000, 0x7134);
        machine.run_frame(Input::default()).unwrap();
        assert_eq!(machine.pc(), 0xc00502);
        assert_eq!(machine.board.video.bank, 0);
        assert_eq!(machine.board.program_bank, 0);
        assert_eq!(machine.board.read_word(0x100000), 0x7134);
    }
}
