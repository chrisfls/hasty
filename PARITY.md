# Parity with Handy

Every setting and action in Handy 0.10.3 (`src-tauri/src/settings.rs` and `src/components/settings/`), and where hasty stands.
Each row names the hasty key in `config.toml`, so the panel, the `hasty config` command and the text file stay in sync.
A row that applies to one system says so in its notes; the rest apply to Windows, Linux and macOS.

✅ done · 🟡 works, with the difference in the notes · ➖ does not apply to hasty (the reason is in the notes)

A default that differs from Handy's is in [Differences](#differences), not in the rows.

## General

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Shortcuts (transcribe, post-process, cancel) | `hotkeys.*` | ✅ | Also a modifier alone, the left or right one only, `fn` and mouse buttons, through Handy's own key library. On Linux those need access to `/dev/input`, as in Handy. On macOS, Secure Input (a password field, or a program that left it on) hides from every program the keys of the one-sided ones and those with `fn`. As in Handy, the panel and the tray icon then name the program that may be doing it, and until it ends either side's modifier works. Those with `fn` have no such stand-in |
| Shortcut activation (hold / toggle / both) | `hotkeys.mode` | ✅ | |
| Hold threshold | `hotkeys.hold_threshold_ms` | ✅ | Debug page, as in Handy |
| Keyboard implementation | `hotkeys.implementation` | ✅ | On the Advanced page while experimental features are on, as in Handy. `hook`, `register_hotkey`, `none` |
| Spoken language | `transcription.language` | ✅ | The model's own languages, with Handy's "Auto" rules |
| Translate to English | `transcription.translate_to_english` | ✅ | With models that translate; speech already in English is transcribed. Such models do not stream while translating |
| Preferred languages | `transcription.spoken_languages` | ✅ | Drive model recommendations and auto-detect |
| Limit auto-detect to my languages | `transcription.language_detection` | ✅ | Downloads Handy's language detector when the model needs it. When the detector is unsure, hasty asks the model too, so that short speech in another language doesn't come out translated into English; Handy takes the detector's guess |
| Language detection window | `transcription.language_detection_window_secs` | ✅ | |
| Chinese script (simplified / traditional) | `transcription.chinese_script` | ✅ | |
| Start with the system | panel | ✅ | Registry Run key on Windows, XDG autostart entry on Linux, LaunchAgent on macOS |
| Start hidden | `app.start_hidden` | ✅ | |
| Show tray icon | `app.show_tray_icon` | ✅ | |
| App language | `app.language` | ✅ | Handy's 29 languages; Arabic and Hebrew lay out right to left. In a text box their words still run from the left, which egui can't change yet, and a long paragraph fills its last line instead of its first |
| Theme (system / light / dark) | `app.theme` | ✅ | |
| Update checks | `app.update_checks`, `hasty update --install` | ✅ | Daily, and when the panel opens. "Update available" in the panel installs it and restarts hasty. A portable copy and a build of your own open the release page instead; Handy says the same of a portable one |
| What's new after an update | `app.show_whats_new` | 🟡 | Opens the release's page in the browser; Handy shows the notes in its panel |

## Sound and microphone

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Microphone | `audio.microphone` | ✅ | |
| Input channel | `audio.channel` | ✅ | |
| Clamshell microphone | `audio.clamshell_microphone` | ✅ | Takes effect on macOS, as in Handy |
| Always-on microphone | `audio.always_on` | ✅ | Debug page, as in Handy |
| Keep the stream open between takes | `audio.keep_open` | ✅ | |
| AirPods mode | `audio.airpods_mode` | ✅ | macOS, as in Handy: plays silence to a Bluetooth headset while recording so it stays in its microphone profile |
| Mute while recording | `audio.mute_while_recording` | ✅ | General page, as in Handy |
| Extra recording buffer | `audio.extra_buffer_ms` | ✅ | |
| Audio feedback, volume | `feedback.sounds`, `feedback.volume` | ✅ | |
| Sound theme (marimba / pop / custom) | `feedback.sound_theme`, `custom_*` | ✅ | |
| Output device for the cues | `audio.output_device` | ✅ | |
| Overlay position | `feedback.overlay_position` | 🟡 | On the screen the pointer is on, as in Handy. On Wayland the pill is an XWayland window and may pick another screen; Handy's belongs to the desktop, where the compositor allows it |
| Overlay style (none / minimal / live text) | `feedback.overlay_style` | ✅ | Live words with streaming models, up to three lines. The pill has a level meter, the time and a cancel button; until the microphone is open its bars pulse in grey. On macOS it has no button, since clicks pass through it. A notice says what to do about the error |
| Tray icon shows the state | tray | ✅ | An icon each for resting, recording and transcribing, and a mark on it while there is an error you have not seen. The menu lists your own models too |

