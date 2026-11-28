// SPDX-License-Identifier: GPL-2.0-or-later
//! In-memory [`HardwareControl`] for tests and machines without SteamOS Manager.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;

use super::{
    charge_level_to_send, check_charge_limit, check_choice, check_gpu, check_profile, check_tdp,
    fan_control_value, fan_state, tdp_state, Backend, ChargeLimitState, CpuBoostState, DeviceModel,
    FanState, GovernorState, GpuState, HardwareControl, HardwareProbe, HwInterface, ProfileState,
    RemoteInfo, TdpState, GPU_LEVEL_MANUAL, HW1_REMOTE_PREFIX, STEAM_DECK_DEVICE,
};
use crate::error::{Error, Result};

/// A write the fake accepted (rejected writes are not recorded). Values are what a real
/// client would send to steamos-manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    /// `TdpLimit` set to this many watts.
    SetTdp(u32),
    /// `GpuPerformanceLevel` set.
    SetGpuLevel(String),
    /// `ManualGpuClock` set (MHz).
    SetGpuClock(u32),
    /// `GpuPowerProfile` set.
    SetGpuPowerProfile(String),
    /// `PerformanceProfile` set.
    SetProfile(String),
    /// `CpuBoostState` set (0 or 1).
    SetCpuBoost(u32),
    /// `CpuScalingGovernor` set.
    SetGovernor(String),
    /// `FanControlState` set (0 BIOS, 1 OS).
    SetFanControl(u32),
    /// `MaxChargeLevel` set (`-1` only for "no limit" on a Steam Deck).
    SetChargeLimit(i32),
}

#[derive(Debug, Default)]
struct State {
    tdp: Option<TdpState>,
    gpu: Option<GpuState>,
    gpu_power_profile: Option<ProfileState>,
    profile: Option<ProfileState>,
    cpu_boost: Option<CpuBoostState>,
    governor: Option<GovernorState>,
    fan: Option<FanState>,
    charge: Option<ChargeLimitState>,
    device_model: Option<DeviceModel>,
    /// Relayed interfaces and the bus name serving each.
    relayed: BTreeMap<HwInterface, Option<String>>,
    /// Interfaces whose writes are accepted but never take (read-back fails).
    dropped: BTreeSet<HwInterface>,
    calls: Vec<FakeCall>,
}

/// In-memory hardware with the same validation and read-back rules as the real client.
///
/// Clones share state, so a test can keep a handle and inspect [`FakeHardware::calls`]
/// after handing a clone to hostd.
#[derive(Debug, Clone, Default)]
pub struct FakeHardware {
    state: Arc<Mutex<State>>,
}

