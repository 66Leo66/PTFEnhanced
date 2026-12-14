//! Isolates this host stored in the Windows display database, until the operator's layout is back.
//!
//! Windows keeps one layout per connected monitor set and re-applies it whenever the set
//! re-resolves, as when a monitor re-plugs itself going into standby. The exclusive re-assert
//! stores the isolate so that re-plug keeps it, and teardown stores the operator's layout back.
//! This journal names every set whose stored layout still keeps the operator's panels dark, so a
//! host that died first lights them the next time that set is connected. The set and relight
//! rules are pure and tested everywhere; the file and the CCD writes are Windows-only.

use crate::snapshot::{CcdTargetKey, TargetInventory};

/// The device path can identify a physical monitor after an adapter change.
struct Monitor {
    key: CcdTargetKey,
    path: String,
}

impl Monitor {
    fn matches(&self, t: &TargetInventory) -> bool {
        if self.path.is_empty() || t.monitor_device_path.is_empty() {
            self.key == t.key
        } else {
            self.path.eq_ignore_ascii_case(&t.monitor_device_path)
        }
    }
}

/// Keep an enabled monitor to return to if Windows switches to a disabled one.
#[derive(Default)]
pub struct DisabledMonitors {
    disabled: Vec<Monitor>,
    enabled: Vec<Monitor>,
}

impl DisabledMonitors {
    pub fn before_add(inv: &[TargetInventory]) -> Self {
        let mut baseline = Self::default();
        for t in inv
            .iter()
            .filter(|t| !t.ours && (t.external_physical || t.internal_panel))
        {
            let monitor = Monitor {
                key: t.key,
                path: t.monitor_device_path.clone(),
            };
            if t.active {
                baseline.enabled.push(monitor);
            } else {
                baseline.disabled.push(monitor);
            }
        }
        baseline
    }

    pub fn is_empty(&self) -> bool {
        self.disabled.is_empty()
    }

    pub fn enabled_keys(&self) -> Vec<CcdTargetKey> {
        self.enabled.iter().map(|m| m.key).collect()
    }

    pub fn contains(&self, t: &TargetInventory) -> bool {
        !t.ours && self.disabled.iter().any(|m| m.matches(t))
    }

    /// Return to a known monitor before removing the only active physical path.
    pub fn replacement(&self, inv: &[TargetInventory]) -> Option<CcdTargetKey> {
        if inv
            .iter()
            .any(|t| t.active && (t.external_physical || t.internal_panel) && !self.contains(t))
        {
            return None;
        }
        inv.iter()
            .find(|t| !t.ours && !t.active && self.enabled.iter().any(|m| m.matches(t)))
            .map(|t| t.key)
    }

    /// Only undo automatic activation when another physical display still shows the desk.
    pub fn reactivated(&self, inv: &[TargetInventory]) -> Vec<CcdTargetKey> {
        if !inv
            .iter()
            .any(|t| t.active && (t.external_physical || t.internal_panel) && !self.contains(t))
        {
            return Vec::new();
        }
        inv.iter()
            .filter(|t| t.active && self.contains(t))
            .map(|t| t.key)
            .collect()
    }
}

/// The display manager and the display event thread share one console layout.
/// Only the last virtual monitor's departure ends the group.
#[derive(Default)]
#[cfg(any(windows, test))]
struct GroupLayout {
    baseline: std::sync::Arc<DisabledMonitors>,
    attached: bool,
}

#[cfg(any(windows, test))]
impl GroupLayout {
    fn before_add(&mut self, inv: &[TargetInventory]) {
        if !inv.iter().any(|t| t.ours) {
            self.baseline = std::sync::Arc::new(DisabledMonitors::before_add(inv));
            self.attached = false;
        }
    }

    fn observe(&mut self, inv: &[TargetInventory]) -> Option<std::sync::Arc<DisabledMonitors>> {
        if inv.iter().any(|t| t.ours) {
            self.attached = true;
        } else if self.attached && inv.iter().any(|t| t.external_physical || t.internal_panel) {
            self.attached = false;
            return Some(std::mem::take(&mut self.baseline));
        }
        None
    }
}

