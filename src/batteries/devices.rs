//! Reads the battery levels of connected wireless devices.
//!
//! Windows itself knows the level of Bluetooth devices (the device property
//! Settings shows) and of Xbox controllers (XInput). Many wireless mice,
//! keyboards and headsets answer only their maker's protocol over HID; the
//! drivers here cover Logitech HID++ (mice, keyboards and headsets behind
//! Unifying / Bolt / LIGHTSPEED receivers or on a cable), SteelSeries
//! headsets and HyperX Cloud Alpha / Cloud II Wireless. Everything is read
//! only: no setting is written to a device.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_DevNode_Status, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
    CM_PROB, CR_SUCCESS, DIGCF_ALLCLASSES, DIGCF_PRESENT, DN_HAS_PROBLEM, HDEVINFO, SP_DEVINFO_DATA, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceInstanceIdW, SetupDiGetDevicePropertyW,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, PHIDP_PREPARSED_DATA, HidD_FlushQueue, HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetInputReport,
    HidD_GetPreparsedData, HidD_GetProductString, HidP_GetCaps,
};
use windows::Win32::Devices::Properties::{
    DEVPROPTYPE, DEVPROP_TYPE_BOOLEAN, DEVPROP_TYPE_BYTE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING, DEVPROP_TYPE_STRING_LIST,
    DEVPROP_TYPE_UINT32, DEVPKEY_Device_ContainerId, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_FriendlyName,
};
use windows::Win32::Foundation::{
    CloseHandle, DEVPROPKEY, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{GUID, HSTRING, PCSTR, PCWSTR};

/// What a device is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    Headset,
    Gamepad,
    Phone,
    Speaker,
    Other,
}

/// How the device is connected to the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Via {
    /// A USB cable (a mouse charging, for one).
    Cable,
    /// A 2.4 GHz receiver or dongle.
    Receiver,
    Bluetooth,
    Usb,
    Xbox,
}

/// One connected device and its battery level.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceBattery {
    /// Stable across polls.
    pub key: String,
    pub name: String,
    pub kind: DeviceKind,
    pub via: Via,
    /// 0..=100; `None` when the device answered without a level.
    pub percent: Option<u8>,
    pub charging: bool,
    /// A coarse reading ("Full", "Medium"...) when the device only gives steps.
    pub level: Option<&'static str>,
}

