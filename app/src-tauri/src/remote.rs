//! The Tauri commands of the web remote (`jq_backend::remote`).

use tauri::State;

pub use jq_backend::remote::*;

use crate::error::Error;
use protocol::Role;

/// The server and the devices (later changes come as `remote` events).
#[tauri::command]
pub fn get_remote(registry: State<'_, Registry>) -> RemoteStatus {
    registry.status()
}

/// Lets a device in as `role` ("view" or "control"), or changes its role.
/// Allowed in show mode too: it is part of operating, not of editing.
#[tauri::command]
pub fn set_remote_client(registry: State<'_, Registry>, id: String, role: Role) -> Result<(), Error> {
    registry.set_role(&id, role)
}

/// Gives a device keys of its own, or (`null`) the host's again.
#[tauri::command]
pub fn set_remote_keys(
    registry: State<'_, Registry>,
    id: String,
    keys: Option<Vec<jq_core::keys::KeyBinding>>,
) -> Result<(), Error> {
    registry.set_keys(&id, keys)
}

/// Lets a device preview cues on itself, or no longer (who may, can also
/// keep the sound of the show's files).
#[tauri::command]
pub fn set_remote_preview(registry: State<'_, Registry>, id: String, allowed: bool) -> Result<(), Error> {
    registry.set_preview(&id, allowed)
}

/// Removes a device, or turns its request down.
#[tauri::command]
pub fn remove_remote_client(registry: State<'_, Registry>, id: String) -> Result<(), Error> {
    registry.remove(&id)
}

/// The addresses of this machine's network interfaces (IPv4, up, not
/// loopback) at the port the server listens on; none while it is off.
#[tauri::command]
pub async fn remote_info(registry: State<'_, Registry>) -> Result<Vec<RemoteAddress>, Error> {
    let Some(port) = registry.status().listening else { return Ok(Vec::new()) };
    tauri::async_runtime::spawn_blocking(move || addresses(port))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}
