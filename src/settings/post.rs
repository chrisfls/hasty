//! Post Process: providers as a grid of tiles with an editor under the
//! chosen one, prompts with a draft you update or discard, and a side-by-side
//! "Try it" that runs both on sample text.

use std::time::{Duration, Instant};

use eframe::egui::{self, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke};

use super::icons::{self, Icon};
use super::ui::{self, tr, trf, Weight, ACCENT, CTRL_W, DANGER, GOOD};
use super::App;
use crate::config::{Config, Prompt, Provider};

const TILE_H: f32 = 64.0;
const TILE_MIN_W: f32 = 150.0;

fn kind_icon(kind: &str) -> Icon {
    match kind {
        "command" => icons::TERMINAL,
        "anthropic" => icons::ASTERISK,
        "apple" => icons::SPARKLES,
        _ => icons::CLOUD,
    }
}

/// What a tile shows under the name: the model, or the program it runs.
fn tile_detail(p: &Provider) -> String {
    if p.kind == "command" {
        p.command.first().map(|c| ui::short_model(c)).unwrap_or_default()
    } else if p.kind == "apple" {
        "macOS".into() // no-tr
    } else if !p.model.is_empty() {
        p.model.clone()
    } else {
        p.base_url.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("").to_string()
    }
}

/// Runs on this computer, with no address or key.
fn runs_here(p: &Provider) -> bool {
    matches!(p.kind.as_str(), "command" | "apple")
}

const PROMPT_COLOR: Color32 = Color32::from_rgb(124, 84, 196);

/// Whether `p` gets the transcript only through ${output} in the prompt
/// (commands also get HASTY_TRANSCRIPT; structured output sends it apart).
fn needs_output_tag(p: &Provider) -> bool {
    p.kind == "anthropic" || (p.kind == "openai" && !p.structured_output)
}

/// What keeps `p` from working, if anything can be told without calling it.
fn is_local(p: &Provider) -> bool {
    ["localhost", "127.0.0.1", "[::1]"].iter().any(|h| p.base_url.contains(h)) // no-tr
}

fn provider_problem(p: &Provider) -> Option<String> {
    if p.kind == "command" {
        return match p.command.first() {
            None => Some(tr("Add the command to run")),
            Some(c) if crate::postprocess::resolve(&crate::util::expand_env(c)).is_none() => Some(trf("\"{{program}}\" is not installed or not on PATH", &[("program", c)])),
            _ => None,
        };
    }
    if p.kind == "apple" {
        return crate::apple::problem().map(|s| crate::i18n::visual(&s));
    }
    if p.base_url.trim().is_empty() {
        Some(tr("Add the API's base URL"))
    } else if p.api_key.trim().is_empty() && !is_local(p) {
        Some(tr("Add an API key"))
    } else if p.model.trim().is_empty() {
        Some(tr("Pick a model"))
    } else {
        None
    }
}

/// The prompt text with every ${output} drawn as an accent tag.
fn prompt_layout(ui: &egui::Ui, text: &str, wrap: f32) -> std::sync::Arc<egui::Galley> {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let plain = egui::TextFormat::simple(font.clone(), ui.visuals().text_color());
    let ink = ui::ink(ui, ACCENT);
    let tag = egui::TextFormat { background: ACCENT.gamma_multiply(0.22), ..egui::TextFormat::simple(font, ink) };
    let mut job = egui::text::LayoutJob::default();
    let mut rest = text;
    while let Some(i) = rest.find("${output}") {
        job.append(&rest[..i], 0.0, plain.clone());
        job.append("${output}", 0.0, tag.clone()); // no-tr
        rest = &rest[i + "${output}".len()..];
    }
    job.append(rest, 0.0, plain);
    job.wrap.max_width = wrap;
    ui.painter().layout_job(job)
}

