use crate::session::Snapshot;
use pulse_ui::{self as p, Palette, egui::*};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Fit,
    Fill,
    Pixels,
}

impl Scale {
    pub fn choices(&mut self, ui: &mut Ui) {
        ui.selectable_value(self, Self::Fit, "Fit")
            .on_hover_text("Show the whole screen");
        ui.selectable_value(self, Self::Fill, "Fill")
            .on_hover_text("Crop edges to fill the viewer");
        ui.selectable_value(self, Self::Pixels, "1:1")
            .on_hover_text("One image pixel per physical pixel; center crop");
    }

    fn extent(self, view: Vec2, image: Vec2, density: f32) -> Vec2 {
        let factors = view / image;
        image
            * match self {
                Self::Fit => factors.min_elem(),
                Self::Fill => factors.max_elem(),
                Self::Pixels => density.recip(),
            }
    }
}

#[derive(Default)]
pub struct Display {
    texture: Option<TextureHandle>,
    size: [usize; 2],
    frames: u64,
    bytes: u64,
    last: Option<Instant>,
    sample: Option<(Instant, u64, u64)>,
    fps: f32,
    speed: u64,
}

impl Display {
    pub fn update(&mut self, ctx: &Context, snapshot: Snapshot) {
        self.size = snapshot.size;
        self.frames = snapshot.frames;
        self.bytes = snapshot.bytes;
        self.last = Some(snapshot.received);
        if let Some(texture) = &mut self.texture {
            texture.set(snapshot.image, TextureOptions::LINEAR);
        } else {
            self.texture = Some(ctx.load_texture("Mirror", snapshot.image, TextureOptions::LINEAR));
        }
    }

    pub fn stats(&mut self, ui: &mut Ui, t: Palette, start: Instant) {
        let (at, frames, bytes) = self.sample.unwrap_or((start, 0, 0));
        let dt = at.elapsed().as_secs_f32();
        if dt >= 1. {
            self.fps = (self.frames - frames) as f32 / dt;
            self.speed = ((self.bytes - bytes) as f32 / dt) as u64;
            self.sample = Some((Instant::now(), self.frames, self.bytes));
        }
        if let Some(last) = self.last {
            let secs = start.elapsed().as_secs();
            let age = if last.elapsed() >= Duration::from_secs(2) {
                format!(" · Last frame {}s ago", last.elapsed().as_secs())
            } else {
                String::new()
            };
            ui.label(p::small(
                t,
                format!(
                    "{} × {}   ·   {:.1} fps   ·   {}/s   ·   {} total   ·   {:02}:{:02}{}",
                    self.size[0],
                    self.size[1],
                    self.fps,
                    p::bytes(self.speed),
                    p::bytes(self.bytes),
                    secs / 60,
                    secs % 60,
                    age,
                ),
            ));
        }
    }

    pub fn paint(&self, ui: &mut Ui, mode: Scale) -> Response {
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8, Color32::BLACK);
        if let Some(texture) = &self.texture {
            let scaled = mode.extent(
                area.size(),
                texture.size_vec2(),
                ui.ctx().pixels_per_point(),
            );
            painter.image(
                texture.id(),
                Rect::from_center_size(area.center(), scaled),
                Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                Color32::WHITE,
            );
        } else {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                "Waiting for the first frame…",
                p::bold(18.),
                Color32::WHITE,
            );
        }
        response
    }
}

#[test]
fn viewer_scales_without_distorting_the_source() {
    let bounds = vec2(800., 600.);
    let wide = vec2(1920., 1080.);
    assert_eq!(Scale::Fit.extent(bounds, wide, 2.), vec2(800., 450.));
    let fill = Scale::Fill.extent(bounds, wide, 2.);
    assert!(fill.x > 1066. && (fill.y - 600.).abs() < 0.01);
    assert_eq!(Scale::Pixels.extent(bounds, wide, 2.), vec2(960., 540.));
}