impl FakeHardware {
    /// No interfaces at all (like a desktop without steamos-manager).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Values shaped like a Steam Deck on SteamOS: TDP 3–15 W, amdgpu levels with a
    /// 200–1600 MHz manual range, GPU power profiles, `CpuScaling1`, `FanControl1` (OS
    /// control), charge limit with the default suggested minimum of 10 % and no limit set,
    /// `DeviceModel` `steam_deck`. No `PerformanceProfile1` (the Deck has no ACPI platform
    /// profile) and no `CpuBoost1`.
    pub fn steam_deck() -> Self {
        Self::empty()
            .with_tdp(TdpState {
                watts: 15,
                min: 3,
                max: 15,
            })
            .with_gpu(GpuState {
                level: "auto".into(),
                levels: ["auto", "low", "high", "manual", "profile_peak"]
                    .map(String::from)
                    .to_vec(),
                clock_mhz: Some(1600),
                min: Some(200),
                max: Some(1600),
            })
            .with_gpu_power_profile(ProfileState {
                profile: "3d_full_screen".into(),
                available: [
                    "3d_full_screen",
                    "video",
                    "vr",
                    "compute",
                    "custom",
                    "capped",
                    "uncapped",
                ]
                .map(String::from)
                .to_vec(),
            })
            .with_governor(GovernorState {
                governor: "schedutil".into(),
                available: [
                    "conservative",
                    "ondemand",
                    "userspace",
                    "powersave",
                    "performance",
                    "schedutil",
                ]
                .map(String::from)
                .to_vec(),
            })
            .with_fan(fan_state(1).expect("FanControlState 1"))
            .with_charge_limit(ChargeLimitState {
                percent: 100,
                min: 10,
                max: 100,
            })
            .with_device_model(DeviceModel {
                device: STEAM_DECK_DEVICE.into(),
                variant: "Galileo".into(),
            })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Provide `TdpLimit1` with these values.
    pub fn with_tdp(self, tdp: TdpState) -> Self {
        self.lock().tdp = Some(tdp);
        self
    }

    /// Provide `GpuPerformanceLevel1` with these values.
    pub fn with_gpu(self, gpu: GpuState) -> Self {
        self.lock().gpu = Some(gpu);
        self
    }

    /// Provide `GpuPowerProfile1` with these values.
    pub fn with_gpu_power_profile(self, p: ProfileState) -> Self {
        self.lock().gpu_power_profile = Some(p);
        self
    }

    /// Provide `PerformanceProfile1` with these values.
    pub fn with_profile(self, profile: ProfileState) -> Self {
        self.lock().profile = Some(profile);
        self
    }

    /// Provide `CpuBoost1` with this state.
    pub fn with_cpu_boost(self, enabled: bool) -> Self {
        self.lock().cpu_boost = Some(CpuBoostState { enabled });
        self
    }

    /// Provide `CpuScaling1` with these values.
    pub fn with_governor(self, g: GovernorState) -> Self {
        self.lock().governor = Some(g);
        self
    }

    /// Provide `FanControl1` with this state.
    pub fn with_fan(self, f: FanState) -> Self {
        self.lock().fan = Some(f);
        self
    }

    /// Provide `BatteryChargeLimit1` with these values.
    pub fn with_charge_limit(self, charge: ChargeLimitState) -> Self {
        self.lock().charge = Some(charge);
        self
    }

    /// Answer `Manager2.DeviceModel` with this model.
    pub fn with_device_model(self, m: DeviceModel) -> Self {
        self.lock().device_model = Some(m);
        self
    }

    /// Report `iface` as relayed to `bus_name` (a `remotes.d` remote).
    pub fn relay(self, iface: HwInterface, bus_name: Option<&str>) -> Self {
        self.lock()
            .relayed
            .insert(iface, bus_name.map(str::to_string));
        self
    }

    /// Accept writes to `iface` without applying them, as a backend that another writer
    /// overrides or whose remote fails silently; setters then fail with `EBUSY`.
    pub fn drop_writes(&self, iface: HwInterface, drop: bool) {
        let mut s = self.lock();
        if drop {
            s.dropped.insert(iface);
        } else {
            s.dropped.remove(&iface);
        }
    }

    /// Make an interface disappear (steamos-manager removes `TdpLimit1` at runtime, for example).
    pub fn remove(&self, iface: HwInterface) {
        let mut s = self.lock();
        match iface {
            HwInterface::TdpLimit1 => s.tdp = None,
            HwInterface::GpuPerformanceLevel1 => s.gpu = None,
            HwInterface::GpuPowerProfile1 => s.gpu_power_profile = None,
            HwInterface::PerformanceProfile1 => s.profile = None,
            HwInterface::CpuBoost1 => s.cpu_boost = None,
            HwInterface::CpuScaling1 => s.governor = None,
            HwInterface::FanControl1 => s.fan = None,
            HwInterface::BatteryChargeLimit1 => s.charge = None,
        }
        s.relayed.remove(&iface);
    }

    /// Accepted writes so far.
    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock().calls.clone()
    }
}

impl State {
    fn present(&self, iface: HwInterface) -> bool {
        match iface {
            HwInterface::TdpLimit1 => self.tdp.is_some(),
            HwInterface::GpuPerformanceLevel1 => self.gpu.is_some(),
            HwInterface::GpuPowerProfile1 => self.gpu_power_profile.is_some(),
            HwInterface::PerformanceProfile1 => self.profile.is_some(),
            HwInterface::CpuBoost1 => self.cpu_boost.is_some(),
            HwInterface::CpuScaling1 => self.governor.is_some(),
            HwInterface::FanControl1 => self.fan.is_some(),
            HwInterface::BatteryChargeLimit1 => self.charge.is_some(),
        }
    }

