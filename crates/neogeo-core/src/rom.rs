//! Normalize cartridge and system ROM files before exposing them to the machine.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::io::{Cursor, Read};
use zip::{CompressionMethod, ZipArchive};

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;
pub(crate) const PROGRAM_BANK_SIZE: usize = MIB;
pub(crate) const PROGRAM_BANK_MASK: u8 = 0b11;
pub(crate) const MAX_PROGRAM_BANK_OFFSET: usize =
    (PROGRAM_BANK_MASK as usize + 1) * PROGRAM_BANK_SIZE;
const MAX_PROGRAM_SIZE: usize = PROGRAM_BANK_SIZE + MAX_PROGRAM_BANK_OFFSET;
const NEO_HEADER: usize = 4 * KIB;
const MAX_MEMBERS: usize = 64;
pub const MAX_CARTRIDGE_FILE: usize = 192 * MIB;
pub const MAX_BIOS_FILE: usize = MIB;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Aes,
    Mvs,
}

impl Mode {
    pub fn parse(text: &str) -> Result<Self, ImportError> {
        match text {
            "aes" => Ok(Self::Aes),
            "mvs" => Ok(Self::Mvs),
            _ => invalid("mode must be aes or mvs"),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct ImportError(String);

impl fmt::Display for ImportError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.0)
    }
}

impl std::error::Error for ImportError {}

fn invalid<T>(message: impl Into<String>) -> Result<T, ImportError> {
    Err(ImportError(message.into()))
}

pub struct Cartridge {
    pub(crate) program: Vec<u8>,
    pub(crate) fix: Vec<u8>,
    pub(crate) sound: Vec<u8>,
    pub(crate) samples_a: Vec<u8>,
    pub(crate) samples_b: Vec<u8>,
    pub(crate) sprites: Vec<u8>,
    identity: [u8; 32],
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ProgramOrder {
    BigEndian,
    Chip,
}

impl Cartridge {
    pub fn load(file: &[u8]) -> Result<Self, ImportError> {
        match file.get(..4) {
            Some(b"NEO\x01") => Self::from_neo(file),
            Some(b"PK\x03\x04") => Self::from_zip(file),
            Some(header) if header.starts_with(b"NEO") => invalid("unsupported .neo version"),
            _ => invalid("expected a .neo v1 image or a ZIP cartridge"),
        }
    }

    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }

    fn from_neo(file: &[u8]) -> Result<Self, ImportError> {
        if file.len() < NEO_HEADER || file.len() > MAX_CARTRIDGE_FILE {
            return invalid("invalid .neo file size");
        }
        let sizes: [usize; 6] = std::array::from_fn(|i| {
            let start = 4 + i * 4;
            u32::from_le_bytes(file[start..start + 4].try_into().unwrap()) as usize
        });
        validate_sizes(sizes)?;
        if sizes
            .iter()
            .try_fold(NEO_HEADER, |sum, &size| sum.checked_add(size))
            != Some(file.len())
        {
            return invalid(".neo payload does not match its header sizes");
        }
        let mut offset = NEO_HEADER;
        let regions = sizes.map(|size| {
            let region = file[offset..offset + size].to_vec();
            offset += size;
            region
        });
        Self::from_regions(regions, ProgramOrder::Chip)
    }

    fn from_zip(file: &[u8]) -> Result<Self, ImportError> {
        let mut files = read_zip(file, MAX_CARTRIDGE_FILE)?;
        let (names, order, rotate) = if let Some(layout) = files.remove("cartridge.txt") {
            parse_layout(&layout)?
        } else {
            let names = conventional_layout(files.keys())?;
            let rotate = names[0].len() == 1 && files[&names[0][0]].len() == 2 * MIB;
            (names, ProgramOrder::Chip, rotate)
        };

        let [p, s, m, va, vb, c] = names;
        let count = p.len();
        let mut program = concatenate(&mut files, p)?;
        if rotate {
            if count != 1 || program.len() != 2 * MIB {
                return invalid("p-order=chip-rotate requires a single 2 MiB P chip");
            }
            program.rotate_left(MIB);
        }
        let fix = concatenate(&mut files, s)?;
        let sound = concatenate(&mut files, m)?;
        let samples_a = concatenate(&mut files, va)?;
        let samples_b = concatenate(&mut files, vb)?;
        if c.len() % 2 != 0 {
            return invalid("C ROM chips must be listed in odd/even pairs");
        }
        let mut sprites = Vec::new();
        for pair in c.as_chunks::<2>().0 {
            let odd = take(&mut files, &pair[0])?;
            let even = take(&mut files, &pair[1])?;
            if odd.len() != even.len() || odd.len() % 64 != 0 {
                return invalid("each C ROM pair must have equal, tile-aligned chip sizes");
            }
            sprites.reserve(odd.len() * 2);
            for (odd, even) in odd.as_chunks::<2>().0.iter().zip(even.as_chunks::<2>().0) {
                // Chip pairs are interleaved bytewise on disk. Each group of
                // four bytes is [plane 0, plane 2, plane 1, plane 3].
                sprites.extend([odd[0], even[0], odd[1], even[1]]);
            }
        }
        if let Some(name) = files.keys().next() {
            return invalid(format!("unassigned cartridge ZIP member: {name}"));
        }
        Self::from_regions([program, fix, sound, samples_a, samples_b, sprites], order)
    }

