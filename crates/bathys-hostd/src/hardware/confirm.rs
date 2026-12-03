// SPDX-License-Identifier: GPL-2.0-or-later
//! Hardware confirms (§4 "Hardware confirms and indicator"): host-written, drawn only in Home or
//! the overlay, focus on Cancel, input ignored for 1 s (the dialog service enforces the last
//! two), stating the exact effect and how it is undone; plugins cannot fill them in.
//!
//! Needed once per plugin version for the first non-default fan mode, the first charge behaviour
//! other than `auto` and the first charge limit below 80; remembered in `state.json`
//! (`hardwareConfirms`) until the user resets it in Home or the provider reports a safety revert
//! (`reverted-temperature`, `reverted-sensor`) while that plugin held the knob.

use bathys_proto::api::{DialogKind, DialogOpenPush};
use bathys_proto::hardware::Knob;

use crate::ctx::{HardwareConfirms, HostCtx};
use crate::types::{PluginCtx, PluginId, RpcResult};

/// The charge limit below which a confirm is needed (§4).
pub const CHARGE_LIMIT_CONFIRM_BELOW: u8 = 80;

/// What a write sets, as far as confirms care.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmable {
    /// A fan mode, with the backend's default mode, how it is undone and the revert temperature
    /// when the provider has one.
    Fan {
        /// The new mode.
        mode: String,
        /// The default (what Release restores).
        default: String,
        /// The provider returns the fan to its default at this temperature.
        revert_c: Option<u32>,
        /// steamos-manager's `FanControl1` (else the Hw1 provider).
        steamos: bool,
    },
    /// A charge behaviour.
    ChargeBehaviour(String),
    /// A charge limit in percent.
    ChargeLimit(u8),
}

impl Confirmable {
    /// The knob.
    pub fn knob(&self) -> Knob {
        match self {
            Confirmable::Fan { .. } => Knob::Fan,
            Confirmable::ChargeBehaviour(_) => Knob::ChargeBehaviour,
            Confirmable::ChargeLimit(_) => Knob::ChargeLimit,
        }
    }

    /// Does this value need a confirm (before remembering)?
    pub fn needs_confirm(&self) -> bool {
        match self {
            Confirmable::Fan { mode, default, .. } => mode != default,
            Confirmable::ChargeBehaviour(v) => v != "auto",
            Confirmable::ChargeLimit(p) => *p < CHARGE_LIMIT_CONFIRM_BELOW,
        }
    }

    /// The host-written dialog for `plugin` (the dialog service replaces the id).
    pub fn dialog(&self, plugin: &PluginCtx) -> DialogOpenPush {
        let name = plugin.name();
        let reset = "You can withdraw this in Bathysphere Home, Hardware, Reset confirm.".to_owned();
        let (title, body, lines) = match self {
            Confirmable::Fan { mode, default, revert_c, steamos } => {
                let undo = if *steamos {
                    format!(
                        "The fan goes back to {} when {name} stops, when its lease ends or when Bathysphere quits.",
                        fan_words(default)
                    )
                } else {
                    let temp = revert_c.map(|c| format!("at {c} °C, ")).unwrap_or_default();
                    format!("The fan returns to {} {temp}before sleep and when {name} stops.", fan_words(default))
                };
                (
                    "Change the fan mode?".to_owned(),
                    format!("{name} wants to set the fan to {}.", fan_words(mode)),
                    vec![undo, reset],
                )
            }
            Confirmable::ChargeBehaviour(v) => (
                "Pause charging?".to_owned(),
                format!("{name} wants to pause charging while the device is awake ({v})."),
                vec![
                    "The battery does not charge while the device is on, even on the charger.".to_owned(),
                    format!("Charging resumes when {name} stops, when its lease ends or when Bathysphere quits."),
                    reset,
                ],
            ),
            Confirmable::ChargeLimit(p) => (
                "Lower the charge limit?".to_owned(),
                format!("{name} wants the battery to stop charging at {p} %."),
                vec![
                    format!("Charging stops at {p} % until the limit is changed again, here or in Steam's battery settings."),
                    "The limit stays after a restart.".to_owned(),
                    reset,
                ],
            ),
        };
        DialogOpenPush {
            dialog_id: String::new(),
            plugin: plugin.id.clone(),
            plugin_name: name.to_owned(),
            kind: DialogKind::Hardware,
            over: None,
            title,
            body: Some(body),
            lines: Some(lines),
            ok: Some("Allow".into()),
            cancel: Some("Cancel".into()),
            destructive: Some(true),
            url: None,
            domain: None,
            knob: Some(self.knob()),
            confirm: None,
            prompt: None,
        }
    }
}

