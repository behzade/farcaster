use crate::agents::Backend;
use std::borrow::Cow;

use gpui::{App, AssetSource, Result, SharedString};
use gpui_component::IconNamed;

const ICON_ROOT: &str = "icons/phosphor";
const ICON_PATHS: [&str; 81] = [
    "icons/phosphor/archive.svg",
    "icons/phosphor/arrows-clockwise.svg",
    "icons/phosphor/arrows-out.svg",
    "icons/phosphor/arrow-counter-clockwise.svg",
    "icons/phosphor/arrow-down.svg",
    "icons/phosphor/arrow-square-out.svg",
    "icons/phosphor/arrow-left.svg",
    "icons/phosphor/arrow-up.svg",
    "icons/phosphor/binoculars.svg",
    "icons/phosphor/caret-down.svg",
    "icons/phosphor/caret-left.svg",
    "icons/phosphor/caret-right.svg",
    "icons/phosphor/chat-circle.svg",
    "icons/phosphor/chat-circle-dots.svg",
    "icons/phosphor/chats.svg",
    "icons/phosphor/chalkboard.svg",
    "icons/phosphor/check.svg",
    "icons/phosphor/check-circle.svg",
    "icons/phosphor/code.svg",
    "icons/phosphor/copy.svg",
    "icons/phosphor/dots-six-vertical.svg",
    "icons/phosphor/dots-three.svg",
    "icons/phosphor/download-simple.svg",
    "icons/phosphor/eraser.svg",
    "icons/phosphor/eye.svg",
    "icons/phosphor/eye-slash.svg",
    "icons/phosphor/folder.svg",
    "icons/phosphor/folder-plus.svg",
    "icons/phosphor/funnel-simple.svg",
    "icons/phosphor/gear-six.svg",
    "icons/phosphor/git-branch.svg",
    "icons/phosphor/git-fork.svg",
    "icons/phosphor/globe.svg",
    "icons/phosphor/wifi-high.svg",
    "icons/phosphor/hammer.svg",
    "icons/phosphor/hourglass.svg",
    "icons/phosphor/info.svg",
    "icons/phosphor/key.svg",
    "icons/phosphor/keyboard.svg",
    "icons/phosphor/list.svg",
    "icons/phosphor/list-checks.svg",
    "icons/phosphor/magnifying-glass.svg",
    "icons/phosphor/microscope.svg",
    "icons/phosphor/minus.svg",
    "icons/phosphor/paint-roller.svg",
    "icons/phosphor/paperclip.svg",
    "icons/phosphor/pencil-simple.svg",
    "icons/phosphor/plus.svg",
    "icons/phosphor/question.svg",
    "icons/phosphor/repeat.svg",
    "icons/phosphor/robot.svg",
    "icons/phosphor/shield.svg",
    "icons/phosphor/sidebar-simple.svg",
    "icons/phosphor/sign-in.svg",
    "icons/phosphor/sign-out.svg",
    "icons/phosphor/spinner-gap.svg",
    "icons/phosphor/stop.svg",
    "icons/phosphor/terminal-window.svg",
    "icons/phosphor/text-aa.svg",
    "icons/phosphor/trash.svg",
    "icons/phosphor/tray.svg",
    "icons/phosphor/upload-simple.svg",
    "icons/phosphor/warning-circle.svg",
    "icons/phosphor/x.svg",
    "icons/phosphor/x-circle.svg",
    "icons/workbench/antigravity.svg",
    "icons/workbench/claude.svg",
    "icons/workbench/codex.svg",
    "icons/workbench/cursor.svg",
    "icons/workbench/google.svg",
    "icons/workbench/ghostty.svg",
    "icons/workbench/helix.svg",
    "icons/workbench/neovim.svg",
    "icons/workbench/opencode.svg",
    "icons/workbench/pi.svg",
    "icons/workbench/micro.svg",
    "icons/workbench/emacs.svg",
    "icons/workbench/nano.svg",
    "icons/workbench/vim.svg",
    "icons/workbench/vscode.svg",
    "icons/workbench/zed.svg",
];

pub(crate) struct AppAssets;

