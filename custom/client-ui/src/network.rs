//! Route details and next steps from the selected endpoint and the last stream sample.

use crate::{theme, AppUiState, Lang, StreamConnectStage, StreamHudTelemetry};
use egui::{RichText, Ui};
use pf_custom_client_core::{
    format_bytes, format_rate, EasyTierNetworkTelemetry as Mesh, EasyTierPeerInfo as Peer,
    HostAddress,
};
use pf_l10n::client as m;
use std::time::{Duration, Instant};

pub(crate) fn path_label(lang: Lang, direct: Option<bool>) -> &'static str {
    lang.message(match direct {
        Some(true) => m::enhanced_path_peer,
        Some(false) => m::enhanced_path_relay,
        None => m::enhanced_path_unknown,
    })
}

pub(crate) struct Path {
    pub address: HostAddress,
    mtu: Option<u16>,
    mesh: Option<Mesh>,
    last_refresh: Option<Instant>,
}

impl Path {
    pub fn new(address: HostAddress, mtu: Option<u16>) -> Self {
        Self {
            address,
            mtu,
            mesh: None,
            last_refresh: None,
        }
    }

    pub fn refresh(&mut self, get: &dyn Fn(&str) -> Option<Mesh>) {
        let HostAddress::EasyTier { et_net_id, .. } = &self.address else {
            return;
        };
        if self
            .last_refresh
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
        {
            self.mesh = get(et_net_id);
            self.last_refresh = Some(Instant::now());
        }
    }

    fn destination(&self) -> Option<&Peer> {
        let HostAddress::EasyTier { et_ip, .. } = &self.address else {
            return None;
        };
        self.mesh
            .as_ref()?
            .peers
            .iter()
            .find(|p| p.mesh_ipv4.as_ref() == Some(et_ip))
    }

    fn label(&self, lang: Lang) -> String {
        let endpoint = self.address.endpoint_display();
        match self.mtu {
            Some(mtu) => {
                let kind = path_label(lang, self.destination().map(|p| p.is_p2p));
                format!("EasyTier · {kind} · {endpoint} · MTU {mtu}")
            }
            None => format!("{} · {endpoint}", lang.message(m::enhanced_path_direct)),
        }
    }

    fn mesh_problem(&self, lang: Lang) -> Option<&'static str> {
        let tel = self.mesh.as_ref()?;
        Some(lang.message(if tel.local_ipv4.is_none() {
            m::enhanced_path_no_network
        } else if tel.peers.is_empty() {
            m::enhanced_path_offline
        } else if self.destination().is_none() {
            m::enhanced_path_no_peer
        } else if tel.latest_error.is_some() {
            m::enhanced_path_error
        } else {
            return None;
        }))
    }

    pub fn advice(
        &self,
        lang: Lang,
        stage: Option<StreamConnectStage>,
        t: &StreamHudTelemetry,
    ) -> &'static str {
        if let Some(problem) = self.mesh_problem(lang) {
            return problem;
        }
        lang.message(if stage == Some(StreamConnectStage::WaitingFirstFrame) {
            if t.bitrate_mbps > 0.0 || t.fps > 0 {
                m::enhanced_path_check_display
            } else if self.address.is_easytier() {
                m::enhanced_path_check_mtu
            } else {
                m::enhanced_path_check_video
            }
        } else if t.loss_pct >= 2.0 {
            m::enhanced_path_loss
        } else if self.destination().is_some_and(|p| !p.is_p2p) {
            m::enhanced_path_check_relay
        } else {
            m::enhanced_path_check_host
        })
    }

    pub fn access_failure(&self, lang: Lang, reason: &str) -> String {
        let advice = self.advice(
            lang,
            Some(StreamConnectStage::EstablishingSession),
            &Default::default(),
        );
        format!("{reason}\n{}\n{advice}", self.label(lang))
    }
}

impl AppUiState {
    /// Mark the interruption and read the last route sample before the shell ends the session.
    pub fn stream_failure(&mut self, reason: &str) -> String {
        self.note_stream_interruption();
        let Some(path) = self.connection.path() else {
            return reason.to_owned();
        };
        let lang = self.active_lang;
        let t = &self.overlay.telemetry;
        let stage = self.overlay.connecting_stage;
        let stage_label = match stage {
            Some(s) => {
                let seconds = self
                    .overlay
                    .stage_started_at
                    .map_or(0, |at| at.elapsed().as_secs());
                lang.message(|| m::enhanced_path_after(s.label(lang), seconds.to_string()))
            }
            None => lang.message(m::enhanced_path_last).into(),
        };
        let sample = format!(
            "RTT {} ms · {:.1} Mbps · {} FPS · {} {:.1}%",
            t.rtt_ms,
            t.bitrate_mbps,
            t.fps,
            lang.message(m::speedtest_loss),
            t.loss_pct
        );
        let mut lines = vec![reason.to_string(), path.label(lang), stage_label];
        if t.rtt_ms > 0 || t.bitrate_mbps > 0.0 || t.fps > 0 || t.loss_pct > 0.0 {
            lines.push(sample);
        }
        lines.push(path.advice(lang, stage, t).into());
        lines.join("\n")
    }
}

fn detail(ui: &mut Ui, text: impl Into<String>) {
    ui.add(
        egui::Label::new(
            RichText::new(text.into())
                .size(12.5)
                .color(theme::TEXT_MUTED),
        )
        .wrap(),
    );
}

