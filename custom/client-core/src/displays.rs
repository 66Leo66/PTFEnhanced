//! A device reads the monitor list through the same authenticated stream endpoint it dials.

use crate::DisplayModePref;
pub use pf_client_core::display_targets::Target;
use pf_client_core::display_targets::Targets;
use punktfunk_core::client::mgmt;
use punktfunk_core::quic::v2::hello::ScreenWish;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayError {
    PairFirst,
    Locked,
    Unreachable,
}

/// Physical connectors offered by the host. Disabled and busy heads stay visible.
#[derive(Debug, Clone, Default)]
pub struct Displays(Vec<Target>);

impl Displays {
    pub fn fetch(
        host: &str,
        port: u16,
        identity: (&str, &str),
        pin: [u8; 32],
    ) -> Result<Self, DisplayError> {
        let request = mgmt::Request {
            method: "GET",
            path: "/api/v1/display/targets",
            content_type: None,
            body: &[],
        };
        let reply = mgmt::request(
            host,
            port,
            identity,
            Some(pin),
            Duration::from_secs(5),
            &request,
        )
        .map_err(|error| {
            tracing::warn!(%error, "host display query did not complete");
            DisplayError::Unreachable
        })?;
        match reply.status {
            200 => Self::parse(&reply.body),
            401 => Err(DisplayError::PairFirst),
            403 => Err(DisplayError::Locked),
            _ => Err(DisplayError::Unreachable),
        }
    }

    pub fn parse(body: &[u8]) -> Result<Self, DisplayError> {
        let reply: Targets = serde_json::from_slice(body).map_err(|_| DisplayError::Unreachable)?;
        if reply.locked || !reply.may_choose {
            return Err(DisplayError::Locked);
        }
        // The host excludes managed heads. A connector must also survive the wire
        // parser unchanged, or the host can interpret the request as its own screen.
        let mut monitors: Vec<Target> = Vec::new();
        for mut target in reply.targets {
            let id = target.id.as_str();
            if target.connector.as_deref() != Some(id)
                || id.trim() != id
                || ["own", "auto", "primary"]
                    .iter()
                    .any(|v| v.eq_ignore_ascii_case(id))
                || ScreenWish::parse(&format!("monitor:{id}")).is_none()
                || monitors.iter().any(|m| m.id.eq_ignore_ascii_case(id))
            {
                continue;
            }
            if let Some(mode) = target.mode.as_deref() {
                let size = mode.split('@').next().unwrap_or_default();
                if let Some((width, height)) = size.split_once('x') {
                    target.enabled &= width != "0" && height != "0";
                }
            }
            monitors.push(target);
        }
        monitors.sort_by_key(|t| !t.primary);
        Ok(Self(monitors))
    }

    pub fn monitors(&self) -> &[Target] {
        &self.0
    }

    /// Resolve the saved connector once per session. A named monitor never
    /// falls through to another monitor or a new virtual desktop.
    pub fn resolve(&self, pref: &DisplayModePref) -> Option<DisplayModePref> {
        let DisplayModePref::ExistingMonitor { connector } = pref else {
            return (pref == &DisplayModePref::VirtualExclusive).then(|| pref.clone());
        };
        let wanted = connector.as_deref().map(str::trim).filter(|v| {
            !v.is_empty() && !v.eq_ignore_ascii_case("auto") && !v.eq_ignore_ascii_case("primary")
        });
        let target = match wanted {
            Some(id) => self.0.iter().find(|t| t.id.eq_ignore_ascii_case(id)),
            None => self
                .0
                .iter()
                .find(|t| t.primary)
                .or_else(|| self.0.iter().find(|t| t.enabled && t.in_use_by.is_none())),
        }?;
        if !target.enabled || target.in_use_by.is_some() {
            return None;
        }
        Some(DisplayModePref::ExistingMonitor {
            connector: Some(target.id.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn existing(id: Option<&str>) -> DisplayModePref {
        DisplayModePref::ExistingMonitor {
            connector: id.map(str::to_owned),
        }
    }

    #[test]
    fn pick_only_a_current_available_connector() {
        let screens = Displays::parse(
            br#"{"targets":[
            {"id":"own","label":"Own screen"},
            {"id":"target-5","connector":"target-5","mode":"0x0"},
            {"id":"target-4","connector":"target-4","enabled":false},
            {"id":"HDMI-1","connector":"HDMI-1","in_use_by":"Laptop"},
            {"id":"DP-2","connector":"DP-2","label":"Desk"},
            {"id":"DP-1","connector":"DP-1","primary":true,"label":"Desk"},
            {"id":"dp-2","connector":"dp-2"},
            {"id":"auto","connector":"auto"},
            {"id":"bad","connector":"bad-name"},
            {"id":"broken\n","connector":"broken\n"}
        ]}"#,
        )
        .unwrap();
        assert_eq!(screens.monitors().len(), 5);
        for id in [None, Some("auto"), Some("primary")] {
            assert_eq!(screens.resolve(&existing(id)), Some(existing(Some("DP-1"))));
        }
        for id in [
            "DP-3", "HDMI-1", "target-4", "target-5", "Desk", "own", "bad",
        ] {
            assert_eq!(screens.resolve(&existing(Some(id))), None);
        }
        let pick = screens.resolve(&existing(Some("dp-2"))).unwrap();
        assert_eq!(pick.to_host_screen_wish(), "monitor:DP-2");
        assert_eq!(screens.resolve(&DisplayModePref::AskEachTime), None);
        assert_eq!(Displays::default().resolve(&existing(None)), None);
    }

    #[test]
    fn a_busy_primary_does_not_silently_open_another_screen() {
        let screens = Displays::parse(
            br#"{"targets":[
                {"id":"DP-1","connector":"DP-1","primary":true,"in_use_by":"Laptop"},
                {"id":"DP-2","connector":"DP-2"}
            ]}"#,
        )
        .unwrap();
        assert_eq!(screens.resolve(&existing(None)), None);
        assert_eq!(
            screens.resolve(&existing(Some("DP-2"))),
            Some(existing(Some("DP-2")))
        );
    }

    #[test]
    fn windows_connector_survives_storage_and_the_hello() {
        let screens = Displays::parse(
            br#"{"targets":[{"id":"\\\\.\\DISPLAY3","connector":"\\\\.\\DISPLAY3"}]}"#,
        )
        .unwrap();
        let pick = screens.resolve(&existing(None)).unwrap();
        let stored = serde_json::to_string(&pick).unwrap();
        assert_eq!(
            serde_json::from_str::<DisplayModePref>(&stored).unwrap(),
            pick
        );
        assert_eq!(
            ScreenWish::parse(&pick.to_host_screen_wish()),
            Some(ScreenWish::Monitor(r"\\.\DISPLAY3".into()))
        );
        let ask = DisplayModePref::AskEachTime;
        assert_eq!(
            serde_json::from_str::<DisplayModePref>(&serde_json::to_string(&ask).unwrap()).unwrap(),
            ask
        );
    }

    #[test]
    fn a_host_can_lock_the_screen_or_withhold_the_grant() {
        for body in [r#"{"locked":true}"#, r#"{"may_choose":false}"#] {
            assert_eq!(
                Displays::parse(body.as_bytes()).unwrap_err(),
                DisplayError::Locked
            );
        }
        assert_eq!(
            Displays::parse(b"invalid").unwrap_err(),
            DisplayError::Unreachable
        );
    }
}
