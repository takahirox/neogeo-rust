//! Motorola 68000 interpreter. Each step performs bus transactions in order
//! and reports elapsed CPU clocks to the machine scheduler.

use std::fmt;

const C: u16 = 1;
const V: u16 = 2;
const Z: u16 = 4;
const N: u16 = 8;
const X: u16 = 16;
const SUPERVISOR: u16 = 0x2000;

pub(crate) trait Bus {
    fn read_byte(&mut self, address: u32) -> u8;
    fn write_byte(&mut self, address: u32, value: u8);
    fn reset_peripherals(&mut self) {}

    fn read_word(&mut self, address: u32) -> u16 {
        u16::from_be_bytes([
            self.read_byte(address),
            self.read_byte(address.wrapping_add(1)),
        ])
    }

    fn write_word(&mut self, address: u32, value: u16) {
        let [hi, lo] = value.to_be_bytes();
        self.write_byte(address, hi);
        self.write_byte(address.wrapping_add(1), lo);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuFault {
    Alignment { address: u32, write: bool },
}

impl fmt::Display for CpuFault {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Alignment { address, write } => write!(
                output,
                "unaligned 68000 {} at ${address:06x}",
                if *write { "write" } else { "read" }
            ),
        }
    }
}

impl std::error::Error for CpuFault {}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct M68k {
    pub d: [u32; 8],
    pub a: [u32; 8],
    pub pc: u32,
    pub sr: u16,
    inactive_sp: u32,
    stopped: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Size {
    Byte,
    Word,
    Long,
}

impl Size {
    fn standard(code: u16) -> Option<Self> {
        match code {
            0 => Some(Self::Byte),
            1 => Some(Self::Word),
            2 => Some(Self::Long),
            _ => None,
        }
    }

    fn bits(self) -> u32 {
        match self {
            Self::Byte => 8,
            Self::Word => 16,
            Self::Long => 32,
        }
    }

    fn mask(self) -> u32 {
        u32::MAX >> (32 - self.bits())
    }
    fn sign(self) -> u32 {
        1 << (self.bits() - 1)
    }
    fn extend(self, value: u32) -> u32 {
        (((value << (32 - self.bits())) as i32) >> (32 - self.bits())) as u32
    }
    fn increment(self, reg: usize) -> u32 {
        if self == Self::Byte && reg == 7 {
            2
        } else {
            self.bits() / 8
        }
    }
}

#[derive(Clone, Copy)]
enum Operand {
    Data(usize),
    Address(usize),
    Memory(u32),
    Immediate(u32),
}

impl Operand {
    fn read(self, cpu: &M68k, bus: &mut impl Bus, size: Size) -> Result<u32, CpuFault> {
        let value = match self {
            Self::Data(index) => cpu.d[index],
            Self::Address(index) => cpu.a[index],
            Self::Memory(address) => return read(bus, size, address),
            Self::Immediate(value) => value,
        };
        Ok(value & size.mask())
    }

