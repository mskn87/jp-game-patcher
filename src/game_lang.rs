//! Native Win32 Registry helper for configuring game language preferences (Unity PlayerPrefs).
//! Uses `advapi32.dll` directly to avoid spawning `reg.exe` subprocesses.

pub const SHADOWRUN_RETURNS_REG_SUBKEY: &str = r"SOFTWARE\Harebrained Schemes\Shadowrun";
pub const SHADOWRUN_RETURNS_LANG_VALUE: &str = "Settings.Language_h2828946908";
pub const SHADOWRUN_RETURNS_JP_SLOT_VALUE: &str = "CN";

#[cfg(windows)]
mod win {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type HKEY = isize;
    type LSTATUS = i32;

    const HKEY_CURRENT_USER: HKEY = -2147483647isize; // 0x8000_0001
    const KEY_READ: u32 = 0x20019;
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_SUCCESS: LSTATUS = 0;
    const ERROR_FILE_NOT_FOUND: LSTATUS = 2;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: HKEY,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKEY,
        ) -> LSTATUS;

        fn RegCreateKeyExW(
            hkey: HKEY,
            lp_sub_key: *const u16,
            reserved: u32,
            lp_class: *const u16,
            dw_options: u32,
            sam_desired: u32,
            lp_security_attributes: *const core::ffi::c_void,
            phk_result: *mut HKEY,
            lpdw_disposition: *mut u32,
        ) -> LSTATUS;

        fn RegQueryValueExW(
            hkey: HKEY,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> LSTATUS;

        fn RegSetValueExW(
            hkey: HKEY,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> LSTATUS;

        fn RegDeleteValueW(hkey: HKEY, lp_value_name: *const u16) -> LSTATUS;
        fn RegCloseKey(hkey: HKEY) -> LSTATUS;
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn read_hkcu_string(subkey: &str, value_name: &str) -> Result<Option<String>, String> {
        let subkey_w = to_wide_nul(subkey);
        let val_w = to_wide_nul(value_name);
        let mut hkey: HKEY = 0;

        let st = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) };
        if st == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if st != ERROR_SUCCESS {
            return Err(format!("レジストリキーを開けませんでした (code={st})"));
        }

        let res = (|| -> Result<Option<String>, String> {
            let mut vtype: u32 = 0;
            let mut cb_data: u32 = 0;
            let st1 = unsafe {
                RegQueryValueExW(
                    hkey,
                    val_w.as_ptr(),
                    ptr::null_mut(),
                    &mut vtype,
                    ptr::null_mut(),
                    &mut cb_data,
                )
            };
            if st1 == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if st1 != ERROR_SUCCESS {
                return Err(format!("レジストリ値サイズ取得失敗 (code={st1})"));
            }
            if vtype != REG_SZ || cb_data == 0 || cb_data > 4096 {
                return Err(format!(
                    "想定外のレジストリデータ形式です (type={vtype}, size={cb_data})"
                ));
            }

            let mut buf = vec![0u8; cb_data as usize];
            let st2 = unsafe {
                RegQueryValueExW(
                    hkey,
                    val_w.as_ptr(),
                    ptr::null_mut(),
                    &mut vtype,
                    buf.as_mut_ptr(),
                    &mut cb_data,
                )
            };
            if st2 != ERROR_SUCCESS {
                return Err(format!("レジストリ値読み込み失敗 (code={st2})"));
            }

            let u16_len = (cb_data as usize) / 2;
            let mut wide = Vec::with_capacity(u16_len);
            for i in 0..u16_len {
                wide.push(u16::from_le_bytes([buf[i * 2], buf[i * 2 + 1]]));
            }
            while wide.last() == Some(&0) {
                wide.pop();
            }
            Ok(Some(String::from_utf16_lossy(&wide)))
        })();

        unsafe {
            RegCloseKey(hkey);
        }
        res
    }

    pub fn write_hkcu_string(subkey: &str, value_name: &str, value: &str) -> Result<(), String> {
        let subkey_w = to_wide_nul(subkey);
        let val_w = to_wide_nul(value_name);
        let data_w = to_wide_nul(value);
        let mut hkey: HKEY = 0;

        let st = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_SET_VALUE,
                ptr::null(),
                &mut hkey,
                ptr::null_mut(),
            )
        };
        if st != ERROR_SUCCESS {
            return Err(format!("レジストリキーの作成／オープンに失敗 (code={st})"));
        }

        let byte_len = (data_w.len() * 2) as u32;
        let st2 = unsafe {
            RegSetValueExW(
                hkey,
                val_w.as_ptr(),
                0,
                REG_SZ,
                data_w.as_ptr().cast::<u8>(),
                byte_len,
            )
        };
        unsafe {
            RegCloseKey(hkey);
        }

        if st2 != ERROR_SUCCESS {
            return Err(format!("レジストリ値の書き込みに失敗 (code={st2})"));
        }
        Ok(())
    }

    pub fn delete_hkcu_value(subkey: &str, value_name: &str) -> Result<(), String> {
        let subkey_w = to_wide_nul(subkey);
        let val_w = to_wide_nul(value_name);
        let mut hkey: HKEY = 0;

        let st = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if st == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if st != ERROR_SUCCESS {
            return Err(format!("レジストリキーを開けませんでした (code={st})"));
        }

        let st2 = unsafe { RegDeleteValueW(hkey, val_w.as_ptr()) };
        unsafe {
            RegCloseKey(hkey);
        }

        if st2 == ERROR_SUCCESS || st2 == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("レジストリ値の削除に失敗 (code={st2})"))
        }
    }

    #[cfg(test)]
    pub fn delete_hkcu_subkey(subkey: &str) {
        #[link(name = "advapi32")]
        extern "system" {
            fn RegDeleteKeyW(hkey: HKEY, lp_sub_key: *const u16) -> LSTATUS;
        }
        let subkey_w = to_wide_nul(subkey);
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, subkey_w.as_ptr());
        }
    }
}

