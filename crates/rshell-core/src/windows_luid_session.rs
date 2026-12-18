//! Volatile Windows Logon LUID session factor stored in LSA logon-session memory
//! (`CRED_PERSIST_SESSION`) plus real-time `WM_WTSSESSION_CHANGE` screen-lock (`Win + L`)
//! watcher and `WTSSessionInfoEx` lock/disconnect defense-in-depth.
//!
//! Survives normal app restart and is shared across `rshell`, `rshell-cli`, and
//! `rshell --mcp-server` within the same unlocked Windows login session, while
//! automatically wiped on `Win + L` screen lock, session disconnect, logoff, or reboot.
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::{OnceLock, mpsc},
    thread,
    time::Duration,
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_NOT_FOUND, FILETIME, HANDLE, HWND, LPARAM, LRESULT, WPARAM},
    Security::{
        Credentials::{
            CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
            CredWriteW,
        },
        GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        RemoteDesktop::{
            NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
            WTS_SESSIONSTATE_LOCK, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
            WTSRegisterSessionNotification, WTSSessionInfoEx, WTSUnRegisterSessionNotification,
        },
        SystemInformation::GetSystemTimeAsFileTime,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
        RegisterClassExW, TranslateMessage, WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_POPUP, WTS_CONSOLE_DISCONNECT, WTS_REMOTE_DISCONNECT,
        WTS_SESSION_LOCK, WTS_SESSION_LOGOFF,
    },
};
use zeroize::Zeroizing;

const LUID_ENTROPY_PREFIX: &[u8] = b"rshell/luid/v1\0";
const LUID_PAYLOAD_LEN: usize = 8 + 32;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct WtsMemoryGuard(*mut c_void);

impl Drop for WtsMemoryGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WTSFreeMemory(self.0);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WtsSessionSnapshot {
    pub is_locked: bool,
    pub connect_time: i64,
    pub disconnect_time: i64,
    pub current_time: i64,
}

pub fn current_system_filetime_i64() -> i64 {
    let mut ft = FILETIME::default();
    unsafe {
        GetSystemTimeAsFileTime(&mut ft);
    }
    (((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)) as i64
}

/// Query `WTSQuerySessionInformationW(..., WTSSessionInfoEx)` for the current session's
/// lock flag (`WTS_SESSIONSTATE_LOCK`) and connect/disconnect timestamps.
pub fn query_current_session_wts_state() -> Option<WtsSessionSnapshot> {
    let mut buf_ptr: *mut u16 = ptr::null_mut();
    let mut bytes_returned: u32 = 0;
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buf_ptr,
            &mut bytes_returned,
        )
    };
    if ok == 0 || buf_ptr.is_null() {
        return None;
    }
    let _guard = WtsMemoryGuard(buf_ptr.cast());
    if (bytes_returned as usize) < size_of::<WTSINFOEXW>() {
        return None;
    }
    let info = unsafe { &*(buf_ptr as *const WTSINFOEXW) };
    if info.Level != 1 {
        return None;
    }
    let level1 = unsafe { &info.Data.WTSInfoExLevel1 };
    Some(WtsSessionSnapshot {
        is_locked: level1.SessionFlags == (WTS_SESSIONSTATE_LOCK as i32),
        connect_time: level1.ConnectTime,
        disconnect_time: level1.DisconnectTime,
        current_time: level1.CurrentTime,
    })
}

pub(crate) fn should_invalidate_luid_session(saved_filetime: i64, wts: WtsSessionSnapshot) -> bool {
    if wts.is_locked {
        return true;
    }
    if saved_filetime > 0
        && (wts.disconnect_time > saved_filetime || wts.connect_time > saved_filetime)
    {
        return true;
    }
    false
}

/// Returns `true` for `WM_WTSSESSION_CHANGE` `wParam` codes that must lock Mode 2 vaults:
/// `WTS_SESSION_LOCK` (`Win + L`), `WTS_SESSION_LOGOFF`, `WTS_CONSOLE_DISCONNECT`, `WTS_REMOTE_DISCONNECT`.
pub fn is_session_lock_wparam(event: u32) -> bool {
    matches!(
        event,
        WTS_SESSION_LOCK | WTS_SESSION_LOGOFF | WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT
    )
}

