#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod config_io;
mod updater;

use audio_engine::{
    enumerate_devices, AudioConfig, AudioDeviceInfo, AudioEngine, AudioFlow, DeviceMatch,
    EngineStatus, RouteTarget, RouterState,
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2, ViewportCommand,
};
use std::f32::consts::TAU;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use updater::{AutoUpdater, UpdateState, CURRENT_VERSION};

const COMPACT_SIZE: [f32; 2] = [340.0, 224.0];
const SETTINGS_SIZE: [f32; 2] = [480.0, 560.0];

// Refined Studio Obsidian Palette (strictly valid opaque / unmultiplied colors)
const BG_CANVAS: Color32 = Color32::from_rgb(14, 16, 21);
const BG_SURFACE: Color32 = Color32::from_rgb(22, 26, 35);
const BG_CONTROL: Color32 = Color32::from_rgb(31, 36, 48);
const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(42, 49, 64);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(42, 48, 62);
const BORDER_STRONG: Color32 = Color32::from_rgb(66, 76, 98);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(148, 163, 184);

const ACCENT_BLUE: Color32 = Color32::from_rgb(47, 107, 255);
const ACCENT_BLUE_HOVER: Color32 = Color32::from_rgb(66, 124, 255);
const ACCENT_BLUE_PRESS: Color32 = Color32::from_rgb(34, 88, 226);

