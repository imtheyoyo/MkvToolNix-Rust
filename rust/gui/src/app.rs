//! Interface moderne pour MkvToolNix GUI.
//!
//! Design : thème sombre personnalisé (style apps desktop modernes),
//! barre latérale de navigation, panneau principal, accent coloré,
//! fusion réelle déléguée à un thread de travail (pas de gel de l'UI).

use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use crate::backend::merge::{self, MergeArgs};

// ---------------------------------------------------------------------------
// Thème
// ---------------------------------------------------------------------------

const ACCENT: egui::Color32 = egui::Color32::from_rgb(99, 102, 241); // indigo
const ACCENT_HOVER: egui::Color32 = egui::Color32::from_rgb(129, 132, 246);
const BG: egui::Color32 = egui::Color32::from_rgb(15, 17, 23);
const PANEL: egui::Color32 = egui::Color32::from_rgb(22, 25, 34);
const CARD: egui::Color32 = egui::Color32::from_rgb(28, 32, 44);
const FG: egui::Color32 = egui::Color32::from_rgb(226, 230, 240);
const MUTED: egui::Color32 = egui::Color32::from_rgb(139, 145, 163);
const BORDER: egui::Color32 = egui::Color32::from_rgb(45, 50, 66);
const DANGER: egui::Color32 = egui::Color32::from_rgb(239, 83, 80);
const OK: egui::Color32 = egui::Color32::from_rgb(52, 199, 123);

/// Applique le thème sombre personnalisé au contexte.
fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.faint_bg_color = CARD;
    visuals.extreme_bg_color = BG;
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = egui::Color32::from_rgba_unmultiplied(99, 102, 241, 90);
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.noninteractive.weak_bg_fill = CARD;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.weak_bg_fill = CARD;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    visuals.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(38, 43, 58);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT_HOVER);
    visuals.widgets.open.weak_bg_fill = ACCENT;
    visuals.widgets.open.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT_HOVER);
    visuals.slider_trailing_fill = true;

    let mut style = ctx.style().as_ref().clone();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 8.0);
    style.spacing.indent = 18.0;
    style.spacing.window_margin = egui::Margin::same(14.0);
    style.interaction.interact_radius = 4.0;
    ctx.set_style(style);
    ctx.set_visuals(visuals);
}

// ---------------------------------------------------------------------------
// État de l'application
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Fusion,
    Decouper,
    Infos,
}

impl Page {
    const ALL: [Page; 3] = [Page::Fusion, Page::Decouper, Page::Infos];

    fn label(self) -> &'static str {
        match self {
            Page::Fusion => "Fusion",
            Page::Decouper => "Découper",
            Page::Infos => "Infos",
        }
    }
}

/// Messages envoyés par le thread de fusion vers l'UI.
enum MergeEvent {
    Log(String),
    Progress(u64),
    Done(Result<(), String>),
}

/// État partagé entre l'UI et le thread de fusion.
struct MergeJob {
    rx: Option<Receiver<MergeEvent>>,
}

/// Une ligne du journal, avec son niveau.
struct LogLine {
    text: String,
    level: LogLevel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LogLevel {
    Info,
    Ok,
    Err,
}

/// Entrée de la liste de fichiers.
struct FileEntry {
    path: PathBuf,
    selected: bool,
}

impl FileEntry {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            selected: true,
        }
    }
}

/// Application principale.
pub struct MkvToolNixApp {
    page: Page,
    input_files: Vec<FileEntry>,
    output_file: Option<PathBuf>,
    split_enabled: bool,
    split_spec: String,
    log_lines: Vec<LogLine>,
    merge_job: Option<MergeJob>,
    /// Chemin saisi à la main (zone de texte de la page Fusion).
    manual_path: String,
    /// Chemin saisi à la main (page Infos).
    info_path: String,
    /// Résultat d'information affiché.
    info_output: Option<String>,
    /// Fichiers à découper (réutilise input_files de la page Fusion).
    #[allow(dead_code)]
    split_files: Vec<PathBuf>,
    #[allow(dead_code)]
    split_output: Option<PathBuf>,
    /// Progression de la fusion en cours (0-100). None = inactif.
    merge_progress: Option<u64>,
    /// Spinners animés : on redemande un repaint chaque frame si actif.
    wants_repaint: bool,
}

