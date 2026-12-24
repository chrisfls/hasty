---
name: hasty
description: Set up and drive hasty, the tray dictation app (a small Rust clone of Handy), from the terminal. Use when the user wants to change hasty's hotkeys, microphone, speech model, language, paste method, post-processing provider or prompt, read or retry their transcript history, transcribe an audio file, or find out why dictation misbehaves.
---

# hasty

hasty records while a hotkey is held (or between two taps), transcribes on the
device with transcribe-cpp, and pastes the text where the cursor is. Every
setting lives in one TOML file, which the running app reloads within a second
of a save. The `hasty` command reads and writes that file, so nothing needs a
restart.

Run `hasty help` for the full command list. Errors go to stderr with exit 1.

## Look before changing anything

```sh
hasty status            # version, running or not, model, language, mic, hotkeys
hasty config list       # every key with its value; * marks changes from the default
hasty config list audio # only keys that start with "audio"
hasty config get engine.model
hasty config choices output.paste_method   # the values a key accepts
```

Add `--json` to `status`, `config list`, `config get`, `models`, `history`,
`devices`, `mics`, `speakers`, `provider list` and `prompt list` when you parse
the output.

## Change a setting

```sh
hasty config set hotkeys.transcribe "ctrl+alt+space"
hasty config set hotkeys.mode toggle                 # hold | toggle | hold_or_toggle
hasty config set transcription.language pt           # or auto
hasty config set transcription.spoken_languages '["pt", "en"]'
hasty config set output.paste_method ctrl_shift_v    # for terminals
hasty config set app.language pt                     # panel language: auto, en, pt, es, ar, ja...
hasty config set app.theme light                     # system | light | dark
hasty config reset output.paste_method               # back to the default
```

Values are TOML: strings may go bare, lists and booleans as TOML (`true`,
`["a", "b"]`). `config set` refuses a value of the wrong type or outside the
key's choices, and says why. `hasty config reset --yes` resets everything and
keeps the old file as `config.toml.bak`.

Keys worth knowing:

