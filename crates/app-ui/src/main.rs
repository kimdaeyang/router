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
use console::{panel_region_rects, Console, COMPACT_SIZE};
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

// Vintage Brushed Metal Rack Palette (matched to panel_*.png hardware sprites)
const BG_CANVAS: Color32 = Color32::from_rgb(58, 56, 53);
const BG_SURFACE: Color32 = Color32::from_rgb(42, 40, 38);
const BG_WELL: Color32 = Color32::from_rgb(28, 26, 24);
const BG_CONTROL: Color32 = Color32::from_rgb(72, 68, 63);
const BG_CONTROL_HOVER: Color32 = Color32::from_rgb(90, 85, 78);
const BG_CONTROL_ACTIVE: Color32 = Color32::from_rgb(56, 52, 48);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(92, 85, 76);
const BORDER_STRONG: Color32 = Color32::from_rgb(144, 132, 117);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 229, 216);
const TEXT_SECONDARY: Color32 = Color32::from_rgb(174, 165, 150);
const TEXT_ENGRAVED: Color32 = Color32::from_rgb(28, 25, 22);

const ACCENT_BRASS: Color32 = Color32::from_rgb(206, 144, 68);
const ACCENT_LED_RED: Color32 = Color32::from_rgb(232, 74, 46);
const ACCENT_LED_AMBER: Color32 = Color32::from_rgb(246, 186, 86);
const ACCENT_LED_OK: Color32 = Color32::from_rgb(132, 198, 108);
const BTN_PEWTER_FACE: Color32 = Color32::from_rgb(184, 170, 148);
const BTN_PEWTER_HOVER: Color32 = Color32::from_rgb(202, 188, 166);
const BTN_PEWTER_PRESSED: Color32 = Color32::from_rgb(154, 141, 121);
const BTN_PEWTER_RIM: Color32 = Color32::from_rgb(106, 86, 65);
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
const VB_AUDIO_DOWNLOAD_URL: &str = "https://vb-audio.com/Cable/";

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
    visuals.extreme_bg_color = BG_WELL;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: Color32::from_black_alpha(175),
    };
    visuals.window_corner_radius = CornerRadius::same(6);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);

    visuals.widgets.noninteractive.bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.weak_bg_fill = BG_SURFACE;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(5);

    visuals.widgets.inactive.bg_fill = BG_CONTROL;
    visuals.widgets.inactive.weak_bg_fill = BG_CONTROL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(5);

    visuals.widgets.hovered.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(248, 242, 232));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(5);

    visuals.widgets.active.bg_fill = BG_CONTROL_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BG_CONTROL_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BRASS);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.active.corner_radius = CornerRadius::same(5);

    visuals.widgets.open.bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_CONTROL_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_BRASS);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(5);

    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(206, 144, 68, 72);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_BRASS);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals.clone();
    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.combo_height = 220.0;
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.set_style(style);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowSetupStage {
    /// Frame 0: eframe has not yet called `window.set_visible(true)`.
    /// Apply the clipped panel region early so first show has no dark rectangular frame.
    Initial,
    /// Frame 1: `window.set_visible(true)` has finished (so winit will no longer overwrite
    /// `GWL_STYLE`). Switch to `WS_POPUP`, place top-right, and nudge width +1px so the
    /// upcoming `SwapBuffers()` forces Windows 10 WGL drivers to re-anchor to `(0, 0)`.
    StyleAndNudge,
    /// Frame 2: Restore exact physical width after the nudged frame and lock in the region.
    Finalize,
    /// Steady state: keep `WS_POPUP` and pixel-exact region synced across DPI changes.
    Ready,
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
    last_audio_error: Option<String>,
    capture_devices: Vec<AudioDeviceInfo>,
    render_devices: Vec<AudioDeviceInfo>,
    console: Console,
    update_restart_triggered: bool,
    window_setup: WindowSetupStage,
    applied_client_size: Option<(i32, i32)>,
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
            last_audio_error: None,
            capture_devices,
            render_devices,
            console: Console::default(),
            update_restart_triggered: false,
            window_setup: WindowSetupStage::Initial,
            applied_client_size: None,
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

        // Header (vintage metal nameplate + status pilot jewel)
        ui.horizontal(|ui| {
            paint_pilot_led(ui, status);
            ui.label(
                RichText::new("장치 설정")
                    .size(16.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            egui::Frame::NONE
                .fill(BG_WELL)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin::symmetric(6, 2))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!("v{CURRENT_VERSION}"))
                            .size(10.5)
                            .color(TEXT_SECONDARY),
                    );
                });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("새로고침").size(12.0).color(TEXT_PRIMARY),
                        )
                        .fill(BG_CONTROL)
                        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                        .corner_radius(CornerRadius::same(5)),
                    )
                    .clicked()
                {
                    self.refresh_devices();
                }
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("VB-Audio ↗")
                                .size(11.5)
                                .color(TEXT_SECONDARY),
                        )
                        .fill(BG_WELL)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(5)),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("VB-Audio 가상 케이블 다운로드 페이지 열기")
                    .clicked()
                {
                    ui.ctx()
                        .open_url(egui::OpenUrl::new_tab(VB_AUDIO_DOWNLOAD_URL));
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
            if separate_headset {
                draft.writer_devices = Some(WriterDevices {
                    capture: DeviceMatch::by_name(""),
                    render: DeviceMatch::by_name(""),
                });
                // In split mode the broadcast interface only needs 1 mono in + 1 mono out;
                // default to Ch 1 so mono (1ch) interfaces work immediately.
                draft.channel_map.mixer_in_ch = 0;
                draft.channel_map.mixer_out_ch = 0;
            } else {
                draft.writer_devices = None;
                // In shared mode on a single interface, keep Writer (Ch 1) and Mixer (Ch 2) distinct.
                if draft.channel_map.writer_in_ch == draft.channel_map.mixer_in_ch {
                    draft.channel_map.writer_in_ch = 0;
                    draft.channel_map.mixer_in_ch = 1;
                }
                if draft.channel_map.writer_out_ch == draft.channel_map.mixer_out_ch {
                    draft.channel_map.writer_out_ch = 0;
                    draft.channel_map.mixer_out_ch = 1;
                }
            }
        }
        ui.add_space(4.0);

        let cap_list = &self.capture_devices;
        let ren_list = &self.render_devices;
        let device_group = &mut draft.devices;
        let map = &mut draft.channel_map;

        // Card 1: Audio Patch Panel (recessed metal rack bay)
        settings_card(ui, |ui| {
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
                    let _ = device_combo(
                        ui,
                        "scap_combo",
                        &mut device_group.scarlett_capture,
                        cap_list,
                        expected_sr,
                        combo_w,
                    );
                    let _ = device_combo(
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
                    if separate_headset {
                        if map.mixer_in_ch >= in_count {
                            map.mixer_in_ch = 0;
                        }
                        if map.mixer_out_ch >= out_count {
                            map.mixer_out_ch = 0;
                        }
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

        if !has_vb_cable_installed(cap_list, ren_list) {
            ui.add_space(8.0);
            egui::Frame::NONE
                .fill(Color32::from_rgb(54, 42, 22))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(150, 114, 52)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("VB-Audio 가상 드라이버가 설치되어 있지 않습니다.")
                                .size(11.5)
                                .color(Color32::from_rgb(246, 214, 148)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("설치 페이지 ↗")
                                            .size(11.5)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .fill(Color32::from_rgb(108, 78, 34))
                                    .stroke(Stroke::new(
                                        1.0_f32,
                                        Color32::from_rgb(186, 140, 66),
                                    ))
                                    .corner_radius(CornerRadius::same(5)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                ui.ctx()
                                    .open_url(egui::OpenUrl::new_tab(VB_AUDIO_DOWNLOAD_URL));
                            }
                        });
                    });
                });
        }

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
                                .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                                .corner_radius(CornerRadius::same(5)),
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
                        ACCENT_LED_OK,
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
                            ACCENT_LED_AMBER,
                        ))
                    }
                    UpdateState::ReadyToRestart { version, .. } => Some((
                        format!("{version} 설치 준비 완료 (자동 재실행)"),
                        ACCENT_LED_OK,
                    )),
                    UpdateState::AuthRequired => Some((
                        "릴리즈 저장소에 접근할 수 없습니다".to_string(),
                        ACCENT_LED_AMBER,
                    )),
                    UpdateState::Failed(msg) => {
                        Some((msg.clone(), Color32::from_rgb(248, 168, 152)))
                    }
                };
                if let Some((txt, col)) = status_line {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(txt).size(11.5).color(col)).wrap());
                }
            });
        });

        // Audio Engine Error Card (keep visible while retrying so layout never flickers/shakes)
        let is_retrying = matches!(status, EngineStatus::Starting);
        if let Some(error_text) = self.last_audio_error.as_deref() {
            ui.add_space(8.0);
            egui::Frame::NONE
                .fill(Color32::from_rgb(56, 26, 23))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(154, 60, 48)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(error_text)
                                .size(11.5)
                                .color(Color32::from_rgb(248, 178, 162)),
                        )
                        .wrap(),
                    );
                    ui.add_space(4.0);
                    let btn_label = if is_retrying {
                        "연결 확인 중..."
                    } else {
                        "재연결 시도"
                    };
                    if ui
                        .add_enabled(
                            !is_retrying,
                            egui::Button::new(
                                RichText::new(btn_label)
                                    .size(11.5)
                                    .color(TEXT_PRIMARY),
                            )
                            .fill(Color32::from_rgb(112, 42, 34))
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(184, 78, 62)))
                            .corner_radius(CornerRadius::same(5)),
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
                        .color(Color32::from_rgb(248, 178, 162)),
                )
                .wrap(),
            );
        }

        (ui.cursor().top() - start_y).max(0.0)
    }

    fn render_settings_footer(&mut self, ui: &mut egui::Ui) -> bool {
        let save_w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(save_w, 40.0), egui::Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);

        // Tactile brushed pewter hardware button echoing the main panel's circular "설정" button.
        let is_down = resp.is_pointer_button_down_on();
        let face_color = if is_down {
            BTN_PEWTER_PRESSED
        } else if resp.hovered() {
            BTN_PEWTER_HOVER
        } else {
            BTN_PEWTER_FACE
        };
        let painter = ui.painter();
        let outer_rect = rect;
        painter.rect_filled(outer_rect, CornerRadius::same(7), BTN_PEWTER_RIM);
        let inner_rect = outer_rect.shrink(2.0);
        painter.rect_filled(inner_rect, CornerRadius::same(5), face_color);

        // Metallic top sheen & bottom bevel inside the push-button face.
        let top_sheen = if is_down {
            Color32::from_rgba_unmultiplied(30, 26, 22, 85)
        } else {
            Color32::from_rgba_unmultiplied(255, 248, 236, 110)
        };
        let bot_shadow = if is_down {
            Color32::from_rgba_unmultiplied(255, 248, 236, 55)
        } else {
            Color32::from_rgba_unmultiplied(46, 38, 28, 110)
        };
        painter.line_segment(
            [
                Pos2::new(inner_rect.left() + 4.0, inner_rect.top() + 1.0),
                Pos2::new(inner_rect.right() - 4.0, inner_rect.top() + 1.0),
            ],
            Stroke::new(1.2_f32, top_sheen),
        );
        painter.line_segment(
            [
                Pos2::new(inner_rect.left() + 4.0, inner_rect.bottom() - 1.0),
                Pos2::new(inner_rect.right() - 4.0, inner_rect.bottom() - 1.0),
            ],
            Stroke::new(1.2_f32, bot_shadow),
        );
        painter.rect_stroke(
            outer_rect,
            CornerRadius::same(7),
            Stroke::new(1.0_f32, Color32::from_rgb(36, 31, 26)),
            egui::StrokeKind::Inside,
        );

        let text_offset = if is_down { 1.0 } else { 0.0 };
        painter.text(
            inner_rect.center() + Vec2::new(0.0, text_offset),
            egui::Align2::CENTER_CENTER,
            "적용 및 저장",
            egui::FontId::proportional(14.0),
            TEXT_ENGRAVED,
        );

        if resp.clicked() {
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

            paint_rack_faceplate(popup_ctx);

            let footer_resp = egui::TopBottomPanel::bottom("settings_popup_footer")
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    egui::Frame::NONE
                        .fill(Color32::TRANSPARENT)
                        .inner_margin(Margin {
                            left: 18,
                            right: 18,
                            top: 8,
                            bottom: 16,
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
                        .fill(Color32::TRANSPARENT)
                        .inner_margin(Margin {
                            left: 18,
                            right: 18,
                            top: 16,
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
            let desired_h = (body_h + footer_resp.response.rect.height() + 28.0)
                .ceil()
                .clamp(280.0, max_h);

            if (desired_h - self.settings_height).abs() > 4.0 {
                self.settings_height = desired_h;
                popup_ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(
                    SETTINGS_WIDTH,
                    desired_h,
                )));
                // Only nudge position if the resized popup would overflow the monitor work area.
                if let (Some(area), Some(outer)) = (
                    work_area,
                    popup_ctx.input(|i| i.viewport().outer_rect),
                ) {
                    let titlebar_h = (outer.height()
                        - popup_ctx
                            .input(|i| i.viewport().inner_rect)
                            .map(|r| r.height())
                            .unwrap_or(outer.height()))
                    .max(0.0);
                    let new_bottom = outer.top() + desired_h + titlebar_h;
                    if new_bottom > area.bottom() {
                        let clamped_y = (area.bottom() - desired_h - titlebar_h).max(area.top());
                        let pos = Pos2::new(outer.left().round(), clamped_y.round());
                        self.settings_initial_pos = Some(pos);
                        popup_ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                    }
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
        match self.window_setup {
            WindowSetupStage::Initial => {
                // Frame 0 runs while the window is still hidden; eframe will call
                // `window.set_visible(true)` right after this frame, which causes winit to
                // rewrite GWL_STYLE. Clip the region now so first show has no dark border,
                // then apply WS_POPUP on the very next frame after `set_visible(true)`.
                self.applied_client_size = apply_panel_window_region(frame);
                self.window_setup = WindowSetupStage::StyleAndNudge;
                ctx.request_repaint();
            }
            WindowSetupStage::StyleAndNudge => {
                // Frame 1: winit's `set_visible(true)` has completed. Convert to true WS_POPUP,
                // position at primary monitor top-right, and nudge width +1px so `SwapBuffers()`
                // on this frame forces even legacy Windows 10 WGL drivers to reset origin to (0,0).
                configure_borderless_top_right_window(ctx, frame, 1);
                self.applied_client_size = apply_panel_window_region(frame);
                self.window_setup = WindowSetupStage::Finalize;
                ctx.request_repaint();
            }
            WindowSetupStage::Finalize => {
                // Frame 2: Restore exact width after the nudged `SwapBuffers()` and lock region.
                configure_borderless_top_right_window(ctx, frame, 0);
                self.applied_client_size = apply_panel_window_region(frame);
                self.window_setup = WindowSetupStage::Ready;
            }
            WindowSetupStage::Ready => {
                if ensure_borderless_popup_style(frame) {
                    self.applied_client_size = apply_panel_window_region(frame);
                } else if let Some(cur_size) = current_client_size(frame) {
                    if self.applied_client_size != Some(cur_size) {
                        self.applied_client_size = apply_panel_window_region(frame);
                    }
                }
            }
        }

        let status = self.engine.status();
        match &status {
            EngineStatus::Error { error, .. } => {
                self.last_audio_error = Some(error.to_string());
            }
            EngineStatus::Running(_) | EngineStatus::Stopped => {
                self.last_audio_error = None;
            }
            EngineStatus::Starting => {}
        }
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
        [0.24, 0.22, 0.20, 1.0]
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

#[cfg(windows)]
fn frame_hwnd(frame: &eframe::Frame) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;

    let handle = frame.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win_handle) => Some(HWND(win_handle.hwnd.get() as _)),
        _ => None,
    }
}

fn current_client_size(frame: &eframe::Frame) -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

        let hwnd = frame_hwnd(frame)?;
        let mut rect = RECT::default();
        unsafe {
            if GetClientRect(hwnd, &mut rect).is_ok() {
                let w = rect.right - rect.left;
                let h = rect.bottom - rect.top;
                if w > 0 && h > 0 {
                    return Some((w, h));
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = frame;
        None
    }
}

/// Ensures the HWND keeps true `WS_POPUP` borderless styles (returns `true` if style was repaired).
fn ensure_borderless_popup_style(frame: &eframe::Frame) -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_BORDER,
            WS_CAPTION, WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_EX_DLGMODALFRAME, WS_EX_WINDOWEDGE,
            WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
        };

        let Some(hwnd) = frame_hwnd(frame) else {
            return false;
        };

        unsafe {
            let old_style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let new_style = (old_style
                & !(WS_CAPTION.0 | WS_BORDER.0 | WS_THICKFRAME.0 | WS_SYSMENU.0))
                | WS_POPUP.0
                | WS_CLIPSIBLINGS.0
                | WS_VISIBLE.0;

            let old_ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let new_ex =
                (old_ex & !(WS_EX_WINDOWEDGE.0 | WS_EX_DLGMODALFRAME.0)) | WS_EX_APPWINDOW.0;

            if old_style != new_style || old_ex != new_ex {
                SetWindowLongW(hwnd, GWL_STYLE, new_style as i32);
                SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex as i32);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return true;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = frame;
        false
    }
}

/// Applies a pixel-exact Win32 clipping region (`ExtCreateRegion` + `SetWindowRgn`) matching the
/// actual opaque silhouette of all four metal panel sprites fitted to the current `GetClientRect`.
/// Eliminates all outer dark background / corner halos without enabling WGL DWM transparency.
fn apply_panel_window_region(frame: &eframe::Frame) -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Gdi::{
            DeleteObject, ExtCreateRegion, SetWindowRgn, RDH_RECTANGLES, RGNDATA, RGNDATAHEADER,
        };

        let hwnd = frame_hwnd(frame)?;
        let (client_w, client_h) = current_client_size(frame)?;
        let rects = panel_region_rects(client_w, client_h);
        if rects.is_empty() {
            return None;
        }

        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;
        for &[l, t, r, b] in &rects {
            min_x = min_x.min(l);
            min_y = min_y.min(t);
            max_x = max_x.max(r);
            max_y = max_y.max(b);
        }

        let header = RGNDATAHEADER {
            dwSize: std::mem::size_of::<RGNDATAHEADER>() as u32,
            iType: RDH_RECTANGLES,
            nCount: rects.len() as u32,
            nRgnSize: (rects.len() * std::mem::size_of::<RECT>()) as u32,
            rcBound: RECT {
                left: min_x,
                top: min_y,
                right: max_x,
                bottom: max_y,
            },
        };

        // Pack RGNDATAHEADER followed by RECT entries into a 4-byte-aligned buffer.
        let header_words = std::mem::size_of::<RGNDATAHEADER>() / std::mem::size_of::<u32>();
        let rect_words = std::mem::size_of::<RECT>() / std::mem::size_of::<u32>();
        let mut buf = vec![0u32; header_words + rects.len() * rect_words];

        unsafe {
            std::ptr::write(buf.as_mut_ptr() as *mut RGNDATAHEADER, header);
            let rect_dst = buf.as_mut_ptr().add(header_words) as *mut RECT;
            for (i, &[left, top, right, bottom]) in rects.iter().enumerate() {
                std::ptr::write(
                    rect_dst.add(i),
                    RECT {
                        left,
                        top,
                        right,
                        bottom,
                    },
                );
            }

            let byte_len = (buf.len() * std::mem::size_of::<u32>()) as u32;
            let rgn = ExtCreateRegion(None, byte_len, buf.as_ptr() as *const RGNDATA);
            if !rgn.is_invalid() {
                // Windows takes ownership of `rgn` when SetWindowRgn succeeds (nonzero).
                if SetWindowRgn(hwnd, rgn, true) == 0 {
                    let _ = DeleteObject(rgn);
                } else {
                    return Some((client_w, client_h));
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        let _ = frame;
        None
    }
}

/// Converts the undecorated main window to a true Win32 `WS_POPUP` borderless window (zero
/// `WS_CAPTION` / DWM non-client frame offset across all Windows 10/11 OpenGL ICD drivers) and
/// places the panel at the primary monitor's top-right corner in physical pixels.
/// `width_nudge_px` is set to `1` on Frame 1 and `0` on Frame 2 so a full `SwapBuffers()` occurs
/// between sizes, forcing legacy WGL drivers to reallocate and re-anchor their backbuffer.
fn configure_borderless_top_right_window(
    ctx: &egui::Context,
    frame: &eframe::Frame,
    width_nudge_px: i32,
) {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
        };
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER,
        };

        let _ = ensure_borderless_popup_style(frame);

        if let Some(hwnd) = frame_hwnd(frame) {
            let scale = ctx.pixels_per_point().max(0.5);
            let w_phys = (COMPACT_SIZE[0] * scale).round() as i32 + width_nudge_px;
            let h_phys = (COMPACT_SIZE[1] * scale).round() as i32;
            let margin_phys = (SCREEN_EDGE_MARGIN * scale).round() as i32;

            unsafe {
                let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
                let mut info = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(hmon, &mut info).as_bool() {
                    let work = info.rcWork;
                    let x_phys = (work.right - w_phys - margin_phys).max(work.left);
                    let y_phys = work.top + margin_phys;
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        x_phys,
                        y_phys,
                        w_phys,
                        h_phys,
                        SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    return;
                }
            }
        }
    }

    #[cfg(not(windows))]
    let _ = (frame, width_nudge_px);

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