    fn from_regions(
        [mut program, fix, sound, samples_a, samples_b, sprites]: [Vec<u8>; 6],
        order: ProgramOrder,
    ) -> Result<Self, ImportError> {
        let regions = [&program, &fix, &sound, &samples_a, &samples_b, &sprites];
        validate_sizes(regions.map(Vec::len))?;
        if order == ProgramOrder::Chip {
            swap_words(&mut program);
        }
        // The cartridge header is visible at $100 after reset even when the
        // BIOS supplies the lower 128 bytes of vectors.
        if program.get(0x100..0x107) != Some(b"NEO-GEO") {
            return invalid("P ROM lacks a Neo Geo cartridge header after word ordering");
        }
        let identity = identity(
            b"neogeo cartridge v1",
            [&program, &fix, &sound, &samples_a, &samples_b, &sprites],
        );
        Ok(Self {
            program,
            fix,
            sound,
            samples_a,
            samples_b,
            sprites,
            identity,
        })
    }
}

fn validate_sizes([p, s, m, va, vb, c]: [usize; 6]) -> Result<(), ImportError> {
    if p > MAX_PROGRAM_SIZE {
        return invalid("P ROM exceeds the 5 MiB program map");
    }
    if !(p == 512 * KIB || p == MIB || (p >= 2 * MIB && p.is_multiple_of(512 * KIB))) {
        return invalid(
            "unsupported P ROM size (expected 512 KiB, 1 MiB, or 2–5 MiB in 512 KiB steps)",
        );
    }
    if !matches!(s, 0x8000 | 0x10000 | 0x20000) {
        return invalid("unsupported S ROM size (expected 32, 64 or 128 KiB)");
    }
    if !matches!(m, 0x8000 | 0x10000 | 0x20000 | 0x40000 | 0x80000) {
        return invalid("unsupported M1 ROM size (expected 32–512 KiB, power of two)");
    }
    if c == 0 || c > 128 * MIB || c % 128 != 0 {
        return invalid("invalid C ROM size (expected up to 128 MiB in 128-byte tiles)");
    }
    if [va, vb]
        .iter()
        .any(|&size| size > 16 * MIB || size % 256 != 0)
    {
        return invalid("invalid V ROM size (expected up to 16 MiB per region)");
    }
    Ok(())
}

type Layout = [Vec<String>; 6];

