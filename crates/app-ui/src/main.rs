#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod config_io;
mod console;
mod updater;

use audio_engine::config::WriterDevices;
use audio_engine::devices::select_matching_device;
use audio_engine::{
    enumerate_devices, AudioConfig, AudioDeviceInfo, AudioEngine, AudioFlow, DeviceMatch,
    DeviceRole, EngineStatus, RouteTarget, RouterState,
};
use console::{Console, COMPACT_SIZE};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, Pos2, RichText,
    Stroke, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};
use std::path::PathBuf;
use std::time::Duration;
use updater::{AutoUpdater, UpdateState, CURRENT_VERSION};

const SETTINGS_WIDTH: f32 = 480.0;
const SETTINGS_INITIAL_HEIGHT: f32 = 380.0;
const SCREEN_EDGE_MARGIN: f32 = 16.0;

// Refined Studio Obsidian Palette (strictly valid opaque / unmultiplied colors)
const BG_CANVAS: Color32 = Color32::from_rgb(16, 18, 24);
const BG_SURFACE: Color32 = Color32::from_rgb(24, 28, 37);
const BG_CONTROL: Color32 = Color32::from_rgb(33, 39, 52);
const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(44, 52, 68);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(46, 53, 68);
const BORDER_STRONG: Color32 = Color32::from_rgb(72, 83, 106);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(148, 163, 184);

const ACCENT_BLUE: Color32 = Color32::from_rgb(47, 107, 255);
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");

fn load_app_icon() -> Result<egui::IconData, String> {
    eframe::icon_data::from_png_bytes(APP_ICON_PNG).map_err(|e| e.to_string())
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    updater::cleanup_old_binary();

    let config_path = config_io::default_config_path();
    let (config, _) = config_io::load_or_default(&config_path);

    let mut viewport = ViewportBuilder::default()
        .with_title("VoiceTalk Router")
        .with_inner_size(COMPACT_SIZE)
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(false);

    if let Some(pos) = initial_top_right_pos() {
        viewport = viewport.with_position(pos);
    }

    if let Ok(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "voicetalk-router",
        options,
        Box::new(move |cc| {
            configure_fonts(&cc.egui_ctx);
            configure_visuals(&cc.egui_ctx);
            Ok(Box::new(RouterApp::new(config_path, config)))
        }),
    )
}

/// Loads Windows Korean system font (Malgun Gothic) so Korean labels render crisply.
fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\malgun.ttf",
        r"C:\Windows\Fonts\malgunbd.ttf",
        r"C:\Windows\Fonts\gulim.ttc",
    ];

    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("kr_system".to_owned(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "kr_system".to_owned());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("kr_system".to_owned());
            ctx.set_fonts(fonts);
            return;
        }
    }
}

fn configure_visuals(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.options_mut(|o| o.theme_preference = egui::ThemePreference::Dark);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CANVAS;
    visuals.window_fill = BG_SURFACE;
    visuals.extreme_bg_color = Color32::from_rgb(12, 14, 20);
    visuals.faint_bg_color = BG_SURFACE;
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 8],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(150),
    };
    visuals.window_corner_radius = CornerRadius::same(12);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = BG_CONTROL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);

    visuals.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);

    visuals.widgets.active.bg_fill = Color32::from_rgb(48, 56, 74);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(48, 56, 74);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(8);

    visuals.widgets.open.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.open.corner_radius = CornerRadius::same(8);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(47, 107, 255, 70);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_BLUE);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals.clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.combo_height = 220.0;
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.set_style(style);
}

struct RouterApp {
    engine: AudioEngine,
    updater: AutoUpdater,
    config_path: PathBuf,
    draft_config: AudioConfig,
    settings_open: bool,
    settings_height: f32,
    settings_work_area: Option<egui::Rect>,
    settings_initial_pos: Option<Pos2>,
    settings_feedback: Option<String>,
    capture_devices: Vec<AudioDeviceInfo>,
    render_devices: Vec<AudioDeviceInfo>,
    console: Console,
    update_restart_triggered: bool,
    initial_pos_applied: bool,
    applied_scale: f32,
}