const ACCENT_RED: Color32 = Color32::from_rgb(225, 45, 57);
const ACCENT_RED_HOVER: Color32 = Color32::from_rgb(240, 62, 74);
const ACCENT_RED_PRESS: Color32 = Color32::from_rgb(194, 33, 44);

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

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("VoiceTalk Router")
        .with_inner_size(COMPACT_SIZE)
        .with_min_inner_size([300.0, 196.0]);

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
    // Force Dark theme regardless of Windows system Light/Dark preference.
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
    draft_token_input: String,
    settings_open: bool,
    settings_feedback: Option<String>,
    capture_devices: Vec<AudioDeviceInfo>,
    render_devices: Vec<AudioDeviceInfo>,
    started_at: Instant,
    update_restart_triggered: bool,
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
        let draft_token_input = config.update.github_token.clone().unwrap_or_default();

        Self {
            engine,
            updater,
            config_path,
            draft_config: config,
            draft_token_input,
            settings_open: false,
            settings_feedback: None,
            capture_devices,
            render_devices,
            started_at: Instant::now(),
            update_restart_triggered: false,
        }
    }

    fn is_broadcast_active(&self) -> bool {
        self.engine.state().route_target() == RouteTarget::MixerCh2
    }

    fn toggle_broadcast(&mut self) {
        if self.is_broadcast_active() {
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
        } else {
            let _ = self.engine.transition(RouterState::Ready);
            let _ = self.engine.transition(RouterState::OnAir);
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
            self.draft_token_input = self
                .draft_config
                .update
                .github_token
                .clone()
                .unwrap_or_default();
            self.refresh_devices();
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::from(SETTINGS_SIZE)));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::from(COMPACT_SIZE)));
        }
    }

    fn refresh_devices(&mut self) {
        self.capture_devices = enumerate_devices(AudioFlow::Capture).unwrap_or_default();
        self.render_devices = enumerate_devices(AudioFlow::Render).unwrap_or_default();
    }

    fn selected_channel_count(&self, selector: &DeviceMatch, list: &[AudioDeviceInfo]) -> usize {
        let matched = selector
            .device_id
            .as_deref()
            .and_then(|id| list.iter().find(|d| d.id == id))
            .or_else(|| {
                let needle = selector.name_contains.trim().to_lowercase();
                if needle.is_empty() {
                    None
                } else {
                    list.iter()
                        .find(|d| d.name.to_lowercase().contains(&needle))
                }
            });
        matched.map(|d| (d.mix_channels as usize).max(2)).unwrap_or(2)
    }

    fn render_main_view(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        status: &EngineStatus,
        update_state: &UpdateState,
    ) {
        let elapsed = self.started_at.elapsed().as_secs_f32();
        let active = self.is_broadcast_active();

        ui.horizontal(|ui| {
            ui.add_space(4.0);
            draw_status_dot(ui, status, elapsed);

            // Minimal subtle update badge only while actively downloading or waiting off-air
            match update_state {
                UpdateState::Downloading {
                    version,
                    downloaded,
                    total,
                } => {
                    let pct = total
                        .filter(|&t| t > 0)
                        .map(|t| format!(" {}%", (*downloaded * 100 / t).min(100)))
                        .unwrap_or_default();
                    ui.label(
                        RichText::new(format!("{version} 업데이트{pct}"))
                            .size(11.0)
                            .color(Color32::from_rgb(147, 197, 253)),
                    );
                }
                UpdateState::ReadyToRestart { version, .. } if active => {
                    ui.label(
                        RichText::new(format!("{version} 대기중"))
                            .size(11.0)
                            .color(Color32::from_rgb(250, 204, 21)),
                    );
                }
                _ => {}
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if gear_icon_button(ctx, ui).on_hover_text("설정").clicked() {
                    self.set_settings_open(ctx, true);
                }
            });
        });

        ui.add_space(10.0);

        let footer_h = 18.0;
        let avail = ui.available_size();
        let btn_size = Vec2::new(
            (avail.x - 24.0).max(210.0),
            (avail.y - footer_h - 16.0).max(96.0),
        );

        ui.vertical_centered(|ui| {
            if hero_toggle_button(ctx, ui, active, elapsed, btn_size).clicked() {
                self.toggle_broadcast();
            }
        });

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("v{CURRENT_VERSION}"))
                    .size(10.5)
                    .color(Color32::from_rgb(90, 102, 122)),
            );
        });
    }

    fn render_settings_body(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        status: &EngineStatus,
        update_state: &UpdateState,
    ) {
        // Header
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("설정")
                    .size(17.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.label(
                RichText::new(format!("v{CURRENT_VERSION}"))
                    .size(11.5)
                    .color(TEXT_SECONDARY),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if close_icon_button(ui).on_hover_text("닫기").clicked() {
                    self.set_settings_open(ctx, false);
                }
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("새로고침").size(12.0).color(TEXT_SECONDARY),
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

        ui.add_space(10.0);

        let expected_sr = self.draft_config.sample_rate;
        let cap_list = self.capture_devices.clone();
        let ren_list = self.render_devices.clone();
        let in_ch_count = self
            .selected_channel_count(&self.draft_config.devices.scarlett_capture, &cap_list)
            .max(self.draft_config.channel_map.min_capture_channels());
        let out_ch_count = self
            .selected_channel_count(&self.draft_config.devices.scarlett_render, &ren_list)
            .max(self.draft_config.channel_map.min_render_channels());

        let combo_w = (ui.available_width() - 120.0).clamp(200.0, 324.0);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Card 1: Audio Interface & Channels
                settings_card(ui, "오디오카드", |ui| {
                    egui::Grid::new("card_audio_grid")
                        .num_columns(2)
                        .spacing([12.0, 9.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("입력").size(12.5).color(TEXT_SECONDARY));
                            device_combo(
                                ui,
                                "scap_combo",
                                &mut self.draft_config.devices.scarlett_capture,
                                &cap_list,
                                expected_sr,
                                combo_w,
                            );
                            ui.end_row();

                            ui.label(RichText::new("출력").size(12.5).color(TEXT_SECONDARY));
                            device_combo(
                                ui,
                                "sren_combo",
                                &mut self.draft_config.devices.scarlett_render,
                                &ren_list,
                                expected_sr,
                                combo_w,
                            );
                            ui.end_row();

                            ui.label(RichText::new("In 채널").size(12.5).color(TEXT_SECONDARY));
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("작가").size(12.0).color(TEXT_SECONDARY));
                                channel_selector(
                                    ui,
                                    "writer_in_ch",
                                    &mut self.draft_config.channel_map.writer_in_ch,
                                    in_ch_count,
                                );
                                ui.add_space(10.0);
                                ui.label(RichText::new("믹서").size(12.0).color(TEXT_SECONDARY));
                                channel_selector(
                                    ui,
                                    "mixer_in_ch",
                                    &mut self.draft_config.channel_map.mixer_in_ch,
                                    in_ch_count,
                                );
                            });
                            ui.end_row();

                            ui.label(RichText::new("Out 채널").size(12.5).color(TEXT_SECONDARY));
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("작가").size(12.0).color(TEXT_SECONDARY));
                                channel_selector(
                                    ui,
                                    "writer_out_ch",
                                    &mut self.draft_config.channel_map.writer_out_ch,
                                    out_ch_count,
                                );
                                ui.add_space(10.0);
                                ui.label(RichText::new("믹서").size(12.0).color(TEXT_SECONDARY));
                                channel_selector(
                                    ui,
                                    "mixer_out_ch",
                                    &mut self.draft_config.channel_map.mixer_out_ch,
                                    out_ch_count,
                                );
                            });
                            ui.end_row();
                        });
                });

                ui.add_space(10.0);

                // Card 2: Virtual Audio (KakaoTalk)
                settings_card(ui, "가상 오디오", |ui| {
                    egui::Grid::new("card_virtual_grid")
                        .num_columns(2)
                        .spacing([12.0, 9.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Kakao Out").size(12.5).color(TEXT_SECONDARY));
                            device_combo(
                                ui,
                                "vcap_combo",
                                &mut self.draft_config.devices.virtual_capture,
                                &cap_list,
                                expected_sr,
                                combo_w,
                            );
                            ui.end_row();

                            ui.label(RichText::new("Kakao In").size(12.5).color(TEXT_SECONDARY));
                            device_combo(
                                ui,
                                "vren_combo",
                                &mut self.draft_config.devices.virtual_render,
                                &ren_list,
                                expected_sr,
                                combo_w,
                            );
                            ui.end_row();
                        });
                });

                ui.add_space(10.0);

                // Card 3: Auto-Update
                settings_card(ui, "자동 업데이트", |ui| {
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
                                        RichText::new("지금 확인")
                                            .size(11.5)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .fill(BG_CONTROL)
                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                let mut check_cfg = self.draft_config.update.clone();
                                check_cfg.enabled = true;
                                check_cfg.github_token =
                                    non_empty_trimmed(&self.draft_token_input);
                                self.updater.check_in_background(check_cfg);
                            }
                        });
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("토큰 (선택)").size(12.0).color(TEXT_SECONDARY));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.draft_token_input)
                                .password(true)
                                .desired_width(combo_w)
                                .hint_text("비공개 저장소용 GitHub 토큰 (Public이면 불필요)"),
                        );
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
                            "저장소 접근 불가: 비공개 저장소는 토큰 입력 또는 Public 전환이 필요합니다"
                                .to_string(),
                            Color32::from_rgb(250, 204, 21),
                        )),
                        UpdateState::Failed(msg) => {
                            Some((msg.clone(), Color32::from_rgb(252, 165, 165)))
                        }
                    };
                    if let Some((txt, col)) = status_line {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(RichText::new(txt).size(11.5).color(col)).wrap(),
                        );
                    }
                });

                if let EngineStatus::Error { error, .. } = status {
                    ui.add_space(10.0);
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
                    ui.add_space(8.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(msg)
                                .size(11.5)
                                .color(Color32::from_rgb(252, 165, 165)),
                        )
                        .wrap(),
                    );
                }
            });
    }

    fn render_settings_footer(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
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
            self.draft_config.update.github_token = non_empty_trimmed(&self.draft_token_input);
            match self.engine.apply_config(self.draft_config.clone()) {
                Ok(()) => match config_io::save_config(&self.config_path, &self.draft_config) {
                    Ok(()) => {
                        self.engine.retry_now();
                        if self.draft_config.update.enabled {
                            self.updater
                                .check_in_background(self.draft_config.update.clone());
                        }
                        self.set_settings_open(ctx, false);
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
    }
}

impl eframe::App for RouterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.settings_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.set_settings_open(ctx, false);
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

        if self.settings_open {
            egui::TopBottomPanel::bottom("settings_footer")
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
                .show(ctx, |ui| {
                    self.render_settings_footer(ctx, ui);
                });

            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(BG_CANVAS)
                        .inner_margin(Margin {
                            left: 14,
                            right: 14,
                            top: 14,
                            bottom: 4,
                        }),
                )
                .show(ctx, |ui| {
                    self.render_settings_body(ctx, ui, &status, &update_state);
                });
        } else {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(BG_CANVAS)
                        .inner_margin(Margin::same(14)),
                )
                .show(ctx, |ui| {
                    self.render_main_view(ctx, ui, &status, &update_state);
                });
        }

        let repaint_ms = if self.is_broadcast_active() { 33 } else { 80 };
        ctx.request_repaint_after(Duration::from_millis(repaint_ms));
    }
}