    fn owner(&self, iface: HwInterface) -> String {
        match self.relayed.get(&iface) {
            Some(Some(b)) => format!("steamos-manager-remote:{b}"),
            Some(None) => "steamos-manager-remote".into(),
            None => "fake".into(),
        }
    }

    /// Record the write; `Err(EBUSY)` when writes to `iface` are dropped.
    fn commit(&mut self, iface: HwInterface, call: FakeCall, what: &str) -> Result<bool> {
        self.calls.push(call);
        if self.dropped.contains(&iface) {
            return Err(Error::busy(format!(
                "not applied: {what} did not read back (owner: {})",
                self.owner(iface)
            )));
        }
        Ok(true)
    }

    fn is_deck(&self) -> bool {
        self.device_model
            .as_ref()
            .is_some_and(DeviceModel::is_steam_deck)
    }
}

fn missing(iface: HwInterface) -> Error {
    Error::unsupported(format!("{iface} not present"))
}

#[async_trait]
impl HardwareControl for FakeHardware {
    async fn probe(&self) -> Result<HardwareProbe> {
        let s = self.lock();
        let mut probe = HardwareProbe {
            service_present: true,
            device_model: s.device_model.clone(),
            ..Default::default()
        };
        for iface in HwInterface::ALL {
            let backend = s.present(iface).then(|| {
                if s.relayed.contains_key(&iface) {
                    Backend::SteamOsManagerRemote
                } else {
                    Backend::Fake
                }
            });
            probe.set(iface, backend);
        }
        for (iface, bus) in &s.relayed {
            if !s.present(*iface) {
                continue;
            }
            probe.relayed_interfaces.push(iface.dbus_name().to_string());
            probe.remotes.push(RemoteInfo {
                interface: iface.dbus_name().to_string(),
                bus_name: bus.clone(),
                has_owner: bus.as_ref().map(|_| true),
                cooperative: bus
                    .as_deref()
                    .is_some_and(|b| b.starts_with(HW1_REMOTE_PREFIX)),
            });
        }
        Ok(probe)
    }

    async fn tdp(&self) -> Result<TdpState> {
        let t = self
            .lock()
            .tdp
            .ok_or_else(|| missing(HwInterface::TdpLimit1))?;
        tdp_state(t.watts, t.min, t.max)
    }

    async fn set_tdp(&self, watts: u32) -> Result<()> {
        let mut s = self.lock();
        let t = s.tdp.ok_or_else(|| missing(HwInterface::TdpLimit1))?;
        let t = tdp_state(t.watts, t.min, t.max)?;
        check_tdp(watts, &t)?;
        s.commit(HwInterface::TdpLimit1, FakeCall::SetTdp(watts), "TdpLimit")?;
        s.tdp = Some(TdpState { watts, ..t });
        Ok(())
    }

    async fn gpu(&self) -> Result<GpuState> {
        self.lock()
            .gpu
            .clone()
            .ok_or_else(|| missing(HwInterface::GpuPerformanceLevel1))
    }

    async fn set_gpu(&self, level: &str, clock_mhz: Option<u32>) -> Result<()> {
        let mut s = self.lock();
        let mut g = s
            .gpu
            .clone()
            .ok_or_else(|| missing(HwInterface::GpuPerformanceLevel1))?;
        check_gpu(level, clock_mhz, &g)?;
        if g.level != level {
            s.commit(
                HwInterface::GpuPerformanceLevel1,
                FakeCall::SetGpuLevel(level.to_string()),
                "GpuPerformanceLevel",
            )?;
            g.level = level.to_string();
        }
        if let Some(clock) = clock_mhz {
            debug_assert_eq!(level, GPU_LEVEL_MANUAL);
            s.gpu = Some(g.clone());
            s.commit(
                HwInterface::GpuPerformanceLevel1,
                FakeCall::SetGpuClock(clock),
                "ManualGpuClock",
            )?;
            g.clock_mhz = Some(clock);
        }
        s.gpu = Some(g);
        Ok(())
    }

    async fn gpu_power_profile(&self) -> Result<ProfileState> {
        self.lock()
            .gpu_power_profile
            .clone()
            .ok_or_else(|| missing(HwInterface::GpuPowerProfile1))
    }