impl AppAssets {
    pub(crate) fn load_fonts(&self, cx: &App) -> Result<()> {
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
            Cow::Borrowed(include_bytes!("../../../assets/lilex/Lilex-BoldItalic.ttf")),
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
}

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let path = match path {
            "icons/case-sensitive.svg" => "icons/phosphor/text-aa.svg",
            "icons/check.svg" => "icons/phosphor/check.svg",
            "icons/chevron-down.svg" => "icons/phosphor/caret-down.svg",
            "icons/chevron-left.svg" => "icons/phosphor/caret-left.svg",
            "icons/chevron-right.svg" => "icons/phosphor/caret-right.svg",
            "icons/circle-check.svg" => "icons/phosphor/check-circle.svg",
            "icons/circle-x.svg" => "icons/phosphor/x-circle.svg",
            "icons/close.svg" => "icons/phosphor/x.svg",
            "icons/external-link.svg" => "icons/phosphor/arrow-square-out.svg",
            "icons/eye.svg" => "icons/phosphor/eye.svg",
            "icons/eye-off.svg" => "icons/phosphor/eye-slash.svg",
            "icons/inbox.svg" => "icons/phosphor/tray.svg",
            "icons/info.svg" => "icons/phosphor/info.svg",
            "icons/loader.svg" => "icons/phosphor/spinner-gap.svg",
            "icons/plus.svg" => "icons/phosphor/plus.svg",
            "icons/replace.svg" => "icons/phosphor/arrows-clockwise.svg",
            "icons/search.svg" => "icons/phosphor/magnifying-glass.svg",
            "icons/triangle-alert.svg" => "icons/phosphor/warning-circle.svg",
            "icons/copy.svg" => "icons/phosphor/copy.svg",
            "icons/minus.svg" => "icons/phosphor/minus.svg",
            path => path,
        };
        if let Some(bytes) = super::file_icons::load(path) {
            return Ok(Some(bytes));
        }
        let bytes: Option<&'static [u8]> = match path {
            "icons/phosphor/archive.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/archive.svg"))
            }
            "icons/phosphor/arrows-clockwise.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrows-clockwise.svg"
            )),
            "icons/phosphor/arrows-out.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrows-out.svg"
            )),
            "icons/phosphor/arrow-counter-clockwise.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-counter-clockwise.svg"
            )),
            "icons/phosphor/arrow-down.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-down.svg"
            )),
            "icons/phosphor/arrow-square-out.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-square-out.svg"
            )),
            "icons/phosphor/arrow-left.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-left.svg"
            )),
            "icons/phosphor/arrow-up.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/arrow-up.svg"
            )),
            "icons/phosphor/binoculars.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/binoculars.svg"
            )),
            "icons/phosphor/caret-down.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/caret-down.svg"
            )),
            "icons/phosphor/caret-left.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/caret-left.svg"
            )),
            "icons/phosphor/caret-right.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/caret-right.svg"
            )),
            "icons/phosphor/chat-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/chat-circle.svg"
            )),
            "icons/phosphor/chat-circle-dots.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/chat-circle-dots.svg"
            )),
            "icons/phosphor/chalkboard.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/chalkboard.svg"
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
            "icons/phosphor/code.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/code.svg"))
            }
            "icons/phosphor/copy.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/copy.svg"))
            }
            "icons/phosphor/dots-six-vertical.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/dots-six-vertical.svg"
            )),
            "icons/phosphor/dots-three.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/dots-three.svg"
            )),
            "icons/phosphor/download-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/download-simple.svg"
            )),
            "icons/phosphor/eraser.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/eraser.svg"))
            }
            "icons/phosphor/eye.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/eye.svg"))
            }
            "icons/phosphor/eye-slash.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/eye-slash.svg"
            )),
            "icons/phosphor/pencil-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/pencil-simple.svg"
            )),
            "icons/phosphor/paperclip.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/paperclip.svg"
            )),
            "icons/phosphor/plus.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/plus.svg"))
            }
            "icons/phosphor/question.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/question.svg"
            )),
            "icons/phosphor/repeat.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/repeat.svg"))
            }
            "icons/phosphor/folder.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/folder.svg"))
            }
            "icons/phosphor/folder-plus.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/folder-plus.svg"
            )),
            "icons/phosphor/wifi-high.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/wifi-high.svg"
            )),
            "icons/phosphor/globe.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/globe.svg"))
            }
            "icons/phosphor/git-fork.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/git-fork.svg"
            )),
            "icons/phosphor/funnel-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/funnel-simple.svg"
            )),
            "icons/phosphor/gear-six.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/gear-six.svg"
            )),
            "icons/phosphor/git-branch.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/git-branch.svg"
            )),
            "icons/phosphor/hammer.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/hammer.svg"))
            }
            "icons/phosphor/hourglass.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/hourglass.svg"
            )),
            "icons/phosphor/info.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/info.svg"))
            }
            "icons/phosphor/key.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/key.svg"))
            }
            "icons/phosphor/keyboard.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/keyboard.svg"
            )),
            "icons/phosphor/list.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/list.svg"))
            }
            "icons/phosphor/list-checks.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/list-checks.svg"
            )),
            "icons/phosphor/magnifying-glass.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/magnifying-glass.svg"
            )),
            "icons/phosphor/microscope.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/microscope.svg"
            )),
            "icons/phosphor/minus.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/minus.svg"))
            }
            "icons/phosphor/paint-roller.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/paint-roller.svg"
            )),
            "icons/phosphor/robot.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/robot.svg"))
            }
            "icons/phosphor/shield.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/shield.svg"))
            }
            "icons/phosphor/sidebar-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/sidebar-simple.svg"
            )),
            "icons/phosphor/sign-in.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/sign-in.svg"))
            }
            "icons/phosphor/sign-out.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/sign-out.svg"
            )),
            "icons/phosphor/spinner-gap.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/spinner-gap.svg"
            )),
            "icons/phosphor/stack.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/stack.svg"))
            }
            "icons/phosphor/stop.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/stop.svg"))
            }
            "icons/phosphor/terminal-window.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/terminal-window.svg"
            )),
            "icons/phosphor/text-aa.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/text-aa.svg"))
            }
            "icons/phosphor/trash.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/trash.svg"))
            }
            "icons/phosphor/tray.svg" => {
                Some(include_bytes!("../../../assets/phosphor-icons/tray.svg"))
            }
            "icons/phosphor/upload-simple.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/upload-simple.svg"
            )),
            "icons/phosphor/warning-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/warning-circle.svg"
            )),
            "icons/phosphor/x.svg" => Some(include_bytes!("../../../assets/phosphor-icons/x.svg")),
            "icons/phosphor/x-circle.svg" => Some(include_bytes!(
                "../../../assets/phosphor-icons/x-circle.svg"
            )),
            "icons/workbench/codex.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/codex.svg"))
            }
            "icons/workbench/cursor.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/cursor.svg"))
            }
            "icons/workbench/google.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/google.svg"))
            }
            "icons/workbench/claude.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/claude.svg"))
            }
            "icons/workbench/antigravity.svg" => Some(include_bytes!(
                "../../../assets/workbench-icons/antigravity.svg"
            )),
            "icons/workbench/ghostty.svg" => Some(include_bytes!(
                "../../../assets/workbench-icons/ghostty.svg"
            )),
            "icons/workbench/helix.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/helix.svg"))
            }
            "icons/workbench/neovim.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/neovim.svg"))
            }
            "icons/workbench/opencode.svg" => Some(include_bytes!(
                "../../../assets/workbench-icons/opencode.svg"
            )),
            "icons/workbench/pi.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/pi.svg"))
            }
            "icons/workbench/micro.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/micro.svg"))
            }
            "icons/workbench/emacs.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/emacs.svg"))
            }
            "icons/workbench/nano.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/nano.svg"))
            }
            "icons/workbench/vim.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/vim.svg"))
            }
            "icons/workbench/vscode.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/vscode.svg"))
            }
            "icons/workbench/zed.svg" => {
                Some(include_bytes!("../../../assets/workbench-icons/zed.svg"))
            }
            _ => None,
        };
        Ok(bytes.map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICON_PATHS
            .iter()
            .chain(super::file_icons::ASSETS.iter().map(|(name, _)| name))
            .filter(|icon_path| icon_path.starts_with(path))
            .map(|icon_path| SharedString::from(*icon_path))
            .collect())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AppIcon {
    Antigravity,
    Archive,
    ArrowsClockwise,
    ArrowsOut,
    ArrowCounterClockwise,
    ArrowDown,
    ArrowLeft,
    ArrowSquareOut,
    CaretLeft,
    ArrowUp,
    Binoculars,
    CaretDown,
    CaretRight,
    ChatCircle,
    ChatCircleDots,
    Chats,
    #[cfg(test)]
    Chalkboard,
    Check,
    CheckCircle,
    Claude,
    Code,
    Codex,
    Copy,
    Cursor,
    Google,
    DotsThree,
    #[cfg(test)]
    DownloadSimple,
    Eraser,
    Eye,
    Folder,
    FolderPlus,
    FunnelSimple,
    GearSix,
    Ghostty,
    GitBranch,
    GitFork,
    Globe,
    Helix,
    Hourglass,
    Key,
    Keyboard,
    List,
    ListChecks,
    MagnifyingGlass,
    Minus,
    Neovim,
    OpenCode,
    PaintRoller,
    Paperclip,
    PencilSimple,
    Pi,
    Plus,
    Question,
    Repeat,
    Robot,
    Shield,
    #[cfg(test)]
    SidebarLeft,
    SignOut,
    SpinnerGap,
    Stop,
    TerminalWindow,
    TextAa,
    Trash,
    #[cfg(test)]
    UploadSimple,
    WarningCircle,
    WifiHigh,
    Micro,
    Emacs,
    Nano,
    Vim,
    VsCode,
    Zed,
    X,
    XCircle,
}