impl RouterApp {
    fn new(config_path: PathBuf, config: AudioConfig) -> Self {
        let engine = AudioEngine::new(config.clone());
        engine.start();

        let updater = AutoUpdater::new();
        if config.update.enabled {
            updater.check_in_background(config.update.clone());
        }

        let capture_devices = enumerate_devices(AudioFlow::Capture).unwrap_or_default();
        let render_devices = enumerate_devices(AudioFlow::Render).unwrap_or_default();

        Self {
            engine,
            updater,
            config_path,
            draft_config: config,
            settings_open: false,
            settings_height: SETTINGS_INITIAL_HEIGHT,
            settings_work_area: None,
            settings_initial_pos: None,
            settings_feedback: None,
            capture_devices,
            render_devices,
            console: Console::default(),
            update_restart_triggered: false,
            initial_pos_applied: false,
            applied_scale: 0.0,
        }
    }

    fn is_broadcast_active(&self) -> bool {
        self.engine.state().route_target() == RouteTarget::MixerCh2
    }

    fn set_broadcast_active(&mut self, active: bool) {
        if self.is_broadcast_active() == active {
            return;
        }
        if active {
            let _ = self.engine.transition(RouterState::Ready);
            let _ = self.engine.transition(RouterState::OnAir);
        } else {
            match self.engine.state() {
                RouterState::OnAir => {
                    if let Ok(token) = self.engine.request_post_call_interlock() {
                        let _ = self.engine.confirm_post_call(token);
                    }
                }
                RouterState::Ready => {
                    let _ = self.engine.transition(RouterState::PreCall);
                }
                _ => {}
            }
        }
    }