fn parse_layout(file: &[u8]) -> Result<(Layout, ProgramOrder, bool), ImportError> {
    if file.len() > 4096 {
        return invalid("cartridge.txt exceeds 4 KiB");
    }
    let Ok(file) = std::str::from_utf8(file) else {
        return invalid("cartridge.txt must be UTF-8");
    };
    let mut names: Layout = Default::default();
    let mut seen = [false; 6];
    let mut order = None;
    let mut rotate = false;
    let mut lines = file.lines();
    if lines.next() != Some("neogeo-cartridge-v1") {
        return invalid("unsupported cartridge.txt layout version");
    }
    for line in lines.filter(|line| !line.trim().is_empty()) {
        let Some((key, value)) = line.split_once('=') else {
            return invalid("expected key=value in cartridge.txt");
        };
        let key = key.trim();
        let value = value.trim();
        if key == "p-order" && order.is_none() {
            order = Some(match value {
                "chip" => ProgramOrder::Chip,
                "big-endian" => ProgramOrder::BigEndian,
                "chip-rotate" => {
                    rotate = true;
                    ProgramOrder::Chip
                }
                _ => return invalid("unknown p-order in cartridge.txt"),
            });
            continue;
        }
        let Some(index) = ["p", "s", "m", "va", "vb", "c"]
            .iter()
            .position(|&name| name == key)
        else {
            return invalid(format!("unknown or repeated cartridge.txt field: {key}"));
        };
        if std::mem::replace(&mut seen[index], true) {
            return invalid(format!("repeated cartridge.txt field: {key}"));
        }
        if !value.is_empty() {
            names[index] = value
                .split(',')
                .map(|name| name.trim().to_ascii_lowercase())
                .collect();
        }
    }
    if names[1].len() != 1 || names[2].len() != 1 {
        return invalid("cartridge.txt must name exactly one S chip and one M1 chip");
    }
    let Some(order) = order else {
        return invalid("cartridge.txt is missing p-order");
    };
    Ok((names, order, rotate))
}

fn conventional_layout<'a>(files: impl Iterator<Item = &'a String>) -> Result<Layout, ImportError> {
    let mut chips: [BTreeMap<u8, String>; 6] = Default::default();
    let mut set = None;
    for name in files {
        let Some((prefix, tail)) = name.rsplit_once('-') else {
            return invalid("ambiguous split ZIP; supply cartridge.txt");
        };
        let Some((stem, extension)) = tail.split_once('.') else {
            return invalid("ambiguous split ZIP; supply cartridge.txt");
        };
        let Some(kind) = stem.as_bytes().first() else {
            return invalid("missing chip identifier");
        };
        let index = match kind {
            b'p' => 0,
            b's' => 1,
            b'm' => 2,
            b'v' => 3,
            b'c' => 5,
            _ => return invalid("unrecognized split ZIP chip; supply cartridge.txt"),
        };
        let number = stem[1..]
            .parse::<u8>()
            .ok()
            .filter(|n| (1..=32).contains(n));
        let Some(number) = number else {
            return invalid("unrecognized split ZIP chip number; supply cartridge.txt");
        };
        if prefix.is_empty() || (extension != "bin" && extension != "rom" && extension != stem) {
            return invalid("ambiguous split ZIP member; supply cartridge.txt");
        }
        if set.is_some_and(|id| id != prefix) || chips[index].insert(number, name.clone()).is_some()
        {
            return invalid("ambiguous split ZIP set or duplicate chip; supply cartridge.txt");
        }
        set = Some(prefix);
    }
    for group in &chips {
        if group.keys().copied().ne(1..=group.len() as u8) {
            return invalid("nonconsecutive split ZIP chips; supply cartridge.txt");
        }
    }
    if chips[1].len() != 1 || chips[2].len() != 1 {
        return invalid("split ZIP requires one S1 and one M1 ROM");
    }
    Ok(chips.map(|group| group.into_values().collect()))
}

fn concatenate(
    files: &mut BTreeMap<String, Vec<u8>>,
    names: Vec<String>,
) -> Result<Vec<u8>, ImportError> {
    let mut output = Vec::new();
    for name in names {
        let mut bytes = take(files, &name)?;
        if output.is_empty() {
            output = bytes;
        } else {
            output.append(&mut bytes);
        }
    }
    Ok(output)
}

fn take(files: &mut BTreeMap<String, Vec<u8>>, name: &str) -> Result<Vec<u8>, ImportError> {
    files
        .remove(name)
        .ok_or_else(|| ImportError(format!("missing or repeated ROM member: {name}")))
}

pub struct Bios {
    pub(crate) program: Vec<u8>,
    pub(crate) fix: Vec<u8>,
    pub(crate) zoom: Vec<u8>,
    pub(crate) sound: Vec<u8>,
    mode: Mode,
    identity: [u8; 32],
}

