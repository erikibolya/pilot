//! Foreground application lookup.
//!
//! The pure path-normalisation helper works on every platform; the Windows
//! implementation walks `GetForegroundWindow` -> PID -> process image path.

/// Normalise a process image path to a lowercase file stem.
///
/// Splits on both `\` and `/` so it works on every platform (and for the
/// native paths returned by `QueryFullProcessImageNameW`), strips the final
/// extension and lowercases the stem. Returns `None` for empty paths, trailing
/// separators or names without a non-empty stem.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn app_name_from_path(path: &str) -> Option<String> {
    let trimmed = path.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.is_empty() {
        return None;
    }
    let file_name = trimmed
        .rsplit(|c| c == '\\' || c == '/')
        .next()
        .unwrap_or("")
        .trim();
    if file_name.is_empty() {
        return None;
    }
    let stem = match file_name.rfind('.') {
        Some(idx) => &file_name[..idx],
        None => file_name,
    }
    .trim();
    if stem.is_empty() {
        return None;
    }
    Some(stem.to_lowercase())
}

/// Lowercase file stem of the executable owning the foreground window (for
/// example `"notepad"` or `"chrome"`). Returns `None` on failure and on
/// non-Windows targets.
pub fn foreground_app_name() -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId,
        };

        // SAFETY: every handle obtained here is checked and closed; the output
        // buffer is owned by this stack frame and its length is passed in.
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 32768];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            if ok == 0 || len == 0 {
                return None;
            }
            let len = (len as usize).min(buf.len());
            let path = String::from_utf16_lossy(&buf[..len]);
            app_name_from_path(&path)
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_name_from_path_normalizes_windows_paths_and_stems() {
        assert_eq!(
            app_name_from_path(r"C:\Windows\System32\notepad.exe").as_deref(),
            Some("notepad")
        );
        assert_eq!(app_name_from_path("chrome.exe").as_deref(), Some("chrome"));
        assert_eq!(
            app_name_from_path("C:/Program Files/Google/Chrome/Application/CHROME.EXE").as_deref(),
            Some("chrome")
        );
        // Extended-length prefix and dots inside the stem.
        assert_eq!(
            app_name_from_path(r"\\?\C:\Apps\My.Tool.exe").as_deref(),
            Some("my.tool")
        );
        // Paths without an extension keep the whole name.
        assert_eq!(app_name_from_path("notepad").as_deref(), Some("notepad"));
        // Empty/degenerate inputs yield None.
        assert_eq!(app_name_from_path(""), None);
        assert_eq!(app_name_from_path("   \0 "), None);
        assert_eq!(app_name_from_path(r"C:\Windows\System32\\"), None);
        assert_eq!(app_name_from_path(".exe"), None);
        // Unicode names are lowercased as text, not only ASCII.
        assert_eq!(app_name_from_path("ěŠč.exe").as_deref(), Some("ěšč"));
    }

    #[cfg(windows)]
    #[test]
    fn foreground_app_name_is_a_lowercase_stem_when_available() {
        // Queries the current foreground window; never creates a window.
        // Headless sessions may legitimately have none.
        if let Some(name) = foreground_app_name() {
            assert!(!name.is_empty());
            assert!(!name.contains('\\') && !name.contains('/'));
            assert!(!name.ends_with(".exe"));
            assert_eq!(name, name.to_lowercase());
        }
    }
}