fn non_empty_trimmed(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// Sleek tactile hero toggle button with ambient glow, specular edge, and smooth press depth.
fn hero_toggle_button(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    active: bool,
    elapsed: f32,
    size: Vec2,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();

    let hover_t = ctx.animate_bool_responsive(response.id.with("hover"), response.hovered());
    let press_t = ctx.animate_bool_responsive(
        response.id.with("press"),
        response.is_pointer_button_down_on(),
    );

    let visual_rect = rect.translate(Vec2::new(0.0, press_t * 1.5));
    let radius = CornerRadius::same(18);

    let pulse = if active {
        0.5 + 0.5 * (elapsed * 2.6).sin()
    } else {
        0.0
    };
    let glow_alpha = if active {
        (26.0 + pulse * 18.0 + hover_t * 12.0) as u8
    } else {
        (14.0 + hover_t * 18.0) as u8
    };
    let glow_base = if active { ACCENT_RED } else { ACCENT_BLUE };
    let glow_col = Color32::from_rgba_unmultiplied(
        glow_base.r(),
        glow_base.g(),
        glow_base.b(),
        glow_alpha,
    );
    painter.rect_filled(
        visual_rect.expand(6.0 + hover_t * 2.0),
        CornerRadius::same(24),
        glow_col,
    );
    painter.rect_filled(
        visual_rect.expand(2.5),
        CornerRadius::same(20),
        Color32::from_rgba_unmultiplied(
            glow_base.r(),
            glow_base.g(),
            glow_base.b(),
            (glow_alpha as u16 * 3 / 2).min(90) as u8,
        ),
    );

    let fill = if active {
        if press_t > 0.5 {
            ACCENT_RED_PRESS
        } else {
            lerp_color(ACCENT_RED, ACCENT_RED_HOVER, hover_t)
        }
    } else if press_t > 0.5 {
        ACCENT_BLUE_PRESS
    } else {
        lerp_color(ACCENT_BLUE, ACCENT_BLUE_HOVER, hover_t)
    };
    painter.rect_filled(visual_rect, radius, fill);

    let top_sheen = Rect::from_min_max(
        visual_rect.min,
        Pos2::new(visual_rect.max.x, visual_rect.center().y),
    );
    painter.rect_filled(
        top_sheen,
        CornerRadius {
            nw: 18,
            ne: 18,
            sw: 0,
            se: 0,
        },
        Color32::from_rgba_unmultiplied(255, 255, 255, (14.0 + hover_t * 8.0) as u8),
    );

    painter.rect_stroke(
        visual_rect,
        radius,
        Stroke::new(
            1.2_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, (48.0 + hover_t * 28.0) as u8),
        ),
        StrokeKind::Inside,
    );

    let label = if active { "방송 종료" } else { "방송 준비" };
    let center = visual_rect.center();
    let dot_x = center.x - 74.0;
    let dot_pos = Pos2::new(dot_x, center.y + 1.0);

    if active {
        painter.circle_filled(
            dot_pos,
            7.5 + pulse * 2.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, (45.0 + pulse * 35.0) as u8),
        );
        painter.circle_filled(dot_pos, 4.5, Color32::WHITE);
    } else {
        painter.circle_stroke(
            dot_pos,
            4.5,
            Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 210)),
        );
    }

    painter.text(
        Pos2::new(center.x + 8.0, center.y),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(25.0),
        Color32::WHITE,
    );

    response
}