/// A crash marker names the monitors that the host switched off. A disconnected
/// adapter or an ambiguous legacy id gives us no safe target to enable.
pub fn recovery_targets(saved: &[CcdTargetKey], inv: &[TargetInventory]) -> Vec<CcdTargetKey> {
    let mut targets = Vec::new();
    for key in saved {
        let mut matches = inv.iter().filter(|t| {
            !t.ours
                && (t.external_physical || t.internal_panel)
                && (t.key == *key || (key.adapter_luid == 0 && t.target_id == key.target_id))
        });
        if let Some(t) = matches.next()
            && matches.next().is_none()
            && !t.active
        {
            targets.push(t.key);
        }
    }
    targets
}

/// One stored isolate. Device paths are lowercased: the OS does not keep their case stable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    /// Every connected target's device path, ours included, sorted: the database's key.
    pub set: Vec<String>,
    /// The operator's panels the stored layout keeps dark.
    pub dark: Vec<String>,
}

/// The database key of the topology `inv` describes.
pub fn connected_set(inv: &[TargetInventory]) -> Vec<String> {
    let mut set: Vec<String> = inv
        .iter()
        .map(|t| t.monitor_device_path.to_lowercase())
        .collect();
    set.sort();
    set.dedup();
    set
}

/// Merge `entry` into `journal`. `false` when the journal already covered it.
pub fn record(journal: &mut Vec<Stored>, entry: Stored) -> bool {
    let Some(have) = journal.iter_mut().find(|s| s.set == entry.set) else {
        journal.push(entry);
        return true;
    };
    let before = have.dark.len();
    for d in entry.dark {
        if !have.dark.contains(&d) {
            have.dark.push(d);
        }
    }
    have.dark.len() != before
}

/// The panels to light on the topology `inv` describes: its set's journaled dark panels that are
/// connected and inactive. `None` when the journal holds no isolate for this set.
pub fn to_relight(journal: &[Stored], inv: &[TargetInventory]) -> Option<Vec<CcdTargetKey>> {
    let set = connected_set(inv);
    let stored = journal.iter().find(|s| s.set == set)?;
    Some(
        inv.iter()
            .filter(|t| !t.active && stored.dark.contains(&t.monitor_device_path.to_lowercase()))
            .map(|t| t.key)
            .collect(),
    )
}

#[cfg(target_os = "windows")]
pub use imp::{forget_if_lit, holds_connected_set, mark, repair};

#[cfg(target_os = "windows")]
pub(crate) use imp::{baseline, before_add, observe};

#[cfg(target_os = "windows")]
mod imp {
    use super::{connected_set, record, to_relight, Stored};
    use crate::snapshot::{CcdTargetKey, TargetInventory};

    use std::path::Path;
    use std::sync::{Arc, LazyLock, Mutex};

    static GROUP: LazyLock<Mutex<super::GroupLayout>> = LazyLock::new(Mutex::default);

    pub(crate) fn before_add() {
        if let Ok(inv) = crate::win_display::target_inventory_checked() {
            GROUP
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .before_add(&inv);
        }
    }

    pub(crate) fn baseline() -> Arc<super::DisabledMonitors> {
        GROUP
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .baseline
            .clone()
    }

    pub(crate) fn observe(inv: &[TargetInventory]) {
        let departed = GROUP.lock().unwrap_or_else(|e| e.into_inner()).observe(inv);
        if let Some(disabled) = departed {
            crate::win_display::keep_disabled(&disabled);
        }
    }

    fn path() -> std::path::PathBuf {
        pf_paths::config_dir().join("display-layouts-stored.json")
    }

    /// An unreadable journal reads as empty: there is nothing left to repair from.
    fn read(p: &Path) -> Vec<Stored> {
        let Ok(bytes) = std::fs::read(p) else {
            return Vec::new();
        };
        serde_json::from_slice::<Vec<(Vec<String>, Vec<String>)>>(&bytes)
            .unwrap_or_default()
            .into_iter()
            .map(|(set, dark)| Stored { set, dark })
            .collect()
    }

