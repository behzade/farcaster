use gpui::{AnyElement, IntoElement as _, PathBuilder, Pixels, Styled as _, canvas, point, px};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerAction {
    Send,
    Steer,
    Stop,
    Run,
}

impl ComposerAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Send => "Send",
            Self::Steer => "Steer",
            Self::Stop => "Stop",
            Self::Run => "Run",
        }
    }
}

pub fn composer_primary_action(
    has_content: bool,
    can_submit: bool,
    exact_command: bool,
    running: bool,
) -> Option<ComposerAction> {
    if !can_submit {
        return None;
    }
    if !has_content {
        return running.then_some(ComposerAction::Stop);
    }
    Some(if running {
        ComposerAction::Steer
    } else if exact_command {
        ComposerAction::Run
    } else {
        ComposerAction::Send
    })
}

pub struct ContextMeterColors {
    pub track: gpui::Rgba,
    pub normal: gpui::Rgba,
    pub warning: gpui::Rgba,
    pub error: gpui::Rgba,
}

pub fn context_meter(percent: Option<f64>, size: Pixels, colors: ContextMeterColors) -> AnyElement {
    canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let size = f32::from(bounds.size.width.min(bounds.size.height));
            let stroke = size * 16.0 / 256.0;
            let radius = size * 96.0 / 256.0;
            let center = bounds.center();
            let point_at = |progress: f32| {
                let angle = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * progress;
                point(
                    center.x + px(radius * angle.cos()),
                    center.y + px(radius * angle.sin()),
                )
            };
            let mut paint_arc = |fraction: f32, color| {
                let steps = (fraction * 64.0).ceil().max(1.0) as usize;
                let mut path = PathBuilder::stroke(px(stroke));
                path.move_to(point_at(0.0));
                for step in 1..=steps {
                    path.line_to(point_at(fraction * step as f32 / steps as f32));
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            paint_arc(1.0, colors.track);
            if let Some(percent) = percent.filter(|percent| *percent > 0.0) {
                let fraction = (percent.clamp(0.0, 100.0) / 100.0) as f32;
                let color = if percent > 90.0 {
                    colors.error
                } else if percent > 70.0 {
                    colors.warning
                } else {
                    colors.normal
                };
                paint_arc(fraction, color);
                for end in [point_at(0.0), point_at(fraction)] {
                    window.paint_quad(
                        gpui::fill(
                            gpui::Bounds::new(
                                end - point(px(stroke / 2.0), px(stroke / 2.0)),
                                gpui::size(px(stroke), px(stroke)),
                            ),
                            color,
                        )
                        .corner_radii(px(stroke / 2.0)),
                    );
                }
            }
        },
    )
    .size(size)
    .flex_none()
    .into_any_element()
}