/// A fan mode in plain words.
pub fn fan_words(mode: &str) -> String {
    match mode {
        "auto" => "Auto".into(),
        "quiet" => "Quiet".into(),
        "max" => "Max".into(),
        "os" => "SteamOS fan control".into(),
        "firmware" => "firmware fan control".into(),
        other => other.into(),
    }
}

/// Has `plugin` (this version) confirmed `knob`?
pub fn remembered(ctx: &HostCtx, plugin: &PluginCtx, knob: Knob) -> bool {
    let version = plugin.version().to_string();
    ctx.state().read(|d| {
        d.file.hardware_confirms.get(&plugin.id).is_some_and(|c| c.version == version && c.knobs.contains(&knob))
    })
}

/// Remember an accepted confirm (a new version starts empty).
pub fn remember(ctx: &HostCtx, plugin: &PluginCtx, knob: Knob) -> RpcResult<()> {
    let version = plugin.version().to_string();
    ctx.state().update(|d| {
        let e = d.file.hardware_confirms.entry(plugin.id.clone()).or_insert_with(HardwareConfirms::default);
        if e.version != version {
            *e = HardwareConfirms { version, knobs: Default::default() };
        }
        e.knobs.insert(knob);
        Ok(())
    })
}

/// Withdraw `plugin`'s confirms (only `knob`'s when given).
pub fn withdraw(ctx: &HostCtx, plugin: &PluginId, knob: Option<Knob>) -> RpcResult<()> {
    ctx.state().update(|d| {
        match knob {
            None => {
                d.file.hardware_confirms.remove(plugin);
            }
            Some(k) => {
                if let Some(e) = d.file.hardware_confirms.get_mut(plugin) {
                    e.knobs.remove(&k);
                    if e.knobs.is_empty() {
                        d.file.hardware_confirms.remove(plugin);
                    }
                }
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use bathys_proto::api::{check_push, push_names, Push};

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.confirm.t","name":"Fan Tool","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["system.fan","system.battery"]}"#;

    #[test]
    fn which_values_need_one() {
        let fan =
            |m: &str| Confirmable::Fan { mode: m.into(), default: "auto".into(), revert_c: Some(90), steamos: false };
        assert!(!fan("auto").needs_confirm());
        assert!(fan("max").needs_confirm());
        assert!(!Confirmable::ChargeBehaviour("auto".into()).needs_confirm());
        assert!(Confirmable::ChargeBehaviour("inhibit-charge-awake".into()).needs_confirm());
        assert!(!Confirmable::ChargeLimit(80).needs_confirm());
        assert!(Confirmable::ChargeLimit(79).needs_confirm());
    }

    #[test]
    fn dialogs_are_host_written_and_valid_pushes() {
        let p = testing::plugin_ctx(M, &[]);
        let d = Confirmable::Fan { mode: "max".into(), default: "auto".into(), revert_c: Some(90), steamos: false }
            .dialog(&p);
        assert_eq!(d.kind, DialogKind::Hardware);
        assert_eq!(d.knob, Some(Knob::Fan));
        assert!(d.lines.as_ref().unwrap()[0].contains("returns to Auto at 90 °C, before sleep and when Fan Tool stops"));
        let push = Push::new(push_names::DIALOG_OPEN, &DialogOpenPush { dialog_id: "0".repeat(32), ..d });
        check_push(&push).unwrap();
        let c = Confirmable::ChargeLimit(60).dialog(&p);
        assert!(c.body.unwrap().contains("60 %"));
    }

    #[test]
    fn remembered_per_version_and_withdrawn() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = testing::ctx(dir.path());
        let v1 = testing::plugin_ctx(M, &[]);
        assert!(!remembered(&ctx, &v1, Knob::Fan));
        remember(&ctx, &v1, Knob::Fan).unwrap();
        remember(&ctx, &v1, Knob::ChargeLimit).unwrap();
        assert!(remembered(&ctx, &v1, Knob::Fan));
        let v2 = testing::plugin_ctx(&M.replace("1.0.0", "1.1.0"), &[]);
        assert!(!remembered(&ctx, &v2, Knob::Fan), "a new version asks again");
        withdraw(&ctx, &v1.id, Some(Knob::Fan)).unwrap();
        assert!(!remembered(&ctx, &v1, Knob::Fan));
        assert!(remembered(&ctx, &v1, Knob::ChargeLimit));
        withdraw(&ctx, &v1.id, None).unwrap();
        assert!(!remembered(&ctx, &v1, Knob::ChargeLimit));
    }
}
