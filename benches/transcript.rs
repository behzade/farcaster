#![allow(dead_code, unused_imports)]

// Exercise the same runtime projection, event drain and views as the desktop app.
#[path = "../src/app/mod.rs"]
mod app;
pub(crate) use app::runtime;
pub(crate) use farcaster_access as access;
pub(crate) use farcaster_agents as agents;
pub(crate) use farcaster_agents::builtin_mcp;
pub(crate) use farcaster_agents::extensions as protocol;
pub(crate) use farcaster_conversation as conversation;
pub(crate) use farcaster_projects as projects;
pub(crate) use farcaster_repository as repository;
pub(crate) use farcaster_reviews as reviews;
pub(crate) use farcaster_sessions as sessions;
pub(crate) use farcaster_sessions::activity as agent_activity;
pub(crate) use farcaster_storage as storage;
pub(crate) use farcaster_utility as utility;

use app::{
    infrastructure::performance::percentile,
    ui::{assets, theme},
};
use gpui::TestApp;
use serde_json::{Value, json};
use std::{
    io::{self, Write as _},
    sync::Arc,
    time::{Duration, Instant},
};

const WARMUP_FRAMES: usize = 10;
const SAMPLE_FRAMES: usize = 60;
const HISTORY_SIZES: [usize; 3] = [200, 2_000, 10_000];

#[derive(Clone, Copy, Default)]
struct FrameSample {
    reduce: Duration,
    project_and_sync: Duration,
    draw: Duration,
    total: Duration,
}

fn main() -> io::Result<()> {
    let seed = tempfile::tempdir()?;
    let _isolation =
        app::infrastructure::isolation::install(seed.path()).expect("benchmark isolation");
    let stdout = io::stdout();
    let mut output = io::BufWriter::new(stdout.lock());
    writeln!(
        output,
        "history_items\tprojected_rows\tstage\tmedian_us\tp95_us\tmax_us"
    )?;
    for history_size in HISTORY_SIZES {
        run_scenario(history_size, &mut output)?;
    }
    output.flush()
}

fn run_scenario(history_size: usize, output: &mut impl io::Write) -> io::Result<()> {
    let platform = gpui_platform::current_platform(true);
    let mut app =
        TestApp::with_text_system_and_assets(platform.text_system(), Arc::new(assets::AppAssets));
    app.update(|cx| {
        gpui_component::init(cx);
        app::ui::primitives::init_tooltips(cx);
        assert!(
            assets::AppAssets.load_fonts(cx).is_ok(),
            "benchmark fonts should load"
        );
        theme::install_component_theme(cx);
    });
    let project = tempfile::tempdir()?;
    let (runtime, mut events) = runtime::RuntimeHandle::offline_for_test();
    let (_work, work_rx) = async_channel::unbounded();
    let (_workers, workers_rx) = async_channel::unbounded();
    let mut window = app.open_window(|window, cx| {
        app::FarcasterApp::new_offline_for_test(
            project.path().to_owned(),
            runtime,
            work_rx,
            workers_rx,
            window,
            cx,
        )
    });
    let mut conversation = Arc::new(conversation::ConversationState::default());
    let state = Arc::make_mut(&mut conversation);
    state.replace_history(&mock_history(history_size));
    state.begin_run();
    state.reduce(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
    state.reduce(&json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":0}}));
    let snapshot = |conversation| runtime::RuntimeSnapshot {
        conversation,
        project: project.path().into(),
        document_ready: true,
        status: "Working".into(),
        ..Default::default()
    };
    events.publish(snapshot(conversation.clone()));
    app.run_until_parked();
    window.draw();

    let event = json!({
        "type": "message_update",
        "assistantMessageEvent": {
            "type": "text_delta",
            "contentIndex": 0,
            "delta": " streamed-token"
        }
    });
    let mut samples = Vec::with_capacity(SAMPLE_FRAMES);
    for frame in 0..WARMUP_FRAMES + SAMPLE_FRAMES {
        let total_started = Instant::now();
        let state = Arc::make_mut(&mut conversation);
        state.reduce_deferred(&event);
        state.flush_live_projection();
        let reduce = total_started.elapsed();
        let projection_started = Instant::now();
        events.publish(snapshot(conversation.clone()));
        // GPUI may draw while processing queued work. The separate draw
        // below measures one explicit redraw after those tasks have settled.
        app.run_until_parked();
        let project_and_sync = projection_started.elapsed();
        let draw_started = Instant::now();
        window.draw();
        let sample = FrameSample {
            reduce,
            project_and_sync,
            draw: draw_started.elapsed(),
            total: total_started.elapsed(),
        };
        if frame >= WARMUP_FRAMES {
            samples.push(sample);
        }
    }
    let projected_rows = window.read(|view, cx| {
        assert!(Arc::ptr_eq(&view.snapshot.conversation, &conversation));
        let list = view.transcript_list(cx);
        assert!(
            list.viewport_height() > gpui::px(0.),
            "transcript must be visible"
        );
        list.item_count()
    });
    assert!(projected_rows > history_size);
    for (name, durations) in [
        (
            "reduce",
            samples.iter().map(|sample| sample.reduce).collect(),
        ),
        (
            "project+sync",
            samples
                .iter()
                .map(|sample| sample.project_and_sync)
                .collect(),
        ),
        ("draw", samples.iter().map(|sample| sample.draw).collect()),
        ("total", samples.iter().map(|sample| sample.total).collect()),
    ] {
        write_summary(output, history_size, projected_rows, name, durations)?;
    }

    let total_frames = WARMUP_FRAMES + SAMPLE_FRAMES;
    let frames_per_direction = total_frames.div_ceil(2);
    let mut scroll_draws = Vec::with_capacity(SAMPLE_FRAMES);
    for frame in 0..total_frames {
        let progress = frame % frames_per_direction;
        let row = progress.saturating_mul(projected_rows) / frames_per_direction;
        let row = if frame < frames_per_direction {
            row
        } else {
            projected_rows.saturating_sub(row + 1)
        };
        window.update(|view, _, cx| view.scroll_transcript_to_row(row, cx));
        let draw_started = Instant::now();
        window.draw();
        if frame >= WARMUP_FRAMES {
            scroll_draws.push(draw_started.elapsed());
        }
    }
    write_summary(
        output,
        history_size,
        projected_rows,
        "scroll-draw",
        scroll_draws,
    )?;
    Ok(())
}

fn mock_history(message_count: usize) -> Vec<Value> {
    (0..message_count)
        .map(|index| {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            json!({
                "role": role,
                "content": [{
                    "type": "text",
                    "text": format!(
                        "Message {index}: inspect the current implementation and report concrete evidence."
                    )
                }]
            })
        })
        .collect()
}

fn write_summary(
    output: &mut impl io::Write,
    history_items: usize,
    projected_rows: usize,
    stage: &str,
    mut samples: Vec<Duration>,
) -> io::Result<()> {
    samples.sort_unstable();
    let median = percentile(&samples, 50);
    let p95 = percentile(&samples, 95);
    let maximum = samples.last().copied().unwrap_or_default();
    writeln!(
        output,
        "{history_items}\t{projected_rows}\t{stage}\t{:.2}\t{:.2}\t{:.2}",
        micros(median),
        micros(p95),
        micros(maximum),
    )
}

fn micros(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000_000.0
}