impl App {
    pub(super) fn page_post(&mut self, ui: &mut egui::Ui) {
        self.poll_post(ui.ctx());
        ui::card(ui, "", |ui| {
            ui::toggle(ui, "Post Processing", "Enable AI-powered text refinement after transcription", &mut self.cfg.post_process.enabled);
            ui::divider(ui);
            self.pipeline(ui);
        });
        if !self.cfg.post_process.enabled {
            // Still editable, but plainly not in use.
            ui.multiply_opacity(0.6);
        }
        if self.cfg.post_process.enabled {
            ui::card(ui, "Hotkey", |ui| {
                self.hotkey(
                    ui,
                    "post",
                    "Post-Processing Hotkey",
                    "Optional: A dedicated hotkey that always applies AI post-processing to your transcription.",
                );
            });
        }
        self.providers_card(ui);
        self.prompts_card(ui);
        self.try_card(ui);
    }

    /// Transcript → prompt → provider → pasted text, with what is missing.
    fn pipeline(&mut self, ui: &mut egui::Ui) {
        let pp = &self.cfg.post_process;
        let on = pp.enabled;
        let provider = pp.providers.iter().find(|p| p.name == pp.provider);
        let prompt = pp.prompts.iter().find(|p| p.name == pp.selected_prompt);
        let mut problems = Vec::new();
        match provider {
            None => problems.push(tr("Select a provider")),
            Some(p) => problems.extend(provider_problem(p)),
        }
        match prompt {
            None => problems.push(tr("Select a prompt")),
            Some(p) if !p.text.contains("${output}") && provider.is_some_and(needs_output_tag) => problems.push(tr("The prompt has no ${output}, so the transcript is not sent")),
            _ => {}
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 6.0);
            let unset = || "?".to_string(); // no-tr
            step(ui, &tr("Transcript"), &tr("What you said"), ui::weak(ui));
            arrow(ui);
            step(ui, &tr("Prompt"), &prompt.map(|p| p.name.clone()).unwrap_or_else(unset), PROMPT_COLOR);
            arrow(ui);
            step(ui, &tr("Provider"), &provider.map(|p| p.name.clone()).unwrap_or_else(unset), ACCENT);
            arrow(ui);
            step(ui, &tr("Output"), &tr("Pasted"), GOOD);
        });
        ui.add_space(4.0);
        if !on {
            ui::note(ui, "Off: transcripts are pasted as spoken. The settings below apply once you turn it on.");
        } else if problems.is_empty() {
            ui.label(RichText::new(format!("✔ {}", tr("Ready: text dictated with the post-processing hotkey goes through this before it is pasted."))).small().color(ui::ink(ui, GOOD)));
        }
        for p in &problems {
            let color = if on { ui::ink(ui, DANGER) } else { ui::weak(ui) };
            ui.horizontal(|ui| {
                ui::icon(ui, icons::WARNING, 14.0, color);
                ui.add(egui::Label::new(RichText::new(p).small().color(color)).wrap());
            });
        }
        ui.add_space(10.0);
    }

    /// Collects the model list and the test run from their threads.
    fn poll_post(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.models_rx {
            match rx.try_recv() {
                Ok(Ok(list)) => {
                    self.provider_models = list;
                    self.models_rx = None;
                }
                Ok(Err(e)) => {
                    if !self.models_quiet {
                        self.error = e;
                    }
                    self.models_rx = None;
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if let Some((at, rx)) = &self.test_rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.test_output = Some((r, at.elapsed().as_secs_f32()));
                    self.new_text = true;
                    self.test_rx = None;
                }
                Err(_) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
    }

    fn select_provider(&mut self, i: usize) {
        let pp = &mut self.cfg.post_process;
        if let Some(p) = pp.providers.get(i) {
            pp.provider = p.name.clone();
            self.edit_provider = i;
            self.command = p.command.join("\n");
            self.provider_models.clear();
            self.models_rx = None;
            self.show_key = false;
            // As in Handy, one that is set up lists its models by itself.
            if !runs_here(p) && !p.base_url.trim().is_empty() && (is_local(p) || !p.api_key.trim().is_empty()) {
                self.fetch_models(i, true);
            }
        }
    }

    /// Asks the provider for its models. `quiet` keeps a failure to itself.
    fn fetch_models(&mut self, i: usize, quiet: bool) {
        let p = self.cfg.post_process.providers[i].clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::postprocess::list_models(&p));
        });
        self.models_rx = Some(rx);
        self.models_quiet = quiet;
    }

    /// Whether the prompt on the page has changes not saved yet.
    pub(super) fn draft_open(&self) -> bool {
        self.creating || self.saved.post_process.prompts.iter().any(|p| p.name == self.draft_for && (p.name != self.draft_name || p.text != self.draft_text))
    }

    fn providers_card(&mut self, ui: &mut egui::Ui) {
        let mut pick = None;
        let mut add: Option<Provider> = None;
        ui::card(ui, "Provider", |ui| {
            ui.add_space(8.0);
            ui::note(ui, "Runs the selected prompt on each transcript. Command providers run a program on this computer; the others call an API.");
            ui.add_space(6.0);
            let pp = &self.cfg.post_process;
            // Those a config from an older version, or a deletion, lacks.
            let missing: Vec<Provider> = Config::default().post_process.providers.into_iter().filter(|d| d.kind != "command" && !pp.providers.iter().any(|p| p.base_url == d.base_url && (d.kind == "apple") == (p.kind == "apple"))).collect();
            let w = ui.available_width();
            let cols = ((w + 8.0) / (TILE_MIN_W + 8.0)).floor().max(1.0) as usize;
            let tile_w = (w - 8.0 * (cols as f32 - 1.0)) / cols as f32;
            // Programs on this computer first, then APIs (with the add tile).
            let local: Vec<usize> = (0..pp.providers.len()).filter(|&i| runs_here(&pp.providers[i])).collect();
            let remote: Vec<usize> = (0..pp.providers.len()).filter(|&i| !runs_here(&pp.providers[i])).collect();
            for (title, group, with_add) in [(tr("Programs on this computer"), local, false), (tr("APIs"), remote, true)] {
                if group.is_empty() && !with_add {
                    continue;
                }
                ui.add_space(6.0);
                ui.label(RichText::new(title.to_uppercase()).small().color(ui::weak(ui)));
                ui.add_space(2.0);
                let n = group.len() + with_add as usize;
                for start in (0..n).step_by(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for k in start..(start + cols).min(n) {
                            match group.get(k) {
                                Some(&i) => {
                                    let p = &pp.providers[i];
                                    if provider_tile(ui, tile_w, p, p.name == pp.provider) {
                                        pick = Some(i);
                                    }
                                }
                                None => {
                                    egui::Popup::menu(&add_tile(ui, tile_w)).show(|ui| {
                                        for p in &missing {
                                            if ui.button(&p.name).clicked() {
                                                add = Some(p.clone());
                                            }
                                        }
                                        if ui.button(tr("Custom")).clicked() {
                                            add = Some(Provider { name: tr("Custom"), kind: "openai".into(), base_url: "https://api.openai.com/v1".into(), ..Default::default() }); // no-tr
                                        }
                                    });
                                }
                            }
                        }
                    });
                }
            }
            ui.add_space(10.0);
        });
        if let Some(i) = pick {
            self.select_provider(i);
        }
        if let Some(mut new) = add {
            let pp = &mut self.cfg.post_process;
            let mut name = new.name.clone();
            let mut k = 2;
            while pp.providers.iter().any(|p| p.name == name) {
                name = format!("{} {k}", new.name);
                k += 1;
            }
            new.name = name;
            pp.providers.push(new);
            let i = pp.providers.len() - 1;
            self.select_provider(i);
        }
        self.provider_editor(ui);
    }

    fn provider_editor(&mut self, ui: &mut egui::Ui) {
        let i = self.edit_provider;
        if i >= self.cfg.post_process.providers.len() {
            return;
        }
        let selected = self.cfg.post_process.providers[i].name == self.cfg.post_process.provider;
        let others: Vec<String> = self.cfg.post_process.providers.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, p)| p.name.clone()).collect();
        let count = self.cfg.post_process.providers.len();
        let mut remove = false;
        let mut fetch = false;
        let title = self.cfg.post_process.providers[i].name.clone();
        ui::card(ui, title, |ui| {
            let pp = &mut self.cfg.post_process;
            let p = &mut pp.providers[i];
            if let Some(problem) = provider_problem(p) {
                ui.add_space(8.0);
                ui.label(RichText::new(format!("⚠ {problem}")).small().color(ui::ink(ui, DANGER)));
                ui.add_space(2.0);
            }
            // Name, kept unique and followed by the selection.
            let mut typed = self.name_draft.clone().unwrap_or_else(|| p.name.clone());
            ui::row(ui, "Name", "", |ui| {
                let r = ui::text_field(ui, &mut typed, "");
                if r.changed() {
                    self.name_draft = Some(typed.clone());
                }
                if r.lost_focus() {
                    self.name_draft = None;
                }
            });
            let name = typed.trim().to_string();
            if name != p.name && !name.is_empty() {
                if others.contains(&name) {
                    ui::note(ui, trf("\"{{word}}\" already exists", &[("word", &name)]));
                } else {
                    if selected {
                        pp.provider = name.clone();
                    }
                    p.name = name;
                }
            }
            if p.kind != "apple" {
                ui::row(ui, "API Format", "Request format expected by your custom endpoint.", |ui| {
                    ui::choice(
                        ui,
                        "kind",
                        &mut p.kind,
                        &[("command", "Command line"), ("openai", "OpenAI Compatible (Chat Completions)"), ("anthropic", "Anthropic Messages")],
                    );
                });
            }
            if p.kind == "apple" {
                // Nothing to set up.
            } else if p.kind == "command" {
                ui::row_wide(
                    ui,
                    "Command",
                    "One argument per line. The prompt goes to stdin and the reply comes from stdout, with no console window. %VARIABLES% are expanded.",
                    |ui| {
                        let r = ui.add(
                            egui::TextEdit::multiline(&mut self.command)
                                .font(egui::TextStyle::Monospace)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .margin(vec2(8.0, 6.0)),
                        );
                        let r = ui::label(r, None);
                        if r.changed() {
                            p.command = self.command.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
                        }
                    },
                );
            } else {
                let anthropic = p.kind == "anthropic";
                ui::row(ui, "Base URL", "API base URL for the selected provider.", |ui| {
                    let hint = if anthropic { "https://api.anthropic.com/v1" } else { "https://api.openai.com/v1" }; // no-tr
                    ui::text_field(ui, &mut p.base_url, hint);
                });
                ui::row(ui, "API Key", "API key for the selected provider. %ENV_VAR% reads it from the environment.", |ui| {
                    let eye = if self.show_key { icons::EYE_OFF } else { icons::EYE };
                    let tip = if self.show_key { tr("Hide") } else { tr("Show") };
                    if ui::icon_button(ui, eye, tip).clicked() {
                        self.show_key = !self.show_key;
                    }
                    let r = ui.add_sized(
                        [CTRL_W - 36.0, 30.0],
                        egui::TextEdit::singleline(&mut p.api_key).password(!self.show_key).hint_text("sk-...").margin(vec2(8.0, 6.0)), // no-tr
                    );
                    ui::label(r, None);
                });
                let busy = self.models_rx.is_some();
                let list = &self.provider_models;
                ui::row(ui, "Model", "Choose a model exposed by the selected provider.", |ui| {
                    let refresh = if busy { ui.add(egui::Spinner::new()) } else { ui::icon_button(ui, icons::REFRESH, tr("Refresh models")) };
                    if refresh.clicked() && !busy {
                        fetch = true;
                    }
                    let hint = if list.is_empty() { tr("Type a model name") } else { tr("Search or select a model") };
                    let field_w = if list.is_empty() { CTRL_W - 36.0 } else { CTRL_W - 72.0 };
                    if !list.is_empty() {
                        // The list, narrowed by what is typed in the field.
                        ui.menu_button("▾", |ui| { // no-tr
                            ui.set_min_width(CTRL_W);
                            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                                let q = p.model.to_lowercase();
                                let exact = list.contains(&p.model);
                                let mut any = false;
                                for m in list.iter().filter(|m| exact || q.is_empty() || m.to_lowercase().contains(&q)) {
                                    any = true;
                                    if ui.selectable_label(*m == p.model, m).clicked() {
                                        p.model = m.clone();
                                        ui.close();
                                    }
                                }
                                if !any {
                                    ui.label(RichText::new(tr("No options found")).weak());
                                }
                            });
                        });
                    }
                    ui::label(ui.add_sized([field_w, 30.0], egui::TextEdit::singleline(&mut p.model).hint_text(hint).margin(vec2(8.0, 6.0))), None);
                });
                if !anthropic {
                    ui::toggle(
                        ui,
                        "Structured Output",
                        "Asks for a JSON reply, so the model returns only the text. Falls back to plain text if the provider refuses.",
                        &mut p.structured_output,
                    );
                }
            }
            ui::row(ui, "Timeout", "", |ui| {
                ui::number(ui, &mut pp.timeout_secs, 1..=600, "s"); // no-tr
            });
            if count > 1 {
                ui::row(ui, "", "", |ui| {
                    remove = ui::confirmed(ui, &mut self.confirm_delete, &format!("\u{0}provider {i}"), "Delete"); // no-tr
                });
            }
        });
        if fetch {
            self.fetch_models(i, false);
        }
        if remove {
            let pp = &mut self.cfg.post_process;
            let gone = pp.providers.remove(i);
            if pp.provider == gone.name {
                pp.provider = pp.providers[0].name.clone();
            }
            let j = pp.providers.iter().position(|p| p.name == pp.provider).unwrap_or(0);
            self.select_provider(j);
        }
    }

    fn prompts_card(&mut self, ui: &mut egui::Ui) {
        // Load the draft from the selected prompt when it changes.
        let sel = self.cfg.post_process.selected_prompt.clone();
        if !self.creating && self.draft_for != sel {
            self.draft_for = sel.clone();
            let p = self.cfg.post_process.prompts.iter().find(|p| p.name == sel).cloned().unwrap_or_default();
            self.draft_name = p.name;
            self.draft_text = p.text;
        }
        let mut create = false;
        let mut cancel = false;
        let mut update = false;
        let mut delete = false;
        ui::card(ui, "Prompt", |ui| {
            let pp = &mut self.cfg.post_process;
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Selected Prompt")).medium());
                ui::info(ui, &tr("Select a template for refining transcriptions or create a new one. Use ${output} inside the prompt text to reference the captured transcript."));
            });
            ui.add_space(4.0);
            // Every prompt as a pill; the selected one filled.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for p in &pp.prompts {
                    let on = !self.creating && p.name == pp.selected_prompt;
                    let text = if on { RichText::new(&p.name).color(Color32::WHITE).medium() } else { RichText::new(&p.name) };
                    let mut b = egui::Button::new(text).corner_radius(CornerRadius::same(14)).min_size(vec2(0.0, 28.0));
                    if on {
                        b = b.fill(PROMPT_COLOR);
                    }
                    if ui.add_enabled(!self.creating, b).clicked() {
                        pp.selected_prompt = p.name.clone();
                    }
                }
                let new = egui::Button::new(RichText::new(format!("+ {}", tr("Create New Prompt"))).color(ui::ink(ui, PROMPT_COLOR)))
                    .corner_radius(CornerRadius::same(14))
                    .min_size(vec2(0.0, 28.0))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, PROMPT_COLOR.gamma_multiply(0.6)));
                if ui.add_enabled(!self.creating, new).clicked() {
                    create = true;
                }
            });
            ui.add_space(10.0);
            if pp.prompts.is_empty() && !self.creating {
                ui.add_space(4.0);
                ui::note(ui, "Click 'Create New Prompt' above to create your first post-processing prompt.");
                ui.add_space(8.0);
                return;
            }
            ui::divider(ui);
            ui.add_space(10.0);
            ui.label(RichText::new(tr("Prompt Label")).medium());
            let r = ui.add(egui::TextEdit::singleline(&mut self.draft_name).hint_text(tr("Enter prompt name")).desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
            ui::label(r, Some(tr("Prompt Label")));
            ui.add_space(6.0);
            let mut insert = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Prompt Instructions")).medium());
                ui.with_layout(ui::trail(Align::Center), |ui| {
                    let n = self.draft_text.chars().count();
                    ui.label(RichText::new(trf("{{count}} characters", &[("count", &n.to_string())])).small().color(ui::weak(ui)));
                    let b = egui::Button::new(RichText::new(format!("+ {}", tr("Insert ${output}"))).small().color(ui::ink(ui, ACCENT))).frame(false);
                    insert = ui.add(b).on_hover_text(tr("Where the transcript goes in the prompt")).clicked();
                });
            });
            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap: f32| prompt_layout(ui, buf.as_str(), wrap);
            let edit = egui::TextEdit::multiline(&mut self.draft_text)
                .hint_text(tr("Write the instructions to run after transcription. Example: Improve grammar and clarity for the following text: ${output}"))
                .desired_rows(7)
                .desired_width(f32::INFINITY)
                .margin(vec2(8.0, 6.0))
                .layouter(&mut layouter)
                .show(ui);
            ui::label(edit.response.response.clone(), Some(tr("Prompt Instructions")));
            if insert {
                // At the cursor, or at the end when the field never had focus.
                let at = edit.cursor_range.map(|c| c.primary.index.0).unwrap_or(self.draft_text.chars().count());
                let byte = self.draft_text.char_indices().nth(at).map(|(b, _)| b).unwrap_or(self.draft_text.len());
                self.draft_text.insert_str(byte, "${output}"); // no-tr
            }
            let drops = pp.providers.iter().find(|p| p.name == pp.provider).is_some_and(needs_output_tag);
            if self.draft_text.contains("${output}") || !drops {
                ui::note(ui, "Tip: Use ${output} to insert the transcribed text in your prompt.");
            } else {
                ui.label(RichText::new(format!("⚠ {}", tr("The prompt has no ${output}, so the transcript is not sent"))).small().color(ui::ink(ui, DANGER)));
            }
            let name = self.draft_name.trim().to_string();
            let clash = pp.prompts.iter().any(|p| p.name == name && (self.creating || p.name != pp.selected_prompt));
            if clash {
                ui.label(RichText::new(trf("\"{{word}}\" already exists", &[("word", &name)])).small().color(ui::ink(ui, DANGER)));
            }
            let valid = !name.is_empty() && !self.draft_text.trim().is_empty() && !clash;
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if self.creating {
                    if ui.add_enabled(valid, egui::Button::new(RichText::new(tr("Create Prompt")).color(Color32::WHITE).medium()).fill(ui::FILL)).clicked() {
                        update = true;
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        cancel = true;
                    }
                } else {
                    let cur = pp.prompts.iter().find(|p| p.name == pp.selected_prompt);
                    let dirty = cur.is_some_and(|p| p.name != name || p.text != self.draft_text);
                    if ui.add_enabled(valid && dirty, egui::Button::new(RichText::new(tr("Update Prompt")).color(Color32::WHITE).medium()).fill(ui::FILL)).clicked() {
                        update = true;
                    }
                    if dirty && ui.button(tr("Cancel")).clicked() {
                        cancel = true;
                    }
                    ui.with_layout(ui::trail(Align::Center), |ui| {
                        let id = format!("\u{0}prompt {}", pp.selected_prompt); // no-tr
                        delete = cur.is_some() && ui::confirmed(ui, &mut self.confirm_delete, &id, "Delete Prompt");
                    });
                }
            });
            ui.add_space(10.0);
        });
        let pp = &mut self.cfg.post_process;
        if create {
            self.creating = true;
            self.draft_name.clear();
            self.draft_text = "${output}".into(); // no-tr
        }
        if cancel {
            self.creating = false;
            self.draft_for = "\u{0}".into();
        }
        if update {
            let p = Prompt { name: self.draft_name.trim().to_string(), text: self.draft_text.clone() };
            if self.creating {
                pp.prompts.push(p.clone());
            } else if let Some(cur) = pp.prompts.iter_mut().find(|x| x.name == pp.selected_prompt) {
                *cur = p.clone();
            }
            pp.selected_prompt = p.name.clone();
            self.creating = false;
            self.draft_for = p.name;
        }
        if delete {
            pp.prompts.retain(|p| p.name != pp.selected_prompt);
            pp.selected_prompt = pp.prompts.first().map(|p| p.name.clone()).unwrap_or_default();
            self.draft_for = "\u{0}".into();
        }
    }

    fn try_card(&mut self, ui: &mut egui::Ui) {
        let running = self.test_rx.is_some();
        let mut run = false;
        ui::card(ui, "Try it", |ui| {
            ui.add_space(8.0);
            let provider = self.cfg.post_process.provider.clone();
            let prompt = if self.cfg.post_process.selected_prompt.is_empty() { "—".to_string() } else { self.cfg.post_process.selected_prompt.clone() }; // no-tr
            ui.horizontal(|ui| {
                ui::chip(ui, provider, ACCENT);
                ui::chip(ui, prompt, PROMPT_COLOR);
                ui.with_layout(ui::trail(Align::Center), |ui| {
                    let label = if running { tr("Running...") } else { tr("Run") };
                    let can = !running && !self.test_input.trim().is_empty();
                    let b = ui::button(ui, can, icons::PLAY, label, true);
                    let keys = ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter));
                    if (b.on_hover_text("Ctrl+Enter").clicked() || keys) && can { // no-tr
                        run = true;
                    }
                    let last = self.history.iter().find(|e| !e.text.trim().is_empty()).map(|e| e.text.clone());
                    let b = ui.add_enabled(last.is_some(), egui::Button::new(tr("Use last transcript")));
                    if b.clicked() {
                        self.test_input = last.unwrap_or_default();
                        self.test_output = None;
                    }
                });
            });
            ui.add_space(6.0);
            let w = (ui.available_width() - 12.0) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui::column(ui, |ui| {
                    ui.set_width(w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Before")).small().medium().color(ui::weak(ui)));
                    });
                    let r = ui.add(egui::TextEdit::multiline(&mut self.test_input).desired_rows(6).desired_width(w).margin(vec2(8.0, 6.0)));
                    ui::label(r, Some(tr("Before")));
                });
                ui::column(ui, |ui| {
                    ui.set_width(w);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("After")).small().medium().color(ui::weak(ui)));
                        if let Some((r, secs)) = &self.test_output {
                            let c = ui::ink(ui, if r.is_ok() { GOOD } else { DANGER });
                            ui.label(RichText::new(format!("{secs:.1} s")).small().color(c)); // no-tr
                        }
                    });
                    after_box(ui, w, running, self.test_output.as_ref().map(|(r, _)| r));
                });
            });
            ui.add_space(10.0);
        });
        if run {
            let cfg = self.cfg.clone();
            let text = self.test_input.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::postprocess::run(&cfg, &text));
            });
            self.test_rx = Some((Instant::now(), rx));
            self.test_output = None;
        }
    }
}

