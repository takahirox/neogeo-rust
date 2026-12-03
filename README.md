# neogeo-rust

A browser-based Neo Geo cartridge emulator written in Rust and WebAssembly. The
current checkpoint plays the original Comet Catch and Signal Light verification
games in AES and single-slot MVS mode. Production starts with an empty player.
Supply a local cartridge and the matching local BIOS ZIP to play.

## Build and run

Install Rust with rustup, Node.js with npm, and Python 3.13. Run the commands
from the repository root in the same shell.

```sh
rustup toolchain install 1.99.0 --profile minimal --component rustfmt,clippy --target wasm32-unknown-unknown
rustup override set 1.99.0
export PATH="$(dirname "$(rustup which rustc)"):$HOME/.cargo/bin:$PATH"
cargo install wasm-bindgen-cli --version 0.2.130 --locked
```

On arm64 macOS, Rust 1.99.0's bundled Wasm linker needs the toolchain library
directory to load `libLLVM.dylib`. Set up this wrapper in the same shell before
running either the Cargo Wasm build or the npm build.

```sh
if [ "$(uname -s)-$(uname -m)" = Darwin-arm64 ]; then
  neogeo_linker_dir=$(mktemp -d "${TMPDIR:-/tmp}/neogeo-wasm-linker.XXXXXX")
  cat > "$neogeo_linker_dir/rust-lld" <<'EOF'
#!/bin/sh
set -eu
sysroot=$(rustc --print sysroot)
export DYLD_LIBRARY_PATH="$sysroot/lib"
exec "$sysroot/lib/rustlib/aarch64-apple-darwin/bin/rust-lld" "$@"
EOF
  chmod +x "$neogeo_linker_dir/rust-lld"
  export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER="$neogeo_linker_dir/rust-lld"
fi
```

```sh
npm --prefix web ci
npm --prefix web run build
npm --prefix web run serve
```

Open [the local player](http://127.0.0.1:8080/neogeo-rust/). Choose AES or MVS,
open the BIOS ZIP, then use **Open game** to select a `.neo` or split ZIP.
Play starts after successful import. Click the player or use a control to
activate audio. See [supported inputs and controls](docs/emulator.md) for file
layouts and compatibility.

For a reproducible local game, run `python3 fixtures/build.py --verify`.
Open `fixtures/generated/aes-bios.zip` and `comet-catch.neo`, then press
Enter. Move with the arrows and tap Z within reach of the target. For the
arcade path, open `mvs-bios.zip` and `signal-light.zip`, then press 1 and
Enter. Tap Z while the beacon shines. The build keeps fixture binaries outside
the production artifact.

## Verify

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 fixtures/build.py --verify
python3 fixtures/verify.py
cargo build --locked -p neogeo-wasm --target wasm32-unknown-unknown --release
npm --prefix web ci
(cd web && npx playwright install chromium)
npm --prefix web run build
npm --prefix web run audit
npm --prefix web test
git diff --check
```

On Linux, install Chromium system dependencies with
`(cd web && npx playwright install --with-deps chromium)`. Set
`CHROMIUM_EXECUTABLE` to an installed Chromium executable to use it in place
of Playwright's download. Run the pacing test on a foreground-capable machine
without other CPU-intensive work.

GitHub Pages should use **GitHub Actions** as its source. The workflow validates
PRs and main builds. A successful main push uploads only `web/dist` to the
Pages deployment job.

- [Architecture, ROM formats, controls, persistence and limits](docs/emulator.md)
- [Verification evidence for Issue #3](docs/verification.md)
- [Development flow](docs/development-flow.md)
- [Review guidelines](docs/review-guidelines.md)
