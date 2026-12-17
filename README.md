# lesto

Push-to-talk local dictation for Windows. A clone of [Handy](https://github.com/cjpais/Handy)
with no webview and no settings window: a tray icon, a GDI recording pill and a TOML file.

Idle: ~14 MB working set, ~2 MB private (Handy with WebView2: ~250 MB).
The model (~500 MB) loads when you start talking and leaves memory after 5 idle minutes.

## Use

- `Ctrl+Space`: tap to start and tap again to stop, or hold to talk.
- `Ctrl+Shift+Space`: the same, then runs the post-process tool picked in the tray menu.
- `Escape` while recording: cancel.
- Tray menu: copy last transcript, pick the post-process tool, unload the model,
  start with Windows, edit settings (`%APPDATA%\lesto\config.toml`, reloaded on save), open the log.

## Post-processing

Any program that reads a prompt on stdin and prints text works. Presets: `claude -p`,
`codex exec`, `gemini`, and pwsh 7 / PowerShell 5 / bash scripts. They run with
`CREATE_NO_WINDOW`, so no console window opens. The transcript is also in `LESTO_TRANSCRIPT`.

## Build

The speech engine is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp)
(transcribe-cpp 0.6.0, the version Handy 0.10.3 ships). `vendor/transcribe` holds its
prebuilt DLLs, copied from a Handy install, and an import library made from
`transcribe.dll`'s exports, so `cargo build` needs no cmake or Vulkan SDK.
`.cargo/config.toml` points `TRANSCRIBE_DIR` there.

```
cargo build --release
lesto devices                 # list compute devices
lesto transcribe a.wav --post # test the engine and post-processing from a shell
```

Ship `lesto.exe` with the DLLs from `vendor/transcribe/bin` and `assets/silero-vad-v6.2-F32.gguf`.
