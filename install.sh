#!/bin/sh
# Builds hasty from this checkout and installs it for the current user, on
# Linux and macOS: $PREFIX/bin/hasty and $PREFIX/share/hasty/ (the VAD
# model, on Linux the transcribe.cpp libraries, and on Macs the Apple
# Intelligence program).
# PREFIX defaults to ~/.local. Run it again to update; uninstall with
#   rm -r "$PREFIX/bin/hasty" "$PREFIX/share/hasty"
# Settings, history and models stay in ~/.config/hasty (Linux) or
# ~/Library/Application Support/hasty (macOS).
set -eu
cd "$(dirname "$0")"
PREFIX=${PREFIX:-$HOME/.local}
# rustup puts cargo here; login shells may not have it on PATH.
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"
cargo build --release
running=no
if "$PREFIX/bin/hasty" status --json 2>/dev/null | grep -q '"running":true'; then
    running=yes
    "$PREFIX/bin/hasty" quit || true
    sleep 1
fi
mkdir -p "$PREFIX/bin" "$PREFIX/share/hasty"
# A fresh file, so a running copy keeps its own.
rm -f "$PREFIX/bin/hasty"
cp target/release/hasty "$PREFIX/bin/hasty"
chmod 755 "$PREFIX/bin/hasty"
cp assets/silero-vad-v6.2-F32.gguf "$PREFIX/share/hasty/"
# Only on Linux. Fresh files too.
rm -f "$PREFIX"/share/hasty/lib*.so*
for lib in target/release/lib*.so*; do
    [ ! -f "$lib" ] || cp "$lib" "$PREFIX/share/hasty/"
done
# Only on Macs with Apple Silicon.
if [ -f target/release/apple-intelligence ]; then
    rm -f "$PREFIX/share/hasty/apple-intelligence"
    cp target/release/apple-intelligence "$PREFIX/share/hasty/"
fi
echo "installed $PREFIX/bin/hasty"
case ":$PATH:" in
*":$PREFIX/bin:"*) ;;
*) echo "add $PREFIX/bin to PATH to run 'hasty' from a shell" ;;
esac
if [ "$running" = yes ]; then
    nohup "$PREFIX/bin/hasty" --start-hidden >/dev/null 2>&1 &
    echo "restarted hasty"
fi
