use audio_engine::EngineStatus;
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Pos2, Rect, Sense, Stroke,
    StrokeKind, ViewportCommand, WidgetInfo, WidgetType,
};

pub const COMPACT_SIZE: [f32; 2] = [432.0, 124.0];
const DRAWER_HEIGHT: f32 = 480.0;
const TRAVEL: f64 = 0.30;
const RIPPLE: f64 = 0.40;
const SHELL: Color32 = Color32::from_rgb(43, 45, 48);
const EDGE: Color32 = Color32::from_rgb(79, 81, 83);
const INK: Color32 = Color32::from_rgb(240, 241, 241);
const MINT: Color32 = Color32::from_rgb(113, 248, 200);
const CORAL: Color32 = Color32::from_rgb(255, 117, 107);

#[derive(Default)]
pub struct Console {
    expanded_height: Option<f32>,
    drawer_progress: f32,
    light: RouteLight,
}

pub struct Drawer {
    pub rect: Rect,
    pub clip: Rect,
    pub settled: bool,
}

impl Console {
    pub fn resize(&mut self, ctx: &egui::Context, frame: &eframe::Frame, open: bool) {
        if open && self.expanded_height.is_none() {
            let height = drawer_window_height(ctx, frame);
            self.expanded_height = Some(height);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(COMPACT_SIZE[0], height)));
        }
        self.drawer_progress = ctx.animate_bool_with_time_and_easing(
            Id::new("settings_drawer"),
            open,
            0.25,
            egui::emath::easing::cubic_out,
        );
        if !open && self.drawer_progress == 0.0 && self.expanded_height.take().is_some() {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(COMPACT_SIZE.into()));
        }
    }

    pub fn route_changed(&mut self, time: f64, active: bool) {
        self.light.retarget(time, active);
    }

    pub fn paint(
        &self,
        ui: &mut egui::Ui,
        active: bool,
        settings_open: bool,
        status: &EngineStatus,
    ) -> (bool, bool) {
        let offset = ui.max_rect().min.to_vec2();
        let time = ui.input(|i| i.time);
        let (light, ripple) = self.light.at(time);
        let gear_center = pos2(389.0, 63.0) + offset;
        let body = Rect::from_min_max(pos2(6.0, 6.0), pos2(381.0, 117.0)).translate(offset);
        let neck = Rect::from_center_size(gear_center - vec2(20.0, 0.0), vec2(74.0, 65.0));
        let rail = Rect::from_min_max(pos2(30.0, 14.0), pos2(354.0, 60.0)).translate(offset);
        let drag = ui.interact(rail, Id::new("console_grab"), Sense::drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let painter = ui.painter();
        painter.rect_filled(body, 55, EDGE);
        painter.rect_filled(neck, 32, EDGE);
        painter.circle_filled(gear_center, 35.0, EDGE);
        painter.rect_filled(body.shrink(1.2), 54, SHELL);
        painter.rect_filled(neck.shrink(1.0), 31, SHELL);
        painter.circle_filled(gear_center, 34.0, SHELL);
        painter.line_segment(
            [pos2(62.0, 8.0) + offset, pos2(316.0, 8.0) + offset],
            Stroke::new(1.0_f32, Color32::from_white_alpha(18)),
        );

        let rail_y = 47.0 + offset.y;
        let route_start = pos2(76.0 + offset.x, rail_y);
        let route_end = pos2(307.0 + offset.x, rail_y);
        let center = route_start.lerp(route_end, light);
        let color = blend(MINT, CORAL, light);
        headphone(painter, pos2(44.0 + offset.x, rail_y));
        mixer(painter, pos2(340.0 + offset.x, rail_y));
        painter.line_segment([route_start, route_end], Stroke::new(3.5_f32, EDGE));
        if light > 0.0 {
            painter.line_segment(
                [route_start, center],
                Stroke::new(3.0_f32, CORAL.gamma_multiply(0.66)),
            );
        }
        if let Some(t) = ripple {
            for (delay, alpha) in [(0.0, 0.78), (0.18, 0.40)] {
                let t = ((t - delay) / (1.0 - delay)).clamp(0.0, 1.0);
                painter.circle_stroke(
                    route_end,
                    7.0 + 17.0 * t,
                    Stroke::new(1.7_f32, CORAL.gamma_multiply(alpha * (1.0 - t))),
                );
            }
        }
        painter.circle_filled(center, 12.0, color.gamma_multiply(0.16));
        painter.circle_filled(center, 8.0, color.gamma_multiply(0.28));
        painter.circle_filled(center, 4.9, color);

        let status_text = match status {
            EngineStatus::Running(_) if active => Some(("방송 연결", CORAL)),
            EngineStatus::Running(_) => None,
            EngineStatus::Starting => Some(("오디오 연결 중", INK)),
            EngineStatus::Stopped | EngineStatus::Error { .. } => {
                Some(("오디오 연결 필요", Color32::from_rgb(250, 203, 148)))
            }
        };
        if let Some((label, color)) = status_text {
            painter.text(
                pos2(192.0, 24.0) + offset,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(13.0),
                color,
            );
        }
        if let EngineStatus::Error { error, .. } = status {
            drag.on_hover_text(error.to_string());
        }

        let label = if active {
            "방송 종료"
        } else {
            "방송 준비"
        };
        let toggle_rect =
            Rect::from_min_max(pos2(30.0, 67.0), pos2(355.0, 106.0)).translate(offset);
        let toggle = ui.interact(toggle_rect, Id::new("broadcast_toggle"), Sense::click());
        toggle.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
        let press = ui
            .ctx()
            .animate_bool_responsive(toggle.id.with("press"), toggle.is_pointer_button_down_on());
        let toggle_rect = toggle_rect.translate(vec2(0.0, 1.8 * press));
        let fill = blend(
            Color32::from_rgb(52, 53, 56),
            Color32::from_rgb(202, 66, 60),
            light,
        );
        let fill = if toggle.hovered() {
            blend(fill, INK, 0.12)
        } else {
            fill
        };
        inset_button(painter, toggle_rect, 20, fill, toggle.has_focus());
        painter.text(
            toggle_rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(23.0),
            INK,
        );

        let gear_rect = Rect::from_center_size(gear_center, vec2(49.0, 49.0));
        let gear = ui.interact(gear_rect, Id::new("settings_toggle"), Sense::click());
        gear.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "설정"));
        let spin = ui
            .ctx()
            .animate_bool_with_time(gear.id.with("spin"), settings_open, 0.26);
        let gear_fill = if gear.hovered() || settings_open {
            EDGE
        } else {
            SHELL
        };
        inset_button(painter, gear_rect, 25, gear_fill, gear.has_focus());
        draw_gear(painter, gear_center, spin);
        gear.context_menu(|ui| {
            if ui.button("Router 종료").clicked() {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        });

        if self.light.in_motion(time) {
            ui.ctx().request_repaint();
        }
        (toggle.clicked(), gear.clicked())
    }

    pub fn drawer(&self, ui: &egui::Ui) -> Option<Drawer> {
        let height = self.expanded_height?;
        let t = self.drawer_progress;
        if t <= 0.0 || ui.max_rect().height() <= COMPACT_SIZE[1] {
            return None;
        }
        let top = COMPACT_SIZE[1] + 3.0;
        let offset = ui.max_rect().min.to_vec2();
        let end = height.min(ui.max_rect().height()) - 7.0;
        let clip = Rect::from_min_max(
            pos2(10.0, top),
            pos2(COMPACT_SIZE[0] - 10.0, egui::lerp(top..=end, t)),
        )
        .translate(offset);
        let rect = Rect::from_min_max(pos2(10.0, top), pos2(COMPACT_SIZE[0] - 10.0, end))
            .translate(offset - vec2(0.0, 22.0 * (1.0 - t)));
        let painter = ui.painter();
        for x in [89.0, 336.0] {
            painter.line_segment(
                [
                    pos2(x, 114.0) + offset,
                    pos2(x, (top + 2.0).min(clip.bottom() - offset.y)) + offset,
                ],
                Stroke::new(4.0_f32, EDGE.gamma_multiply(t)),
            );
        }
        let drawer = painter.with_clip_rect(clip);
        drawer.rect(
            rect,
            16,
            SHELL,
            Stroke::new(1.2_f32, EDGE),
            StrokeKind::Inside,
        );
        Some(Drawer {
            rect,
            clip,
            settled: t == 1.0,
        })
    }
}

