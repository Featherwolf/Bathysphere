// SPDX-License-Identifier: MIT
//! Delivered `setting` nodes (§6.2).
//!
//! A plugin writes `{type: "setting", key}`. hostd delivers the setting the renderer draws:
//! `{type: "setting", key, label, control, value, min?, max?, step?, options?, homeOnly?}`, with
//! the installed manifest's label and control and the setting's current value. `control` is the
//! manifest `type` (`toggle`, `slider`, `select` or `text`); `min`, `max` and `step` come with a
//! slider and `options` with a select. `homeOnly: true` marks a `when` toggle (§3.2): shim-l3
//! draws it as "Change this in Bathysphere Home" and may not change it (§7.3, `ui.setting`).
//!
//! Settings are plain manifest values, never `secrets`: nothing from the plugin's secret store is
//! ever put in a setting node. A bare `{type: "setting", key}` (from a hostd that does not
//! expand settings) stays a valid delivered node; renderers draw a host line for it.

use serde_json::{Map, Value};

use crate::manifest::{number_value, SelectOption, SettingDef};

/// The `control` names of an expanded `setting` node (the manifest setting `type`s).
pub const SETTING_CONTROLS: &[&str] = &["toggle", "slider", "select", "text"];

/// The props an expanded `setting` node may carry besides `type` and `key`, in code point order
/// (the order in which a validator reports the first one that is out of place).
pub const SETTING_EXPANDED_PROPS: &[&str] = &[
    "control", "homeOnly", "label", "max", "min", "options", "step", "value",
];

/// The control of a delivered setting, with the setting's current value.
#[derive(Debug, Clone, PartialEq)]
pub enum SettingControl {
    /// On/off switch.
    Toggle {
        /// Current value.
        value: bool,
    },
    /// Number in `[min, max]` moved in `step`s.
    Slider {
        /// Lowest value.
        min: f64,
        /// Highest value.
        max: f64,
        /// Step (> 0).
        step: f64,
        /// Current value.
        value: f64,
    },
    /// One of a fixed list of strings.
    Select {
        /// Options (1–64, unique values).
        options: Vec<SelectOption>,
        /// Current value; one of `options[].value`.
        value: String,
    },
    /// Free text (≤ 1,024 characters).
    Text {
        /// Current value.
        value: String,
    },
}

impl SettingControl {
    /// The `control` name.
    pub fn name(&self) -> &'static str {
        match self {
            SettingControl::Toggle { .. } => "toggle",
            SettingControl::Slider { .. } => "slider",
            SettingControl::Select { .. } => "select",
            SettingControl::Text { .. } => "text",
        }
    }

    /// The current value as JSON (integral slider values as JSON integers).
    pub fn value(&self) -> Value {
        match self {
            SettingControl::Toggle { value } => Value::Bool(*value),
            SettingControl::Slider { value, .. } => number_value(*value),
            SettingControl::Select { value, .. } | SettingControl::Text { value } => {
                Value::String(value.clone())
            }
        }
    }
}

/// An expanded `setting` node of a delivered tree.
#[derive(Debug, Clone, PartialEq)]
pub struct DeliveredSetting {
    /// Setting key.
    pub key: String,
    /// The manifest label.
    pub label: String,
    /// Control and current value.
    pub control: SettingControl,
    /// A `when` toggle: shim-l3 draws "Change this in Bathysphere Home" and may not change it.
    pub home_only: bool,
}

