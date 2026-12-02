//! Windows' Save As and Open file dialogs (IFileSaveDialog / IFileOpenDialog).

use std::path::PathBuf;

use windows::Win32::Foundation::{E_FAIL, ERROR_CANCELLED, HWND};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileOpenDialog, FileSaveDialog,
    IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::core::{HSTRING, PCWSTR};

/// Asks where to save a file: the Save As dialog, owned by the window
/// `owner` (an HWND; 0: none), suggesting the file name `name`. `extension`
/// (without the dot) is added to a name typed without one. None: the dialog
/// was cancelled. Blocks until it closes, and joins this thread to a
/// single-threaded apartment for that time: call it on a thread of its own.
pub fn save_file(owner: isize, name: &str, extension: &str) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: plain call; balanced below when it succeeded
    let joined = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
    let result = show_save(owner, name, extension);
    if joined {
        // SAFETY: this thread's own CoInitializeEx above
        unsafe { CoUninitialize() };
    }
    result
}

/// Asks which existing file to open: the Open dialog, owned by `owner`
/// (an HWND; 0: none), filtering for `extension` (without the dot, e.g. `"txt"`).
/// None: the dialog was cancelled. Call on a thread of its own.
pub fn open_file(owner: isize, extension: &str) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: plain call; balanced below when it succeeded
    let joined = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
    let result = show_open(owner, extension);
    if joined {
        // SAFETY: this thread's own CoInitializeEx above
        unsafe { CoUninitialize() };
    }
    result
}

fn show_save(owner: isize, name: &str, extension: &str) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: COM calls on an interface created here, with strings that
    // outlive each call
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()?;
        dialog.SetOptions(options | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        dialog.SetFileName(&HSTRING::from(name))?;
        dialog.SetDefaultExtension(&HSTRING::from(extension))?;
        let parent = (owner != 0).then_some(HWND(owner as *mut _));
        if let Err(e) = dialog.Show(parent) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(e) };
        }
        let item = dialog.GetResult()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(Some(PathBuf::from(text.map_err(|_| windows::core::Error::from(E_FAIL))?)))
    }
}

fn show_open(owner: isize, extension: &str) -> windows::core::Result<Option<PathBuf>> {
    // SAFETY: COM calls on an interface created here, with HSTRING filters
    // that outlive SetFileTypes and Show.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()?;
        dialog.SetOptions(options | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)?;
        let ext_label = HSTRING::from(format!("Equalizer APO / AutoEq (*.{extension})"));
        let ext_spec = HSTRING::from(format!("*.{extension}"));
        let all_label = HSTRING::from("All files (*.*)");
        let all_spec = HSTRING::from("*.*");
        let filters = [
            COMDLG_FILTERSPEC { pszName: PCWSTR(ext_label.as_ptr()), pszSpec: PCWSTR(ext_spec.as_ptr()) },
            COMDLG_FILTERSPEC { pszName: PCWSTR(all_label.as_ptr()), pszSpec: PCWSTR(all_spec.as_ptr()) },
        ];
        dialog.SetFileTypes(&filters)?;
        dialog.SetDefaultExtension(&HSTRING::from(extension))?;
        let parent = (owner != 0).then_some(HWND(owner as *mut _));
        if let Err(e) = dialog.Show(parent) {
            return if e.code() == ERROR_CANCELLED.to_hresult() { Ok(None) } else { Err(e) };
        }
        let item = dialog.GetResult()?;
        let path = item.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0 as *const _));
        Ok(Some(PathBuf::from(text.map_err(|_| windows::core::Error::from(E_FAIL))?)))
    }
}
