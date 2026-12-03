# Issue #3 verification

Source [Issue #3](https://github.com/takahirox/neogeo-rust/issues/3).
These procedures verify the two-game AES and MVS baseline.
For revision-specific CI evidence, match the `verify` run's head SHA to
the revision under review. [PR Checks tab](https://github.com/takahirox/neogeo-rust/pull/4/checks)

Retail BIOS boot and commercial cartridge behavior remain unverified.
[Machine limits](emulator.md#compatibility-limits)

## Local commands and environment

Run the [README setup and verification commands](../README.md#build-and-run)
from a clean checkout. The recorded environment is Darwin arm64, Rust and
Cargo 1.99.0, wasm-bindgen 0.2.130, Node 26.12.1, npm 11.20.0, Python
3.13.13, Playwright 1.65.2, and headless Google Chrome 158.0.8127.89
selected with `CHROMIUM_EXECUTABLE`.
The documented `rust-lld` wrapper enabled both the locked Cargo Wasm build
and the npm production build. The native runner emitted a `rust-objcopy`
warning about `libLLVM.dylib` during debug-info stripping and completed
both gameplay replays and the diagnostics successfully.

| Criterion | Local evidence and remaining work |
| --- | --- |
| AC1 | Run the [README verification commands](../README.md#verify) for formatting, Clippy, native tests, fixture verification and replays, locked Wasm build, npm install/build, Chromium tests, static artifact audit and whitespace checks. Confirm the `verify` result for the current head in the PR checks. |
| AC2 | Independent arithmetic/BCD, stack/order/alignment, Z80 addressing/flags/interrupt/port, vector/bank, watchdog and clock tests. Illegal 68000 encodings including `$1008`, `$4AFC` and `$4E7A` execute a vector 4 handler that sets a marker. The test checks the stacked faulting PC and status. Odd supervisor operand reads and writes stack status bits `$15` and `$05` respectively. `LINK A7,#-4` with SP at `$700` saves `$6FC` at `$6FC` and leaves SP at `$6F8`. Other regressions cover dynamic `BTST` with an immediate byte and destination reads before memory writes by `Scc` and `MOVE SR,<ea>`. Boot and guest audio pass in native and browser replays with an AES ZIP containing program, SFIX and L0 only. MVS requires SM1. Complete CPU conformance and retail firmware coverage remain unverified. |
| AC3 | Native deflated ZIP and browser stored ZIP tests, 2 MiB P half ordering, odd/even C interleaving, multi-chip P, same game in both formats, malformed input, oversize decompression, duplicate/ambiguous entries, incompatible firmware and cancelled picker. The PROGBK1 tests check all four banks and every upper-bit alias with word and odd-byte writes, and verify that even-byte writes have no effect. The [program layout tests](#program-layout-tests) exercise the 5 MiB limit and failed import preservation in both formats. Rapid BIOS/mode changes are also covered in Chromium. Browser privacy checks match requests to the static asset list. Proprietary/encrypted boards remain outside the baseline. |
| AC4 | Independent pixel, VRAM, FIX priority, sprite chaining/flip/shrink, raster, SSG frequency, FM frequency/pan/release, ADPCM predictor and YM timer assertions. In native and browser tests, the guest sets SCB2 to `$007F` and draws a red pixel at (32, 16) and a green pixel at (32, 17) with backdrop immediately to their right and below. Disabling either shrink setting separately made the native pixel assertion fail. The guest also verifies real commands, ROM bank bytes, five level-2 IRQs, palette bytes and a finite right-only ADPCM-B effect against a left-only FM tone. Both games use SSG music and ADPCM-A effects. The source-built Z80 drivers respect the YM2610 write windows. A focused regression checks that writes during the windows leave the address latch and data unchanged across both port pairs. Hardware accuracy limits are documented. |
| AC5 | Two 18,100-frame replays use real boot, title and start input (including MVS coin) and continue to score repeatedly. Chromium runs production Wasm with local file inputs. Native and browser PCM and RGBA hashes match. The foreground pacing measurement is below. |
| AC6 | The [pinned reference comparison](#pinned-build-screenshot-comparison) covers desktop and mobile. Chromium also exercises local imports, keyboard, two simulated standard gamepads, simultaneous touch, fullscreen, scale, Pixel/CRT, mute, speed hold, focus loss and explicit pause. Focused on-screen Start and A handle Enter and Space on press and release and drive a Comet Catch score. F from the focused speed selector applies the selected 3× multiplier and releases it on keyup. The speed button also supports Space and Enter. At 750 × 342 in the regular landscape view, the canvas and toolbar stay clear of the touch buttons. Chromium hit-tests Pause, Reset, the speed selector, Select and Start, and taps Pause. The existing landscape scale and fullscreen checks also pass. Hidden-tab handling is tested with a simulated visibility event. Cross-engine behavior remains unverified. |
| AC7 | Guest-driven card and cabinet writes, reload and export/import, state version/identity/corruption checks, and deterministic continuation. With IndexedDB writes denied, Chromium switches from MVS to AES without an AES BIOS and exports the same pending cabinet bytes with the original BIOS identity. Retrying storage makes those bytes available after reload in MVS. Two-tab tests cover independent state captures that remain loadable after reload, adopting a newer card, rejecting and retaining a stale write, and saving preferences despite the conflict. State loading leaves the current card and cabinet contents in place. |
| AC8 | Original fixture sources and license below. SHA-256 regeneration, tracked-file/static artifact checks, and empty startup request audit. No proprietary files are required. |
| AC9 | The Chromium smoke test serves the production artifact under `/neogeo-rust/`, loads Wasm, imports a local BIOS and cartridge, and plays the guest. The workflow uploads only the validated `web/dist` on a main push. Verify the live Pages deployment after merge. |

## Program layout tests

After the README setup and production build, run the checks for AC2 and AC3.

```sh
python3 fixtures/build.py --verify
python3 fixtures/verify.py
npm --prefix web test -- --grep '5 MiB programs|oversized .* import'
```

The 5 MiB diagnostic boots in each format with the same normalized cartridge
identity. It reads the end of the fixed window, then records `$1111`,
`$2222`, `$3333`, `$4444` and `$1111` after writes `$00` through
`$04`. A word write with selector `$03` also exposes the final word of
the program ROM. The 5.5 MiB fixture adds a partial fifth bank tagged
`$5555` beyond the mapped region. Both formats must report
`P ROM exceeds the 5 MiB program map`.
The browser tests import each oversized fixture during MVS Signal Light
gameplay and confirm that the game keeps running and both save exports
match their pre-import bytes.

## Replay results

The long replay starts from the BIOS reset vectors. Comet Catch moves a
sprite left and right and requires pressing A close to each successive
target. Signal Light requires a coin and Start in MVS, then a new A press
during the lit phase of a repeating target. The replay includes presses
outside the lit phase. Both games advance through a score of nine and wrap
to zero. The replays continue taking input for approximately five minutes
of emulated gameplay after starting.

| Guest | Import used for long replay | Mode | Wall time in emulated clocks | Max → final score | Stereo samples per channel |
| --- | --- | --- | --- | --- | --- |
| Comet Catch | `.neo` | AES | 303.69 s | 9 → 7 | 14,577,307 |
| Signal Light | Split ZIP | MVS | 305.82 s | 9 → 1 | 14,679,244 |

Native and Chromium both produced the following hashes. The raw fixture
hashes are in [SHA256SUMS](../fixtures/SHA256SUMS).

| Guest | Final RGBA SHA-256 | Whole-replay stereo PCM SHA-256 |
| --- | --- | --- |
| Comet Catch | `90f39a99a52954a17ea38c4e5c086fa0589b43c77b4a1e2ed9e2ba2bf785c2e2` | `8806b0263b8c69e4afc6dee2601dec750bd8a5bc80ebb4466853dc6030e92ffe` |
| Signal Light | `0967970e4c3c2fddde45773e911825846626a625a0981b5355790bd48b32536c` | `c943c92a04d56cb4483c4bf01780423e42213c8516fb51b0b0724cd011d46098` |

The [native replay script](../fixtures/verify.py) checks boot markers,
normalized cartridge and firmware identities, input-dependent video changes,
score, audio, reset count and persistent devices. It writes a final PPM
per game under `target/evidence`. The short replays cover both input
formats for each cartridge and compare against the title screens with no
input. The browser tests also save desktop, mobile, picker, help and
fullscreen PNGs under that directory.

With the YM2610 write windows enforced, the diagnostic built from the
reviewed revision produced silent PCM over its first five AES frames.
The paced driver produces the expected left-only FM tone and a right-only
ADPCM-B effect that ends within the first frame.

In a foreground AES pacing run after initialization, the production browser
player averaged 59.60 frames/s over 60.001 s, with 60.001 s of PCM submitted
to Web Audio, no measured queue restarts, and a peak scheduled lead of
69 ms. Native AES expects about 59.60 frames/s. These measurements describe
the software queue and Chrome's scheduling behavior on this machine.

## Product references

The NES player was the ROM-free product reference and SNES the visual
and workflow reference. The sources and issue criteria were inspected at
[NES source 6b515f2](https://github.com/takahirox/nes-rust-neo/tree/6b515f2e92307b906ac30c0709c5f64d264f092e),
[NES Issue #3](https://github.com/takahirox/nes-rust-neo/issues/3),
[SNES source ce47213](https://github.com/takahirox/snes-rust/tree/ce472139d110c1880fe2e50866b290bb3f138069)
and [SNES Issue #3](https://github.com/takahirox/snes-rust/issues/3).
Desktop, phone portrait and phone landscape screenshots and Help were
also inspected on both published sites. The screenshot comparison below
uses local builds from the pinned revisions. [NES player](https://takahirox.github.io/nes-rust-neo/),
[SNES player](https://takahirox.github.io/snes-rust/).

### Pinned build screenshot comparison

Built each player's static artifact with its `npm --prefix web ci` and
`npm --prefix web run build` commands. For the loaded views, imported Orbit
Salvage from the NES reference's `node tests/roms/build.mjs` build, the SNES
reference's original diagnostic from `python3 tools/make-fixture.py .cache/smoke.sfc`,
and Comet Catch with the AES BIOS from this repository's fixture builder.
Headless Chrome captured 45 screenshots in isolated contexts, one per
player, layout and view. The viewports were 1280 × 720 on desktop, iPhone 13
emulation at 390 × 664 in portrait and 750 × 342 in landscape. The
screenshots and three comparison sheets were generated under
`target/evidence/reference-ui/`.

| View | Comparison |
| --- | --- |
| Empty | The light shell, dark display and right-side desktop file rail match the reference layout. Neo Geo adds mode and BIOS controls to that rail. On portrait phones those controls follow the touch controls and toolbar, while the references put their file controls above the touch controls. In landscape Neo Geo retains a right-side file rail and the references place file actions below the display. |
| Loaded | Each player displays guest-rendered video and the loaded file name. Neo Geo retains CRT and 3× defaults, uses a 320 × 224 canvas and CSS scanlines, and groups save-state actions in one dialog. The mobile controller uses a 2 × 2 A/B/C/D arrangement and shows Coin in MVS mode. |
| Picker | All three offer a local file action. The NES and SNES pickers are popovers that show FDS BIOS and bundled demo options respectively. Neo Geo uses a centered modal with a dimmed backdrop, a Close button and a separate system BIOS picker in the file rail. |
| Help | Each player opens a keyboard guide from the header. The Neo Geo guide adds second-player and arcade mappings and local BIOS and save guidance. It opens at the header edge, including on landscape phones where the references center the guide. |
| Fullscreen | All three isolate the display and playback controls on a dark background and put touch controls beside the video in landscape. Neo Geo keeps the full toolbar visible, including volume, scale and display. The loaded Chromium regression at 750 × 342 verifies that the full canvas fits within the display and that every touch button and the toolbar stay clear of the canvas. |

The base player styling is adapted under the SNES project's MIT license.
[Style notice](../web/src/SNES-STYLE-LICENSE.txt)

## Fixture provenance

The [fixture builder](../fixtures/build.py) and its inputs in this
repository are original and available under the [fixture MIT license](../fixtures/LICENSE).
This includes the 68000 and Z80 guest programs, reset firmware, blank SFIX
and generated zoom table, bitmap alphabet, sprite patterns, musical notes,
and synthesized ADPCM data. The fixture build requires Python's standard
library and does not contact third parties. The source revision is the
implementation commit containing the builder and manifest. ZIPs store
uncompressed members and fixed metadata for reproducible hashing.

The independent candidates investigated were
[ngdevkit 6962480](https://github.com/dciabrin/ngdevkit/tree/6962480b4aaab53c85235a383ff6ab8d59330bc1)
and its LGPL-3.0 `nullbios` source and asset-generation rules,
[ngdevkit-examples 0c64698](https://github.com/dciabrin/ngdevkit-examples/tree/0c64698fe5e5b5a9ae120abec53d8536d0983cbb)
with GPL-3.0 top-level terms and distinct graphics/sample notices, and
[neopenbios 2b28ff0](https://github.com/neogeodev/neopenbios/tree/2b28ff0f4adf296757467f179d70d0e64a847f29)
with an ISC license and a documented list of incomplete system features.
The mixed asset provenance of the examples and the firmware compatibility
and toolchain questions led to choosing original, source-built fixtures.
The runtime depends on no external emulator implementation. The fixtures
are generated under the ignored `fixtures/generated` directory, outside
the static build.

Publication checks follow merge on `main`. Verify the Pages run for the
published revision, empty startup under the repository path, local firmware
and playable guest import, and the absence of game, BIOS and personal data
requests. Record evidence at the published revision.
