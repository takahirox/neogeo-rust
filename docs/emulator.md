# Neo Geo player

## Machine

`neogeo-core` owns the machine and the normalized ROM data.
`neogeo-runner` runs the same machine without a browser. `neogeo-wasm`
exports local import, input, frame execution, video, audio, and save methods.
The browser presents the RGBA framebuffer and schedules the core's signed
16-bit stereo PCM with Web Audio.

The scheduler uses 24.167829 MHz for NTSC AES and 24 MHz for NTSC MVS.
The 68000, Z80, YM2610 and pixel clock are master clock divided by 2, 6, 3
and 4. The frame is 384 × 264 pixel clocks and the active area is 320 × 224.
For title graphics and text, keep important pixels within the centered 304 ×
224 safe area. CPU instructions are ordered on the master timeline. Raster
timing and VRAM/palette rendering are evaluated at instruction and scanline
boundaries, respectively. YM2610 output is mixed at 48 kHz. Both YM2610 port
pairs share a wait window of 17 chip clocks after an address write or 83
after a data write. Writes during that window have no effect. The modeled
MVS cabinet has one slot, a 64 KiB backup RAM and two coin inputs.

## Cartridge files

Use a plain, unencrypted cartridge with one ordinary 68000 program ROM window,
one non-banked FIX region, and standard Z80, sample and sprite mappings.

- `.neo` v1 uses a 4096-byte header with magic `NEO` followed by byte
  `0x01`. Six little-endian lengths give P, S, M1, V1 (ADPCM-A),
  V2 (dedicated ADPCM-B, if present), and C in that order. P starts with
  the fixed program bank and uses 16-bit chip byte order. C contains
  byte-interleaved odd and even C chips.
- Conventional split ZIP names use a common set prefix and chip number, for
  example `001-p1.p1`, `001-s1.s1`, `001-m1.m1`, `001-v1.v1`,
  `001-c1.c1`, and `001-c2.c2`. The extensions `.bin` and `.rom` also
  work. Chip indices must be consecutive from 1 in each region. The loader
  concatenates P and V chips in numerical order and interleaves each
  adjacent odd/even C pair byte by byte. A single conventional 2 MiB P chip
  moves its second MiB into the fixed window. Ordinary multi-chip P sets use
  the existing chip order. Use a layout file for alternate maps.
- A custom split ZIP must include a root `cartridge.txt` with the following
  version line and fields. Member names are case-insensitive. Lists are in
  chip order. Leave `va` or `vb` empty if omitted and omit all unassigned
  members.

```text
neogeo-cartridge-v1
p-order=chip
p=main.bin,bank.bin
s=hud.bin
m=sound.bin
va=voice-a.bin
vb=voice-b.bin
c=sprites-odd.bin,sprites-even.bin
```

`p-order` accepts `chip` (swap each byte pair), `big-endian` (already
in CPU order), and `chip-rotate` (swap the halves of one 2 MiB dump and
then swap byte pairs). The normalized P must contain `NEO-GEO` at
`$100`. In both formats the loader accepts P regions of 512 KiB, 1 MiB,
or 2–5 MiB in 512 KiB increments. The map has a fixed 1 MiB window and
four selectable 1 MiB banks. The modeled PROGBK1 latch uses D0 and D1
to select a bank. Larger P regions are rejected at import. S supports
32, 64 or 128 KiB, and M1 supports power-of-two sizes from 32 to 512 KiB.
Each sample region can contain up to 16 MiB aligned to 256 bytes. C can
contain up to 128 MiB in complete 128-byte tiles, with equally sized split
pairs. If there is no separate V2 region, both ADPCM engines address V1.

ZIP files support flat stored or DEFLATE members with a 64-member limit. The
file and the sum of its decompressed members are each capped at 192 MiB for a
cartridge and 1 MiB for a BIOS. Member names must be distinct and contain
only ASCII letters, digits, dots, underscores or hyphens. The loader uses
memory throughout. Multi-disk ZIP, ZIP64, encryption, ROM parent/clone
resolution, transition VROM maps, special protection and cartridge add-on
boards are outside the supported layouts. A `.neo` image has no reliable
board declaration. Passing format checks establishes the input layout.

