# hasty

Push-to-talk local dictation. A clone of [Handy](https://github.com/cjpais/Handy)
with no webview: a tray icon, a recording pill, a settings panel in egui that runs
as its own process only while open, a `hasty` command line, and a TOML file.

> **Tested most on Windows 11.**
> - **Linux, X11** (Devuan, LXQt): the tray, settings panel, recording pill, hotkeys,
>   pasting, typing and the command line have run. Wayland has not been tried.
> - **macOS** (Apple Silicon): builds; the command line, transcription and Reliable
>   Paste have run, and the pill shows. The tray, panel and hotkeys have not been tried by hand yet.

Idle: ~14 MB working set, ~2 MB private (Handy with WebView2: ~250 MB).
The settings panel adds ~110 MB while open and nothing once closed.
The model (~500 MB) loads when you start talking, in a process of its own, and leaves memory after 5 idle minutes.
A crash, a hang or an error in a graphics driver ends that process, not your dictation: hasty transcribes it again, on the CPU if need be.

See [PARITY.md](PARITY.md) for every Handy setting, and what works differently.

## Install

### Windows

In Windows PowerShell 5.1 or PowerShell 7:

```powershell
irm https://raw.githubusercontent.com/chrisfls/hasty/master/install.ps1 | iex
```

It installs the newest release into `%LOCALAPPDATA%\Programs\hasty` for the current
user (no administrator rights), adds it to PATH and the Start menu, and starts hasty.
To update, click "Update available" in the settings panel, run `hasty update --install`,
or run it again.

`install.ps1 -Version v0.1.0 -Dir <folder> -Zip <file> -NoPath -NoShortcut -NoStart`
covers the other cases. `uninstall.ps1` removes everything but your settings,
history and models in `%APPDATA%\hasty`; `-Purge` deletes those too.

### Linux and macOS

Each release has a `linux-x64` and a `macos-arm64` tarball holding `bin/hasty` and
`share/hasty/` (the VAD model and, on Linux, the libraries of the speech engine). Unpack it into `~/.local`, or any prefix:

```sh
v=v0.2.0 os=linux-x64     # or macos-arm64
curl -fL https://github.com/chrisfls/hasty/releases/download/$v/hasty-$v-$os.tar.gz | tar -xz -C ~/.local
```

The Linux build needs glibc 2.39 or newer (Debian 13, Ubuntu 24.04, Fedora 40), with
`libasound2`; `libvulkan1` lets it use the graphics card. It picks the code for your processor when it
starts, down to ones without AVX2. The macOS build needs macOS 11 on Apple Silicon; the
first recording asks for the microphone, and pasting needs Accessibility access.

To build from a checkout instead, install the build tools (see [Build](#build)), then:

```sh
./install.sh              # builds and installs into ~/.local
PREFIX=/opt/hasty ./install.sh
```

It puts `hasty` in `$PREFIX/bin` and what comes with it in `$PREFIX/share/hasty`, and
restarts hasty if it was running. Run `hasty` to start it; the tray menu can start it
with the system. To uninstall, delete those two paths.

### Coming from Handy

`hasty import-handy`, or Import from Handy on the Experimental page (turn on Experimental
Features under Advanced), brings its settings, shortcuts, custom words, prompts, API keys and
history over. It only reads Handy's files, and leaves your old hasty settings in `config.toml.bak`.
A portable Handy keeps them in `Data`: `hasty import-handy <folder>\Data`. Models that Handy
downloaded are used where they are. Then quit Handy, since both take the same shortcuts.

## Use

- `Ctrl+Space`: tap to start and tap again to stop, or hold to talk.
- `Ctrl+Shift+Space`: the same, then post-processes the text (when enabled).
- A shortcut of your choice: the same, but pastes what you said in English, translated on
  your machine. It can use a model of its own, such as Canary for translation beside Whisper
  for dictation. Turn on Experimental Features under Advanced, then set it under Experimental.
- `Escape` while recording: cancel. Afterwards the key belongs to the app in front again; the
  pill's button, the tray menu and `hasty --cancel` still stop a transcription.
- When a dictation goes wrong, the tray icon and the bottom of the panel say so until the next
  one that works, or until you close the notice.
- Tray menu or `hasty settings`: the settings panel, in Handy's 29 languages, light or dark.
- `Ctrl+Shift+D` in the settings panel (`Cmd+Shift+D` on macOS) shows the Debug page, as in Handy.
- Settings live in `config.toml`, reloaded on save: `%APPDATA%\hasty` on Windows,
  `~/.config/hasty` on Linux, `~/Library/Application Support/hasty` on macOS.
  `hasty config path` prints it.

## Command line and agent skill

`hasty help` lists every command: `hasty config set <key> <value>`, `hasty models`,
`hasty provider`, `hasty prompt`, `hasty history`, `hasty transcribe <file>`,
`hasty diagnose`, and Handy's flags (`--toggle-transcription`, `-f`, ...).
`hasty skill install` installs a Claude Code skill so an agent can set hasty up from
the terminal.

## Post-processing

Any program that reads a prompt on stdin and prints text works. Presets: `claude -p`,
`codex exec`, `gemini`, and pwsh 7 / PowerShell 5 / bash scripts. On Windows they run
with `CREATE_NO_WINDOW`, so no console window opens. The transcript is also in `HASTY_TRANSCRIPT`.

## Build

The speech engine is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp)
(transcribe-cpp 0.6.0, the version Handy 0.10.3 ships).

**Windows:** `vendor/transcribe` holds its prebuilt DLLs, copied from a Handy install, and an import library made from
`transcribe.dll`'s exports, so `cargo build` needs no cmake or Vulkan SDK.
`.cargo/config.toml` points `TRANSCRIBE_DIR` there.

**Linux:** Rust, cmake and a C++ compiler build transcribe.cpp from source, with
Vulkan. On Debian and Ubuntu:

```sh
sudo apt install cmake g++ libasound2-dev libvulkan-dev glslc spirv-headers libx11-dev
```

On X11 hasty sends the keys itself (XTest). On Wayland, pasting and typing need one of
`wtype`, `kwtype` (KDE), `dotool` or `ydotool`, plus `wl-clipboard` on GNOME. The tray needs a StatusNotifierItem host, which KDE,
LXQt, Xfce and most panels have; GNOME needs the AppIndicator extension.

**macOS:** Rust, cmake and the Xcode command line tools; it builds with Metal. With the macOS 26 SDK
it also builds `apple-intelligence`, the program behind the Apple Intelligence provider.

```
cargo build --release
hasty devices                 # list compute devices
hasty transcribe a.wav --post # test the engine and post-processing from a shell
```

`.\tools\package.ps1` builds and packs `dist\hasty-v<version>-windows-x64.zip`: `hasty.exe`,
the DLLs from `vendor/transcribe/bin`, `assets/silero-vad-v6.2-F32.gguf` and the install
scripts, plus the `.sha256` file that `install.ps1` checks.

`tools/package.sh` does the same on Linux and macOS: `dist/hasty-v<version>-<os>-<arch>.tar.gz`
with `bin/hasty` and `share/hasty/`, and its `.sha256` file.

## Third-party parts

The panel's text is set in [Inter](https://rsms.me/inter/) (SIL Open Font License, in
`assets/fonts/Inter-LICENSE.txt`) and its icons are [Lucide](https://lucide.dev)'s (ISC, in
`src/settings/icons.rs`), the set Handy uses.
