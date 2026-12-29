//! DisplayConfig: перечисление выводов/мониторов, EDID-имена и SDR white level (HDR).

use std::mem::size_of;

use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo, GetDisplayConfigBufferSizes,
    QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{GetLastError, LPARAM, LUID, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};

use super::{wide_to_string, win32_error};

/// Недокументированный `DISPLAYCONFIG_DEVICE_INFO_SET_SDR_WHITE_LEVEL`.
///
/// В `wingdi.h` значение `12` занято под `DISPLAYCONFIG_DEVICE_INFO_GET_MONITOR_SPECIALIZATION`,
/// поэтому реальный тип SET — `-17` (`0xFFFFFFEF`), как в `win32-displayconfig` из Twinkle Tray.
/// В крейте `windows` 0.101 константа отсутствует — определяем вручную.
pub const SDR_WHITE_LEVEL_SET: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(-17);

/// Структура запроса `SET_SDR_WHITE_LEVEL` (28 байт с выравниванием):
/// header (20) + `sdr_white_level: u32` (ните, диапазон 1000..=6000) + `final_value: u8` (0..=255).
///
/// Отличается от GET-варианта `DISPLAYCONFIG_SDR_WHITE_LEVEL` (поле `SDRWhiteLevel`):
/// драйвер читает целевое значение из `sdr_white_level`/`finalValue` сразу за header.
#[repr(C)]
pub struct DisplayConfigSetSdrWhiteLevel {
    pub header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    pub sdr_white_level: u32,
    pub final_value: u8,
}

/// Активный вывод/монитор из `QueryDisplayConfig`.
#[derive(Debug, Clone)]
pub struct DisplayEntry {
    pub device_path: String,
    pub friendly_name: String,
    /// `viewGdiDeviceName` из `GET_SOURCE_NAME` — путь вида `\\.\DISPLAY1`,
    /// совпадающий с `MONITORINFOEXW.szDevice`. Ключ для матчинга [SW]-фолбэка.
    pub gdi_device_name: String,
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
        tracing::warn!(
            win32_error = sizes.0,
            "QueryDisplayConfig: GetDisplayConfigBufferSizes failed"
        );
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
        tracing::warn!(
            hresult = format!("0x{:08X}", hr.0),
            "QueryDisplayConfig failed"
        );
        return Err(win32_error(hr.0 as i32));
    }
    tracing::info!(
        paths = path_count,
        modes = mode_count,
        "QueryDisplayConfig: active paths"
    );
    let mut out = Vec::new();
    for path in paths.iter() {
        // GET_TARGET_NAME → monitorFriendlyDeviceName + monitorDevicePath + EDID.
        let mut info = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        info.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
        info.header.adapterId = path.targetInfo.adapterId;
        info.header.id = path.targetInfo.id;
        // SAFETY: header — первое поле DISPLAYCONFIG_TARGET_DEVICE_NAME, size заполнен.
        // DisplayConfigGetDeviceInfo возвращает Win32-код ошибки: 0 (ERROR_SUCCESS)
        // — УСПЕХ, а не BOOL. Код ошибки уже в возврате, GetLastError() не выставляется.
        let ok = DisplayConfigGetDeviceInfo(&mut info.header);
        if ok != 0 {
            tracing::warn!(
                win32_error = ok,
                "DisplayConfigGetDeviceInfo(GET_TARGET_NAME) failed for a path"
            );
            continue;
        }
        // GET_SOURCE_NAME → viewGdiDeviceName (`\\.\DISPLAY1`), матчится с szDevice.
        let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
        src.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
        src.header.adapterId = path.sourceInfo.adapterId;
        src.header.id = path.sourceInfo.id;
        let src_ok = DisplayConfigGetDeviceInfo(&mut src.header);
        let gdi_device_name = if src_ok == 0 {
            wide_to_string(&src.viewGdiDeviceName)
        } else {
            tracing::warn!(
                win32_error = src_ok,
                "DisplayConfigGetDeviceInfo(GET_SOURCE_NAME) failed for a path"
            );
            String::new()
        };
        out.push(DisplayEntry {
            device_path: wide_to_string(&info.monitorDevicePath),
            friendly_name: wide_to_string(&info.monitorFriendlyDeviceName),
            gdi_device_name,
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
    let ok = EnumDisplayMonitors(None, None, Some(enum_proc), LPARAM(ptr));
    if ok.0 == 0 {
        tracing::warn!(win32_error = GetLastError().0, "EnumDisplayMonitors failed");
    }
    tracing::info!(
        count = state.handles.len(),
        "EnumDisplayMonitors: active monitor handles"
    );
    state.handles
}

/// `(szDevice, rcMonitor)` для `HMONITOR` через `GetMonitorInfoW` + `MONITORINFOEXW`.
///
/// `szDevice` — путь устройства вида `\\.\DISPLAY1`; используется как фолбэк-имя
/// и как ключ покрытия, когда EDID-имя из DisplayConfig недоступно.
pub unsafe fn monitor_info_ex(hmonitor: HMONITOR) -> Option<(String, RECT)> {
    let mut mie = MONITORINFOEXW::default();
    // cbSize = размер MONITORINFOEXW, чтобы GetMonitorInfoW заполнил и szDevice.
    mie.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let ok = GetMonitorInfoW(hmonitor, std::ptr::addr_of_mut!(mie).cast::<MONITORINFO>());
    if ok.0 == 0 {
        tracing::warn!(win32_error = GetLastError().0, "GetMonitorInfoW failed");
        return None;
    }
    Some((wide_to_string(&mie.szDevice), mie.monitorInfo.rcMonitor))
}

/// Прочитать SDR white level (яркость HDR-панели в nits).
pub unsafe fn get_sdr_white_level(entry: &DisplayEntry) -> windows::core::Result<u32> {
    let mut info = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
    info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
    info.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
    info.header.adapterId = entry.adapter_luid;
    info.header.id = entry.target_id;
    let ok = DisplayConfigGetDeviceInfo(&mut info.header);
    if ok != 0 {
        return Err(win32_error(ok));
    }
    Ok(info.SDRWhiteLevel)
}

/// Записать SDR white level. Для HDR-панели обычно требует предварительно
/// включённый advanced color state (`SET_ADVANCED_COLOR_STATE`).
pub unsafe fn set_sdr_white_level(entry: &DisplayEntry, level: u32) -> windows::core::Result<()> {
    // SDR white level в нитах; драйвер принимает диапазон 1000..=6000.
    let clamped = level.clamp(1000, 6000);
    let info = DisplayConfigSetSdrWhiteLevel {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: SDR_WHITE_LEVEL_SET,
            size: size_of::<DisplayConfigSetSdrWhiteLevel>() as u32,
            adapterId: entry.adapter_luid,
            id: entry.target_id,
        },
        sdr_white_level: clamped,
        // final_value — целевое значение в 0..=255 (линейно поверх 1000..=6000 нит).
        final_value: ((clamped - 1000) * 255 / 5000) as u8,
    };
    let ok = DisplayConfigSetDeviceInfo(&info.header);
    if ok != 0 {
        return Err(win32_error(ok));
    }
    Ok(())
}