The cartridge identity is a domain-separated SHA-256 over lengths and
normalized bytes of all six regions. File name, ZIP compression, and
descriptive metadata are independent of identity.

## Firmware ZIP

Supply the files for the selected mode at the ZIP root.

| Component | File name | Size and order |
| --- | --- | --- |
| AES program | `aes-bios.bin`, `neo-epo.bin`, `neo-po.bin`, `neo-epo.sp1` or `neo-po.sp1` | 128 KiB, 16-bit chip byte order |
| MVS program | `sp-s2.sp1`, `sp-s.sp1`, `sp-u2.sp1` or `sp-j2.sp1` | 128 KiB, 16-bit chip byte order |
| System FIX | `sfix.sfix` | 128 KiB, raw |
| Zoom table | `000-lo.lo` | 64 or 128 KiB, raw. The first 64 KiB are used. |
| MVS sound firmware | `sm1.sm1` | 128 KiB, raw Z80 bytes, required for MVS |

Select exactly one program of the required mode. The importer checks the
hardware and region descriptor, initial stack pointer, and address and
word order of the reset entry. The AES Z80 boots from cartridge M1. The
MVS Z80 boots from SM1 until firmware selects cartridge graphics and sound.
Older AES ZIPs with a 128 KiB SM1 remain readable and retain their original
BIOS identity for existing states. The AES machine uses M1 with either ZIP
layout. The BIOS identity includes mode and normalized bytes of all supplied
components. To use a different local BIOS, select
a new ZIP. **Remove BIOS** discards the selection for the current mode
and ejects the running cartridge. Previously saved data remains available
when the matching BIOS is opened again.

The source-built diagnostic firmware provides genuine 68000 reset vectors,
cart vector selection, and a jump through the cartridge's USER entry.
The MVS ZIP also provides a small Z80 boot program. Both modes declare
the US region. The firmware is
intended for the repository fixtures. Retail firmware boot and service-call
compatibility remain unverified. The filenames in the table describe the
import layout.

## Controls and local data

| Action | Player 1 | Player 2 |
| --- | --- | --- |
| Directions | Arrow keys | I, K, J, L |
| A, B, C, D | Z, X, A, S | V, B, N, M |
| Start | Enter | O |
| AES Select | Shift | P |
| MVS Coin | 1 | 2 |

MVS service and test use 3 and 4. Standard gamepad directions use the
D-pad or left stick. Face buttons A, B, X, and Y feed Neo Geo A, B, C, and
D in that order. The Select button acts as Coin in MVS. The touchscreen
supports D-pad diagonals and simultaneous touches. Hold F, the first pad's
right shoulder or the speed button to apply the selected multiplier.
Hold Space or Enter on a focused on-screen controller button to press it.
F also works while the held-speed selector has focus.
Audio is silent while a speed hold is active.

The app stores game files, BIOS files, preferences and save data in
IndexedDB on the local origin. The in-game memory card is a shared 2 KiB
8-bit device across all cartridges and both modes. The MVS cabinet's
64 KiB backup RAM is shared by cartridges using the same normalized BIOS.
AES has no cabinet RAM. Reset preserves both persistent devices.
**Save data** exports or replaces one device at a time. Device exports
contain a versioned header and identity. Share a card across games by
importing its card file. A cabinet file requires the matching MVS BIOS.
If storage fails, keep the tab open to export or retry the pending writes.
Pending cabinet saves remain available in **Save data** after a system or
BIOS change. Each entry shows its original BIOS identity.
If another tab writes a shared device first, this tab retains its pending
copy for export and reports the conflict. Export before reloading to
choose which copy to continue with.