    async fn set_gpu_power_profile(&self, profile: &str) -> Result<()> {
        let mut s = self.lock();
        let mut p = s
            .gpu_power_profile
            .clone()
            .ok_or_else(|| missing(HwInterface::GpuPowerProfile1))?;
        check_choice("GPU power profile", profile, &p.available)?;
        s.commit(
            HwInterface::GpuPowerProfile1,
            FakeCall::SetGpuPowerProfile(profile.to_string()),
            "GpuPowerProfile",
        )?;
        p.profile = profile.to_string();
        s.gpu_power_profile = Some(p);
        Ok(())
    }

    async fn profile(&self) -> Result<ProfileState> {
        self.lock()
            .profile
            .clone()
            .ok_or_else(|| missing(HwInterface::PerformanceProfile1))
    }

    async fn set_profile(&self, profile: &str) -> Result<()> {
        let mut s = self.lock();
        let mut p = s
            .profile
            .clone()
            .ok_or_else(|| missing(HwInterface::PerformanceProfile1))?;
        check_profile(profile, &p)?;
        s.commit(
            HwInterface::PerformanceProfile1,
            FakeCall::SetProfile(profile.to_string()),
            "PerformanceProfile",
        )?;
        p.profile = profile.to_string();
        s.profile = Some(p);
        Ok(())
    }

    async fn cpu_boost(&self) -> Result<CpuBoostState> {
        self.lock()
            .cpu_boost
            .ok_or_else(|| missing(HwInterface::CpuBoost1))
    }

    async fn set_cpu_boost(&self, enabled: bool) -> Result<()> {
        let mut s = self.lock();
        s.cpu_boost.ok_or_else(|| missing(HwInterface::CpuBoost1))?;
        s.commit(
            HwInterface::CpuBoost1,
            FakeCall::SetCpuBoost(u32::from(enabled)),
            "CpuBoostState",
        )?;
        s.cpu_boost = Some(CpuBoostState { enabled });
        Ok(())
    }

    async fn governor(&self) -> Result<GovernorState> {
        self.lock()
            .governor
            .clone()
            .ok_or_else(|| missing(HwInterface::CpuScaling1))
    }

    async fn set_governor(&self, governor: &str) -> Result<()> {
        let mut s = self.lock();
        let mut g = s
            .governor
            .clone()
            .ok_or_else(|| missing(HwInterface::CpuScaling1))?;
        check_choice("CPU governor", governor, &g.available)?;
        s.commit(
            HwInterface::CpuScaling1,
            FakeCall::SetGovernor(governor.to_string()),
            "CpuScalingGovernor",
        )?;
        g.governor = governor.to_string();
        s.governor = Some(g);
        Ok(())
    }

    async fn fan(&self) -> Result<FanState> {
        self.lock()
            .fan
            .clone()
            .ok_or_else(|| missing(HwInterface::FanControl1))
    }

    async fn set_fan(&self, mode: &str) -> Result<()> {
        let mut s = self.lock();
        s.fan
            .as_ref()
            .ok_or_else(|| missing(HwInterface::FanControl1))?;
        let value = fan_control_value(mode)?;
        s.commit(
            HwInterface::FanControl1,
            FakeCall::SetFanControl(value),
            "FanControlState",
        )?;
        s.fan = Some(fan_state(value)?);
        Ok(())
    }

    async fn charge_limit(&self) -> Result<ChargeLimitState> {
        self.lock()
            .charge
            .ok_or_else(|| missing(HwInterface::BatteryChargeLimit1))
    }

    async fn set_charge_limit(&self, percent: u8) -> Result<()> {
        let mut s = self.lock();
        let c = s
            .charge
            .ok_or_else(|| missing(HwInterface::BatteryChargeLimit1))?;
        check_charge_limit(percent, &c)?;
        let sent = charge_level_to_send(percent, s.is_deck());
        s.commit(
            HwInterface::BatteryChargeLimit1,
            FakeCall::SetChargeLimit(sent),
            "MaxChargeLevel",
        )?;
        s.charge = Some(ChargeLimitState { percent, ..c });
        Ok(())
    }

