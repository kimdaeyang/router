#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

mod config_io;
mod console;
mod updater;

use audio_engine::config::WriterDevices;
use audio_engine::{devices::select_matching_device, DeviceRole};
use audio_engine::{
    enumerate_devices, AudioConfig, AudioDeviceInfo, AudioEngine, AudioFlow, DeviceMatch,
    EngineStatus, RouteTarget, RouterState,
};
use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Margin, RichText, Stroke,
    Vec2,
};
use std::path::PathBuf;
use std::time::Duration;
use updater::{AutoUpdater, UpdateState, CURRENT_VERSION};

use console::{Console, COMPACT_SIZE};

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
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(true);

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
    settings_open: bool,
    settings_feedback: Option<String>,
    capture_devices: Vec<AudioDeviceInfo>,
    render_devices: Vec<AudioDeviceInfo>,
    console: Console,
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

        Self {
            engine,
            updater,
            config_path,
            draft_config: config,
            settings_open: false,
            settings_feedback: None,
            capture_devices,
            render_devices,
            console: Console::default(),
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

    fn set_settings_open(&mut self, open: bool) {
        if self.settings_open == open {
            return;
        }
        self.settings_open = open;
        self.settings_feedback = None;
        if open {
            self.draft_config = self.engine.config().clone();
            self.refresh_devices();
        }
    }

    fn refresh_devices(&mut self) {
        self.capture_devices = enumerate_devices(AudioFlow::Capture).unwrap_or_default();
        self.render_devices = enumerate_devices(AudioFlow::Render).unwrap_or_default();
    }

    fn render_settings_body(
        &mut self,
        ui: &mut egui::Ui,
        status: &EngineStatus,
        update_state: &UpdateState,
    ) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("장치 설정").size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("새로고침").clicked() {
                    self.refresh_devices();
                }
            });
        });
        ui.add_space(4.0);

        let draft = &mut self.draft_config;
        let expected_sr = Some(draft.sample_rate);
        let mut separate_headset = draft.writer_devices.is_some();
        if ui
            .checkbox(&mut separate_headset, "작가용 USB 헤드셋 사용")
            .changed()
        {
            draft.writer_devices = separate_headset.then(|| WriterDevices {
                capture: DeviceMatch::by_name(""),
                render: DeviceMatch::by_name(""),
            });
        }

        let cap_list = &self.capture_devices;
        let ren_list = &self.render_devices;
        let device_group = &mut draft.devices;
        let map = &mut draft.channel_map;

        egui::Frame::NONE
            .fill(BG_SURFACE)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                const LABEL_WIDTH: f32 = 78.0;
                const COLUMN_GAP: f32 = 8.0;
                let combo_w =
                    ((ui.available_width() - LABEL_WIDTH - 2.0 * COLUMN_GAP) / 2.0).floor();
                egui::Grid::new("patch_panel")
                    .num_columns(3)
                    .min_col_width(0.0)
                    .min_row_height(30.0)
                    .spacing([COLUMN_GAP, 4.0])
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
                            settings_cell(ui, combo_w, "공용 채널", TEXT_SECONDARY);
                            settings_cell(ui, combo_w, "공용 채널", TEXT_SECONDARY);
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
        egui::CollapsingHeader::new("채널 매핑").show(ui, |ui| {
            egui::Grid::new("channels")
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("믹서 N-1 입력");
                    channel_selector(ui, "mixer_in_ch", &mut map.mixer_in_ch, in_count);
                    ui.end_row();
                    ui.label("믹서로 출력");
                    channel_selector(ui, "mixer_out_ch", &mut map.mixer_out_ch, out_count);
                    ui.end_row();
                    if !separate_headset {
                        ui.label("작가 입력");
                        channel_selector(ui, "writer_in_ch", &mut map.writer_in_ch, in_count);
                        ui.end_row();
                        ui.label("작가 출력");
                        channel_selector(ui, "writer_out_ch", &mut map.writer_out_ch, out_count);
                        ui.end_row();
                    }
                });
        });

        // Card 3: Auto-Update
        egui::CollapsingHeader::new(format!("자동 업데이트 · v{CURRENT_VERSION}")).show(ui, |ui| {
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
                UpdateState::Checking => Some(("최신 버전 확인 중...".to_string(), TEXT_SECONDARY)),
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
                UpdateState::Failed(msg) => Some((msg.clone(), Color32::from_rgb(252, 165, 165))),
            };
            if let Some((txt, col)) = status_line {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(txt).size(11.5).color(col)).wrap());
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
    }

    fn render_settings_footer(&mut self, ui: &mut egui::Ui) {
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

        let saved = ui
            .with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                ui.add(save_btn).clicked()
            })
            .inner;
        if saved {
            match self.engine.apply_config(self.draft_config.clone()) {
                Ok(()) => match config_io::save_config(&self.config_path, &self.draft_config) {
                    Ok(()) => {
                        self.engine.retry_now();
                        if self.draft_config.update.enabled {
                            self.updater
                                .check_in_background(self.draft_config.update.clone());
                        }
                        self.set_settings_open(false);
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
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if self.settings_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.set_settings_open(false);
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

        self.console.resize(ctx, frame, self.settings_open);
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let active = self.is_broadcast_active();
                let (broadcast, settings) =
                    self.console.paint(ui, active, self.settings_open, &status);
                if settings {
                    self.set_settings_open(!self.settings_open);
                    ui.ctx().request_repaint();
                }
                if broadcast {
                    self.toggle_broadcast();
                    if active != self.is_broadcast_active() {
                        self.console.route_changed(ui.input(|i| i.time), !active);
                        ui.ctx().request_repaint();
                    }
                }

                if let Some(drawer) = self.console.drawer(ui) {
                    let footer = drawer.rect.shrink2(Vec2::new(14.0, 10.0));
                    let save_rect = egui::Rect::from_min_max(
                        egui::pos2(footer.left(), footer.bottom() - 40.0),
                        footer.right_bottom(),
                    );
                    let body_rect = egui::Rect::from_min_max(
                        footer.min,
                        egui::pos2(footer.right(), save_rect.top() - 6.0),
                    );
                    let interact = self.settings_open && drawer.settled;
                    ui.scope_builder(egui::UiBuilder::new().max_rect(save_rect), |ui| {
                        ui.set_clip_rect(drawer.clip.intersect(save_rect));
                        ui.add_enabled_ui(interact, |ui| self.render_settings_footer(ui));
                    });
                    ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
                        ui.set_clip_rect(drawer.clip.intersect(body_rect));
                        ui.add_enabled_ui(interact, |ui| {
                            ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
                            egui::ScrollArea::vertical()
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                )
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    self.render_settings_body(ui, &status, &update_state);
                                });
                        });
                    });
                }
            });

        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }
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