/// One stage of the pipeline: a caption over a tinted pill.
fn step(ui: &mut egui::Ui, caption: &str, value: &str, color: Color32) {
    let wide = |text: String, size: f32| ui.painter().layout_no_wrap(text, FontId::new(size, ui::medium()), color).size().x;
    if wide(caption.to_uppercase(), 10.0).max(wide(value.into(), 13.5)) + 24.0 > ui.available_size_before_wrap().x {
        ui.end_row();
    }
    egui::Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            ui::column(ui, |ui| {
                let ink = ui::ink(ui, color);
                ui.label(RichText::new(caption.to_uppercase()).size(10.0).color(ink));
                ui.label(RichText::new(value).medium().color(ink));
            });
        });
}

/// A small painted chevron between pipeline stages (no font has to carry it).
fn arrow(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(14.0, 40.0), Sense::hover());
    let c = r.center();
    let s = Stroke::new(1.5, ui::weak(ui));
    let d = if ui::rtl() { -1.0 } else { 1.0 };
    ui.painter().line_segment([c + vec2(-3.0 * d, -5.0), c + vec2(2.0 * d, 0.0)], s);
    ui.painter().line_segment([c + vec2(2.0 * d, 0.0), c + vec2(-3.0 * d, 5.0)], s);
}

/// One provider: kind badge, name, model; the chosen one outlined.
fn provider_tile(ui: &mut egui::Ui, w: f32, p: &Provider, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, TILE_H), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let pl = ui::p(ui);
    let dark = ui.visuals().dark_mode;
    let fill = if selected {
        if dark { Color32::from_rgb(58, 34, 48) } else { Color32::from_rgb(253, 236, 244) }
    } else if resp.hovered() {
        ui.visuals().widgets.hovered.bg_fill
    } else {
        ui.visuals().widgets.inactive.bg_fill
    };
    let stroke = if selected { Stroke::new(1.5, ACCENT) } else { Stroke::new(1.0, pl.stroke) };
    ui.painter().rect(rect, CornerRadius::same(9), fill, stroke, egui::StrokeKind::Inside);
    ui::focus_ring(ui, &resp, rect, 9.0);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, format!("{}, {}", p.name, tile_detail(p))));
    let rtl = ui::rtl();
    let badge_x = if rtl { rect.right() - 36.0 } else { rect.left() + 10.0 };
    let badge = egui::Rect::from_min_size(egui::pos2(badge_x, rect.top() + 12.0), vec2(26.0, 26.0));
    let bc = if selected { ACCENT } else { pl.weak };
    ui.painter().rect_filled(badge, 6.0, bc.gamma_multiply(0.18));
    ui::paint_icon(ui, badge.center(), 16.0, kind_icon(&p.kind), ui::ink(ui, bc));
    let max_w = rect.width() - 26.0 - 26.0;
    // Text starts after the badge: right of it, or left of it in RTL.
    let at = |g: &std::sync::Arc<egui::Galley>| if rtl { badge.left() - 8.0 - g.size().x } else { badge.right() + 8.0 };
    let font = FontId::new(13.5, ui::medium());
    let name = ui.painter().layout(p.name.clone(), font.clone(), pl.text, max_w);
    let name = elide(ui, &p.name, font, pl.text, max_w).unwrap_or(name);
    ui.painter().galley(egui::pos2(at(&name), rect.top() + 13.0), name, pl.text);
    let detail = tile_detail(p);
    if let Some(g) = elide(ui, &detail, FontId::proportional(11.5), pl.weak, max_w) {
        ui.painter().galley(egui::pos2(at(&g), rect.top() + 33.0), g, pl.weak);
    }
    if selected {
        let c = if rtl { rect.left_top() + vec2(12.0, 12.0) } else { rect.right_top() + vec2(-12.0, 12.0) };
        ui.painter().circle_filled(c, 7.0, ui::FILL);
        ui::paint_icon(ui, c, 9.0, icons::CHECK, Color32::WHITE);
    }
    resp.on_hover_text(&p.name).clicked()
}