    async fn device_model(&self) -> Result<Option<DeviceModel>> {
        Ok(self.lock().device_model.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fake_behaves_like_the_contract() {
        let hw = FakeHardware::steam_deck();
        let probe = hw.probe().await.unwrap();
        assert_eq!(probe.tdp, Some(Backend::Fake));
        assert_eq!(probe.profile, None);
        assert_eq!(probe.cpu_boost, None);
        assert_eq!(probe.fan, Some(Backend::Fake));
        assert!(probe.is_steam_deck());

        assert_eq!(hw.set_tdp(2).await.unwrap_err().code(), "EINVAL");
        hw.set_tdp(10).await.unwrap();
        assert_eq!(hw.tdp().await.unwrap().watts, 10);

        assert_eq!(
            hw.set_gpu("auto", Some(800)).await.unwrap_err().code(),
            "EINVAL"
        );
        hw.set_gpu("manual", Some(800)).await.unwrap();
        assert_eq!(hw.gpu().await.unwrap().clock_mhz, Some(800));

        assert!(hw.profile().await.unwrap_err().is_unsupported());
        assert!(hw
            .set_profile("balanced")
            .await
            .unwrap_err()
            .is_unsupported());
        assert!(hw.set_cpu_boost(true).await.unwrap_err().is_unsupported());

        assert_eq!(
            hw.set_gpu_power_profile("turbo").await.unwrap_err().code(),
            "EINVAL"
        );
        hw.set_gpu_power_profile("video").await.unwrap();
        assert_eq!(hw.set_governor("turbo").await.unwrap_err().code(), "EINVAL");
        hw.set_governor("performance").await.unwrap();
        assert_eq!(hw.set_fan("max").await.unwrap_err().code(), "EINVAL");
        hw.set_fan("firmware").await.unwrap();
        assert_eq!(hw.fan().await.unwrap().mode, "firmware");

        assert_eq!(hw.set_charge_limit(5).await.unwrap_err().code(), "EINVAL");
        hw.set_charge_limit(80).await.unwrap();
        // 100 is "no limit": -1 on a Steam Deck.
        hw.set_charge_limit(100).await.unwrap();
        assert_eq!(hw.charge_limit().await.unwrap().percent, 100);

        assert_eq!(
            hw.calls(),
            vec![
                FakeCall::SetTdp(10),
                FakeCall::SetGpuLevel("manual".into()),
                FakeCall::SetGpuClock(800),
                FakeCall::SetGpuPowerProfile("video".into()),
                FakeCall::SetGovernor("performance".into()),
                FakeCall::SetFanControl(0),
                FakeCall::SetChargeLimit(80),
                FakeCall::SetChargeLimit(-1),
            ]
        );

        hw.remove(HwInterface::TdpLimit1);
        assert!(hw.tdp().await.unwrap_err().is_unsupported());
    }

    #[tokio::test]
    async fn no_limit_is_100_off_the_deck_and_dropped_writes_are_busy() {
        let hw = FakeHardware::empty()
            .with_charge_limit(ChargeLimitState {
                percent: 0,
                min: 50,
                max: 100,
            })
            .relay(
                HwInterface::BatteryChargeLimit1,
                Some("io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1"),
            );
        let probe = hw.probe().await.unwrap();
        assert_eq!(probe.charge_limit, Some(Backend::SteamOsManagerRemote));
        assert!(probe.remotes[0].cooperative);
        assert_eq!(
            probe
                .backend_id(HwInterface::BatteryChargeLimit1)
                .as_deref(),
            Some(
                "steamos-manager-remote:io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1"
            )
        );
        // 0 means charging blocked here; reported as 0.
        assert_eq!(hw.charge_limit().await.unwrap().percent, 0);
        hw.set_charge_limit(100).await.unwrap();
        assert_eq!(hw.calls(), vec![FakeCall::SetChargeLimit(100)]);

        hw.drop_writes(HwInterface::BatteryChargeLimit1, true);
        let err = hw.set_charge_limit(80).await.unwrap_err();
        assert_eq!(err.code(), "EBUSY");
        assert!(err.to_string().contains("Hw1.BatteryChargeLimit1"), "{err}");
        assert_eq!(hw.charge_limit().await.unwrap().percent, 100);
    }

    #[tokio::test]
    async fn usable_as_trait_object() {
        let hw: Arc<dyn HardwareControl> = Arc::new(FakeHardware::empty());
        assert!(hw.tdp().await.unwrap_err().is_unsupported());
        assert_eq!(hw.device_model().await.unwrap(), None);
    }
}
