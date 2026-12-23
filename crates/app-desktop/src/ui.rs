use crate::settings::clean_vcam_name;
use crate::state::{AppState, ConnectedCamera};
use core_protocol::commands::ControlCommand;
use core_protocol::{FramingMode, Orientation};
use egui::{
    pos2, vec2, Color32, ColorImage, CornerRadius, FontId, ImageData, Margin, Panel, Rect, Shadow,
    Stroke, Style, TextureHandle, TextureOptions, Visuals,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;
use vcam_sink::{create_default_sink, VcamConfig};

// ============================================================================
// OPEN CAM DESIGN SYSTEM — « EDITORIAL DAYLIGHT & ATMOSPHERIC GLASS »
// Voir docs/design/DESIGN_SYSTEM.md
// ============================================================================
pub const PAPER: Color32 = Color32::from_rgb(244, 243, 239); // #F4F3EF
pub const PAPER_SUB: Color32 = Color32::from_rgb(235, 233, 227); // #EBE9E3
pub const CARD: Color32 = Color32::from_rgb(255, 255, 255); // #FFFFFF
pub const CANVAS_DARK: Color32 = Color32::from_rgb(20, 20, 19); // #141413
pub const INK: Color32 = Color32::from_rgb(17, 17, 17); // #111111
pub const INK_2: Color32 = Color32::from_rgb(91, 91, 88); // #5B5B58
pub const INK_3: Color32 = Color32::from_rgb(110, 110, 106); // #6E6E6A
pub const LINE: Color32 = Color32::from_rgba_premultiplied(17, 17, 17, 22);
pub const LINE_HEAVY: Color32 = Color32::from_rgba_premultiplied(17, 17, 17, 45);
pub const LIVE_RED: Color32 = Color32::from_rgb(229, 72, 77); // #E5484D
pub const READY_GREEN: Color32 = Color32::from_rgb(31, 138, 91); // #1F8A5B

pub fn apply_editorial_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::light();

    visuals.panel_fill = PAPER;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = PAPER;
    visuals.faint_bg_color = PAPER_SUB;
    visuals.override_text_color = None;
    visuals.window_corner_radius = CornerRadius::same(20);
    visuals.window_stroke = Stroke::new(1.0, LINE_HEAVY);
    visuals.window_shadow = Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: Color32::from_rgba_unmultiplied(20, 20, 28, 22),
    };

    // Rails de sliders, séparateurs et fonds non interactifs (lisibles sur fond blanc CARD)
    visuals.widgets.noninteractive.bg_fill = PAPER_SUB;
    visuals.widgets.noninteractive.weak_bg_fill = PAPER_SUB;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE_HEAVY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(16);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, INK);

    // Boutons, curseurs (knobs), checkboxes et champs texte au repos
    visuals.widgets.inactive.bg_fill = PAPER_SUB;
    visuals.widgets.inactive.weak_bg_fill = PAPER_SUB;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.25, LINE_HEAVY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(255);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.5, INK);

    // Survol
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(220, 218, 210);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(220, 218, 210);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.5, INK_2);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(255);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.5, INK);

    // Actif / pressé (pilule noire avec texte blanc)
    visuals.widgets.active.bg_fill = INK;
    visuals.widgets.active.weak_bg_fill = INK;
    visuals.widgets.active.bg_stroke = Stroke::new(1.5, INK);
    visuals.widgets.active.corner_radius = CornerRadius::same(255);
    visuals.widgets.active.fg_stroke = Stroke::new(1.5, CARD);

    // Sélection (toggle_value, selectable_label, etc.)
    visuals.selection.bg_fill = INK;
    visuals.selection.stroke = Stroke::new(1.5, CARD);

    ctx.set_theme(egui::Theme::Light);
    ctx.set_style_of(egui::Theme::Light, Style {
        visuals,
        spacing: egui::style::Spacing {
            item_spacing: egui::vec2(10.0, 10.0),
            button_padding: egui::vec2(16.0, 8.0),
            slider_width: 180.0,
            ..Default::default()
        },
        ..Default::default()
    });
}

pub fn generate_qr_texture(ctx: &egui::Context, text: &str) -> Option<TextureHandle> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let border = 2;
    let full_w = width + border * 2;
    let mut pixels = Vec::with_capacity(full_w * full_w * 4);

    for y in 0..full_w {
        for x in 0..full_w {
            let is_dark = if x >= border && x < width + border && y >= border && y < width + border {
                code[(x - border, y - border)] == qrcode::Color::Dark
            } else {
                false
            };
            if is_dark {
                pixels.extend_from_slice(&[20, 20, 19, 255]); // INK
            } else {
                pixels.extend_from_slice(&[255, 255, 255, 255]); // WHITE
            }
        }
    }

    let color_image = ColorImage::from_rgba_unmultiplied([full_w, full_w], &pixels);
    Some(ctx.load_texture("qr_code_tex", ImageData::Color(Arc::new(color_image)), TextureOptions::NEAREST))
}

pub struct DesktopStudioApp {
    state: AppState,
    textures: HashMap<String, TextureHandle>,
    start_time: Instant,
    #[allow(dead_code)]
    show_safe_zones: bool,
    /// Nom de caméra en cours de saisie.
    vcam_name_draft: String,
    #[allow(dead_code)]
    dual_view: bool,
    #[allow(dead_code)]
    pvw_device_id: Option<String>,
}