fn draw_status_dot(ui: &mut egui::Ui, status: &EngineStatus, elapsed: f32) {
    let (dot_col, halo_alpha, tip) = match status {
        EngineStatus::Running(_) => (Color32::from_rgb(52, 211, 153), 45_u8, "연결됨".to_string()),
        EngineStatus::Starting => {
            let p = ((0.5 + 0.5 * (elapsed * 4.0).sin()) * 70.0) as u8;
            (Color32::from_rgb(250, 204, 21), p, "연결 중...".to_string())
        }
        EngineStatus::Stopped => (Color32::from_rgb(100, 116, 139), 0_u8, "정지됨".to_string()),
        EngineStatus::Error { error, .. } => {
            (Color32::from_rgb(248, 113, 113), 60_u8, format!("{error}"))
        }
    };

    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
    let c = rect.center();
    if halo_alpha > 0 {
        ui.painter().circle_filled(
            c,
            7.5,
            Color32::from_rgba_unmultiplied(dot_col.r(), dot_col.g(), dot_col.b(), halo_alpha),
        );
    }
    ui.painter().circle_filled(c, 3.8, dot_col);
    resp.on_hover_text(tip);
}

/// Custom vector-drawn 8-tooth gear icon button with smooth hover rotation.
fn gear_icon_button(ctx: &egui::Context, ui: &mut egui::Ui) -> egui::Response {
    let size = Vec2::splat(32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();

    let hover_t = ctx.animate_bool_responsive(response.id.with("hover"), response.hovered());

    let bg = if response.is_pointer_button_down_on() {
        BG_CONTROL_HOVER
    } else {
        Color32::from_rgba_unmultiplied(
            BG_CONTROL.r(),
            BG_CONTROL.g(),
            BG_CONTROL.b(),
            (hover_t * 220.0) as u8,
        )
    };
    painter.rect_filled(rect, CornerRadius::same(9), bg);

    if hover_t > 0.05 {
        painter.rect_stroke(
            rect,
            CornerRadius::same(9),
            Stroke::new(
                1.0_f32,
                Color32::from_rgba_unmultiplied(255, 255, 255, (hover_t * 36.0) as u8),
            ),
            StrokeKind::Inside,
        );
    }

    let color = lerp_color(TEXT_SECONDARY, TEXT_PRIMARY, hover_t);
    let c = rect.center();
    let teeth = 8;
    let r_inner = 6.0_f32;
    let r_outer = 9.0_f32;
    let rot_offset = hover_t * 0.4;

    for i in 0..teeth {
        let angle = rot_offset + (i as f32) * (TAU / teeth as f32);
        let dir = Vec2::new(angle.cos(), angle.sin());
        let p0 = Pos2::new(c.x + dir.x * r_inner, c.y + dir.y * r_inner);
        let p1 = Pos2::new(c.x + dir.x * r_outer, c.y + dir.y * r_outer);
        painter.line_segment([p0, p1], Stroke::new(2.2_f32, color));
    }

    painter.circle_stroke(c, 5.6_f32, Stroke::new(2.1_f32, color));
    painter.circle_filled(c, 2.3_f32, BG_CANVAS);

    response
}

fn close_icon_button(ui: &mut egui::Ui) -> egui::Response {
    let size = Vec2::splat(28.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();

    if response.hovered() {
        painter.rect_filled(rect, CornerRadius::same(7), BG_CONTROL_HOVER);
    }
    let col = if response.hovered() {
        TEXT_PRIMARY
    } else {
        TEXT_SECONDARY
    };
    let c = rect.center();
    let d = 4.5_f32;
    painter.line_segment(
        [Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)],
        Stroke::new(1.8_f32, col),
    );
    painter.line_segment(
        [Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)],
        Stroke::new(1.8_f32, col),
    );
    response
}