/// Paints a brushed vintage gunmetal rack faceplate with beveled rim and corner screws behind
/// the settings window contents so it harmonizes with the main metal switch console.
fn paint_rack_faceplate(ctx: &egui::Context) {
    let rect = ctx.screen_rect();
    let painter = ctx.layer_painter(egui::LayerId::background());

    // Base weathered gunmetal plate
    painter.rect_filled(rect, CornerRadius::ZERO, BG_CANVAS);

    // Subtle horizontal brushed-steel striations
    let mut y = rect.top() + 2.0;
    let mut idx = 0usize;
    while y < rect.bottom() - 2.0 {
        let color = if idx.is_multiple_of(2) {
            Color32::from_rgba_unmultiplied(255, 246, 232, 5)
        } else {
            Color32::from_rgba_unmultiplied(12, 10, 8, 9)
        };
        painter.line_segment(
            [Pos2::new(rect.left() + 2.0, y), Pos2::new(rect.right() - 2.0, y)],
            Stroke::new(1.0_f32, color),
        );
        y += 3.0;
        idx += 1;
    }

    // Outer metallic bevel (warm highlight top/left, deep iron shadow bottom/right)
    let inset = rect.shrink(1.0);
    painter.line_segment(
        [inset.left_top(), inset.right_top()],
        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(198, 188, 173, 75)),
    );
    painter.line_segment(
        [inset.left_top(), inset.left_bottom()],
        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(186, 176, 162, 55)),
    );
    painter.line_segment(
        [inset.left_bottom(), inset.right_bottom()],
        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(18, 15, 12, 170)),
    );
    painter.line_segment(
        [inset.right_top(), inset.right_bottom()],
        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(24, 20, 16, 150)),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0_f32, Color32::from_rgb(30, 27, 24)),
        egui::StrokeKind::Inside,
    );

    // Four vintage slotted corner screws echoing the main switch panel
    let o = 9.0;
    for (center, angle) in [
        (Pos2::new(rect.left() + o, rect.top() + o), 0.72_f32),
        (Pos2::new(rect.right() - o, rect.top() + o), -0.58_f32),
        (Pos2::new(rect.left() + o, rect.bottom() - o), -0.45_f32),
        (Pos2::new(rect.right() - o, rect.bottom() - o), 0.85_f32),
    ] {
        paint_corner_screw(&painter, center, 4.2, angle);
    }
}

