#!/usr/bin/env python3
"""Build original Neo Geo integration guests from source, without external ROMs."""

from hashlib import sha256
from pathlib import Path
import argparse
import struct
from zipfile import ZIP_STORED, ZipFile, ZipInfo

HERE = Path(__file__).resolve().parent
VRAM, DATA, MOD, IRQ = 0x3C0000, 0x3C0002, 0x3C0004, 0x3C000C
MARKER, SCORE = 0x100000, 0x100002
FONT = {
    "A": "0E11111F111111", "B": "1E11111E11111E", "C": "0F10101010100F",
    "D": "1E11111111111E", "E": "1F10101E10101F", "F": "1F10101E101010",
    "G": "0F10101711110F", "H": "1111111F111111", "I": "0E04040404040E",
    "J": "0101010111110E", "K": "11121418141211", "L": "1010101010101F",
    "M": "111B1515111111", "N": "11191915131311", "O": "0E11111111110E",
    "P": "1E11111E101010", "Q": "0E11111115120D", "R": "1E11111E141211",
    "S": "0F10100E01011E", "T": "1F040404040404", "U": "1111111111110E",
    "V": "11111111110A04", "W": "11111115151B11", "X": "11110A040A1111",
    "Y": "11110A04040404", "Z": "1F01020408101F",
    "0": "0E11131519110E", "1": "040C040404040E", "2": "0E11010204081F",
    "3": "1E01010601111E", "4": "02060A121F0202", "5": "1F101E0101110E",
    "6": "0608101E11110E", "7": "1F010204080808", "8": "0E11110E11110E",
    "9": "0E11110F01020C",
}


class M68k:
    """Emit the small set of ordinary 68000 instructions used by the guests."""

    def __init__(self, location):
        self.code = bytearray()
        self.location = location
        self.labels = {}
        self.branches = []

    def word(self, *values):
        for value in values:
            self.code += struct.pack(">H", value & 0xFFFF)

    def long(self, value):
        self.word(value >> 16, value)

    def label(self, name):
        assert name not in self.labels
        self.labels[name] = len(self.code) + self.location

    def branch(self, condition, name):
        self.word(0x6000 | (condition << 8))
        self.branches.append((len(self.code), name))
        self.word(0)

    def finish(self):
        for offset, target in self.branches:
            delta = self.labels[target] - (offset + self.location)
            struct.pack_into(">h", self.code, offset, delta)
        return self.code

    def immediate(self, size, value, address):
        self.word({"b": 0x13FC, "w": 0x33FC}[size], value)
        self.long(address)

    def read(self, size, address, register):
        self.word({"b": 0x1039, "w": 0x3039}[size] | (register << 9))
        self.long(address)

    def write(self, size, register, address):
        self.word({"b": 0x13C0, "w": 0x33C0}[size] | register)
        self.long(address)

    def move(self, source, destination):
        self.word(0x3000 | (destination << 9) | source)

    def moveq(self, value, register):
        assert -128 <= value <= 127
        self.word(0x7000 | (register << 9) | (value & 255))

    def bit(self, bit, register):
        self.word(0x0800 | register, bit)

    def tile(self, address, tile):
        self.immediate("w", address, VRAM)
        self.immediate("w", tile, DATA)

    def text(self, row, col, text):
        self.immediate("w", 32, MOD)
        self.immediate("w", 0x7000 + col * 32 + row + 2, VRAM)
        for letter in text:
            self.immediate("w", 0x1000 + ord(letter), DATA)

    def sound(self, command):
        self.immediate("b", command, 0x320000)


def reset_program(mode, ori_entry=False):
    rom = bytearray(0x20000)
    struct.pack_into(">II", rom, 0, 0x10F300, 0xC00500)
    rom[0x400:0x402] = bytes([0x80 if mode == "mvs" else 0, 1])
    code = M68k(0xC00500)
    if ori_entry:
        code.word(0x0000, 0x0000)  # ORI.B #0,D0 at the original reset vector.
    code.immediate("w", 7, IRQ)
    code.immediate("b", 0, 0x300001)
    code.immediate("w", 0xB105, MARKER)
    code.immediate("b", 0, 0x3A001B)
    code.immediate("b", 0, 0x3A0013)
    code.word(0x4EF9)  # JMP cartridge USER entry.
    code.long(0x122)
    rom[0x500:0x500 + len(code.code)] = code.finish()
    return chip_order(rom)