    fn set_settings_open(&mut self, ctx: &egui::Context, open: bool) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        self.settings_feedback = None;
        if open {
            self.draft_config = self.engine.config().clone();
            self.refresh_devices();
            self.settings_height = SETTINGS_INITIAL_HEIGHT;
            let work = monitor_work_area_logical(ctx);
            self.settings_work_area = work;
            self.settings_initial_pos =
                work.map(|area| centered_popup_pos(area, SETTINGS_WIDTH, self.settings_height));
        }
    }

    fn refresh_devices(&mut self) {
        self.capture_devices = enumerate_devices(AudioFlow::Capture).unwrap_or_default();
        self.render_devices = enumerate_devices(AudioFlow::Render).unwrap_or_default();
    }

    /// Renders all settings sections without any scrollbar and returns the exact body height used.
    fn render_settings_body(
        &mut self,
        ui: &mut egui::Ui,
        status: &EngineStatus,
        update_state: &UpdateState,
    ) -> f32 {
        let start_y = ui.cursor().top();

        // Header
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("장치 설정")
                    .size(16.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new(format!("v{CURRENT_VERSION}"))
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("새로고침").size(12.0).color(TEXT_PRIMARY),
                        )
                        .fill(BG_CONTROL)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(7)),
                    )
                    .clicked()
                {
                    self.refresh_devices();
                }
            });
        });
        ui.add_space(6.0);

        let draft = &mut self.draft_config;
        let expected_sr = Some(draft.sample_rate);
        let mut separate_headset = draft.writer_devices.is_some();
        if ui
            .checkbox(
                &mut separate_headset,
                RichText::new("작가용 USB 헤드셋 별도 사용")
                    .size(12.5)
                    .color(TEXT_PRIMARY),
            )
            .changed()
        {
            draft.writer_devices = separate_headset.then(|| WriterDevices {
                capture: DeviceMatch::by_name(""),
                render: DeviceMatch::by_name(""),
            });
        }
        ui.add_space(4.0);

        let cap_list = &self.capture_devices;
        let ren_list = &self.render_devices;
        let device_group = &mut draft.devices;
        let map = &mut draft.channel_map;

        // Card 1: Audio Patch Panel
        egui::Frame::NONE
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                const LABEL_WIDTH: f32 = 82.0;
                const COLUMN_GAP: f32 = 8.0;
                let combo_w = ((ui.available_width() - LABEL_WIDTH - 2.0 * COLUMN_GAP) / 2.0)
                    .floor()
                    .max(120.0);
                egui::Grid::new("patch_panel")
                    .num_columns(3)
                    .min_col_width(0.0)
                    .min_row_height(30.0)
                    .spacing([COLUMN_GAP, 6.0])
                    .show(ui, |ui| {
                        settings_cell(ui, LABEL_WIDTH, "", TEXT_SECONDARY);
                        settings_cell(ui, combo_w, "입력", TEXT_SECONDARY);
                        settings_cell(ui, combo_w, "출력", TEXT_SECONDARY);
                        ui.end_row();

                        settings_cell(ui, LABEL_WIDTH, "작가 헤드셋", TEXT_PRIMARY);
                        if let Some(writer) = &mut draft.writer_devices {
                            device_combo(
                                ui,
                                "writer_capture",
                                &mut writer.capture,
                                cap_list,
                                None,
                                combo_w,
                            );
                            device_combo(
                                ui,
                                "writer_render",
                                &mut writer.render,
                                ren_list,
                                None,
                                combo_w,
                            );
                        } else {
                            settings_cell(ui, combo_w, "오디오카드 공용", TEXT_SECONDARY);
                            settings_cell(ui, combo_w, "오디오카드 공용", TEXT_SECONDARY);
                        }
                        ui.end_row();

                        settings_cell(ui, LABEL_WIDTH, "방송 믹서", TEXT_PRIMARY);
                        let mixer_input_changed = device_combo(
                            ui,
                            "scap_combo",
                            &mut device_group.scarlett_capture,
                            cap_list,
                            expected_sr,
                            combo_w,
                        );
                        let mixer_output_changed = device_combo(
                            ui,
                            "sren_combo",
                            &mut device_group.scarlett_render,
                            ren_list,
                            expected_sr,
                            combo_w,
                        );
                        ui.end_row();

                        let in_count = selected_channel_count(
                            &device_group.scarlett_capture,
                            cap_list,
                            DeviceRole::ScarlettCapture,
                        );
                        let out_count = selected_channel_count(
                            &device_group.scarlett_render,
                            ren_list,
                            DeviceRole::ScarlettRender,
                        );
                        if mixer_input_changed && map.mixer_in_ch >= in_count {
                            map.mixer_in_ch = 0;
                        }
                        if mixer_output_changed && map.mixer_out_ch >= out_count {
                            map.mixer_out_ch = 0;
                        }

                        settings_cell(ui, LABEL_WIDTH, "카카오톡", TEXT_PRIMARY);
                        device_combo(
                            ui,
                            "vcap_combo",
                            &mut device_group.virtual_capture,
                            cap_list,
                            expected_sr,
                            combo_w,
                        );
                        device_combo(
                            ui,
                            "vren_combo",
                            &mut device_group.virtual_render,
                            ren_list,
                            expected_sr,
                            combo_w,
                        );
                        ui.end_row();
                    });
            });

        ui.add_space(8.0);

        // Card 2: Channel Mapping (collapsible — expands popup window cleanly downward)
        let in_count = selected_channel_count(
            &device_group.scarlett_capture,
            cap_list,
            DeviceRole::ScarlettCapture,
        );
        let out_count = selected_channel_count(
            &device_group.scarlett_render,
            ren_list,
            DeviceRole::ScarlettRender,
        );
        settings_card(ui, |ui| {
            egui::CollapsingHeader::new(
                RichText::new("채널 매핑").size(12.5).strong().color(TEXT_PRIMARY),
            )
            .default_open(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                egui::Grid::new("channels")
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("믹서 N-1 입력").size(12.0).color(TEXT_SECONDARY));
                        channel_selector(ui, "mixer_in_ch", &mut map.mixer_in_ch, in_count);
                        ui.end_row();
                        ui.label(RichText::new("믹서로 출력").size(12.0).color(TEXT_SECONDARY));
                        channel_selector(ui, "mixer_out_ch", &mut map.mixer_out_ch, out_count);
                        ui.end_row();
                        if !separate_headset {
                            ui.label(RichText::new("작가 입력").size(12.0).color(TEXT_SECONDARY));
                            channel_selector(ui, "writer_in_ch", &mut map.writer_in_ch, in_count);
                            ui.end_row();
                            ui.label(RichText::new("작가 출력").size(12.0).color(TEXT_SECONDARY));
                            channel_selector(
                                ui,
                                "writer_out_ch",
                                &mut map.writer_out_ch,
                                out_count,
                            );
                            ui.end_row();
                        }
                    });
            });
        });

        ui.add_space(8.0);

        // Card 3: Auto-Update (collapsible)
        settings_card(ui, |ui| {
            egui::CollapsingHeader::new(
                RichText::new(format!("자동 업데이트 · v{CURRENT_VERSION}"))
                    .size(12.5)
                    .strong()
                    .color(TEXT_PRIMARY),
            )
            .default_open(false)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.checkbox(
                        &mut self.draft_config.update.enabled,
                        RichText::new("실행 시 자동 확인 및 적용")
                            .size(12.5)
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("지금 확인").size(11.5).color(TEXT_PRIMARY),
                                )
                                .fill(BG_CONTROL)
                                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                .corner_radius(CornerRadius::same(6)),
                            )
                            .clicked()
                        {
                            let mut check_cfg = self.draft_config.update.clone();
                            check_cfg.enabled = true;
                            self.updater.check_in_background(check_cfg);
                        }
                    });
                });

                let status_line = match update_state {
                    UpdateState::Idle => None,
                    UpdateState::Checking => {
                        Some(("최신 버전 확인 중...".to_string(), TEXT_SECONDARY))
                    }
                    UpdateState::UpToDate => Some((
                        format!("최신 버전입니다 (v{CURRENT_VERSION})"),
                        Color32::from_rgb(74, 222, 128),
                    )),
                    UpdateState::Downloading {
                        version,
                        downloaded,
                        total,
                    } => {
                        let pct = total
                            .filter(|&t| t > 0)
                            .map(|t| format!(" ({}%)", (*downloaded * 100 / t).min(100)))
                            .unwrap_or_default();
                        Some((
                            format!("{version} 다운로드 중{pct}..."),
                            Color32::from_rgb(147, 197, 253),
                        ))
                    }
                    UpdateState::ReadyToRestart { version, .. } => Some((
                        format!("{version} 설치 준비 완료 (자동 재실행)"),
                        Color32::from_rgb(74, 222, 128),
                    )),
                    UpdateState::AuthRequired => Some((
                        "릴리즈 저장소에 접근할 수 없습니다".to_string(),
                        Color32::from_rgb(250, 204, 21),
                    )),
                    UpdateState::Failed(msg) => {
                        Some((msg.clone(), Color32::from_rgb(252, 165, 165)))
                    }
                };
                if let Some((txt, col)) = status_line {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(txt).size(11.5).color(col)).wrap());
                }
            });
        });

        // Audio Engine Error Card (dynamically grows popup height when visible)
        if let EngineStatus::Error { error, .. } = status {
            ui.add_space(8.0);
            egui::Frame::NONE
                .fill(Color32::from_rgb(46, 20, 24))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(138, 42, 48)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{error}"))
                                .size(11.5)
                                .color(Color32::from_rgb(252, 165, 165)),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("재연결 시도")
                                    .size(11.5)
                                    .color(Color32::WHITE),
                            )
                            .fill(Color32::from_rgb(92, 34, 40))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(168, 56, 64)))
                            .corner_radius(CornerRadius::same(6)),
                        )
                        .clicked()
                    {
                        self.engine.retry_now();
                    }
                });
        }

        if let Some(msg) = &self.settings_feedback {
            ui.add_space(6.0);
            ui.add(
                egui::Label::new(
                    RichText::new(msg)
                        .size(11.5)
                        .color(Color32::from_rgb(252, 165, 165)),
                )
                .wrap(),
            );
        }

        (ui.cursor().top() - start_y).max(0.0)
    }

    fn render_settings_footer(&mut self, ui: &mut egui::Ui) -> bool {
        let save_w = ui.available_width();
        let save_btn = egui::Button::new(
            RichText::new("적용 및 저장")
                .size(14.0)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(ACCENT_BLUE)
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(147, 197, 253, 85),
        ))
        .corner_radius(CornerRadius::same(10))
        .min_size(Vec2::new(save_w, 40.0));

        if ui.add(save_btn).clicked() {
            match self.engine.apply_config(self.draft_config.clone()) {
                Ok(()) => match config_io::save_config(&self.config_path, &self.draft_config) {
                    Ok(()) => {
                        self.engine.retry_now();
                        if self.draft_config.update.enabled {
                            self.updater
                                .check_in_background(self.draft_config.update.clone());
                        }
                        return true;
                    }
                    Err(e) => {
                        self.settings_feedback = Some(e);
                    }
                },
                Err(e) => {
                    self.settings_feedback = Some(e.to_string());
                }
            }
        }
        false
    }

    fn show_settings_popup(
        &mut self,
        ctx: &egui::Context,
        status: &EngineStatus,
        update_state: &UpdateState,
    ) {
        let popup_id = ViewportId::from_hash_of("voicetalk_settings_popup");
        let mut builder = ViewportBuilder::default()
            .with_title("VoiceTalk Router — 설정")
            .with_inner_size([SETTINGS_WIDTH, self.settings_height])
            .with_min_inner_size([SETTINGS_WIDTH, 260.0])
            .with_resizable(false)
            .with_maximize_button(false);

        if let Some(pos) = self.settings_initial_pos {
            builder = builder.with_position(pos);
        }
        if let Ok(icon) = load_app_icon() {
            builder = builder.with_icon(icon);
        }

        let mut should_close = false;
        ctx.show_viewport_immediate(popup_id, builder, |popup_ctx, _class| {
            if popup_ctx.input(|i| i.viewport().close_requested())
                || popup_ctx.input(|i| i.key_pressed(egui::Key::Escape))
            {
                should_close = true;
            }

            let footer_resp = egui::TopBottomPanel::bottom("settings_popup_footer")
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    egui::Frame::NONE
                        .fill(BG_CANVAS)
                        .inner_margin(Margin {
                            left: 14,
                            right: 14,
                            top: 8,
                            bottom: 14,
                        }),
                )
                .show(popup_ctx, |ui| {
                    if self.render_settings_footer(ui) {
                        should_close = true;
                    }
                });

            let body_h = egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(BG_CANVAS)
                        .inner_margin(Margin {
                            left: 14,
                            right: 14,
                            top: 14,
                            bottom: 6,
                        }),
                )
                .show(popup_ctx, |ui| {
                    self.render_settings_body(ui, status, update_state)
                })
                .inner;

            // Dynamically resize popup height to fit all content cleanly with zero scrollbar,
            // and keep it centered on the monitor work area so it never clips off-screen.
            let work_area = self
                .settings_work_area
                .or_else(|| monitor_work_area_logical(popup_ctx));
            let max_h = work_area
                .map(|a| (a.height() - 60.0).max(400.0))
                .unwrap_or(920.0);
            let desired_h = (body_h + footer_resp.response.rect.height() + 26.0)
                .ceil()
                .clamp(280.0, max_h);

            if (desired_h - self.settings_height).abs() > 2.0 {
                self.settings_height = desired_h;
                popup_ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                    SETTINGS_WIDTH,
                    desired_h,
                )));
                if let Some(area) = work_area {
                    let pos = centered_popup_pos(area, SETTINGS_WIDTH, desired_h);
                    self.settings_initial_pos = Some(pos);
                    popup_ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                }
            }
        });

        if should_close {
            self.set_settings_open(ctx, false);
        }
    }
}

