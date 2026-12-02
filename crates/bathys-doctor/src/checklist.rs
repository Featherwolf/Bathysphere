// SPDX-License-Identifier: GPL-2.0-or-later
//! The tester checklist shipped with the doctor (`checklist.json`, schema
//! `bathys-tester-checklist/1`): the source of truth for which items each kit runs (SPEC §10).
//!
//! Profiles are the staged kits `v0`, `v1` and `v2` (SPEC §10.1). Each item's `probe` carries the
//! research notes (source, layer, mode, the devices it applies to, risk, undo).

use std::collections::BTreeMap;

use bathys_proto::doctor::{Checklist, HumanStep, Item, ItemKind};

/// The checklist JSON compiled into the doctor.
pub const CHECKLIST_JSON: &str = include_str!("../checklist.json");

/// The parsed checklist (it is checked by the tests, so this cannot fail at run time).
pub fn checklist() -> Checklist {
    Checklist::parse(CHECKLIST_JSON).expect("the shipped checklist is valid")
}

/// One human step with the item it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuidedStep {
    /// The item.
    pub item: String,
    /// The item's question.
    pub question: String,
    /// Consent flags the item needs.
    pub consent: Vec<String>,
    /// The step.
    pub step: HumanStep,
    /// Devices the item applies to (from the research notes), empty for all.
    pub devices: Vec<String>,
}

