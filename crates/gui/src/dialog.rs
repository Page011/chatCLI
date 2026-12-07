//! The file picker behind the + button and Ctrl+O. On Windows it is the system's own open dialog
//! (the `windows` crate this app already links, so no new dependency). Elsewhere there is no
//! picker yet: the button is hidden and files come in by drag and drop or by paste.

use std::path::PathBuf;

use crate::ui::MainWindow;

/// The window can open a file picker.
pub fn available() -> bool {
    cfg!(windows)
}

/// Opens the picker over `win` and waits for it: the files chosen, empty when it was cancelled
/// or could not open (that is logged).
pub fn pick_files(win: &MainWindow) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        use slint::ComponentHandle;
        win::pick(win.window())
    }
    #[cfg(not(windows))]
    {
        let _ = win;
        Vec::new()
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::path::PathBuf;

    use chatcli_core::log;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::WinitWindowAccessor;
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, IShellItem, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST,
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
    };

    /// The window's own handle, so the dialog opens over it and blocks it.
    fn owner(window: &slint::Window) -> HWND {
        window
            .with_winit_window(|w| match w.window_handle().map(|h| h.as_raw()) {
                Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut c_void),
                _ => HWND(std::ptr::null_mut()),
            })
            .unwrap_or(HWND(std::ptr::null_mut()))
    }

    pub fn pick(window: &slint::Window) -> Vec<PathBuf> {
        let owner = owner(window);
        // SAFETY: COM calls on the UI thread. The dialog and its results are released when
        // dropped; each path string is freed once with `CoTaskMemFree` after it is copied.
        let result = unsafe { run(owner) };
        match result {
            Ok(files) => files,
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Vec::new(),
            Err(e) => {
                log::error("gui", &format!("the file dialog failed: {e}"));
                Vec::new()
            }
        }
    }

    unsafe fn run(owner: HWND) -> windows::core::Result<Vec<PathBuf>> {
        // The window system has set COM up on this thread already; asking again is harmless and
        // is needed only if it had not. S_OK and S_FALSE both count one more use on this thread,
        // which `CoUninitialize` gives back once the dialog is gone; "another mode" counts none.
        let counted = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = show(owner);
        if counted {
            CoUninitialize();
        }
        result
    }

    /// The dialog itself. Its interfaces are released when this returns, before COM is.
    unsafe fn show(owner: HWND) -> windows::core::Result<Vec<PathBuf>> {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let options = dialog.GetOptions()?;
        dialog.SetOptions(
            options
                | FOS_ALLOWMULTISELECT
                | FOS_FILEMUSTEXIST
                | FOS_PATHMUSTEXIST
                | FOS_FORCEFILESYSTEM,
        )?;
        dialog.Show(owner)?;
        let items = dialog.GetResults()?;
        let mut out = Vec::new();
        for i in 0..items.GetCount()? {
            let item: IShellItem = items.GetItemAt(i)?;
            let name = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string();
            CoTaskMemFree(Some(name.0 as *const c_void));
            out.push(PathBuf::from(
                path.map_err(|_| windows::core::Error::from_win32())?,
            ));
        }
        Ok(out)
    }
}