impl eframe::App for RouterApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let scale = ctx.pixels_per_point().max(0.5);
        if !self.initial_pos_applied {
            self.initial_pos_applied = true;
            self.applied_scale = scale;
            configure_borderless_top_right_window(ctx, frame);
        } else if (scale - self.applied_scale).abs() > 0.01 {
            self.applied_scale = scale;
            apply_rounded_window_region(frame, scale);
        }

        let status = self.engine.status();
        let update_state = self.updater.state();

        // Automatically apply downloaded update when safely off-air (never interrupt live broadcast).
        if !self.update_restart_triggered && !self.is_broadcast_active() {
            if let UpdateState::ReadyToRestart {
                ref staged_path, ..
            } = update_state
            {
                self.update_restart_triggered = true;
                self.engine.stop();
                match updater::apply_staged_update_and_restart(staged_path) {
                    Ok(()) => std::process::exit(0),
                    Err(err) => {
                        tracing::error!("Auto-update apply failed: {err}");
                        self.settings_feedback = Some(format!("자동 업데이트 적용 실패: {err}"));
                    }
                }
            }
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let active = self.is_broadcast_active();
                let action = self.console.paint(ui, active, self.settings_open);
                if action.close_app {
                    self.settings_open = false;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                if action.toggle_settings {
                    self.set_settings_open(ctx, !self.settings_open);
                    ctx.request_repaint();
                }
                if let Some(target_broadcast) = action.set_broadcast {
                    self.set_broadcast_active(target_broadcast);
                    ctx.request_repaint();
                }
            });

        if self.settings_open {
            self.show_settings_popup(ctx, &status, &update_state);
        }

        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.12, 0.12, 0.13, 1.0]
    }
}

