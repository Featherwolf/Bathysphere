// SPDX-License-Identifier: GPL-2.0-or-later
//! `sysinfo` against fixture trees shaped like real devices.

use std::fs;
use std::path::Path;

use bathys_system::sysinfo::{BatteryInfo, Distro, SysInfo};

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

/// A Steam Deck OLED on SteamOS 3.9 with an AC adapter and a Bluetooth controller.
fn steam_deck(root: &Path) {
    write(
        root,
        "etc/os-release",
        "NAME=\"SteamOS\"\nPRETTY_NAME=\"SteamOS\"\nVERSION_CODENAME=holo\nID=steamos\nID_LIKE=arch\n\
         VARIANT_ID=steamdeck\nVERSION_ID=3.9.2\nBUILD_ID=20261021.1\n",
    );
    write(root, "sys/class/dmi/id/sys_vendor", "Valve\n");
    write(root, "sys/class/dmi/id/product_name", "Galileo\n");
    write(root, "sys/class/dmi/id/board_vendor", "Valve\n");
    write(
        root,
        "proc/sys/kernel/osrelease",
        "7.2.0-valve3-1-neptune-72\n",
    );
    // A HID controller battery sorts before BAT1 and must be skipped (scope=Device).
    write(
        root,
        "sys/class/power_supply/AAA-controller/type",
        "Battery\n",
    );
    write(
        root,
        "sys/class/power_supply/AAA-controller/scope",
        "Device\n",
    );
    write(
        root,
        "sys/class/power_supply/AAA-controller/capacity",
        "12\n",
    );
    write(root, "sys/class/power_supply/ACAD/type", "Mains\n");
    write(root, "sys/class/power_supply/ACAD/online", "1\n");
    write(root, "sys/class/power_supply/BAT1/type", "Battery\n");
    write(root, "sys/class/power_supply/BAT1/present", "1\n");
    write(root, "sys/class/power_supply/BAT1/capacity", "87\n");
    write(root, "sys/class/power_supply/BAT1/status", "Charging\n");
}

#[test]
fn steam_deck_on_steamos() {
    let dir = tempfile::tempdir().unwrap();
    steam_deck(dir.path());
    let info = SysInfo::with_root(dir.path()).system_info();
    assert_eq!(info.vendor, "Valve");
    assert_eq!(info.product, "Galileo");
    assert_eq!(info.os.id, "steamos");
    assert_eq!(info.os.name, "SteamOS");
    assert_eq!(info.os.version, "3.9.2");
    assert_eq!(info.kernel, "7.2.0-valve3-1-neptune-72");
    assert_eq!(
        info.battery,
        Some(BatteryInfo {
            percent: 87,
            charging: true,
            ac: true
        })
    );
    assert!(info.steamos);

    // Exact SPEC §5.3 JSON shape.
    let v = serde_json::to_value(&info).unwrap();
    assert_eq!(
        v,
        serde_json::json!({
            "vendor": "Valve",
            "product": "Galileo",
            "os": {"id": "steamos", "name": "SteamOS", "version": "3.9.2"},
            "kernel": "7.2.0-valve3-1-neptune-72",
            "battery": {"percent": 87, "charging": true, "ac": true},
            "steamos": true
        })
    );
    assert_eq!(
        SysInfo::with_root(dir.path()).distro(),
        Distro::SteamOs {
            variant: Some("steamdeck".into())
        }
    );
}