## Models

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Selected model | `engine.model` | ✅ | When its file is gone, hasty uses another one on the computer until it is back; Handy changes the setting |
| Browse, download, delete | panel, `hasty models` | 🟡 | Handy's catalog, recommended picks first, sha256 checked; a stalled download goes on from the mirror. hasty never deletes a model from the Hugging Face cache it shares with Handy |
| Model catalog | `hasty models update` | ✅ | Handy's catalog is embedded; a newer one is fetched from where Handy gets it |
| Speed and quality grades per language | panel, `hasty models info` | ✅ | |
| Models Handy already downloaded | Hugging Face cache | ✅ | Used in place |
| Accelerator (auto / GPU / CPU) | `engine.accelerator` | ✅ | |
| GPU device | `engine.gpu_device` | ✅ | |
| Unload timeout | `engine.unload_after` | ✅ | |
| Your own models | the models folder | ✅ | GGUF speech models and Whisper's older `.bin` files. Handy has a folder of its own: `hasty import-handy` keeps using the model you chose there, and leaves the others |
| Retired ONNX models notice | — | ➖ | Cleans up after older Handy versions; hasty never had ONNX models |

## Transcription

| Handy | hasty | Status | Notes |
|---|---|---|---|
| VAD on or off | `transcription.vad` | ✅ | Models that show the words as you speak get only the speech too, as in Handy. hasty adds `vad_threshold`, on its Experimental page |
| VAD backend (Silero / Earshot) | `transcription.vad_backend` | ✅ | Behind the experimental toggle, as in Handy. `vad_threshold` applies to both |
| Long-form chunking | `transcription.chunk_long_audio` | ✅ | hasty also transcribes each finished chunk while you still speak, on the models that take long audio in chunks. Files and retries are always split |
| Filler word removal and custom fillers | `transcription.remove_filler_words`, `custom_filler_words` | 🟡 | With no language set, the text tells it, as in Handy. Custom fillers add to the built-in ones; Handy's replace them, and have no control in its panel. hasty's are on its Experimental page |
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
| Reliable paste | `output.reliable_paste` | ✅ | Windows and macOS, as in Handy: restores the clipboard after the app reads it |
| Auto-submit and its key | `output.auto_submit`, `auto_submit_key` | ✅ | Enter, Ctrl+Enter and Win+Enter (Cmd+Enter on macOS); hasty adds Shift+Enter |
| Typing tool (wtype, ydotool, dotool, xdotool) | `output.typing_tool` | ✅ | Linux, for the Direct method |

## Post-processing

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Enabled | `post_process.enabled` | ✅ | |
| Provider, base URL, API key, model | `post_process.providers` | ✅ | hasty adds CLI and script providers. Apple Intelligence is there on Macs with Apple Silicon, as in Handy, when hasty was built with the macOS 26 SDK. Its answers have not been tried yet. Reasoning is turned off for the endpoints that Handy does it for |
| Fetch the provider's model list | panel, `hasty provider models` | ✅ | |
| Prompts (add, edit, delete, select) | `post_process.prompts`, `selected_prompt` | ✅ | |
| Structured output | `structured_output` per provider | ✅ | |

## History

| Handy | hasty | Status | Notes |
|---|---|---|---|
| History limit | `history.limit` | ✅ | |
| Recording retention | `history.keep_recordings` | ✅ | Handy's "Never" is `forever`; hasty adds `never`, which saves no recordings and shows in the panel only when `config.toml` has it |
| Copy, delete, play, open folder | panel, `hasty history` | ✅ | The player has a bar to drag, as in Handy. A post-processed entry also shows what you said |
| Star an entry so it is never pruned | panel, `hasty history star` | ✅ | |
| Retry a transcription | panel, `hasty history retry` | ✅ | Also of a dictation that failed, came out empty or was cut short by a crash or by quitting: the recording is saved as soon as it ends, before its text is known, unless `history.keep_recordings` is `never` |
| Transcribe audio files | panel, `hasty transcribe`, `hasty -f` | ✅ | wav, mp3, flac, ogg, opus, m4a, caf, and the sound of m4v, mov, mp4, webm and mkv. The panel shows how far each is, and goes on after you close it |

## Advanced, debug and about

| Handy | hasty | Status | Notes |
|---|---|---|---|
| Log level | `app.log_level` | ✅ | The same five. `trace` adds what the speech engine prints |
| Debug mode | `app.debug_mode` | ✅ | Ctrl+Shift+D (Cmd+Shift+D on macOS) shows the Debug page, as in Handy |
| Screen readers and keyboard use | panel | ✅ | Every control has a name for screen readers and shows its focus. The ⓘ marks open with the keyboard, and text fields have a menu to cut, copy and paste |
| Open log and data folders | panel, `hasty log path`, `hasty config path` | ✅ | |
| Live log viewer | panel, `hasty log -f` | ✅ | |
| Keyboard diagnostic | panel, `hasty diagnose` | ✅ | macOS, as in Handy, and Windows. On Linux only from the terminal, with access to `/dev/input` |
| Experimental features toggle | `app.experimental` | ✅ | |
| Onboarding, and its preview | `app.onboarded`, `hasty settings welcome` | ✅ | Suggests the system's languages, asks for the permissions the system withholds and goes on where you closed it, as in Handy; the panel says so too when a permission is lost later. Its Try It always has the microphone list, which Handy shows once it heard nothing |
| Text in every script | panel, pill | ✅ | With the system's fonts, as in Handy |
| System proxy | — | ✅ | Downloads and post-processing go through the proxy of the system's settings on Windows and macOS, or of `HTTPS_PROXY` and the like. A proxy script (PAC) is not read |
| Portable mode | a `portable` file next to the executable | ✅ | Settings, history and models go in a `Data` folder beside it |
| Transcription hook | `<data dir>/hooks/transcription` | ✅ | Gets the transcript on stdin and prints the text to paste |
| What's new preview | Debug page | 🟡 | Opens the release's page |
| Version and update check | under every page, About page, `hasty version --check` | ✅ | The line under every page also has the model in use, and its dot shows whether it is loaded, as in Handy |
| Donate link | — | ➖ | Points at Handy's donations, which are not hasty's to collect |

