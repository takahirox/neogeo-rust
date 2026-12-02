use neogeo_core::rom::{Bios, Cartridge, MAX_BIOS_FILE, MAX_CARTRIDGE_FILE, Mode};
use neogeo_core::{HEIGHT, Input, Machine, WIDTH};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::Path;

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !(4..=6).contains(&args.len()) {
        return Err(
            "usage: neogeo-runner MODE BIOS.zip GAME.neo|GAME.zip FRAMES [REPLAY|-] [FRAME.ppm]"
                .into(),
        );
    }
    let mode = Mode::parse(&args[0])?;
    let bios = Bios::load(&read(&args[1], MAX_BIOS_FILE)?, mode)?;
    let game = Cartridge::load(&read(&args[2], MAX_CARTRIDGE_FILE)?)?;
    let frames: u64 = args[3].parse()?;
    if !(1..=20000).contains(&frames) {
        return Err("FRAMES must be between 1 and 20000".into());
    }
    let mut replay = if let Some(path) = args.get(4).filter(|&path| path != "-") {
        parse_replay(&String::from_utf8(read(path, 65536)?)?, frames)?
    } else {
        Vec::new()
    }
    .into_iter()
    .peekable();
    let mut machine = Machine::new(game, bios)?;
    let mut input = Input::default();
    let mut audio = Sha256::new();
    let mut samples = 0;
    let mut audible = 0;
    let mut peak: u16 = 0;
    let mut highest_score = 0;
    let mut audio_bytes = Vec::with_capacity(4096);
    for frame in 0..frames {
        if replay
            .peek()
            .is_some_and(|transition| transition.0 == frame)
        {
            input = replay.next().unwrap().1;
        }
        machine.run_frame(input).map_err(|error| {
            format!(
                "frame {frame}, 68000 pc ${:06x}, Z80 pc ${:04x}: {error}",
                machine.pc(),
                machine.sound_pc()
            )
        })?;
        highest_score = highest_score.max(u16::from_be_bytes(machine.work_ram()[2..4].try_into()?));
        audio_bytes.clear();
        for &sample in machine.audio() {
            samples += 1;
            audible += u64::from(sample != 0);
            peak = peak.max(sample.unsigned_abs());
            audio_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        audio.update(&audio_bytes);
    }

    let mut frame_bytes = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for pixel in machine.framebuffer() {
        frame_bytes.extend_from_slice(&pixel.to_le_bytes());
    }
    if let Some(path) = args.get(5) {
        let mut file = BufWriter::new(File::create(path)?);
        writeln!(file, "P6\n{WIDTH} {HEIGHT}\n255")?;
        for pixel in frame_bytes.as_chunks::<4>().0 {
            file.write_all(&pixel[..3])?;
        }
        file.flush()?;
    }
    println!(
        "mode={} frames={} clocks={} frequency={}",
        args[0],
        frames,
        frames * u64::from(neogeo_core::MASTER_PER_FRAME),
        machine.master_hz()
    );
    println!(
        "cartridge={} bios={}",
        hex(&machine.cartridge_identity()),
        hex(&machine.bios_identity())
    );
    println!(
        "pc={:06x} sound_pc={:04x} watchdog_resets={}",
        machine.pc(),
        machine.sound_pc(),
        machine.watchdog_resets()
    );
    println!(
        "work_prefix={} highest_score={} card_prefix={} backup_prefix={}",
        hex(&machine.work_ram()[..16]),
        highest_score,
        hex(&machine.card()[..4]),
        machine
            .backup()
            .map_or_else(|| "-".into(), |data| hex(&data[..4]))
    );
    println!(
        "rgba_sha256={} audio_sha256={} stereo_frames={} nonzero_samples={} peak={}",
        hex(&Sha256::digest(&frame_bytes)),
        hex(&audio.finalize()),
        samples / 2,
        audible,
        peak
    );
    Ok(())
}

fn read(path: impl AsRef<Path>, limit: usize) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("input exceeds the size limit".into());
    }
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_replay(file: &str, frames: u64) -> Result<Vec<(u64, Input)>, Box<dyn Error>> {
    let mut events = Vec::new();
    for (line, row) in file.lines().enumerate() {
        let mut fields = row.split('#').next().unwrap().split_whitespace();
        let Some(frame) = fields.next() else { continue };
        let frame = frame.parse::<u64>()?;
        let mut bytes = [0; 4];
        for slot in &mut bytes {
            let data = fields.next().ok_or("missing replay input bits")?;
            *slot = u8::from_str_radix(data, 16)?;
        }
        if fields.next().is_some()
            || frame >= frames
            || events
                .last()
                .is_some_and(|previous: &(u64, Input)| previous.0 >= frame)
        {
            return Err(format!("invalid replay at line {}", line + 1).into());
        }
        events.push((
            frame,
            Input {
                players: [bytes[0], bytes[1]],
                starts: bytes[2],
                cabinet: bytes[3],
            },
        ));
    }
    Ok(events)
}