unsafe extern "system" fn session_watcher_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_WTSSESSION_CHANGE && is_session_lock_wparam(wparam as u32) {
        crate::vault::Vault::handle_windows_session_lock_event();
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Spawn a singleton background thread with an invisible 0×0 **top-level** popup window
/// (NOT `HWND_MESSAGE`, because `WTSRegisterSessionNotification` only broadcasts
/// `WM_WTSSESSION_CHANGE` to top-level windows) listening for `Win + L` / disconnect / logoff.
pub fn ensure_session_lock_watcher() -> Option<isize> {
    static WATCHER_HWND: OnceLock<Option<isize>> = OnceLock::new();
    *WATCHER_HWND.get_or_init(|| {
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<isize>>(1);
        let spawned = thread::Builder::new()
            .name("rshell-wts-lock-watcher".into())
            .spawn(move || {
                let class_name: Vec<u16> = "RShellWtsSessionLockWatcherClass"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                let window_name: Vec<u16> = "RShellWtsSessionLockWatcher"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
                let wc = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(session_watcher_wndproc),
                    hInstance: hinstance,
                    lpszClassName: class_name.as_ptr(),
                    ..Default::default()
                };
                let _ = unsafe { RegisterClassExW(&wc) };

                // Top-level invisible 0x0 popup window (`hwndParent = NULL`, never `ShowWindow`).
                let hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                        class_name.as_ptr(),
                        window_name.as_ptr(),
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        hinstance,
                        ptr::null(),
                    )
                };
                if hwnd.is_null() {
                    let _ = ready_tx.send(None);
                    return;
                }
                if unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } == 0 {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    let _ = ready_tx.send(None);
                    return;
                }
                let _ = ready_tx.send(Some(hwnd as isize));

                let mut msg: MSG = unsafe { std::mem::zeroed() };
                while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
                    unsafe {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                }
                unsafe {
                    let _ = WTSUnRegisterSessionNotification(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
            });
        if spawned.is_err() {
            return None;
        }
        ready_rx.recv_timeout(Duration::from_secs(2)).ok().flatten()
    })
}

/// Query the current process token's 64-bit Logon AuthenticationId `(high_part, low_part)`.
pub fn current_logon_luid() -> Result<(u32, u32)> {
    let mut token: HANDLE = ptr::null_mut();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(std::io::Error::last_os_error()).context("无法打开当前进程访问令牌");
    }
    let token = OwnedHandle(token);
    let mut stats: TOKEN_STATISTICS = unsafe { std::mem::zeroed() };
    let mut returned_len: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenStatistics,
            (&mut stats as *mut TOKEN_STATISTICS).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut returned_len,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error()).context("无法读取 Windows 登录会话 LUID");
    }
    ensure!(
        returned_len as usize >= size_of::<TOKEN_STATISTICS>(),
        "Windows 登录会话 LUID 长度无效"
    );
    let luid = stats.AuthenticationId;
    Ok((luid.HighPart as u32, luid.LowPart))
}

fn target_name_for(key_id: &[u8; 16], luid_hi: u32, luid_lo: u32) -> String {
    let key_uuid = Uuid::from_bytes(*key_id);
    format!("RShell/SessionUnlock/{key_uuid}/{luid_hi:08x}{luid_lo:08x}")
}

fn luid_entropy(key_id: &[u8; 16], luid_hi: u32, luid_lo: u32) -> [u8; 39] {
    let mut entropy = [0u8; 39];
    entropy[..15].copy_from_slice(LUID_ENTROPY_PREFIX);
    entropy[15..19].copy_from_slice(&luid_hi.to_le_bytes());
    entropy[19..23].copy_from_slice(&luid_lo.to_le_bytes());
    entropy[23..39].copy_from_slice(key_id);
    entropy
}

fn current_saved_filetime() -> i64 {
    let sys_ft = current_system_filetime_i64();
    match query_current_session_wts_state() {
        Some(wts) => sys_ft
            .max(wts.current_time)
            .max(wts.connect_time)
            .max(wts.disconnect_time),
        None => sys_ft,
    }
}

/// Save `saved_filetime_i64 (8B LE) || K_pwd (32B)` (40 bytes) into LSA volatile logon-session
/// memory (`CRED_PERSIST_SESSION`), bound via DPAPI entropy to both the current Logon LUID and `key_id`.
pub fn save_luid_factor(key_id: &[u8; 16], k_pwd: &[u8; 32]) -> Result<()> {
    let (luid_hi, luid_lo) = current_logon_luid()?;
    save_luid_factor_with_timestamp(key_id, k_pwd, luid_hi, luid_lo, current_saved_filetime())
}

