use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _,
};

use crate::app::ui::theme::{MONO_FONT_FAMILY, theme};

const BAR_COUNT: usize = 24;

pub(in crate::app) struct Recording {
    pub(super) started: Instant,
    pub(super) seconds: u64,
    pub(super) levels: [f32; BAR_COUNT],
    _ticker: gpui::Task<()>,
}

impl Recording {
    pub(super) fn new(
        started: Instant,
        samples: async_channel::Receiver<f32>,
        cx: &mut gpui::App,
    ) -> Entity<Self> {
        cx.new(|cx| Self {
            started,
            seconds: started.elapsed().as_secs(),
            levels: [0.; BAR_COUNT],
            // Invalidate only the indicator, never the chat or the editor.
            _ticker: cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(64))
                        .await;
                    let peak = std::iter::from_fn(|| samples.try_recv().ok())
                        .take(samples.len())
                        .fold(0., f32::max);
                    if weak
                        .update(cx, |meter: &mut Self, cx| meter.tick(peak, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }),
        })
    }

    fn tick(&mut self, peak: f32, cx: &mut Context<Self>) {
        let seconds = self.started.elapsed().as_secs();
        if peak > 0. || self.levels.iter().any(|&value| value > 0.) {
            self.levels.rotate_left(1);
            self.levels[self.levels.len() - 1] = peak;
        } else if seconds == self.seconds {
            return;
        }
        self.seconds = seconds;
        cx.notify();
    }
}

impl gpui::Render for Recording {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = theme();
        let elapsed = format!("{}:{:02}", self.seconds / 60, self.seconds % 60);
        let waveform = div()
            .debug_selector(|| "voice-waveform".into())
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_end()
            .gap(t.size(2.))
            .children(self.levels.iter().enumerate().map(|(index, peak)| {
                div()
                    .when(index + 1 == self.levels.len(), |bar| {
                        bar.debug_selector(|| "voice-latest-level".into())
                    })
                    .flex_none()
                    .w(t.size(2.))
                    .h(t.size(2. + peak * 16.))
                    .rounded_full()
                    .bg(t.colors.error)
            }));
        div()
            .id("voice-recording")
            .debug_selector(|| "voice-recording".into())
            .role(gpui::Role::Status)
            .aria_label("Recording")
            .aria_value(elapsed.clone())
            .w_full()
            .h(t.size(20.))
            .flex()
            .items_center()
            .gap(t.size(6.))
            .child(
                div()
                    .flex_none()
                    .size(t.size(7.))
                    .rounded_full()
                    .bg(t.colors.error),
            )
            .child(
                div()
                    .debug_selector(|| "voice-duration".into())
                    .flex_none()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(t.type_scale.body)
                    .line_height(t.size(20.))
                    .text_color(t.colors.text)
                    .child(elapsed),
            )
            .child(waveform)
    }
}