impl DesktopStudioApp {
    pub fn new(state: AppState) -> Self {
        let vcam_name_draft = state.settings.lock().unwrap().vcam_name.clone();
        Self {
            state,
            textures: HashMap::new(),
            start_time: Instant::now(),
            show_safe_zones: false,
            vcam_name_draft,
            dual_view: false,
            pvw_device_id: None,
        }
    }
}

impl DesktopStudioApp {
    /// Réglages « Nom de la caméra » et « Sortie ».
    fn vcam_controls(&mut self, ui: &mut egui::Ui, cam_id: &str) {
        ui.label(egui::RichText::new("Nom de la caméra").font(FontId::proportional(12.0)).color(INK_2));
        let edit = ui.add(egui::TextEdit::singleline(&mut self.vcam_name_draft).desired_width(f32::INFINITY));
        if edit.lost_focus() {
            self.vcam_name_draft = clean_vcam_name(&self.vcam_name_draft);
            let changed = {
                let mut settings = self.state.settings.lock().unwrap();
                let changed = settings.vcam_name != self.vcam_name_draft;
                settings.vcam_name = self.vcam_name_draft.clone();
                changed
            };
            if changed {
                #[cfg(target_os = "windows")]
                if let Err(e) = vcam_sink::windows::set_camera_name(&self.vcam_name_draft) {
                    tracing::error!("Nom de la caméra non appliqué : {e}");
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            let _ = cam_id;
            hint(ui, "Relancez Discord, OBS ou Zoom pour voir un nouveau nom.");
        }

        #[cfg(target_os = "linux")]
        self.linux_output(ui, cam_id);

        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let _ = cam_id;
    }

    #[cfg(target_os = "linux")]
    fn linux_output(&mut self, ui: &mut egui::Ui, cam_id: &str) {
        let outputs: Vec<_> = self
            .state
            .available_vcam_devices
            .lock()
            .unwrap()
            .iter()
            .filter(|d| d.is_loopback)
            .cloned()
            .collect();

        let (mut selected, on_air) = match self.state.cameras.lock().unwrap().get(cam_id) {
            Some(cam) => (cam.selected_vcam_device.clone(), cam.vcam_enabled),
            None => return,
        };
        let name_of = |path: &str| outputs.iter().find(|d| d.path == path).map(|d| d.card_label.clone());

        ui.add_space(8.0);
        ui.label(egui::RichText::new("Sortie").font(FontId::proportional(12.0)).color(INK_2));
        let before = selected.clone();
        ui.horizontal(|ui| {
            // Changer de sortie en pleine diffusion couperait l'image
            ui.add_enabled_ui(!on_air, |ui| {
                let label = match name_of(&selected) {
                    Some(name) => format!("{name} ({selected})"),
                    None => format!("{selected} (absente)"),
                };
                egui::ComboBox::from_id_salt("vcam_output").selected_text(label).show_ui(ui, |ui| {
                    for d in &outputs {
                        ui.selectable_value(&mut selected, d.path.clone(), format!("{} ({})", d.card_label, d.path));
                    }
                });
            });
            if ui.button("Actualiser").clicked() {
                *self.state.available_vcam_devices.lock().unwrap() = vcam_sink::linux::scan_loopback_devices();
            }
        });
        if selected != before {
            self.state.settings.lock().unwrap().vcam_output = Some(selected.clone());
            for cam in self.state.cameras.lock().unwrap().values_mut().filter(|c| !c.vcam_enabled) {
                cam.selected_vcam_device = selected.clone();
            }
        }

        let wanted = self.state.settings.lock().unwrap().vcam_name.clone();
        let actual = name_of(&selected);
        if actual.as_deref() != Some(wanted.as_str()) {
            ui.add_space(6.0);
            hint(
                ui,
                match actual {
                    Some(_) => "Linux garde l'ancien nom. Fermez les logiciels qui utilisent la caméra, puis lancez cette commande dans un terminal.",
                    None => "Aucune caméra virtuelle ici. Installez v4l2loopback, puis lancez cette commande dans un terminal.",
                },
            );
            if ui.button("Copier la commande").clicked() {
                ui.ctx().copy_text(vcam_sink::linux::setup_command(&wanted, &selected));
            }
        }
    }
}

impl DesktopStudioApp {
    /// Téléphones autorisés à se connecter avec l'app.
    fn paired_phones(&self, ui: &mut egui::Ui) {
        let mut settings = self.state.settings.lock().unwrap();
        if settings.paired_phones.is_empty() {
            return;
        }
        ui.add_space(12.0);
        ui.separator();
        ui.label(egui::RichText::new("Téléphones associés").font(FontId::proportional(12.0)).color(INK_2));
        let mut forgotten = None;
        for (id, phone) in &settings.paired_phones {
            ui.horizontal(|ui| {
                ui.label(&phone.name);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Oublier").clicked() {
                        forgotten = Some(id.clone());
                    }
                });
            });
        }
        if let Some(id) = forgotten {
            settings.paired_phones.remove(&id);
        }
    }
}