fn top_right_panel_pos(work_area: egui::Rect) -> Pos2 {
    let x = (work_area.right() - COMPACT_SIZE[0] - SCREEN_EDGE_MARGIN).max(work_area.left());
    let y = work_area.top() + SCREEN_EDGE_MARGIN;
    Pos2::new(x.round(), y.round())
}

/// Best-effort initial top-right position in logical points (DPI-aware) to avoid startup flash.
fn initial_top_right_pos() -> Option<Pos2> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromPoint, ReleaseDC, LOGPIXELSX,
            MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
        };

        unsafe {
            let hdc = GetDC(None);
            let dpi = if !hdc.is_invalid() {
                let d = GetDeviceCaps(hdc, LOGPIXELSX);
                let _ = ReleaseDC(None, hdc);
                d.max(96)
            } else {
                96
            };
            let scale = (dpi as f32 / 96.0).max(0.5);

            let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let w = info.rcWork;
                let area = egui::Rect::from_min_max(
                    Pos2::new(w.left as f32 / scale, w.top as f32 / scale),
                    Pos2::new(w.right as f32 / scale, w.bottom as f32 / scale),
                );
                return Some(top_right_panel_pos(area));
            }
        }
    }
    None
}

/// Applies a pixel-accurate Win32 rounded rectangle clipping region (`SetWindowRgn`) matching the
/// metal rack panel outline (`2..456, 5..97`, corner radius ~10px) without requiring DWM WGL
/// transparency (which shifts OpenGL surfaces downward by titlebar height on Windows 10).
fn apply_rounded_window_region(frame: &eframe::Frame, scale: f32) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, SetWindowRgn};

        if let Ok(handle) = frame.window_handle() {
            if let RawWindowHandle::Win32(win_handle) = handle.as_raw() {
                let hwnd = HWND(win_handle.hwnd.get() as _);
                let l = (2.0 * scale).round() as i32;
                let t = (5.0 * scale).round() as i32;
                let r = (457.0 * scale).round() as i32;
                let b = (98.0 * scale).round() as i32;
                let diam = (20.0 * scale).round() as i32;
                unsafe {
                    let rgn = CreateRoundRectRgn(l, t, r, b, diam, diam);
                    if !rgn.is_invalid() {
                        // Windows owns `rgn` once SetWindowRgn succeeds; do not DeleteObject it.
                        let _ = SetWindowRgn(hwnd, rgn, true);
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (frame, scale);
}

/// Converts the undecorated main window to a true Win32 `WS_POPUP` borderless window (zero
/// `WS_CAPTION` / DWM non-client frame offset across all Windows 10/11 OpenGL ICD drivers),
/// forces an OpenGL surface resize so WGL origin resets to `(0, 0)`, applies `SetWindowRgn` for
/// crisp rounded corners, and places the panel at the primary monitor's top-right corner.
fn configure_borderless_top_right_window(ctx: &egui::Context, frame: &eframe::Frame) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, WS_BORDER, WS_CAPTION,
            WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_EX_DLGMODALFRAME, WS_EX_WINDOWEDGE, WS_POPUP,
            WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
        };

        if let Ok(handle) = frame.window_handle() {
            if let RawWindowHandle::Win32(win_handle) = handle.as_raw() {
                let hwnd = HWND(win_handle.hwnd.get() as _);
                let scale = ctx.pixels_per_point().max(0.5);

                unsafe {
                    // Strip WS_CAPTION/WS_BORDER/WS_THICKFRAME so WGL OpenGL origin is strictly (0,0).
                    let old_style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
                    let new_style = (old_style
                        & !(WS_CAPTION.0 | WS_BORDER.0 | WS_THICKFRAME.0 | WS_SYSMENU.0))
                        | WS_POPUP.0
                        | WS_CLIPSIBLINGS.0
                        | WS_VISIBLE.0;
                    SetWindowLongW(hwnd, GWL_STYLE, new_style as i32);

                    let old_ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
                    let new_ex =
                        (old_ex & !(WS_EX_WINDOWEDGE.0 | WS_EX_DLGMODALFRAME.0)) | WS_EX_APPWINDOW.0;
                    SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex as i32);

                    let w_phys = (COMPACT_SIZE[0] * scale).round() as i32;
                    let h_phys = (COMPACT_SIZE[1] * scale).round() as i32;
                    let margin_phys = (SCREEN_EDGE_MARGIN * scale).round() as i32;

                    let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                    let mut info = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if GetMonitorInfoW(hmon, &mut info).as_bool() {
                        let work = info.rcWork;
                        let x_phys = (work.right - w_phys - margin_phys).max(work.left);
                        let y_phys = work.top + margin_phys;
                        // Nudge width +1 then back to exact width so Windows emits WM_SIZE and
                        // glutin recreates/resizes the WGL surface with zero caption offset.
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            x_phys,
                            y_phys,
                            w_phys + 1,
                            h_phys,
                            SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            x_phys,
                            y_phys,
                            w_phys,
                            h_phys,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                        apply_rounded_window_region(frame, scale);
                        return;
                    }
                }
            }
        }
    }

    #[cfg(not(windows))]
    let _ = frame;

    if let Some(work) = primary_monitor_work_area_logical(ctx) {
        let pos = top_right_panel_pos(work);
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
    }
}

