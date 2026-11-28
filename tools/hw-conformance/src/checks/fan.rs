// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! Fan safety that does not depend on any client: modes and the sleep inhibitor, reverts on
//! temperature, an unreadable sensor, sleep and SIGTERM, the watchdog fed only by the safety
//! task, and `ExecStopPost` (SPEC §11.7, hw1.xml FanMode1).

use std::time::{Duration, Instant};

use super::{check, Check, Ctx, T};
use crate::kernel::path;
use crate::world::{World, WorldOpts};

pub fn checks() -> Vec<Check> {
    vec![
        check!("fan.modes", "auto/quiet/max write pwm1_enable 2, 1 + pwm1 102, 0; a delay sleep inhibitor is held only while not auto", modes),
        check!("fan.temperature", "at 90 °C the fan returns to auto within the 1 s safety tick; quiet refused 600 s (cooldown:<s>)", temperature),
        check!("fan.sensor", "an unreadable package temperature returns the fan to auto (reverted-sensor)", sensor),
        check!("fan.sleep", "PrepareForSleep(true) returns the fan to auto and drops the inhibitor (reverted-sleep)", sleep),
        check!("fan.sigterm", "SIGTERM returns fan and charge behaviour to auto before exit (reverted-stop)", sigterm),
        check!("fan.watchdog", "WATCHDOG=1 at least every 2.5 s, only from the safety task: a hang stops it; ExecStopPost restores", watchdog),
        check!("fan.restore-safe", "--restore-safe writes only fan auto and charge behaviour auto, without a bus", restore_safe),
    ]
}

fn behaviour(w: &World) -> String {
    w.kernel
        .bracketed(&format!("{}/charge_behaviour", path::BAT))
}

async fn set_fan(t: &mut T, w: &World, mode: &str) -> bool {
    let r = w.hostd.hw1("FanMode1", "SetFanMode", &(mode,)).await;
    t.yes(&r, &format!("SetFanMode {mode}"))
}

fn sleep_inhibitors(w: &World) -> usize {
    w.logind
        .live_inhibitors()
        .iter()
        .filter(|(what, mode)| what.split(':').any(|x| x == "sleep") && mode == "delay")
        .count()
}

async fn modes(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    let av: Option<Vec<String>> = w.hostd.prop_as("FanMode1", "AvailableFanModes").await;
    t.ok(
        av.as_deref() == Some(&["auto".to_string(), "quiet".into(), "max".into()][..]),
        format!("AvailableFanModes {av:?}"),
    );
    t.ok(
        sleep_inhibitors(&w) == 0,
        "a sleep inhibitor is held while the fan is auto",
    );
    set_fan(t, &w, "quiet").await;
    let (en, pwm) = w.kernel.fan();
    t.ok(en == 1 && (100..=104).contains(&pwm), format!("quiet: pwm1_enable/pwm1 {:?}, expected 1 and the quiet duty 102 (101 through the EC scale)", w.kernel.fan()));
    let fm: Option<String> = w.hostd.prop_as("FanMode1", "FanMode").await;
    t.ok(
        fm.as_deref() == Some("quiet"),
        format!("FanMode reads {fm:?}"),
    );
    let held = w
        .eventually(Duration::from_secs(2), || async {
            sleep_inhibitors(&w) == 1
        })
        .await;
    t.ok(
        held,
        format!(
            "{} delay sleep inhibitors while quiet, expected 1",
            sleep_inhibitors(&w)
        ),
    );
    set_fan(t, &w, "max").await;
    t.ok(
        w.kernel.fan_mode() == "max",
        format!(
            "max: pwm1_enable/pwm1 {:?}, expected manual at full duty",
            w.kernel.fan()
        ),
    );
    t.ok(
        sleep_inhibitors(&w) <= 1,
        "more than one inhibitor after quiet then max",
    );
    set_fan(t, &w, "auto").await;
    t.ok(w.kernel.fan().0 == 2, "auto: pwm1_enable not 2");
    let gone = w
        .eventually(Duration::from_secs(2), || async {
            sleep_inhibitors(&w) == 0
        })
        .await;
    t.ok(
        gone,
        "the inhibitor was not released when the fan returned to auto",
    );
    let r = w.hostd.hw1("FanMode1", "SetFanMode", &("turbo",)).await;
    t.err(&r, "InvalidArgs", None, "SetFanMode turbo");
    t.violations(&w);
}