/// Bazzite deck image on a ROG Ally: os-release in /usr/lib only (as Bazzite writes it),
/// charge limit reached ("Not charging"), energy_* instead of capacity.
#[test]
fn rog_ally_on_bazzite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "usr/lib/os-release",
        "NAME=\"Bazzite\"\nVERSION=\"43.20261120 (Kinoite)\"\nID=bazzite\nID_LIKE=\"fedora\"\nVERSION_ID=43\n\
         VARIANT_ID=bazzite-deck\nPRETTY_NAME=\"Bazzite\"\n",
    );
    write(
        root,
        "sys/class/dmi/id/sys_vendor",
        "ASUSTeK COMPUTER INC.\n",
    );
    write(
        root,
        "sys/class/dmi/id/product_name",
        "ROG Ally RC71L_RC71L\n",
    );
    write(
        root,
        "proc/sys/kernel/osrelease",
        "6.17.7-ogc1.1.fc43.x86_64\n",
    );
    write(root, "sys/class/power_supply/BAT0/type", "Battery\n");
    write(root, "sys/class/power_supply/BAT0/status", "Not charging\n");
    write(root, "sys/class/power_supply/BAT0/energy_now", "32000000\n");
    write(
        root,
        "sys/class/power_supply/BAT0/energy_full",
        "40000000\n",
    );
    let sys = SysInfo::with_root(root);
    let info = sys.system_info();
    assert_eq!(info.os.id, "bazzite");
    assert_eq!(info.os.version, "43");
    assert!(!info.steamos, "Bazzite is not SteamOS");
    assert_eq!(
        info.battery,
        Some(BatteryInfo {
            percent: 80,
            charging: false,
            ac: true
        }),
        "no adapter entry: a battery held at its limit is on AC"
    );
    assert_eq!(
        sys.distro(),
        Distro::Bazzite {
            variant: Some("bazzite-deck".into()),
            gaming_image: true
        }
    );
}

/// A desktop: no battery, DMI from board_* only, nothing else readable.
#[test]
fn desktop_without_battery() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "etc/os-release",
        "ID=arch\nNAME=\"Arch Linux\"\nBUILD_ID=rolling\n",
    );
    write(
        root,
        "sys/class/dmi/id/board_vendor",
        "Micro-Star International Co., Ltd.\n",
    );
    write(root, "sys/class/dmi/id/board_name", "MAG B650\n");
    write(
        root,
        "sys/class/power_supply/hidpp_battery_0/type",
        "Battery\n",
    );
    write(
        root,
        "sys/class/power_supply/hidpp_battery_0/scope",
        "Device\n",
    );
    write(
        root,
        "sys/class/power_supply/hidpp_battery_0/capacity",
        "50\n",
    );
    let info = SysInfo::with_root(root).system_info();
    assert_eq!(info.vendor, "Micro-Star International Co., Ltd.");
    assert_eq!(info.product, "MAG B650");
    assert_eq!(info.os.version, "rolling");
    assert_eq!(info.kernel, "");
    assert_eq!(info.battery, None);
    assert_eq!(
        serde_json::to_value(&info).unwrap()["battery"],
        serde_json::Value::Null
    );
}

#[test]
fn empty_root_is_all_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let info = SysInfo::with_root(dir.path()).system_info();
    assert_eq!(info.vendor, "");
    assert_eq!(info.os.id, "");
    assert_eq!(info.battery, None);
    assert!(!info.steamos);
}

#[tokio::test]
async fn async_wrapper() {
    let dir = tempfile::tempdir().unwrap();
    steam_deck(dir.path());
    let info = SysInfo::with_root(dir.path())
        .system_info_async()
        .await
        .unwrap();
    assert_eq!(info.product, "Galileo");
}

#[test]
fn real_system_does_not_panic() {
    // Whatever this machine is, reading it must not panic.
    let _ = SysInfo::new().system_info();
}