#[derive(Default)]
struct RouteLight {
    start: f32,
    target: f32,
    started: Option<f64>,
}

impl RouteLight {
    fn retarget(&mut self, time: f64, active: bool) {
        self.start = self.at(time).0;
        self.target = if active { 1.0 } else { 0.0 };
        self.started = Some(time);
    }

    fn at(&self, time: f64) -> (f32, Option<f32>) {
        let Some(started) = self.started else {
            return (self.target, None);
        };
        let elapsed = time - started;
        let progress = (elapsed / TRAVEL).clamp(0.0, 1.0) as f32;
        let light = egui::lerp(
            self.start..=self.target,
            egui::emath::easing::cubic_out(progress),
        );
        let ripple = (elapsed - TRAVEL) / RIPPLE;
        (
            light,
            (self.target == 1.0 && (0.0..1.0).contains(&ripple)).then_some(ripple as f32),
        )
    }

    fn in_motion(&self, time: f64) -> bool {
        let duration = if self.target == 1.0 {
            TRAVEL + RIPPLE
        } else {
            TRAVEL
        };
        self.started
            .is_some_and(|started| time - started < duration)
    }
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |a, b| egui::lerp(f32::from(a)..=f32::from(b), t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn inset_button(p: &egui::Painter, rect: Rect, radius: u8, fill: Color32, focused: bool) {
    p.rect_filled(rect.expand(2.0), radius + 2, Color32::from_rgb(22, 23, 25));
    let border = if focused {
        MINT
    } else {
        Color32::from_white_alpha(46)
    };
    p.rect(
        rect,
        CornerRadius::same(radius),
        fill,
        Stroke::new(1.2_f32, border),
        StrokeKind::Inside,
    );
}

fn headphone(p: &egui::Painter, center: Pos2) {
    let band = (0..=16)
        .map(|i| {
            let angle = std::f32::consts::PI * i as f32 / 16.0;
            center + vec2(10.0 * angle.cos(), 1.0 - 12.0 * angle.sin())
        })
        .collect();
    p.add(egui::Shape::line(band, Stroke::new(2.0_f32, INK)));
    for x in [-10.0, 10.0] {
        p.rect_filled(
            Rect::from_center_size(center + vec2(x, 3.0), vec2(4.5, 10.0)),
            2,
            INK,
        );
    }
}

fn mixer(p: &egui::Painter, center: Pos2) {
    for (x, knob) in [(-7.0, -4.0), (0.0, 4.0), (7.0, -2.0)] {
        p.line_segment(
            [center + vec2(x, -10.0), center + vec2(x, 10.0)],
            Stroke::new(1.8_f32, INK),
        );
        p.rect_filled(
            Rect::from_center_size(center + vec2(x, knob), vec2(5.0, 4.0)),
            1,
            INK,
        );
    }
}

fn draw_gear(p: &egui::Painter, center: Pos2, spin: f32) {
    use std::f32::consts::TAU;
    for i in 0..8 {
        let a = TAU * (i as f32 + spin) / 8.0;
        let direction = vec2(a.cos(), a.sin());
        p.line_segment(
            [center + direction * 9.0, center + direction * 14.5],
            Stroke::new(3.2_f32, INK),
        );
    }
    p.circle_stroke(center, 8.9, Stroke::new(3.6_f32, INK));
}

fn drawer_window_height(ctx: &egui::Context, frame: &eframe::Frame) -> f32 {
    let preferred = COMPACT_SIZE[1] + DRAWER_HEIGHT;
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::{
            Foundation::{HWND, RECT},
            Graphics::Gdi::{
                GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            },
            UI::WindowsAndMessaging::{
                GetWindowRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            },
        };

        if let Ok(handle) = frame.window_handle() {
            if let RawWindowHandle::Win32(handle) = handle.as_raw() {
                let hwnd = HWND(handle.hwnd.get() as _);
                let scale = ctx.pixels_per_point();
                let mut window = RECT::default();
                let mut monitor = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                // Both rectangles are in physical pixels, including on a secondary monitor.
                unsafe {
                    if GetWindowRect(hwnd, &mut window).is_ok()
                        && GetMonitorInfoW(
                            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                            &mut monitor,
                        )
                        .as_bool()
                    {
                        let work = monitor.rcWork;
                        let height = preferred.min((work.bottom - work.top) as f32 / scale);
                        let top = window
                            .top
                            .min(work.bottom - (height * scale).ceil() as i32)
                            .max(work.top);
                        if top != window.top {
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                window.left,
                                top,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                        return height;
                    }
                }
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (ctx, frame);
    preferred
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_light_pulses_once_at_the_mixer_and_reverses_in_place() {
        let mut light = RouteLight::default();
        assert_eq!(light.at(0.0), (0.0, None));
        light.retarget(0.0, true);
        let (mid, ripple) = light.at(TRAVEL / 2.0);
        assert!((0.0..1.0).contains(&mid));
        assert!(ripple.is_none());
        light.retarget(TRAVEL / 2.0, false);
        assert_eq!(light.at(TRAVEL / 2.0), (mid, None));
        assert_eq!(light.at(TRAVEL * 2.0), (0.0, None));

        light.retarget(1.0, true);
        assert_eq!(light.at(1.0 + TRAVEL + 0.05).0, 1.0);
        assert!(light.at(1.0 + TRAVEL + 0.05).1.is_some());
        assert_eq!(light.at(2.0), (1.0, None));
        assert!(!light.in_motion(2.0));
    }
}