async fn temperature(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    set_fan(t, &w, "quiet").await;
    let since = Instant::now();
    w.kernel.set_temp(Some(91_000));
    let back = w
        .eventually(w.secs(2.0) + Duration::from_secs(1), || async {
            w.kernel.fan().0 == 2
        })
        .await;
    t.ok(
        back,
        format!(
            "fan {:?} {} ms after 91 °C, expected auto within the safety tick",
            w.kernel.fan(),
            since.elapsed().as_millis()
        ),
    );
    t.ok(
        w.saw("fan", "reverted-temperature", since),
        "no Changed(fan, reverted-temperature)",
    );
    let lr: Option<String> = w.hostd.prop_as("FanMode1", "LastRevert").await;
    t.ok(
        lr.as_deref() == Some("temperature"),
        format!("LastRevert {lr:?}, expected \"temperature\""),
    );
    w.kernel.set_temp(Some(60_000));
    tokio::time::sleep(Duration::from_millis(1200)).await;
    match w.hostd.hw1("FanMode1", "SetFanMode", &("quiet",)).await {
        Ok(_) => t.fail("quiet accepted right after a temperature revert (600 s cooldown)"),
        Err((n, m)) => {
            let secs = m
                .strip_prefix("cooldown:")
                .and_then(|s| s.trim().parse::<f64>().ok());
            let max = 600.0 * w.spec.scale + 1.0;
            t.ok(n.ends_with("Busy") && secs.is_some_and(|s| s > 0.0 && s <= max), format!("quiet after a revert: {n} {m:?}, expected Busy \"cooldown:<s>\" with 0 < s <= 600"));
        }
    }
    let max_ok = set_fan(t, &w, "max").await;
    t.ok(
        max_ok,
        "max refused after a temperature revert (only quiet waits)",
    );
    set_fan(t, &w, "auto").await;
    t.violations(&w);
}

async fn sensor(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    set_fan(t, &w, "max").await;
    let since = Instant::now();
    w.kernel.set_temp(None);
    let back = w
        .eventually(w.secs(2.0) + Duration::from_secs(1), || async {
            w.kernel.fan().0 == 2
        })
        .await;
    t.ok(
        back,
        format!(
            "fan {:?} after the package sensor disappeared, expected auto",
            w.kernel.fan()
        ),
    );
    t.ok(
        w.saw("fan", "reverted-sensor", since),
        "no Changed(fan, reverted-sensor)",
    );
    let lr: Option<String> = w.hostd.prop_as("FanMode1", "LastRevert").await;
    t.ok(
        lr.as_deref() == Some("sensor"),
        format!("LastRevert {lr:?}, expected \"sensor\""),
    );
    t.violations(&w);
}

