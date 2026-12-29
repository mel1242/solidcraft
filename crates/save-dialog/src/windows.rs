//! The COM calls. No safe API exists for them, hence the `unsafe_code` allowance for the whole
//! module: each call gets live interfaces and strings that outlive it.
#![allow(unsafe_code)]

use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileSaveDialog, IFileDialogCustomize, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{HRESULT, HSTRING, Interface, PCWSTR, Result};

use crate::{Answer, Request};

/// The controls' ids in the dialog.
const GROUP: u32 = 100;
const PRESETS: u32 = 101;
const CUSTOM: u32 = 102;

/// COM on this thread, for as long as it lives.
struct Com;

impl Com {
    fn start() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn ask(request: &Request) -> Result<Option<Answer>> {
    let _com = Com::start()?;
    let dialog: IFileSaveDialog = unsafe { CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER) }?;
    fill(&dialog, request)?;
    let controls: IFileDialogCustomize = dialog.cast()?;
    add_controls(&controls, request)?;
    let owner = request.owner.map(|window| HWND(window as *mut core::ffi::c_void));
    match unsafe { dialog.Show(owner) } {
        Err(e) if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => return Ok(None),
        shown => shown?,
    }
    let path = path_of(&unsafe { dialog.GetResult() }?)?;
    let preset = unsafe { controls.GetSelectedControlItem(PRESETS) }? as usize;
    let custom = unsafe { controls.GetCheckButtonState(CUSTOM) }?.as_bool();
    Ok(Some(Answer { path, preset, custom }))
}

/// The name, type and folder it opens with.
fn fill(dialog: &IFileSaveDialog, request: &Request) -> Result<()> {
    let kinds: Vec<(HSTRING, HSTRING)> =
        request.kinds.iter().map(|(label, extension)| (HSTRING::from(label.as_str()), HSTRING::from(format!("*.{extension}")))).collect();
    let types: Vec<COMDLG_FILTERSPEC> =
        kinds.iter().map(|(label, pattern)| COMDLG_FILTERSPEC { pszName: PCWSTR(label.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) }).collect();
    unsafe {
        dialog.SetOptions(dialog.GetOptions()? | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        dialog.SetFileTypes(&types)?;
        if let Some((_, extension)) = request.kinds.first() {
            // Given one, the dialog adds the chosen type's extension to a name without it.
            dialog.SetDefaultExtension(&HSTRING::from(extension.as_str()))?;
        }
        dialog.SetFileName(&HSTRING::from(request.name.as_str()))?;
    }
    if let Some(folder) = &request.folder {
        // A folder that is gone leaves the choice to Windows.
        if let Ok(item) = unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_path()), None) } {
            unsafe { dialog.SetFolder(&item) }?;
        }
    }
    Ok(())
}

/// The list under its label, and the tick.
fn add_controls(controls: &IFileDialogCustomize, request: &Request) -> Result<()> {
    let (label, entries, chosen) = &request.presets;
    let (custom, on) = &request.custom;
    unsafe {
        controls.StartVisualGroup(GROUP, &HSTRING::from(label.as_str()))?;
        controls.AddComboBox(PRESETS)?;
        for (at, entry) in (0..).zip(entries) {
            controls.AddControlItem(PRESETS, at, &HSTRING::from(entry.as_str()))?;
        }
        controls.SetSelectedControlItem(PRESETS, *chosen as u32)?;
        controls.EndVisualGroup()?;
        controls.AddCheckButton(CUSTOM, &HSTRING::from(custom.as_str()), *on)
    }
}

fn path_of(item: &IShellItem) -> Result<PathBuf> {
    let text = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }?;
    let path = unsafe { text.to_hstring() };
    unsafe { CoTaskMemFree(Some(text.as_ptr().cast())) };
    Ok(PathBuf::from(path.to_os_string()))
}