def flat_graphics():
    rom = bytearray(32768)
    for glyph, rows in FONT.items():
        for y, row in enumerate(bytes.fromhex(rows), 1):
            for x in range(1, 6):
                if row & (1 << (5 - x)):
                    address = ord(glyph) * 32 + ((x // 2) ^ 2) * 8 + y
                    rom[address] |= 1 << ((x % 2) * 4)
    return rom


def sprite_graphics():
    rom = bytearray(512)
    for tile in range(1, 4):
        for y in range(16):
            for x in range(16):
                if tile == 1:
                    color = 1 if abs(x - 7) + abs(y - 7) <= 8 else 0
                elif tile == 2:
                    color = 2 if 1 < x < 14 and 1 < y < 14 and (x + y) % 4 else 0
                else:
                    color = 3 if abs(x - 7) + abs(y - 7) <= 7 else 0
                offset = tile * 128 + (64 if x < 8 else 0) + y * 4
                for bit, plane in enumerate((0, 2, 1, 3)):
                    if color & (1 << bit):
                        rom[offset + plane] |= 1 << (x % 8)
    return rom


def sound_rom(size):
    rom = bytearray(size)
    # LD SP,$FFFE; XOR A; OUT ($08),A; HALT; JR back to HALT.
    rom[:8] = bytes.fromhex("31FEFFAFD3087618")
    rom[8] = 0xFD
    return rom


def ym_write(port, address, value):
    # OUT plus LD leaves at least 30 YM2610 clocks after the address write.
    # Six NOPs plus OUT and the next LD leave 84 clocks after the data write.
    load = [0x78] if value is None else [0x3E, value]  # A from B or immediate.
    return bytes([0x3E, address, 0xD3, port, *load, 0xD3, port + 1]) + bytes(6)


def sound_program():
    rom = sound_rom(65536)
    code = bytearray.fromhex("F5DB00D30CFEFF2800")  # PUSH AF; IN; reply; CP; JR Z
    # Store the guest's note period and enable square-wave channel A.
    code.append(0x47)  # LD B,A.
    code.extend(ym_write(4, 0, None))
    for address, value in [(1, 2), (7, 0x3E), (8, 12)]:
        code.extend(ym_write(4, address, value))
    # POP AF; RETN. The handler owns B.
    code.extend(bytes.fromhex("F1ED45"))
    code[8] = len(code) - 9
    for address, value in [(0x01, 63), (0x08, 0xDF), (0x20, 3), (0, 1)]:
        code.extend(ym_write(6, address, value))
    code.extend(bytes.fromhex("F1ED45"))
    rom[0x66:0x66 + len(code)] = code
    return rom


def effect():
    # Encode an original decaying triangle. The short, stereo-routed effect
    # is fired by a sound command, then ends via the chip's sample end address.
    data = bytearray()
    value, step = 0, 0
    steps = [16 * 11 ** i // 10 ** i for i in range(49)]
    for i in range(2048):
        phase = i % 32
        triangle = (phase if phase < 16 else 31 - phase) - 7
        target = triangle * (2048 - i) // 28
        delta = target - value
        code = min(range(8), key=lambda n: abs(abs(delta) - ((2 * n + 1) * steps[step] // 8)))
        change = (2 * code + 1) * steps[step] // 8
        value += change if delta >= 0 else -change
        step = min(48, max(0, step + (-1, -1, -1, -1, 2, 5, 7, 9)[code]))
        code |= 8 if delta < 0 else 0
        if i % 2 == 0:
            data.append(code << 4)
        else:
            data[-1] |= code
    return data


def cartridge_game(game):
    catch = game == "Comet Catch"
    code = M68k(0x200)
    code.immediate("w", 0xCA47 if catch else 0xBEAC, MARKER + 4)
    for index, color in [(4095, 0x0124 if catch else 0x0232), (17, 0x7FFF),
                         (33, 0x0CF6), (34, 0x7F83), (35, 0x07CF)]:
        code.immediate("w", color, 0x400000 + index * 2)
    code.text(3, 14, game.upper())
    code.text(23, 10, "MOVE  TAP A TO CATCH" if catch else "TAP A WHEN BEACON SHINES")
    code.text(14, 11, "COIN IN MVS  THEN START")
    code.text(6, 16, "SCORE")
    code.moveq(0, 2)  # Coin latch.
    code.read("b", 0x380000, 0)
    code.bit(7, 0)
    code.branch(7, "wait-start")
    code.label("wait-coin")
    code.word(0x4E72, 0x2000)
    code.read("b", 0x320001, 0)
    code.bit(0, 0)
    code.branch(6, "wait-coin")
    code.label("wait-start")
    code.word(0x4E72, 0x2000)
    code.read("b", 0x380000, 0)
    code.bit(0, 0)
    code.branch(6, "wait-start")
    code.text(14, 11, "                       ")
    code.moveq(0, 7)  # Score.
    code.moveq(0, 6)  # Frame counter.
    code.moveq(0, 3)  # Button edge latch.
    code.word(0x3A3C, 152, 0x383C, 160)  # Player and target X.
    code.immediate("b", 0, 0x3A0005)
    code.immediate("b", 0, 0x3A0017)
    code.immediate("b", 0, 0x3A001D)
    code.sound(56)
    code.tile(0x0040, 1 if catch else 2)
    code.tile(0x0041, 0x0200)
    code.tile(0x0042, 0)
    code.tile(0x0043, 0)
    code.tile(0x0080, 2 if catch else 0)
    code.tile(0x0081, 0x0200)
    code.tile(0x8001, 0x0FFF)
    code.tile(0x8002, 0x0FFF)
    code.tile(0x8201, ((496 - 108) << 7) | 1)
    code.tile(0x8202, ((496 - 108) << 7) | 1)
    code.label("frame")
    code.word(0x4E72, 0x2000)
    code.word(0x5246)  # ADDQ.W #1,D6.
    code.move(6, 0)
    code.word(0x0240, 63)
    code.branch(6, "note2")
    code.sound(56)
    code.label("note2")
    code.word(0x0C40, 32)
    code.branch(6, "read")
    code.sound(120)
    code.label("read")
    code.read("b", 0x300000, 1)
    if catch:
        for bit, branch, limit, opcode, label in [(2, 3, 16, 0x5545, "right"), (3, 2, 288, 0x5445, "draw")]:
            code.bit(bit, 1)
            code.branch(6, label)
            code.word(0x0C45, limit)
            code.branch(branch, label)
            code.word(opcode)
            code.label(label)
        for register, sprite in [(5, 1), (4, 2)]:
            code.move(register, 0)
            code.word(0xEF48)
            code.immediate("w", 0x8400 + sprite, VRAM)
            code.write("w", 0, DATA)
    else:
        code.tile(0x8401, 152 << 7)
        code.word(0x0C40, 18)
        code.branch(3, "lit")
        code.tile(0x0040, 2)
        code.branch(0, "button")
        code.label("lit")
        code.tile(0x0040, 3)
    code.label("button")
    code.bit(4, 1)
    code.branch(7, "held")
    code.moveq(0, 3)
    code.branch(0, "frame")
    code.label("held")
    code.word(0x4A03)  # TST.B D3.
    code.branch(6, "frame")
    code.moveq(1, 3)
    if catch:
        code.move(5, 0)
        code.word(0x9044, 0x0640, 12, 0x0C40, 24)  # |D5-D4| <= 12.
    else:
        code.word(0x0C40, 18)
    code.branch(2 if catch else 3, "frame")
    code.word(0x5247, 0x0C47, 10)
    code.branch(6, "scored")
    code.moveq(0, 7)
    code.label("scored")
    code.write("w", 7, SCORE)
    code.write("w", 7, 0x800000 if catch else 0x800002)
    code.write("w", 7, 0xD00000)
    code.sound(255)
    code.move(7, 0)
    code.word(0x0640, 0x1030)
    code.immediate("w", 0x7000 + 22 * 32 + 8, VRAM)
    code.write("w", 0, DATA)
    if catch:
        code.word(0x0644, 40, 0x0C44, 280)
        code.branch(3, "frame")
        code.word(0x383C, 40)
    code.branch(0, "frame")
    code.label("vblank")
    code.immediate("w", 4, IRQ)
    code.immediate("b", 0, 0x300001)
    code.word(0x4E73)
    program = bytearray(3 * 1024 * 1024)
    program[0x100:0x108] = b"NEO-GEO\x00"
    program[0x122:0x128] = struct.pack(">HI", 0x4EF9, 0x200)
    struct.pack_into(">I", program, 0x64, code.labels["vblank"])
    game_code = code.finish()
    program[0x200:0x200 + len(game_code)] = game_code
    # Exercise the normal bank latch with different bytes in two P banks.
    struct.pack_into(">HH", program, 0x100000, 0xABCD, 0x9876)
    struct.pack_into(">HH", program, 0x200000, 0x1357, 0x2468)
    return chip_order(program), flat_graphics(), sound_program(), effect(), sprite_graphics()


def diagnostics():
    code = M68k(0x200)
    code.immediate("w", 0xD1A6, MARKER + 4)
    for bank, marker in [(1, MARKER + 6), (0, MARKER + 8)]:
        code.immediate("b", bank, 0x2FFFF1)
        code.read("w", 0x200000, 0)
        code.write("w", 0, marker)
    code.immediate("w", 0x001F, 0x401FFE)
    code.immediate("w", 0x4F00, 0x400002)  # Red.
    code.immediate("w", 0x20F0, 0x400004)  # Green.
    code.tile(0x8000, 0x007F)  # Keep column 8 and every other source row.
    code.tile(0x8200, (480 << 7) | 1)  # One-tile window at (32, 16).
    code.tile(0x8400, 32 << 7)
    code.immediate("w", 0x0050, 0x3C0006)  # Reload raster timer at VBlank.
    code.immediate("w", 63, 0x3C000A)
    code.sound(1)
    code.label("frame")
    code.word(0x4E72, 0x2000)
    code.read("b", 0x320000, 0)
    code.write("b", 0, MARKER + 12)
    code.sound(2)
    code.branch(0, "frame")
    code.label("vblank")
    code.immediate("w", 4, IRQ)
    code.immediate("b", 0, 0x300001)
    code.word(0x4E73)
    code.label("raster")
    code.word(0x5279)  # ADDQ.W #1,($10000A).L
    code.long(MARKER + 10)
    code.immediate("w", 2, IRQ)
    code.word(0x4E73)

    p = bytearray(3 * 1024 * 1024)
    p[0x100:0x108] = b"NEO-GEO\x00"
    p[0x122:0x128] = struct.pack(">HI", 0x4EF9, 0x200)
    struct.pack_into(">II", p, 0x64, code.labels["vblank"], code.labels["raster"])
    struct.pack_into(">H", p, 0x100000, 0xABCD)
    struct.pack_into(">H", p, 0x200000, 0x1357)
    program = code.finish()
    p[0x200:0x200 + len(program)] = program

    m = sound_rom(65536)
    # For command 2 return ADPCM end flags; for command 1 program FM and ADPCM-B.
    driver = bytearray.fromhex("F5DB00FE022007DB06D30CF1ED45")
    for address, value in [
        (0xA5, 0x2A), (0xA1, 8), (0xB1, 7), (0xB5, 0x80), (0x31, 1),
        (0x51, 31), (0x81, 15), (0x28, 0x11),
        (0x11, 0x40), (0x19, 0xFF), (0x1A, 0xFF), (0x1B, 0xFF), (0x10, 0x80),
    ]:
        driver.extend(ym_write(4, address, value))
    driver.extend(bytes.fromhex("F1ED45"))
    m[0x66:0x66 + len(driver)] = driver
    # Distinct sample regions; ADPCM-B is a short original nibble pattern.
    vb = bytes([0x77, 0xFF, 0x19, 0x91] * 64)
    sprite = bytearray(128)
    # Raw planar bytes. x=8 and x=9 are red on line 0 and green on line 2.
    sprite[0] = 0b11
    sprite[2 * 4 + 2] = 0b11
    return chip_order(p), flat_graphics(), m, bytes(256), vb, sprite


def program_banking(size):
    bank_size = 1024 * 1024
    code = M68k(0x200)
    code.read("w", 0x0FFFFE, 0)
    code.write("w", 0, MARKER + 2)
    for select in range(5):
        code.immediate("b", select, 0x2FFFF1)
        code.read("w", 0x200000, 0)
        code.write("w", 0, MARKER + 4 + select * 2)
    code.immediate("w", 3, 0x2FFFF0)
    code.read("w", 0x2FFFFE, 0)
    code.write("w", 0, MARKER + 14)
    code.word(0x60FE)  # BRA.S to itself.

    p = bytearray(size)
    p[0x100:0x108] = b"NEO-GEO\x00"
    struct.pack_into(">HI", p, 0x122, 0x4EF9, 0x200)
    program = code.finish()
    p[0x200:0x200 + len(program)] = program
    struct.pack_into(">H", p, bank_size - 2, 0xF1ED)
    for bank, offset in enumerate(range(bank_size, size, bank_size), 1):
        struct.pack_into(">H", p, offset, bank * 0x1111)
    struct.pack_into(">H", p, 5 * bank_size - 2, 0x4EAD)
    return chip_order(p), flat_graphics(), sound_rom(32768), b"", b"", bytes(128)


def write_neo(path, title, regions):
    header = bytearray(4096)
    struct.pack_into("<4s6I", header, 0, b"NEO\x01", *map(len, regions))
    header[44:44 + len(title)] = title.encode("ascii")
    path.write_bytes(b"".join([header, *regions]))


def chip_order(data):
    ordered = bytearray(len(data))
    ordered[::2] = data[1::2]
    ordered[1::2] = data[::2]
    return ordered


def archive(path, files):
    with ZipFile(path, "w") as output:
        for name, data in sorted(files.items()):
            info = ZipInfo(name, (2000, 1, 1, 0, 0, 0))
            info.compress_type = ZIP_STORED
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            output.writestr(info, data)


def write_split_zip(path, prefix, regions):
    p, s, m, v, vb, c = regions
    assert not vb  # Conventional names use a single sample region.
    files = {
        f"{prefix}-p1.bin": p[:0x100000], f"{prefix}-p2.bin": p[0x100000:],
        f"{prefix}-s1.bin": s, f"{prefix}-m1.bin": m,
        f"{prefix}-c1.bin": bytes(c[::2]), f"{prefix}-c2.bin": bytes(c[1::2]),
    }
    if v:
        files[f"{prefix}-v1.bin"] = v
    archive(path, files)


def long_replay(game, short):
    initial = (HERE / f"{short}.replay").read_text()
    events = []
    if game == "Comet Catch":
        position, target, frame = 272, 40, 140
        while frame < 17880:
            movement = 8 if target > position else 4
            events.append((frame, movement))
            frame += abs(target - position) // 2
            events.extend([(frame, 0x10), (frame + 1, 0)])
            position = target
            target = 40 if target == 280 else target + 40
            frame += 90
    else:
        for frame in range(134, 18100 - 50, 64):
            events.extend([(frame, 0x10), (frame + 1, 0), (frame + 32, 0x10), (frame + 33, 0)])
    return initial + "".join(f"{frame} {buttons:02x} 00 00 00\n" for frame, buttons in events)


def build(output, verify):
    output.mkdir(parents=True, exist_ok=True)
    zoom = bytes(min(255, row * 256 // (scale + 1)) for scale in range(256) for row in range(256))
    for mode, filename in [("aes", "aes-bios.bin"), ("mvs", "sp-s2.sp1")]:
        files = {
            filename: reset_program(mode), "sfix.sfix": bytes(131072),
            "000-lo.lo": zoom,
        }
        if mode == "mvs":
            files["sm1.sm1"] = sound_rom(131072)
        archive(output / f"{mode}-bios.zip", files)
        if mode == "aes":
            program = files[filename]
            erased = bytearray(len(program))
            erased[:8] = program[:8]
            erased[0x400:0x402] = program[0x400:0x402]
            files[filename] = erased
            archive(output / "aes-erased-bios.zip", files)
            files[filename] = reset_program(mode, ori_entry=True)
            archive(output / "aes-ori-bios.zip", files)
    for game, short in [("Comet Catch", "comet-catch"), ("Signal Light", "signal-light")]:
        p, s, m, v, c = cartridge_game(game)
        regions = (p, s, m, v, b"", c)
        (output / f"{short}.replay").write_text(long_replay(game, short), encoding="ascii")
        write_neo(output / f"{short}.neo", game, regions)
        write_split_zip(output / f"{short}.zip", short, regions)
    write_neo(output / "diagnostics.neo", "Diagnostics", diagnostics())
    for name, kib in [("program-banks", 5120), ("oversized-program", 5632)]:
        regions = program_banking(kib * 1024)
        write_neo(output / f"{name}.neo", name, regions)
        write_split_zip(output / f"{name}.zip", name, regions)
    files = sorted([*output.glob("*.neo"), *output.glob("*.zip"), *output.glob("*.replay")])
    hashes = "".join(f"{sha256(path.read_bytes()).hexdigest()}  {path.name}\n" for path in files)
    if verify and hashes != (HERE / "SHA256SUMS").read_text():
        raise SystemExit("fixture SHA-256 mismatch")
    print(hashes, end="")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", default=HERE / "generated", type=Path)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    build(args.output, args.verify)
