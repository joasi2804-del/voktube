//! Legacy accent-policy acrylic with a custom dark tint.
//!
//! Tauri's `Effect::Acrylic` uses the DWM system backdrop on Windows 11
//! (build >= 22523), which ignores the tint colour and just blurs the desktop
//! wallpaper as-is (a light grey wash with a bright wallpaper). The older
//! `SetWindowCompositionAttribute(ACCENT_ENABLE_ACRYLICBLURBEHIND)` path still
//! works on Windows 10/11 and applies our own ABGR tint over the blurred
//! desktop — real see-through transparency with a dark tone.

#[cfg(target_os = "windows")]
pub fn apply_acrylic_tint<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    r: u8,
    g: u8,
    b: u8,
    a: u8,
) -> Result<(), String> {
    use std::ffi::c_void;

    #[repr(C)]
    struct AccentPolicy {
        accent_state: i32,
        accent_flags: i32,
        gradient_color: u32,
        animation_id: i32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: i32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowCompositionAttribute(
            hwnd: isize,
            data: *mut WindowCompositionAttribData,
        ) -> i32;
    }

    const WCA_ACCENT_POLICY: i32 = 0x13;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: i32 = 4;

    let hwnd = window.hwnd().map_err(|e| e.to_string())?;
    let hwnd_value = hwnd.0 as isize;

    let mut policy = AccentPolicy {
        accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
        accent_flags: 0,
        // GradientColor is 0xAABBGGRR.
        gradient_color: (r as u32) | ((g as u32) << 8) | ((b as u32) << 16) | ((a as u32) << 24),
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: &mut policy as *mut _ as *mut c_void,
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };
    let ok = unsafe { SetWindowCompositionAttribute(hwnd_value, &mut data) };
    if ok == 0 {
        Err("SetWindowCompositionAttribute returned 0".to_string())
    } else {
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
pub fn apply_acrylic_tint<R: tauri::Runtime>(
    _window: &tauri::WebviewWindow<R>,
    _r: u8,
    _g: u8,
    _b: u8,
    _a: u8,
) -> Result<(), String> {
    Ok(())
}
