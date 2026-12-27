//! Application egui principale pour MkvToolNix.

use eframe::egui;
use std::path::PathBuf;
use mkvtoolnix_rs::merge::MergeArgs;

/// État de l'application GUI.
pub struct MkvToolNixApp {
    /// Fichiers d'entrée sélectionnés.
    input_files: Vec<PathBuf>,
    /// Fichier de sortie.
    output_file: Option<PathBuf>,
    /// Options de split.
    split_enabled: bool,
    split_spec: String,
    /// Messages de log.
    log_messages: Vec<String>,
    /// Opération en cours.
    busy: bool,
}

impl MkvToolNixApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            input_files: Vec::new(),
            output_file: None,
            split_enabled: false,
            split_spec: "1k".to_string(),
            log_messages: vec!["Prêt.".to_string()],
            busy: false,
        }
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.log_messages.push(msg.into());
        if self.log_messages.len() > 100 {
            self.log_messages.remove(0);
        }
    }
}

impl eframe::App for MkvToolNixApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Panneau principal : sélection des fichiers et options.
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("MkvToolNix GUI");
            ui.separator();

            // Sélection des fichiers d'entrée.
            ui.horizontal(|ui| {
                if ui.button("Ajouter un fichier…").clicked() {
                    // Pour l'instant, on utilise une saisie manuelle.
                    // TODO : intégrer un file dialog natif plus tard.
                    self.log("Fonctionnalité à venir : dialog de sélection native.".to_string());
                }

                ui.label("Chemin :");
                let mut path_input = String::new();
                ui.text_edit_singleline(&mut path_input);
                if ui.button("Ajouter").clicked() && !path_input.trim().is_empty() {
                    let path = PathBuf::from(path_input.trim());
                    self.log(format!("Fichier ajouté : {}", path.display()));
                    self.input_files.push(path);
                }

                if ui.button("Effacer la liste").clicked() {
                    self.input_files.clear();
                    self.log("Liste vidée.".to_string());
                }
            });

            ui.separator();

            // Liste des fichiers d'entrée.
            ui.group(|ui| {
                ui.label("Fichiers d'entrée :");
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    for (i, path) in self.input_files.iter().enumerate() {
                        ui.label(format!("{}. {}", i + 1, path.display()));
                    }
                    if self.input_files.is_empty() {
                        ui.label("(aucun fichier)");
                    }
                });
            });

            ui.separator();

            // Options de sortie.
            ui.horizontal(|ui| {
                ui.label("Sortie :");
                let mut output_input = self.output_file.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                ui.text_edit_singleline(&mut output_input);
                if ui.button("Parcourir…").clicked() {
                    // TODO : dialog natif.
                    self.log("Fonctionnalité à venir : dialog de sélection native.".to_string());
                }
                if !output_input.trim().is_empty() {
                    self.output_file = Some(PathBuf::from(output_input.trim()));
                } else {
                    self.output_file = None;
                }
            });

            ui.separator();

            // Options de split.
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.split_enabled, "Split");
                if self.split_enabled {
                    ui.label("Spécification :");
                    ui.text_edit_singleline(&mut self.split_spec);
                }
            });

            ui.separator();

            // Actions.
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.input_files.is_empty() && self.output_file.is_some(), egui::Button::new("Fusionner"))
                    .clicked()
                {
                    self.busy = true;
                    self.log("Fusion en cours…".to_string());

                    // Construire MergeArgs à partir de l'état GUI.
                    let args = MergeArgs {
                        inputs: self.input_files.clone(),
                        output: self.output_file.clone().unwrap(),
                        tracks: "all".to_string(),
                        delete_tracks: vec![],
                        quiet: true,
                        verbose: false,
                        identify: false,
                        identify_json: false,
                        split: if self.split_enabled {
                            vec![self.split_spec.clone()]
                        } else {
                            vec![]
                        },
                        split_max_files: None,
                        link: false,
                        audio_tracks: None,
                        no_audio: false,
                        video_tracks: None,
                        no_video: false,
                        subtitle_tracks: None,
                        no_subtitles: false,
                        button_tracks: None,
                        no_buttons: false,
                        chapters_file: None,
                        no_chapters: false,
                        chapter_language: None,
                        chapter_charset: None,
                        default_language: None,
                        date: None,
                        disable_lacing: false,
                        deterministic: false,
                        default_duration: None,
                        cluster_length: None,
                    };

                    // Appeler la logique de merge.
                    match mkvtoolnix_rs::merge::run(args) {
                        Ok(_) => {
                            self.log("Fusion réussie.".to_string());
                        }
                        Err(e) => {
                            self.log(format!("Erreur : {}", e));
                        }
                    }

                    self.busy = false;
                }

                if ui.button("Quitter").clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });

            if self.busy {
                ui.spinner();
            }

            ui.separator();

            // Log.
            ui.group(|ui| {
                ui.label("Journal :");
                egui::ScrollArea::vertical()
                    .max_height(200.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for msg in &self.log_messages {
                            ui.label(msg);
                        }
                    });
            });
        });
    }
}