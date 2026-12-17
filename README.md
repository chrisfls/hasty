# hasty

Push-to-talk local dictation. A clone of [Handy](https://github.com/cjpais/Handy)
with no webview: a tray icon, a recording pill, a settings panel in egui that runs
as its own process only while open, a `hasty` command line, and a TOML file.

> **Tested on Windows 11 only, for now.** Linux and macOS have not been built or
> tested yet. Expect them to break.

Idle: ~14 MB working set, ~2 MB private (Handy with WebView2: ~250 MB).
The settings panel adds ~110 MB while open and nothing once closed.
The model (~500 MB) loads when you start talking and leaves memory after 5 idle minutes.

See [PARITY.md](PARITY.md) for every Handy setting and where hasty stands.

## Use

- `Ctrl+Space`: tap to start and tap again to stop, or hold to talk.
- `Ctrl+Shift+Space`: the same, then post-processes the text (when enabled).
- `Escape` while recording: cancel.
- Tray menu or `hasty settings`: the settings panel, in Handy's 29 languages, light or dark.
- Settings live in `%APPDATA%\hasty\config.toml`, reloaded on save.

## Command line and agent skill

`hasty help` lists every command: `hasty config set <key> <value>`, `hasty models`,
`hasty provider`, `hasty prompt`, `hasty history`, `hasty transcribe <file>`,
`hasty diagnose`, and Handy's flags (`--toggle-transcription`, `-f`, ...).
`hasty skill install` installs a Claude Code skill so an agent can set hasty up from
the terminal.

## Post-processing

Any program that reads a prompt on stdin and prints text works. Presets: `claude -p`,
`codex exec`, `gemini`, and pwsh 7 / PowerShell 5 / bash scripts. They run with
`CREATE_NO_WINDOW`, so no console window opens. The transcript is also in `HASTY_TRANSCRIPT`.

## Build

The speech engine is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp)
(transcribe-cpp 0.6.0, the version Handy 0.10.3 ships). `vendor/transcribe` holds its
prebuilt DLLs, copied from a Handy install, and an import library made from
`transcribe.dll`'s exports, so `cargo build` needs no cmake or Vulkan SDK.
`.cargo/config.toml` points `TRANSCRIBE_DIR` there.

```
cargo build --release
hasty devices                 # list compute devices
hasty transcribe a.wav --post # test the engine and post-processing from a shell
```

Ship `hasty.exe` with the DLLs from `vendor/transcribe/bin` and `assets/silero-vad-v6.2-F32.gguf`.