    fn write(p: &Path, journal: &[Stored]) -> bool {
        if journal.is_empty() {
            return std::fs::remove_file(p).is_ok() || !p.exists();
        }
        if let Some(dir) = p.parent() {
            let _ = pf_paths::create_private_dir(dir);
        }
        let rows: Vec<(&[String], &[String])> = journal
            .iter()
            .map(|s| (s.set.as_slice(), s.dark.as_slice()))
            .collect();
        match std::fs::write(p, serde_json::to_vec_pretty(&rows).unwrap_or_default()) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(error = %e, "stored-layout journal not written");
                false
            }
        }
    }

    /// Journal that an isolate about to be stored for the set `inv` describes keeps `darkened`
    /// dark. `false` when nothing was journaled: the caller must not store the isolate then.
    pub fn mark(inv: &[TargetInventory], darkened: &[CcdTargetKey]) -> bool {
        let dark: Vec<String> = inv
            .iter()
            .filter(|t| !t.ours && darkened.contains(&t.key))
            .map(|t| t.monitor_device_path.to_lowercase())
            .collect();
        if dark.is_empty() {
            return false;
        }
        let mut journal = read(&path());
        let entry = Stored {
            set: connected_set(inv),
            dark,
        };
        !record(&mut journal, entry) || write(&path(), &journal)
    }

    /// Whether the journal holds an isolate stored for the connected set.
    pub fn holds_connected_set() -> bool {
        let journal = read(&path());
        !journal.is_empty()
            && to_relight(&journal, &crate::win_display::target_inventory()).is_some()
    }

    /// Drop the connected set's entry once every panel it darkened is lit: then the layout
    /// Windows stores for the set is no longer the isolate.
    pub fn forget_if_lit() {
        let mut journal = read(&path());
        let inv = crate::win_display::target_inventory();
        if to_relight(&journal, &inv).is_none_or(|dark| !dark.is_empty()) {
            return;
        }
        let set = connected_set(&inv);
        journal.retain(|s| s.set != set);
        write(&path(), &journal);
    }

    /// The display manager calls this after activation, before it saves the layout.
    pub fn repair() {
        let disabled = baseline();
        crate::win_display::keep_disabled(&disabled);
        let journal = read(&path());
        if journal.is_empty() {
            return;
        }
        let inv = crate::win_display::target_inventory();
        let Some(mut keys) = to_relight(&journal, &inv) else {
            return;
        };
        if !disabled.enabled.is_empty() {
            keys.retain(|key| !inv.iter().any(|t| t.key == *key && disabled.contains(t)));
        }
        if !keys.is_empty() {
            let lit = keys
                .iter()
                .filter(|k| crate::win_display::activate_path(**k, true))
                .count();
            tracing::info!(
                dark = keys.len(),
                lit,
                "stored-isolate repair: this monitor set came up dark from an isolate a previous \
                 host stored; lit its panels"
            );
        }
        forget_if_lit();
    }

    /// A journal a dead host wrote is what the next host reads back; an empty one is no file.
    #[test]
    fn the_journal_survives_a_round_trip_through_its_file() {
        // Its own dir: `write` hardens the parent, which must not be the shared temp root.
        let dir = std::env::temp_dir().join(format!("pf-layout-db-{}", std::process::id()));
        let p = dir.join("roundtrip.json");
        let journal = vec![Stored {
            set: vec!["a".into(), "b".into()],
            dark: vec!["a".into()],
        }];
        assert!(write(&p, &journal));
        assert_eq!(read(&p), journal);
        assert!(write(&p, &[]));
        assert!(!p.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: u32, path: &str, active: bool, ours: bool) -> TargetInventory {
        TargetInventory {
            key: CcdTargetKey::new(0x1f, id),
            target_id: id,
            active,
            external_physical: !ours,
            internal_panel: false,
            tech: if ours { "punktfunk-virtual" } else { "HDMI" },
            friendly: String::new(),
            monitor_device_path: path.into(),
            ours,
            gdi_name: String::new(),
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            refresh_mhz: 0,
            primary: false,
            hdr: None,
            wcg: None,
            sdr_white_level: None,
            source_id: 0,
            source_adapter_luid: 0,
        }
    }

    const ASUS: &str = r"\\?\DISPLAY#AUSAA02#5&1332526&0&UID4352#{guid}";
    const OURS: &str = r"\\?\DISPLAY#PNK0000#5&1234abcd&0&UID259#{guid}";

    #[test]
    fn only_last_departure_restores_the_pre_add_layout() {
        let mut group = GroupLayout::default();
        let mut a = t(1, ASUS, false, false);
        let b = t(2, "second", true, false);
        let v = t(259, OURS, true, true);
        group.before_add(&[a.clone(), b.clone()]);
        a.active = true;
        group.before_add(&[a.clone(), b.clone(), v.clone()]);
        assert!(group.observe(&[a.clone(), b.clone(), v]).is_none());
        assert!(group.observe(&[]).is_none());
        let inv = [a.clone(), b];
        let saved = group.observe(&inv).unwrap();
        assert_eq!(saved.reactivated(&inv), [a.key]);
        assert!(group.observe(&inv).is_none());
    }

    #[test]
    fn recovery_only_enables_a_saved_physical_target() {
        let a = t(1, ASUS, false, false);
        let mut b = t(1, "second", false, false);
        b.key.adapter_luid += 1;
        let v = t(259, OURS, true, true);
        let saved = [b.key, v.key];
        let legacy = [CcdTargetKey::new(0, 1)];
        let inv = [a, b.clone(), v];
        assert_eq!(recovery_targets(&saved, &inv), [b.key]);
        assert!(recovery_targets(&legacy, &inv).is_empty());
        assert!(recovery_targets(&saved, &inv[..1]).is_empty());
        assert_eq!(recovery_targets(&legacy, &inv[1..]), [b.key]);
        b.active = true;
        assert!(recovery_targets(&saved, &[b]).is_empty());
    }

    #[test]
    fn only_the_monitor_disabled_before_add_is_restored_to_off() {
        let mut a = t(1, ASUS, false, false);
        let mut b = t(2, "second", true, false);
        let virtual_display = t(259, OURS, true, true);
        let disabled = DisabledMonitors::before_add(&[a.clone(), b.clone()]);
        a.active = true;
        assert_eq!(
            disabled.reactivated(&[a.clone(), b.clone(), virtual_display.clone()]),
            [a.key]
        );
        a.key = CcdTargetKey::new(42, 5);
        a.monitor_device_path.make_ascii_lowercase();
        assert_eq!(disabled.reactivated(&[a.clone(), b.clone()]), [a.key]);
        assert_eq!(disabled.replacement(&[a.clone(), b.clone()]), None);
        b.active = false;
        b.key = CcdTargetKey::new(42, 6);
        assert_eq!(disabled.replacement(&[a.clone(), b.clone()]), Some(b.key));
        assert_eq!(disabled.replacement(&[a.clone()]), None);
        assert!(disabled.reactivated(&[a, b, virtual_display]).is_empty());
        assert!(!disabled.contains(&t(1, "replacement", true, false)));
    }

    fn stored(dark: &[&str]) -> Stored {
        Stored {
            set: connected_set(&[t(1, ASUS, false, false), t(259, OURS, true, true)]),
            dark: dark.iter().map(|d| d.to_lowercase()).collect(),
        }
    }

    /// The key survives the OS changing a path's case or the query's order.
    #[test]
    fn the_set_ignores_case_and_order() {
        let a = connected_set(&[t(1, ASUS, true, false), t(259, OURS, true, true)]);
        let b = connected_set(&[
            t(259, &OURS.to_uppercase(), true, true),
            t(1, &ASUS.to_lowercase(), false, false),
        ]);
        assert_eq!(a, b);
    }

    /// Every re-assert round marks again; only a new panel is a new journal.
    #[test]
    fn recording_the_same_isolate_twice_changes_nothing() {
        let mut journal = Vec::new();
        assert!(record(&mut journal, stored(&[ASUS])));
        assert!(!record(&mut journal, stored(&[ASUS])));
        assert_eq!(journal.len(), 1);
    }

    /// After a host died: the set comes back with the panel dark, and only that panel lights.
    #[test]
    fn a_stored_set_relights_its_dark_panel() {
        let journal = vec![stored(&[ASUS])];
        let inv = [t(1, ASUS, false, false), t(259, OURS, true, true)];
        assert_eq!(
            to_relight(&journal, &inv),
            Some(vec![CcdTargetKey::new(0x1f, 1)])
        );
    }

    /// The set came up lit: Windows applied another layout, nothing to light.
    #[test]
    fn a_lit_panel_needs_no_light() {
        let journal = vec![stored(&[ASUS])];
        let inv = [t(1, ASUS, true, false), t(259, OURS, true, true)];
        assert_eq!(to_relight(&journal, &inv), Some(vec![]));
    }

    /// A different connected set is a different database key: leave it alone.
    #[test]
    fn another_set_is_not_repaired() {
        let journal = vec![stored(&[ASUS])];
        let tv = r"\\?\DISPLAY#GSM83CD#5&367fb4cb&0&UID4353#{guid}";
        let inv = [
            t(1, ASUS, false, false),
            t(2, tv, false, false),
            t(259, OURS, true, true),
        ];
        assert_eq!(to_relight(&journal, &inv), None);
    }
}
