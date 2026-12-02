//! Z80 sound CPU. The port bus receives all 16 address bits.

use std::fmt;

const S: u8 = 0x80;
const Z: u8 = 0x40;
const H: u8 = 0x10;
const PV: u8 = 4;
const N: u8 = 2;
const C: u8 = 1;

pub(crate) trait Bus {
    fn read(&mut self, address: u16) -> u8;
    fn write(&mut self, address: u16, value: u8);
    fn input(&mut self, port: u16) -> u8;
    fn output(&mut self, port: u16, value: u8);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Z80Fault {
    pub pc: u16,
    pub prefix: u8,
    pub opcode: u8,
}

impl fmt::Display for Z80Fault {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            output,
            "unsupported Z80 opcode ${:02x}:${:02x} at ${:04x}",
            self.prefix, self.opcode, self.pc
        )
    }
}

impl std::error::Error for Z80Fault {}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Z80 {
    registers: [u8; 8],
    alternate: [u8; 8],
    flags: u8,
    alternate_flags: u8,
    pub pc: u16,
    sp: u16,
    ixiy: [u16; 2],
    i: u8,
    r: u8,
    iff1: bool,
    iff2: bool,
    enable_delay: u8,
    interrupt_mode: u8,
    halted: bool,
}

impl Z80 {
    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        let byte = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        byte
    }

    fn refresh(&mut self) {
        self.r = (self.r & 128) | (self.r.wrapping_add(1) & 127);
    }

    fn word(&mut self, bus: &mut impl Bus) -> u16 {
        u16::from_le_bytes([self.fetch(bus), self.fetch(bus)])
    }

    fn pair(&self, index: usize) -> u16 {
        if index == 3 {
            self.sp
        } else {
            u16::from_be_bytes([self.registers[index * 2], self.registers[index * 2 + 1]])
        }
    }

    fn set_pair(&mut self, index: usize, value: u16) {
        if index == 3 {
            self.sp = value;
        } else {
            self.registers[index * 2..][..2].copy_from_slice(&value.to_be_bytes());
        }
    }

    fn reg(&self, bus: &mut impl Bus, index: usize) -> u8 {
        if index == 6 {
            bus.read(self.pair(2))
        } else {
            self.registers[index]
        }
    }

    fn set_reg(&mut self, bus: &mut impl Bus, index: usize, value: u8) {
        if index == 6 {
            bus.write(self.pair(2), value);
        } else {
            self.registers[index] = value;
        }
    }

    fn push(&mut self, bus: &mut impl Bus, value: u16) {
        let [high, low] = value.to_be_bytes();
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, high);
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, low);
    }

    fn pop(&mut self, bus: &mut impl Bus) -> u16 {
        let value = u16::from_le_bytes([bus.read(self.sp), bus.read(self.sp.wrapping_add(1))]);
        self.sp = self.sp.wrapping_add(2);
        value
    }

    fn jump_relative(&mut self, offset: u8) {
        self.pc = self.pc.wrapping_add_signed(i16::from(offset as i8));
    }

    fn condition(&self, code: u8) -> bool {
        let flag = [Z, C, PV, S][usize::from(code >> 1)];
        (self.flags & flag != 0) == (code & 1 != 0)
    }

    pub fn step(&mut self, bus: &mut impl Bus, nmi: bool, irq: bool) -> Result<u32, Z80Fault> {
        if nmi || (irq && self.iff1 && self.enable_delay == 0) {
            self.refresh();
            self.halted = false;
            if !nmi {
                self.iff2 = false;
            }
            self.iff1 = false;
            self.push(bus, self.pc);
            if nmi {
                self.pc = 0x66;
                return Ok(11);
            }
            if self.interrupt_mode == 2 {
                let vector = u16::from_be_bytes([self.i, 0xff]);
                self.pc = u16::from_le_bytes([bus.read(vector), bus.read(vector.wrapping_add(1))]);
                return Ok(19);
            }
            // The un-driven interrupt data bus supplies FF (RST 38h) in IM 0.
            self.pc = 0x38;
            return Ok(13);
        }
        self.refresh();
        self.enable_delay = self.enable_delay.saturating_sub(1);
        if self.halted {
            return Ok(4);
        }
        let pc = self.pc;
        let op = self.fetch(bus);
        self.execute(bus, pc, op)
    }

    fn execute(&mut self, bus: &mut impl Bus, pc: u16, op: u8) -> Result<u32, Z80Fault> {
        let dest = usize::from((op >> 3) & 7);
        let source = usize::from(op & 7);
        let pair = dest >> 1;
        match op {
            0x00 => Ok(4),
            0x76 => {
                self.halted = true;
                Ok(4)
            }
            0x40..=0x7f => {
                let value = self.reg(bus, source);
                self.set_reg(bus, dest, value);
                Ok(if source == 6 || dest == 6 { 7 } else { 4 })
            }
            0x80..=0xbf => {
                let value = self.reg(bus, source);
                self.alu(dest, value);
                Ok(if source == 6 { 7 } else { 4 })
            }
            0x06..=0x3e if source == 6 => {
                let value = self.fetch(bus);
                self.set_reg(bus, dest, value);
                Ok(if dest == 6 { 10 } else { 7 })
            }
            0x04..=0x3d if matches!(source, 4 | 5) => {
                let old = self.reg(bus, dest);
                let dec = source == 5;
                let value = if dec {
                    old.wrapping_sub(1)
                } else {
                    old.wrapping_add(1)
                };
                self.set_reg(bus, dest, value);
                self.flags = (self.flags & C)
                    | sz(value)
                    | if (old ^ value) & 16 != 0 { H } else { 0 }
                    | if old == if dec { 128 } else { 127 } {
                        PV
                    } else {
                        0
                    }
                    | if dec { N } else { 0 };
                Ok(if dest == 6 { 11 } else { 4 })
            }
            0x01 | 0x11 | 0x21 | 0x31 => {
                let value = self.word(bus);
                self.set_pair(pair, value);
                Ok(10)
            }
            0x03 | 0x13 | 0x23 | 0x33 | 0x0b | 0x1b | 0x2b | 0x3b => {
                let value = self.pair(pair);
                self.set_pair(
                    pair,
                    if op & 8 == 0 {
                        value.wrapping_add(1)
                    } else {
                        value.wrapping_sub(1)
                    },
                );
                Ok(6)
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let old = self.pair(2);
                let right = self.pair(pair);
                let (value, carry) = old.overflowing_add(right);
                self.flags = (self.flags & (S | Z | PV))
                    | ((value >> 8) as u8 & 0x28)
                    | if carry { C } else { 0 }
                    | if (value ^ old ^ right) & 0x1000 != 0 {
                        H
                    } else {
                        0
                    };
                self.set_pair(2, value);
                Ok(11)
            }
            0x02 | 0x12 => {
                bus.write(self.pair(pair), self.registers[7]);
                Ok(7)
            }
            0x0a | 0x1a => {
                self.registers[7] = bus.read(self.pair(pair));
                Ok(7)
            }
            0x22 | 0x2a | 0x32 | 0x3a => {
                let address = self.word(bus);
                match op {
                    0x22 => {
                        let [lo, hi] = self.pair(2).to_le_bytes();
                        bus.write(address, lo);
                        bus.write(address.wrapping_add(1), hi);
                    }
                    0x2a => self.set_pair(
                        2,
                        u16::from_le_bytes([bus.read(address), bus.read(address.wrapping_add(1))]),
                    ),
                    0x32 => bus.write(address, self.registers[7]),
                    _ => self.registers[7] = bus.read(address),
                }
                Ok(if op & 16 == 0 { 16 } else { 13 })
            }
            0x07 | 0x0f | 0x17 | 0x1f => {
                let value = self.rotate(self.registers[7], dest);
                self.registers[7] = value;
                self.flags = (self.flags & (S | Z | PV | C)) | (value & 0x28);
                Ok(4)
            }
            0x08 => {
                std::mem::swap(&mut self.registers[7], &mut self.alternate[7]);
                std::mem::swap(&mut self.flags, &mut self.alternate_flags);
                Ok(4)
            }
            0x10 | 0x18 | 0x20 | 0x28 | 0x30 | 0x38 => {
                let offset = self.fetch(bus);
                let taken = if op == 0x10 {
                    self.registers[0] = self.registers[0].wrapping_sub(1);
                    self.registers[0] != 0
                } else {
                    op == 0x18 || self.condition(dest as u8 - 4)
                };
                if taken {
                    self.jump_relative(offset);
                }
                Ok(if taken { 12 } else { 7 } + u32::from(op == 0x10))
            }
            0x27 => {
                let old = self.registers[7];
                let subtract = self.flags & N != 0;
                let carry = self.flags & C != 0 || (!subtract && old > 0x99);
                let correction = if self.flags & H != 0 || (!subtract && old & 15 > 9) {
                    6
                } else {
                    0
                } | if carry { 0x60 } else { 0 };
                let result = if subtract {
                    old.wrapping_sub(correction)
                } else {
                    old.wrapping_add(correction)
                };
                self.registers[7] = result;
                self.flags = (self.flags & N)
                    | szp(result)
                    | if carry { C } else { 0 }
                    | if (old ^ result) & 16 != 0 { H } else { 0 };
                Ok(4)
            }
            0x2f => {
                self.registers[7] = !self.registers[7];
                self.flags = (self.flags & (S | Z | PV | C)) | H | N | (self.registers[7] & 0x28);
                Ok(4)
            }
            0x37 | 0x3f => {
                let complement = op == 0x3f && self.flags & C != 0;
                self.flags = (self.flags & (S | Z | PV))
                    | (self.registers[7] & 0x28)
                    | if complement { H } else { C };
                Ok(4)
            }
            0xc2..=0xfa if source == 2 || op == 0xc3 => {
                let address = self.word(bus);
                if op == 0xc3 || self.condition(dest as u8) {
                    self.pc = address;
                }
                Ok(10)
            }
            0xc4..=0xfc if source == 4 || op == 0xcd => {
                let address = self.word(bus);
                if op == 0xcd || self.condition(dest as u8) {
                    self.push(bus, self.pc);
                    self.pc = address;
                    Ok(17)
                } else {
                    Ok(10)
                }
            }
            0xc0..=0xf8 if source == 0 || op == 0xc9 => {
                let taken = op == 0xc9 || self.condition(dest as u8);
                if taken {
                    self.pc = self.pop(bus);
                }
                Ok(if op == 0xc9 {
                    10
                } else if taken {
                    11
                } else {
                    5
                })
            }
            0xc7..=0xff if source == 7 => {
                self.push(bus, self.pc);
                self.pc = u16::from(op & 0x38);
                Ok(11)
            }
            0xc6..=0xfe if source == 6 => {
                let value = self.fetch(bus);
                self.alu(dest, value);
                Ok(7)
            }
            0xc1 | 0xd1 | 0xe1 | 0xf1 => {
                let value = self.pop(bus);
                if pair == 3 {
                    [self.registers[7], self.flags] = value.to_be_bytes();
                } else {
                    self.set_pair(pair, value);
                }
                Ok(10)
            }
            0xc5 | 0xd5 | 0xe5 | 0xf5 => {
                let value = if pair == 3 {
                    u16::from_be_bytes([self.registers[7], self.flags])
                } else {
                    self.pair(pair)
                };
                self.push(bus, value);
                Ok(11)
            }
            0xd3 | 0xdb => {
                let port = u16::from_be_bytes([self.registers[7], self.fetch(bus)]);
                if op == 0xd3 {
                    bus.output(port, self.registers[7]);
                } else {
                    self.registers[7] = bus.input(port);
                }
                Ok(11)
            }
            0xd9 => {
                self.registers[..6].swap_with_slice(&mut self.alternate[..6]);
                Ok(4)
            }
            0xe3 => {
                let [lo, hi] = self.pair(2).to_le_bytes();
                let low = bus.read(self.sp);
                let high = bus.read(self.sp.wrapping_add(1));
                bus.write(self.sp.wrapping_add(1), hi);
                bus.write(self.sp, lo);
                self.set_pair(2, u16::from_le_bytes([low, high]));
                Ok(19)
            }
            0xe9 => {
                self.pc = self.pair(2);
                Ok(4)
            }
            0xeb => {
                let de = self.pair(1);
                self.set_pair(1, self.pair(2));
                self.set_pair(2, de);
                Ok(4)
            }
            0xf3 => {
                self.iff1 = false;
                self.iff2 = false;
                self.enable_delay = 0;
                Ok(4)
            }
            0xf9 => {
                self.sp = self.pair(2);
                Ok(6)
            }
            0xfb => {
                self.iff1 = true;
                self.iff2 = true;
                self.enable_delay = 1;
                Ok(4)
            }
            0xcb => {
                self.refresh();
                let op = self.fetch(bus);
                let index = usize::from(op & 7);
                let value = self.reg(bus, index);
                if let Some(value) = self.bit_operation(op, value, value) {
                    self.set_reg(bus, index, value);
                }
                Ok(if index != 6 {
                    8
                } else if op >> 6 == 1 {
                    12
                } else {
                    15
                })
            }
            0xdd | 0xfd => self.indexed(bus, pc, op),
            0xed => {
                self.refresh();
                let op = self.fetch(bus);
                let index = usize::from((op >> 3) & 7);
                match op {
                    0x40..=0x78 if op & 7 == 0 => {
                        let value = bus.input(self.pair(0));
                        if index != 6 {
                            self.registers[index] = value;
                        }
                        self.flags = (self.flags & C) | szp(value);
                        Ok(12)
                    }
                    0x41..=0x79 if op & 7 == 1 => {
                        bus.output(
                            self.pair(0),
                            if index == 6 { 0 } else { self.registers[index] },
                        );
                        Ok(12)
                    }
                    0x42..=0x7a if op & 7 == 2 => {
                        let left = self.pair(2);
                        let right = self.pair(index >> 1);
                        let carry = u32::from(self.flags & C);
                        let subtract = op & 8 == 0;
                        let (wide_left, wide_right) = (u32::from(left), u32::from(right));
                        let result = if subtract {
                            wide_left.wrapping_sub(wide_right + carry)
                        } else {
                            wide_left + wide_right + carry
                        };
                        let value = result as u16;
                        self.set_pair(2, value);
                        self.flags = (sz((value >> 8) as u8) & !Z)
                            | if value == 0 { Z } else { 0 }
                            | if subtract { N } else { 0 }
                            | if result & 0x10000 != 0 { C } else { 0 }
                            | if (left ^ right ^ value) & 0x1000 != 0 {
                                H
                            } else {
                                0
                            }
                            | if ((left ^ right ^ if subtract { 0 } else { 65535 })
                                & (left ^ value))
                                & 0x8000
                                != 0
                            {
                                PV
                            } else {
                                0
                            };
                        Ok(15)
                    }
                    0x43..=0x7b if op & 7 == 3 => {
                        let address = self.word(bus);
                        if op & 8 == 0 {
                            let [lo, hi] = self.pair(index >> 1).to_le_bytes();
                            bus.write(address, lo);
                            bus.write(address.wrapping_add(1), hi);
                        } else {
                            let value = u16::from_le_bytes([
                                bus.read(address),
                                bus.read(address.wrapping_add(1)),
                            ]);
                            self.set_pair(index >> 1, value);
                        }
                        Ok(20)
                    }
                    0x44..=0x7c if op & 7 == 4 => {
                        let value = std::mem::take(&mut self.registers[7]);
                        self.alu(2, value);
                        Ok(8)
                    }
                    0x45 | 0x4d | 0x55 | 0x5d | 0x65 | 0x6d | 0x75 | 0x7d => {
                        self.pc = self.pop(bus);
                        self.iff1 = self.iff2;
                        Ok(14)
                    }
                    0x46 | 0x4e | 0x56 | 0x5e | 0x66 | 0x6e | 0x76 | 0x7e => {
                        self.interrupt_mode = match op & 0x18 {
                            0x10 => 1,
                            0x18 => 2,
                            _ => 0,
                        };
                        Ok(8)
                    }
                    0x47 => {
                        self.i = self.registers[7];
                        Ok(9)
                    }
                    0x4f => {
                        self.r = self.registers[7];
                        Ok(9)
                    }
                    0x57 | 0x5f => {
                        self.registers[7] = if op == 0x57 { self.i } else { self.r };
                        self.flags = (self.flags & C)
                            | sz(self.registers[7])
                            | if self.iff2 { PV } else { 0 };
                        Ok(9)
                    }
                    0x67 | 0x6f => {
                        let address = self.pair(2);
                        let memory = bus.read(address);
                        let acc = self.registers[7];
                        let (out, nibble) = if op == 0x6f {
                            ((memory << 4) | (acc & 15), memory >> 4)
                        } else {
                            (((acc & 15) << 4) | (memory >> 4), memory & 15)
                        };
                        bus.write(address, out);
                        self.registers[7] = (acc & 0xf0) | nibble;
                        self.flags = (self.flags & C) | szp(self.registers[7]);
                        Ok(18)
                    }
                    0xa0..=0xbb if op & 4 == 0 => Ok(self.block(bus, op)),
                    _ => Err(Z80Fault {
                        pc,
                        prefix: 0xed,
                        opcode: op,
                    }),
                }
            }
            _ => Err(Z80Fault {
                pc,
                prefix: 0,
                opcode: op,
            }),
        }
    }

    fn bit_operation(&mut self, op: u8, old: u8, undocumented: u8) -> Option<u8> {
        let bit = usize::from((op >> 3) & 7);
        Some(match op >> 6 {
            0 => {
                let value = self.rotate(old, bit);
                self.flags = (self.flags & C) | szp(value);
                value
            }
            1 => {
                let masked = old & (1 << bit);
                self.flags = (self.flags & C)
                    | H
                    | (undocumented & 0x28)
                    | if masked == 0 { Z | PV } else { masked & S };
                return None;
            }
            2 => old & !(1 << bit),
            _ => old | (1 << bit),
        })
    }

    fn block(&mut self, bus: &mut impl Bus, op: u8) -> u32 {
        let step = if op & 8 != 0 { -1 } else { 1 };
        let hl = self.pair(2);
        let bc = self.pair(0);
        let a = self.registers[7];
        let kind = op & 3;
        let next = hl.wrapping_add_signed(step);
        self.set_pair(2, next);
        let again = match kind {
            0 | 1 => {
                let value = bus.read(hl);
                let count = bc.wrapping_sub(1);
                self.set_pair(0, count);
                if kind == 0 {
                    let de = self.pair(1);
                    bus.write(de, value);
                    self.set_pair(1, de.wrapping_add_signed(step));
                    let sum = a.wrapping_add(value);
                    self.flags = (self.flags & (S | Z | C))
                        | (sum & 8)
                        | ((sum & 2) << 4)
                        | if count != 0 { PV } else { 0 };
                    count != 0
                } else {
                    let diff = a.wrapping_sub(value);
                    let half = (a ^ value ^ diff) & 16 != 0;
                    let adjusted = diff.wrapping_sub(u8::from(half));
                    self.flags = (self.flags & C)
                        | N
                        | (sz(diff) & (S | Z))
                        | (adjusted & 8)
                        | ((adjusted & 2) << 4)
                        | if count != 0 { PV } else { 0 }
                        | if half { H } else { 0 };
                    count != 0 && diff != 0
                }
            }
            _ => {
                let b = self.registers[0].wrapping_sub(1);
                self.registers[0] = b;
                let (value, adjust) = if kind == 2 {
                    let value = bus.input(bc);
                    bus.write(hl, value);
                    (value, (bc as u8).wrapping_add_signed(step as i8))
                } else {
                    let value = bus.read(hl);
                    bus.output(self.pair(0), value);
                    (value, next as u8)
                };
                let (sum, carry) = value.overflowing_add(adjust);
                self.flags = sz(b)
                    | if carry { H | C } else { 0 }
                    | if value & 128 != 0 { N } else { 0 }
                    | (szp((sum & 7) ^ b) & PV);
                b != 0
            }
        };
        if op & 16 != 0 && again {
            self.pc = self.pc.wrapping_sub(2);
            21
        } else {
            16
        }
    }

    fn indexed(&mut self, bus: &mut impl Bus, pc: u16, mut prefix: u8) -> Result<u32, Z80Fault> {
        let mut prefixes = 1;
        let op = loop {
            self.refresh();
            let op = self.fetch(bus);
            if !matches!(op, 0xdd | 0xfd) {
                break op;
            }
            if prefixes == 16 {
                return Err(Z80Fault {
                    pc,
                    prefix,
                    opcode: op,
                });
            }
            prefix = op;
            prefixes += 1;
        };
        let index = usize::from(prefix == 0xfd);
        let ix = self.ixiy[index];
        let dest = usize::from((op >> 3) & 7);
        let source = usize::from(op & 7);
        let cycles = match op {
            0x21 => {
                self.ixiy[index] = self.word(bus);
                10
            }
            0x22 | 0x2a => {
                let address = self.word(bus);
                if op == 0x22 {
                    let [low, high] = ix.to_le_bytes();
                    bus.write(address, low);
                    bus.write(address.wrapping_add(1), high);
                } else {
                    self.ixiy[index] =
                        u16::from_le_bytes([bus.read(address), bus.read(address.wrapping_add(1))]);
                }
                16
            }
            0x23 | 0x2b => {
                self.ixiy[index] = ix.wrapping_add_signed(if op == 0x23 { 1 } else { -1 });
                6
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let right = if dest == 5 { ix } else { self.pair(dest >> 1) };
                let (value, carry) = ix.overflowing_add(right);
                self.ixiy[index] = value;
                self.flags = (self.flags & (S | Z | PV))
                    | ((value >> 8) as u8 & 0x28)
                    | if carry { C } else { 0 }
                    | if (value ^ ix ^ right) & 0x1000 != 0 {
                        H
                    } else {
                        0
                    };
                11
            }
            0xe1 => {
                self.ixiy[index] = self.pop(bus);
                10
            }
            0xe5 => {
                self.push(bus, ix);
                11
            }
            0xe9 => {
                self.pc = ix;
                4
            }
            0xf9 => {
                self.sp = ix;
                6
            }
            0xe3 => {
                let [low, high] = ix.to_le_bytes();
                let previous =
                    u16::from_le_bytes([bus.read(self.sp), bus.read(self.sp.wrapping_add(1))]);
                bus.write(self.sp.wrapping_add(1), high);
                bus.write(self.sp, low);
                self.ixiy[index] = previous;
                19
            }
            0xcb => {
                let address = ix.wrapping_add_signed(i16::from(self.fetch(bus) as i8));
                let code = self.fetch(bus);
                let old = bus.read(address);
                if let Some(value) = self.bit_operation(code, old, (address >> 8) as u8) {
                    bus.write(address, value);
                    if code & 7 != 6 {
                        self.registers[usize::from(code & 7)] = value;
                    }
                    19
                } else {
                    16
                }
            }
            0x34..=0x36 => {
                let address = ix.wrapping_add_signed(i16::from(self.fetch(bus) as i8));
                if op == 0x36 {
                    let value = self.fetch(bus);
                    bus.write(address, value);
                    15
                } else {
                    let old = bus.read(address);
                    let dec = op == 0x35;
                    let value = if dec {
                        old.wrapping_sub(1)
                    } else {
                        old.wrapping_add(1)
                    };
                    self.flags = (self.flags & C)
                        | sz(value)
                        | if (old ^ value) & 16 != 0 { H } else { 0 }
                        | if old == if dec { 128 } else { 127 } {
                            PV
                        } else {
                            0
                        }
                        | if dec { N } else { 0 };
                    bus.write(address, value);
                    19
                }
            }
            0x40..=0x7f if op != 0x76 && (source == 6 || dest == 6) => {
                let address = ix.wrapping_add_signed(i16::from(self.fetch(bus) as i8));
                if source == 6 {
                    self.registers[dest] = bus.read(address);
                } else {
                    bus.write(address, self.registers[source]);
                }
                15
            }
            0x80..=0xbf if source == 6 => {
                let address = ix.wrapping_add_signed(i16::from(self.fetch(bus) as i8));
                self.alu(dest, bus.read(address));
                15
            }
            0x24..=0x2e if matches!(source, 4..=6) => {
                let hl = self.pair(2);
                self.set_pair(2, ix);
                let cycles = self.execute(bus, pc, op)?;
                self.ixiy[index] = self.pair(2);
                self.set_pair(2, hl);
                cycles
            }
            0x40..=0xbf if (op < 0x80 && matches!(dest, 4 | 5)) || matches!(source, 4 | 5) => {
                let hl = self.pair(2);
                self.set_pair(2, ix);
                let cycles = self.execute(bus, pc, op)?;
                self.ixiy[index] = self.pair(2);
                self.set_pair(2, hl);
                cycles
            }
            _ => self.execute(bus, pc, op)?,
        };
        Ok(cycles + prefixes * 4)
    }

    fn alu(&mut self, kind: usize, right: u8) {
        let left = self.registers[7];
        let value = match kind {
            4 => left & right,
            5 => left ^ right,
            6 => left | right,
            _ => {
                let carry = u16::from(kind & 1 != 0 && kind != 7 && self.flags & C != 0);
                let subtract = matches!(kind, 2 | 3 | 7);
                let amount = u16::from(right) + carry;
                let wide = if subtract {
                    u16::from(left).wrapping_sub(amount)
                } else {
                    u16::from(left) + amount
                };
                let result = wide as u8;
                self.flags = sz(result)
                    | if subtract { N } else { 0 }
                    | if wide & 0x100 != 0 { C } else { 0 }
                    | if (left ^ right ^ result) & 16 != 0 {
                        H
                    } else {
                        0
                    }
                    | if ((left ^ right ^ if subtract { 0 } else { 255 }) & (left ^ result) & 128)
                        != 0
                    {
                        PV
                    } else {
                        0
                    };
                if kind == 7 {
                    self.flags = (self.flags & !0x28) | (right & 0x28);
                } else {
                    self.registers[7] = result;
                }
                return;
            }
        };
        self.registers[7] = value;
        self.flags = szp(value) | if kind == 4 { H } else { 0 };
    }

    fn rotate(&mut self, value: u8, op: usize) -> u8 {
        let carry = self.flags & C;
        let left = op & 1 == 0;
        self.flags = (self.flags & !C) | (if left { value >> 7 } else { value & 1 });
        match op {
            0 => value.rotate_left(1),
            1 => value.rotate_right(1),
            2 => (value << 1) | carry,
            3 => (value >> 1) | (carry << 7),
            4 => value << 1,
            5 => ((value as i8) >> 1) as u8,
            6 => (value << 1) | 1,
            _ => value >> 1,
        }
    }
}

