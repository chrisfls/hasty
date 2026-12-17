# Settings parity with Handy

Every setting in Handy 0.10.3 (`src-tauri/src/settings.rs` and `src/components/settings/`), and where hasty stands.
Each row names the hasty key in `config.toml`, so the panel and the text file stay in sync.

✅ done · 🟡 partial · ❌ missing · ➖ does not apply to hasty

## General

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Shortcuts (transcribe, post-process, cancel) | `hotkeys.*` | ✅ | |
| Shortcut activation (hold / toggle / both) | `hotkeys.mode` | ✅ | |
| Hold threshold | `hotkeys.hold_threshold_ms` | ✅ | |
| Spoken language | `transcription.language` | ✅ | hasty lists 16 languages; Handy lists every Whisper language |
| Translate to English | `transcription.translate_to_english` | ✅ | |
| Preferred languages | — | ❌ | Handy uses them to recommend models and to limit auto-detect |
| Limit auto-detect to my languages | — | ❌ | Needs a language-detector model |
| Language detection window | — | ❌ | Goes with the row above |
| Chinese script (simplified / traditional) | — | ❌ | Text conversion after transcribing |
| Start with the system | registry Run key | ✅ | Windows only for now |
| Start hidden | — | ➖ | hasty has no main window; it always starts in the tray |
| Show tray icon | `app.show_tray_icon` | ✅ | |
| App language (UI translation) | — | ❌ | The panel is English only |
| Theme (system / light / dark) | `app.theme` | ✅ | |
| Update checks, what's new | — | ➖ | No updater yet |

## Sound and microphone

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Microphone | `audio.microphone` | ✅ | |
| Mic channel | — | ❌ | Picks one channel of a multi-channel interface |
| Clamshell microphone | — | ➖ | macOS laptops only |
| Always-on microphone | `audio.always_on` | ✅ | |
| Keep mic open between takes (30 s) | `audio.keep_open` | ✅ | |
| AirPods mode | — | ➖ | macOS only |
| Mute while recording | `audio.mute_while_recording` | ✅ | Windows only for now |
| Extra recording buffer | `audio.extra_buffer_ms` | ✅ | |
| Audio feedback, volume | `feedback.sounds`, `feedback.volume` | ✅ | |
| Sound theme (marimba / pop / custom) | `feedback.sound_theme`, `custom_*` | ✅ | |
| Output device for the cues | — | ❌ | hasty plays them on the default device |
| Overlay position | `feedback.overlay_position` | ✅ | |
| Overlay style (none / minimal / live text) | — | 🟡 | hasty has the minimal pill or none, but no live text, which needs streaming |

## Model

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Selected model | `engine.model` | ✅ | |
| Download, delete, and browse the model catalog | panel, `hasty models`, `hasty download <id>` | ✅ | Handy's catalog, recommended picks first; sha256 checked |
| Accelerator (auto / GPU / CPU) | `engine.accelerator` | ✅ | |
| GPU device | `engine.gpu_device` | ✅ | |
| Unload timeout | `engine.unload_after` | ✅ | |

## Transcription

| Handy | hasty | Status | Notes |
|---|---|---|---|
| VAD on or off | `transcription.vad` | ✅ | hasty adds `vad_threshold` |
| VAD backend (Silero / Earshot) | — | 🟡 | Silero only |
| Long-form chunking | `transcription.chunk_long_audio` | ✅ | |
| Filler word removal and custom fillers | `transcription.remove_filler_words`, `custom_filler_words` | ✅ | |
| Custom words | `transcription.custom_words` | ✅ | |
| Word correction threshold | `transcription.word_correction_threshold` | ✅ | |
| Append trailing space | `transcription.append_trailing_space` | ✅ | |

## Output

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Paste method (all 6) | `output.paste_method` | ✅ | |
| External script | `output.script` | ✅ | |
| Clipboard handling | `output.clipboard` | ✅ | |
| Paste delays (before, after) | `output.paste_delay_ms`, `paste_delay_after_ms` | ✅ | |
| Reliable paste | — | ❌ | Restores the clipboard once the app has read it, not after a fixed delay |
| Auto-submit and its key | `output.auto_submit`, `auto_submit_key` | ✅ | |
| Typing tool (wtype, ydotool, xdotool…) | — | ➖ | Linux only; comes with the Linux port |
| Keyboard implementation | — | ➖ | Handy-internal |

## Post-processing

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Enabled | `post_process.enabled` | ✅ | |
| Provider, base URL, API key, model | `post_process.providers` | ✅ | hasty adds CLI and script providers |
| Fetch the provider's model list | panel | ✅ | GET `{base_url}/models` |
| Prompts (add, edit, delete, select) | `post_process.prompts`, `selected_prompt` | ✅ | |
| Structured output | — | ➖ | hasty reads the reply as plain text |

## History

| Handy | hasty | Status | Notes |
|---|---|---|---|
| History limit | `history.limit` | ✅ | |
| Recording retention | `history.keep_recordings` | ✅ | |
| Copy, delete, play, open folder | panel | ✅ | |
| Star an entry so it is never pruned | panel, `starred.txt` | ✅ | Keeps its recording too |
| Retry a transcription | panel | ✅ | Needs the recording kept |
| Transcribe an audio file | panel, `hasty transcribe <wav>` | ✅ | .wav only |

## Advanced and debug

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Log level | `app.log_level` | ✅ | |
| Open log and data folders | panel | ✅ | |
| Live log viewer | panel | ✅ | Last 200 lines in Advanced |
| Keyboard diagnostic | — | ❌ | |
| Experimental features toggle | — | ➖ | Nothing experimental to gate yet |
| Onboarding | — | ➖ | |

## Summary

56 of Handy's settings and actions apply to hasty. 45 are done, 2 are partial and 9 are missing.
