//! Battery readings. The Windows battery driver (IOCTL_BATTERY_*) gives charge, capacities, rate,
//! voltage and cycle count; GetSystemPowerStatus gives the percentage and Windows' own time
//! estimate, the same numbers the Windows battery icon shows; Lenovo's energy driver adds the
//! charging mode, temperature and dates (lenovo.rs).

use std::collections::VecDeque;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::IO::DeviceIoControl;

use crate::lenovo::{ChargeMode, Energy, Extras};

pub type Ring = VecDeque<f32>;
/// Power graph: one sample a second for two minutes.
pub const POWER_LEN: usize = 120;
/// Level graph: one sample a minute for two hours.
pub const LEVEL_LEN: usize = 120;

fn push(r: &mut Ring, cap: usize, v: f32) {
    if r.len() == cap {
        r.pop_front();
    }
    r.push_back(v);
}

const GUID_DEVCLASS_BATTERY: GUID = GUID::from_u128(0x72631e54_78a4_11d0_bcf7_00aa00b7b32a);
const IOCTL_BATTERY_QUERY_TAG: u32 = 0x294040;
const IOCTL_BATTERY_QUERY_INFORMATION: u32 = 0x294044;
const IOCTL_BATTERY_QUERY_STATUS: u32 = 0x29404C;
const LEVEL_INFORMATION: i32 = 0;
const LEVEL_DEVICE_NAME: i32 = 4;
const LEVEL_MANUFACTURE_NAME: i32 = 6;
const POWER_ON_LINE: u32 = 1;
const DISCHARGING: u32 = 2;
const CHARGING: u32 = 4;
const UNKNOWN: u32 = u32::MAX;

#[repr(C)]
struct QueryInformation {
    tag: u32,
    level: i32,
    at_rate: i32,
}

#[repr(C)]
#[derive(Default)]
struct BatteryInformation {
    capabilities: u32,
    technology: u8,
    reserved: [u8; 3],
    chemistry: [u8; 4],
    designed: u32,
    full: u32,
    alert1: u32,
    alert2: u32,
    critical_bias: u32,
    cycles: u32,
}

#[repr(C)]
struct WaitStatus {
    tag: u32,
    timeout: u32,
    power_state: u32,
    low: u32,
    high: u32,
}

#[repr(C)]
#[derive(Default)]
struct BatteryStatus {
    power_state: u32,
    capacity: u32,
    voltage: u32,
    rate: i32,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub present: bool,
    pub percent: f32,
    pub ac: bool,
    pub charging: bool,
    pub remaining_mwh: Option<u32>,
    pub full_mwh: Option<u32>,
    pub design_mwh: Option<u32>,
    pub cycles: Option<u32>,
    pub voltage_mv: Option<u32>,
    /// Positive while charging, negative while discharging.
    pub rate_mw: Option<i32>,
    pub secs_left: Option<u32>,
    pub secs_to_full: Option<u32>,
    pub chemistry: String,
    pub name: String,
    pub maker: String,
    pub mode: Option<ChargeMode>,
    pub extras: Extras,
}

impl Snapshot {
    pub fn health(&self) -> Option<f32> {
        Some(self.full_mwh? as f32 / self.design_mwh? as f32 * 100.0)
    }
}

pub struct Monitor {
    battery: Option<Battery>,
    tag: u32,
    energy: Option<Energy>,
    pub snap: Snapshot,
    pub power_hist: Ring,
    pub level_hist: Ring,
    ticks: u64,
}

impl Monitor {
    pub fn new() -> Self {
        Self {
            battery: None,
            tag: 0,
            energy: Energy::open(),
            snap: Snapshot::default(),
            power_hist: Ring::new(),
            level_hist: Ring::new(),
            ticks: 0,
        }
    }

    /// Whether Lenovo's charging modes are available.
    pub fn lenovo(&self) -> bool {
        self.energy.is_some()
    }

    pub fn set_mode(&mut self, m: ChargeMode) -> bool {
        let Some(e) = &self.energy else { return false };
        let sent = e.set_mode(m);
        self.snap.mode = e.mode();
        sent && self.snap.mode == Some(m)
    }

