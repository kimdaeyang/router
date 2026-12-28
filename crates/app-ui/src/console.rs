use eframe::egui::{
    self, pos2, vec2, ColorImage, CursorIcon, Id, Rect, Sense, TextureHandle, TextureOptions,
    ViewportCommand, WidgetInfo, WidgetType,
};
use std::sync::OnceLock;

pub const COMPACT_SIZE: [f32; 2] = [459.0, 103.0];

const PANEL_PHONE_NORMAL_PNG: &[u8] = include_bytes!("../assets/panel_phone_normal.png");
const PANEL_PHONE_PRESSED_PNG: &[u8] = include_bytes!("../assets/panel_phone_pressed.png");
const PANEL_MIC_NORMAL_PNG: &[u8] = include_bytes!("../assets/panel_mic_normal.png");
const PANEL_MIC_PRESSED_PNG: &[u8] = include_bytes!("../assets/panel_mic_pressed.png");

/// Actions emitted by a single frame of the vintage metal rack panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConsoleAction {
    pub set_broadcast: Option<bool>,
    pub toggle_settings: bool,
    pub close_app: bool,
}

struct PanelTextures {
    phone_normal: TextureHandle,
    phone_pressed: TextureHandle,
    mic_normal: TextureHandle,
    mic_pressed: TextureHandle,
}

#[derive(Default)]
pub struct Console {
    textures: Option<PanelTextures>,
}

fn decode_png_to_color_image(bytes: &[u8]) -> Result<ColorImage, String> {
    let icon = eframe::icon_data::from_png_bytes(bytes).map_err(|e| e.to_string())?;
    Ok(ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    ))
}

fn load_texture(ctx: &egui::Context, name: &str, bytes: &[u8]) -> TextureHandle {
    let image = decode_png_to_color_image(bytes).expect("embedded panel sprite PNG must decode");
    ctx.load_texture(name, image, TextureOptions::LINEAR)
}

impl Console {
    fn ensure_textures(&mut self, ctx: &egui::Context) -> &PanelTextures {
        self.textures.get_or_insert_with(|| PanelTextures {
            phone_normal: load_texture(ctx, "panel_phone_normal", PANEL_PHONE_NORMAL_PNG),
            phone_pressed: load_texture(ctx, "panel_phone_pressed", PANEL_PHONE_PRESSED_PNG),
            mic_normal: load_texture(ctx, "panel_mic_normal", PANEL_MIC_NORMAL_PNG),
            mic_pressed: load_texture(ctx, "panel_mic_pressed", PANEL_MIC_PRESSED_PNG),
        })
    }

    /// Renders the vintage metal panel fitted cleanly to the viewport rect so image and hitboxes
    /// never clip or drift at any Windows DPI scale (100%, 125%, 150%, 200%).
    pub fn paint(
        &mut self,
        ui: &mut egui::Ui,
        broadcast_active: bool,
        settings_open: bool,
    ) -> ConsoleAction {
        let avail = ui.max_rect();
        let panel_rect = fit_panel_rect(avail);
        let sx = panel_rect.width() / COMPACT_SIZE[0];
        let sy = panel_rect.height() / COMPACT_SIZE[1];
        let map_pt = |x: f32, y: f32| pos2(panel_rect.left() + x * sx, panel_rect.top() + y * sy);
        let map_rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
            Rect::from_min_max(map_pt(x0, y0), map_pt(x1, y1))
        };

        // Hitboxes scaled proportionally to the exact painted panel rect.
        let close_screw_rect = Rect::from_center_size(map_pt(19.0, 19.0), vec2(24.0 * sx, 24.0 * sy));
        let phone_rect = map_rect(48.0, 10.0, 138.0, 96.0);
        let lever_rect = map_rect(138.0, 18.0, 290.0, 96.0);
        let mic_rect = map_rect(290.0, 10.0, 354.0, 96.0);
        let settings_rect = Rect::from_center_size(map_pt(392.0, 50.0), vec2(68.0 * sx, 68.0 * sy));

