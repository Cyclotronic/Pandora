//! Cross-platform file open/save dialog helper for Calibration Results datasets (`#21`).
//! - Windows: Native Win32 Explorer dialog (`comdlg32.dll` `GetOpenFileNameW` / `GetSaveFileNameW`)
//!   with zero external crate additions (`Cargo.lock` unchanged).
//! - Linux / macOS: Invokes `zenity --file-selection` when installed on `PATH`, returning
//!   `DialogOutcome::FallbackModalNeeded` when no native desktop helper is available so the GUI
//!   opens its bounded fixed-width path modal.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogOutcome {
    Selected(PathBuf),
    Cancelled,
    FallbackModalNeeded,
}

#[cfg(target_os = "windows")]
mod win32 {
    use super::DialogOutcome;
    use core::ffi::c_void;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_EXPLORER: u32 = 0x0008_0000;

    #[repr(C)]
    #[allow(clippy::upper_case_acronyms)]
    pub(crate) struct OPENFILENAMEW {
        pub l_struct_size: u32,
        pub hwnd_owner: isize,
        pub h_instance: isize,
        pub lpstr_filter: *const u16,
        pub lpstr_custom_filter: *mut u16,
        pub n_max_cust_filter: u32,
        pub n_filter_index: u32,
        pub lpstr_file: *mut u16,
        pub n_max_file: u32,
        pub lpstr_file_title: *mut u16,
        pub n_max_file_title: u32,
        pub lpstr_initial_dir: *const u16,
        pub lpstr_title: *const u16,
        pub flags: u32,
        pub n_file_offset: u16,
        pub n_file_extension: u16,
        pub lpstr_def_ext: *const u16,
        pub l_cust_data: isize,
        pub lpfn_hook: *const c_void,
        pub lp_template_name: *const u16,
        pub pv_reserved: *mut c_void,
        pub dw_reserved: u32,
        pub flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
        fn GetSaveFileNameW(lpofn: *mut OPENFILENAMEW) -> i32;
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn show_file_dialog(
        save: bool,
        title: &str,
        initial_dir: Option<&Path>,
        default_filename: Option<&str>,
        filter_str: &str,
        def_ext_str: &str,
    ) -> DialogOutcome {
        // Double-NUL terminated Win32 filter string
        let filter: Vec<u16> = filter_str.encode_utf16().collect();
        let def_ext = to_wide_nul(def_ext_str);
        let title_w = to_wide_nul(title);
        let init_dir_w: Option<Vec<u16>> = initial_dir.map(|p| {
            p.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        });

        let mut file_buf = vec![0u16; 4096];
        if let Some(def_name) = default_filename {
            for (dst, ch) in file_buf.iter_mut().take(4000).zip(def_name.encode_utf16()) {
                *dst = ch;
            }
        }

        let flags = if save {
            OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR
        } else {
            OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR
        };

        let mut ofn = OPENFILENAMEW {
            l_struct_size: core::mem::size_of::<OPENFILENAMEW>() as u32,
            hwnd_owner: 0,
            h_instance: 0,
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: core::ptr::null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: core::ptr::null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: init_dir_w
                .as_ref()
                .map_or(core::ptr::null(), |v| v.as_ptr()),
            lpstr_title: title_w.as_ptr(),
            flags,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: def_ext.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: core::ptr::null(),
            lp_template_name: core::ptr::null(),
            pv_reserved: core::ptr::null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        // SAFETY: `ofn` and all referenced UTF-16 buffers outlive the synchronous Win32 modal call.
        let ok = unsafe {
            if save {
                GetSaveFileNameW(&mut ofn)
            } else {
                GetOpenFileNameW(&mut ofn)
            }
        };
        if ok == 0 {
            return DialogOutcome::Cancelled;
        }
        let end = file_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(file_buf.len());
        if end == 0 {
            return DialogOutcome::Cancelled;
        }
        let chosen = PathBuf::from(OsString::from_wide(&file_buf[..end]));
        DialogOutcome::Selected(chosen)
    }

    pub fn show_json_dialog(
        save: bool,
        title: &str,
        initial_dir: Option<&Path>,
        default_filename: Option<&str>,
    ) -> DialogOutcome {
        show_file_dialog(
            save,
            title,
            initial_dir,
            default_filename,
            "Pandora Calibration Data (*.json)\0*.json\0All Files (*.*)\0*.*\0\0",
            "json",
        )
    }

    pub fn show_text_report_open_dialog(title: &str, initial_dir: Option<&Path>) -> DialogOutcome {
        show_file_dialog(
            false,
            title,
            initial_dir,
            None,
            "Calibration Report Text (*.txt;*.log)\0*.txt;*.log\0All Files (*.*)\0*.*\0\0",
            "txt",
        )
    }

    #[cfg(all(test, target_pointer_width = "64"))]
    mod tests {
        use super::OPENFILENAMEW;

        #[test]
        fn openfilenamew_x64_abi_size_is_152_bytes() {
            assert_eq!(core::mem::size_of::<OPENFILENAMEW>(), 152);
        }
    }
}

#[cfg(target_os = "macos")]
mod macos_osascript {
    use super::DialogOutcome;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn escape_applescript_str(s: &str) -> String {
        s.replace('\\', "\\\\").replace('"', "\\\"")
    }

