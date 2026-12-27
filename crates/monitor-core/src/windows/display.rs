//! DisplayConfig: перечисление выводов/мониторов, EDID-имена и SDR white level (HDR).

use std::mem::size_of;

use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_TYPE,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{GetLastError, LPARAM, LUID, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

use super::{wide_to_string, win32_error};

/// `DISPLAYCONFIG_DEVICE_INFO_SET_SDR_WHITE_LEVEL` (=12 по Windows SDK).
/// В крейте `windows` 0.101 константа отсутствует — определяем вручную.
pub const SDR_WHITE_LEVEL_SET: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(12);

/// Активный вывод/монитор из `QueryDisplayConfig`.
#[derive(Debug, Clone)]
pub struct DisplayEntry {
    pub device_path: String,
    pub friendly_name: String,
    pub edid_product_code: u16,
    pub adapter_luid: LUID,
    pub target_id: u32,
}

/// Перечислить активные выводы через DisplayConfig + EDID-имена.
pub unsafe fn enumerate_displays() -> windows::core::Result<Vec<DisplayEntry>> {
    let mut path_count: u32 = 0;
    let mut mode_count: u32 = 0;
    let sizes =
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count);
    if sizes.0 != 0 {
        return Err(win32_error(sizes.0 as i32));
    }
    let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
    let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
    let hr = QueryDisplayConfig(
        QDC_ONLY_ACTIVE_PATHS,
        &mut path_count,
        paths.as_mut_ptr(),
        &mut mode_count,
        modes.as_mut_ptr(),
        None,
    );
    if hr.0 != 0 {
        return Err(win32_error(hr.0 as i32));
    }
    let mut out = Vec::new();
    for path in paths.iter() {
        let mut info = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        info.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        info.header.adapterId = path.targetInfo.adapterId;
        info.header.id = path.targetInfo.id;
        // SAFETY: header — первый字段 DISPLAYCONFIG_TARGET_DEVICE_NAME, size заполнен.
        let ok = DisplayConfigGetDeviceInfo(&mut info.header);
        if ok == 0 {
            continue;
        }
        out.push(DisplayEntry {
            device_path: wide_to_string(&info.monitorDevicePath),
            friendly_name: wide_to_string(&info.monitorFriendlyDeviceName),
            edid_product_code: info.edidProductCodeId,
            adapter_luid: path.targetInfo.adapterId,
            target_id: path.targetInfo.id,
        });
    }
    Ok(out)
}

struct EnumState {
    handles: Vec<HMONITOR>,
}

unsafe extern "system" fn enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: data — указатель на EnumState, переданный в enumerate_monitor_handles.
    let state = &mut *(data.0 as *mut EnumState);
    state.handles.push(hmonitor);
    BOOL(1)
}

/// Перечислить все HMONITOR (включая панели, не отвечающие на DDC/CI).
pub unsafe fn enumerate_monitor_handles() -> Vec<HMONITOR> {
    let mut state = EnumState {
        handles: Vec::new(),
    };
    let ptr = &mut state as *mut EnumState as isize;
    let _ = EnumDisplayMonitors(None, None, Some(enum_proc), LPARAM(ptr));
    state.handles
}

/// Прочитать SDR white level (яркость HDR-панели в nits).
pub unsafe fn get_sdr_white_level(entry: &DisplayEntry) -> windows::core::Result<u32> {
    let mut info = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
    info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
    info.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
    info.header.adapterId = entry.adapter_luid;
    info.header.id = entry.target_id;
    let ok = DisplayConfigGetDeviceInfo(&mut info.header);
    if ok == 0 {
        return Err(win32_error(GetLastError().0 as i32));
    }
    Ok(info.SDRWhiteLevel)
}

/// Записать SDR white level. Для HDR-панели обычно требует предварительно
/// включённый advanced color state (`SET_ADVANCED_COLOR_STATE`).
pub unsafe fn set_sdr_white_level(entry: &DisplayEntry, level: u32) -> windows::core::Result<()> {
    let mut info = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
    info.header.r#type = SDR_WHITE_LEVEL_SET;
    info.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
    info.header.adapterId = entry.adapter_luid;
    info.header.id = entry.target_id;
    info.SDRWhiteLevel = level;
    let ok = DisplayConfigSetDeviceInfo(&info.header);
    if ok == 0 {
        return Err(win32_error(GetLastError().0 as i32));
    }
    Ok(())
}
