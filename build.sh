#!/usr/bin/env bash
# Cross-compile the Windows recorder from Linux.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

target=x86_64-pc-windows-gnu
for tool in cargo x86_64-w64-mingw32-gcc x86_64-w64-mingw32-windres; do
    if ! command -v "$tool" >/dev/null; then
        echo "Missing $tool. See the Linux build instructions in README.md." >&2
        exit 1
    fi
done

scratch=$(mktemp -d "$PWD/.build-XXXXXXXX")
trap 'rm -rf -- "$scratch"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export CARGO_TARGET_DIR="$scratch" CARGO_BUILD_BUILD_DIR="$scratch"

cargo fmt --all -- --check
cargo clippy --locked --workspace --target "$target" --all-targets -- -D warnings
# The Windows tests need Windows APIs at runtime.
cargo test --locked --workspace --target "$target" --no-run
cargo test --locked --workspace --target "$target" --release --no-run
cargo build --locked --target "$target" --release

mkdir -p dist
mv -fT -- "$scratch/$target/release/dummy-rec.exe" dist/DUMMY-rec.exe
echo "Built dist/DUMMY-rec.exe (Windows x64). Tests compiled only."
