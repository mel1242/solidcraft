//! Windows' own Save As dialog with controls of the caller's in it: a list of presets and a tick
//! (`IFileDialogCustomize`). The app's other dialogs are `rfd`'s, which has no such controls, and
//! on other systems there is no such dialog: the app asks for the two before it opens a plain one.

use std::path::PathBuf;

#[cfg(target_os = "windows")]
mod windows;

/// What the dialog shows when it opens.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    /// The window it belongs to (an `HWND`), so that it opens over it and holds it.
    pub owner: Option<isize>,
    /// The folder it opens in; `None` leaves that to Windows.
    pub folder: Option<PathBuf>,
    /// The name in File name, with its extension.
    pub name: String,
    /// The types in Save as type, the first one chosen: each its label, such as `FBX (*.fbx)`, and
    /// its extension without the dot.
    pub kinds: Vec<(String, String)>,
    /// The list: its label, its entries and the one chosen.
    pub presets: (String, Vec<String>, usize),
    /// The tick: its label, and whether it is on.
    pub custom: (String, bool),
}

/// What was chosen when Save was pressed.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub path: PathBuf,
    /// The entry chosen in the list.
    pub preset: usize,
    pub custom: bool,
}

/// Shows the dialog and waits for its answer: `None` when it was cancelled. It asks before a file
/// is replaced. To be called on a thread of its own, as it holds the one it runs on.
///
/// # Errors
/// Why Windows could not show it.
#[cfg(target_os = "windows")]
pub fn ask(request: &Request) -> Result<Option<Answer>, String> {
    windows::ask(request).map_err(|e| e.message())
}