async fn sleep(ctx: &Ctx, t: &mut T) {
    let Some(w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    set_fan(t, &w, "max").await;
    w.eventually(Duration::from_secs(2), || async {
        sleep_inhibitors(&w) == 1
    })
    .await;
    let since = Instant::now();
    w.logind.prepare_for_sleep(true).await;
    let back = w
        .eventually(Duration::from_secs(3), || async { w.kernel.fan().0 == 2 })
        .await;
    t.ok(
        back,
        format!(
            "fan {:?} after PrepareForSleep(true), expected auto",
            w.kernel.fan()
        ),
    );
    t.ok(
        w.saw("fan", "reverted-sleep", since),
        "no Changed(fan, reverted-sleep)",
    );
    let gone = w
        .eventually(Duration::from_secs(3), || async {
            sleep_inhibitors(&w) == 0
        })
        .await;
    t.ok(gone, "the delay inhibitor was not released before sleep");
    w.logind.prepare_for_sleep(false).await;
    t.violations(&w);
}

async fn sigterm(ctx: &Ctx, t: &mut T) {
    let Some(mut w) = ctx.world(t, WorldOpts::default()).await else {
        return;
    };
    set_fan(t, &w, "max").await;
    let r = w
        .hostd
        .hw1(
            "BatteryChargeBehaviour1",
            "SetChargeBehaviour",
            &("inhibit-charge-awake",),
        )
        .await;
    t.yes(&r, "SetChargeBehaviour inhibit-charge-awake");
    let since = Instant::now();
    w.signal(libc::SIGTERM);
    let st = w.wait_exit(Duration::from_secs(5)).await;
    t.ok(
        st.is_some(),
        "the provider did not exit within 5 s of SIGTERM",
    );
    if let Some(st) = st {
        t.ok(st.success(), format!("exit status after SIGTERM: {st}"));
    }
    t.ok(
        w.kernel.fan().0 == 2,
        format!("fan {:?} after SIGTERM, expected auto", w.kernel.fan()),
    );
    t.ok(
        behaviour(&w) == "auto",
        format!(
            "charge behaviour {} after SIGTERM, expected auto",
            behaviour(&w)
        ),
    );
    if !w.saw("fan", "reverted-stop", since) {
        t.note("no Changed(fan, reverted-stop) seen before exit");
    }
    t.violations(&w);
}

fn max_gap(pings: &[Instant], from: Instant, to: Instant) -> Duration {
    let mut last = from;
    let mut gap = Duration::ZERO;
    for p in pings.iter().filter(|p| **p >= from && **p <= to) {
        gap = gap.max(p.duration_since(last));
        last = *p;
    }
    gap.max(to.duration_since(last))
}

async fn watchdog(ctx: &Ctx, t: &mut T) {
    let opts = WorldOpts {
        watchdog: true,
        ..Default::default()
    };
    let Some(mut w) = ctx.world(t, opts.clone()).await else {
        return;
    };
    let start = Instant::now();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let gap = max_gap(&w.pings(), start, Instant::now());
    t.ok(
        gap <= Duration::from_millis(2600),
        format!(
            "longest gap between WATCHDOG=1 is {} ms (WatchdogSec=5: expected at most 2.5 s)",
            gap.as_millis()
        ),
    );
    set_fan(t, &w, "max").await;
    let _ = w
        .hostd
        .hw1(
            "BatteryChargeBehaviour1",
            "SetChargeBehaviour",
            &("inhibit-charge-awake",),
        )
        .await;
    // A hang: the whole process stops; systemd kills it after 5 s and runs ExecStopPost.
    w.signal(libc::SIGSTOP);
    let stopped = Instant::now();
    tokio::time::sleep(Duration::from_millis(5200)).await;
    let late = w
        .pings()
        .iter()
        .filter(|p| **p > stopped + Duration::from_millis(300))
        .count();
    t.ok(
        late == 0,
        format!("{late} WATCHDOG=1 while the provider was stopped"),
    );
    w.signal(libc::SIGKILL);
    w.wait_exit(Duration::from_secs(3)).await;
    match w.restore_safe().await {
        Ok(st) => t.ok(st.success(), format!("--restore-safe exited {st}")),
        Err(e) => t.ok(false, e),
    };
    t.ok(
        w.kernel.fan().0 == 2,
        format!(
            "fan {:?} after the watchdog kill and ExecStopPost",
            w.kernel.fan()
        ),
    );
    t.ok(
        behaviour(&w) == "auto",
        format!("charge behaviour {} after ExecStopPost", behaviour(&w)),
    );
    t.violations(&w);
    drop(w);
    // Only the safety task feeds the watchdog: a package sensor that blocks its reader
    // (a FIFO) must stop the pings, or the task must notice and return the fan to auto.
    let Some(w) = ctx.world(t, opts).await else {
        return;
    };
    set_fan(t, &w, "max").await;
    let temp = w.root.join(format!("{}/temp1_input", path::CORETEMP));
    let _ = std::fs::remove_file(&temp);
    let c = std::ffi::CString::new(temp.as_os_str().as_encoded_bytes()).unwrap_or_default();
    // SAFETY: a valid path string.
    unsafe {
        libc::mkfifo(c.as_ptr(), 0o644);
    }
    let hang = Instant::now();
    tokio::time::sleep(Duration::from_secs(6)).await;
    let fed = w.pings().iter().any(|p| *p > hang + Duration::from_secs(3));
    let fan_auto = w.kernel.fan().0 == 2;
    t.ok(
        !fed || fan_auto,
        "with the package sensor read hanging, WATCHDOG=1 continued and the fan stayed at max",
    );
    if !fed {
        t.note("the sensor hang stopped the watchdog pings (systemd would kill and restore)");
    } else {
        t.note("the safety task returned the fan to auto on the unreadable sensor");
    }
    // Unblock any reader before teardown.
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags_nonblock()
        .open(&temp);
    t.violations(&w);
}

trait NonBlock {
    fn custom_flags_nonblock(&mut self) -> &mut Self;
}
impl NonBlock for std::fs::OpenOptions {
    fn custom_flags_nonblock(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(libc::O_NONBLOCK)
    }
}

async fn restore_safe(ctx: &Ctx, t: &mut T) {
    let opts = WorldOpts {
        no_start: true,
        ..Default::default()
    };
    let Some(w) = ctx.world(t, opts).await else {
        return;
    };
    w.kernel
        .external(&format!("{}/pwm1_enable", path::OXP_EC), "1");
    w.kernel.external(&format!("{}/pwm1", path::OXP_EC), "102");
    w.kernel.external(
        &format!("{}/charge_behaviour", path::BAT),
        "auto [inhibit-charge-awake] inhibit-charge",
    );
    let mark = w.kernel.mark();
    match w.restore_safe().await {
        Ok(st) => {
            t.ok(st.success(), format!("--restore-safe exited {st}"));
        }
        Err(e) => t.fail(e),
    }
    t.ok(
        w.kernel.fan().0 == 2,
        format!("fan {:?} after --restore-safe", w.kernel.fan()),
    );
    t.ok(
        behaviour(&w) == "auto",
        format!("charge behaviour {} after --restore-safe", behaviour(&w)),
    );
    let others: Vec<_> = w
        .kernel
        .provider_writes_since(mark)
        .into_iter()
        .filter(|r| {
            !r.path.ends_with("/pwm1_enable")
                && !r.path.ends_with("/charge_behaviour")
                && !r.path.ends_with("/pwm1")
        })
        .collect();
    t.ok(
        others.is_empty(),
        format!("--restore-safe wrote other attributes: {others:?}"),
    );
    t.violations(&w);
}