Save states capture CPU, video, sound, timing, working memory and device
latches at a frame boundary. They contain the cartridge and BIOS
identities, a version and a checksum. Loading retains current memory card
and backup RAM bytes. Use **Save state** to capture, load, remove, import
or export timestamped entries. Save states and device exports are distinct
formats.

## Compatibility limits

The verified configurations are the original test guests and their
diagnostic firmware in both modes. Instruction timing is approximate.
Unverified CPU cases include address-error details, undocumented Z80
behavior and cycle-level ordering. Sound has digital SSG, four-operator
FM and ADPCM paths. Analog attenuation, FM envelope and detune tables,
YM2610 LFO and CSM, polyphonic fidelity, and other chip details remain
incomplete. LSPC access arbitration, mid-scanline effects, size-33 sprite
wrapping and precise palette DAC/shadow behavior remain incomplete.
The cabinet RTC/calendar, soft DIP service behavior in retail firmware,
multi-slot boards, PAL, CD and protected or encrypted cartridges are
outside the tested path. The 68000 routes illegal instructions through its
exception vectors. The Z80 reports unsupported encodings with the program counter.

## Implementation references

- [Neo Geo cartridges](https://wiki.neogeodev.org/index.php/Cartridges),
  [68k memory map](https://wiki.neogeodev.org/index.php/68k_memory_map),
  [mapped registers](https://wiki.neogeodev.org/index.php/Memory_mapped_registers),
  [bank switching](https://wiki.neogeodev.org/index.php/Bankswitching),
  [system ROM](https://wiki.neogeodev.org/index.php/System_ROM),
  [BIOS vectors](https://wiki.neogeodev.org/index.php/68k_vector_table)
  and [memory card](https://wiki.neogeodev.org/index.php/Memory_card).
- [Motorola M68000 Programmer's Reference Manual](https://www.nxp.com/docs/en/reference-manual/M68000PRM.pdf),
  [Motorola M68000 User's Manual, §6.3.6](https://www.nxp.com/docs/en/reference-manual/MC68000UM.pdf),
  [Zilog Z80 CPU User Manual](https://www.zilog.com/docs/z80/um0080.pdf)
  and [Neo Geo Z80 ports](https://wiki.neogeodev.org/index.php/Z80_port_map).
- [Clock](https://wiki.neogeodev.org/index.php/Clock),
  [video timing](https://wiki.neogeodev.org/index.php/Display_timing),
  [VRAM](https://wiki.neogeodev.org/index.php/VRAM),
  [FIX graphics](https://wiki.neogeodev.org/index.php/Fix_graphics_format),
  [sprites](https://wiki.neogeodev.org/index.php/Sprites),
  [sprite graphics](https://wiki.neogeodev.org/index.php/Sprite_graphics_format),
  [vertical zoom ROM](https://wiki.neogeodev.org/index.php/L0_ROM),
  [color palette RAM](https://wiki.neogeodev.org/index.php/Palette_RAM)
  and [raster timer](https://wiki.neogeodev.org/index.php/Timer_interrupt).
- [Yamaha YM2610 Application Manual](https://ajworld.net/neogeodev/ym2610am_en.html),
  [YM2610 registers](https://wiki.neogeodev.org/index.php/YM2610_registers),
  [timers](https://wiki.neogeodev.org/index.php/YM2610_timers),
  [SSG](https://wiki.neogeodev.org/index.php/SSG),
  [FM](https://wiki.neogeodev.org/index.php/FM),
  [ADPCM](https://wiki.neogeodev.org/index.php/ADPCM)
  and [ADPCM predictor reference](https://wiki.neogeodev.org/index.php/ADPCM_codecs).
- [MiSTer loader](https://github.com/MiSTer-devel/Main_MiSTer/blob/master/support/neogeo/neogeo_loader.cpp)
  and [TerraOnion cartridge documentation](https://terraonion.com/app/uploads/NeoSD_PRO_AES_Manual.pdf)
  for container layout and cartridge import context.