fn peer_row(ui: &mut Ui, lang: Lang, peer: &Peer) {
    let kind = if peer.is_public_server {
        lang.message(m::enhanced_path_public)
    } else {
        path_label(lang, Some(peer.is_p2p))
    };
    let title = format!(
        "{} · {}",
        peer.hostname,
        peer.mesh_ipv4.as_deref().unwrap_or(kind)
    );
    ui.add(egui::Label::new(RichText::new(title).strong().size(13.0)).wrap());
    detail(
        ui,
        format!(
            "#{} · {kind} · {} · {} {}",
            peer.peer_id,
            peer.tunnel_proto,
            lang.message(m::enhanced_path_cost),
            peer.cost
        ),
    );
    let mut values = vec![format!("NAT {}", peer.nat_type)];
    if let Some(ms) = peer.latency_ms {
        values.push(format!("{ms:.1} ms"));
    }
    if let Some(loss) = peer.loss_rate {
        values.push(format!(
            "{} {:.1}%",
            lang.message(m::speedtest_loss),
            loss * 100.0
        ));
    }
    if !peer.version.is_empty() {
        values.push(peer.version.clone());
    }
    detail(ui, values.join(" · "));
    if peer.rx_bytes != 0 || peer.tx_bytes != 0 {
        detail(
            ui,
            format!(
                "↓ {} · ↑ {}",
                format_bytes(peer.rx_bytes),
                format_bytes(peer.tx_bytes)
            ),
        );
    }
}

pub(crate) fn sidebar(ui: &mut Ui, state: &AppUiState) {
    let Some(path) = state.connection.path() else {
        return;
    };
    let lang = state.active_lang;
    egui::CollapsingHeader::new(lang.message(m::enhanced_path_details))
        .id_salt("connection_details")
        .show(ui, |ui| {
            detail(ui, path.label(lang));
            let t = &state.overlay.telemetry;
            detail(
                ui,
                format!(
                    "{} {:.1}% · {} {} · {} · {:.1} ms",
                    lang.message(m::enhanced_recap_frame_loss),
                    t.loss_pct,
                    lang.message(m::enhanced_recap_fec),
                    t.fec_repaired,
                    t.codec,
                    t.decode_ms
                ),
            );
            let Some(mesh) = path.mesh.as_ref() else {
                return;
            };
            ui.label(RichText::new(lang.message(m::enhanced_path_local)).strong());
            detail(
                ui,
                format!(
                    "{} · {} · NAT {}",
                    mesh.local_hostname,
                    mesh.local_ipv4.as_deref().unwrap_or("—"),
                    mesh.local_nat_type
                ),
            );
            detail(
                ui,
                format!(
                    "↓ {} · ↑ {}",
                    format_rate(mesh.rx_bytes_per_sec),
                    format_rate(mesh.tx_bytes_per_sec)
                ),
            );
            detail(
                ui,
                format!(
                    "{} {} · KCP {} · QUIC {}",
                    lang.message(m::enhanced_path_forwards),
                    mesh.active_port_forwards,
                    mesh.kcp_active_sessions,
                    mesh.quic_active_sessions
                ),
            );
            if let Some(problem) = path.mesh_problem(lang) {
                ui.add(egui::Label::new(RichText::new(problem).color(theme::WARNING_FG)).wrap());
            }
            let target = path.destination();
            if let Some(peer) = target {
                ui.separator();
                ui.label(RichText::new(lang.message(m::enhanced_path_destination)).strong());
                peer_row(ui, lang, peer);
            }
            if mesh.peers.len() > usize::from(target.is_some()) {
                egui::CollapsingHeader::new(lang.message(m::enhanced_path_links))
                    .id_salt("other_peers")
                    .show(ui, |ui| {
                        for peer in &mesh.peers {
                            if target.is_none_or(|p| p.peer_id != peer.peer_id) {
                                peer_row(ui, lang, peer);
                                ui.add_space(6.0);
                            }
                        }
                    });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_selected_peer_describes_the_stream() {
        let mut path = Path::new(
            HostAddress::EasyTier {
                id: "et".into(),
                label: None,
                et_net_id: "mesh".into(),
                et_ip: "10.1.0.4".into(),
                port: 9777,
            },
            Some(1240),
        );
        let mut mesh = Mesh {
            local_ipv4: Some("10.1.0.3".into()),
            peers: vec![Peer {
                mesh_ipv4: Some("10.1.0.2".into()),
                is_p2p: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        path.refresh(&|_| Some(mesh.clone()));
        assert_eq!(
            path.mesh_problem(Lang::En),
            Some(m::enhanced_path_no_peer())
        );
        mesh.peers.push(Peer {
            mesh_ipv4: Some("10.1.0.4".into()),
            cost: 2,
            ..Default::default()
        });
        path.mesh = Some(mesh);
        assert!(path.label(Lang::En).contains("Relayed"));
        let mut t = StreamHudTelemetry::default();
        let waiting = Some(StreamConnectStage::WaitingFirstFrame);
        assert_eq!(
            path.advice(Lang::En, None, &t),
            m::enhanced_path_check_relay()
        );
        assert_eq!(
            path.advice(Lang::En, waiting, &t),
            m::enhanced_path_check_mtu()
        );
        t.bitrate_mbps = 10.0;
        assert_eq!(
            path.advice(Lang::En, waiting, &t),
            m::enhanced_path_check_display()
        );
        t.loss_pct = 8.0;
        assert_eq!(path.advice(Lang::En, None, &t), m::enhanced_path_loss());
        path.mesh.as_mut().unwrap().latest_error = Some("private configuration".into());
        assert!(!path
            .access_failure(Lang::En, "timeout")
            .contains("private configuration"));
    }
}