fn paint_corner_screw(painter: &egui::Painter, center: Pos2, radius: f32, angle: f32) {
    // Dark recessed washer shadow
    painter.circle_filled(
        center + Vec2::new(0.6, 0.8),
        radius + 0.6,
        Color32::from_rgba_unmultiplied(14, 12, 10, 170),
    );
    // Metallic screw head
    painter.circle_filled(center, radius, Color32::from_rgb(122, 114, 102));
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(0.8_f32, Color32::from_rgb(56, 50, 44)),
    );
    // Top-left metallic highlight dot
    painter.circle_filled(
        center + Vec2::new(-radius * 0.32, -radius * 0.32),
        radius * 0.28,
        Color32::from_rgba_unmultiplied(230, 222, 208, 120),
    );
    // Slotted groove
    let dx = angle.cos() * (radius * 0.68);
    let dy = angle.sin() * (radius * 0.68);
    painter.line_segment(
        [
            Pos2::new(center.x - dx, center.y - dy),
            Pos2::new(center.x + dx, center.y + dy),
        ],
        Stroke::new(1.1_f32, Color32::from_rgb(38, 34, 30)),
    );
}

/// Paints a small vintage glass jewel pilot lamp reflecting current audio engine status.
fn paint_pilot_led(ui: &mut egui::Ui, status: &EngineStatus) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), egui::Sense::hover());
    let center = rect.center();
    let painter = ui.painter();

    let (body_col, glow_col) = match status {
        EngineStatus::Running { .. } => (
            ACCENT_LED_OK,
            Color32::from_rgba_unmultiplied(132, 198, 108, 52),
        ),
        EngineStatus::Starting => (
            ACCENT_LED_AMBER,
            Color32::from_rgba_unmultiplied(246, 186, 86, 62),
        ),
        EngineStatus::Error { .. } => (
            ACCENT_LED_RED,
            Color32::from_rgba_unmultiplied(232, 74, 46, 75),
        ),
        EngineStatus::Stopped => (
            Color32::from_rgb(96, 44, 38),
            Color32::from_rgba_unmultiplied(0, 0, 0, 0),
        ),
    };

    if glow_col.a() > 0 {
        painter.circle_filled(center, 7.5, glow_col);
    }
    // Dark brass bezel ring
    painter.circle_filled(center, 5.8, Color32::from_rgb(46, 38, 30));
    painter.circle_stroke(
        center,
        5.8,
        Stroke::new(0.8_f32, Color32::from_rgb(138, 122, 104)),
    );
    // Colored glass jewel
    painter.circle_filled(center, 4.1, body_col);
    // Specular glass highlight
    painter.circle_filled(
        center + Vec2::new(-1.3, -1.3),
        1.4,
        Color32::from_rgba_unmultiplied(255, 250, 238, 185),
    );
}

