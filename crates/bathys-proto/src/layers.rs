// SPDX-License-Identifier: MIT
//! Layers L0–L3 (§0), robustness labels (§3.4) and live surface status.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::manifest::Manifest;

/// Where a feature is delivered (§0). Ordered from most to least stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    /// Below Steam: steamos-manager, gamescope, files Steam reads, `steam://` URLs, Steam's on-disk
    /// data (read-only), world-readable sysfs and declared parts of the user session.
    L0,
    /// Our own UI outside Steam: the Home app, the overlay window, the web UI.
    L1,
    /// The shim in Steam's `SharedJSContext`, stable seams only (§7).
    L2,
    /// Quarantined Steam-internals points (Quick Access tab, game-page section, library context
    /// menu), driven by per-build data packs.
    L3,
}

impl Layer {
    /// All layers, lowest first.
    pub const ALL: [Layer; 4] = [Layer::L0, Layer::L1, Layer::L2, Layer::L3];

    /// Wire name (`l0` … `l3`), as used for the keys of `layers` objects.
    pub const fn as_str(self) -> &'static str {
        match self {
            Layer::L0 => "l0",
            Layer::L1 => "l1",
            Layer::L2 => "l2",
            Layer::L3 => "l3",
        }
    }

    /// Parse a wire name.
    pub fn from_name(s: &str) -> Option<Layer> {
        Layer::ALL.into_iter().find(|l| l.as_str() == s)
    }

    /// Does this layer need Steam's CEF debug port (§0)?
    pub const fn needs_debug_port(self) -> bool {
        matches!(self, Layer::L2 | Layer::L3)
    }

    const fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A set of layers. Serialized as a sorted array of wire names, e.g. `["l0","l1"]`
/// (target custom metadata `layers`, §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LayerSet(u8);

impl LayerSet {
    /// No layers.
    pub const EMPTY: LayerSet = LayerSet(0);

    /// A set with the given layers.
    pub fn of(layers: &[Layer]) -> LayerSet {
        layers.iter().copied().collect()
    }

    /// Add a layer.
    pub fn insert(&mut self, l: Layer) {
        self.0 |= l.bit();
    }

    /// Is `l` in the set?
    pub const fn contains(self, l: Layer) -> bool {
        self.0 & l.bit() != 0
    }

    /// Is the set empty?
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Number of layers in the set.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// The highest (least stable) layer, if any.
    pub fn highest(self) -> Option<Layer> {
        self.iter().last()
    }

    /// Layers in the set, lowest first.
    pub fn iter(self) -> impl Iterator<Item = Layer> {
        Layer::ALL.into_iter().filter(move |l| self.contains(*l))
    }

    /// Is every layer of `self` in `other`?
    pub const fn is_subset(self, other: LayerSet) -> bool {
        self.0 & !other.0 == 0
    }
}

impl FromIterator<Layer> for LayerSet {
    fn from_iter<I: IntoIterator<Item = Layer>>(iter: I) -> Self {
        let mut s = LayerSet::EMPTY;
        for l in iter {
            s.insert(l);
        }
        s
    }
}

impl Serialize for LayerSet {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for LayerSet {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v: Vec<Layer> = Vec::deserialize(d)?;
        let set: LayerSet = v.iter().copied().collect();
        if set.len() != v.len() {
            return Err(serde::de::Error::custom("duplicate layer in set"));
        }
        Ok(set)
    }
}

/// Which layers are on, as the object `{"l0":true,"l1":true,"l2":false,"l3":false}` used in the
/// runtime `init` message and `plugin.info` (§5.2, §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct LayerFlags {
    /// L0 available.
    pub l0: bool,
    /// L1 available.
    pub l1: bool,
    /// L2 available.
    pub l2: bool,
    /// L3 available.
    pub l3: bool,
}

crate::strict::object_only!(LayerFlags);