/// Returns the primary monitor's usable work area (excluding taskbar) in logical egui points.
fn primary_monitor_work_area_logical(ctx: &egui::Context) -> Option<egui::Rect> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
        };

        let scale = ctx.pixels_per_point().max(0.5);
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut info).as_bool() {
                let w = info.rcWork;
                return Some(egui::Rect::from_min_max(
                    Pos2::new(w.left as f32 / scale, w.top as f32 / scale),
                    Pos2::new(w.right as f32 / scale, w.bottom as f32 / scale),
                ));
            }
        }
    }

    ctx.input(|i| i.viewport().monitor_size)
        .map(|m| egui::Rect::from_min_size(Pos2::ZERO, m))
}

fn centered_popup_pos(work_area: egui::Rect, width: f32, height: f32) -> Pos2 {
    let x = (work_area.center().x - width * 0.5).max(work_area.left());
    let y = (work_area.center().y - height * 0.5).max(work_area.top());
    Pos2::new(x.round(), y.round())
}

/// Returns the active monitor's usable work area (excluding taskbar) in logical egui points.
fn monitor_work_area_logical(ctx: &egui::Context) -> Option<egui::Rect> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let scale = ctx.pixels_per_point().max(0.5);
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut info).as_bool() {
                    let w = info.rcWork;
                    return Some(egui::Rect::from_min_max(
                        Pos2::new(w.left as f32 / scale, w.top as f32 / scale),
                        Pos2::new(w.right as f32 / scale, w.bottom as f32 / scale),
                    ));
                }
            }
        }
    }

    ctx.input(|i| i.viewport().monitor_size)
        .map(|m| egui::Rect::from_min_size(Pos2::ZERO, m))
}