impl MkvToolNixApp {
    pub fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            page: Page::Fusion,
            input_files: Vec::new(),
            output_file: None,
            split_enabled: false,
            split_spec: "1k".to_string(),
            log_lines: vec![LogLine {
                text: "Prêt.".to_string(),
                level: LogLevel::Info,
            }],
            merge_job: None,
            manual_path: String::new(),
            info_path: String::new(),
            info_output: None,
            split_files: Vec::new(),
            split_output: None,
            merge_progress: None,
            wants_repaint: false,
        }
    }

    fn log(&mut self, text: impl Into<String>, level: LogLevel) {
        self.log_lines.push(LogLine {
            text: text.into(),
            level,
        });
        if self.log_lines.len() > 200 {
            self.log_lines.remove(0);
        }
    }

    /// Récupère les événements du thread de fusion (sans bloquer).
    fn poll_merge(&mut self) {
        let mut events: Vec<MergeEvent> = Vec::new();
        if let Some(job) = self.merge_job.as_ref() {
            if let Some(rx) = &job.rx {
                loop {
                    match rx.try_recv() {
                        Ok(ev) => events.push(ev),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            events.push(MergeEvent::Done(Err(
                                "thread terminé de façon inattendue".to_string(),
                            )));
                            break;
                        }
                    }
                }
            }
        }
        let mut done = false;
        for ev in events {
            match ev {
                MergeEvent::Log(msg) => self.log(msg, LogLevel::Info),
                MergeEvent::Progress(pct) => {
                    self.merge_progress = Some(pct.min(100));
                }
                MergeEvent::Done(res) => {
                    match res {
                        Ok(()) => self.log("Fusion terminée avec succès.", LogLevel::Ok),
                        Err(e) => self.log(format!("Erreur : {e}"), LogLevel::Err),
                    }
                    done = true;
                }
            }
        }
        if done {
            self.merge_job = None;
            self.merge_progress = None;
        }
    }

    /// Lance la fusion dans un thread dédié (l'UI reste fluide).
    fn start_merge(&mut self) {
        if self.merge_job.is_some() {
            self.log("Une fusion est déjà en cours.", LogLevel::Err);
            return;
        }
        let inputs: Vec<PathBuf> = self
            .input_files
            .iter()
            .filter(|e| e.selected)
            .map(|e| e.path.clone())
            .collect();
        if inputs.is_empty() {
            self.log("Aucun fichier d'entrée sélectionné.", LogLevel::Err);
            return;
        }
        let Some(output) = self.output_file.clone() else {
            self.log("Aucun fichier de sortie défini.", LogLevel::Err);
            return;
        };

        let args = MergeArgs {
            inputs: inputs.clone(),
            output: output.clone(),
            tracks: "all".to_string(),
            delete_tracks: Vec::new(),
            quiet: true,
            verbose: false,
            identify: false,
            identify_json: false,
            split: if self.split_enabled && !self.split_spec.trim().is_empty() {
                vec![self.split_spec.trim().to_string()]
            } else {
                Vec::new()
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

        self.log(
            format!(
                "Fusion de {} fichier(s) → {}",
                inputs.len(),
                output.display()
            ),
            LogLevel::Info,
        );
        self.wants_repaint = true;

        let (tx, rx): (
            std::sync::mpsc::Sender<MergeEvent>,
            std::sync::mpsc::Receiver<MergeEvent>,
        ) = mpsc::channel();
        let tx_log = tx.clone();
        let tx_main = tx.clone();
        let (tx_progress, rx_progress): (
            std::sync::mpsc::Sender<u64>,
            std::sync::mpsc::Receiver<u64>,
        ) = mpsc::channel();
        thread::spawn(move || {
            let result = merge::run_with_progress(args, Some(tx_progress));
            let _ = tx_log.send(MergeEvent::Log(format!(
                "Sortie : {}",
                result.as_ref().map(|_| "écrite").unwrap_or("non écrite")
            )));
            let _ = tx.send(MergeEvent::Done(result.map_err(|e| e.to_string())));
        });
        // Relais de la progression dans le canal principal.
        thread::spawn(move || {
            for pct in rx_progress {
                let _ = tx_main.send(MergeEvent::Progress(pct));
            }
        });
        self.merge_job = Some(MergeJob { rx: Some(rx) });
    }
}

// ---------------------------------------------------------------------------
// Rendu
// ---------------------------------------------------------------------------

impl eframe::App for MkvToolNixApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        apply_theme(ctx);
        self.poll_merge();

        // Bandeau supérieur : titre + pagination.
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.colored_label(ACCENT, egui::RichText::new("⬢ MkvToolNix").strong());
                ui.separator();
                for page in Page::ALL {
                    let active = self.page == page;
                    let btn = egui::Button::new(egui::RichText::new(page.label()).strong()).fill(
                        if active {
                            ACCENT
                        } else {
                            egui::Color32::TRANSPARENT
                        },
                    );
                    if ui.add(btn).clicked() {
                        self.page = page;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.merge_job.is_some() {
                        ui.spinner();
                        ui.colored_label(MUTED, "traitement…");
                    }
                });
            });
        });

        // Barre latérale : contexte de la page courante.
        egui::SidePanel::left("sidebar")
            .resizable(false)
            .default_width(230.0)
            .show(ctx, |ui| {
                ui.add_space(6.0);
                ui.colored_label(MUTED, egui::RichText::new("FICHIERS").small());
                ui.add_space(4.0);
                self.file_list(ui);
                ui.add_space(10.0);
                ui.colored_label(MUTED, egui::RichText::new("ACTIONS").small());
                ui.add_space(4.0);
                self.action_buttons(ui);
            });

        // Panneau central : contenu de la page.
        egui::CentralPanel::default().show(ctx, |ui| {
            match self.page {
                Page::Fusion => self.page_fusion(ui),
                Page::Decouper => self.page_decouper(ui),
                Page::Infos => self.page_infos(ui),
            }
            ui.add_space(8.0);
            ui.separator();
            self.log_view(ui);
        });

        // Repaint continu tant qu'un traitement tourne (spinner animé).
        if self.wants_repaint || self.merge_job.is_some() {
            ctx.request_repaint();
        }

        // Barre de progression de la fusion (bas de la fenêtre).
        if let Some(pct) = self.merge_progress {
            egui::TopBottomPanel::bottom("progress_bar")
                .resizable(false)
                .show(ctx, |ui| {
                    ui.add(
                        egui::ProgressBar::new((pct as f32) / 100.0)
                            .text(format!("Progression : {pct} %"))
                            .desired_width(f32::INFINITY),
                    );
                });
        }
    }
}