impl LayerFlags {
    /// Flag for `l`.
    pub const fn get(self, l: Layer) -> bool {
        match l {
            Layer::L0 => self.l0,
            Layer::L1 => self.l1,
            Layer::L2 => self.l2,
            Layer::L3 => self.l3,
        }
    }

    /// Set the flag for `l`.
    pub fn set(&mut self, l: Layer, on: bool) {
        match l {
            Layer::L0 => self.l0 = on,
            Layer::L1 => self.l1 = on,
            Layer::L2 => self.l2 = on,
            Layer::L3 => self.l3 = on,
        }
    }

    /// The layers whose flag is set.
    pub fn to_set(self) -> LayerSet {
        Layer::ALL.into_iter().filter(|l| self.get(*l)).collect()
    }
}

impl From<LayerSet> for LayerFlags {
    fn from(s: LayerSet) -> Self {
        LayerFlags {
            l0: s.contains(Layer::L0),
            l1: s.contains(Layer::L1),
            l2: s.contains(Layer::L2),
            l3: s.contains(Layer::L3),
        }
    }
}

/// Robustness label (§0, §3.4), from the highest layer a plugin declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Robustness {
    /// Highest layer L0/L1: "Runs outside Steam".
    OutsideSteam,
    /// Highest layer L2: "Uses Steam's stable API".
    StableApi,
    /// Highest layer L3: "May pause after Steam updates".
    MayPause,
}

impl Robustness {
    /// All labels, most robust first.
    pub const ALL: [Robustness; 3] =
        [Robustness::OutsideSteam, Robustness::StableApi, Robustness::MayPause];

    /// The plain-word label shown in the store and UI (§0).
    pub const fn label(self) -> &'static str {
        match self {
            Robustness::OutsideSteam => "Runs outside Steam",
            Robustness::StableApi => "Uses Steam's stable API",
            Robustness::MayPause => "May pause after Steam updates",
        }
    }

    /// Wire name (`outsideSteam`, `stableApi`, `mayPause`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Robustness::OutsideSteam => "outsideSteam",
            Robustness::StableApi => "stableApi",
            Robustness::MayPause => "mayPause",
        }
    }

    /// Robustness for a highest declared layer (`None`: nothing declared → outside Steam).
    pub const fn from_highest(l: Option<Layer>) -> Robustness {
        match l {
            None | Some(Layer::L0) | Some(Layer::L1) => Robustness::OutsideSteam,
            Some(Layer::L2) => Robustness::StableApi,
            Some(Layer::L3) => Robustness::MayPause,
        }
    }

    /// Robustness of a set of declared layers.
    pub fn of_layers(s: LayerSet) -> Robustness {
        Robustness::from_highest(s.highest())
    }
}

impl fmt::Display for Robustness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// §3.4: `OutsideSteam` if the highest declared layer is L0/L1, `StableApi` if L2, `MayPause` if L3.
pub fn robustness(m: &Manifest) -> Robustness {
    Robustness::of_layers(m.declared_layers())
}

/// Health of one layer on this device (§4 "Health": `ok | degraded | off | unavailable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayerState {
    /// Working.
    Ok,
    /// Partly working on this Steam build (e.g. L2 contract methods missing, an L3 point failing).
    Degraded,
    /// Turned off by the user (L2/L3 are off by default).
    Off,
    /// Not possible on this device (no gamescope, no steamos-manager, Steam not found …).
    Unavailable,
}

/// Live status of one surface on this device (§3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SurfaceStatus {
    /// `works`
    Works,
    /// `paused`: the layer is unhealthy on this Steam build.
    Paused,
    /// `unavailable`: not on this device (or the layer is turned off).
    Unavailable,
}

