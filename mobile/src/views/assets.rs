use std::borrow::Cow;

use gpui::component::{Icon, IconNamed, Sizable as _};
use gpui::{
    AnyElement, App, AssetSource, Font, FontFallbacks, IntoElement, ParentElement, Pixels, Result,
    Rgba, SharedString, Styled, div, img, px,
};

pub(crate) const UI_FONT_FAMILY: &str = "IBM Plex Sans";
pub(crate) const FARSI_FONT_FAMILY: &str = "Vazirmatn";
pub(crate) const MONO_FONT_FAMILY: &str = "Lilex";

pub(crate) fn ui_font() -> Font {
    Font {
        family: UI_FONT_FAMILY.into(),
        fallbacks: Some(FontFallbacks::from_fonts(vec![FARSI_FONT_FAMILY.into()])),
        ..Font::default()
    }
}

pub(crate) fn load_fonts(cx: &App) -> Result<()> {
    cx.text_system().add_fonts(vec![
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-Italic.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-Medium.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-MediumItalic.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-SemiBold.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-SemiBoldItalic.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-Bold.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/ibm-plex-sans/IBMPlexSans-BoldItalic.ttf"
        )),
        Cow::Borrowed(include_bytes!("../../../assets/lilex/Lilex-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/lilex/Lilex-Bold.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/lilex/Lilex-Italic.ttf")),
        Cow::Borrowed(include_bytes!(
            "../../../assets/vazirmatn/Vazirmatn-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/vazirmatn/Vazirmatn-Medium.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/vazirmatn/Vazirmatn-SemiBold.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/vazirmatn/Vazirmatn-Bold.ttf"
        )),
    ])
}

const APP_ICON: &str = "icons/app/icon_256x256.png";

const ICON_PATHS: &[&str] = &[
    APP_ICON,
    "icons/workbench/antigravity.svg",
    "icons/workbench/pi.svg",
    "icons/workbench/opencode.svg",
    "icons/workbench/cursor.svg",
    "icons/workbench/codex.svg",
    "icons/workbench/claude.svg",
    "icons/phosphor/code.svg",
    "icons/phosphor/repeat.svg",
    "icons/phosphor/question.svg",
    "icons/phosphor/hourglass.svg",
    "icons/phosphor/archive.svg",
    "icons/phosphor/arrow-down.svg",
    "icons/phosphor/arrow-up.svg",
    "icons/phosphor/arrows-clockwise.svg",
    "icons/phosphor/caret-down.svg",
    "icons/phosphor/caret-right.svg",
    "icons/phosphor/chat-circle.svg",
    "icons/phosphor/chats.svg",
    "icons/phosphor/check.svg",
    "icons/phosphor/check-circle.svg",
    "icons/phosphor/copy.svg",
    "icons/phosphor/dots-three.svg",
    "icons/phosphor/eraser.svg",
    "icons/phosphor/folder.svg",
    "icons/phosphor/gear-six.svg",
    "icons/phosphor/globe.svg",
    "icons/phosphor/info.svg",
    "icons/phosphor/key.svg",
    "icons/phosphor/magnifying-glass.svg",
    "icons/phosphor/paint-roller.svg",
    "icons/phosphor/paperclip.svg",
    "icons/phosphor/pencil-simple.svg",
    "icons/phosphor/plus.svg",
    "icons/phosphor/shield.svg",
    "icons/phosphor/sidebar-simple.svg",
    "icons/phosphor/spinner-gap.svg",
    "icons/phosphor/stop.svg",
    "icons/phosphor/terminal-window.svg",
    "icons/phosphor/warning-circle.svg",
    "icons/phosphor/x.svg",
    "icons/phosphor/x-circle.svg",
];

pub(crate) struct MobileAssets;