fn settings_card(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(title)
                    .size(12.5)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(6.0);
            add_contents(ui);
        });
}

/// Sleek segmented pill buttons for 2..=4 channel cards (like Scarlett 2i2), or ComboBox for 5+ channels.
fn channel_selector(ui: &mut egui::Ui, id: &str, ch_idx: &mut usize, total_channels: usize) {
    let count = total_channels.max(2);
    if count <= 4 {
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
                            RichText::new(format!("Ch {}", idx + 1))
                                .size(11.5)
                                .color(if selected { Color32::WHITE } else { TEXT_SECONDARY }),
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

fn device_combo(
    ui: &mut egui::Ui,
    id: &str,
    target: &mut DeviceMatch,
    devices: &[AudioDeviceInfo],
    expected_sr: u32,
    width: f32,
) {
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

    egui::ComboBox::from_id_salt(id)
        .width(width)
        .selected_text(selected_label)
        .show_ui(ui, |ui| {
            for dev in devices {
                let is_selected = target.device_id.as_deref() == Some(dev.id.as_str());
                let label = format_device_label(dev, expected_sr);
                if ui.selectable_label(is_selected, label).clicked() {
                    *target = DeviceMatch::by_id_and_name(dev.id.clone(), dev.name.clone());
                }
            }
        });
}

fn format_device_label(dev: &AudioDeviceInfo, expected_sr: u32) -> String {
    if dev.mix_sample_rate != expected_sr {
        format!("{} ({}Hz!)", dev.name, dev.mix_sample_rate)
    } else {
        dev.name.clone()
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let lerp = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgba_unmultiplied(
        lerp(a.r(), b.r()),
        lerp(a.g(), b.g()),
        lerp(a.b(), b.b()),
        lerp(a.a(), b.a()),
    )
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