fn settings_card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let resp = egui::Frame::NONE
        .fill(BG_SURFACE)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });

    // Subtle inset groove highlight along bottom & dark shadow along top to feel recessed in metal.
    let r = resp.response.rect;
    let painter = ui.painter();
    painter.line_segment(
        [
            Pos2::new(r.left() + 4.0, r.top() + 1.0),
            Pos2::new(r.right() - 4.0, r.top() + 1.0),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(12, 10, 8, 120)),
    );
    painter.line_segment(
        [
            Pos2::new(r.left() + 4.0, r.bottom() - 0.5),
            Pos2::new(r.right() - 4.0, r.bottom() - 0.5),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(186, 174, 158, 45)),
    );
}

/// Sleek segmented metallic channel selector for 1..=4 channel cards, or ComboBox for 5+ channels.
fn channel_selector(ui: &mut egui::Ui, id: &str, ch_idx: &mut usize, total_channels: usize) {
    let count = total_channels.max(1);
    if count == 1 {
        *ch_idx = 0;
        ui.label(RichText::new("Ch 1 (모노)").size(12.0).color(TEXT_PRIMARY));
    } else if count <= 4 {
        egui::Frame::NONE
            .fill(BG_WELL)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(2))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    for idx in 0..count {
                        let selected = *ch_idx == idx;
                        let btn = egui::Button::new(
                            RichText::new(format!("Ch {}", idx + 1))
                                .size(11.5)
                                .strong()
                                .color(if selected {
                                    TEXT_ENGRAVED
                                } else {
                                    TEXT_SECONDARY
                                }),
                        )
                        .fill(if selected {
                            ACCENT_BRASS
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(if selected {
                            Stroke::new(1.0_f32, Color32::from_rgb(232, 182, 114))
                        } else {
                            Stroke::NONE
                        })
                        .corner_radius(CornerRadius::same(4))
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

fn has_vb_cable_installed(capture: &[AudioDeviceInfo], render: &[AudioDeviceInfo]) -> bool {
    capture.iter().chain(render.iter()).any(|dev| {
        let lower = dev.name.to_lowercase();
        lower.contains("vb-audio")
            || lower.contains("cable-a")
            || lower.contains("cable-b")
            || lower.contains("cable input")
            || lower.contains("cable output")
    })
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

    #[test]
    fn detects_vb_audio_virtual_cable_installation() {
        let scarlett = AudioDeviceInfo {
            id: "1".into(),
            name: "마이크(Scarlett 2i2 USB)".into(),
            flow: AudioFlow::Capture,
            mix_sample_rate: 48_000,
            mix_channels: 2,
            is_default: false,
        };
        assert!(!has_vb_cable_installed(std::slice::from_ref(&scarlett), &[]));

        let vb = AudioDeviceInfo {
            id: "2".into(),
            name: "CABLE-A Output (VB-Audio Cable A)".into(),
            flow: AudioFlow::Capture,
            mix_sample_rate: 48_000,
            mix_channels: 2,
            is_default: false,
        };
        assert!(has_vb_cable_installed(&[scarlett, vb], &[]));
    }
}
