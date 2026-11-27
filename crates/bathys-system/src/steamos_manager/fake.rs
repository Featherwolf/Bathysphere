// SPDX-License-Identifier: GPL-2.0-or-later
//! In-memory [`HardwareControl`] for tests and machines without SteamOS Manager.

use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;

use super::{
    check_charge_limit, check_gpu, check_profile, check_tdp, tdp_state, Backend, ChargeLimitState,
    GpuState, HardwareControl, HardwareProbe, HwInterface, ProfileState, TdpState,
    GPU_LEVEL_MANUAL,
};
use crate::error::{Error, Result};

/// A write the fake accepted (rejected writes are not recorded).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCall {
    /// `TdpLimit` set to this many watts.
    SetTdp(u32),
    /// `GpuPerformanceLevel` set.
    SetGpuLevel(String),
    /// `ManualGpuClock` set (MHz).
    SetGpuClock(u32),
    /// `PerformanceProfile` set.
    SetProfile(String),
    /// `MaxChargeLevel` set (`-1` = reset).
    SetChargeLimit(i32),
}

#[derive(Debug, Default)]
struct State {
    tdp: Option<TdpState>,
    gpu: Option<GpuState>,
    profile: Option<ProfileState>,
    charge: Option<ChargeLimitState>,
    calls: Vec<FakeCall>,
}

/// In-memory hardware with the same validation as the real client.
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
    /// 200–1600 MHz manual range, charge limit with the default suggested minimum of 10 %.
    /// No `PerformanceProfile1` (the Deck has no ACPI platform profile).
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
            .with_charge_limit(ChargeLimitState {
                percent: None,
                min: 10,
                max: 100,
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

    /// Provide `PerformanceProfile1` with these values.
    pub fn with_profile(self, profile: ProfileState) -> Self {
        self.lock().profile = Some(profile);
        self
    }

    /// Provide `BatteryChargeLimit1` with these values.
    pub fn with_charge_limit(self, charge: ChargeLimitState) -> Self {
        self.lock().charge = Some(charge);
        self
    }

    /// Make an interface disappear (steamos-manager removes `TdpLimit1` at runtime, for example).
    pub fn remove(&self, iface: HwInterface) {
        let mut s = self.lock();
        match iface {
            HwInterface::TdpLimit1 => s.tdp = None,
            HwInterface::GpuPerformanceLevel1 => s.gpu = None,
            HwInterface::PerformanceProfile1 => s.profile = None,
            HwInterface::BatteryChargeLimit1 => s.charge = None,
        }
    }

    /// Accepted writes so far.
    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock().calls.clone()
    }
}

fn missing(iface: HwInterface) -> Error {
    Error::unsupported(format!("{iface} not present"))
}

#[async_trait]
impl HardwareControl for FakeHardware {
    async fn probe(&self) -> Result<HardwareProbe> {
        let s = self.lock();
        let b = |present: bool| present.then_some(Backend::Fake);
        Ok(HardwareProbe {
            service_present: true,
            tdp: b(s.tdp.is_some()),
            gpu: b(s.gpu.is_some()),
            profile: b(s.profile.is_some()),
            charge_limit: b(s.charge.is_some()),
            relayed_interfaces: Vec::new(),
            powerstation_on_system_bus: None,
        })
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
        s.tdp = Some(TdpState { watts, ..t });
        s.calls.push(FakeCall::SetTdp(watts));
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
            g.level = level.to_string();
            s.calls.push(FakeCall::SetGpuLevel(level.to_string()));
        }
        if let Some(clock) = clock_mhz {
            debug_assert_eq!(level, GPU_LEVEL_MANUAL);
            g.clock_mhz = Some(clock);
            s.calls.push(FakeCall::SetGpuClock(clock));
        }
        s.gpu = Some(g);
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
        p.profile = profile.to_string();
        s.profile = Some(p);
        s.calls.push(FakeCall::SetProfile(profile.to_string()));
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
        s.charge = Some(ChargeLimitState {
            percent: Some(percent),
            ..c
        });
        s.calls.push(FakeCall::SetChargeLimit(i32::from(percent)));
        Ok(())
    }

    async fn reset_charge_limit(&self) -> Result<()> {
        let mut s = self.lock();
        let c = s
            .charge
            .ok_or_else(|| missing(HwInterface::BatteryChargeLimit1))?;
        s.charge = Some(ChargeLimitState { percent: None, ..c });
        s.calls.push(FakeCall::SetChargeLimit(-1));
        Ok(())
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

        assert_eq!(hw.set_charge_limit(5).await.unwrap_err().code(), "EINVAL");
        hw.set_charge_limit(80).await.unwrap();
        hw.reset_charge_limit().await.unwrap();
        assert_eq!(hw.charge_limit().await.unwrap().percent, None);

        assert_eq!(
            hw.calls(),
            vec![
                FakeCall::SetTdp(10),
                FakeCall::SetGpuLevel("manual".into()),
                FakeCall::SetGpuClock(800),
                FakeCall::SetChargeLimit(80),
                FakeCall::SetChargeLimit(-1),
            ]
        );

        hw.remove(HwInterface::TdpLimit1);
        assert!(hw.tdp().await.unwrap_err().is_unsupported());
    }

    #[tokio::test]
    async fn usable_as_trait_object() {
        let hw: Arc<dyn HardwareControl> = Arc::new(FakeHardware::empty());
        assert!(hw.tdp().await.unwrap_err().is_unsupported());
    }
}