    /// Called every second.
    pub fn tick(&mut self) {
        let t = self.ticks;
        self.ticks += 1;

        if self.battery.is_none() && t.is_multiple_of(10) {
            self.battery = Battery::open();
            self.tag = 0;
        }
        let tag = self.battery.as_ref().and_then(Battery::tag);
        if tag.is_none() {
            // Battery removed, or the handle went stale: reopen in a while
            self.battery = None;
        }

        let s = &mut self.snap;
        let mut ps = SYSTEM_POWER_STATUS::default();
        let have_ps = unsafe { GetSystemPowerStatus(&mut ps) }.is_ok();
        s.present = tag.is_some() || (have_ps && ps.BatteryFlag & 128 == 0 && ps.BatteryFlag != 255);
        s.ac = have_ps && ps.ACLineStatus == 1;

        if let (Some(b), Some(tag)) = (&self.battery, tag) {
            // Capacities and cycles change slowly: read them once a minute, or when the battery changed
            if tag != self.tag || t.is_multiple_of(60) {
                if let Some(i) = b.info(tag) {
                    s.design_mwh = known(i.designed);
                    s.full_mwh = known(i.full);
                    s.cycles = (i.cycles != UNKNOWN).then_some(i.cycles);
                    s.chemistry = chemistry(&i.chemistry);
                }
                if tag != self.tag {
                    s.name = b.string(tag, LEVEL_DEVICE_NAME);
                    s.maker = b.string(tag, LEVEL_MANUFACTURE_NAME);
                }
                self.tag = tag;
            }
            if let Some(st) = b.status(tag) {
                s.remaining_mwh = (st.capacity != UNKNOWN).then_some(st.capacity);
                s.voltage_mv = known(st.voltage);
                s.charging = st.power_state & CHARGING != 0;
                s.ac |= st.power_state & POWER_ON_LINE != 0;
                s.rate_mw = (st.rate != i32::MIN).then(|| {
                    let r = st.rate.unsigned_abs() as i32;
                    if st.power_state & DISCHARGING != 0 {
                        -r
                    } else if s.charging {
                        r
                    } else {
                        0
                    }
                });
            }
        } else {
            s.charging = have_ps && ps.BatteryFlag & 8 != 0 && ps.BatteryFlag != 255;
        }

        s.percent = if have_ps && ps.BatteryLifePercent <= 100 {
            ps.BatteryLifePercent as f32
        } else if let (Some(r), Some(f)) = (s.remaining_mwh, s.full_mwh) {
            (r as f32 / f as f32 * 100.0).min(100.0)
        } else {
            0.0
        };

        if let Some(e) = &self.energy {
            if t.is_multiple_of(5) {
                s.mode = e.mode();
                s.extras = e.extras();
            }
        }

        let rate = s.rate_mw.unwrap_or(0);
        s.secs_left = None;
        s.secs_to_full = None;
        if !s.ac {
            s.secs_left = if have_ps && ps.BatteryLifeTime != u32::MAX {
                Some(ps.BatteryLifeTime)
            } else if let (Some(r), true) = (s.remaining_mwh, rate < 0) {
                Some((r as f64 * 3600.0 / -(rate as f64)) as u32)
            } else {
                None
            };
        } else if s.charging && rate > 0 {
            if let (Some(r), Some(f)) = (s.remaining_mwh, s.full_mwh) {
                // Conservation mode stops at 80%
                let target = if s.mode == Some(ChargeMode::Conservation) { f as f64 * 0.8 } else { f as f64 };
                if target > r as f64 {
                    s.secs_to_full = Some(((target - r as f64) * 3600.0 / rate as f64) as u32);
                }
            }
        }

        push(&mut self.power_hist, POWER_LEN, rate.unsigned_abs() as f32 / 1000.0);
        if t.is_multiple_of(60) {
            push(&mut self.level_hist, LEVEL_LEN, s.percent);
        }
    }
}