fn save_luid_factor_with_timestamp(
    key_id: &[u8; 16],
    k_pwd: &[u8; 32],
    luid_hi: u32,
    luid_lo: u32,
    saved_filetime: i64,
) -> Result<()> {
    let mut payload = Zeroizing::new([0u8; LUID_PAYLOAD_LEN]);
    payload[..8].copy_from_slice(&saved_filetime.to_le_bytes());
    payload[8..LUID_PAYLOAD_LEN].copy_from_slice(k_pwd);

    let entropy = luid_entropy(key_id, luid_hi, luid_lo);
    let mut wrapped = crate::credentials::dpapi(&entropy, payload.as_ref(), true)
        .context("封装会话解锁因子失败")?;
    let target = target_name_for(key_id, luid_hi, luid_lo);
    let mut target_utf16: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: target_utf16.as_mut_ptr(),
        CredentialBlobSize: u32::try_from(wrapped.len()).context("会话解锁因子超出凭据大小限制")?,
        CredentialBlob: wrapped.as_mut_ptr(),
        Persist: CRED_PERSIST_SESSION,
        ..Default::default()
    };
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(std::io::Error::last_os_error()).context("保存登录会话解锁令牌失败");
    }
    Ok(())
}

/// Load Mode 2's derived 32-byte `K_pwd` from the current Windows Logon LUID volatile session store.
/// Immediately purges the LSA credential and returns `Ok(None)` if the Windows session is currently
/// locked (`Win + L`) or has disconnected/reconnected since `saved_filetime`.
pub fn load_luid_factor(key_id: &[u8; 16]) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let (luid_hi, luid_lo) = current_logon_luid()?;
    load_luid_factor_for(key_id, luid_hi, luid_lo, query_current_session_wts_state())
}

fn load_luid_factor_for(
    key_id: &[u8; 16],
    luid_hi: u32,
    luid_lo: u32,
    wts_state: Option<WtsSessionSnapshot>,
) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let target = target_name_for(key_id, luid_hi, luid_lo);
    let target_utf16: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    let mut cred_ptr = ptr::null_mut();
    if unsafe { CredReadW(target_utf16.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(err).context("读取登录会话解锁令牌失败");
    }
    let (persist, blob) = unsafe {
        let cred = &*cred_ptr;
        let persist = cred.Persist;
        let bytes = if cred.CredentialBlobSize > 0 && !cred.CredentialBlob.is_null() {
            let slice = std::slice::from_raw_parts_mut(
                cred.CredentialBlob,
                cred.CredentialBlobSize as usize,
            );
            let copied = Zeroizing::new(slice.to_vec());
            slice.fill(0);
            copied
        } else {
            Zeroizing::new(Vec::new())
        };
        CredFree(cred_ptr.cast());
        (persist, bytes)
    };
    if persist != CRED_PERSIST_SESSION {
        let _ = clear_luid_factor_for(key_id, luid_hi, luid_lo);
        bail!("拒绝非易失性的会话解锁令牌");
    }
    let entropy = luid_entropy(key_id, luid_hi, luid_lo);
    let plain =
        crate::credentials::dpapi(&entropy, &blob, false).context("解封登录会话解锁令牌失败")?;
    if plain.len() != LUID_PAYLOAD_LEN {
        let _ = clear_luid_factor_for(key_id, luid_hi, luid_lo);
        return Ok(None);
    }
    let saved_filetime = i64::from_le_bytes(plain[..8].try_into().unwrap());
    if let Some(wts) = wts_state
        && should_invalidate_luid_session(saved_filetime, wts)
    {
        let _ = clear_luid_factor_for(key_id, luid_hi, luid_lo);
        return Ok(None);
    }

    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&plain[8..LUID_PAYLOAD_LEN]);
    Ok(Some(out))
}

/// Remove the volatile LUID session unlock factor for `key_id` in the current Windows login session.
pub fn clear_luid_factor(key_id: &[u8; 16]) -> Result<()> {
    let (luid_hi, luid_lo) = current_logon_luid()?;
    clear_luid_factor_for(key_id, luid_hi, luid_lo)
}