impl MkvToolNixApp {
    /// Liste des fichiers d'entrée (cases à cocher + suppression).
    fn file_list(&mut self, ui: &mut egui::Ui) {
        let mut remove: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_salt("file_list")
            .max_height(260.0)
            .show(ui, |ui| {
                if self.input_files.is_empty() {
                    ui.colored_label(MUTED, "(aucun fichier)");
                    return;
                }
                for (i, entry) in self.input_files.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let mut selected = entry.selected;
                        if ui.checkbox(&mut selected, "").changed() {
                            entry.selected = selected;
                        }
                        let name = entry
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| entry.path.display().to_string());
                        let resp = ui
                            .label(egui::RichText::new(name).monospace())
                            .on_hover_text(entry.path.display().to_string());
                        if resp.clicked() {
                            // clic sur le nom : basculer la sélection
                            entry.selected = !entry.selected;
                        }
                        let del = ui.small_button("✕");
                        if del.clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
        if let Some(i) = remove {
            self.input_files.remove(i);
            self.log("Fichier retiré de la liste.", LogLevel::Info);
        }
    }

    /// Boutons d'action communs (fusion, découper, vider).
    fn action_buttons(&mut self, ui: &mut egui::Ui) {
        let can_merge =
            !self.input_files.is_empty() && self.output_file.is_some() && self.merge_job.is_none();
        if ui
            .add_enabled(can_merge, egui::Button::new("▶ Fusionner"))
            .clicked()
        {
            self.start_merge();
        }
        if ui.button("✕ Vider la liste").clicked() {
            self.input_files.clear();
            self.log("Liste vidée.", LogLevel::Info);
        }
    }

    /// Page Fusion : sortie + options + lancement.
    fn page_fusion(&mut self, ui: &mut egui::Ui) {
        ui.colored_label(
            FG,
            egui::RichText::new("Fusionner des fichiers")
                .strong()
                .size(18.0),
        );
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.colored_label(MUTED, "Sortie :");
            let mut text = self
                .output_file
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let resp = ui.text_edit_singleline(&mut text);
            if resp.changed() {
                self.output_file = if text.trim().is_empty() {
                    None
                } else {
                    Some(PathBuf::from(text.trim()))
                };
            }
            if ui.button("… Parcourir").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Choisir le fichier de sortie")
                    .add_filter("Matroska", &["mkv", "webm"])
                    .save_file()
                {
                    let display = path.display().to_string();
                    self.output_file = Some(path);
                    self.log(format!("Sortie : {}", display), LogLevel::Info);
                }
            }
        });

        ui.horizontal(|ui| {
            let mut enabled = self.split_enabled;
            if ui.checkbox(&mut enabled, "Découper la sortie").changed() {
                self.split_enabled = enabled;
            }
            if self.split_enabled {
                ui.colored_label(MUTED, "Spécification :");
                ui.text_edit_singleline(&mut self.split_spec);
                ui.colored_label(
                    MUTED,
                    egui::RichText::new("ex. : 1k, 100M, 00:01:00")
                        .small()
                        .italics(),
                );
            }
        });

        ui.horizontal(|ui| {
            ui.colored_label(MUTED, "Ajouter un fichier :");
            let resp = ui.text_edit_singleline(&mut self.manual_path);
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.add_manual_file();
            }
            if ui.button("+ Ajouter").clicked() {
                self.add_manual_file();
            }
            if ui.button("… Parcourir").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Choisir un fichier Matroska")
                    .add_filter("Matroska", &["mkv", "webm"])
                    .pick_file()
                {
                    let display = path.display().to_string();
                    self.input_files.push(FileEntry::new(path));
                    self.log(format!("Fichier ajouté : {}", display), LogLevel::Info);
                }
            }
        });
    }

    fn add_manual_file(&mut self) {
        let path = self.manual_path.trim();
        if path.is_empty() {
            return;
        }
        self.input_files.push(FileEntry::new(PathBuf::from(path)));
        self.log(format!("Fichier ajouté : {path}"), LogLevel::Info);
        self.manual_path.clear();
    }

    /// Page Découper : découpe binaire simple (réutilise la liste).
    fn page_decouper(&mut self, ui: &mut egui::Ui) {
        ui.colored_label(
            FG,
            egui::RichText::new("Découper un fichier")
                .strong()
                .size(18.0),
        );
        ui.add_space(4.0);
        ui.colored_label(
            MUTED,
            "Le découpage passe par la specification de split de la page Fusion.",
        );
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.colored_label(MUTED, "Spécification :");
            ui.text_edit_singleline(&mut self.split_spec);
        });
        ui.horizontal(|ui| {
            ui.colored_label(MUTED, "Fichiers en liste :");
            ui.colored_label(FG, format!("{}", self.input_files.len()));
        });

        let can = !self.input_files.is_empty() && self.split_spec.trim() == "1k";
        if ui
            .add_enabled(can, egui::Button::new("✂ Découper en 1k"))
            .clicked()
        {
            self.split_enabled = true;
            self.page = Page::Fusion;
            self.log(
                "Page Fusion ouverte — réglez la sortie puis lancez.",
                LogLevel::Info,
            );
        }
    }

    /// Page Infos : analyse d'un fichier Matroska.
    fn page_infos(&mut self, ui: &mut egui::Ui) {
        ui.colored_label(
            FG,
            egui::RichText::new("Informations fichier")
                .strong()
                .size(18.0),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.colored_label(MUTED, "Chemin :");
            let resp = ui.text_edit_singleline(&mut self.info_path);
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.run_info();
            }
            if ui.button("… Parcourir").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Choisir un fichier à analyser")
                    .add_filter("Matroska", &["mkv", "webm"])
                    .pick_file()
                {
                    self.info_path = path.to_string_lossy().to_string();
                    self.run_info();
                }
            }
            if ui.button("Analyser").clicked() {
                self.run_info();
            }
        });
        ui.add_space(6.0);
        if let Some(out) = &self.info_output {
            egui::ScrollArea::vertical()
                .id_salt("info_out")
                .max_height(220.0)
                .show(ui, |ui| {
                    ui.colored_label(FG, egui::RichText::new(out).monospace().small());
                });
        } else {
            ui.colored_label(MUTED, "(aucune analyse)");
        }
    }

    fn run_info(&mut self) {
        let path = self.info_path.trim();
        if path.is_empty() {
            self.log("Aucun chemin saisi.", LogLevel::Err);
            return;
        }
        let file = PathBuf::from(path);
        match crate::backend::matroska::read_tracks(&file) {
            Ok((info, tracks)) => {
                let duration_ns = info.duration.saturating_mul(info.timecode_scale.max(1));
                let mut out = String::new();
                out.push_str(&format!("Fichier : {}\n", file.display()));
                out.push_str(&format!("  Muxing app : {}\n", info.muxing_app));
                out.push_str(&format!("  Writing app : {}\n", info.writing_app));
                out.push_str(&format!("  Durée : {} ns\n", duration_ns));
                out.push_str(&format!("  Timecode scale : {}\n", info.timecode_scale));
                out.push_str("Pistes :\n");
                for t in &tracks {
                    out.push_str(&format!(
                        "  Piste {} : {} ({})\n",
                        t.number, t.codec_id, t.name
                    ));
                    if t.track_type == crate::backend::ids::TRACKTYPE_VIDEO {
                        out.push_str(&format!(
                            "    Video : {}x{}\n",
                            t.pixel_width, t.pixel_height
                        ));
                    } else if t.track_type == crate::backend::ids::TRACKTYPE_AUDIO {
                        out.push_str(&format!(
                            "    Audio : {:.0} Hz, {} canaux\n",
                            t.sampling_freq, t.channels
                        ));
                    }
                }
                self.info_output = Some(out);
                self.log("Analyse terminée.", LogLevel::Ok);
            }
            Err(e) => {
                self.info_output = None;
                self.log(format!("Erreur : {e}"), LogLevel::Err);
            }
        }
    }

    /// Journal en bas, avec couleurs par niveau.
    fn log_view(&mut self, ui: &mut egui::Ui) {
        ui.colored_label(MUTED, egui::RichText::new("JOURNAL").small());
        egui::ScrollArea::vertical()
            .id_salt("log")
            .max_height(140.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for line in &self.log_lines {
                    let color = match line.level {
                        LogLevel::Info => MUTED,
                        LogLevel::Ok => OK,
                        LogLevel::Err => DANGER,
                    };
                    ui.colored_label(color, egui::RichText::new(&line.text).monospace().small());
                }
            });
    }
}
