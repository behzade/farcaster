use gpui::{AnyElement, IntoElement as _, ParentElement as _, Pixels, Styled as _, div, svg};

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

const CONTEXT_CIRCLE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"><circle cx="128" cy="128" r="96" fill="none" stroke="black" stroke-width="16"/></svg>"#;

pub fn context_meter(percent: Option<f64>, size: Pixels, colors: ContextMeterColors) -> AnyElement {
    // Rasterize into the SVG atlas so this small icon does not open a separate
    // full-window path render pass on wgpu.
    let mut ring = div().relative().size(size).flex_none().child(
        svg()
            .data(CONTEXT_CIRCLE)
            .size_full()
            .text_color(colors.track),
    );
    if let Some(percent) = percent.filter(|percent| *percent > 0.0) {
        let color = if percent > 90.0 {
            colors.error
        } else if percent > 70.0 {
            colors.warning
        } else {
            colors.normal
        };
        let arc;
        let data = if percent >= 100.0 {
            CONTEXT_CIRCLE
        } else {
            let circumference = std::f64::consts::TAU * 96.0;
            let length = circumference * percent / 100.0;
            arc = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256"><circle cx="128" cy="128" r="96" fill="none" stroke="black" stroke-width="16" stroke-linecap="round" stroke-dasharray="{length:.2} {circumference:.2}" transform="rotate(-90 128 128)"/></svg>"#
            );
            arc.as_bytes()
        };
        ring = ring.child(
            svg()
                .data(data)
                .absolute()
                .inset_0()
                .size_full()
                .text_color(color),
        );
    }
    ring.into_any_element()
}