fn clear_luid_factor_for(key_id: &[u8; 16], luid_hi: u32, luid_lo: u32) -> Result<()> {
    let target = target_name_for(key_id, luid_hi, luid_lo);
    let target_utf16: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    if unsafe { CredDeleteW(target_utf16.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
            return Err(err).context("清理登录会话解锁令牌失败");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GA_PARENT, GetAncestor, GetDesktopWindow, IsWindowVisible, WTS_SESSION_UNLOCK,
    };

    #[test]
    fn logon_luid_session_factor_roundtrips_and_invalidates_on_wts_lock_or_disconnect() {
        let (luid_hi, luid_lo) = current_logon_luid().unwrap();
        assert!(
            luid_hi != 0 || luid_lo != 0,
            "Windows Logon LUID must be non-zero"
        );

        let key_id = *Uuid::new_v4().as_bytes();
        let other_key_id = *Uuid::new_v4().as_bytes();
        let factor: [u8; 32] = [
            0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xa9, 0xba, 0xcb, 0xdc, 0xed,
            0xfe, 0x0f, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc,
            0xdd, 0xee, 0xff, 0x01,
        ];

        assert!(load_luid_factor(&key_id).unwrap().is_none());
        save_luid_factor(&key_id, &factor).unwrap();

        // Verify raw Windows Credential Manager entry uses CRED_PERSIST_SESSION and holds no raw factor.
        let target = target_name_for(&key_id, luid_hi, luid_lo);
        let target_utf16: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
        let mut cred_ptr = ptr::null_mut();
        assert_ne!(
            unsafe { CredReadW(target_utf16.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) },
            0
        );
        unsafe {
            let cred = &*cred_ptr;
            assert_eq!(cred.Persist, CRED_PERSIST_SESSION);
            let raw_blob =
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
            assert!(!raw_blob.windows(factor.len()).any(|w| w == factor));
            CredFree(cred_ptr.cast());
        }

        let loaded = load_luid_factor(&key_id).unwrap().unwrap();
        assert_eq!(&*loaded, &factor);

        // Different key_id or simulated different logon LUID cannot load or decrypt this factor.
        assert!(load_luid_factor(&other_key_id).unwrap().is_none());
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo.wrapping_add(1), None)
                .unwrap()
                .is_none()
        );

        // Defense-in-depth 1: If WTS reports session is locked (Win+L), load_luid_factor MUST
        // purge the LSA CRED_PERSIST_SESSION entry immediately and return None!
        let locked_wts = WtsSessionSnapshot {
            is_locked: true,
            connect_time: 100,
            disconnect_time: 100,
            current_time: 200,
        };
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo, Some(locked_wts))
                .unwrap()
                .is_none()
        );
        // Confirm the LSA credential was physically deleted from Credential Manager!
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo, None)
                .unwrap()
                .is_none()
        );

        // Defense-in-depth 2: If DisconnectTime or ConnectTime > saved_filetime, purge and return None!
        save_luid_factor_with_timestamp(&key_id, &factor, luid_hi, luid_lo, 1_000_000).unwrap();
        let disconnected_later = WtsSessionSnapshot {
            is_locked: false,
            connect_time: 900_000,
            disconnect_time: 1_000_001,
            current_time: 1_000_500,
        };
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo, Some(disconnected_later))
                .unwrap()
                .is_none()
        );
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo, None)
                .unwrap()
                .is_none()
        );

        save_luid_factor_with_timestamp(&key_id, &factor, luid_hi, luid_lo, 1_000_000).unwrap();
        let reconnected_later = WtsSessionSnapshot {
            is_locked: false,
            connect_time: 1_000_005,
            disconnect_time: 900_000,
            current_time: 1_000_500,
        };
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo, Some(reconnected_later))
                .unwrap()
                .is_none()
        );
        assert!(
            load_luid_factor_for(&key_id, luid_hi, luid_lo, None)
                .unwrap()
                .is_none()
        );

        clear_luid_factor(&key_id).unwrap();
    }

    #[test]
    fn wts_watcher_creates_invisible_top_level_window_not_hwnd_message() {
        assert!(is_session_lock_wparam(WTS_SESSION_LOCK));
        assert!(is_session_lock_wparam(WTS_SESSION_LOGOFF));
        assert!(is_session_lock_wparam(WTS_CONSOLE_DISCONNECT));
        assert!(is_session_lock_wparam(WTS_REMOTE_DISCONNECT));
        assert!(!is_session_lock_wparam(WTS_SESSION_UNLOCK));

        let hwnd_raw = ensure_session_lock_watcher().expect("WTS watcher window must initialize");
        let hwnd = hwnd_raw as HWND;
        assert!(!hwnd.is_null());
        unsafe {
            // Must be invisible (never ShowWindow'd) AND a real top-level desktop child (NOT HWND_MESSAGE!).
            assert_eq!(IsWindowVisible(hwnd), 0);
            let parent = GetAncestor(hwnd, GA_PARENT);
            let desktop = GetDesktopWindow();
            assert_eq!(
                parent, desktop,
                "Watcher window must be a top-level window parented to desktop, not HWND_MESSAGE"
            );
        }
    }
}