fn sz(value: u8) -> u8 {
    (value & 0xa8) | if value == 0 { Z } else { 0 }
}
fn szp(value: u8) -> u8 {
    sz(value) | if value.count_ones() & 1 == 0 { PV } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestBus {
        memory: Vec<u8>,
        ports: Vec<(u16, u8)>,
    }

    impl TestBus {
        fn fixture(program: &[u8]) -> Self {
            let mut memory = vec![0; 65536];
            memory[..program.len()].copy_from_slice(program);
            Self {
                memory,
                ports: Vec::new(),
            }
        }
    }

    impl Bus for TestBus {
        fn read(&mut self, address: u16) -> u8 {
            self.memory[usize::from(address)]
        }
        fn write(&mut self, address: u16, value: u8) {
            self.memory[usize::from(address)] = value;
        }
        fn input(&mut self, port: u16) -> u8 {
            self.ports.push((port, 0xab));
            0xab
        }
        fn output(&mut self, port: u16, value: u8) {
            self.ports.push((port, value));
        }
    }

    #[test]
    fn indexed_bit_operations_and_block_transfer() {
        // LD IX,$2000; LD (IX-1),$81; RLC (IX-1),B; LD HL,$1fff;
        // LD DE,$4000; LD BC,2; LDIR.
        let mut bus = TestBus::fixture(&[
            0xdd, 0x21, 0, 0x20, 0xdd, 0x36, 0xff, 0x81, 0xdd, 0xcb, 0xff, 0, 0x21, 0xff, 0x1f,
            0x11, 0, 0x40, 0x01, 2, 0, 0xed, 0xb0,
        ]);
        let mut cpu = Z80::default();
        assert_eq!(cpu.step(&mut bus, false, false), Ok(14));
        assert_eq!(cpu.step(&mut bus, false, false), Ok(19));
        assert_eq!(cpu.step(&mut bus, false, false), Ok(23));
        assert_eq!(cpu.registers[0], 3);
        assert_eq!(cpu.flags, PV | C);
        bus.memory[0x2000] = 0x52;
        for _ in 0..3 {
            cpu.step(&mut bus, false, false).unwrap();
        }
        assert_eq!(cpu.step(&mut bus, false, false), Ok(21));
        assert_eq!(cpu.step(&mut bus, false, false), Ok(16));
        assert_eq!(&bus.memory[0x4000..0x4002], &[3, 0x52]);
        assert_eq!(cpu.pair(0), 0);
    }

    #[test]
    fn ei_delays_irq_and_nmi_preserves_enable_for_retn() {
        let mut bus = TestBus::fixture(&[0x31, 0xfe, 0xff, 0xfb, 0x76, 0x00]);
        bus.memory[0x66..0x68].copy_from_slice(&[0xed, 0x45]);
        let mut cpu = Z80::default();
        cpu.step(&mut bus, false, false).unwrap();
        cpu.step(&mut bus, false, true).unwrap();
        assert_eq!(cpu.step(&mut bus, false, true), Ok(4));
        assert!(cpu.halted);
        assert_eq!(cpu.step(&mut bus, true, true), Ok(11));
        assert_eq!(cpu.pc, 0x66);
        assert_eq!(&bus.memory[0xfffc..0xfffe], &[5, 0]);
        assert_eq!(cpu.step(&mut bus, false, true), Ok(14));
        assert_eq!(cpu.pc, 5);
        assert_eq!(cpu.step(&mut bus, false, true), Ok(13));
        assert_eq!(cpu.pc, 0x38);
    }

    #[test]
    fn nested_nmis_preserve_interrupt_enable_through_both_returns() {
        // LD SP,$FFFE; EI; NOP, with RETN at the NMI vector.
        let mut bus = TestBus::fixture(&[0x31, 0xfe, 0xff, 0xfb, 0x00]);
        bus.memory[0x66..0x68].copy_from_slice(&[0xed, 0x45]);
        let mut cpu = Z80::default();
        for _ in 0..3 {
            cpu.step(&mut bus, false, false).unwrap();
        }
        for _ in 0..2 {
            assert_eq!(cpu.step(&mut bus, true, false), Ok(11));
            assert_eq!(cpu.pc, 0x66);
        }
        for return_pc in [0x66, 5] {
            assert_eq!(cpu.step(&mut bus, false, false), Ok(14));
            assert_eq!(cpu.pc, return_pc);
        }
        assert_eq!(cpu.sp, 0xfffe);
        assert_eq!(cpu.step(&mut bus, false, true), Ok(13));
        assert_eq!(cpu.pc, 0x38);
    }

    #[test]
    fn immediate_and_c_port_access_send_the_full_address() {
        let mut bus = TestBus::fixture(&[0x3e, 0x12, 0xd3, 7, 0xdb, 8, 0x01, 9, 0x42, 0xed, 0x78]);
        let mut cpu = Z80::default();
        for _ in 0..5 {
            cpu.step(&mut bus, false, false).unwrap();
        }
        assert_eq!(bus.ports, [(0x1207, 0x12), (0x1208, 0xab), (0x4209, 0xab)]);
        assert_eq!(cpu.registers[7], 0xab);
    }
}