fn settings_card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

/// Sleek segmented pill buttons for 2..=4 channel cards (like Scarlett 2i2), or ComboBox for 5+ channels.
fn channel_selector(ui: &mut egui::Ui, id: &str, ch_idx: &mut usize, total_channels: usize) {
    let count = total_channels.max(1);
    if count == 1 && *ch_idx == 0 {
        ui.label("Ch 1");
    } else if count <= 4 {
        egui::Frame::NONE
            .fill(Color32::from_rgb(15, 18, 24))
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for idx in 0..count {
                        let selected = *ch_idx == idx;
                        let btn = egui::Button::new(
                            RichText::new(format!("Ch {}", idx + 1)).size(11.5).color(
                                if selected {
                                    Color32::WHITE
                                } else {
                                    TEXT_SECONDARY
                                },
                            ),
                        )
                        .fill(if selected {
                            ACCENT_BLUE
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(42.0, 22.0));

                        if ui.add(btn).clicked() {
                            *ch_idx = idx;
                        }
                    }
                });
            });
    } else {
        egui::ComboBox::from_id_salt(id)
            .width(86.0)
            .selected_text(format!("Ch {}", *ch_idx + 1))
            .show_ui(ui, |ui| {
                for idx in 0..count {
                    ui.selectable_value(ch_idx, idx, format!("Ch {}", idx + 1));
                }
            });
    }
}