    pub fn show_json_dialog(
        save: bool,
        title: &str,
        initial_dir: Option<&Path>,
        default_filename: Option<&str>,
    ) -> DialogOutcome {
        let prompt = escape_applescript_str(title);
        let loc_clause = match initial_dir.filter(|d| d.is_dir()) {
            Some(dir) => {
                let d = escape_applescript_str(&dir.display().to_string());
                format!(" default location (POSIX file \"{d}\")")
            }
            None => String::new(),
        };
        let script = if save {
            let def_name = escape_applescript_str(default_filename.unwrap_or("dataset.json"));
            format!(
                "POSIX path of (choose file name with prompt \"{prompt}\" default name \"{def_name}\"{loc_clause})"
            )
        } else {
            format!(
                "POSIX path of (choose file with prompt \"{prompt}\" of type {{\"json\", \"public.json\"}}{loc_clause})"
            )
        };

        match Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(&script)
            .output()
        {
            Ok(out) if out.status.success() => {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if s.is_empty() {
                    DialogOutcome::Cancelled
                } else {
                    DialogOutcome::Selected(PathBuf::from(s))
                }
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                if err.contains("-128") || err.to_ascii_lowercase().contains("canceled") {
                    DialogOutcome::Cancelled
                } else {
                    DialogOutcome::FallbackModalNeeded
                }
            }
            Err(_) => DialogOutcome::FallbackModalNeeded,
        }
    }
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
mod unix_zenity {
    use super::DialogOutcome;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub fn show_json_dialog(
        save: bool,
        title: &str,
        initial_dir: Option<&Path>,
        default_filename: Option<&str>,
    ) -> DialogOutcome {
        let mut cmd = Command::new("zenity");
        cmd.arg("--file-selection").arg(format!("--title={title}"));
        if save {
            cmd.arg("--save").arg("--confirm-overwrite");
        }
        if let Some(dir) = initial_dir {
            let candidate = match default_filename {
                Some(name) => dir.join(name),
                None => dir.join(""),
            };
            cmd.arg(format!("--filename={}", candidate.display()));
        } else if let Some(name) = default_filename {
            cmd.arg(format!("--filename={name}"));
        }
        cmd.arg("--file-filter=Pandora Calibration Data (*.json) | *.json")
            .arg("--file-filter=All Files (*.*) | *");

        match cmd.output() {
            Ok(out) if out.status.success() => {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if s.is_empty() {
                    DialogOutcome::Cancelled
                } else {
                    DialogOutcome::Selected(PathBuf::from(s))
                }
            }
            Ok(_) => DialogOutcome::Cancelled,
            Err(_) => DialogOutcome::FallbackModalNeeded,
        }
    }
}

pub fn pick_save_dataset_json(initial_dir: Option<&Path>, default_filename: &str) -> DialogOutcome {
    #[cfg(target_os = "windows")]
    {
        win32::show_json_dialog(
            true,
            "Save Calibration Data (.json)",
            initial_dir,
            Some(default_filename),
        )
    }
    #[cfg(target_os = "macos")]
    {
        macos_osascript::show_json_dialog(
            true,
            "Save Calibration Data (.json)",
            initial_dir,
            Some(default_filename),
        )
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        unix_zenity::show_json_dialog(
            true,
            "Save Calibration Data (.json)",
            initial_dir,
            Some(default_filename),
        )
    }
}

pub fn pick_open_dataset_json(initial_dir: Option<&Path>) -> DialogOutcome {
    #[cfg(target_os = "windows")]
    {
        win32::show_json_dialog(false, "Load Calibration Data (.json)", initial_dir, None)
    }
    #[cfg(target_os = "macos")]
    {
        macos_osascript::show_json_dialog(false, "Load Calibration Data (.json)", initial_dir, None)
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        unix_zenity::show_json_dialog(false, "Load Calibration Data (.json)", initial_dir, None)
    }
}

pub fn pick_open_cal_report_txt(initial_dir: Option<&Path>) -> DialogOutcome {
    #[cfg(target_os = "windows")]
    {
        win32::show_text_report_open_dialog(
            "Load Calibration / CalCheck Report (.txt)",
            initial_dir,
        )
    }
    #[cfg(target_os = "macos")]
    {
        macos_osascript::show_json_dialog(
            false,
            "Load Calibration / CalCheck Report (.txt)",
            initial_dir,
            None,
        )
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        unix_zenity::show_json_dialog(
            false,
            "Load Calibration / CalCheck Report (.txt)",
            initial_dir,
            None,
        )
    }
}

pub fn pick_save_drawio_xml(initial_dir: Option<&Path>, default_filename: &str) -> DialogOutcome {
    #[cfg(target_os = "windows")]
    {
        win32::show_file_dialog(
            true,
            "Export Block Diagram (.drawio XML)",
            initial_dir,
            Some(default_filename),
            "draw.io XML Diagram (*.drawio;*.xml)\0*.drawio;*.xml\0All Files (*.*)\0*.*\0\0",
            "drawio",
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (initial_dir, default_filename);
        DialogOutcome::FallbackModalNeeded
    }
}

pub fn pick_open_drawio_xml(initial_dir: Option<&Path>) -> DialogOutcome {
    #[cfg(target_os = "windows")]
    {
        win32::show_file_dialog(
            false,
            "Import Block Diagram (.drawio XML)",
            initial_dir,
            None,
            "draw.io XML Diagram (*.drawio;*.xml)\0*.drawio;*.xml\0All Files (*.*)\0*.*\0\0",
            "drawio",
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = initial_dir;
        DialogOutcome::FallbackModalNeeded
    }
}