impl AppIcon {
    pub(crate) fn for_editor(editor: crate::storage::EditorChoice) -> Self {
        match editor {
            crate::storage::EditorChoice::Neovim => Self::Neovim,
            crate::storage::EditorChoice::VsCode => Self::VsCode,
            crate::storage::EditorChoice::Zed => Self::Zed,
            crate::storage::EditorChoice::Helix => Self::Helix,
            crate::storage::EditorChoice::Micro => Self::Micro,
            crate::storage::EditorChoice::Emacs => Self::Emacs,
            crate::storage::EditorChoice::Nano => Self::Nano,
            crate::storage::EditorChoice::Vim => Self::Vim,
            crate::storage::EditorChoice::Custom => Self::Code,
        }
    }

    pub(crate) fn for_harness(harness: impl Into<Option<Backend>>) -> Self {
        let Some(harness) = harness.into() else {
            return Self::Code;
        };
        match harness {
            Backend::Pi => Self::Pi,
            Backend::Codex => Self::Codex,
            Backend::Cursor => Self::Cursor,
            Backend::OpenCode => Self::OpenCode,
            Backend::Claude => Self::Claude,
            Backend::Antigravity => Self::Antigravity,
        }
    }
}

impl IconNamed for AppIcon {
    fn path(self) -> SharedString {
        let name = match self {
            Self::Antigravity => return "icons/workbench/antigravity.svg".into(),
            Self::Archive => "archive",
            Self::ArrowsClockwise => "arrows-clockwise",
            Self::ArrowsOut => "arrows-out",
            Self::ArrowCounterClockwise => "arrow-counter-clockwise",
            Self::ArrowDown => "arrow-down",
            Self::ArrowLeft => "arrow-left",
            Self::ArrowSquareOut => "arrow-square-out",
            Self::CaretLeft => "caret-left",
            Self::ArrowUp => "arrow-up",
            Self::Binoculars => "binoculars",
            Self::CaretDown => "caret-down",
            Self::CaretRight => "caret-right",
            Self::ChatCircle => "chat-circle",
            Self::ChatCircleDots => "chat-circle-dots",
            Self::Chats => "chats",
            #[cfg(test)]
            Self::Chalkboard => "chalkboard",
            Self::Check => "check",
            Self::CheckCircle => "check-circle",
            Self::Claude => return "icons/workbench/claude.svg".into(),
            Self::Code => "code",
            Self::Codex => return "icons/workbench/codex.svg".into(),
            Self::Copy => "copy",
            Self::Cursor => return "icons/workbench/cursor.svg".into(),
            Self::Google => return "icons/workbench/google.svg".into(),
            Self::DotsThree => "dots-three",
            #[cfg(test)]
            Self::DownloadSimple => "download-simple",
            Self::Eraser => "eraser",
            Self::Eye => "eye",
            Self::Folder => "folder",
            Self::FolderPlus => "folder-plus",
            Self::FunnelSimple => "funnel-simple",
            Self::GearSix => "gear-six",
            Self::Ghostty => return "icons/workbench/ghostty.svg".into(),
            Self::GitBranch => "git-branch",
            Self::GitFork => "git-fork",
            Self::Globe => "globe",
            Self::Helix => return "icons/workbench/helix.svg".into(),
            Self::Micro => return "icons/workbench/micro.svg".into(),
            Self::Emacs => return "icons/workbench/emacs.svg".into(),
            Self::Nano => return "icons/workbench/nano.svg".into(),
            Self::Vim => return "icons/workbench/vim.svg".into(),
            Self::Hourglass => "hourglass",
            Self::Key => "key",
            Self::Keyboard => "keyboard",
            Self::List => "list",
            Self::ListChecks => "list-checks",
            Self::MagnifyingGlass => "magnifying-glass",
            Self::Minus => "minus",
            Self::Neovim => return "icons/workbench/neovim.svg".into(),
            Self::OpenCode => return "icons/workbench/opencode.svg".into(),
            Self::PaintRoller => "paint-roller",
            Self::Paperclip => "paperclip",
            Self::PencilSimple => "pencil-simple",
            Self::Pi => return "icons/workbench/pi.svg".into(),
            Self::Plus => "plus",
            Self::Question => "question",
            Self::Repeat => "repeat",
            Self::Robot => "robot",
            Self::Shield => "shield",
            #[cfg(test)]
            Self::SidebarLeft => "sidebar-simple",
            Self::SignOut => "sign-out",
            Self::SpinnerGap => "spinner-gap",
            Self::Stop => "stop",
            Self::TerminalWindow => "terminal-window",
            Self::TextAa => "text-aa",
            Self::Trash => "trash",
            #[cfg(test)]
            Self::UploadSimple => "upload-simple",
            Self::WarningCircle => "warning-circle",
            Self::WifiHigh => "wifi-high",
            Self::VsCode => return "icons/workbench/vscode.svg".into(),
            Self::Zed => return "icons/workbench/zed.svg".into(),
            Self::X => "x",
            Self::XCircle => "x-circle",
        };
        format!("{ICON_ROOT}/{name}.svg").into()
    }
}

#[cfg(test)]
#[path = "assets_tests.rs"]
mod tests;
