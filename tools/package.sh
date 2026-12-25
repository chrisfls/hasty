#!/bin/sh
# Builds hasty and packs the Linux or macOS release tarball into dist/:
# hasty-v<version>-<os>-<arch>.tar.gz with bin/hasty and share/hasty/ (the
# VAD model, on Linux the transcribe.cpp libraries, and on Macs the Apple
# Intelligence program), to unpack into a prefix such as ~/.local, plus its .sha256.
set -eu
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
case "$(uname -s)" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    *) echo "unsupported system: $(uname -s)" >&2; exit 1 ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) arch=x64 ;;
    arm64 | aarch64) arch=arm64 ;;
    *) arch=$(uname -m) ;;
esac
cargo build --release
name="hasty-v$version-$os-$arch"
stage="dist/$name"
rm -rf "$stage"
mkdir -p "$stage/bin" "$stage/share/hasty"
cp target/release/hasty "$stage/bin/"
cp assets/silero-vad-v6.2-F32.gguf "$stage/share/hasty/"
# Only on Linux.
for lib in target/release/lib*.so*; do
    [ ! -f "$lib" ] || cp "$lib" "$stage/share/hasty/"
done
# Only on Macs with Apple Silicon.
if [ -f target/release/apple-intelligence ]; then cp target/release/apple-intelligence "$stage/share/hasty/"; fi
tar -czf "dist/$name.tar.gz" -C "$stage" bin share
cd dist
if command -v sha256sum >/dev/null; then sha256sum "$name.tar.gz"; else shasum -a 256 "$name.tar.gz"; fi > "$name.tar.gz.sha256"
echo "dist/$name.tar.gz"