        // 1. Register background metal plate FIRST (bottom-most hit-test layer in egui)
        //    so buttons registered after it always receive clicks first.
        let drag_resp = ui.interact(panel_rect, Id::new("panel_drag"), Sense::click_and_drag());
        if drag_resp.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        // 2. Register interactive controls AFTER background so they win hit-testing.
        let close_resp = ui
            .interact(close_screw_rect, Id::new("panel_close_screw"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("종료");
        close_resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "종료"));
        let phone_resp = ui
            .interact(phone_rect, Id::new("panel_phone_btn"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        phone_resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "사전통화 (작가)"));

        let lever_resp = ui
            .interact(lever_rect, Id::new("panel_lever_btn"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        lever_resp.widget_info(|| {
            WidgetInfo::labeled(
                WidgetType::Button,
                true,
                if broadcast_active {
                    "방송 종료 (작가로 전환)"
                } else {
                    "방송 준비 (믹서로 전환)"
                },
            )
        });

        let mic_resp = ui
            .interact(mic_rect, Id::new("panel_mic_btn"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        mic_resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "방송 연결 (믹서)"));

        let settings_resp = ui
            .interact(settings_rect, Id::new("panel_settings_btn"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        settings_resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "설정"));

        // Right-click menu on the panel to open settings or quit cleanly.
        let mut action = ConsoleAction::default();
        let attach_menu = |resp: &egui::Response, action: &mut ConsoleAction| {
            resp.context_menu(|ui| {
                if ui
                    .button(if settings_open {
                        "설정 닫기"
                    } else {
                        "설정 열기"
                    })
                    .clicked()
                {
                    action.toggle_settings = true;
                    ui.close_menu();
                }
                if ui.button("Router 종료").clicked() {
                    ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                }
            });
        };
        attach_menu(&drag_resp, &mut action);
        attach_menu(&settings_resp, &mut action);

        // 3. Draw the active metal panel sprite.
        let settings_pressed = settings_resp.is_pointer_button_down_on() || settings_open;
        let tex_id = {
            let textures = self.ensure_textures(ui.ctx());
            match (broadcast_active, settings_pressed) {
                (false, false) => textures.phone_normal.id(),
                (false, true) => textures.phone_pressed.id(),
                (true, false) => textures.mic_normal.id(),
                (true, true) => textures.mic_pressed.id(),
            }
        };

        ui.painter().image(
            tex_id,
            panel_rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );

        // 4. Emit actions from clicks.
        if close_resp.clicked() {
            action.close_app = true;
        }
        if settings_resp.clicked() {
            action.toggle_settings = true;
        }
        if lever_resp.clicked() {
            action.set_broadcast = Some(!broadcast_active);
        } else if phone_resp.clicked() {
            if broadcast_active {
                action.set_broadcast = Some(false);
            }
        } else if mic_resp.clicked() && !broadcast_active {
            action.set_broadcast = Some(true);
        }

        action
    }
}

/// Fits the 459:103 panel cleanly inside `avail` without clipping or distorting aspect ratio.
fn fit_panel_rect(avail: Rect) -> Rect {
    let w = avail.width().max(1.0);
    let h = avail.height().max(1.0);
    let aspect = COMPACT_SIZE[0] / COMPACT_SIZE[1];
    let (fit_w, fit_h) = if w / h > aspect {
        (h * aspect, h)
    } else {
        (w, w / aspect)
    };
    Rect::from_center_size(avail.center(), vec2(fit_w, fit_h))
}

struct PanelSilhouette {
    width: usize,
    height: usize,
    /// Minimum alpha at each `(x, y)` across all four embedded panel sprites.
    min_alpha: Vec<u8>,
}

impl PanelSilhouette {
    fn shared() -> &'static Self {
        static SILHOUETTE: OnceLock<PanelSilhouette> = OnceLock::new();
        SILHOUETTE.get_or_init(|| {
            let sprites = [
                PANEL_PHONE_NORMAL_PNG,
                PANEL_PHONE_PRESSED_PNG,
                PANEL_MIC_NORMAL_PNG,
                PANEL_MIC_PRESSED_PNG,
            ];
            let mut decoded = sprites.iter().map(|bytes| {
                decode_png_to_color_image(bytes).expect("embedded panel sprite PNG must decode")
            });
            let first = decoded.next().expect("at least one panel sprite");
            let width = first.size[0];
            let height = first.size[1];
            let mut min_alpha: Vec<u8> = first.pixels.iter().map(|c| c.a()).collect();
            for img in decoded {
                debug_assert_eq!(img.size, [width, height]);
                for (dst, px) in min_alpha.iter_mut().zip(img.pixels.iter()) {
                    *dst = (*dst).min(px.a());
                }
            }
            Self {
                width,
                height,
                min_alpha,
            }
        })
    }