#[cfg(not(windows))]
mod win {
    pub fn read_hkcu_string(_subkey: &str, _value_name: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    pub fn write_hkcu_string(_subkey: &str, _value_name: &str, _value: &str) -> Result<(), String> {
        Err("Windows 環境以外ではレジストリ設定をスキップします".to_string())
    }
    pub fn delete_hkcu_value(_subkey: &str, _value_name: &str) -> Result<(), String> {
        Ok(())
    }
}

pub fn read_shadowrun_language() -> Result<Option<String>, String> {
    win::read_hkcu_string(SHADOWRUN_RETURNS_REG_SUBKEY, SHADOWRUN_RETURNS_LANG_VALUE)
}

pub fn set_shadowrun_language_jp() -> Result<(), String> {
    win::write_hkcu_string(
        SHADOWRUN_RETURNS_REG_SUBKEY,
        SHADOWRUN_RETURNS_LANG_VALUE,
        SHADOWRUN_RETURNS_JP_SLOT_VALUE,
    )
}

pub fn restore_shadowrun_language(original: Option<&str>) -> Result<(), String> {
    match original {
        Some(val) => win::write_hkcu_string(
            SHADOWRUN_RETURNS_REG_SUBKEY,
            SHADOWRUN_RETURNS_LANG_VALUE,
            val,
        ),
        None => win::delete_hkcu_value(SHADOWRUN_RETURNS_REG_SUBKEY, SHADOWRUN_RETURNS_LANG_VALUE),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::win::*;

    #[test]
    fn test_hkcu_string_roundtrip() {
        let subkey = format!(r"SOFTWARE\JPGamePatcherTest_{}", std::process::id());
        let val_name = "Settings.Language_h2828946908";

        assert_eq!(read_hkcu_string(&subkey, val_name).unwrap(), None);
        write_hkcu_string(&subkey, val_name, "CN").unwrap();
        assert_eq!(
            read_hkcu_string(&subkey, val_name).unwrap(),
            Some("CN".to_string())
        );
        write_hkcu_string(&subkey, val_name, "EN").unwrap();
        assert_eq!(
            read_hkcu_string(&subkey, val_name).unwrap(),
            Some("EN".to_string())
        );
        delete_hkcu_value(&subkey, val_name).unwrap();
        assert_eq!(read_hkcu_string(&subkey, val_name).unwrap(), None);

        delete_hkcu_subkey(&subkey);
    }
}