    fn write(
        self,
        cpu: &mut M68k,
        bus: &mut impl Bus,
        size: Size,
        value: u32,
    ) -> Result<(), CpuFault> {
        match self {
            Self::Data(index) => {
                cpu.d[index] = (cpu.d[index] & !size.mask()) | (value & size.mask())
            }
            Self::Address(index) => cpu.a[index] = size.extend(value),
            Self::Memory(address) => write(bus, size, address, value)?,
            Self::Immediate(_) => unreachable!("decoder rejected immediate destination"),
        }
        Ok(())
    }
}

fn read(bus: &mut impl Bus, size: Size, address: u32) -> Result<u32, CpuFault> {
    let address = address & 0xffffff;
    if size == Size::Byte {
        return Ok(bus.read_byte(address).into());
    }
    if address & 1 != 0 {
        return Err(CpuFault::Alignment {
            address,
            write: false,
        });
    }
    let high = u32::from(bus.read_word(address));
    Ok(if size == Size::Long {
        (high << 16) | u32::from(bus.read_word((address + 2) & 0xffffff))
    } else {
        high
    })
}

fn write(bus: &mut impl Bus, size: Size, address: u32, value: u32) -> Result<(), CpuFault> {
    let address = address & 0xffffff;
    if size == Size::Byte {
        bus.write_byte(address, value as u8);
        return Ok(());
    }
    if address & 1 != 0 {
        return Err(CpuFault::Alignment {
            address,
            write: true,
        });
    }
    if size == Size::Long {
        bus.write_word(address, (value >> 16) as u16);
        bus.write_word((address + 2) & 0xffffff, value as u16);
    } else {
        bus.write_word(address, value as u16);
    }
    Ok(())
}

impl M68k {
    pub(crate) fn reset(bus: &mut impl Bus) -> Result<Self, CpuFault> {
        let mut cpu = Self {
            d: [0; 8],
            a: [0; 8],
            pc: 0,
            sr: 0x2700,
            inactive_sp: 0,
            stopped: false,
        };
        cpu.a[7] = read(bus, Size::Long, 0)?;
        cpu.pc = read(bus, Size::Long, 4)?;
        Ok(cpu)
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> Result<u16, CpuFault> {
        let value = read(bus, Size::Word, self.pc)? as u16;
        self.pc = self.pc.wrapping_add(2);
        Ok(value)
    }

    fn immediate(&mut self, bus: &mut impl Bus, size: Size) -> Result<u32, CpuFault> {
        let high = u32::from(self.fetch(bus)?);
        Ok(if size == Size::Long {
            (high << 16) | u32::from(self.fetch(bus)?)
        } else {
            high & size.mask()
        })
    }

    fn index(&mut self, bus: &mut impl Bus, base: u32) -> Result<u32, CpuFault> {
        let extension = self.fetch(bus)?;
        let index = usize::from((extension >> 12) & 7);
        let value = if extension & 0x8000 != 0 {
            self.a[index]
        } else {
            self.d[index]
        };
        let value = if extension & 0x0800 != 0 {
            value
        } else {
            Size::Word.extend(value)
        };
        Ok(base
            .wrapping_add(value)
            .wrapping_add(Size::Byte.extend(extension.into())))
    }

    fn operand(&mut self, bus: &mut impl Bus, ea: u16, size: Size) -> Result<Operand, CpuFault> {
        let reg = usize::from(ea & 7);
        Ok(match ea >> 3 {
            0 => Operand::Data(reg),
            1 => Operand::Address(reg),
            2 => Operand::Memory(self.a[reg]),
            3 => {
                let address = self.a[reg];
                self.a[reg] = address.wrapping_add(size.increment(reg));
                Operand::Memory(address)
            }
            4 => {
                self.a[reg] = self.a[reg].wrapping_sub(size.increment(reg));
                Operand::Memory(self.a[reg])
            }
            5 => Operand::Memory(
                self.a[reg].wrapping_add(Size::Word.extend(self.fetch(bus)?.into())),
            ),
            6 => Operand::Memory(self.index(bus, self.a[reg])?),
            _ => match reg {
                0 => Operand::Memory(Size::Word.extend(self.fetch(bus)?.into())),
                1 => Operand::Memory(self.immediate(bus, Size::Long)?),
                2 => Operand::Memory(
                    self.pc
                        .wrapping_add(Size::Word.extend(self.fetch(bus)?.into())),
                ),
                3 => Operand::Memory(self.index(bus, self.pc)?),
                4 => Operand::Immediate(self.immediate(bus, size)?),
                _ => unreachable!("decoder rejected reserved addressing mode"),
            },
        })
    }

    fn set_sr(&mut self, value: u16) {
        if (self.sr ^ value) & SUPERVISOR != 0 {
            std::mem::swap(&mut self.a[7], &mut self.inactive_sp);
        }
        self.sr = value & 0xa71f;
    }

    fn push(&mut self, bus: &mut impl Bus, size: Size, value: u32) -> Result<(), CpuFault> {
        self.a[7] = self.a[7].wrapping_sub(size.increment(7));
        write(bus, size, self.a[7], value)
    }

    fn pop(&mut self, bus: &mut impl Bus, size: Size) -> Result<u32, CpuFault> {
        let value = read(bus, size, self.a[7])?;
        self.a[7] = self.a[7].wrapping_add(size.increment(7));
        Ok(value)
    }

    fn exception(
        &mut self,
        bus: &mut impl Bus,
        vector: u32,
        pc: u32,
        irq: u16,
    ) -> Result<(), CpuFault> {
        let saved_sr = self.sr;
        self.set_sr((self.sr | SUPERVISOR) & !0x8000);
        if irq != 0 {
            self.sr = (self.sr & !0x0700) | (irq << 8);
        }
        self.push(bus, Size::Long, pc)?;
        self.push(bus, Size::Word, saved_sr.into())?;
        self.pc = read(bus, Size::Long, vector * 4)?;
        self.stopped = false;
        Ok(())
    }

    fn address_error(
        &mut self,
        bus: &mut impl Bus,
        pc: u32,
        opcode: u16,
        (address, write): (u32, bool),
        fetch: bool,
    ) -> Result<(), CpuFault> {
        let old = self.sr;
        self.set_sr((old | SUPERVISOR) & !0x8000);
        let function = if old & SUPERVISOR != 0 { 4 } else { 0 } | if fetch { 2 } else { 1 };
        // I/N describes whether an instruction is executing, independent of the
        // program/data distinction in the function code.
        let status = function | if write { 0 } else { 16 };
        self.push(bus, Size::Long, pc)?;
        self.push(bus, Size::Word, old.into())?;
        self.push(bus, Size::Word, opcode.into())?;
        self.push(bus, Size::Long, address)?;
        self.push(bus, Size::Word, status)?;
        self.pc = read(bus, Size::Long, 12)?;
        self.stopped = false;
        Ok(())
    }

    fn extend_arithmetic(&mut self, size: Size, left: u32, right: u32, subtract: bool) -> u32 {
        let extend = u32::from(self.sr & X != 0);
        let sticky_zero = self.sr & Z;
        let wide_right = u64::from(right) + u64::from(extend);
        let result = if subtract {
            left.wrapping_sub(right).wrapping_sub(extend)
        } else {
            left.wrapping_add(right).wrapping_add(extend)
        };
        let carry = if subtract {
            wide_right > u64::from(left)
        } else {
            wide_right + u64::from(left) > u64::from(size.mask())
        };
        let overflow = if subtract {
            (left ^ right) & (left ^ result)
        } else {
            !(left ^ right) & (left ^ result)
        };
        self.flags(size, result);
        self.sr &= !X;
        if sticky_zero == 0 {
            self.sr &= !Z;
        }
        if carry {
            self.sr |= C | X;
        }
        if overflow & size.sign() != 0 {
            self.sr |= V;
        }
        result
    }

    fn decimal(&mut self, left: u8, right: u8, subtract: bool) -> u32 {
        let extend = i16::from(self.sr & X != 0);
        let left = i16::from(left);
        let right = i16::from(right);
        let mut value = if subtract {
            left - right - extend
        } else {
            left + right + extend
        };
        let low = if subtract {
            (left & 15) - (right & 15) - extend
        } else {
            (left & 15) + (right & 15) + extend
        };
        if subtract && low < 0 {
            value -= 6;
        }
        if !subtract && low > 9 {
            value += 6;
        }
        let carry = if subtract { value < 0 } else { value > 0x99 };
        if carry {
            value += if subtract { -0x60 } else { 0x60 };
        }
        let result = value as u8;
        self.sr &= !(C | X);
        if carry {
            self.sr |= C | X;
        }
        if result != 0 {
            self.sr &= !Z;
        }
        u32::from(result)
    }

    fn flags(&mut self, size: Size, value: u32) {
        self.sr &= !(N | Z | V | C);
        if value & size.mask() == 0 {
            self.sr |= Z;
        }
        if value & size.sign() != 0 {
            self.sr |= N;
        }
    }

    fn arithmetic(
        &mut self,
        size: Size,
        left: u32,
        right: u32,
        subtract: bool,
        compare: bool,
    ) -> u32 {
        let result = if subtract {
            left.wrapping_sub(right)
        } else {
            left.wrapping_add(right)
        };
        self.flags(size, result);
        let carry = if subtract {
            right > left
        } else {
            u64::from(left) + u64::from(right) > u64::from(size.mask())
        };
        let overflow = if subtract {
            (left ^ right) & (left ^ result)
        } else {
            !(left ^ right) & (left ^ result)
        };
        if overflow & size.sign() != 0 {
            self.sr |= V;
        }
        if !compare {
            self.sr &= !X;
        }
        if carry {
            self.sr |= if compare { C } else { C | X };
        }
        result
    }

    fn condition(&self, code: u16) -> bool {
        let c = self.sr & C != 0;
        let z = self.sr & Z != 0;
        let nv = (self.sr & N != 0) != (self.sr & V != 0);
        match code {
            0 => true,
            1 => false,
            2 => !c && !z,
            3 => c || z,
            4 => !c,
            5 => c,
            6 => !z,
            7 => z,
            8 => self.sr & V == 0,
            9 => self.sr & V != 0,
            10 => self.sr & N == 0,
            11 => self.sr & N != 0,
            12 => !nv,
            13 => nv,
            14 => !z && !nv,
            _ => z || nv,
        }
    }

    pub(crate) fn step(&mut self, bus: &mut impl Bus, irq: u8) -> Result<u32, CpuFault> {
        if irq != 0 && u16::from(irq) > (self.sr >> 8) & 7 {
            self.exception(bus, 24 + u32::from(irq), self.pc, irq.into())?;
            return Ok(44);
        }
        if self.stopped {
            return Ok(4);
        }
        let pc = self.pc;
        let mut trace_pending = self.sr & 0x8000 != 0;
        let op = match self.fetch(bus) {
            Ok(op) => op,
            Err(CpuFault::Alignment { address, write }) => {
                self.address_error(bus, pc, 0, (address, write), true)?;
                return Ok(50);
            }
        };
        let cycles = match self.execute(bus, pc, op, &mut trace_pending) {
            Ok(cycles) => cycles,
            Err(CpuFault::Alignment { address, write }) => {
                self.address_error(bus, pc, op, (address, write), false)?;
                return Ok(50);
            }
        };
        if trace_pending {
            self.exception(bus, 9, self.pc, 0)?;
            return Ok(cycles + 34);
        }
        Ok(cycles)
    }

    fn illegal_instruction(
        &mut self,
        bus: &mut impl Bus,
        pc: u32,
        trace_pending: &mut bool,
    ) -> Result<u32, CpuFault> {
        *trace_pending = false;
        self.exception(bus, 4, pc, 0)?;
        Ok(34)
    }

    fn execute(
        &mut self,
        bus: &mut impl Bus,
        pc: u32,
        op: u16,
        trace_pending: &mut bool,
    ) -> Result<u32, CpuFault> {
        let ea = op & 63;
        let mode = ea >> 3;
        let register = usize::from((op >> 9) & 7);
        let condition = (op >> 8) & 15;
        let size = Size::standard((op >> 6) & 3);
        let kind = op >> 12;

        match op {
            0x4e71 => return Ok(4),
            0x4e70
            | 0x4e72
            | 0x4e73
            | 0x007c
            | 0x027c
            | 0x0a7c
            | 0x46c0..=0x46c7
            | 0x46d0..=0x46fc
                if self.sr & SUPERVISOR == 0 =>
            {
                *trace_pending = false;
                self.exception(bus, 8, pc, 0)?;
                return Ok(34);
            }
            0x4e70 => {
                bus.reset_peripherals();
                return Ok(132);
            }
            0x4e72 => {
                let status = self.fetch(bus)?;
                self.set_sr(status);
                self.stopped = true;
                return Ok(4);
            }
            0x4e73 => {
                let status = self.pop(bus, Size::Word)? as u16;
                self.pc = self.pop(bus, Size::Long)?;
                self.set_sr(status);
                return Ok(20);
            }
            0x4e75 => {
                self.pc = self.pop(bus, Size::Long)?;
                return Ok(16);
            }
            0x4e77 => {
                self.sr = (self.sr & !31) | (self.pop(bus, Size::Word)? as u16 & 31);
                self.pc = self.pop(bus, Size::Long)?;
                return Ok(20);
            }
            0xa000..=0xafff | 0xf000..=0xffff => {
                let vector = if kind == 0xa { 10 } else { 11 };
                *trace_pending = false;
                self.exception(bus, vector, pc, 0)?;
                return Ok(34);
            }
            0x4e40..=0x4e4f => {
                self.exception(bus, 32 + u32::from(op & 15), self.pc, 0)?;
                return Ok(34);
            }
            0x4e76 => {
                if self.sr & V != 0 {
                    self.exception(bus, 7, self.pc, 0)?;
                    return Ok(34);
                }
                return Ok(4);
            }
            0x003c | 0x007c | 0x023c | 0x027c | 0x0a3c | 0x0a7c => {
                let value = self.fetch(bus)?;
                let mask = if op & 64 != 0 { u16::MAX } else { 31 };
                let result = match op & 0x0f00 {
                    0 => self.sr | value,
                    0x0200 => self.sr & value,
                    _ => self.sr ^ value,
                };
                self.set_sr((self.sr & !mask) | (result & mask));
                return Ok(20);
            }
            0x4e50..=0x4e57 => {
                let index = usize::from(ea & 7);
                let displacement = Size::Word.extend(self.fetch(bus)?.into());
                self.a[7] = self.a[7].wrapping_sub(4);
                write(bus, Size::Long, self.a[7], self.a[index])?;
                self.a[index] = self.a[7];
                self.a[7] = self.a[7].wrapping_add(displacement);
                return Ok(16);
            }
            0x4e58..=0x4e5f => {
                let index = usize::from(ea & 7);
                self.a[7] = self.a[index];
                self.a[index] = self.pop(bus, Size::Long)?;
                return Ok(12);
            }
            0x4e60..=0x4e6f => {
                if self.sr & SUPERVISOR == 0 {
                    *trace_pending = false;
                    self.exception(bus, 8, pc, 0)?;
                    return Ok(34);
                }
                let index = usize::from(ea & 7);
                if op & 8 == 0 {
                    self.inactive_sp = self.a[index];
                } else {
                    self.a[index] = self.inactive_sp;
                }
                return Ok(4);
            }
            _ => {}
        }

        if (1..=3).contains(&kind) {
            let size = [Size::Byte, Size::Byte, Size::Long, Size::Word][usize::from(kind)];
            let dest = ((op >> 3) & 0x38) | ((op >> 9) & 7);
            if ea > 60 || dest > 57 || (size == Size::Byte && (mode == 1 || dest >> 3 == 1)) {
                return self.illegal_instruction(bus, pc, trace_pending);
            }
            let value = self.operand(bus, ea, size)?.read(self, bus, size)?;
            let target = self.operand(bus, dest, size)?;
            if size == Size::Long && dest >> 3 == 4 {
                if let Operand::Memory(address) = target {
                    // Predecrement MOVE puts the low word on the bus first.
                    write(bus, Size::Word, address.wrapping_add(2), value)?;
                    write(bus, Size::Word, address, value >> 16)?;
                }
            } else {
                target.write(self, bus, size, value)?;
            }
            if dest >> 3 != 1 {
                self.flags(size, value);
            }
            return Ok(4 + ea_cycles(ea, size) + ea_cycles(dest, size));
        }

        if kind == 6 {
            let base = self.pc;
            let offset = if op & 255 == 0 {
                Size::Word.extend(self.fetch(bus)?.into())
            } else {
                Size::Byte.extend(op.into())
            };
            if condition == 1 {
                self.push(bus, Size::Long, self.pc)?;
                self.pc = base.wrapping_add(offset);
                return Ok(18);
            }
            if self.condition(condition) {
                self.pc = base.wrapping_add(offset);
                return Ok(10);
            }
            return Ok(if op & 255 == 0 { 12 } else { 8 });
        }

        if kind == 7 && op & 0x0100 == 0 {
            self.d[register] = Size::Byte.extend(op.into());
            self.flags(Size::Long, self.d[register]);
            return Ok(4);
        }

        if kind == 5 {
            if let Some(size) = size.filter(|size| ea <= 57 && !(mode == 1 && *size == Size::Byte))
            {
                let amount = if register == 0 { 8 } else { register as u32 };
                let subtract = op & 0x0100 != 0;
                if mode == 1 {
                    let value = &mut self.a[usize::from(ea & 7)];
                    *value = if subtract {
                        value.wrapping_sub(amount)
                    } else {
                        value.wrapping_add(amount)
                    };
                    return Ok(8);
                }
                let target = self.operand(bus, ea, size)?;
                let left = target.read(self, bus, size)?;
                let result = self.arithmetic(size, left, amount, subtract, false);
                target.write(self, bus, size, result)?;
                return Ok(4 + ea_cycles(ea, size) + if mode >= 2 { 4 } else { 0 });
            }
            if size.is_none() && mode == 1 {
                let base = self.pc;
                let offset = Size::Word.extend(self.fetch(bus)?.into());
                if !self.condition(condition) {
                    let register = &mut self.d[usize::from(ea & 7)];
                    let count = (*register as u16).wrapping_sub(1);
                    *register = (*register & 0xffff0000) | u32::from(count);
                    if count != 0xffff {
                        self.pc = base.wrapping_add(offset);
                        return Ok(10);
                    }
                    return Ok(14);
                }
                return Ok(12);
            }
            if size.is_none() && ea <= 57 {
                let target = self.operand(bus, ea, Size::Byte)?;
                if let Operand::Memory(address) = target {
                    read(bus, Size::Byte, address)?;
                }
                target.write(
                    self,
                    bus,
                    Size::Byte,
                    if self.condition(condition) { 255 } else { 0 },
                )?;
                return Ok(8 + ea_cycles(ea, Size::Byte));
            }
        }

        if op & 0xf138 == 0x0108 {
            let displacement = Size::Word.extend(self.fetch(bus)?.into());
            let address = self.a[usize::from(ea & 7)].wrapping_add(displacement);
            let size = if op & 64 == 0 { Size::Word } else { Size::Long };
            let count = size.bits() / 8;
            if op & 128 == 0 {
                let mut value = 0;
                for byte in 0..count {
                    value = (value << 8) | read(bus, Size::Byte, address.wrapping_add(byte * 2))?;
                }
                Operand::Data(register).write(self, bus, size, value)?;
            } else {
                for byte in 0..count {
                    write(
                        bus,
                        Size::Byte,
                        address.wrapping_add(byte * 2),
                        self.d[register] >> ((count - 1 - byte) * 8),
                    )?;
                }
            }
            return Ok(8 + count * 4);
        }

        if kind == 0 {
            let immediate_bit = op & 0xff00 == 0x0800;
            let btst = op & 0xc0 == 0;
            if (immediate_bit || op & 0x0100 != 0)
                && mode != 1
                && (ea <= 57 || btst && (ea <= 59 || ea == 60 && !immediate_bit))
            {
                let bit = if immediate_bit {
                    u32::from(self.fetch(bus)?)
                } else {
                    self.d[register]
                };
                let size = if mode == 0 { Size::Long } else { Size::Byte };
                let bit = 1 << (bit % size.bits());
                let operand = self.operand(bus, ea, size)?;
                let value = operand.read(self, bus, size)?;
                self.sr = (self.sr & !Z) | if value & bit == 0 { Z } else { 0 };
                let result = match (op >> 6) & 3 {
                    0 if ea == 60 => return Ok(8),
                    0 => return Ok(8 + ea_cycles(ea, size)),
                    1 => value ^ bit,
                    2 => value & !bit,
                    _ => value | bit,
                };
                operand.write(self, bus, size, result)?;
                return Ok(12 + ea_cycles(ea, size));
            }
            if let Some(size) = size.filter(|_| mode != 1 && ea <= 57) {
                let operation = (op >> 8) & 15;
                if matches!(operation, 0 | 2 | 4 | 6 | 10 | 12) {
                    let right = self.immediate(bus, size)?;
                    let target = self.operand(bus, ea, size)?;
                    let left = target.read(self, bus, size)?;
                    let result = self.binary(size, operation, left, right);
                    if operation != 12 {
                        target.write(self, bus, size, result)?;
                    }
                    return Ok(8 + ea_cycles(ea, size) + if size == Size::Long { 4 } else { 0 });
                }
            }
        }

        if kind == 4 {
            if (op & 0xf1c0 == 0x41c0 || op & 0xff80 == 0x4e80 || op & 0xffc0 == 0x4840)
                && matches!(ea, 16..=23 | 40..=59)
            {
                let Operand::Memory(address) = self.operand(bus, ea, Size::Long)? else {
                    unreachable!()
                };
                if op & 0xffc0 == 0x4840 {
                    self.push(bus, Size::Long, address)?;
                    return Ok(8 + ea_cycles(ea, Size::Word));
                }
                // JMP and LEA use the control timings in MC68000 table 8-10.
                let (jump_cycles, lea_cycles) = match ea {
                    16..=23 => (8, 4),
                    40..=47 | 56 | 58 => (10, 8),
                    48..=55 | 59 => (14, 12),
                    57 => (12, 12),
                    _ => unreachable!(),
                };
                if op & 0xf1c0 == 0x41c0 {
                    self.a[register] = address;
                    return Ok(lea_cycles);
                }
                let cycles = if op & 0x40 == 0 {
                    self.push(bus, Size::Long, self.pc)?;
                    jump_cycles + 8
                } else {
                    jump_cycles
                };
                self.pc = address;
                return Ok(cycles);
            }
            if matches!(op & 0xffc0, 0x40c0 | 0x44c0 | 0x46c0) && mode != 1 && ea <= 60 {
                if op & 0xffc0 == 0x40c0 {
                    if ea > 57 {
                        return self.illegal_instruction(bus, pc, trace_pending);
                    }
                    let target = self.operand(bus, ea, Size::Word)?;
                    if let Operand::Memory(address) = target {
                        read(bus, Size::Word, address)?;
                    }
                    target.write(self, bus, Size::Word, self.sr.into())?;
                } else {
                    let value = self
                        .operand(bus, ea, Size::Word)?
                        .read(self, bus, Size::Word)? as u16;
                    self.set_sr(if op & 0x0200 != 0 {
                        value
                    } else {
                        (self.sr & !31) | (value & 31)
                    });
                }
                return Ok(12 + ea_cycles(ea, Size::Word));
            }
            if matches!(op & 0xfff8, 0x4840 | 0x4880 | 0x48c0) {
                let index = usize::from(ea & 7);
                let size = if op & 0xfff8 == 0x4880 {
                    Size::Word
                } else {
                    Size::Long
                };
                let value = match op & 0xfff8 {
                    0x4840 => self.d[index].rotate_left(16),
                    0x4880 => Size::Byte.extend(self.d[index]),
                    _ => Size::Word.extend(self.d[index]),
                };
                Operand::Data(index).write(self, bus, size, value)?;
                self.flags(size, value);
                return Ok(4);
            }
            if op & 0xfb80 == 0x4880 {
                let load = op & 0x400 != 0;
                let legal = matches!(mode, 2 | 5 | 6)
                    || matches!(ea, 56 | 57)
                    || (load && (mode == 3 || matches!(ea, 58 | 59)))
                    || (!load && mode == 4);
                if !legal {
                    return self.illegal_instruction(bus, pc, trace_pending);
                }
                let mask = self.fetch(bus)?;
                let size = if op & 64 != 0 { Size::Long } else { Size::Word };
                let stride = size.increment(0);
                let index = usize::from(ea & 7);
                let mut address = if matches!(mode, 3 | 4) {
                    self.a[index]
                } else {
                    let Operand::Memory(address) = self.operand(bus, ea, size)? else {
                        unreachable!()
                    };
                    address
                };
                for bit in 0..16 {
                    if mask & (1 << bit) == 0 {
                        continue;
                    }
                    let reg = if mode == 4 { 15 - bit } else { bit };
                    let (registers, reg) = if reg < 8 {
                        (&mut self.d, reg)
                    } else {
                        (&mut self.a, reg - 8)
                    };
                    if load {
                        registers[reg] = size.extend(read(bus, size, address)?);
                    } else if mode == 4 {
                        address = address.wrapping_sub(stride);
                        let value = registers[reg];
                        if size == Size::Long {
                            write(bus, Size::Word, address.wrapping_add(2), value)?;
                            write(bus, Size::Word, address, value >> 16)?;
                        } else {
                            write(bus, size, address, value)?;
                        }
                    } else {
                        write(bus, size, address, registers[reg])?;
                    }
                    if mode != 4 {
                        address = address.wrapping_add(stride);
                    }
                }
                if matches!(mode, 3 | 4) {
                    self.a[index] = address;
                }
                return Ok(8 + mask.count_ones() * stride * 2);
            }
            if op & 0xf1c0 == 0x4180 && mode != 1 && ea <= 60 {
                let bound = self
                    .operand(bus, ea, Size::Word)?
                    .read(self, bus, Size::Word)? as i16;
                let value = self.d[register] as i16;
                if value < 0 || value > bound {
                    self.sr = (self.sr & !N) | if value < 0 { N } else { 0 };
                    self.exception(bus, 6, self.pc, 0)?;
                    return Ok(40 + ea_cycles(ea, Size::Word));
                }
                return Ok(10 + ea_cycles(ea, Size::Word));
            }
            if matches!(op & 0xffc0, 0x4800 | 0x4ac0) && mode != 1 && ea <= 57 {
                let target = self.operand(bus, ea, Size::Byte)?;
                let value = target.read(self, bus, Size::Byte)?;
                let result = if op & 0xffc0 == 0x4800 {
                    self.decimal(0, value as u8, true)
                } else {
                    self.flags(Size::Byte, value);
                    value | 128
                };
                target.write(self, bus, Size::Byte, result)?;
                return Ok(6 + ea_cycles(ea, Size::Byte));
            }
            if let Some(size) = size.filter(|_| mode != 1 && ea <= 57) {
                let operation = (op >> 8) & 15;
                if matches!(operation, 0 | 2 | 4 | 6 | 10) {
                    let target = self.operand(bus, ea, size)?;
                    let value = target.read(self, bus, size)?;
                    let result = match operation {
                        0 => self.extend_arithmetic(size, 0, value, true),
                        2 => {
                            self.flags(size, 0);
                            0
                        }
                        4 => self.arithmetic(size, 0, value, true, false),
                        6 => {
                            self.flags(size, !value);
                            !value
                        }
                        _ => {
                            self.flags(size, value);
                            return Ok(4 + ea_cycles(ea, size));
                        }
                    };
                    target.write(self, bus, size, result)?;
                    return Ok(4 + ea_cycles(ea, size) + if mode >= 2 { 4 } else { 0 });
                }
            }
        }

        if matches!(op & 0xf1f8, 0xc140 | 0xc148 | 0xc188) {
            let other = usize::from(ea & 7);
            match op & 0x00f8 {
                0x40 => self.d.swap(register, other),
                0x48 => self.a.swap(register, other),
                _ => std::mem::swap(&mut self.d[register], &mut self.a[other]),
            }
            return Ok(6);
        }

        let compare_memory = op & 0xf138 == 0xb108 && size.is_some();
        let extend_arithmetic = matches!(op & 0xf130, 0x9100 | 0xd100) && size.is_some();
        let decimal = matches!(op & 0xf1f0, 0x8100 | 0xc100);
        if compare_memory || extend_arithmetic || decimal {
            let size = if decimal { Size::Byte } else { size.unwrap() };
            let source = if compare_memory {
                0x18
            } else if ea & 8 != 0 {
                0x20
            } else {
                0
            };
            let right = self
                .operand(bus, source | (ea & 7), size)?
                .read(self, bus, size)?;
            let target = self.operand(bus, source | register as u16, size)?;
            let left = target.read(self, bus, size)?;
            if compare_memory {
                self.arithmetic(size, left, right, true, true);
            } else {
                let result = if decimal {
                    self.decimal(left as u8, right as u8, kind == 8)
                } else {
                    self.extend_arithmetic(size, left, right, kind == 9)
                };
                target.write(self, bus, size, result)?;
            }
            return Ok(if source == 0 { 8 } else { 18 });
        }

        if matches!(kind, 8 | 12) && size.is_none() && mode != 1 && ea <= 60 {
            let signed = op & 0x100 != 0;
            let right = self
                .operand(bus, ea, Size::Word)?
                .read(self, bus, Size::Word)?;
            let left = self.d[register];
            if kind == 12 {
                let product = if signed {
                    Size::Word
                        .extend(left)
                        .wrapping_mul(Size::Word.extend(right))
                } else {
                    (left & 65535) * right
                };
                self.d[register] = product;
                self.flags(Size::Long, product);
                return Ok(70 + ea_cycles(ea, Size::Word));
            }
            if right == 0 {
                self.exception(bus, 5, self.pc, 0)?;
                return Ok(38 + ea_cycles(ea, Size::Word));
            }
            let (quotient, remainder) = if signed {
                let dividend = i64::from(left as i32);
                let divisor = i64::from(right as i16);
                (dividend / divisor, dividend % divisor)
            } else {
                (i64::from(left / right), i64::from(left % right))
            };
            if signed && !(-32768..=32767).contains(&quotient) || !signed && quotient > 65535 {
                self.sr = (self.sr & !C) | V;
            } else {
                self.d[register] = ((remainder as u32) << 16) | ((quotient as u32) & 65535);
                self.flags(Size::Word, quotient as u32);
            }
            return Ok(140 + ea_cycles(ea, Size::Word));
        }

        if matches!(kind, 8 | 9 | 11 | 12 | 13) && ea <= 60 {
            let direction = op & 0x0100 != 0;
            if size.is_none() && matches!(kind, 9 | 11 | 13) {
                let size = if direction { Size::Long } else { Size::Word };
                let right = size.extend(self.operand(bus, ea, size)?.read(self, bus, size)?);
                let left = self.a[register];
                match kind {
                    9 => self.a[register] = left.wrapping_sub(right),
                    11 => {
                        self.arithmetic(Size::Long, left, right, true, true);
                    }
                    _ => self.a[register] = left.wrapping_add(right),
                }
                return Ok(8 + ea_cycles(ea, size));
            }
            if let Some(size) = size.filter(|size| {
                (!direction || ea <= 57)
                    && (mode != 1
                        || !direction && *size != Size::Byte && matches!(kind, 9 | 11 | 13))
            }) {
                // These encodings reserve register targets for X/BCD/EXG families.
                if direction && mode == 0 && kind != 11 {
                    return self.illegal_instruction(bus, pc, trace_pending);
                }
                let data = Operand::Data(register);
                let effective = self.operand(bus, ea, size)?;
                let (source, dest) = if direction {
                    (data, effective)
                } else {
                    (effective, data)
                };
                let right = source.read(self, bus, size)?;
                let left = dest.read(self, bus, size)?;
                let operation = match (kind, direction) {
                    (8, _) => 0,
                    (9, _) => 4,
                    (11, false) => 12,
                    (11, true) => 10,
                    (12, _) => 2,
                    _ => 6,
                };
                let result = self.binary(size, operation, left, right);
                if operation != 12 {
                    dest.write(self, bus, size, result)?;
                }
                return Ok(4 + ea_cycles(ea, size) + if direction && mode >= 2 { 4 } else { 0 });
            }
        }

        if kind == 14 {
            if let Some(size) = size {
                let index = usize::from(ea & 7);
                let count = if op & 32 != 0 {
                    self.d[register] & 63
                } else if register == 0 {
                    8
                } else {
                    register as u32
                };
                let operation = (op >> 3) & 3;
                let value = self.shift(size, self.d[index], count, operation, op & 0x100 != 0);
                Operand::Data(index).write(self, bus, size, value)?;
                return Ok(6 + count * 2 + if size == Size::Long { 2 } else { 0 });
            }
            if (16..=57).contains(&ea) && op & 0x0800 == 0 {
                let target = self.operand(bus, ea, Size::Word)?;
                let value = target.read(self, bus, Size::Word)?;
                let value = self.shift(Size::Word, value, 1, (op >> 9) & 3, op & 0x100 != 0);
                target.write(self, bus, Size::Word, value)?;
                return Ok(8 + ea_cycles(ea, Size::Word));
            }
        }

        self.illegal_instruction(bus, pc, trace_pending)
    }

    fn binary(&mut self, size: Size, operation: u16, left: u32, right: u32) -> u32 {
        let value = match operation {
            0 => left | right,
            2 => left & right,
            4 | 6 | 12 => {
                return self.arithmetic(size, left, right, operation != 6, operation == 12);
            }
            _ => left ^ right,
        };
        self.flags(size, value);
        value
    }

    fn shift(&mut self, size: Size, value: u32, count: u32, operation: u16, left: bool) -> u32 {
        let mut value = value & size.mask();
        let mut extend = self.sr & X != 0;
        let mut carry = operation == 2 && extend;
        let mut overflow = false;
        for _ in 0..count {
            let outgoing = value & if left { size.sign() } else { 1 } != 0;
            let incoming = match operation {
                0 => !left && value & size.sign() != 0,
                2 => extend,
                3 => outgoing,
                _ => false,
            };
            value = if left {
                (value << 1) | u32::from(incoming)
            } else {
                (value >> 1) | if incoming { size.sign() } else { 0 }
            };
            overflow |= operation == 0 && left && outgoing != (value & size.sign() != 0);
            carry = outgoing;
            if operation != 3 {
                extend = carry;
            }
        }
        self.flags(size, value);
        if carry {
            self.sr |= C;
        }
        if overflow {
            self.sr |= V;
        }
        self.sr = (self.sr & !X) | if extend { X } else { 0 };
        value
    }
}

fn ea_cycles(ea: u16, size: Size) -> u32 {
    let base = match ea {
        0..=15 => return 0,
        16..=31 => 4,
        32..=39 => 6,
        40..=47 | 56 | 58 => 8,
        48..=55 | 59 => 10,
        57 => 12,
        _ => 4,
    };
    base + if size == Size::Long { 4 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Access {
        ReadByte(u32),
        ReadWord(u32),
        WriteByte(u32, u8),
        WriteWord(u32, u16),
    }

    #[derive(Default)]
    struct TestBus {
        memory: Vec<u8>,
        accesses: Vec<Access>,
    }

    impl TestBus {
        fn fixture(program: &[u16]) -> Self {
            let mut bus = Self {
                memory: vec![0; 0x800],
                ..Self::default()
            };
            bus.long(0, 0x700);
            bus.long(4, 0x100);
            for (i, word) in program.iter().enumerate() {
                bus.memory[0x100 + i * 2..][..2].copy_from_slice(&word.to_be_bytes());
            }
            bus
        }

        fn long(&mut self, address: usize, value: u32) {
            self.memory[address..][..4].copy_from_slice(&value.to_be_bytes());
        }
    }

    impl Bus for TestBus {
        fn read_byte(&mut self, address: u32) -> u8 {
            self.accesses.push(Access::ReadByte(address));
            self.memory[address as usize]
        }
        fn write_byte(&mut self, address: u32, value: u8) {
            self.accesses.push(Access::WriteByte(address, value));
            self.memory[address as usize] = value;
        }
        fn read_word(&mut self, address: u32) -> u16 {
            self.accesses.push(Access::ReadWord(address));
            u16::from_be_bytes(self.memory[address as usize..][..2].try_into().unwrap())
        }
        fn write_word(&mut self, address: u32, value: u16) {
            self.accesses.push(Access::WriteWord(address, value));
            self.memory[address as usize..][..2].copy_from_slice(&value.to_be_bytes());
        }
    }

    #[test]
    fn move_long_predecrement_writes_low_word_first_then_high() {
        let mut bus = TestBus::fixture(&[0x2f3c, 0x1122, 0x3344, 0x201f]);
        let mut cpu = M68k::reset(&mut bus).unwrap();
        bus.accesses.clear();
        cpu.step(&mut bus, 0).unwrap();
        assert_eq!(
            bus.accesses[3..],
            [
                Access::WriteWord(0x6fe, 0x3344),
                Access::WriteWord(0x6fc, 0x1122)
            ]
        );
        assert_eq!(cpu.a[7], 0x6fc);
        cpu.step(&mut bus, 0).unwrap();
        assert_eq!(cpu.d[0], 0x11223344);
        assert_eq!(cpu.a[7], 0x700);
    }

    #[test]
    fn control_addressing_uses_the_68000_jump_and_lea_timings() {
        // Motorola MC68000 User's Manual, Table 8-10.
        for (ea, extension, jsr, jmp, lea) in [
            (0x10, &[][..], 16, 8, 4),                 // (A0)
            (0x28, &[0x0000][..], 18, 10, 8),          // (d16,A0)
            (0x30, &[0x0000][..], 22, 14, 12),         // (d8,A0,D0.W)
            (0x38, &[0x0200][..], 18, 10, 8),          // absolute word
            (0x39, &[0x0000, 0x0200][..], 20, 12, 12), // absolute long
            (0x3a, &[0x00fe][..], 18, 10, 8),          // (d16,PC)
            (0x3b, &[0x007e][..], 22, 14, 12),         // (d8,PC,D0.W)
        ] {
            for (opcode, cycles) in [(0x4e80, jsr), (0x4ec0, jmp), (0x41c0, lea)] {
                let mut program = vec![opcode | ea];
                program.extend_from_slice(extension);
                let mut bus = TestBus::fixture(&program);
                let mut cpu = M68k::reset(&mut bus).unwrap();
                cpu.a[0] = 0x200;
                if ea == 0x3b {
                    cpu.d[0] = 0x80;
                }
                let next_pc = 0x100 + 2 * program.len() as u32;
                assert_eq!(
                    cpu.step(&mut bus, 0),
                    Ok(cycles),
                    "opcode {:04x}",
                    program[0]
                );
                if opcode == 0x41c0 {
                    assert_eq!(cpu.a[0], 0x200);
                    assert_eq!(cpu.pc, next_pc);
                } else {
                    assert_eq!(cpu.pc, 0x200);
                }
                if opcode == 0x4e80 {
                    assert_eq!(cpu.a[7], 0x6fc);
                    assert_eq!(&bus.memory[0x6fc..0x700], &next_pc.to_be_bytes());
                } else {
                    assert_eq!(cpu.a[7], 0x700);
                }
            }
        }
    }

    #[test]
    fn link_a7_saves_the_decremented_stack_pointer() {
        let mut bus = TestBus::fixture(&[0x4e57, 0xfffc]); // LINK A7,#-4
        let mut cpu = M68k::reset(&mut bus).unwrap();
        assert_eq!(cpu.step(&mut bus, 0), Ok(16));
        assert_eq!(cpu.a[7], 0x6f8);
        assert_eq!(&bus.memory[0x6fc..0x700], &0x6fcu32.to_be_bytes());
    }

    #[test]
    fn address_error_keeps_the_odd_access_off_the_bus_and_stacks_its_details() {
        // MOVE.W (A0),D0 and MOVE.W D0,(A0).
        for (opcode, status) in [(0x3010u16, 0x15), (0x3080, 0x05)] {
            let mut bus = TestBus::fixture(&[opcode]);
            bus.long(12, 0x180);
            let mut cpu = M68k::reset(&mut bus).unwrap();
            cpu.a[0] = 0x201;
            cpu.d[0] = 0xabba;
            let [op_hi, op_lo] = opcode.to_be_bytes();
            assert_eq!(cpu.step(&mut bus, 0), Ok(50));
            assert_eq!((cpu.pc, cpu.a[7]), (0x180, 0x6f2));
            assert_eq!(
                &bus.memory[0x6f2..0x700],
                &[0, status, 0, 0, 2, 1, op_hi, op_lo, 0x27, 0, 0, 0, 1, 0]
            );
            assert!(bus.accesses.iter().all(|access| match access {
                Access::ReadByte(address)
                | Access::WriteByte(address, _)
                | Access::ReadWord(address)
                | Access::WriteWord(address, _) => !(0x201..=0x202).contains(address),
            }));
        }
    }

    #[test]
    fn interrupt_wakes_stop_and_rte_restores_the_mask_and_pc() {
        let mut bus = TestBus::fixture(&[0x4e72, 0x2100, 0x4e71]);
        bus.long(0x68, 0x180);
        bus.memory[0x180..0x182].copy_from_slice(&0x4e73u16.to_be_bytes());
        let mut cpu = M68k::reset(&mut bus).unwrap();
        assert_eq!(cpu.step(&mut bus, 0), Ok(4));
        assert_eq!(cpu.step(&mut bus, 1), Ok(4));
        assert_eq!(cpu.step(&mut bus, 2), Ok(44));
        assert_eq!(cpu.pc, 0x180);
        assert_eq!(&bus.memory[0x6fa..0x700], &[0x21, 0, 0, 0, 1, 4]);
        assert_eq!(cpu.step(&mut bus, 0), Ok(20));
        assert_eq!((cpu.pc, cpu.sr), (0x104, 0x2100));
    }

    #[test]
    fn trace_wakes_stop_even_when_it_clears_the_trace_bit() {
        let mut bus = TestBus::fixture(&[0x4e72, 0x2700]);
        bus.long(9 * 4, 0x180);
        let mut cpu = M68k::reset(&mut bus).unwrap();
        cpu.set_sr(0xa700);
        assert_eq!(cpu.step(&mut bus, 0), Ok(38));
        assert_eq!((cpu.pc, cpu.sr, cpu.a[7]), (0x180, 0x2700, 0x6fa));
        assert_eq!(&bus.memory[0x6fa..0x700], &[0x27, 0, 0, 0, 1, 4]);
        assert!(!cpu.stopped);
    }

    #[test]
    fn dynamic_btst_reads_an_immediate_byte_and_only_changes_z() {
        // BTST D0,#1; BTST D0,#2; NOP. D0 is reduced modulo eight.
        let mut bus = TestBus::fixture(&[0x013c, 1, 0x013c, 2, 0x4e71]);
        let mut cpu = M68k::reset(&mut bus).unwrap();
        cpu.d[0] = 9;
        cpu.sr = 0x271f;
        assert_eq!(cpu.step(&mut bus, 0), Ok(8));
        assert_eq!((cpu.pc, cpu.sr), (0x104, 0x271f));
        assert_eq!(cpu.step(&mut bus, 0), Ok(8));
        assert_eq!((cpu.pc, cpu.sr), (0x108, 0x271b));
        assert_eq!(cpu.d[0], 9);
        assert!(
            bus.accesses
                .iter()
                .all(|access| matches!(access, Access::ReadWord(_)))
        );
    }

    #[test]
    fn illegal_encodings_enter_vector_four_with_the_faulting_pc() {
        for opcode in [
            0x1008, 0x40fa, 0x46c8, 0x48d8, 0x4ac8, 0x4afa, 0x4afc, 0x4e74, 0x4e7a, 0x7100, 0x8140,
            0xe8d0,
        ]
        .into_iter()
        .chain(0x4848..=0x484f)
        {
            let mut bus = TestBus::fixture(&[opcode, 0xffff]);
            bus.long(4 * 4, 0x180);
            bus.memory[0x180..0x182].copy_from_slice(&0x702au16.to_be_bytes()); // MOVEQ #$2a,D0
            let mut cpu = M68k::reset(&mut bus).unwrap();
            cpu.inactive_sp = 0x600;
            cpu.set_sr(0x8015);
            assert_eq!(cpu.step(&mut bus, 0), Ok(34), "opcode ${opcode:04x}");
            assert_eq!((cpu.pc, cpu.sr, cpu.a[7]), (0x180, 0x2015, 0x6fa));
            assert_eq!(cpu.inactive_sp, 0x600);
            assert_eq!(&bus.memory[0x6fa..0x700], &[0x80, 0x15, 0, 0, 1, 0]);
            assert!(!bus.accesses.contains(&Access::ReadWord(0x102)));
            assert_eq!(cpu.step(&mut bus, 0), Ok(4));
            assert_eq!((cpu.pc, cpu.d[0]), (0x182, 0x2a));
        }
    }

    #[test]
    fn scc_and_move_from_sr_read_the_memory_destination_before_writing() {
        // ST (A0)+; MOVE SR,(A1)+
        let mut bus = TestBus::fixture(&[0x50d8, 0x40d9]);
        let mut cpu = M68k::reset(&mut bus).unwrap();
        cpu.a[0] = 0x200;
        cpu.a[1] = 0x300;
        bus.accesses.clear();
        cpu.step(&mut bus, 0).unwrap();
        cpu.step(&mut bus, 0).unwrap();
        assert_eq!(
            bus.accesses,
            [
                Access::ReadWord(0x100),
                Access::ReadByte(0x200),
                Access::WriteByte(0x200, 0xff),
                Access::ReadWord(0x102),
                Access::ReadWord(0x300),
                Access::WriteWord(0x300, 0x2700),
            ]
        );
        assert_eq!((cpu.a[0], cpu.a[1]), (0x201, 0x302));
    }

    #[test]
    fn integer_bcd_extension_and_compare_flags() {
        // MOVEQ #$7F,D0; ADDQ.B #1,D0; MOVEQ #$99,D0; MOVEQ #1,D1;
        // ABCD D1,D0; CMPI.B #1,D0; MOVEQ #-1,D1; ADDX.B D1,D0.
        let mut bus = TestBus::fixture(&[
            0x707f, 0x5200, 0x7099, 0x7201, 0xc101, 0x0c00, 1, 0x72ff, 0xd101,
        ]);
        let mut cpu = M68k::reset(&mut bus).unwrap();
        for _ in 0..2 {
            cpu.step(&mut bus, 0).unwrap();
        }
        assert_eq!(cpu.d[0], 0x80);
        assert_eq!(cpu.sr & 31, N | V);
        for _ in 0..3 {
            cpu.step(&mut bus, 0).unwrap();
        }
        assert_eq!(cpu.d[0] & 255, 0);
        assert_eq!(cpu.sr & (C | X), C | X);
        cpu.step(&mut bus, 0).unwrap();
        assert_eq!(cpu.sr & 31, C | X | N);
        for _ in 0..2 {
            cpu.step(&mut bus, 0).unwrap();
        }
        assert_eq!(cpu.d[0] & 255, 0);
        assert_eq!(cpu.sr & 31, C | X);
    }
}