/// Device profiles an item lists in its notes (`deck-stock`, `cachyos-oxp3`).
pub fn item_devices(i: &Item) -> Vec<String> {
    i.probe
        .as_ref()
        .and_then(|p| p.get("devices"))
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// Does `item` apply to this device profile (an item that names devices applies only to them)?
pub fn applies_to(i: &Item, device: &str) -> bool {
    let d = item_devices(i);
    d.is_empty() || d.iter().any(|x| x == device) || !matches!(device, "deck-stock" | "cachyos-oxp3")
}

/// The guided manual steps of a kit, in checklist order, for this device. Items whose consent
/// flags are not all on are left out unless `with_skipped`.
pub fn guided_steps(
    c: &Checklist,
    profile: &str,
    consent: &BTreeMap<String, bool>,
    device: &str,
    with_skipped: bool,
) -> Vec<GuidedStep> {
    let mut out = Vec::new();
    for i in c.profile(profile) {
        if !matches!(i.kind, ItemKind::Guided | ItemKind::AutoGuided) || !applies_to(i, device) {
            continue;
        }
        let ok = i.consent.iter().all(|f| consent.get(f).copied().unwrap_or(false));
        if !ok && !with_skipped {
            continue;
        }
        for s in &i.steps {
            out.push(GuidedStep {
                item: i.id.clone(),
                question: i.question.clone(),
                consent: i.consent.clone(),
                step: s.clone(),
                devices: item_devices(i),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_checklist_is_valid_and_has_the_kits() {
        let c = checklist();
        assert_eq!(c.schema, bathys_proto::doctor::CHECKLIST_SCHEMA);
        for k in bathys_proto::doctor::KITS {
            assert!(c.profile(k).count() > 0, "{k}");
        }
        // SPEC §10.1 "Never on a tester's device".
        for id in ["HS6", "L1-7", "L1-8", "L0-4"] {
            let i = c.items.iter().find(|i| i.id == id).unwrap();
            assert_eq!(i.kind, ItemKind::Excluded, "{id}");
            assert!(i.profiles.is_empty());
        }
        // Kit v1: no L2 or L3 items.
        assert!(c.profile("v1").all(|i| !i.consent.iter().any(|f| f == "l2" || f == "l3")));
        let none = BTreeMap::new();
        let steps = guided_steps(&c, "v1", &none, "deck-stock", false);
        let ids: Vec<&str> = steps.iter().map(|s| s.step.id.as_str()).collect();
        for want in ["K1.a", "K1.b", "HS1.a", "L1-13.b", "L1-13.d", "L1-13.e", "K2.a"] {
            assert!(ids.contains(&want), "{want} in {ids:?}");
        }
        assert!(!ids.iter().any(|s| s.starts_with("HS7.")), "the bench game test needs consent");
        let all: BTreeMap<String, bool> = c.consent_flags.iter().map(|f| (f.id.clone(), true)).collect();
        assert!(guided_steps(&c, "v1", &all, "deck-stock", false).len() > steps.len());
        assert!(
            !guided_steps(&c, "v1", &all, "deck-stock", false).iter().any(|s| s.item == "L0-9"),
            "L0-9 is for the OXP3 only"
        );
    }

    #[test]
    fn overlay_items_have_their_own_profile() {
        // D-KIT-V1-SCOPE: goal 1 does not use the overlay, so kit v1 does not ask about it.
        let c = checklist();
        assert!(c.profiles.contains_key("overlay"));
        for id in ["L0-7", "L1-1", "L1-2", "L1-3", "L1-4", "L1-5", "L1-6", "L1-9", "L1-11", "L1-12"] {
            let i = c.items.iter().find(|i| i.id == id).unwrap();
            assert_eq!(i.profiles, ["overlay"], "{id}");
        }
        for i in c.profile("v1") {
            let words =
                format!("{} {}", i.question, i.steps.iter().map(|s| s.say.as_str()).collect::<Vec<_>>().join(" "));
            assert!(!words.contains("the panel") && !words.contains("overlay window"), "{}: {words}", i.id);
        }
    }

    #[test]
    fn the_key_echo_app_is_homes_key_test_screen() {
        // D-KEY-TEST-APP: no separate 'Bathysphere Key Test' app or keyecho mode exists.
        let json = CHECKLIST_JSON.to_ascii_lowercase();
        assert!(!json.contains("key test'") && !json.contains("keyecho") && !json.contains("bathysphere key test"));
        let c = checklist();
        let steps: Vec<&HumanStep> = c.items.iter().flat_map(|i| &i.steps).collect();
        for id in ["L1-1.a", "L1-1.c", "L1-2.a"] {
            let s = steps.iter().find(|s| s.id == id).unwrap();
            assert!(s.say.contains("Key test screen"), "{id}: {}", s.say);
        }
    }

    #[test]
    fn signoff_and_sandbox_items() {
        let c = checklist();
        let item = |id: &str| c.items.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("{id}"));
        // SB-DEVICE-SCOPE: on the Deck and the OXP3, automatic.
        for id in ["HS8", "HS9", "SO5"] {
            let i = item(id);
            assert_eq!((i.kind, i.profiles.as_slice()), (ItemKind::Auto, ["v1".to_owned()].as_slice()), "{id}");
            assert!(applies_to(i, "deck-stock") && applies_to(i, "cachyos-oxp3"), "{id}");
        }
        // DEVICE-SIGNOFF: owner-only steps are for the OXP3; the in-Steam ones are kit v2.
        for id in ["SO3", "SO8", "SO9", "SO10"] {
            assert!(!applies_to(item(id), "deck-stock") && applies_to(item(id), "cachyos-oxp3"), "{id}");
        }
        for id in ["SO11", "SO12"] {
            assert_eq!(item(id).profiles, ["v2"], "{id}");
            assert!(item(id).consent.iter().any(|f| f == "l2"), "{id}");
        }
        for id in ["SO1", "SO2", "SO4", "SO6", "SO7"] {
            assert!(applies_to(item(id), "deck-stock") && applies_to(item(id), "cachyos-oxp3"), "{id}");
        }
        // A step for the owner is never shown on the friend's stock Deck (SO12 asks for hostd's
        // unredacted log, which stays on the owner's device).
        for i in &c.items {
            let owner = i.question.contains("(owner)")
                || i.steps.iter().any(|s| s.say.starts_with("Owner:") || s.say.contains("owner notes"));
            if owner {
                assert!(!applies_to(i, "deck-stock") && applies_to(i, "cachyos-oxp3"), "{} is for the owner", i.id);
            }
        }
    }
}