## Command line

| Handy | hasty | Status | Notes |
|---|---|---|---|
| `--toggle-transcription`, `--toggle-post-process`, `--cancel` | same flags | ✅ | Start hasty when it is not running. hasty adds `--toggle-translate` |
| `--start-hidden`, `--no-tray`, `--debug` | same flags | ✅ | |
| `-f` benchmark, `--list-models`, `--list-devices` | same flags | ✅ | |

hasty adds `hasty config`, `import-handy`, `models`, `provider`, `prompt`, `history`, `log`, `status` and `diagnose`, and ships a Claude Code skill (`hasty skill install`) to set it up from the terminal.

## Summary

Every Handy setting has its counterpart in hasty. The 🟡 rows work with a difference you may notice. The ➖ rows are cleanup for files hasty never created and Handy's donate link.

## Differences

Defaults that differ from Handy's:

| Setting | hasty | Handy |
|---|---|---|
| Transcribe shortcut | `ctrl+space` | `option+space` on macOS, `ctrl+alt+space` on Linux |
| `output.paste_delay_after_ms` | 150; 500 on Linux | 60; 500 on Linux |
| `feedback.sounds` | on | off |
| `feedback.overlay_position` | `top` | `bottom` |
| `feedback.overlay_style` on Linux | `live` | `none` |
| `app.start_hidden` | on | off |
| `app.log_level` | `info` | `debug` |

Behaviour that differs:

- A shortcut pressed while a take is being transcribed starts the next one at once, and the texts are pasted in order. Handy waits for the first to finish before it records.
- The speech engine runs in a process of its own, `hasty engine`, as in Handy. After a crash, a hang or an error of the graphics card, hasty transcribes the same take again in a fresh one, and then on the CPU.
- The dictation model and the translation model stay loaded side by side while `engine.unload_after` allows, so changing shortcut loads nothing.
- API keys go to `curl` through its standard input, never its command line, which other programs can read.
- On X11 the pill stays out of the window manager's hands, so that it never takes the focus from the program you dictate into.
- Quitting during a dictation leaves its recording in the history, to be transcribed later, and pastes nothing.
- After a dictation that went wrong, such as "Failed to Paste Text", the pill's notice goes away after a few seconds, and the tray icon and the bottom of the panel keep it until a dictation works or you close it. hasty keeps the last one; Handy lists each one.
- Under a shortcut that does nothing, since another app or another shortcut of hasty has its keys, the panel says so. Handy says it only when you choose the keys.
- Retry and Transcribe File, when started from the panel, run in a process of their own, which loads the model again beside the one that dictation uses.
- History writes the date of older entries as `2026-01-31`; Handy writes it as the language does.

Handy has no match for the translate shortcut, `hotkeys.transcribe_translate`, and its own model, `engine.translate_model`. hasty's own features stay out of Handy's pages: they have an Experimental page, in the sidebar while `app.experimental` is on.

The panel follows Handy's order of pages, groups and rows. It keeps these choices of its own:

- Custom Words come before the voice detection rows.
- The post-processing shortcut is with the other shortcuts, on the General page, as well as on Post Process.
- Post Process is always in the sidebar, with a diagram of what will run and a place to try it. Handy shows it once post-processing is on.
- Hardware Acceleration, Unload Model and Limit Auto to My Languages are in Advanced's Transcription group, which starts with what runs the model. Handy puts the first and the last under Experimental, and Unload Model under App.
- History has a button that clears it, all but the starred entries.
- Auto Submit also offers Shift+Enter.
- Most choices of two or three short words are a row of buttons, not a list to open.
- The Debug page can open `config.toml`, update the model list and reset every setting.

Releases:

- hasty has builds for Windows x64, Linux x64 and macOS on Apple Silicon. Handy also has them for Macs with Intel, and for Windows and Linux on ARM, and packs Linux ones as deb, rpm and AppImage.
- hasty's macOS build is not signed or notarized, and its updates are checked against a sha256 from the same release, not a signature. Handy signs both, and its Windows build too.

Done is not tested everywhere: see the README for what has run on each system.
