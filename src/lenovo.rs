//! Lenovo energy driver (`\\.\EnergyDrv`, installed with Lenovo Vantage / Legion drivers): the same
//! calls Vantage makes for conservation mode and rapid charge, plus battery temperature and dates.
//! Codes and bit layout as used by Lenovo Legion Toolkit; verified on a Legion 5 15ARH7.
//! Opening the driver needs no admin rights.

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;

const IOCTL_CHARGE_MODE: u32 = 0x8310_20F8;
const IOCTL_BATTERY_INFO: u32 = 0x8310_2138;

/// Input values for IOCTL_CHARGE_MODE.
const READ: u32 = 0xFF;
const CONSERVATION_ON: u32 = 0x3;
const CONSERVATION_OFF: u32 = 0x5;
const RAPID_ON: u32 = 0x7;
const RAPID_OFF: u32 = 0x8;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ChargeMode {
    Normal,
    Conservation,
    Rapid,
}

pub const MODES: [ChargeMode; 3] = [ChargeMode::Normal, ChargeMode::Conservation, ChargeMode::Rapid];

/// (year, month, day)
pub type Date = (u16, u8, u8);

#[derive(Default, Clone, Copy)]
pub struct Extras {
    pub temp_c: Option<f32>,
    pub manufactured: Option<Date>,
    pub first_use: Option<Date>,
}

pub struct Energy(HANDLE);

impl Drop for Energy {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Energy {
    /// None if the driver isn't installed or doesn't answer the charge-mode call (not a Lenovo, or
    /// a model this layout doesn't fit).
    pub fn open() -> Option<Self> {
        let h = unsafe {
            CreateFileW(
                w!("\\\\.\\EnergyDrv"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .ok()?;
        let e = Energy(h);
        e.mode()?;
        Some(e)
    }

    fn call(&self, code: u32, input: u32, out: &mut [u8]) -> Option<usize> {
        let mut n = 0u32;
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                Some(&input as *const u32 as _),
                4,
                Some(out.as_mut_ptr() as _),
                out.len() as u32,
                Some(&mut n),
                None,
            )
        }
        .ok()?;
        Some(n as usize)
    }

    pub fn mode(&self) -> Option<ChargeMode> {
        let mut b = [0u8; 4];
        if self.call(IOCTL_CHARGE_MODE, READ, &mut b)? < 4 {
            return None;
        }
        // The bits are numbered on the byte-swapped value
        let v = u32::from_be_bytes(b);
        let bit = |n: u32| (v >> n) & 1 == 1;
        if bit(17) {
            Some(if bit(26) { ChargeMode::Rapid } else { ChargeMode::Normal })
        } else if bit(29) {
            Some(ChargeMode::Conservation)
        } else {
            None
        }
    }

    /// Conservation and rapid charge exclude each other: turn the other one off first.
    pub fn set_mode(&self, m: ChargeMode) -> bool {
        let cur = self.mode();
        let codes: &[u32] = match m {
            ChargeMode::Conservation if cur == Some(ChargeMode::Rapid) => &[RAPID_OFF, CONSERVATION_ON],
            ChargeMode::Conservation => &[CONSERVATION_ON],
            ChargeMode::Normal if cur == Some(ChargeMode::Conservation) => &[CONSERVATION_OFF],
            ChargeMode::Normal => &[RAPID_OFF],
            ChargeMode::Rapid if cur == Some(ChargeMode::Conservation) => &[CONSERVATION_OFF, RAPID_ON],
            ChargeMode::Rapid => &[RAPID_ON],
        };
        codes.iter().all(|&c| self.call(IOCTL_CHARGE_MODE, c, &mut [0u8; 4]).is_some())
    }

    /// Temperature at offset 14 (tenths of a kelvin), manufacture and first-use dates at 16 and 18
    /// (FAT date format).
    pub fn extras(&self) -> Extras {
        let mut b = [0u8; 256];
        match self.call(IOCTL_BATTERY_INFO, 1, &mut b) {
            Some(n) if n >= 20 => {
                let at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
                let t = (at(14) as f32 - 2731.6) / 10.0;
                Extras {
                    temp_c: (-20.0..100.0).contains(&t).then_some(t),
                    manufactured: date(at(16)),
                    first_use: date(at(18)),
                }
            }
            _ => Extras::default(),
        }
    }
}

fn date(d: u16) -> Option<Date> {
    let (y, m, day) = ((d >> 9) + 1980, ((d >> 5) & 15) as u8, (d & 31) as u8);
    (y >= 2000 && (1..=12).contains(&m) && day >= 1).then_some((y, m, day))
}
