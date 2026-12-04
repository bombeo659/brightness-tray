use std::path::Path;

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: PCWSTR = w!("BrightnessTray");

pub fn format_run_command(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.to_string_lossy())
}

pub fn value_matches_exe(reg_value: &str, exe_path: &Path) -> bool {
    let cleaned = reg_value.trim().trim_matches('"');
    let exe_str = exe_path.to_string_lossy();
    cleaned.eq_ignore_ascii_case(exe_str.as_ref())
}

pub fn is_enabled() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut byte_len = 0u32;
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    if err != ERROR_SUCCESS || byte_len == 0 {
        return false;
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut byte_len),
        )
    };
    if err != ERROR_SUCCESS {
        return false;
    }
    let u16_len = (byte_len as usize) / 2;
    let slice = &buf[..u16_len.min(buf.len())];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    let val = String::from_utf16_lossy(&slice[..end]);
    value_matches_exe(&val, &exe)
}

pub fn set_enabled(enable: bool) -> bool {
    unsafe {
        if enable {
            let Ok(exe) = std::env::current_exe() else {
                return false;
            };
            let cmd = format_run_command(&exe);
            let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes =
                std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);

            let mut hkey = HKEY::default();
            let err = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            );
            if err != ERROR_SUCCESS {
                return false;
            }
            let write_err = RegSetValueExW(hkey, VALUE_NAME, Some(0), REG_SZ, Some(bytes));
            let _ = RegCloseKey(hkey);
            write_err == ERROR_SUCCESS
        } else {
            let mut hkey = HKEY::default();
            let err = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                RUN_SUBKEY,
                Some(0),
                KEY_SET_VALUE,
                &mut hkey,
            );
            if err != ERROR_SUCCESS {
                return false;
            }
            let del_err = RegDeleteValueW(hkey, VALUE_NAME);
            let _ = RegCloseKey(hkey);
            del_err == ERROR_SUCCESS
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn formats_quoted_run_command() {
        let p = Path::new(r"C:\Program Files\Brightness Tray\brightness-tray.exe");
        assert_eq!(
            format_run_command(p),
            r#""C:\Program Files\Brightness Tray\brightness-tray.exe""#
        );
    }

    #[test]
    fn matches_quoted_or_unquoted_case_insensitively() {
        let exe = Path::new(r"C:\Tools\brightness-tray.exe");
        assert!(value_matches_exe(r#""c:\tools\Brightness-Tray.exe""#, exe));
        assert!(value_matches_exe(r"C:\Tools\brightness-tray.exe", exe));
        assert!(!value_matches_exe(r#""C:\Other\brightness-tray.exe""#, exe));
    }
}
