//! WMI `root\wmi`: яркость встроенных панелей
//! (`WmiMonitorBrightness` / `WmiSetBrightness`).

use windows::core::BSTR;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_GENERIC_FLAG_TYPE,
};

use super::win32_error;

/// Встроенная панель, видимая через WMI.
#[derive(Debug, Clone)]
pub struct WmiMonitor {
    pub instance_name: String,
    pub current_brightness: u8,
}

unsafe fn connect() -> windows::core::Result<IWbemServices> {
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_ALL)?;
    locator.ConnectServer(
        &BSTR::from("ROOT\\WMI"),
        &BSTR::from(""),
        &BSTR::from(""),
        &BSTR::from(""),
        0,
        &BSTR::from(""),
        None,
    )
}

/// Перечислить встроенные панели и их текущую яркость.
pub unsafe fn enumerate_wmi_brightness() -> windows::core::Result<Vec<WmiMonitor>> {
    let services = connect()?;
    let set = services.ExecQuery(
        &BSTR::from("WQL"),
        &BSTR::from("SELECT InstanceName, CurrentBrightness FROM WmiMonitorBrightness"),
        WBEM_GENERIC_FLAG_TYPE(0),
        None,
    )?;
    let mut out = Vec::new();
    let mut objs: [Option<IWbemClassObject>; 1] = [None];
    loop {
        let mut fetched: u32 = 0;
        // ltimeout = -1 (ожидать бесконечно); fetched определяет конец выборки.
        let _hr = set.Next(-1, &mut objs, &mut fetched);
        if fetched == 0 {
            break;
        }
        let obj = objs[0].take().ok_or_else(|| win32_error(31))?;

        let mut inst_var = VARIANT::default();
        obj.Get(&BSTR::from("InstanceName"), 0, &mut inst_var, None, None)?;
        let instance_name = variant_to_string(&inst_var);

        let mut cur_var = VARIANT::default();
        obj.Get(
            &BSTR::from("CurrentBrightness"),
            0,
            &mut cur_var,
            None,
            None,
        )?;

        out.push(WmiMonitor {
            instance_name,
            current_brightness: variant_to_u8(&cur_var),
        });
    }
    Ok(out)
}

/// Установить яркость встроенной панели через метод `WmiSetBrightness`.
pub unsafe fn set_wmi_brightness(instance_name: &str, value: u8) -> windows::core::Result<()> {
    let services = connect()?;
    let path = format!(
        "WmiMonitorBrightnessMethods.InstanceName=\"{}\"",
        instance_name
    );

    let mut obj_out: Option<IWbemClassObject> = None;
    services.GetObject(
        &BSTR::from(&path),
        WBEM_GENERIC_FLAG_TYPE(0),
        None,
        Some(&mut obj_out),
        None,
    )?;
    let cls = obj_out.ok_or_else(|| win32_error(31))?;

    let mut insig: Option<IWbemClassObject> = None;
    cls.GetMethod(
        &BSTR::from("WmiSetBrightness"),
        0,
        &mut insig,
        std::ptr::null_mut(),
    )?;
    let insig = insig.ok_or_else(|| win32_error(31))?;
    let input = insig.SpawnInstance(0)?;

    let mut timeout = VARIANT::default();
    variant_set_u8(&mut timeout, 1);
    input.Put(&BSTR::from("timeout"), 0, &timeout, 0)?;

    let mut level = VARIANT::default();
    variant_set_u8(&mut level, value);
    input.Put(&BSTR::from("level"), 0, &level, 0)?;

    services.ExecMethod(
        &BSTR::from(&path),
        &BSTR::from("WmiSetBrightness"),
        WBEM_GENERIC_FLAG_TYPE(0),
        None,
        &input,
        None,
        None,
    )?;
    Ok(())
}

unsafe fn variant_set_u8(v: &mut VARIANT, val: u8) {
    // SAFETY: VARIANT — POD, владеем им эксклюзивно; пишем через явный deref ManuallyDrop.
    let inner = &mut *v.Anonymous.Anonymous;
    inner.vt = VT_UI1;
    inner.Anonymous.bVal = val;
}

unsafe fn variant_to_u8(v: &VARIANT) -> u8 {
    let inner = &v.Anonymous.Anonymous;
    if inner.vt == VT_UI1 {
        return inner.Anonymous.bVal;
    }
    0
}

unsafe fn variant_to_string(v: &VARIANT) -> String {
    let inner = &v.Anonymous.Anonymous;
    if inner.vt == VT_BSTR {
        let chars: &[u16] = &inner.Anonymous.bstrVal;
        return String::from_utf16_lossy(chars);
    }
    String::new()
}