| Key | What it does |
|---|---|
| `hotkeys.transcribe`, `hotkeys.transcribe_post_process`, `hotkeys.cancel` | Shortcuts such as `ctrl+space`, `win+h`, `f9`; with the `hook` implementation also `ctrl_right`, `ctrl+win`, `alt_right+space`, `fn` (Mac), `mousex1` |
| `hotkeys.transcribe_translate`, `engine.translate_model` | A shortcut that pastes English whatever you speak, and its model (empty: the dictation model). Set the model with `hasty models use <id> --translate` |
| `hotkeys.implementation` | `hook`, `register_hotkey` (the system's hotkeys, plain shortcuts only), `none` (drive it with `hasty --toggle-transcription`) |
| `audio.microphone` | Part of a name from `hasty mics`; empty is the system default |
| `audio.output_device` | Where the start and stop sounds play (`hasty speakers`) |
| `engine.accelerator`, `engine.gpu_device` | `auto`, `gpu` or `cpu`; part of a name from `hasty devices` |
| `engine.unload_after` | `never`, `immediately`, `2m` ... `1h` |
| `transcription.custom_words` | Names and jargon the model should spell right |
| `transcription.translate_to_english` | Models that translate write English, whatever you speak; `hasty models info <id>` says whether one does |
| `history.keep_recordings` | `preserve_limit` (with the entries), `forever`, `3d`, `2w`, `3m`, or `never` to save none |
| `output.paste_method` | `ctrl_v`, `ctrl_shift_v`, `shift_insert`, `direct`, `none`, `external_script` |
| `output.auto_submit`, `output.auto_submit_key` | Press a key after pasting: `enter`, `ctrl_enter`, `shift_enter`, `super_enter` |
| `output.reliable_paste` | Restore the clipboard once the app has read it, not after a fixed delay |
| `audio.channel` | `0` mixes all channels; `n` keeps only channel n of an interface |
| `transcription.vad_backend` | `silero` or `earshot` |
| `transcription.spoken_languages`, `transcription.language_detection` | Limit auto-detect to your languages |
| `transcription.chinese_script` | `as_transcribed`, `simplified`, `traditional_tw`, `traditional_hk` |
| `feedback.overlay_style` | `live` shows the words while you speak (streaming models) |
| `app.show_tray_icon`, `app.language`, `app.theme` | Tray icon, UI language (29, Arabic and Hebrew right to left), panel theme |
| `app.update_checks`, `app.show_whats_new`, `app.experimental` | Daily update check, release notes after an update, experimental settings |

## Models

```sh
hasty models                    # curated and downloaded models; * = selected, ✓ = on disk
hasty models --all              # the whole catalog
hasty models recommend pt en    # Handy's picks for these languages
hasty models info <id>          # size, languages, speed, quality grade per language
hasty models download <id>      # also fetches the language detector when needed
hasty models use <id>
hasty models delete <id>
hasty models update             # fetch Handy's newest catalog (the embedded one is the fallback)
```

Models Handy already downloaded (in the Hugging Face cache) count as on disk;
hasty uses them in place.

## Post-processing

The post-process hotkey sends the transcript through a prompt to a provider:
a command that reads the prompt on stdin (`claude -p`, `codex exec -`,
`gemini`, any script), an OpenAI-compatible or Anthropic API, or, on Macs
with Apple Silicon, Apple Intelligence (`--kind apple`, no key or model).

```sh
hasty provider list
hasty provider use claude                  # also turns post-processing on
hasty provider add ollama --kind openai --base-url http://localhost:11434/v1 --model-id llama3.2
hasty provider add openai2 --kind openai --base-url https://api.openai.com/v1 \
      --model-id gpt-4o-mini --api-key '%OPENAI_API_KEY%' --structured
hasty provider add mine -- python C:/tools/clean.py     # a command: put it after --
hasty provider models ollama               # the model ids the API offers
hasty provider set ollama model qwen2.5
hasty provider test "um so this is uh a test"
hasty provider off
hasty prompt list
hasty prompt add terse "Rewrite tersely: \${output}"
hasty prompt set terse - < prompt.txt      # - reads the text from stdin
hasty prompt use terse
```

`${output}` in a prompt becomes the transcript. A prompt without it works only
with `structured_output`, Apple Intelligence or a command that reads `HASTY_TRANSCRIPT`; anything
else never sees the transcript. Write API keys as `%ENV_VAR%` so the key stays out of the
file.

## History, files, logs

```sh
hasty history -n 5              # newest first, numbered from 1
hasty history copy 2
hasty history retry 1           # transcribe the saved recording again, also one that failed
hasty history clear --yes       # everything but the starred entries
hasty transcribe meeting.m4a    # prints only the text; wav mp3 flac ogg opus m4a caf, or the sound of mp4 mov webm mkv; --translate, --post, --json
hasty -f clip.wav --repeat 3    # Handy's benchmark line: load time, best time, real-time factor
hasty log -n 80                 # the app log; -f follows it
```

## Control the running app

```sh
hasty --toggle-transcription   # start or finish a take; starts hasty if it is not running
hasty --toggle-post-process
hasty --toggle-translate
hasty --cancel
hasty start | quit
hasty settings models          # open the settings panel on a page
```

Pages: `general`, `models`, `advanced`, `post`, `history`, `debug`, `about`,
`experimental` (hasty's own features, such as the translate shortcut) and
`welcome` (the first-run screen).

## When dictation misbehaves

1. `hasty status`: is it running, is the model downloaded?
2. `hasty log -n 100`: the last takes, with timings and errors.
   `hasty config set app.log_level debug` adds every shortcut event.
3. Nothing pasted in one app: try `output.paste_method` = `ctrl_shift_v` or
   `direct`. Apps running as administrator refuse pastes from a normal app.
4. Wrong language: set `transcription.language`, or list
   `transcription.spoken_languages` and keep `language = "auto"`.
5. The hotkey does nothing: `hasty diagnose` listens for a few seconds while
   you press keys, and says whether key events reach hasty (an elevated
   window, security software, a remote session or, on macOS, Secure Input can
   hide them). On Linux it needs access to `/dev/input`.
6. Slow: `hasty devices`, then set `engine.gpu_device`; `hasty -f some.wav`
   shows the real-time factor.

## Install this skill

`hasty skill install` copies this file to `~/.claude/skills/hasty/SKILL.md`;
`--dir` picks another folder.