/// Every connected device that answers with a battery level right now.
/// Blocking: call from a worker thread.
pub fn poll() -> Vec<DeviceBattery> {
    let colls = enum_hid();
    let mut out: Vec<DeviceBattery> = Vec::new();
    poll_logitech(&colls, &mut out);
    poll_steelseries(&colls, &mut out);
    poll_hyperx(&colls, &mut out);
    poll_bluetooth(&mut out);
    poll_xinput(&mut out);
    out.sort_by(|a, b| kind_order(a.kind).cmp(&kind_order(b.kind)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

fn kind_order(k: DeviceKind) -> u8 {
    match k {
        DeviceKind::Mouse => 0,
        DeviceKind::Keyboard => 1,
        DeviceKind::Headset => 2,
        DeviceKind::Gamepad => 3,
        DeviceKind::Phone => 4,
        DeviceKind::Speaker => 5,
        DeviceKind::Other => 6,
    }
}

/// Adds `e`, replacing a receiver entry of the same physical device with a
/// direct (cable) reading when that one has a level.
fn add_device(out: &mut Vec<DeviceBattery>, e: DeviceBattery) {
    if let Some(existing) = out.iter_mut().find(|x| x.key == e.key) {
        let better = (existing.percent.is_none() && e.percent.is_some())
            || (existing.via == Via::Receiver && e.via == Via::Cable && e.percent.is_some());
        if better {
            *existing = e;
        }
    } else {
        out.push(e);
    }
}

fn guess_kind(name: &str) -> DeviceKind {
    let n = name.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["mouse", "trackball", "g502", "g305", "g304", "g102", "g203", "g402", "g703", "g903", "mx master", "mx anywhere", "mx ergo", "deathadder", "viper", "basilisk", "orochi"]) {
        DeviceKind::Mouse
    } else if has(&["keyboard", "keypad", "g915", "g913", "g613", "g715", "g815", "mx keys", "apex", "keychron", "blackwidow", "huntsman"]) {
        DeviceKind::Keyboard
    } else if has(&["headset", "headphone", "earbud", "earphone", "buds", "airpods", "arctis", "g733", "g535", "g435", "g935", "g635", "cloud alpha", "cloud ii", "cloud iii"]) {
        DeviceKind::Headset
    } else if has(&["gamepad", "controller", "dualsense", "dualshock", "joy-con", "xbox"]) {
        DeviceKind::Gamepad
    } else if has(&["speaker", "soundbar"]) {
        DeviceKind::Speaker
    } else if has(&["phone", "pixel", "galaxy", "iphone"]) {
        DeviceKind::Phone
    } else {
        DeviceKind::Other
    }
}

fn clamp100(v: i32) -> u8 {
    v.clamp(0, 100) as u8
}

fn map_to_100(v: i32, lo: i32, hi: i32) -> u8 {
    if hi <= lo {
        clamp100(v)
    } else {
        clamp100((v - lo) * 100 / (hi - lo))
    }
}

// ---------------------------------------------------------------------------
// HID collections and the shared handle layer
// ---------------------------------------------------------------------------

/// `GUID_DEVINTERFACE_HID`: every HID collection Windows exposes.
const GUID_DEVINTERFACE_HID: GUID = GUID::from_u128(0x4d1e55b2_f16f_11cf_88cb_001111000030);

struct HidColl {
    path: String,
    vid: u16,
    pid: u16,
    iface: Option<u8>,
    product: String,
    page: u16,
    usage: u16,
    in_len: u16,
    out_len: u16,
    feat_len: u16,
}

impl HidColl {
    fn is_bluetooth(&self) -> bool {
        let p = self.path.to_ascii_lowercase();
        p.contains("{00001812-") || p.contains("{00001124-")
    }

    /// The interface a collection belongs to, without its collection number
    /// and trailing index: the short and long HID++ collections of one
    /// receiver share it.
    fn physical_key(&self) -> String {
        let p = self.path.to_ascii_lowercase();
        let parts: Vec<&str> = p.split('#').collect();
        if parts.len() < 4 {
            return p;
        }
        let hw = match parts[1].find("&col") {
            Some(i) if parts[1].len() >= i + 6 => format!("{}{}", &parts[1][..i], &parts[1][i + 6..]),
            _ => parts[1].to_string(),
        };
        let inst = match parts[2].rfind('&') {
            Some(i) => &parts[2][..i],
            None => parts[2],
        };
        format!("{hw}#{inst}")
    }
}

fn hex_after(s: &str, marker: &str) -> Option<u16> {
    let at = s.find(marker)? + marker.len();
    u16::from_str_radix(s.get(at..at + 4)?, 16).ok()
}

fn read_hid_coll(path: &str) -> Option<HidColl> {
    let lower = path.to_ascii_lowercase();
    hex_after(&lower, "vid_")?;
    hex_after(&lower, "pid_")?;
    let iface = lower.find("&mi_").and_then(|i| u8::from_str_radix(lower.get(i + 4..i + 6)?, 16).ok());

    let h = unsafe { CreateFileW(&HSTRING::from(path), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, None, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, None) }.ok()?;
    let mut attr = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
    if unsafe { HidD_GetAttributes(h, &mut attr) } == 0 {
        unsafe {
            let _ = CloseHandle(h);
        }
        return None;
    }
    let mut pbuf = [0u16; 128];
    let product = if unsafe { HidD_GetProductString(h, pbuf.as_mut_ptr().cast(), (pbuf.len() * 2) as u32) } != 0 {
        let end = pbuf.iter().position(|&c| c == 0).unwrap_or(pbuf.len());
        String::from_utf16_lossy(&pbuf[..end]).trim().to_string()
    } else {
        String::new()
    };
    let mut pp = PHIDP_PREPARSED_DATA(0);
    let mut caps = HIDP_CAPS::default();
    let has_caps = if unsafe { HidD_GetPreparsedData(h, &mut pp) } != 0 {
        let r = unsafe { HidP_GetCaps(pp, &mut caps) };
        unsafe {
            let _ = HidD_FreePreparsedData(pp);
        }
        r.0 >= 0
    } else {
        false
    };
    unsafe {
        let _ = CloseHandle(h);
    }
    if !has_caps {
        return None;
    }
    Some(HidColl {
        path: path.to_string(),
        vid: attr.VendorID,
        pid: attr.ProductID,
        iface,
        product,
        page: caps.UsagePage,
        usage: caps.Usage,
        in_len: caps.InputReportByteLength,
        out_len: caps.OutputReportByteLength,
        feat_len: caps.FeatureReportByteLength,
    })
}

fn enum_hid() -> Vec<HidColl> {
    let mut len = 0u32;
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, &GUID_DEVINTERFACE_HID, PCWSTR::null(), CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS
        || len == 0
    {
        return Vec::new();
    }
    let mut buf = vec![0u16; len as usize];
    if unsafe { CM_Get_Device_Interface_ListW(&GUID_DEVINTERFACE_HID, PCWSTR::null(), &mut buf, CM_GET_DEVICE_INTERFACE_LIST_PRESENT) } != CR_SUCCESS {
        return Vec::new();
    }
    buf.split(|c| *c == 0)
        .filter(|s| !s.is_empty())
        .filter_map(|s| read_hid_coll(&String::from_utf16_lossy(s)))
        .collect()
}

fn is_pending(e: &windows::core::Error) -> bool {
    e.code() == ERROR_IO_PENDING.to_hresult()
}

/// An open HID collection, with timeouts on every read and write. Reports
/// follow hidapi conventions: writes are padded to the output report length,
/// and a leading zero (the "no report ID" byte of a reply) is dropped.
struct HidDev {
    h: HANDLE,
    in_len: usize,
    out_len: usize,
    feat_len: usize,
}

impl Drop for HidDev {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

impl HidDev {
    fn open(c: &HidColl) -> Option<Self> {
        let h = unsafe {
            CreateFileW(
                &HSTRING::from(c.path.as_str()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .ok()?;
        Some(Self { h, in_len: c.in_len as usize, out_len: c.out_len as usize, feat_len: c.feat_len as usize })
    }

    fn io(&self, write: bool, buf: &mut [u8], timeout_ms: u32) -> Option<usize> {
        let ev = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
        let r = unsafe {
            if write {
                WriteFile(self.h, Some(buf), None, Some(&mut ov))
            } else {
                ReadFile(self.h, Some(buf), None, Some(&mut ov))
            }
        };
        let mut n = 0u32;
        let mut ok = false;
        match r {
            Ok(()) => ok = unsafe { GetOverlappedResult(self.h, &ov, &mut n, false) }.is_ok(),
            Err(e) if is_pending(&e) => {
                if unsafe { WaitForSingleObject(ev, timeout_ms) } == WAIT_OBJECT_0 {
                    ok = unsafe { GetOverlappedResult(self.h, &ov, &mut n, false) }.is_ok();
                } else {
                    unsafe {
                        let _ = CancelIoEx(self.h, Some(&ov));
                        let _ = GetOverlappedResult(self.h, &ov, &mut n, true);
                    }
                }
            }
            Err(_) => {}
        }
        unsafe {
            let _ = CloseHandle(ev);
        }
        ok.then_some(n as usize)
    }

    fn write(&self, data: &[u8], timeout_ms: u32) -> bool {
        if self.out_len == 0 || data.len() > self.out_len {
            return false;
        }
        let mut buf = vec![0u8; self.out_len];
        buf[..data.len()].copy_from_slice(data);
        self.io(true, &mut buf, timeout_ms).is_some()
    }

    fn read(&self, timeout_ms: u32) -> Option<Vec<u8>> {
        if self.in_len == 0 {
            return None;
        }
        let mut buf = vec![0u8; self.in_len];
        let n = self.io(false, &mut buf, timeout_ms)?;
        if n == 0 {
            return None;
        }
        let raw = &buf[..n.min(buf.len())];
        let off = usize::from(raw[0] == 0);
        Some(raw[off..].to_vec())
    }

    fn flush(&self) {
        unsafe {
            let _ = HidD_FlushQueue(self.h);
        }
    }

    fn get_feature(&self, id: u8) -> Option<Vec<u8>> {
        if self.feat_len == 0 {
            return None;
        }
        let mut buf = vec![0u8; self.feat_len];
        buf[0] = id;
        (unsafe { HidD_GetFeature(self.h, buf.as_mut_ptr().cast(), buf.len() as u32) } != 0).then_some(buf)
    }

    fn get_input_report(&self, id: u8) -> Option<Vec<u8>> {
        if self.in_len == 0 {
            return None;
        }
        let mut buf = vec![0u8; self.in_len];
        buf[0] = id;
        (unsafe { HidD_GetInputReport(self.h, buf.as_mut_ptr().cast(), buf.len() as u32) } != 0).then_some(buf)
    }
}

// ---------------------------------------------------------------------------
// Logitech HID++ (mice, keyboards, headsets)
// ---------------------------------------------------------------------------

const HIDPP_SW_ID: u8 = 0x0D;

struct Hidpp {
    short: Option<HidDev>,
    long: Option<HidDev>,
}

enum Reply {
    Ok(Vec<u8>),
    Err(u8),
    None,
}

impl Hidpp {
    fn open(short: Option<&HidColl>, long: Option<&HidColl>) -> Option<Self> {
        let short = short.and_then(HidDev::open);
        let long = long.and_then(HidDev::open);
        (short.is_some() || long.is_some()).then_some(Self { short, long })
    }

    fn request(&self, idx: u8, b2: u8, b3: u8, params: &[u8], force_short: bool, timeout_ms: u32) -> Reply {
        let use_long = self.long.is_some() && !force_short;
        let dev = if use_long {
            self.long.as_ref().expect("use_long means a long collection")
        } else {
            match &self.short {
                Some(d) => d,
                None => return Reply::None,
            }
        };
        let mut msg = [0u8; 20];
        let len: usize = if use_long { 20 } else { 7 };
        msg[0] = if use_long { 0x11 } else { 0x10 };
        msg[1] = idx;
        msg[2] = b2;
        msg[3] = b3;
        for (i, &v) in params.iter().take(len.saturating_sub(4)).enumerate() {
            msg[4 + i] = v;
        }
        if let Some(d) = &self.long {
            d.flush();
        }
        if let Some(d) = &self.short {
            d.flush();
        }
        if !dev.write(&msg[..len], 500) {
            return Reply::None;
        }
        let end = Instant::now() + Duration::from_millis(timeout_ms as u64);
        while Instant::now() < end {
            for d in [self.long.as_ref(), self.short.as_ref()].into_iter().flatten() {
                while Instant::now() < end {
                    let Some(r) = d.read(15) else { break };
                    if r.len() < 7 || (r[0] != 0x10 && r[0] != 0x11) || r[1] != idx {
                        continue;
                    }
                    if r[2] == b2 && r[3] == b3 {
                        return Reply::Ok(r[4..].to_vec());
                    }
                    if (r[2] == 0xFF || r[2] == 0x8F) && r[3] == b2 && r.get(4) == Some(&b3) {
                        return Reply::Err(*r.get(5).unwrap_or(&0));
                    }
                }
            }
        }
        Reply::None
    }

    fn call(&self, idx: u8, feature: u8, function: u8, params: &[u8]) -> Option<Vec<u8>> {
        match self.request(idx, feature, (function << 4) | HIDPP_SW_ID, params, false, 500) {
            Reply::Ok(p) => Some(p),
            _ => None,
        }
    }

    fn feature(&self, idx: u8, feature_id: u16) -> u8 {
        self.call(idx, 0x00, 0, &[(feature_id >> 8) as u8, feature_id as u8]).and_then(|p| p.first().copied()).unwrap_or(0)
    }
}

fn logi_kind_from_type(t: u8) -> Option<DeviceKind> {
    match t {
        0x00 | 0x02 => Some(DeviceKind::Keyboard),
        0x03 | 0x04 | 0x05 => Some(DeviceKind::Mouse),
        0x08 => Some(DeviceKind::Headset),
        0x0B | 0x0C => Some(DeviceKind::Gamepad),
        _ => None,
    }
}

/// Reads the device name (feature 0x0005) and kind (feature 0x0002).
fn logi_name_type(h: &Hidpp, idx: u8, name: &mut String, kind: &mut Option<DeviceKind>) {
    let f = h.feature(idx, 0x0005);
    if f == 0 {
        return;
    }
    if let Some(p) = h.call(idx, f, 0, &[])
        && !p.is_empty()
    {
        let len = p[0] as usize;
        let mut bytes: Vec<u8> = Vec::new();
        let mut guard = 0;
        while bytes.len() < len && guard < 16 {
            guard += 1;
            let Some(q) = h.call(idx, f, 1, &[bytes.len() as u8]) else { break };
            if q.is_empty() {
                break;
            }
            let before = bytes.len();
            for &ch in &q {
                if bytes.len() >= len || ch == 0 {
                    break;
                }
                bytes.push(ch);
            }
            if bytes.len() == before {
                break;
            }
        }
        if !bytes.is_empty() {
            let text: String = bytes.iter().map(|&b| b as char).collect();
            if text.starts_with("Logitech") || text.starts_with("G ") || text.starts_with("MX") {
                *name = text;
            } else {
                *name = format!("Logitech {text}");
            }
        }
    }
    // DEVICE_NAME fn 2: the device's type (keyboard, mouse, headset...).
    if let Some(p) = h.call(idx, f, 2, &[])
        && let Some(&t) = p.first()
    {
        *kind = logi_kind_from_type(t);
    }
}

fn interpolate(mv: i32, table: &[(i32, i32)]) -> u8 {
    if mv >= table[0].0 {
        return clamp100(table[0].1);
    }
    for w in table.windows(2) {
        let ((v0, p0), (v1, p1)) = (w[0], w[1]);
        if mv >= v1 {
            let t = (mv - v1) as f32 / (v0 - v1).max(1) as f32;
            return clamp100((p1 as f32 + t * (p0 - p1) as f32).round() as i32);
        }
    }
    clamp100(table[table.len() - 1].1)
}

fn li_ion_percent(mv: i32) -> u8 {
    interpolate(mv, &[(4186, 100), (4067, 90), (3989, 80), (3922, 70), (3859, 60), (3811, 50), (3778, 40), (3751, 30), (3717, 20), (3671, 10), (3646, 5), (3579, 2), (3500, 0)])
}

fn logi_headset_percent(pid: u16, mv: i32) -> u8 {
    // Voltage curves from the G HUB power models / HeadsetControl; a typical
    // Li-ion headset curve otherwise.
    const G535: &[(i32, i32)] = &[(4175, 100), (3817, 50), (3766, 30), (3730, 20), (3664, 5), (3310, 0)];
    const G633: &[(i32, i32)] = &[(4100, 100), (3950, 80), (3850, 60), (3750, 40), (3650, 20), (3500, 10), (3300, 5), (3150, 0)];
    const G733: &[(i32, i32)] = &[(4175, 100), (4127, 95), (4086, 90), (4054, 85), (4001, 80), (3968, 75), (3944, 70), (3914, 65), (3875, 60), (3840, 55), (3818, 50), (3800, 45), (3783, 40), (3771, 35), (3759, 30), (3744, 25), (3725, 20), (3695, 15), (3675, 10), (3630, 5), (3341, 0)];
    const PRO_X: &[(i32, i32)] = &[(4102, 100), (4046, 95), (3993, 90), (3950, 85), (3915, 80), (3877, 75), (3838, 70), (3809, 65), (3789, 60), (3772, 55), (3758, 50), (3747, 45), (3736, 40), (3722, 35), (3707, 30), (3687, 25), (3661, 20), (3644, 15), (3548, 10), (3426, 5), (3293, 0)];
    const DEFAULT: &[(i32, i32)] = &[(4100, 100), (3850, 50), (3780, 30), (3730, 20), (3650, 5), (3300, 0)];
    let table = match pid {
        0x0AC4 => G535,
        0x0A5C | 0x0A89 | 0x0A5B | 0x0A87 | 0x0AFE => G633,
        0x0AB5 => G733,
        0x0AAA | 0x0ABA => PRO_X,
        _ => DEFAULT,
    };
    interpolate(mv, table)
}

/// Battery from the HID++ 2.0 battery features: unified (0x1004), status
/// (0x1000), voltage (0x1001) or ADC (0x1F20).
fn logi_battery_20(h: &Hidpp, idx: u8, pid: u16) -> Option<(Option<u8>, bool)> {
    let f = h.feature(idx, 0x1004);
    if f != 0
        && let Some(p) = h.call(idx, f, 1, &[])
        && p.len() >= 3
    {
        let (soc, level, st) = (p[0], p[1], p[2]);
        let percent = if (1..=100).contains(&soc) {
            Some(soc)
        } else if level != 0 {
            Some(if level & 8 != 0 {
                100
            } else if level & 4 != 0 {
                60
            } else if level & 2 != 0 {
                20
            } else {
                5
            })
        } else {
            None
        };
        return Some((percent, matches!(st, 1..=3)));
    }
    let f = h.feature(idx, 0x1000);
    if f != 0
        && let Some(p) = h.call(idx, f, 0, &[])
        && p.len() >= 3
    {
        let st = p[2];
        let mut percent = (p[0] <= 100).then_some(p[0]);
        if percent == Some(0) && st == 3 {
            percent = Some(100);
        }
        if percent.is_some() {
            return Some((percent, matches!(st, 1..=4)));
        }
    }
    let f = h.feature(idx, 0x1001);
    if f != 0
        && let Some(p) = h.call(idx, f, 0, &[])
        && p.len() >= 3
    {
        let mv = (i32::from(p[0]) << 8) | i32::from(p[1]);
        if mv > 0 {
            return Some((Some(li_ion_percent(mv)), p[2] & 0x80 != 0));
        }
    }
    let f = h.feature(idx, 0x1F20);
    if f != 0
        && let Some(p) = h.call(idx, f, 0, &[])
        && p.len() >= 3
    {
        let mv = (i32::from(p[0]) << 8) | i32::from(p[1]);
        if mv > 0 {
            return Some((Some(logi_headset_percent(pid, mv)), p[2] == 0x03));
        }
    }
    None
}

/// HID++ 1.0 devices: register 0x0D (percent) or 0x07 (seven steps).
fn logi_battery_10(h: &Hidpp, idx: u8) -> Option<(u8, bool)> {
    if let Reply::Ok(p) = h.request(idx, 0x81, 0x0D, &[], true, 500)
        && p.len() >= 3
        && (1..=100).contains(&p[0])
    {
        return Some((p[0], (0x21..=0x26).contains(&p[2])));
    }
    if let Reply::Ok(p) = h.request(idx, 0x81, 0x07, &[], true, 500)
        && p.len() >= 2
        && p[0] != 0
    {
        const PCT: [u8; 8] = [0, 5, 10, 20, 35, 50, 75, 100];
        return Some((PCT[usize::from(p[0]).min(7)], (0x21..=0x26).contains(&p[1])));
    }
    None
}

fn logi_unit_id(h: &Hidpp, idx: u8) -> Option<String> {
    let f = h.feature(idx, 0x0003);
    if f == 0 {
        return None;
    }
    let p = h.call(idx, f, 0, &[])?;
    if p.len() < 5 || p[1..5].iter().all(|&b| b == 0) {
        return None;
    }
    Some(format!("{:02x}{:02x}{:02x}{:02x}", p[1], p[2], p[3], p[4]))
}

fn poll_logitech(colls: &[HidColl], out: &mut Vec<DeviceBattery>) {
    let mut pids: Vec<u16> = Vec::new();
    for c in colls.iter().filter(|c| c.vid == 0x046D) {
        let passthrough = matches!(c.pid, 0xC54F | 0xC0A9 | 0xC0A4 | 0xC36D);
        let is_short = c.out_len == 7 && ((c.page == 0xFF00 && c.usage == 0x0001) || (passthrough && c.page == 0xFF43 && c.usage == 0x0301));
        let is_long = c.out_len == 20
            && ((c.page == 0xFF00 && c.usage == 0x0002) || (c.page == 0xFF43 && (c.usage == 0x0202 || (passthrough && c.usage == 0x0302))));
        if (is_short || is_long) && !pids.contains(&c.pid) {
            pids.push(c.pid);
        }
    }
    for pid in pids {
        let passthrough = matches!(pid, 0xC54F | 0xC0A9 | 0xC0A4 | 0xC36D);
        let short_c: Vec<&HidColl> = colls
            .iter()
            .filter(|c| c.vid == 0x046D && c.pid == pid && c.out_len == 7)
            .filter(|c| (c.page == 0xFF00 && c.usage == 0x0001) || (passthrough && c.page == 0xFF43 && c.usage == 0x0301))
            .collect();
        let long_c: Vec<&HidColl> = colls
            .iter()
            .filter(|c| c.vid == 0x046D && c.pid == pid && c.out_len == 20)
            .filter(|c| (c.page == 0xFF00 && c.usage == 0x0002) || (c.page == 0xFF43 && (c.usage == 0x0202 || (passthrough && c.usage == 0x0302))))
            .collect();
        let mut groups: Vec<String> = Vec::new();
        for c in short_c.iter().chain(long_c.iter()) {
            let k = c.physical_key();
            if !groups.contains(&k) {
                groups.push(k);
            }
        }
        for (g, key) in groups.iter().enumerate() {
            let shorts: Vec<&HidColl> = short_c.iter().copied().filter(|c| c.physical_key() == *key).collect();
            let longs: Vec<&HidColl> = long_c.iter().copied().filter(|c| c.physical_key() == *key).collect();
            let suffix = if g == 0 { String::new() } else { format!("#{}", g + 1) };
            poll_logitech_group(pid, &shorts, &longs, &suffix, key, out);
        }
    }
}

fn poll_logitech_group(pid: u16, shorts: &[&HidColl], longs: &[&HidColl], suffix: &str, group: &str, out: &mut Vec<DeviceBattery>) {
    let Some(h) = Hidpp::open(shorts.first().copied(), longs.first().copied()) else { return };
    let physical = longs.first().or_else(|| shorts.first()).copied();
    let Some(physical) = physical else { return };
    let product = physical.product.clone();
    let receiver = product.to_ascii_lowercase().contains("receiver");
    let bluetooth = physical.is_bluetooth();
    let passthrough = pid == 0xC54F;

    let direct_ping = if passthrough || bluetooth {
        true
    } else {
        !receiver
            && matches!(
                h.request(0xFF, 0x00, 0x10 | HIDPP_SW_ID, &[0, 0, 0x5A], false, 400),
                Reply::Ok(p) if p.len() >= 3 && p[0] >= 2
            )
    };
    let indices: &[u8] = if passthrough {
        &[1]
    } else if direct_ping {
        &[0xFF]
    } else {
        &[1, 2, 3, 4, 5, 6]
    };

    for &idx in indices {
        let ping = h.request(idx, 0x00, 0x10 | HIDPP_SW_ID, &[0, 0, 0x5A], false, if idx == 0xFF { 400 } else { 800 });
        let found = match ping {
            Reply::Ok(p) if p.len() >= 3 && p[0] >= 2 => {
                let mut name = if idx == 0xFF && !product.is_empty() { product.clone() } else { "Logitech wireless device".to_string() };
                let mut kind: Option<DeviceKind> = None;
                logi_name_type(&h, idx, &mut name, &mut kind);
                let mut battery = logi_battery_20(&h, idx, pid).or_else(|| {
                    // A HID++ 1.0 device answers the ping with "invalid sub id".
                    logi_battery_10(&h, idx).map(|(pct, charging)| (Some(pct), charging))
                });
                if let Some((percent, charging)) = battery.take() {
                    let key = match logi_unit_id(&h, idx) {
                        Some(unit) => format!("logi:unit:{unit}"),
                        None => format!("logi:{pid:04x}:{idx}:{group}"),
                    };
                    let kind = kind.filter(|k| *k != DeviceKind::Other).unwrap_or_else(|| guess_kind(&name));
                    let via = if idx == 0xFF {
                        if bluetooth { Via::Bluetooth } else { Via::Cable }
                    } else {
                        Via::Receiver
                    };
                    add_device(out, DeviceBattery { key, name, kind, via, percent, charging, level: None });
                }
                true
            }
            Reply::Err(0x01) => {
                // A HID++ 1.0 device: no device information feature.
                if let Some((pct, charging)) = logi_battery_10(&h, idx) {
                    let name = if idx == 0xFF && !product.is_empty() { product.clone() } else { "Logitech wireless device".to_string() };
                    let kind = guess_kind(&name);
                    let via = if idx == 0xFF {
                        if bluetooth { Via::Bluetooth } else { Via::Cable }
                    } else {
                        Via::Receiver
                    };
                    add_device(out, DeviceBattery { key: format!("logi:{pid:04x}:{idx}:{group}{suffix}"), name, kind, via, percent: Some(pct), charging, level: None });
                }
                true
            }
            _ => false,
        };
        if found && idx == 0xFF {
            break;
        }
    }
}

// ---------------------------------------------------------------------------
// SteelSeries headsets
// ---------------------------------------------------------------------------

fn ss_write_read(d: &HidDev, req: &[u8], timeout_ms: u32) -> Option<Vec<u8>> {
    d.flush();
    if !d.write(req, 500) {
        return None;
    }
    d.read(timeout_ms)
}

fn ss_headset(pid: u16, name: &str, percent: u8, charging: bool) -> Option<Option<DeviceBattery>> {
    Some(Some(DeviceBattery {
        key: format!("steelseries:{pid:04x}"),
        name: name.to_string(),
        kind: DeviceKind::Headset,
        via: Via::Receiver,
        percent: Some(percent),
        charging,
        level: None,
    }))
}

/// Reads one SteelSeries model on a matching collection. `None`: no answer
/// on this collection (try the next); `Some(None)`: answered, headset is off.
fn ss_read_model(c: &HidColl, pid: u16) -> Option<Option<DeviceBattery>> {
    let d = HidDev::open(c)?;
    match pid {
        0x12E0 | 0x12E5 | 0x225D => {
            // Arctis Nova Pro Wireless: 06 B0 -> [15] status (1 off, 2 charging), [6] level 0..8.
            let r = ss_write_read(&d, &[0x06, 0xB0], 1000)?;
            if r.len() < 16 {
                return None;
            }
            if r[15] == 0x01 {
                return Some(None);
            }
            ss_headset(pid, "SteelSeries Arctis Nova Pro Wireless", map_to_100(i32::from(r[6]), 0, 8), r[15] == 0x02)
        }
        0x12B3 | 0x12B6 | 0x12D7 => {
            // Arctis 1 / 1 Xbox / 7X: 06 12 -> [2] 01 offline, [3] %.
            let r = ss_write_read(&d, &[0x06, 0x12], 1000)?;
            if r.len() < 4 {
                return None;
            }
            if r[2] == 0x01 {
                return Some(None);
            }
            ss_headset(pid, "SteelSeries Arctis 1 Wireless", clamp100(i32::from(r[3])), false)
        }
        0x1260 | 0x12AD | 0x1252 => {
            // Arctis 7 / Pro 2019: 06 18 -> [2] %.
            let r = ss_write_read(&d, &[0x06, 0x18], 1000)?;
            if r.len() < 3 {
                return None;
            }
            let pct = clamp100(i32::from(r[2]));
            if pct == 0 {
                return Some(None);
            }
            ss_headset(pid, if pid == 0x1252 { "SteelSeries Arctis Pro" } else { "SteelSeries Arctis 7" }, pct, false)
        }
        0x12C2 => {
            // Arctis 9: 00 20 -> [3] raw 0x64..0x9A, [4] 01 charging.
            let r = ss_write_read(&d, &[0x00, 0x20], 1000)?;
            if r.len() < 5 {
                return None;
            }
            ss_headset(pid, "SteelSeries Arctis 9", map_to_100(i32::from(r[3]), 0x64, 0x9A), r[4] == 0x01)
        }
        0x220E | 0x2212 | 0x2216 | 0x2236 | 0x2269 | 0x226D | 0x2232 | 0x2253 | 0x2255 | 0x2264 | 0x230A | 0x2317 | 0x2202 | 0x22A1 | 0x227E
        | 0x2206 | 0x2258 | 0x229E | 0x22AD | 0x223A | 0x22A9 | 0x227A | 0x22A4 | 0x22A5 | 0x220A | 0x22A7 | 0x22AB => {
            // Nova family: 00 B0 -> a status block whose layout depends on the model.
            let r = ss_write_read(&d, &[0x00, 0xB0], 1000)?;
            if r.len() < 7 {
                return None;
            }
            if matches!(pid, 0x220E | 0x2212 | 0x2216 | 0x2236) {
                let connected = r[1] != 0x01;
                if !connected {
                    return Some(None);
                }
                return ss_headset(pid, "SteelSeries Arctis 7+", map_to_100(i32::from(r[2]), 0, 4), r[3] == 0x01);
            }
            if matches!(pid, 0x2269 | 0x226D | 0x2232 | 0x2253 | 0x2255 | 0x2264) {
                if r[1] == 0x02 {
                    return Some(None);
                }
                let name = if pid == 0x2232 {
                    "SteelSeries Arctis Nova 5"
                } else if matches!(pid, 0x2253 | 0x2255 | 0x2264) {
                    "SteelSeries Arctis Nova 5X"
                } else {
                    "SteelSeries Arctis Nova 3P Wireless"
                };
                return ss_headset(pid, name, clamp100(i32::from(r[3])), r[4] == 0x01);
            }
            if pid == 0x230A || pid == 0x2317 {
                let mut lvl: i32 = -1;
                if r[3] == 0x03 {
                    lvl = i32::from(r[5]);
                }
                if r[4] == 0x03 {
                    lvl = if lvl < 0 { i32::from(r[6]) } else { lvl.min(i32::from(r[6])) };
                }
                if lvl < 0 {
                    return Some(None);
                }
                let name = if pid == 0x2317 { "SteelSeries Arctis GameBuds X" } else { "SteelSeries Arctis GameBuds" };
                return ss_headset(pid, name, clamp100(lvl), false);
            }
            let discrete = matches!(pid, 0x2202 | 0x2206 | 0x220A | 0x223A | 0x227A | 0x22A4);
            if r[3] == 0x00 {
                return Some(None);
            }
            let pct = if discrete { map_to_100(i32::from(r[2]), 0, 4) } else { clamp100(i32::from(r[2])) };
            ss_headset(pid, "SteelSeries Arctis Nova 7", pct, r[3] == 0x01 || r[3] == 0x02)
        }
        _ => Some(None),
    }
}

fn poll_steelseries(colls: &[HidColl], out: &mut Vec<DeviceBattery>) {
    let mut pids: Vec<u16> = colls.iter().filter(|c| c.vid == 0x1038).map(|c| c.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    for pid in pids {
        let nova_pro = matches!(pid, 0x12E0 | 0x12E5 | 0x225D);
        let arctis_old = matches!(pid, 0x12B3 | 0x12B6 | 0x12D7 | 0x1260 | 0x12AD | 0x1252);
        let nova_family = matches!(
            pid,
            0x220E | 0x2212 | 0x2216 | 0x2236 | 0x2269 | 0x226D | 0x2232 | 0x2253 | 0x2255 | 0x2264 | 0x230A | 0x2317 | 0x2202 | 0x22A1 | 0x227E | 0x2206
                | 0x2258 | 0x229E | 0x22AD | 0x223A | 0x22A9 | 0x227A | 0x22A4 | 0x22A5 | 0x220A | 0x22A7 | 0x22AB
        );
        let arctis9 = pid == 0x12C2;
        if !nova_pro && !arctis_old && !nova_family && !arctis9 {
            continue;
        }
        let matches: Vec<&HidColl> = colls
            .iter()
            .filter(|c| c.vid == 0x1038 && c.pid == pid && c.out_len > 0 && c.in_len > 0)
            .filter(|c| {
                if nova_pro {
                    c.iface == Some(4)
                } else if arctis_old {
                    c.page == 0xFF43 && c.usage == 0x0202
                } else if arctis9 {
                    c.iface == Some(0)
                } else {
                    c.page == 0xFFC0 && c.usage == 0x0001
                }
            })
            .collect();
        for c in matches {
            match ss_read_model(c, pid) {
                Some(Some(dev)) => {
                    add_device(out, dev);
                    break;
                }
                Some(None) => break,
                None => continue,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// HyperX headsets
// ---------------------------------------------------------------------------

fn hx_query(d: &HidDev, req: &[u8], timeout_ms: u32, accept: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    d.flush();
    if !d.write(req, 500) {
        return None;
    }
    let end = Instant::now() + Duration::from_millis(timeout_ms as u64);
    loop {
        let now = Instant::now();
        if now >= end {
            return None;
        }
        let left = (end - now).as_millis().clamp(1, u32::MAX as u128) as u32;
        let r = d.read(left)?;
        if accept(&r) {
            return Some(r);
        }
    }
}

fn poll_hyperx(colls: &[HidColl], out: &mut Vec<DeviceBattery>) {
    let mut pids: Vec<u16> = colls.iter().filter(|c| c.vid == 0x03F0).map(|c| c.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    for pid in pids {
        match pid {
            0x098D => {
                // Cloud Alpha Wireless: 21 BB <cmd>; 03 -> [3]==1 offline, 0C -> [3]==1 charging, 0B -> [3] %.
                let cs: Vec<&HidColl> = colls.iter().filter(|c| c.vid == 0x03F0 && c.pid == pid && c.page >= 0xFF00 && c.out_len >= 3 && c.in_len >= 4).collect();
                for c in cs {
                    let Some(d) = HidDev::open(c) else { continue };
                    let q = |cmd: u8| hx_query(&d, &[0x21, 0xBB, cmd], 1000, |r| r.len() >= 4 && r[0] == 0x21 && r[2] == cmd);
                    let Some(status) = q(0x03) else { continue };
                    if status[3] == 0x01 {
                        break;
                    }
                    let charging = q(0x0C).is_some_and(|r| r[3] == 0x01);
                    let percent = q(0x0B).filter(|r| r[3] <= 100).map(|r| r[3]);
                    add_device(
                        out,
                        DeviceBattery {
                            key: "hyperx:098d".into(),
                            name: "HyperX Cloud Alpha Wireless".into(),
                            kind: DeviceKind::Headset,
                            via: Via::Receiver,
                            percent,
                            charging,
                            level: None,
                        },
                    );
                    break;
                }
            }
            0x0696 | 0x018B | 0x0C8C => {
                // Cloud II Wireless / Cloud Flight for PS: 06 FF BB <cmd>; 02 -> [7] %, 03 -> [4] charging.
                let cs: Vec<&HidColl> = colls.iter().filter(|c| c.vid == 0x03F0 && c.pid == pid && c.page == 0xFF90 && c.usage == 0x0303).collect();
                for c in cs {
                    let Some(d) = HidDev::open(c) else { continue };
                    let q = |cmd: u8| {
                        hx_query(&d, &[0x06, 0xFF, 0xBB, cmd], 1000, |r| {
                            r.len() >= 8 && r[0] == 0x06 && r[1] == 0xFF && r[2] == 0xBB && r[3] == cmd
                        })
                    };
                    let Some(r) = q(0x02) else { continue };
                    if r[7] > 100 {
                        break;
                    }
                    let charging = q(0x03).is_some_and(|r| r[4] == 1);
                    add_device(
                        out,
                        DeviceBattery {
                            key: format!("hyperx:{pid:04x}"),
                            name: "HyperX Cloud II Wireless".into(),
                            kind: DeviceKind::Headset,
                            via: Via::Receiver,
                            percent: Some(r[7]),
                            charging,
                            level: None,
                        },
                    );
                    break;
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Bluetooth devices: the level Windows keeps in a device property
// ---------------------------------------------------------------------------

const KEY_BT_BATTERY: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x104ea319_6ee2_4701_bd47_8ddbf425bbe5), pid: 2 };
const KEY_IS_CONNECTED: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x83da6326_97a6_4088_9453_a1923f573b29), pid: 15 };
const KEY_CLASS_OF_DEVICE: DEVPROPKEY = DEVPROPKEY { fmtid: GUID::from_u128(0x2bd67d8b_8beb_48d5_87e0_6cda3428040a), pid: 10 };

fn read_prop(di: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY, buf: &mut [u8]) -> Option<DEVPROPTYPE> {
    let mut ty = DEVPROPTYPE(0);
    unsafe { SetupDiGetDevicePropertyW(di, dd, key, &mut ty, Some(buf), None, 0) }.ok()?;
    Some(ty)
}

fn prop_string(di: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> String {
    let mut buf = [0u16; 256];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr().cast::<u8>(), buf.len() * 2) };
    match read_prop(di, dd, key, bytes) {
        Some(t) if t == DEVPROP_TYPE_STRING || t == DEVPROP_TYPE_STRING_LIST => {}
        _ => return String::new(),
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn prop_bool(di: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<bool> {
    let mut b = [0u8; 1];
    (read_prop(di, dd, key, &mut b)? == DEVPROP_TYPE_BOOLEAN).then_some(b[0] != 0)
}

fn prop_u32(di: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<u32> {
    let mut b = [0u8; 4];
    (read_prop(di, dd, key, &mut b)? == DEVPROP_TYPE_UINT32).then(|| u32::from_le_bytes(b))
}

fn prop_hex_guid(di: HDEVINFO, dd: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> Option<String> {
    let mut b = [0u8; 16];
    if read_prop(di, dd, key, &mut b)? != DEVPROP_TYPE_GUID {
        return None;
    }
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

fn kind_from_cod(cod: u32) -> DeviceKind {
    let major = (cod >> 8) & 0x1F;
    let minor = (cod >> 2) & 0x3F;
    match major {
        0x02 => DeviceKind::Phone,
        0x04 => DeviceKind::Headset,
        0x05 => match minor & 0x0F {
            0x01 | 0x02 => DeviceKind::Gamepad,
            _ => match minor >> 4 {
                1 => DeviceKind::Keyboard,
                2 => DeviceKind::Mouse,
                _ => DeviceKind::Other,
            },
        },
        _ => DeviceKind::Other,
    }
}

fn strip_service_suffix(mut name: String) -> String {
    const SUFFIXES: [&str; 5] = [" hands-free ag", " hands-free", " avrcp transport", " stereo", " audio gateway"];
    loop {
        let lower = name.to_ascii_lowercase();
        let Some(suf) = SUFFIXES.iter().find(|s| lower.ends_with(**s)) else { break };
        if name.len() <= suf.len() {
            break;
        }
        name.truncate(name.len() - suf.len());
    }
    name.trim().to_string()
}

#[derive(Default)]
struct BtMain {
    name: String,
    connected: bool,
    cod: Option<u32>,
}

struct BtBattery {
    name: String,
    connected: bool,
    pct: u8,
}

fn poll_bluetooth(out: &mut Vec<DeviceBattery>) {
    let Ok(di) = (unsafe { SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_ALLCLASSES | DIGCF_PRESENT) }) else { return };
    let mut mains: HashMap<String, BtMain> = HashMap::new();
    let mut batteries: HashMap<String, BtBattery> = HashMap::new();
    let mut i = 0u32;
    loop {
        let mut dd = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        if unsafe { SetupDiEnumDeviceInfo(di, i, &mut dd) }.is_err() {
            break;
        }
        i += 1;
        let mut buf = [0u16; 512];
        if unsafe { SetupDiGetDeviceInstanceIdW(di, &dd, Some(&mut buf), None) }.is_err() {
            continue;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let inst = String::from_utf16_lossy(&buf[..end]);
        let upper = inst.to_ascii_uppercase();
        if !(upper.starts_with("BTHENUM\\") || upper.starts_with("BTHLE\\") || upper.starts_with("BTHLEDEVICE\\")) {
            continue;
        }
        let cid = prop_hex_guid(di, &dd, &DEVPKEY_Device_ContainerId).unwrap_or_else(|| inst.clone());
        let name = {
            let n = prop_string(di, &dd, &DEVPKEY_Device_FriendlyName);
            if n.is_empty() { prop_string(di, &dd, &DEVPKEY_Device_DeviceDesc) } else { n }
        };
        let is_main = upper.starts_with("BTHENUM\\DEV_") || upper.starts_with("BTHLE\\DEV_");
        if is_main {
            let entry = mains.entry(cid.clone()).or_default();
            if !name.is_empty() {
                entry.name = name.clone();
            }
            entry.connected |= prop_bool(di, &dd, &KEY_IS_CONNECTED).unwrap_or(false);
            if let Some(cod) = prop_u32(di, &dd, &KEY_CLASS_OF_DEVICE) {
                entry.cod = Some(cod);
            }
        }
        let mut b = [0u8; 1];
        if read_prop(di, &dd, &KEY_BT_BATTERY, &mut b) != Some(DEVPROP_TYPE_BYTE) || b[0] > 100 {
            continue;
        }
        let mut status = CM_DEVNODE_STATUS_FLAGS(0);
        let mut problem = CM_PROB(0);
        if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dd.DevInst, 0) } == CR_SUCCESS && (status.0 & DN_HAS_PROBLEM.0) != 0 {
            continue;
        }
        let connected = prop_bool(di, &dd, &KEY_IS_CONNECTED).unwrap_or(true);
        if let Some(prev) = batteries.get(&cid)
            && prev.connected
            && !connected
        {
            continue;
        }
        batteries.insert(cid, BtBattery { name: name.clone(), connected, pct: b[0] });
    }
    unsafe {
        let _ = SetupDiDestroyDeviceInfoList(di);
    }
    for (cid, b) in batteries {
        let main = mains.get(&cid);
        let online = main.map_or(b.connected, |m| m.connected);
        if !online {
            continue;
        }
        let name = main.map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or(b.name);
        let name = strip_service_suffix(name);
        let name = if name.is_empty() { "Bluetooth device".to_string() } else { name };
        let Some(pct) = generic_level(b.pct) else { continue };
        let kind = main.and_then(|m| m.cod).map(kind_from_cod).filter(|k| *k != DeviceKind::Other).unwrap_or_else(|| guess_kind(&name));
        add_device(out, DeviceBattery { key: format!("bt:{cid}"), name, kind, via: Via::Bluetooth, percent: Some(pct), charging: false, level: None });
    }
}

/// Windows reports 0 for a battery field a Bluetooth device never filled in.
fn generic_level(pct: u8) -> Option<u8> {
    (pct > 0 && pct <= 100).then_some(pct)
}

// ---------------------------------------------------------------------------
// Xbox controllers (XInput, coarse battery levels)
// ---------------------------------------------------------------------------

#[repr(C)]
struct XInputState {
    packet: u32,
    gamepad: [u8; 16],
}

#[repr(C)]
struct XInputBattery {
    battery_type: u8,
    battery_level: u8,
}

type XInputGetStateFn = unsafe extern "system" fn(u32, *mut XInputState) -> u32;
type XInputGetBatteryFn = unsafe extern "system" fn(u32, u8, *mut XInputBattery) -> u32;

fn poll_xinput(out: &mut Vec<DeviceBattery>) {
    let lib = ["xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll"]
        .into_iter()
        .find_map(|name| unsafe { LoadLibraryW(&HSTRING::from(name)) }.ok());
    let Some(lib) = lib else { return };
    let state_fn = unsafe { GetProcAddress(lib, PCSTR(b"XInputGetState\0".as_ptr())) };
    let battery_fn = unsafe { GetProcAddress(lib, PCSTR(b"XInputGetBatteryInformation\0".as_ptr())) };
    let (Some(state_fn), Some(battery_fn)) = (state_fn, battery_fn) else { return };
    let get_state: XInputGetStateFn = unsafe { std::mem::transmute(state_fn) };
    let get_battery: XInputGetBatteryFn = unsafe { std::mem::transmute(battery_fn) };
    for user in 0..4u32 {
        let mut state = XInputState { packet: 0, gamepad: [0; 16] };
        if unsafe { get_state(user, &mut state) } != 0 {
            continue;
        }
        let mut battery = XInputBattery { battery_type: 0, battery_level: 0 };
        if unsafe { get_battery(user, 0, &mut battery) } != 0 {
            continue;
        }
        // 0 disconnected, 1 wired, 2 alkaline, 3 NiMH, 255 unknown.
        if battery.battery_type == 0 || battery.battery_type == 1 {
            continue;
        }
        let (pct, level) = match battery.battery_level {
            0 => (5u8, "Empty"),
            1 => (25, "Low"),
            2 => (60, "Medium"),
            _ => (100, "Full"),
        };
        add_device(
            out,
            DeviceBattery {
                key: format!("xinput:{user}"),
                name: format!("Xbox controller {}", user + 1),
                kind: DeviceKind::Gamepad,
                via: Via::Xbox,
                percent: Some(pct),
                charging: false,
                level: Some(level),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_come_from_the_bluetooth_class_of_device() {
        assert_eq!(kind_from_cod(0x0200), DeviceKind::Phone);
        assert_eq!(kind_from_cod(0x0400), DeviceKind::Headset);
        assert_eq!(kind_from_cod(0x0540), DeviceKind::Keyboard);
        assert_eq!(kind_from_cod(0x0580), DeviceKind::Mouse);
        assert_eq!(kind_from_cod(0x0504), DeviceKind::Gamepad);
        assert_eq!(kind_from_cod(0), DeviceKind::Other);
    }

    #[test]
    fn service_suffixes_are_stripped_from_bluetooth_names() {
        assert_eq!(strip_service_suffix("WH-1000XM5 Hands-Free AG".into()), "WH-1000XM5");
        assert_eq!(strip_service_suffix("Buds Stereo".into()), "Buds");
        assert_eq!(strip_service_suffix("Speaker".into()), "Speaker");
    }

    #[test]
    fn names_guess_a_kind() {
        assert_eq!(guess_kind("Logitech G502 X PLUS"), DeviceKind::Mouse);
        assert_eq!(guess_kind("SteelSeries Arctis Nova Pro Wireless"), DeviceKind::Headset);
        assert_eq!(guess_kind("USB Keyboard"), DeviceKind::Keyboard);
        assert_eq!(guess_kind("Xbox Wireless Controller"), DeviceKind::Gamepad);
    }

    #[test]
    fn voltage_tables_are_piecewise_linear_and_clamped() {
        assert_eq!(li_ion_percent(5000), 100);
        assert_eq!(li_ion_percent(3000), 0);
        assert_eq!(li_ion_percent(4186), 100);
        assert_eq!(li_ion_percent(3500), 0);
        assert!(li_ion_percent(4000) > 70 && li_ion_percent(4000) < 85);
        assert_eq!(map_to_100(4, 0, 8), 50);
        assert_eq!(map_to_100(0, 0x64, 0x9A), 0);
        assert_eq!(map_to_100(200, 0, 8), 100);
    }

    #[test]
    #[ignore = "reads this PC's connected devices"]
    fn live_devices() {
        let list = poll();
        for d in &list {
            println!("{} | {:?} | {:?} | {:?} | charging={} | level={:?}", d.name, d.kind, d.via, d.percent, d.charging, d.level);
        }
        println!("{} device(s)", list.len());
    }

    #[test]
    fn hids_physical_key_groups_short_and_long_collections_of_one_interface() {
        let a = HidColl {
            path: r"\\?\hid#vid_046d&pid_c547&mi_02&col01#8&28794036&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}".into(),
            vid: 0x046D, pid: 0xC547, iface: Some(2), product: String::new(), page: 0xFF00, usage: 1, in_len: 7, out_len: 7, feat_len: 0,
        };
        let other = |path: String| HidColl {
            path,
            vid: a.vid,
            pid: a.pid,
            iface: a.iface,
            product: String::new(),
            page: a.page,
            usage: a.usage,
            in_len: a.in_len,
            out_len: a.out_len,
            feat_len: a.feat_len,
        };
        let b = other(a.path.replace("col01", "col02").replace("&0000#", "&0001#"));
        let c = other(a.path.replace("pid_c547", "pid_c095"));
        assert_eq!(a.physical_key(), b.physical_key());
        assert_ne!(a.physical_key(), c.physical_key());
    }
}
