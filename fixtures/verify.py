#!/usr/bin/env python3
"""Check both cartridge formats in the bounded native player."""

from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parent.parent
GENERATED = ROOT / "fixtures" / "generated"
CASES = {
    "aes": {
        "game": "comet-catch",
        "extension": "neo",
        "cart": "ac33ca560a703e23df3a41975f541df6422333366837ab0512c74ec8d5cd6645",
        "bios": "3a9f1349cb5e24744994a924850ca339226c5d87a3bd6026d34d348fee322bcb",
        "short_marker": "b1050004ca47",
        "marker": "b1050007ca47",
        "frame": "90f39a99a52954a17ea38c4e5c086fa0589b43c77b4a1e2ed9e2ba2bf785c2e2",
        "audio": "be1f92f3871060cfefc9ea71751188cd303db5a8203a2d46bc68d637c42e39a7",
        "samples": "14577307",
        "card": "07ffffff",
        "cabinet": "-",
    },
    "mvs": {
        "game": "signal-light",
        "extension": "zip",
        "cart": "f417abf810d6713fb90e3a807ea0a42ecbb8577d3c981fe34c0ed2929a7ebbc9",
        "bios": "2036478724e54e38ce96f85d136a99a93357f078e55dca8c260d1ca82966c746",
        "short_marker": "b1050001beac",
        "marker": "b1050001beac",
        "frame": "0967970e4c3c2fddde45773e911825846626a625a0981b5355790bd48b32536c",
        "audio": "c599d6996541a2ad6900cf0826348e1dfdfdebd7c7db018a265056d9591c0bab",
        "samples": "14679244",
        "card": "ff01ffff",
        "cabinet": "0001ffff",
    },
}


def run(binary, mode, game, extension, frames, replay, outputs=None):
    command = [binary, mode, GENERATED / f"{mode}-bios.zip", GENERATED / f"{game}.{extension}",
               str(frames), replay]
    if outputs:
        command.append(outputs / f"{game}.ppm")
    output = subprocess.check_output(command, text=True)
    return output, dict(word.split("=", 1) for word in output.split())


def verify_sprite_pixels(path):
    header = b"P6\n320 224\n255\n"
    frame = path.read_bytes()
    assert frame.startswith(header)
    pixels = frame[len(header):]
    background = (0, 16, 247)
    expected = {(0, 0): background, (32, 16): (255, 0, 0), (33, 16): background,
                (32, 17): (0, 255, 0), (32, 18): background}
    for (x, y), color in expected.items():
        offset = 3 * (320 * y + x)
        assert tuple(pixels[offset:offset + 3]) == color, (x, y, color)


def main():
    target = ROOT / "target"
    binary = target / "release" / "neogeo-runner"
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", "neogeo-runner",
                    "--target-dir", target], cwd=ROOT, check=True)
    outputs = target / "evidence"
    outputs.mkdir(exist_ok=True)
    for mode, verification in CASES.items():
        game = verification["game"]
        short = ROOT / "fixtures" / f"{game}.replay"
        with_no_input, idle = run(binary, mode, game, "neo", 120, "-")
        assert idle["highest_score"] == "0", with_no_input
        neo, short_result = run(binary, mode, game, "neo", 120, short)
        split, _ = run(binary, mode, game, "zip", 120, short)
        assert neo == split, (neo, split)
        assert short_result["work_prefix"].startswith(verification["short_marker"]), neo
        assert short_result["rgba_sha256"] != idle["rgba_sha256"], neo
        output, actual = run(binary, mode, game, verification["extension"], 18100,
                             GENERATED / f"{game}.replay", outputs)
        assert actual["cartridge"] == verification["cart"], output
        assert actual["bios"] == verification["bios"], output
        assert actual["rgba_sha256"] == verification["frame"], output
        assert actual["audio_sha256"] == verification["audio"], output
        assert actual["stereo_frames"] == verification["samples"], output
        assert actual["work_prefix"].startswith(verification["marker"]), output
        assert actual["highest_score"] == "9" and actual["watchdog_resets"] == "0", output
        assert actual["card_prefix"] == verification["card"] and actual["backup_prefix"] == verification["cabinet"], output
        assert int(actual["peak"]) > 1800, output  # ADPCM effect above the sustained SSG tone.
        print(output, end="")
        diagnostics, actual = run(binary, mode, "diagnostics", "neo", 5, "-", outputs)
        assert actual["work_prefix"] == "b1050000d1a61357abcd000580000000", diagnostics
        verify_sprite_pixels(outputs / "diagnostics.ppm")
        assert actual["peak"] == "8160", diagnostics
        print(diagnostics, end="")



if __name__ == "__main__":
    main()