/// `text` cut with "…" to fit `max_w`.
fn elide(ui: &egui::Ui, text: &str, font: FontId, color: Color32, max_w: f32) -> Option<std::sync::Arc<egui::Galley>> {
    if text.is_empty() {
        return None;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = egui::text::TextWrapping { max_width: max_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    Some(ui.painter().layout_job(job))
}

fn add_tile(ui: &mut egui::Ui, w: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, TILE_H), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let pl = ui::p(ui);
    let c = if resp.hovered() { pl.link } else { pl.weak };
    ui::focus_ring(ui, &resp, rect, 9.0);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Add provider")));
    ui.painter().rect_stroke(rect.shrink(0.5), CornerRadius::same(9), Stroke::new(1.0, c.gamma_multiply(0.7)), egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, format!("+ {}", tr("Add provider")), FontId::proportional(13.0), c);
    resp
}

/// The result side of "Try it": a spinner, the text (selectable), or the error.
fn after_box(ui: &mut egui::Ui, w: f32, running: bool, out: Option<&Result<String, String>>) {
    let pl = ui::p(ui);
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(Stroke::new(1.0, pl.stroke))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(w - 16.0);
            ui.set_min_height(6.0 * 18.0);
            if running {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new(tr("Running...")).color(pl.weak));
                });
                return;
            }
            match out {
                None => {
                    ui.label(RichText::new(tr("Press Run to see what the selected provider and prompt make of the text on the left.")).color(pl.weak));
                }
                Some(Ok(t)) => {
                    ui::wrapped(ui, crate::i18n::visual(t), true);
                    ui.with_layout(Layout::bottom_up(ui::end()), |ui| {
                        if ui::icon_button(ui, icons::COPY, tr("Copy")).clicked() {
                            ui.ctx().copy_text(t.clone());
                        }
                    });
                }
                Some(Err(e)) => {
                    ui::wrapped(ui, RichText::new(e).color(ui::ink(ui, DANGER)), true);
                }
            }
        });
}