impl DeliveredSetting {
    /// The node hostd delivers for `def` with its stored `value` (the default when the value is
    /// missing or no longer fits the definition). `home_only` applies to toggles only.
    pub fn from_def(def: &SettingDef, value: Option<&Value>, home_only: bool) -> DeliveredSetting {
        let value = value
            .and_then(|v| def.check_value(v).ok())
            .unwrap_or_else(|| def.default_value());
        let control = match def {
            SettingDef::Toggle { .. } => SettingControl::Toggle {
                value: value.as_bool().unwrap_or_default(),
            },
            SettingDef::Slider {
                min,
                max,
                step,
                default,
                ..
            } => SettingControl::Slider {
                min: *min,
                max: *max,
                step: *step,
                value: value.as_f64().unwrap_or(*default),
            },
            SettingDef::Select {
                options, default, ..
            } => SettingControl::Select {
                options: options.clone(),
                value: value
                    .as_str()
                    .map_or_else(|| default.clone(), str::to_owned),
            },
            SettingDef::Text { default, .. } => SettingControl::Text {
                value: value
                    .as_str()
                    .map_or_else(|| default.clone(), str::to_owned),
            },
        };
        DeliveredSetting {
            key: def.key().to_owned(),
            label: def.label().to_owned(),
            home_only: home_only && def.is_toggle(),
            control,
        }
    }

    /// The delivered node.
    pub fn to_value(&self) -> Value {
        let mut m = Map::new();
        m.insert("type".into(), Value::String("setting".into()));
        m.insert("key".into(), Value::String(self.key.clone()));
        m.insert("label".into(), Value::String(self.label.clone()));
        m.insert("control".into(), Value::String(self.control.name().into()));
        m.insert("value".into(), self.control.value());
        match &self.control {
            SettingControl::Slider { min, max, step, .. } => {
                m.insert("min".into(), number_value(*min));
                m.insert("max".into(), number_value(*max));
                m.insert("step".into(), number_value(*step));
            }
            SettingControl::Select { options, .. } => {
                let o = options
                    .iter()
                    .map(|o| {
                        let mut x = Map::new();
                        x.insert("value".into(), Value::String(o.value.clone()));
                        x.insert("label".into(), Value::String(o.label.clone()));
                        Value::Object(x)
                    })
                    .collect();
                m.insert("options".into(), Value::Array(o));
            }
            SettingControl::Toggle { .. } | SettingControl::Text { .. } => {}
        }
        if self.home_only {
            m.insert("homeOnly".into(), Value::Bool(true));
        }
        Value::Object(m)
    }

    /// Read an expanded `setting` node of a valid delivered tree. `None` for any other node and
    /// for a bare `{type: "setting", key}`.
    pub fn from_value(v: &Value) -> Option<DeliveredSetting> {
        let o = v.as_object()?;
        if o.get("type").and_then(Value::as_str) != Some("setting") {
            return None;
        }
        let key = o.get("key")?.as_str()?.to_owned();
        let label = o.get("label")?.as_str()?.to_owned();
        let value = o.get("value")?;
        let num = |k: &str| o.get(k).and_then(Value::as_f64);
        let control = match o.get("control")?.as_str()? {
            "toggle" => SettingControl::Toggle {
                value: value.as_bool()?,
            },
            "slider" => SettingControl::Slider {
                min: num("min")?,
                max: num("max")?,
                step: num("step")?,
                value: value.as_f64()?,
            },
            "select" => SettingControl::Select {
                options: serde_json::from_value(o.get("options")?.clone()).ok()?,
                value: value.as_str()?.to_owned(),
            },
            "text" => SettingControl::Text {
                value: value.as_str()?.to_owned(),
            },
            _ => return None,
        };
        Some(DeliveredSetting {
            key,
            label,
            control,
            home_only: o.get("homeOnly") == Some(&Value::Bool(true)),
        })
    }
}

/// Every expanded `setting` node of a delivered tree, in document order.
pub fn delivered_settings(tree: &Value) -> Vec<DeliveredSetting> {
    fn walk(v: &Value, out: &mut Vec<DeliveredSetting>, depth: usize) {
        if depth > super::MAX_DEPTH {
            return;
        }
        if let Some(s) = DeliveredSetting::from_value(v) {
            out.push(s);
        }
        for c in v
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            walk(c, out, depth + 1);
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out, 1);
    out
}