impl Bios {
    pub fn load(file: &[u8], mode: Mode) -> Result<Self, ImportError> {
        let mut files = read_zip(file, MAX_BIOS_FILE)?;
        let program_names: &[&str] = match mode {
            Mode::Aes => &[
                "aes-bios.bin",
                "neo-epo.bin",
                "neo-po.bin",
                "neo-epo.sp1",
                "neo-po.sp1",
            ],
            Mode::Mvs => &["sp-s2.sp1", "sp-s.sp1", "sp-u2.sp1", "sp-j2.sp1"],
        };
        let mut matching = program_names
            .iter()
            .filter(|&&name| files.contains_key(name));
        let Some(&program_name) = matching.next() else {
            return invalid(format!(
                "selected mode requires {} or a documented equivalent in the BIOS ZIP",
                program_names[0]
            ));
        };
        if matching.next().is_some() {
            return invalid("BIOS ZIP contains multiple matching program ROMs; select one");
        }
        let mut program = take(&mut files, program_name)?;
        let fix = take(&mut files, "sfix.sfix")?;
        let mut zoom = take(&mut files, "000-lo.lo")?;
        let sound = match mode {
            // Keep the identity of older AES ZIPs that included SM1.
            Mode::Aes => files.remove("sm1.sm1"),
            Mode::Mvs => Some(take(&mut files, "sm1.sm1")?),
        };
        if !files.is_empty() {
            return invalid("BIOS ZIP must contain only the documented components");
        }
        if program.len() != 128 * KIB
            || fix.len() != 128 * KIB
            || !matches!(zoom.len(), 0x10000 | 0x20000)
            || sound.as_ref().is_some_and(|rom| rom.len() != 128 * KIB)
        {
            return invalid("wrong component size for the supported BIOS layout");
        }
        zoom.truncate(64 * KIB);
        swap_words(&mut program);
        const DESCRIPTOR: usize = 0x400;
        let hardware = if mode == Mode::Mvs { 0x80 } else { 0 };
        if program[DESCRIPTOR] != hardware || program[DESCRIPTOR + 1] > 2 {
            return invalid(
                "BIOS hardware or region descriptor is incompatible with the selected mode",
            );
        }
        let stack = u32::from_be_bytes(program[..4].try_into().unwrap());
        let pc = u32::from_be_bytes(program[4..8].try_into().unwrap());
        // A zero opcode at the reset entry is legal (ORI.B #imm,D0).
        if stack & 1 != 0
            || !(0x100006..=0x110000).contains(&stack)
            || pc & 1 != 0
            || !(0xc00080..0xc20000).contains(&pc)
            || program[(pc as usize & 0x1ffff)..][..2] == [0xff, 0xff]
        {
            return invalid("invalid BIOS reset vectors or program word order");
        }
        // Ignore the reset vectors and descriptor when checking for zero fill.
        if program[8..DESCRIPTOR]
            .iter()
            .chain(&program[DESCRIPTOR + 2..])
            .all(|&byte| byte == 0)
        {
            return invalid("BIOS program ROM is erased");
        }
        let sound = sound.unwrap_or_default();
        let identity = identity(
            match mode {
                Mode::Aes => b"neogeo AES BIOS v1",
                Mode::Mvs => b"neogeo MVS BIOS v1",
            },
            [&program, &fix, &zoom, &sound],
        );
        Ok(Self {
            program,
            fix,
            zoom,
            sound,
            mode,
            identity,
        })
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }
}

fn swap_words(data: &mut [u8]) {
    for pair in data.as_chunks_mut::<2>().0 {
        pair.swap(0, 1);
    }
}

fn identity<const N: usize>(domain: &[u8], regions: [&Vec<u8>; N]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(domain);
    for region in regions {
        hash.update((region.len() as u64).to_le_bytes());
        hash.update(region);
    }
    hash.finalize().into()
}