fn known(v: u32) -> Option<u32> {
    (v != 0 && v != UNKNOWN).then_some(v)
}

fn chemistry(c: &[u8; 4]) -> String {
    let raw: String = c.iter().take_while(|&&b| b != 0).map(|&b| b as char).collect();
    match raw.to_ascii_uppercase().as_str() {
        "LION" | "LI-I" | "LI I" => "Li-ion".into(),
        "LIP" | "LIPO" | "LI-P" => "Li-polymer".into(),
        "NIMH" => "NiMH".into(),
        _ => raw.trim().to_string(),
    }
}

/// The first battery device, opened for IOCTL_BATTERY_* calls.
struct Battery(HANDLE);

impl Drop for Battery {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Battery {
    fn open() -> Option<Self> {
        unsafe {
            let set = SetupDiGetClassDevsW(
                Some(&GUID_DEVCLASS_BATTERY),
                PCWSTR::null(),
                None,
                DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
            )
            .ok()?;
            let mut result = None;
            let mut ifd = SP_DEVICE_INTERFACE_DATA { cbSize: size_of::<SP_DEVICE_INTERFACE_DATA>() as u32, ..Default::default() };
            if SetupDiEnumDeviceInterfaces(set, None, &GUID_DEVCLASS_BATTERY, 0, &mut ifd).is_ok() {
                let mut need = 0u32;
                let _ = SetupDiGetDeviceInterfaceDetailW(set, &ifd, None, 0, Some(&mut need), None);
                // u64 storage keeps the detail struct aligned
                let mut buf = vec![0u64; (need as usize).div_ceil(8).max(1)];
                let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
                (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
                if SetupDiGetDeviceInterfaceDetailW(set, &ifd, Some(detail), need, None, None).is_ok() {
                    result = CreateFileW(
                        PCWSTR((*detail).DevicePath.as_ptr()),
                        (GENERIC_READ | GENERIC_WRITE).0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        None,
                        OPEN_EXISTING,
                        FILE_ATTRIBUTE_NORMAL,
                        None,
                    )
                    .ok()
                    .map(Battery);
                }
            }
            let _ = SetupDiDestroyDeviceInfoList(set);
            result
        }
    }

    fn ioctl<I, O>(&self, code: u32, input: &I, out: &mut O) -> Option<usize> {
        let mut n = 0u32;
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                Some(input as *const I as _),
                size_of::<I>() as u32,
                Some(out as *mut O as _),
                size_of::<O>() as u32,
                Some(&mut n),
                None,
            )
        }
        .ok()?;
        Some(n as usize)
    }

    /// 0 means no battery in the slot.
    fn tag(&self) -> Option<u32> {
        let mut tag = 0u32;
        self.ioctl(IOCTL_BATTERY_QUERY_TAG, &0u32, &mut tag)?;
        (tag != 0).then_some(tag)
    }

    fn info(&self, tag: u32) -> Option<BatteryInformation> {
        let q = QueryInformation { tag, level: LEVEL_INFORMATION, at_rate: 0 };
        let mut out = BatteryInformation::default();
        self.ioctl(IOCTL_BATTERY_QUERY_INFORMATION, &q, &mut out)?;
        Some(out)
    }

    fn string(&self, tag: u32, level: i32) -> String {
        let q = QueryInformation { tag, level, at_rate: 0 };
        let mut out = [0u16; 128];
        match self.ioctl(IOCTL_BATTERY_QUERY_INFORMATION, &q, &mut out) {
            Some(n) => {
                let s = &out[..(n / 2).min(out.len())];
                let len = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                String::from_utf16_lossy(&s[..len]).trim().to_string()
            }
            None => String::new(),
        }
    }

    fn status(&self, tag: u32) -> Option<BatteryStatus> {
        let q = WaitStatus { tag, timeout: 0, power_state: 0, low: 0, high: 0 };
        let mut out = BatteryStatus::default();
        self.ioctl(IOCTL_BATTERY_QUERY_STATUS, &q, &mut out)?;
        Some(out)
    }
}