/// Visage suivi dans l'image affichée : centre et taille, entre 0 et 1.
fn face_on_screen(cam: &ConnectedCamera) -> Option<(f32, f32, f32, f32)> {
    let face = cam.head_tracker.latest_metrics;
    if !cam.face_tracking.enabled || !face.detected {
        return None;
    }
    let (x, y) = cam.last_view.to_output(face.center_x, face.center_y, cam.mirror_h, cam.mirror_v);
    Some((x, y, face.width * cam.last_view.zoom, face.height * cam.last_view.zoom))
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(FontId::proportional(11.5)).color(INK_3));
}

impl eframe::App for DesktopStudioApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl DesktopStudioApp {
    fn draw(&mut self, ui: &mut egui::Ui) {
        ui.ctx().request_repaint();
        apply_editorial_theme(ui.ctx());

        // Lecture des états globaux
        let cams_map = self.state.cameras.lock().unwrap();
        let cam_count = cams_map.len();
        let mut pgm_id = self.state.selected_device_id.lock().unwrap().clone();
        if pgm_id.is_none() && cam_count > 0 {
            if let Some(first_key) = cams_map.keys().next() {
                pgm_id = Some(first_key.clone());
                *self.state.selected_device_id.lock().unwrap() = Some(first_key.clone());
            }
        }
        let is_any_on_air = cams_map.values().any(|c| c.vcam_enabled);
        let bandwidth_kbps = *self.state.total_bandwidth_kbps.lock().unwrap();
        let is_mdns = *self.state.is_mdns_active.lock().unwrap();
        let server_ip = self.state.server_ip.lock().unwrap().clone();
        let control_port = self.state.server_web_port;
        drop(cams_map);

        // ====================================================================
        // 1. BARRE SUPÉRIEURE FLOTTANTE (Navigation épurée en pilule)
        // ====================================================================
        Panel::top("top_editorial_nav").show(ui, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                // Logo & Titre calme
                ui.horizontal(|ui| {
                    let dot_color = if is_any_on_air {
                        LIVE_RED
                    } else if cam_count > 0 && is_mdns {
                        READY_GREEN
                    } else {
                        INK_3
                    };
                    let (dot_rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot_rect.center(), 4.0, dot_color);

                    ui.label(
                        egui::RichText::new("OpenCam")
                            .font(FontId::proportional(16.0))
                            .strong()
                            .color(INK),
                    );

                    if is_any_on_air {
                        ui.label(
                            egui::RichText::new("· EN DIRECT")
                                .font(FontId::proportional(11.5))
                                .strong()
                                .color(LIVE_RED),
                        );
                    }
                });

                ui.add_space(20.0);

                // Sélecteur de caméras au centre (pilule blanche unifiée)
                let cams_list = {
                    let cams = self.state.cameras.lock().unwrap();
                    let mut list = cams.keys().cloned().collect::<Vec<_>>();
                    list.sort();
                    list
                };

                if !cams_list.is_empty() {
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(CornerRadius::same(255))
                        .inner_margin(Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for (idx, dev_id) in cams_list.iter().enumerate() {
                                    let is_pgm = pgm_id.as_deref() == Some(dev_id.as_str());
                                    let cam_name = {
                                        let cams = self.state.cameras.lock().unwrap();
                                        cams.get(dev_id)
                                            .map(|c| c.device_info.device_name.clone())
                                            .unwrap_or_else(|| format!("Cam {}", idx + 1))
                                    };

                                    let label = if is_pgm {
                                        format!("● {}", cam_name)
                                    } else {
                                        cam_name
                                    };

                                    let btn = egui::Button::new(
                                        egui::RichText::new(label)
                                            .font(FontId::proportional(12.5))
                                            .color(if is_pgm { CARD } else { INK }),
                                    )
                                    .fill(if is_pgm { INK } else { Color32::TRANSPARENT })
                                    .stroke(Stroke::NONE)
                                    .corner_radius(CornerRadius::same(255));

                                    if ui.add(btn).clicked() && !is_pgm {
                                        let prev_id = pgm_id.clone();
                                        {
                                            let mut cams = self.state.cameras.lock().unwrap();
                                            let mut transfer_device: Option<String> = None;
                                            if let Some(ref pid) = prev_id {
                                                if let Some(prev_cam) = cams.get_mut(pid) {
                                                    if prev_cam.vcam_enabled {
                                                        transfer_device = Some(prev_cam.selected_vcam_device.clone());
                                                        if let Some(ref mut sink) = prev_cam.vcam_sink {
                                                            let _ = sink.close();
                                                        }
                                                        prev_cam.vcam_sink = None;
                                                        prev_cam.vcam_enabled = false;
                                                    }
                                                }
                                            }
                                            if let Some(vcam_dev) = transfer_device {
                                                if let Some(new_cam) = cams.get_mut(dev_id) {
                                                    let mut sink = create_default_sink();
                                                    let config = VcamConfig {
                                                        device_path: vcam_dev.clone(),
                                                        width: new_cam.frame_width.max(1),
                                                        height: new_cam.frame_height.max(1),
                                                        fps: 30,
                                                        format: core_protocol::PixelFormat::YUYV,
                                                    };
                                                    if sink.open(config).is_ok() {
                                                        new_cam.selected_vcam_device = vcam_dev;
                                                        new_cam.vcam_sink = Some(sink);
                                                        new_cam.vcam_enabled = true;
                                                    }
                                                }
                                            }
                                        }
                                        *self.state.selected_device_id.lock().unwrap() =
                                            Some(dev_id.clone());
                                        pgm_id = Some(dev_id.clone());
                                    }
                                }
                            });
                        });
                } else {
                    ui.label(
                        egui::RichText::new("En attente d'un smartphone sur le réseau Wi-Fi...")
                            .font(FontId::proportional(12.5))
                            .color(INK_3),
                    );
                }

                // Côté droit : Action principale (Pilule noire / Arrêter)
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(ref dev_id) = pgm_id {
                        let mut cams = self.state.cameras.lock().unwrap();
                        if let Some(cam) = cams.get_mut(dev_id) {
                            let vcam_on = cam.vcam_enabled;
                            let (label, fill_color, text_color) = if vcam_on {
                                ("■  Arrêter la diffusion", LIVE_RED, Color32::WHITE)
                            } else {
                                ("Diffuser vers la webcam", INK, CARD)
                            };

                            let main_btn = egui::Button::new(
                                egui::RichText::new(label)
                                    .font(FontId::proportional(13.0))
                                    .strong()
                                    .color(text_color),
                            )
                            .fill(fill_color)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(255));

                            if ui.add(main_btn).clicked() {
                                if vcam_on {
                                    if let Some(ref mut sink) = cam.vcam_sink {
                                        let _ = sink.close();
                                    }
                                    cam.vcam_enabled = false;
                                } else {
                                    let mut sink = create_default_sink();
                                    let config = VcamConfig {
                                        device_path: cam.selected_vcam_device.clone(),
                                        width: cam.frame_width,
                                        height: cam.frame_height,
                                        fps: 30,
                                        format: core_protocol::PixelFormat::YUYV,
                                    };
                                    if sink.open(config).is_ok() {
                                        cam.vcam_sink = Some(sink);
                                        cam.vcam_enabled = true;
                                    }
                                }
                            }
                        }
                    }

                    // Bouton QR Code Sans Application (iOS / Android sans installation)
                    let qr_btn = egui::Button::new(
                        egui::RichText::new("Connecter un téléphone")
                            .font(FontId::proportional(12.5))
                            .color(INK),
                    )
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE))
                    .corner_radius(CornerRadius::same(255));

                    if ui.add(qr_btn).clicked() {
                        let mut show = self.state.show_qr_modal.lock().unwrap();
                        *show = !*show;
                    }

                    // Toggles discrets
                    let mut settings = self.state.settings.lock().unwrap();
                    ui.toggle_value(&mut settings.show_face_frame, "Cadre du visage");
                });
            });
            ui.add_space(8.0);
        });

        // ====================================================================
        // 2. BARRE D'ÉTAT INFÉRIEURE (Sobre, typographie humaniste)
        // ====================================================================
        Panel::bottom("bottom_editorial_status").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Réseau : {}:{}", server_ip, control_port))
                        .font(FontId::proportional(11.5))
                        .color(INK_3),
                );

                ui.separator();

                if let Some(ref dev_id) = pgm_id {
                    let cams = self.state.cameras.lock().unwrap();
                    if let Some(cam) = cams.get(dev_id) {
                        let fps = if cam.last_frame_time.elapsed().as_secs_f32() > 1.5 {
                            0.0
                        } else {
                            cam.latest_stats.as_ref().map(|s| s.fps).unwrap_or(30.0)
                        };

                        ui.label(
                            egui::RichText::new(format!(
                                "{}×{} @ {:.0} fps",
                                cam.frame_width, cam.frame_height, fps
                            ))
                            .font(FontId::proportional(11.5))
                            .color(INK_2),
                        );

                        ui.separator();

                        ui.label(
                            egui::RichText::new(format!("Sortie : {}", cam.selected_vcam_device))
                                .font(FontId::proportional(11.5))
                                .color(if cam.vcam_enabled { LIVE_RED } else { INK_3 }),
                        );
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("Débit : {:.1} Mbit/s", bandwidth_kbps / 1000.0))
                            .font(FontId::proportional(11.5))
                            .color(INK_3),
                    );
                });
            });
            ui.add_space(6.0);
        });

        // ====================================================================
        // 3. PANNEAU DE CONTRÔLE LATÉRAL (Cartes Bento blanches épurées)
        // ====================================================================
        Panel::right("right_bento_panel")
            .default_size(340.0)
            .min_size(300.0)
            .show(ui, |ui| {
                ui.add_space(12.0);

                if let Some(ref dev_id) = pgm_id {
                    let mut cams = self.state.cameras.lock().unwrap();
                    if let Some(cam) = cams.get_mut(dev_id) {
                        // Titre du smartphone
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(&cam.device_info.device_name)
                                    .font(FontId::proportional(16.0))
                                    .strong()
                                    .color(INK),
                            );
                            ui.label(
                                egui::RichText::new(format!("({})", cam.device_info.os))
                                    .font(FontId::proportional(12.0))
                                    .color(INK_3),
                            );
                        });

                        ui.add_space(10.0);

                        // ----------------------------------------------------
                        // CARTE 1 : CADRAGE & SUIVI DU VISAGE (Center Stage)
                        // ----------------------------------------------------
                        egui::Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(18))
                            .inner_margin(Margin::same(16))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Cadrage intelligent")
                                            .font(FontId::proportional(13.5))
                                            .strong()
                                            .color(INK),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let mut active = cam.face_tracking.enabled;
                                            let label = if active { "Activé" } else { "Désactivé" };
                                            if ui
                                                .toggle_value(
                                                    &mut active,
                                                    label,
                                                )
                                                .changed()
                                            {
                                                cam.face_tracking.enabled = active;
                                                cam.send_command(ControlCommand::SetFaceTracking(
                                                    cam.face_tracking.clone(),
                                                ));
                                            }
                                        },
                                    );
                                });

                                if cam.face_tracking.enabled {
                                    ui.add_space(10.0);

                                    let mut auto_zoom = cam.face_tracking.auto_zoom;
                                    if ui
                                        .checkbox(&mut auto_zoom, "Auto-zoom selon la distance")
                                        .changed()
                                    {
                                        cam.face_tracking.auto_zoom = auto_zoom;
                                        cam.send_command(ControlCommand::SetFaceTracking(
                                            cam.face_tracking.clone(),
                                        ));
                                    }

                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new("Type de plan :")
                                            .font(FontId::proportional(11.5))
                                            .color(INK_2),
                                    );

                                    ui.horizontal(|ui| {
                                        let modes = [
                                            (FramingMode::HeadAndShoulders, "Visage"),
                                            (FramingMode::Torso, "Buste"),
                                            (FramingMode::GroupWide, "Large"),
                                        ];

                                        for (mode, label) in modes {
                                            let is_sel = cam.face_tracking.framing_mode == mode;
                                            let btn = egui::Button::new(
                                                egui::RichText::new(label)
                                                    .font(FontId::proportional(12.0))
                                                    .color(if is_sel { CARD } else { INK }),
                                            )
                                            .fill(if is_sel { INK } else { PAPER_SUB })
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(255));

                                            if ui.add(btn).clicked() && !is_sel {
                                                cam.face_tracking.framing_mode = mode;
                                                cam.send_command(ControlCommand::SetFaceTracking(
                                                    cam.face_tracking.clone(),
                                                ));
                                            }
                                        }
                                    });

                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new("Souplesse du suivi :")
                                            .font(FontId::proportional(11.5))
                                            .color(INK_2),
                                    );
                                    let mut smooth = cam.face_tracking.smoothness;
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut smooth, 0.05..=0.50)
                                                .show_value(false)
                                                .step_by(0.01),
                                        )
                                        .changed()
                                    {
                                        cam.face_tracking.smoothness = smooth;
                                        cam.send_command(ControlCommand::SetFaceTracking(
                                            cam.face_tracking.clone(),
                                        ));
                                    }
                                } else {
                                    ui.add_space(6.0);
                                    ui.label(
                                        egui::RichText::new(
                                            "Suit automatiquement votre visage et ajuste le zoom.",
                                        )
                                        .font(FontId::proportional(11.5))
                                        .color(INK_3),
                                    );
                                }
                            });

                        ui.add_space(10.0);

                        // ----------------------------------------------------
                        // CARTE 2 : OPTIQUE & POSITIONNEMENT
                        // ----------------------------------------------------
                        egui::Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(18))
                            .inner_margin(Margin::same(16))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("Optique")
                                        .font(FontId::proportional(13.5))
                                        .strong()
                                        .color(INK),
                                );
                                ui.add_space(10.0);

                                // Choix du capteur
                                if !cam.capabilities.cameras.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        for c in &cam.capabilities.cameras {
                                            let is_sel = cam.selected_camera_id == c.id;
                                            let btn = egui::Button::new(
                                                egui::RichText::new(&c.name)
                                                    .font(FontId::proportional(11.5))
                                                    .color(if is_sel { CARD } else { INK }),
                                            )
                                            .fill(if is_sel { INK } else { PAPER_SUB })
                                            .stroke(Stroke::NONE)
                                            .corner_radius(CornerRadius::same(255));

                                            if ui.add(btn).clicked() && !is_sel {
                                                cam.selected_camera_id = c.id.clone();
                                                cam.send_command(ControlCommand::SelectCamera {
                                                    camera_id: c.id.clone(),
                                                });
                                            }
                                        }
                                    });
                                    ui.add_space(8.0);
                                }

                                // Zoom
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("Zoom : {:.1}×", cam.zoom))
                                            .font(FontId::proportional(12.0))
                                            .color(INK_2),
                                    );
                                });

                                let mut zoom = cam.zoom;
                                if ui
                                    .add(
                                        egui::Slider::new(&mut zoom, 1.0..=8.0)
                                            .show_value(false)
                                            .step_by(0.1),
                                    )
                                    .changed()
                                {
                                    cam.zoom = zoom;
                                    cam.send_command(ControlCommand::SetZoom { factor: zoom });
                                }

                                ui.horizontal(|ui| {
                                    for &p in &[1.0, 1.5, 2.0, 3.0] {
                                        let is_p = (cam.zoom - p).abs() < 0.05;
                                        if ui.selectable_label(is_p, format!("{:.1}×", p)).clicked()
                                            && !is_p
                                        {
                                            cam.zoom = p;
                                            cam.send_command(ControlCommand::SetZoom { factor: p });
                                        }
                                    }
                                });

                                ui.add_space(10.0);

                                // Géométrie
                                ui.horizontal(|ui| {
                                    let mut mh = cam.mirror_h;
                                    if ui.checkbox(&mut mh, "Miroir").changed() {
                                        cam.mirror_h = mh;
                                        cam.send_command(ControlCommand::SetMirror {
                                            horizontal: cam.mirror_h,
                                            vertical: cam.mirror_v,
                                        });
                                    }

                                    let mut torch = cam.torch_enabled;
                                    if ui.checkbox(&mut torch, "Torche").changed() {
                                        cam.torch_enabled = torch;
                                        cam.send_command(ControlCommand::SetTorch {
                                            enabled: torch,
                                        });
                                    }
                                });

                                ui.horizontal(|ui| {
                                    for &orient in &[
                                        Orientation::Deg0,
                                        Orientation::Deg90,
                                        Orientation::Deg180,
                                        Orientation::Deg270,
                                    ] {
                                        let is_active = cam.orientation == orient;
                                        if ui
                                            .selectable_label(
                                                is_active,
                                                format!("{}°", orient.as_degrees()),
                                            )
                                            .clicked()
                                        {
                                            cam.orientation = orient;
                                            cam.send_command(ControlCommand::SetOrientation {
                                                orientation: orient,
                                            });
                                        }
                                    }
                                });
                            });

                        ui.add_space(10.0);

                        // ----------------------------------------------------
                        // CARTE 3 : SORTIE WEBCAM VIRTUELLE
                        // ----------------------------------------------------
                        drop(cams);
                        egui::Frame::new()
                            .fill(CARD)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(18))
                            .inner_margin(Margin::same(16))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("Caméra virtuelle")
                                        .font(FontId::proportional(13.5))
                                        .strong()
                                        .color(INK),
                                );
                                ui.add_space(8.0);
                                self.vcam_controls(ui, dev_id);
                            });
                    }
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        ui.label(
                            egui::RichText::new("Aucun smartphone")
                                .font(FontId::proportional(15.0))
                                .strong()
                                .color(INK_2),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(
                                "Ouvrez l'application OpenCam sur votre téléphone pour le connecter.",
                            )
                            .font(FontId::proportional(12.0))
                            .color(INK_3),
                        );
                    });
                }
            });

        // ====================================================================
        // 4. ZONE CENTRALE : LE HUBLOT VIDÉO (Inspiration « Railroad »)
        // ====================================================================
        egui::CentralPanel::default().show(ui, |ui| {
            let pgm_cam_data = {
                let cams = self.state.cameras.lock().unwrap();
                if let Some(ref dev_id) = pgm_id {
                    cams.get(dev_id).map(|c| {
                        (
                            dev_id.clone(),
                            c.device_info.device_name.clone(),
                            c.frame_width,
                            c.frame_height,
                            c.latest_rgba_frame.clone().map(|f| (f, c.preview_size)),
                            face_on_screen(c),
                            c.latest_stats.as_ref().map(|s| s.fps).unwrap_or(0.0),
                            c.vcam_enabled,
                            c.selected_vcam_device.clone(),
                        )
                    })
                } else {
                    None
                }
            };

            match pgm_cam_data {
                None => {
                    // Écran d'accueil avec QR Code direct (Zéro installation requise)
                    let mobile_url = crate::pairing::web_address(&self.state);
                    let qr_url = crate::pairing::connection_url(&self.state);

                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            egui::Frame::new()
                                .fill(CARD)
                                .stroke(Stroke::new(1.0, LINE))
                                .corner_radius(CornerRadius::same(24))
                                .inner_margin(Margin::same(28))
                                .show(ui, |ui| {
                                    ui.set_max_width(460.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            egui::RichText::new("Connecter un smartphone")
                                                .font(FontId::proportional(20.0))
                                                .strong()
                                                .color(INK),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Dans l'app OpenCam, touchez « Ajouter un PC » et visez ce code. Sans l'app, visez-le avec l'appareil photo.",
                                            )
                                            .font(FontId::proportional(13.0))
                                            .color(INK_2),
                                        );
                                        ui.add_space(16.0);

                                        // QR Code haute résolution avec bordure contrastée
                                        if let Some(qr_tex) = generate_qr_texture(ui.ctx(), &qr_url) {
                                            ui.image((qr_tex.id(), vec2(190.0, 190.0)));
                                        }

                                        ui.add_space(14.0);
                                        egui::Frame::new()
                                            .fill(PAPER)
                                            .stroke(Stroke::new(1.0, LINE))
                                            .corner_radius(CornerRadius::same(8))
                                            .inner_margin(Margin::symmetric(14, 8))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new(&mobile_url)
                                                        .font(FontId::monospace(13.0))
                                                        .strong()
                                                        .color(INK),
                                                );
                                            });

                                        ui.add_space(12.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Le téléphone et le PC doivent être sur le même réseau.\nSur Android, si le navigateur bloque la caméra, utilisez l'app ou Firefox.",
                                            )
                                            .font(FontId::proportional(12.0))
                                            .color(INK_3),
                                        );
                                    });
                                });
                        });
                    });
                }
                Some((
                    dev_id,
                    dev_name,
                    width,
                    height,
                    maybe_frame,
                    face_rect,
                    fps,
                    vcam_on,
                    vcam_device,
                )) => {
                    let avail = ui.available_size();
                    // Proportions de l'image : un téléphone tenu droit donne une image verticale
                    let aspect_ratio = width.max(1) as f32 / height.max(1) as f32;
                    let target_w = (avail.x - 36.0).max(160.0);
                    let target_h = (target_w / aspect_ratio).min((avail.y - 36.0).max(90.0));
                    let final_w = target_h * aspect_ratio;

                    ui.vertical_centered(|ui| {
                        ui.add_space(10.0);

                        // Conteneur hublot à coins très arrondis (24px)
                        egui::Frame::new()
                            .fill(CANVAS_DARK)
                            .stroke(Stroke::new(1.0, if vcam_on { LIVE_RED } else { LINE }))
                            .corner_radius(CornerRadius::same(24))
                            .show(ui, |ui| {
                                let (screen_rect, _) = ui.allocate_exact_size(
                                    vec2(final_w, target_h),
                                    egui::Sense::hover(),
                                );

                                // Rendu de la texture vidéo
                                if let Some((frame_data, (preview_w, preview_h))) = maybe_frame {
                                    let color_image = ColorImage::from_rgba_unmultiplied(
                                        [preview_w as usize, preview_h as usize],
                                        &frame_data,
                                    );

                                    let ctx = ui.ctx();
                                    let texture =
                                        self.textures.entry(dev_id.clone()).or_insert_with(|| {
                                            ctx.load_texture(
                                                &dev_id,
                                                ImageData::Color(Arc::new(color_image.clone())),
                                                TextureOptions::LINEAR,
                                            )
                                        });

                                    texture.set(
                                        ImageData::Color(Arc::new(color_image)),
                                        TextureOptions::LINEAR,
                                    );

                                    let painter = ui.painter().with_clip_rect(screen_rect);
                                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                                    painter.image(texture.id(), screen_rect, uv, Color32::WHITE);
                                } else {
                                    let painter = ui.painter().with_clip_rect(screen_rect);
                                    painter.rect_filled(
                                        screen_rect,
                                        CornerRadius::same(24),
                                        CANVAS_DARK,
                                    );
                                    painter.text(
                                        screen_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        "Réception du flux...",
                                        FontId::proportional(13.0),
                                        Color32::from_rgb(180, 180, 180),
                                    );
                                }

                                let painter = ui.painter().with_clip_rect(screen_rect);

                                // Pilule en verre en haut à gauche
                                let tag_text = if vcam_on {
                                    format!("● En direct · {}", vcam_device)
                                } else {
                                    dev_name
                                };
                                let top_left_rect = Rect::from_min_size(
                                    pos2(screen_rect.min.x + 16.0, screen_rect.min.y + 16.0),
                                    vec2(180.0, 26.0),
                                );
                                painter.rect_filled(
                                    top_left_rect,
                                    CornerRadius::same(255),
                                    Color32::from_rgba_unmultiplied(20, 20, 22, 180),
                                );
                                painter.text(
                                    top_left_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    tag_text,
                                    FontId::proportional(11.5),
                                    Color32::WHITE,
                                );

                                // Pilule en verre en bas à droite (format / latence)
                                let bottom_right_rect = Rect::from_min_size(
                                    pos2(screen_rect.max.x - 140.0, screen_rect.max.y - 42.0),
                                    vec2(124.0, 26.0),
                                );
                                painter.rect_filled(
                                    bottom_right_rect,
                                    CornerRadius::same(255),
                                    Color32::from_rgba_unmultiplied(20, 20, 22, 180),
                                );
                                painter.text(
                                    bottom_right_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    format!("{}p · {:.0} fps", height, fps),
                                    FontId::proportional(11.5),
                                    Color32::WHITE,
                                );

                                // Viseur photographique réel basé sur la détection de visage
                                let show_frame = self.state.settings.lock().unwrap().show_face_frame;
                                if let (true, Some((track_x, track_y, track_w, track_h))) = (show_frame, face_rect) {
                                    let box_min_x = screen_rect.min.x
                                        + (track_x - track_w / 2.0) * screen_rect.width();
                                    let box_max_x = screen_rect.min.x
                                        + (track_x + track_w / 2.0) * screen_rect.width();
                                    let box_min_y = screen_rect.min.y
                                        + (track_y - track_h / 2.0) * screen_rect.height();
                                    let box_max_y = screen_rect.min.y
                                        + (track_y + track_h / 2.0) * screen_rect.height();

                                    let r_stroke = Stroke::new(
                                        1.5,
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 180),
                                    );
                                    let cl = 14.0;

                                    // 4 angles discrets
                                    painter.line_segment(
                                        [
                                            pos2(box_min_x, box_min_y),
                                            pos2(box_min_x + cl, box_min_y),
                                        ],
                                        r_stroke,
                                    );
                                    painter.line_segment(
                                        [
                                            pos2(box_min_x, box_min_y),
                                            pos2(box_min_x, box_min_y + cl),
                                        ],
                                        r_stroke,
                                    );

                                    painter.line_segment(
                                        [
                                            pos2(box_max_x, box_min_y),
                                            pos2(box_max_x - cl, box_min_y),
                                        ],
                                        r_stroke,
                                    );
                                    painter.line_segment(
                                        [
                                            pos2(box_max_x, box_min_y),
                                            pos2(box_max_x, box_min_y + cl),
                                        ],
                                        r_stroke,
                                    );

                                    painter.line_segment(
                                        [
                                            pos2(box_min_x, box_max_y),
                                            pos2(box_min_x + cl, box_max_y),
                                        ],
                                        r_stroke,
                                    );
                                    painter.line_segment(
                                        [
                                            pos2(box_min_x, box_max_y),
                                            pos2(box_min_x, box_max_y - cl),
                                        ],
                                        r_stroke,
                                    );

                                    painter.line_segment(
                                        [
                                            pos2(box_max_x, box_max_y),
                                            pos2(box_max_x - cl, box_max_y),
                                        ],
                                        r_stroke,
                                    );
                                    painter.line_segment(
                                        [
                                            pos2(box_max_x, box_max_y),
                                            pos2(box_max_x, box_max_y - cl),
                                        ],
                                        r_stroke,
                                    );
                                }
                            });
                    });
                }
            }
        });

        // Modal QR Code accessible à tout moment via le bouton du bandeau supérieur
        let mut show_qr = *self.state.show_qr_modal.lock().unwrap();
        if show_qr {
            let mobile_url = crate::pairing::web_address(&self.state);
                    let qr_url = crate::pairing::connection_url(&self.state);

            egui::Window::new("Connecter un smartphone")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .fixed_size([420.0, 480.0])
                .open(&mut show_qr)
                .show(ui.ctx(), |ui| {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new("Scannez pour diffuser")
                                .font(FontId::proportional(18.0))
                                .strong()
                                .color(INK),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("Dans l'app OpenCam, touchez « Ajouter un PC » et visez ce code. Sans l'app, visez-le avec l'appareil photo : la page web s'ouvre.")
                                .font(FontId::proportional(12.5))
                                .color(INK_2),
                        );
                        ui.add_space(16.0);

                        if let Some(qr_tex) = generate_qr_texture(ui.ctx(), &qr_url) {
                            ui.image((qr_tex.id(), vec2(200.0, 200.0)));
                        }

                        ui.add_space(14.0);
                        egui::Frame::new()
                            .fill(PAPER)
                            .stroke(Stroke::new(1.0, LINE))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(14, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&mobile_url)
                                        .font(FontId::monospace(13.0))
                                        .strong()
                                        .color(INK),
                                );
                            });

                        ui.add_space(12.0);
                        ui.label(
                            egui::RichText::new("Le téléphone et le PC doivent être sur le même réseau.")
                                .font(FontId::proportional(12.0))
                                .color(INK_3),
                        );
                    });
                    self.paired_phones(ui);
                });
            *self.state.show_qr_modal.lock().unwrap() = show_qr;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{ingest_frame, tests::state_with_camera};

    /// Dessine quelques images sans écran. Un verrou pris deux fois bloquerait ici.
    fn draw(state: &AppState) -> String {
        let mut app = DesktopStudioApp::new(state.clone());
        let ctx = egui::Context::default();
        let mut texts = String::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 1400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| app.draw(ui));
            output.textures_delta.clear();
            texts.clear();
            for shape in &output.shapes {
                collect_text(&shape.shape, &mut texts);
            }
        }
        texts
    }

    fn collect_text(shape: &egui::Shape, out: &mut String) {
        match shape {
            egui::Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(list) => list.iter().for_each(|s| collect_text(s, out)),
            _ => {}
        }
    }

    #[test]
    fn the_interface_draws_with_and_without_a_phone() {
        assert!(draw(&AppState::default()).contains("Aucun smartphone"));

        let state = state_with_camera();
        state.settings.lock().unwrap().vcam_name = "Salon".into();
        state.cameras.lock().unwrap().get_mut("a").unwrap().face_tracking.enabled = true;
        ingest_frame(&state, "a", vec![90; 64 * 36 * 4], 64, 36);
        *state.show_qr_modal.lock().unwrap() = true;
        let phone = crate::pairing::PairedPhone { name: "Pixel de test".into(), token_sha256: String::new() };
        state.settings.lock().unwrap().paired_phones.insert("tel".into(), phone);
        let texts = draw(&state);
        assert!(texts.contains("Pixel de test") && texts.contains("Oublier"), "{texts}");
        assert!(texts.contains("Nom de la caméra") && texts.contains("Salon"), "{texts}");
        #[cfg(target_os = "linux")]
        assert!(texts.contains("Sortie") && texts.contains("Copier la commande"), "{texts}");
    }
}