    fn alpha_at(&self, x: isize, y: isize) -> f32 {
        if x < 0 || y < 0 || x >= self.width as isize || y >= self.height as isize {
            return 0.0;
        }
        self.min_alpha[y as usize * self.width + x as usize] as f32
    }

    /// Bilinearly samples the common alpha mask so high-DPI window regions stay smoothly curved.
    fn sample_alpha(&self, u: f32, v: f32) -> f32 {
        let x0 = u.floor() as isize;
        let y0 = v.floor() as isize;
        let fx = u - x0 as f32;
        let fy = v - y0 as f32;

        let a00 = self.alpha_at(x0, y0);
        let a10 = self.alpha_at(x0 + 1, y0);
        let a01 = self.alpha_at(x0, y0 + 1);
        let a11 = self.alpha_at(x0 + 1, y0 + 1);

        let top = a00 + (a10 - a00) * fx;
        let bot = a01 + (a11 - a01) * fx;
        top + (bot - top) * fy
    }
}

/// Computes merged horizontal pixel rectangles `(left, top, right, bottom)` matching the exact
/// opaque contour of all four metal panel sprites fitted into a physical client rect
/// `(client_w, client_h)`. Used with Win32 `ExtCreateRegion` + `SetWindowRgn` so transparent
/// outer margins and rounded corners are clipped away cleanly with zero dark halo.
pub fn panel_region_rects(client_w: i32, client_h: i32) -> Vec<[i32; 4]> {
    if client_w <= 0 || client_h <= 0 {
        return Vec::new();
    }

    let mask = PanelSilhouette::shared();
    let avail = Rect::from_min_size(pos2(0.0, 0.0), vec2(client_w as f32, client_h as f32));
    let panel = fit_panel_rect(avail);
    let fit_w = panel.width().max(1.0);
    let fit_h = panel.height().max(1.0);
    let sprite_w = mask.width as f32;
    let sprite_h = mask.height as f32;
    const ALPHA_THRESHOLD: f32 = 220.0;

    let mut rects: Vec<[i32; 4]> = Vec::new();
    for py in 0..client_h {
        let v = ((py as f32 + 0.5) - panel.top()) / fit_h * sprite_h - 0.5;
        let mut x_start = None;
        let mut x_end = 0;
        for px in 0..client_w {
            let u = ((px as f32 + 0.5) - panel.left()) / fit_w * sprite_w - 0.5;
            if mask.sample_alpha(u, v) >= ALPHA_THRESHOLD {
                if x_start.is_none() {
                    x_start = Some(px);
                }
                x_end = px + 1;
            }
        }
        if let Some(left) = x_start {
            let right = x_end;
            if let Some(last) = rects.last_mut() {
                if last[0] == left && last[2] == right && last[3] == py {
                    last[3] = py + 1;
                    continue;
                }
            }
            rects.push([left, py, right, py + 1]);
        }
    }
    rects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_panel_sprites_decode_to_expected_dimensions() {
        for (name, bytes) in [
            ("panel_phone_normal", PANEL_PHONE_NORMAL_PNG),
            ("panel_phone_pressed", PANEL_PHONE_PRESSED_PNG),
            ("panel_mic_normal", PANEL_MIC_NORMAL_PNG),
            ("panel_mic_pressed", PANEL_MIC_PRESSED_PNG),
        ] {
            let img = decode_png_to_color_image(bytes)
                .unwrap_or_else(|e| panic!("{name} failed to decode: {e}"));
            assert_eq!(img.size, [459, 103], "{name} unexpected dimensions");
        }
    }

    fn simulate_click(
        ctx: &egui::Context,
        console: &mut Console,
        pos: egui::Pos2,
        broadcast_active: bool,
        settings_open: bool,
    ) -> ConsoleAction {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(COMPACT_SIZE[0], COMPACT_SIZE[1]));
        let run_frame = |events: Vec<egui::Event>, console: &mut Console| -> ConsoleAction {
            let mut act = ConsoleAction::default();
            let raw = egui::RawInput {
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        act = console.paint(ui, broadcast_active, settings_open);
                    });
            });
            act
        };

        // Frame 1: warm up layout
        run_frame(vec![egui::Event::PointerMoved(pos)], console);
        // Frame 2: mouse down
        run_frame(
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            console,
        );
        // Frame 3: mouse up -> click fires
        run_frame(
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            console,
        )
    }

    #[test]
    fn clicking_lever_and_settings_button_fires_actions() {
        let ctx = egui::Context::default();
        let mut console = Console::default();

        // Click center toggle lever while in Phone mode -> switches to Broadcast (true)
        let lever_act = simulate_click(&ctx, &mut console, pos2(215.0, 55.0), false, false);
        assert_eq!(lever_act.set_broadcast, Some(true));
        assert!(!lever_act.toggle_settings);

        // Click center toggle lever while in Mic mode -> switches back to Phone (false)
        let lever_act2 = simulate_click(&ctx, &mut console, pos2(215.0, 55.0), true, false);
        assert_eq!(lever_act2.set_broadcast, Some(false));

        // Click circular Settings button -> toggles settings popup
        let set_act = simulate_click(&ctx, &mut console, pos2(392.0, 50.0), false, false);
        assert!(set_act.toggle_settings);
        assert_eq!(set_act.set_broadcast, None);

        // Click Mic icon directly -> switches to Broadcast
        let mic_act = simulate_click(&ctx, &mut console, pos2(315.0, 55.0), false, false);
        assert_eq!(mic_act.set_broadcast, Some(true));

        // Click Phone icon directly -> switches to Writer
        let phone_act = simulate_click(&ctx, &mut console, pos2(95.0, 55.0), true, false);
        assert_eq!(phone_act.set_broadcast, Some(false));

        // Click top-left screw -> closes app
        let close_act = simulate_click(&ctx, &mut console, pos2(19.0, 19.0), false, false);
        assert!(close_act.close_app);
        assert!(!close_act.toggle_settings);
        assert_eq!(close_act.set_broadcast, None);
    }

    #[test]
    fn panel_region_rects_clip_transparent_outer_margins_at_100_and_150_dpi() {
        let rects_100 = panel_region_rects(459, 103);
        assert!(!rects_100.is_empty());
        let top = rects_100.first().unwrap()[1];
        let bottom = rects_100.last().unwrap()[3];
        assert!((5..=7).contains(&top), "unexpected top bound: {top}");
        assert!((95..=97).contains(&bottom), "unexpected bottom bound: {bottom}");
        // Rounded top corner must be narrower than the middle body.
        let top_width = rects_100.first().unwrap()[2] - rects_100.first().unwrap()[0];
        let mid_rect = rects_100.iter().find(|r| r[1] <= 50 && r[3] > 50).unwrap();
        let mid_width = mid_rect[2] - mid_rect[0];
        assert!(top_width < mid_width, "top row should be narrower than body");

        let rects_150 = panel_region_rects(689, 155);
        assert!(!rects_150.is_empty());
        assert!(rects_150.first().unwrap()[1] >= 7);
        assert!(rects_150.last().unwrap()[3] <= 148);
    }
}