impl AssetSource for MobileAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let path = match path {
            "icons/check.svg" => "icons/phosphor/check.svg",
            "icons/chevron-down.svg" => "icons/phosphor/caret-down.svg",
            "icons/chevron-right.svg" => "icons/phosphor/caret-right.svg",
            "icons/circle-check.svg" => "icons/phosphor/check-circle.svg",
            "icons/circle-x.svg" => "icons/phosphor/x-circle.svg",
            "icons/close.svg" => "icons/phosphor/x.svg",
            "icons/copy.svg" => "icons/phosphor/copy.svg",
            "icons/info.svg" => "icons/phosphor/info.svg",
            "icons/loader.svg" => "icons/phosphor/spinner-gap.svg",
            "icons/plus.svg" => "icons/phosphor/plus.svg",
            "icons/replace.svg" => "icons/phosphor/arrows-clockwise.svg",
            "icons/search.svg" => "icons/phosphor/magnifying-glass.svg",
            "icons/triangle-alert.svg" => "icons/phosphor/warning-circle.svg",
            other => other,
        };
        let bytes: Option<&'static [u8]> = match path {
            "icons/phosphor/archive.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/archive.svg"))
            }
            "icons/phosphor/hourglass.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/hourglass.svg"
            )),
            "icons/phosphor/question.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/question.svg"
            )),
            "icons/phosphor/repeat.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/repeat.svg"))
            }
            "icons/phosphor/code.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/code.svg"))
            }
            "icons/workbench/claude.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/claude.svg"))
            }
            "icons/workbench/codex.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/codex.svg"))
            }
            "icons/workbench/cursor.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/cursor.svg"))
            }
            "icons/workbench/opencode.svg" => Some(include_bytes!(
                "../../../assets/workbench-icons/opencode.svg"
            )),
            "icons/workbench/pi.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/pi.svg"))
            }
            "icons/workbench/antigravity.svg" => Some(include_bytes!(
                "../../../assets/workbench-icons/antigravity.svg"
            )),
            APP_ICON => Some(include_bytes!("../../../assets/icons/app/icon_256x256.png")),
            "icons/phosphor/arrow-down.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-down.svg"
            )),
            "icons/phosphor/arrow-up.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-up.svg"
            )),
            "icons/phosphor/arrows-clockwise.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrows-clockwise.svg"
            )),
            "icons/phosphor/caret-down.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/caret-down.svg"
            )),
            "icons/phosphor/caret-right.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/caret-right.svg"
            )),
            "icons/phosphor/chat-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/chat-circle.svg"
            )),
            "icons/phosphor/chats.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/chats.svg"))
            }
            "icons/phosphor/check.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/check.svg"))
            }
            "icons/phosphor/check-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/check-circle.svg"
            )),
            "icons/phosphor/copy.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/copy.svg"))
            }
            "icons/phosphor/dots-three.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/dots-three.svg"
            )),
            "icons/phosphor/eraser.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/eraser.svg"))
            }
            "icons/phosphor/folder.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/folder.svg"))
            }
            "icons/phosphor/gear-six.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/gear-six.svg"
            )),
            "icons/phosphor/globe.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/globe.svg"))
            }
            "icons/phosphor/info.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/info.svg"))
            }
            "icons/phosphor/key.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/key.svg"))
            }
            "icons/phosphor/magnifying-glass.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/magnifying-glass.svg"
            )),
            "icons/phosphor/paint-roller.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/paint-roller.svg"
            )),
            "icons/phosphor/paperclip.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/paperclip.svg"
            )),
            "icons/phosphor/pencil-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/pencil-simple.svg"
            )),
            "icons/phosphor/plus.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/plus.svg"))
            }
            "icons/phosphor/shield.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/shield.svg"))
            }
            "icons/phosphor/sidebar-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/sidebar-simple.svg"
            )),
            "icons/phosphor/spinner-gap.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/spinner-gap.svg"
            )),
            "icons/phosphor/stop.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/stop.svg"))
            }
            "icons/phosphor/terminal-window.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/terminal-window.svg"
            )),
            "icons/phosphor/warning-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/warning-circle.svg"
            )),
            "icons/phosphor/x.svg" => Some(include_bytes!("../../../assets/phosphor-icons/x.svg")),
            "icons/phosphor/x-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/x-circle.svg"
            )),
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICON_PATHS
            .iter()
            .filter(|candidate| candidate.starts_with(path))
            .map(|candidate| SharedString::from(*candidate))
            .collect())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MobileIcon {
    Archive,
    Hourglass,
    Question,
    Repeat,
    Code,
    Claude,
    Codex,
    Cursor,
    OpenCode,
    Pi,
    Antigravity,

    ArrowDown,
    ArrowUp,
    ArrowsClockwise,
    CaretDown,
    CaretRight,
    CheckCircle,
    Copy,
    DotsThree,
    Eraser,
    Folder,
    GearSix,
    Globe,
    Info,
    Key,
    MagnifyingGlass,
    PaintRoller,
    Paperclip,
    PencilSimple,
    Plus,
    Shield,
    SpinnerGap,
    Stop,
    TerminalWindow,
    WarningCircle,
    X,
    XCircle,
}