fn settings_cell(ui: &mut egui::Ui, width: f32, text: &str, color: Color32) {
    let size = Vec2::new(width, 30.0);
    ui.allocate_ui_with_layout(
        size,
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_size(size);
            ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
        },
    );
}

fn device_combo(
    ui: &mut egui::Ui,
    id: &str,
    target: &mut DeviceMatch,
    devices: &[AudioDeviceInfo],
    expected_sr: Option<u32>,
    width: f32,
) -> bool {
    let selected_label = target
        .device_id
        .as_deref()
        .and_then(|id| devices.iter().find(|d| d.id == id))
        .map(|d| format_device_label(d, expected_sr))
        .unwrap_or_else(|| {
            if target.name_contains.is_empty() {
                "선택".to_string()
            } else {
                target.name_contains.clone()
            }
        });

    ui.allocate_ui_with_layout(
        Vec2::new(width, 30.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.spacing_mut().button_padding.x = 8.0;
            let mut changed = false;
            egui::ComboBox::from_id_salt(id)
                .width(width)
                .truncate()
                .selected_text(&selected_label)
                .show_ui(ui, |ui| {
                    ui.set_max_width((width - 12.0).max(80.0));
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                    if devices.is_empty() {
                        ui.label("연결된 장치 없음");
                    }
                    for dev in devices {
                        let is_selected = target.device_id.as_deref() == Some(dev.id.as_str());
                        let label = format_device_label(dev, expected_sr);
                        let response = ui
                            .selectable_label(is_selected, &label)
                            .on_hover_text(&label);
                        if response.clicked() {
                            *target = DeviceMatch::by_id_and_name(dev.id.clone(), dev.name.clone());
                            changed = !is_selected;
                        }
                    }
                })
                .response
                .on_hover_text(selected_label);
            changed
        },
    )
    .inner
}

fn selected_channel_count(
    selector: &DeviceMatch,
    devices: &[AudioDeviceInfo],
    role: DeviceRole,
) -> usize {
    select_matching_device(devices, selector, role)
        .map(|dev| usize::from(dev.mix_channels).max(1))
        .unwrap_or(2)
}

fn format_device_label(dev: &AudioDeviceInfo, expected_sr: Option<u32>) -> String {
    if expected_sr.is_some_and(|rate| rate != dev.mix_sample_rate) {
        format!("{} ({}Hz!)", dev.name, dev.mix_sample_rate)
    } else {
        dev.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_telephone_icon_decodes_cleanly() {
        let icon = load_app_icon().expect("embedded icon.png must decode cleanly");
        assert_eq!(icon.width, 256);
        assert_eq!(icon.height, 256);
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