/// Hostile or broken trees: a FIFO, `/dev/zero`, a huge file, non-UTF-8 bytes, a symlink
/// loop and odd battery numbers must neither hang, exhaust memory nor panic.
#[test]
fn hostile_trees_are_handled() {
    use std::os::unix::fs::symlink;
    use std::process::Command;
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    steam_deck(root);

    // etc/os-release is a FIFO nobody writes to: skipped (falls back to usr/lib/os-release)
    // without blocking. Non-UTF-8 bytes there are replaced, not fatal.
    fs::remove_file(root.join("etc/os-release")).unwrap();
    let have_fifo = Command::new("mkfifo")
        .arg(root.join("etc/os-release"))
        .status()
        .is_ok_and(|s| s.success());
    if !have_fifo {
        symlink("/dev/zero", root.join("etc/os-release")).unwrap();
    }
    fs::create_dir_all(root.join("usr/lib")).unwrap();
    fs::write(
        root.join("usr/lib/os-release"),
        b"ID=bazzite\nNAME=\"Bazzite Caf\xe9\"\nVERSION_ID=43\n",
    )
    .unwrap();
    // DMI vendor is /dev/zero, product is 1 MiB: both unreadable -> fall back to board_*.
    fs::remove_file(root.join("sys/class/dmi/id/sys_vendor")).unwrap();
    symlink("/dev/zero", root.join("sys/class/dmi/id/sys_vendor")).unwrap();
    fs::write(
        root.join("sys/class/dmi/id/product_name"),
        vec![b'x'; 1024 * 1024],
    )
    .unwrap();
    // Kernel release is a symlink loop.
    fs::remove_file(root.join("proc/sys/kernel/osrelease")).unwrap();
    symlink("osrelease", root.join("proc/sys/kernel/osrelease")).unwrap();
    // A battery reporting nonsense capacity is clamped.
    write(root, "sys/class/power_supply/BAT1/capacity", "250\n");

    let start = Instant::now();
    let info = SysInfo::with_root(root).system_info();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(info.os.id, "bazzite");
    assert_eq!(info.os.name, "Bazzite Caf\u{fffd}");
    assert!(!info.steamos);
    assert_eq!(info.vendor, "Valve", "board_vendor fallback");
    assert_eq!(info.product, "", "oversized product_name is unreadable");
    assert_eq!(info.kernel, "");
    assert_eq!(
        info.battery,
        Some(BatteryInfo {
            percent: 100,
            charging: true,
            ac: true
        })
    );

    // A battery directory whose name is not UTF-8 is still read.
    use std::os::unix::ffi::OsStrExt;
    let dir2 = tempfile::tempdir().unwrap();
    let bat = dir2
        .path()
        .join("sys/class/power_supply")
        .join(std::ffi::OsStr::from_bytes(b"BAT\xff"));
    fs::create_dir_all(&bat).unwrap();
    fs::write(bat.join("type"), "Battery\n").unwrap();
    fs::write(bat.join("capacity"), "42\n").unwrap();
    fs::write(bat.join("status"), "Discharging\n").unwrap();
    assert_eq!(
        SysInfo::with_root(dir2.path()).battery(),
        Some(BatteryInfo {
            percent: 42,
            charging: false,
            ac: false
        })
    );
}

/// `ac`: an adapter entry decides (a peripheral's charger does not count); without one, the
/// battery's status does.
#[test]
fn ac_follows_the_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    steam_deck(root);
    let battery = || SysInfo::with_root(root).battery().unwrap();
    assert!(battery().ac);
    // Unplugged at a charge limit: `Not charging`, but the adapter says offline.
    write(root, "sys/class/power_supply/ACAD/online", "0\n");
    write(root, "sys/class/power_supply/BAT1/status", "Not charging\n");
    assert_eq!(
        battery(),
        BatteryInfo {
            percent: 87,
            charging: false,
            ac: false
        }
    );
    // A controller's USB charge port (scope=Device) is not external power for the device.
    write(root, "sys/class/power_supply/pad-usb/type", "USB\n");
    write(root, "sys/class/power_supply/pad-usb/scope", "Device\n");
    write(root, "sys/class/power_supply/pad-usb/online", "1\n");
    assert!(!battery().ac);
    // A USB-C supply online is.
    write(root, "sys/class/power_supply/ucsi-source/type", "USB\n");
    write(root, "sys/class/power_supply/ucsi-source/online", "1\n");
    assert!(battery().ac);

    // No adapter entry: the battery's status decides.
    let bare = tempfile::tempdir().unwrap();
    write(bare.path(), "sys/class/power_supply/BAT0/type", "Battery\n");
    write(bare.path(), "sys/class/power_supply/BAT0/capacity", "50\n");
    write(
        bare.path(),
        "sys/class/power_supply/BAT0/status",
        "Discharging\n",
    );
    assert!(!SysInfo::with_root(bare.path()).battery().unwrap().ac);
    write(bare.path(), "sys/class/power_supply/BAT0/status", "Full\n");
    assert!(SysInfo::with_root(bare.path()).battery().unwrap().ac);
}
