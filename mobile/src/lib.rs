#![cfg_attr(not(target_os = "android"), allow(dead_code))]

mod app;
mod rtl;
mod views;

#[cfg(target_os = "android")]
mod platform;

/// Desktop integration for the shared paired-session browser. Both roles use the
/// host's existing device key, approved peers and advertised machine name.
#[derive(Clone)]
pub struct DesktopHost {
    pub key: std::path::PathBuf,
    pub peers: fn() -> Vec<(farcaster_pairing::Peer, String)>,
    pub paired: fn(&farcaster_pairing::Peer) -> std::io::Result<()>,
    pub forget: fn(farcaster_pairing::DeviceId) -> std::io::Result<()>,
    pub name: fn() -> String,
    pub rename: fn(&str) -> std::io::Result<()>,
}

pub fn session_browser(
    checkpoint: std::path::PathBuf,
    host: DesktopHost,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> gpui::Entity<impl gpui::Render> {
    use gpui::AppContext as _;
    cx.new(|cx| app::SessionScreen::new(Some(checkpoint), Some(host), window, cx))
}