impl MobileIcon {
    pub(crate) fn for_harness(name: &str) -> Self {
        use farcaster_contracts::Backend;
        match name.parse::<Backend>() {
            Ok(Backend::Claude) => Self::Claude,
            Ok(Backend::Codex) => Self::Codex,
            Ok(Backend::Cursor) => Self::Cursor,
            Ok(Backend::OpenCode) => Self::OpenCode,
            Ok(Backend::Pi) => Self::Pi,
            Ok(Backend::Antigravity) => Self::Antigravity,
            Err(_) => Self::Code,
        }
    }
}

impl IconNamed for MobileIcon {
    fn path(self) -> SharedString {
        let name = match self {
            Self::Archive => "archive",
            Self::Hourglass => "hourglass",
            Self::Question => "question",
            Self::Repeat => "repeat",
            Self::Code => "code",
            Self::Claude => return "icons/workbench/claude.svg".into(),
            Self::Codex => return "icons/workbench/codex.svg".into(),
            Self::Cursor => return "icons/workbench/cursor.svg".into(),
            Self::OpenCode => return "icons/workbench/opencode.svg".into(),
            Self::Pi => return "icons/workbench/pi.svg".into(),
            Self::Antigravity => return "icons/workbench/antigravity.svg".into(),
            Self::ArrowDown => "arrow-down",
            Self::ArrowUp => "arrow-up",
            Self::ArrowsClockwise => "arrows-clockwise",
            Self::CaretDown => "caret-down",
            Self::CaretRight => "caret-right",
            Self::CheckCircle => "check-circle",
            Self::Copy => "copy",
            Self::DotsThree => "dots-three",
            Self::Eraser => "eraser",
            Self::Folder => "folder",
            Self::GearSix => "gear-six",
            Self::Globe => "globe",
            Self::Info => "info",
            Self::Key => "key",
            Self::MagnifyingGlass => "magnifying-glass",
            Self::PaintRoller => "paint-roller",
            Self::Paperclip => "paperclip",
            Self::PencilSimple => "pencil-simple",
            Self::Plus => "plus",
            Self::Shield => "shield",
            Self::SpinnerGap => "spinner-gap",
            Self::Stop => "stop",
            Self::TerminalWindow => "terminal-window",
            Self::WarningCircle => "warning-circle",
            Self::X => "x",
            Self::XCircle => "x-circle",
        };
        format!("icons/phosphor/{name}.svg").into()
    }
}

pub(crate) fn icon(icon: MobileIcon, size: Pixels) -> Icon {
    Icon::new(icon).with_size(size)
}

pub(crate) fn microphone(color: Rgba) -> gpui::Div {
    div()
        .relative()
        .size(px(18.))
        .child(
            div()
                .absolute()
                .left(px(6.))
                .top(px(1.))
                .w(px(6.))
                .h(px(10.))
                .rounded_full()
                .border(px(1.5))
                .border_color(color),
        )
        .child(
            div()
                .absolute()
                .left(px(3.))
                .top(px(7.))
                .w(px(12.))
                .h(px(8.))
                .border_b(px(1.5))
                .border_l(px(1.5))
                .border_r(px(1.5))
                .rounded_b(px(6.))
                .border_color(color),
        )
        .child(
            div()
                .absolute()
                .left(px(8.25))
                .top(px(14.))
                .w(px(1.5))
                .h(px(3.))
                .bg(color),
        )
}

/// Crisp 3-finder QR glyph constructed from GPUI rectangles.
pub(crate) fn qr_glyph(size: f32, color: Rgba) -> AnyElement {
    let finder = (size * 0.38).round().max(5.0);
    let border = (size * 0.11).round().max(1.5);
    let dot = (size * 0.16).round().max(2.0);
    let box_finder = |top: bool, left: bool| {
        div()
            .absolute()
            .when(top, |d| d.top_0())
            .when(!top, |d| d.bottom_0())
            .when(left, |d| d.left_0())
            .when(!left, |d| d.right_0())
            .size(px(finder))
            .border(px(border))
            .border_color(color)
            .rounded(px(1.5))
    };
    use gpui::prelude::FluentBuilder as _;
    div()
        .relative()
        .size(px(size))
        .child(box_finder(true, true))
        .child(box_finder(true, false))
        .child(box_finder(false, true))
        .child(
            div()
                .absolute()
                .bottom(px(finder * 0.55))
                .right(px(finder * 0.55))
                .size(px(dot))
                .bg(color),
        )
        .child(
            div()
                .absolute()
                .bottom_0()
                .right_0()
                .size(px(dot))
                .bg(color),
        )
        .into_any_element()
}

pub(crate) fn brand_mark(size: f32) -> AnyElement {
    img(APP_ICON).size(px(size)).into_any_element()
}
