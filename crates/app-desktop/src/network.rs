//! Annonce du PC sur le réseau local : l'app le retrouve même si son adresse a changé.

use crate::state::AppState;
use core_protocol::packet::MDNS_SERVICE_TYPE;
use mdns_sd::{ServiceDaemon, ServiceInfo};
use tracing::info;

pub fn start_mdns_broadcaster(state: &AppState) -> Result<ServiceDaemon, anyhow::Error> {
    let id = state.identity.short_id();
    // Un nom d'hôte à nous : celui du système peut déjà être annoncé par un autre service.
    let host: String = id.bytes().map(|b| format!("{b:02x}")).collect();
    let service = ServiceInfo::new(
        MDNS_SERVICE_TYPE,
        &format!("OpenCam {}", &host[..12]),
        &format!("opencam-{}.local.", &host[..12]),
        "",
        state.server_web_port,
        &[("id", id), ("name", state.pc_name.as_str())][..],
    )?
    .enable_addr_auto();

    let daemon = ServiceDaemon::new()?;
    daemon.register(service)?;
    *state.is_mdns_active.lock().unwrap() = true;
    info!("PC annoncé sur le réseau local, port {}", state.server_web_port);
    Ok(daemon)
}
