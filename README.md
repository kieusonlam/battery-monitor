# Battery Monitor

Battery percentage on the Windows 11 taskbar, with Lenovo's charging modes one click away.
Built on the same frame as [Taskbar Monitor](https://github.com/kieusonlam/taskbar-monitor): one
native Rust exe (~200 KB), Win32 + GDI, no installer. The only network use is the update check
against this repository's releases.

![bar](docs/bar.png)

**Download**: [battery-monitor.exe](https://github.com/kieusonlam/battery-monitor/releases/latest/download/battery-monitor.exe)
from the latest release, put it anywhere and run it. Right-click the bar → Start with Windows.

- **Bar**: battery icon, percentage, power (W), time remaining, temperature. Pick which ones from the
  right-click menu. Green = charging, blue = plugged in but not charging, yellow/red = low.
- **Click the bar** for details: charge, full-charge and design capacity, health (wear), cycle count,
  power graph (last 2 minutes), voltage, temperature, battery level (last 2 hours), chemistry,
  maker, model, manufacture and first-use dates.
- **Charging mode** (Lenovo): Normal, Conservation (stops at 80%), Rapid charge. Switch it in the
  detail panel or the right-click menu. It's the same setting as in Lenovo Vantage, so changing it in
  either place shows in both.
- Sits next to Taskbar Monitor's bar when both run. Hides for fullscreen apps. English / Tiếng Việt.
- **Updates itself** from GitHub Releases: it checks 15 seconds after start and then once a day; a
  blue dot on the bar means a new version is out, and the first item of the right-click menu installs
  it. `battery-monitor.exe --update` does the same without the UI (exit code 0 = up to date,
  10 = updated, 1 = error).

![popup](docs/popup-en.png)

## Where the numbers come from

| What | Source |
|---|---|
| Percentage, time left | `GetSystemPowerStatus` (same as the Windows battery icon) |
| Capacities, cycles, rate, voltage | Windows battery driver (`IOCTL_BATTERY_QUERY_*`) |
| Charging mode, temperature, dates | Lenovo energy driver `\\.\EnergyDrv` (installed with Vantage) |

The Lenovo part is verified on a Legion 5 15ARH7. On a laptop without that driver the app still works
as a plain battery monitor; the charging-mode controls are simply not shown. No admin rights needed.

## Build

```
cargo build --release      # target\release\battery-monitor.exe
```

If the project folder's path is very long, the linker fails with LNK1104; set `CARGO_TARGET_DIR` to a
short folder. Settings live in `HKCU\Software\BatteryMonitor` (`Items`, `Position`, `Language`).