fn read_zip(file: &[u8], limit: usize) -> Result<BTreeMap<String, Vec<u8>>, ImportError> {
    if file.len() > limit {
        return invalid("ZIP file exceeds the import size limit");
    }
    // Bound the central directory entry count before asking the ZIP reader
    // to build its index. This lane uses single-disk, non-ZIP64 archives.
    let footer = (file.len().saturating_sub(65557)..file.len().saturating_sub(21))
        .rev()
        .find_map(|offset| {
            let end = &file[offset..];
            (end.starts_with(b"PK\x05\x06")
                && usize::from(u16::from_le_bytes([end[20], end[21]])) + 22 == end.len())
            .then_some((offset, end))
        })
        .ok_or_else(|| ImportError("invalid ZIP end record".into()))?;
    let (central_end, end) = footer;
    let count = usize::from(u16::from_le_bytes([end[10], end[11]]));
    let central_start = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
    let central_size = u32::from_le_bytes(end[12..16].try_into().unwrap()) as usize;
    if (central_end >= 20 && &file[central_end - 20..central_end - 16] == b"PK\x06\x07")
        || end[4..8] != [0; 4]
        || end[8..10] != end[10..12]
        || !(1..=MAX_MEMBERS).contains(&count)
        || central_start.checked_add(central_size) != Some(central_end)
    {
        return invalid("ZIP requires a bounded single-disk central directory");
    }
    let mut records = &file[central_start..central_end];
    for _ in 0..count {
        if records.len() < 46 || !records.starts_with(b"PK\x01\x02") {
            return invalid("invalid ZIP central directory entry");
        }
        let length = [28, 30, 32].into_iter().fold(46, |total, field| {
            total + usize::from(u16::from_le_bytes([records[field], records[field + 1]]))
        });
        records = records
            .get(length..)
            .ok_or_else(|| ImportError("truncated ZIP central directory".into()))?;
    }
    if !records.is_empty() {
        return invalid("ZIP member count disagrees with its central directory");
    }
    let zip_error = |error: zip::result::ZipError| ImportError(format!("invalid ZIP: {error}"));
    let mut archive = ZipArchive::new(Cursor::new(file)).map_err(zip_error)?;
    if archive.len() != count || archive.offset() != 0 {
        return invalid("ZIP contains duplicate members or an unsupported prefix");
    }

    let mut archive_size = 0;
    let mut files = BTreeMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(zip_error)?;
        let name = entry.name().map_err(zip_error)?.to_ascii_lowercase();
        if name.is_empty()
            || name.len() > 128
            || name.starts_with('.')
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            || !entry.is_file()
            || entry.is_symlink()
            || !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
        {
            return invalid("ZIP members must be flat, unencrypted stored or deflated files");
        }
        if files.contains_key(&name) {
            return invalid(format!("duplicate ZIP member: {name}"));
        }
        let expected = usize::try_from(entry.size())
            .ok()
            .filter(|&size| size > 0 && size <= limit)
            .ok_or_else(|| ImportError("invalid ZIP member size".into()))?;
        if expected > limit - archive_size {
            return invalid("ZIP exceeds the decompressed size limit");
        }
        let mut output = Vec::new();
        entry
            .by_ref()
            .take(expected as u64 + 1)
            .read_to_end(&mut output)
            .map_err(|error| ImportError(format!("cannot decompress {name}: {error}")))?;
        if output.len() != expected {
            return invalid(format!("decompressed size mismatch: {name}"));
        }
        archive_size += output.len();
        files.insert(name, output);
    }
    Ok(files)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            archive
                .start_file(
                    name,
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
                )
                .unwrap();
            archive.write_all(data).unwrap();
        }
        archive.finish().unwrap().into_inner()
    }

    pub(crate) fn firmware(mode: Mode) -> Bios {
        let mut program = vec![0; 128 * KIB];
        program[..8].copy_from_slice(&[0x00, 0x10, 0xf3, 0, 0, 0xc0, 0x05, 0]);
        program[0x500..0x504].copy_from_slice(&[0x60, 0xfe, 0x4e, 0x71]);
        program[0x400] = if mode == Mode::Mvs { 128 } else { 0 };
        swap_words(&mut program);
        let fix = vec![0; 128 * KIB];
        let zoom = vec![0; 64 * KIB];
        let sound = vec![0x76; 128 * KIB];
        let mut files: Vec<(&str, &[u8])> = vec![
            (
                if mode == Mode::Aes {
                    "aes-bios.bin"
                } else {
                    "sp-s2.sp1"
                },
                &program,
            ),
            ("sfix.sfix", &fix),
            ("000-lo.lo", &zoom),
        ];
        if mode == Mode::Mvs {
            files.push(("sm1.sm1", &sound));
        }
        Bios::load(&zip(&files), mode).unwrap()
    }

    pub(crate) fn cart() -> Cartridge {
        let mut program = vec![0; 3 * MIB];
        program[0x100..0x107].copy_from_slice(b"NEO-GEO");
        program[0] = 0x77;
        program[MIB] = 0x31;
        program[2 * MIB] = 0x43;
        let mut sound = vec![0; 128 * KIB];
        sound[0x8000] = 0x52;
        sound[0x4000] = 0x93;
        Cartridge::from_regions(
            [
                program,
                vec![0; 32 * KIB],
                sound,
                vec![],
                vec![],
                vec![0; 128],
            ],
            ProgramOrder::BigEndian,
        )
        .unwrap()
    }

    #[test]
    fn cartridge_zip_and_neo_agree_on_chip_order_and_identity() {
        let mut program = vec![0; 2 * MIB];
        program[MIB + 0x100..MIB + 0x107].copy_from_slice(b"NEO-GEO");
        program[0] = 0x41;
        swap_words(&mut program);
        let fix = vec![5; 32 * KIB];
        let sound = vec![2; 32 * KIB];
        let mut odd = [0; 64];
        let mut even = [0; 64];
        odd[..2].copy_from_slice(&[0xa1, 0xb2]);
        even[..2].copy_from_slice(&[0xc3, 0xd4]);
        let mut sprites = [0; 128];
        sprites[..4].copy_from_slice(&[0xa1, 0xc3, 0xb2, 0xd4]);
        let split = zip(&[
            ("x-p1.bin", &program),
            ("x-s1.s1", &fix),
            ("X-M1.ROM", &sound),
            ("x-c2.bin", &even),
            ("x-c1.bin", &odd),
        ]);
        program.rotate_left(MIB);
        let regions: [&[u8]; 6] = [&program, &fix, &sound, &[], &[], &sprites];
        let mut neo = vec![0; NEO_HEADER];
        neo[..4].copy_from_slice(b"NEO\x01");
        for (index, region) in regions.iter().enumerate() {
            neo[4 + index * 4..][..4].copy_from_slice(&(region.len() as u32).to_le_bytes());
            neo.extend_from_slice(region);
        }
        let from_split = Cartridge::load(&split).unwrap();
        let from_neo = Cartridge::load(&neo).unwrap();
        assert_eq!(from_split.program[MIB], 0x41);
        assert_eq!(&from_split.sprites[..4], &[0xa1, 0xc3, 0xb2, 0xd4]);
        assert_eq!(from_split.identity(), from_neo.identity());
        neo.truncate(neo.len() - 1);
        assert!(Cartridge::load(&neo).is_err());
    }

    #[test]
    fn invalid_zip_members_and_limits_are_rejected_before_normalization() {
        assert!(read_zip(&zip(&[("a.bin", &[0; 16384])]), 1024).is_err());
        assert!(read_zip(&zip(&[("a.bin", &[1]), ("A.bin", &[2])]), 1024).is_err());
        assert!(read_zip(&zip(&[("../a.bin", &[0])]), 1024).is_err());
        assert!(Cartridge::load(&zip(&[("set-p1.bin", &[0]), ("diff-s1.bin", &[0])])).is_err());
        let names: Vec<_> = (0..=MAX_MEMBERS)
            .map(|index| format!("{index}.bin"))
            .collect();
        let entries: Vec<(&str, &[u8])> = names
            .iter()
            .map(|name| (name.as_str(), [0].as_slice()))
            .collect();
        assert!(read_zip(&zip(&entries), 16000).is_err());
    }

    #[test]
    fn mislabeled_and_incomplete_firmware_fails() {
        let firmware = firmware(Mode::Aes);
        let mut program = firmware.program;
        swap_words(&mut program);
        let bad = zip(&[
            ("sp-s2.sp1", &program),
            ("sfix.sfix", &firmware.fix),
            ("000-lo.lo", &firmware.zoom),
            ("sm1.sm1", &vec![0x76; 128 * KIB]),
        ]);
        assert!(
            Bios::load(&bad, Mode::Mvs)
                .err()
                .unwrap()
                .to_string()
                .contains("descriptor")
        );
        let missing = zip(&[("aes-bios.bin", &program)]);
        assert!(
            Bios::load(&missing, Mode::Aes)
                .err()
                .unwrap()
                .to_string()
                .contains("sfix")
        );
        let missing_sm1 = zip(&[
            ("sp-s2.sp1", &program),
            ("sfix.sfix", &firmware.fix),
            ("000-lo.lo", &firmware.zoom),
        ]);
        assert!(
            Bios::load(&missing_sm1, Mode::Mvs)
                .err()
                .unwrap()
                .to_string()
                .contains("sm1.sm1")
        );
    }
}