impl SurfaceStatus {
    /// Wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            SurfaceStatus::Works => "works",
            SurfaceStatus::Paused => "paused",
            SurfaceStatus::Unavailable => "unavailable",
        }
    }

    /// Plain-word label for the UI.
    pub const fn label(self) -> &'static str {
        match self {
            SurfaceStatus::Works => "Works",
            SurfaceStatus::Paused => "Paused on this Steam build",
            SurfaceStatus::Unavailable => "Not available on this device",
        }
    }

    /// Status of a surface placed on a layer in `state`: `ok` → works, `degraded` → paused,
    /// `off`/`unavailable` → unavailable. A surface whose own L3 point reported a failure
    /// (`l3.health {ok:false}`) is paused even when the layer as a whole is `ok`; callers apply
    /// that per point.
    pub const fn from_layer_state(state: LayerState) -> SurfaceStatus {
        match state {
            LayerState::Ok => SurfaceStatus::Works,
            LayerState::Degraded => SurfaceStatus::Paused,
            LayerState::Off | LayerState::Unavailable => SurfaceStatus::Unavailable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_set_basics() {
        let mut s = LayerSet::EMPTY;
        assert!(s.is_empty());
        assert_eq!(s.highest(), None);
        s.insert(Layer::L1);
        s.insert(Layer::L0);
        s.insert(Layer::L1);
        assert_eq!(s.len(), 2);
        assert_eq!(s.highest(), Some(Layer::L1));
        assert_eq!(s.iter().collect::<Vec<_>>(), vec![Layer::L0, Layer::L1]);
        assert!(s.is_subset(LayerSet::of(&[Layer::L0, Layer::L1, Layer::L3])));
        assert!(!s.is_subset(LayerSet::of(&[Layer::L1])));
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"["l0","l1"]"#);
        let back: LayerSet = serde_json::from_str(r#"["l1","l0"]"#).unwrap();
        assert_eq!(back, s);
        assert!(serde_json::from_str::<LayerSet>(r#"["l1","l1"]"#).is_err());
        assert!(serde_json::from_str::<LayerSet>(r#"["l4"]"#).is_err());
    }

    #[test]
    fn layer_flags_json() {
        let f = LayerFlags { l0: true, l1: true, l2: false, l3: false };
        assert_eq!(serde_json::to_string(&f).unwrap(), r#"{"l0":true,"l1":true,"l2":false,"l3":false}"#);
        assert_eq!(f.to_set(), LayerSet::of(&[Layer::L0, Layer::L1]));
        assert_eq!(LayerFlags::from(f.to_set()), f);
    }

    #[test]
    fn robustness_labels() {
        assert_eq!(Robustness::from_highest(None), Robustness::OutsideSteam);
        assert_eq!(Robustness::from_highest(Some(Layer::L0)), Robustness::OutsideSteam);
        assert_eq!(Robustness::from_highest(Some(Layer::L1)), Robustness::OutsideSteam);
        assert_eq!(Robustness::from_highest(Some(Layer::L2)), Robustness::StableApi);
        assert_eq!(Robustness::from_highest(Some(Layer::L3)), Robustness::MayPause);
        // The exact plain-word labels from §0.
        let spec = include_str!("../../../docs/spec/SPEC.md");
        for r in Robustness::ALL {
            assert!(spec.contains(&format!("\"{}\"", r.label())), "{}", r.label());
        }
        assert_eq!(serde_json::to_string(&Robustness::MayPause).unwrap(), "\"mayPause\"");
        for r in Robustness::ALL {
            assert_eq!(serde_json::to_value(r).unwrap(), r.as_str());
        }
    }

    #[test]
    fn surface_status() {
        assert_eq!(SurfaceStatus::from_layer_state(LayerState::Ok), SurfaceStatus::Works);
        assert_eq!(SurfaceStatus::from_layer_state(LayerState::Degraded), SurfaceStatus::Paused);
        assert_eq!(SurfaceStatus::from_layer_state(LayerState::Off), SurfaceStatus::Unavailable);
        assert_eq!(serde_json::to_string(&SurfaceStatus::Paused).unwrap(), "\"paused\"");
        assert_eq!(serde_json::to_string(&LayerState::Unavailable).unwrap(), "\"unavailable\"");
        for s in [SurfaceStatus::Works, SurfaceStatus::Paused, SurfaceStatus::Unavailable] {
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
    }
}
