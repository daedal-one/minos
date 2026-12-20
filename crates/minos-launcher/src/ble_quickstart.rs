//! BlueZ D-Bus (`org.bluez`) BLE GATT Quick-Start scanner and joiner for offline MinOS laptops.
//!
//! Works seamlessly before Wi-Fi is configured:
//! 1. Scans nearby BLE peripherals advertising UXP service `a3e9827e-0991-4764-acbe-9d85060a369b`.
//! 2. Reads `0992` (`CHAR_BEACON_INFO`) and feeds active Pairing Mode hosts into `uxp-agent`
//!    (`submit_pairing_candidate` with `medium: "ble"`).
//! 3. On Pair: exchanges pure-PQ `ML-KEM-768` chunks over `0993`/`0994`, displays the 6-digit
//!    SAS code, receives the `AES-256-GCM`-encrypted Wi-Fi credentials + `uxp-enrol:` invite +
//!    owner profile upon approval on the Mac, auto-connects Wi-Fi via `nmcli`, and completes
//!    full QUIC fabric enrolment.

use crate::firstboot_net::{connect_wifi_network, query_network_summary};
use crate::uxp_identity::{
    IdentityError, PairingCandidate, join_via_agent_socket, quick_start_accept_kem_via_socket,
    quick_start_begin_via_socket, quick_start_cancel_via_socket,
    quick_start_open_bootstrap_via_socket, sanitize_mirrored_real_name,
    sanitize_mirrored_username, submit_pairing_candidate_via_socket,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BLE_QUICKSTART_SERVICE_UUID: &str = "a3e9827e-0991-4764-acbe-9d85060a369b";
pub const BLE_CHAR_BEACON_INFO_UUID: &str = "a3e9827e-0992-4764-acbe-9d85060a369b";
pub const BLE_CHAR_KEM_REQUEST_UUID: &str = "a3e9827e-0993-4764-acbe-9d85060a369b";
pub const BLE_CHAR_TRANSFER_UUID: &str = "a3e9827e-0994-4764-acbe-9d85060a369b";

const GATT_STAGE_KEM_REPLY: u8 = 1;
const GATT_STAGE_BOOTSTRAP: u8 = 2;
const GATT_CHUNK_MAGIC: [u8; 2] = *b"UQ";
const GATT_MAX_CHUNKS: u8 = 32;

#[derive(Debug, Clone, Deserialize)]
struct BleBeaconWire {
    v: u8,
    pair: bool,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    fab: Option<String>,
    #[serde(default)]
    exp: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct BleOwnerProfileHint {
    pub username: Option<String>,
    pub real_name: Option<String>,
}

static BLE_DEVICE_PATHS: LazyLock<Mutex<HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static BLE_BEACON_CACHE: LazyLock<Mutex<HashMap<String, (Option<PairingCandidate>, Instant)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static LATEST_BLE_OWNER_HINT: LazyLock<Mutex<Option<BleOwnerProfileHint>>> =
    LazyLock::new(|| Mutex::new(None));

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn take_latest_ble_owner_hint() -> Option<BleOwnerProfileHint> {
    LATEST_BLE_OWNER_HINT.lock().ok().and_then(|mut g| g.take())
}

fn store_ble_owner_hint(owner_user: Option<&str>, owner_full_name: Option<&str>) {
    let username = owner_user.and_then(sanitize_mirrored_username);
    let real_name = owner_full_name.and_then(sanitize_mirrored_real_name);
    if username.is_some() || real_name.is_some() {
        if let Ok(mut g) = LATEST_BLE_OWNER_HINT.lock() {
            *g = Some(BleOwnerProfileHint {
                username,
                real_name,
            });
        }
    }
}

pub fn parse_ble_beacon_candidate(raw_json: &[u8], now: u64) -> Option<PairingCandidate> {
    let parsed: BleBeaconWire = serde_json::from_slice(raw_json).ok()?;
    if parsed.v != 1 || !parsed.pair {
        return None;
    }
    let device_id = parsed.id?.trim().to_string();
    let rest = device_id.strip_prefix("d-")?;
    if rest.len() != 26 || !rest.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7')) {
        return None;
    }
    let expires_at = parsed.exp.unwrap_or(now + 60);
    if expires_at <= now {
        return None;
    }
    let device_name = parsed
        .name
        .map(|s| {
            s.trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(48)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Nearby UXP Device".into());
    let fabric_id = parsed.fab.unwrap_or_default();

    Some(PairingCandidate {
        device_id,
        device_name,
        fabric_id,
        role: "invite".into(),
        medium: "ble".into(),
        invite_uri: None,
        endpoints: Vec::new(),
        last_seen: now,
        expires_at,
    })
}

pub fn parse_gatt_chunk_total(chunk: &[u8], expected_tag: u8) -> Result<u8, String> {
    if chunk.len() <= 5 || chunk[0..2] != GATT_CHUNK_MAGIC {
        return Err("Invalid Bluetooth Quick-Start frame header.".into());
    }
    if chunk[2] != expected_tag {
        return Err("Bluetooth Quick-Start session tag mismatch.".into());
    }
    let total = chunk[4];
    if total == 0 || total > GATT_MAX_CHUNKS {
        return Err(format!("Invalid Bluetooth Quick-Start chunk count ({total})."));
    }
    Ok(total)
}

#[cfg(unix)]
mod bluez {
    use super::*;
    use zbus::{Array, Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Str, Type, Variant};

    type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedVariant>>>;

    async fn system_bus() -> Result<Connection, String> {
        if !Path::new("/run/dbus/system_bus_socket").exists()
            && std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_none()
        {
            return Err("system D-Bus unavailable".into());
        }
        Connection::system()
            .await
            .map_err(|e| format!("D-Bus system connection failed: {e}"))
    }

    async fn get_managed_objects(conn: &Connection) -> Result<ManagedObjects, String> {
        let msg = conn
            .call_method(
                Some("org.bluez"),
                "/",
                Some("org.freedesktop.DBus.ObjectManager"),
                "GetManagedObjects",
                &(),
            )
            .await
            .map_err(|e| format!("BlueZ GetManagedObjects failed: {e}"))?;
        msg.body()
            .deserialize::<ManagedObjects>()
            .map_err(|e| format!("BlueZ ObjectManager decode failed: {e}"))
    }

    fn prop_bool(props: &HashMap<String, OwnedVariant>, key: &str) -> Option<bool> {
        props
            .get(key)
            .and_then(|v| bool::try_from(v.clone()).ok())
    }

    fn prop_string(props: &HashMap<String, OwnedVariant>, key: &str) -> Option<String> {
        props
            .get(key)
            .and_then(|v| String::try_from(v.clone()).ok())
    }

    fn prop_string_vec(props: &HashMap<String, OwnedVariant>, key: &str) -> Vec<String> {
        props
            .get(key)
            .and_then(|v| Vec::<String>::try_from(v.clone()).ok())
            .unwrap_or_default()
    }

    async fn ensure_adapter_discovering(
        conn: &Connection,
        objects: &ManagedObjects,
    ) -> Option<String> {
        let (adapter_path, adapter_ifaces) = objects
            .iter()
            .find(|(_, ifaces)| ifaces.contains_key("org.bluez.Adapter1"))?;
        let adapter_str = adapter_path.as_str().to_string();

        if let Some(props) = adapter_ifaces.get("org.bluez.Adapter1") {
            if prop_bool(props, "Powered") == Some(false) {
                let _ = conn
                    .call_method(
                        Some("org.bluez"),
                        adapter_str.as_str(),
                        Some("org.freedesktop.DBus.Properties"),
                        "Set",
                        &("org.bluez.Adapter1", "Powered", Variant::from(true)),
                    )
                    .await;
            }
            if prop_bool(props, "Discovering") != Some(true) {
                let mut filter: HashMap<&str, Variant<'_>> = HashMap::new();
                filter.insert("Transport", Variant::from("le"));
                let mut uuids = Array::new(Str::SIGNATURE);
                let _ = uuids.append(Variant::from(BLE_QUICKSTART_SERVICE_UUID));
                filter.insert("UUIDs", Variant::Array(uuids));
                filter.insert("DuplicateData", Variant::from(true));

                let _ = conn
                    .call_method(
                        Some("org.bluez"),
                        adapter_str.as_str(),
                        Some("org.bluez.Adapter1"),
                        "SetDiscoveryFilter",
                        &(filter,),
                    )
                    .await;
                let _ = conn
                    .call_method(
                        Some("org.bluez"),
                        adapter_str.as_str(),
                        Some("org.bluez.Adapter1"),
                        "StartDiscovery",
                        &(),
                    )
                    .await;
            }
        }
        Some(adapter_str)
    }

    pub async fn stop_discovery_best_effort() {
        let Ok(conn) = system_bus().await else {
            return;
        };
        let Ok(objects) = get_managed_objects(&conn).await else {
            return;
        };
        for (path, ifaces) in &objects {
            if let Some(props) = ifaces.get("org.bluez.Adapter1")
                && prop_bool(props, "Discovering") == Some(true)
            {
                let _ = conn
                    .call_method(
                        Some("org.bluez"),
                        path.as_str(),
                        Some("org.bluez.Adapter1"),
                        "StopDiscovery",
                        &(),
                    )
                    .await;
            }
        }
    }

    fn find_uxp_device_paths(objects: &ManagedObjects) -> Vec<(String, bool, bool)> {
        let mut out = Vec::new();
        for (path, ifaces) in objects {
            let Some(dev_props) = ifaces.get("org.bluez.Device1") else {
                continue;
            };
            let uuids = prop_string_vec(dev_props, "UUIDs");
            let has_uxp = uuids
                .iter()
                .any(|u| u.eq_ignore_ascii_case(BLE_QUICKSTART_SERVICE_UUID));
            if has_uxp {
                let connected = prop_bool(dev_props, "Connected").unwrap_or(false);
                let resolved = prop_bool(dev_props, "ServicesResolved").unwrap_or(false);
                out.push((path.as_str().to_string(), connected, resolved));
            }
        }
        out
    }

    fn find_gatt_char_path(
        objects: &ManagedObjects,
        dev_path: &str,
        target_uuid: &str,
    ) -> Option<String> {
        let prefix = format!("{dev_path}/");
        for (path, ifaces) in objects {
            if !path.as_str().starts_with(&prefix) {
                continue;
            }
            let Some(ch_props) = ifaces.get("org.bluez.GattCharacteristic1") else {
                continue;
            };
            if let Some(uuid) = prop_string(ch_props, "UUID")
                && uuid.eq_ignore_ascii_case(target_uuid)
            {
                return Some(path.as_str().to_string());
            }
        }
        None
    }

    async fn connect_and_resolve_gatt(
        conn: &Connection,
        dev_path: &str,
    ) -> Result<ManagedObjects, String> {
        let initial = get_managed_objects(conn).await?;
        let (connected, resolved) = initial
            .iter()
            .find(|(p, _)| p.as_str() == dev_path)
            .and_then(|(_, ifaces)| ifaces.get("org.bluez.Device1"))
            .map(|pr| {
                (
                    prop_bool(pr, "Connected").unwrap_or(false),
                    prop_bool(pr, "ServicesResolved").unwrap_or(false),
                )
            })
            .unwrap_or((false, false));

        if !connected {
            let _ = tokio::time::timeout(
                Duration::from_secs(6),
                conn.call_method(
                    Some("org.bluez"),
                    dev_path,
                    Some("org.bluez.Device1"),
                    "Connect",
                    &(),
                ),
            )
            .await
            .map_err(|_| "Bluetooth LE connection timed out.".to_string())?
            .map_err(|e| format!("Bluetooth LE connect failed: {e}"))?;
        }

        if resolved {
            return Ok(initial);
        }

        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let objs = get_managed_objects(conn).await?;
            let is_resolved = objs
                .iter()
                .find(|(p, _)| p.as_str() == dev_path)
                .and_then(|(_, ifaces)| ifaces.get("org.bluez.Device1"))
                .and_then(|pr| prop_bool(pr, "ServicesResolved"))
                .unwrap_or(false);
            if is_resolved {
                return Ok(objs);
            }
        }
        Err("Timed out resolving Bluetooth GATT services.".into())
    }

    async fn disconnect_device_best_effort(conn: &Connection, dev_path: &str) {
        let _ = ObjectPath::try_from(dev_path);
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            conn.call_method(
                Some("org.bluez"),
                dev_path,
                Some("org.bluez.Device1"),
                "Disconnect",
                &(),
            ),
        )
        .await;
    }

    async fn gatt_read_value(conn: &Connection, char_path: &str) -> Result<Vec<u8>, String> {
        let opts: HashMap<&str, Variant<'_>> = HashMap::new();
        let msg = tokio::time::timeout(
            Duration::from_secs(5),
            conn.call_method(
                Some("org.bluez"),
                char_path,
                Some("org.bluez.GattCharacteristic1"),
                "ReadValue",
                &(opts,),
            ),
        )
        .await
        .map_err(|_| "Bluetooth GATT read timed out.".to_string())?
        .map_err(|e| format!("Bluetooth GATT read failed: {e}"))?;
        msg.body()
            .deserialize::<Vec<u8>>()
            .map_err(|e| format!("Bluetooth GATT read decode failed: {e}"))
    }

    async fn gatt_write_value(
        conn: &Connection,
        char_path: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let mut opts: HashMap<&str, Variant<'_>> = HashMap::new();
        opts.insert("type", Variant::from("request"));
        tokio::time::timeout(
            Duration::from_secs(5),
            conn.call_method(
                Some("org.bluez"),
                char_path,
                Some("org.bluez.GattCharacteristic1"),
                "WriteValue",
                &(bytes, opts),
            ),
        )
        .await
        .map_err(|_| "Bluetooth GATT write timed out.".to_string())?
        .map_err(|e| format!("Bluetooth GATT write failed: {e}"))?;
        Ok(())
    }

    async fn read_staged_chunks(
        conn: &Connection,
        transfer_char_path: &str,
        stage: u8,
        session_tag: u8,
    ) -> Result<Vec<String>, String> {
        gatt_write_value(conn, transfer_char_path, &[stage, 0, session_tag]).await?;
        let chunk0 = gatt_read_value(conn, transfer_char_path).await?;
        let total = parse_gatt_chunk_total(&chunk0, session_tag)?;
        let mut out_b64 = Vec::with_capacity(total as usize);
        out_b64.push(B64.encode(&chunk0));
        for idx in 1..total {
            gatt_write_value(conn, transfer_char_path, &[stage, idx, session_tag]).await?;
            let chunk = gatt_read_value(conn, transfer_char_path).await?;
            let _ = parse_gatt_chunk_total(&chunk, session_tag)?;
            out_b64.push(B64.encode(&chunk));
        }
        Ok(out_b64)
    }

    pub async fn scan_and_submit_candidates(agent_sock: &Path) -> Vec<PairingCandidate> {
        let Ok(conn) = system_bus().await else {
            return Vec::new();
        };
        let Ok(mut objects) = get_managed_objects(&conn).await else {
            return Vec::new();
        };
        if ensure_adapter_discovering(&conn, &objects).await.is_none() {
            return Vec::new();
        }

        let mut uxp_devs = find_uxp_device_paths(&objects);
        if uxp_devs.is_empty() {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if let Ok(refreshed) = get_managed_objects(&conn).await {
                objects = refreshed;
                uxp_devs = find_uxp_device_paths(&objects);
            }
        }

        let mut found = Vec::new();
        for (dev_path, was_connected, _) in uxp_devs {
            if let Ok(cache) = BLE_BEACON_CACHE.lock()
                && let Some((cached_opt, ts)) = cache.get(&dev_path)
                && ts.elapsed() < Duration::from_secs(10)
            {
                if let Some(cand) = cached_opt.clone() {
                    let _ = submit_pairing_candidate_via_socket(agent_sock, &cand);
                    found.push(cand);
                }
                continue;
            }

            let Ok(resolved_objs) = connect_and_resolve_gatt(&conn, &dev_path).await else {
                continue;
            };
            let cand_opt = if let Some(beacon_char) =
                find_gatt_char_path(&resolved_objs, &dev_path, BLE_CHAR_BEACON_INFO_UUID)
                && let Ok(raw) = gatt_read_value(&conn, &beacon_char).await
            {
                parse_ble_beacon_candidate(&raw, now_unix())
            } else {
                None
            };

            if !was_connected {
                disconnect_device_best_effort(&conn, &dev_path).await;
            }

            if let Ok(mut cache) = BLE_BEACON_CACHE.lock() {
                cache.insert(dev_path.clone(), (cand_opt.clone(), Instant::now()));
            }
            if let Some(cand) = cand_opt {
                if let Ok(mut map) = BLE_DEVICE_PATHS.lock() {
                    map.insert(cand.device_id.clone(), dev_path);
                }
                let _ = submit_pairing_candidate_via_socket(agent_sock, &cand);
                found.push(cand);
            }
        }
        found
    }

    pub async fn run_join_flow(
        host_device_id: &str,
        joiner_device_name: Option<&str>,
        agent_sock: &Path,
    ) -> Result<serde_json::Value, IdentityError> {
        let map_err = |msg: String| IdentityError::Invite(msg);

        let conn = system_bus().await.map_err(map_err)?;
        let mut dev_path = BLE_DEVICE_PATHS
            .lock()
            .ok()
            .and_then(|m| m.get(host_device_id).cloned());
        if dev_path.is_none() {
            let _ = scan_and_submit_candidates(agent_sock).await;
            dev_path = BLE_DEVICE_PATHS
                .lock()
                .ok()
                .and_then(|m| m.get(host_device_id).cloned());
        }
        let dev_path = dev_path.ok_or_else(|| {
            IdentityError::Invite(
                "Bluetooth device is out of range or closed Pairing Mode.".into(),
            )
        })?;

        let begin = quick_start_begin_via_socket(agent_sock, host_device_id, joiner_device_name)?;
        let objects = connect_and_resolve_gatt(&conn, &dev_path)
            .await
            .map_err(map_err)?;

        let kem_req_char =
            find_gatt_char_path(&objects, &dev_path, BLE_CHAR_KEM_REQUEST_UUID).ok_or_else(
                || {
                    IdentityError::Invite(
                        "Remote device does not expose UXP Bluetooth Quick-Start.".into(),
                    )
                },
            )?;
        let transfer_char =
            find_gatt_char_path(&objects, &dev_path, BLE_CHAR_TRANSFER_UUID).ok_or_else(|| {
                IdentityError::Invite(
                    "Remote device missing Quick-Start transfer characteristic.".into(),
                )
            })?;

        // 1. Send ML-KEM-768 encapsulation public key chunks to host (`0993`).
        for b64 in &begin.hello_chunks_b64 {
            let raw = B64
                .decode(b64.trim())
                .map_err(|e| IdentityError::Format(e.to_string()))?;
            if let Err(e) = gatt_write_value(&conn, &kem_req_char, &raw).await {
                quick_start_cancel_via_socket(agent_sock);
                disconnect_device_best_effort(&conn, &dev_path).await;
                return Err(IdentityError::Invite(e));
            }
        }

        // 2. Read Stage-1 ML-KEM-768 ciphertext reply (`0994`) & derive 6-digit SAS in uxp-agent.
        let stage1_chunks = match read_staged_chunks(
            &conn,
            &transfer_char,
            GATT_STAGE_KEM_REPLY,
            begin.session_tag,
        )
        .await
        {
            Ok(c) => c,
            Err(e) => {
                quick_start_cancel_via_socket(agent_sock);
                disconnect_device_best_effort(&conn, &dev_path).await;
                return Err(IdentityError::Invite(e));
            }
        };
        if let Err(e) =
            quick_start_accept_kem_via_socket(agent_sock, &begin.session_id, &stage1_chunks)
        {
            quick_start_cancel_via_socket(agent_sock);
            disconnect_device_best_effort(&conn, &dev_path).await;
            return Err(e);
        }

        // 3. Poll Stage-2 (`0994`) until the user approves (or declines) the 6-digit SAS on their Mac.
        let deadline = Instant::now() + Duration::from_secs(120);
        let bootstrap = loop {
            if Instant::now() >= deadline {
                quick_start_cancel_via_socket(agent_sock);
                disconnect_device_best_effort(&conn, &dev_path).await;
                return Err(IdentityError::Invite(
                    "Timed out waiting for Bluetooth approval on your other device.".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(750)).await;
            let stage2_chunks = match read_staged_chunks(
                &conn,
                &transfer_char,
                GATT_STAGE_BOOTSTRAP,
                begin.session_tag,
            )
            .await
            {
                Ok(c) => c,
                Err(e) => {
                    quick_start_cancel_via_socket(agent_sock);
                    disconnect_device_best_effort(&conn, &dev_path).await;
                    return Err(IdentityError::Invite(e));
                }
            };
            let reply = quick_start_open_bootstrap_via_socket(
                agent_sock,
                &begin.session_id,
                &stage2_chunks,
            )?;
            match reply.status.as_str() {
                "pending" => continue,
                "declined" => {
                    disconnect_device_best_effort(&conn, &dev_path).await;
                    return Err(IdentityError::Invite(
                        "Pairing was declined on your other device.".into(),
                    ));
                }
                "approved" => break reply,
                other => {
                    disconnect_device_best_effort(&conn, &dev_path).await;
                    return Err(IdentityError::Invite(format!(
                        "Unexpected Quick-Start status '{other}'"
                    )));
                }
            }
        };

        // Release active BLE link + scanning before Wi-Fi association to avoid 2.4 GHz coexistence contention.
        disconnect_device_best_effort(&conn, &dev_path).await;
        stop_discovery_best_effort().await;

        store_ble_owner_hint(
            bootstrap.owner_user.as_deref(),
            bootstrap.owner_full_name.as_deref(),
        );

        // 4. Automatically join the shared Wi-Fi network if needed.
        if let Some(ref ssid) = bootstrap
            .wifi_ssid
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let net = query_network_summary();
            let already_on_ssid = net.online && net.label.contains(ssid.as_str());
            if !already_on_ssid {
                let pw = bootstrap.wifi_password.as_deref().unwrap_or("");
                let ssid_clone = ssid.clone();
                let pw_owned = pw.to_string();
                tokio::task::spawn_blocking(move || connect_wifi_network(&ssid_clone, &pw_owned))
                    .await
                    .map_err(|e| IdentityError::Invite(e.to_string()))?
                    .map_err(|e| {
                        IdentityError::Invite(format!(
                            "Bluetooth approved, could not connect to Wi-Fi \"{ssid}\": {e}"
                        ))
                    })?;
            }
        }

        let invite_uri = bootstrap
            .invite_uri
            .filter(|u| !u.trim().is_empty())
            .ok_or_else(|| {
                IdentityError::Invite("Bluetooth Quick-Start missing enrolment invite.".into())
            })?;

        // 5. Complete pure-PQ QUIC fabric enrolment (retrying briefly while DHCP/ARP settles).
        let mut last_err = None;
        for attempt in 0..6 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(1400)).await;
            }
            let sock = agent_sock.to_path_buf();
            let uri = invite_uri.clone();
            match tokio::task::spawn_blocking(move || join_via_agent_socket(&sock, &uri)).await {
                Ok(Ok(val)) => return Ok(val),
                Ok(Err(e)) => last_err = Some(e),
                Err(e) => last_err = Some(IdentityError::Invite(e.to_string())),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            IdentityError::Invite("Could not reach peer over Wi-Fi after Bluetooth setup.".into())
        }))
    }
}

#[cfg(unix)]
pub async fn scan_ble_quickstart_candidates(agent_sock: &Path) -> Vec<PairingCandidate> {
    bluez::scan_and_submit_candidates(agent_sock).await
}

#[cfg(not(unix))]
pub async fn scan_ble_quickstart_candidates(_agent_sock: &Path) -> Vec<PairingCandidate> {
    Vec::new()
}

#[cfg(unix)]
pub async fn stop_ble_quickstart_scan() {
    bluez::stop_discovery_best_effort().await;
}

#[cfg(not(unix))]
pub async fn stop_ble_quickstart_scan() {}

#[cfg(unix)]
pub async fn execute_ble_quickstart_join(
    host_device_id: &str,
    joiner_device_name: Option<&str>,
    agent_sock: &Path,
) -> Result<serde_json::Value, IdentityError> {
    bluez::run_join_flow(host_device_id, joiner_device_name, agent_sock).await
}

#[cfg(not(unix))]
pub async fn execute_ble_quickstart_join(
    _host_device_id: &str,
    _joiner_device_name: Option<&str>,
    _agent_sock: &Path,
) -> Result<serde_json::Value, IdentityError> {
    Err(IdentityError::Invite(
        "Bluetooth Quick-Start requires Unix D-Bus".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ble_beacon_candidate_and_rejects_closed_or_expired_beacons() {
        let open_json = br#"{"v":1,"pair":true,"id":"d-macbookaaaaaaaaaaaaaaaaaaa","name":"Carlo's MacBook Pro","fab":"f-fab123","exp":2000}"#;
        let cand = parse_ble_beacon_candidate(open_json, 1000).expect("valid open BLE beacon");
        assert_eq!(cand.device_id, "d-macbookaaaaaaaaaaaaaaaaaaa");
        assert_eq!(cand.device_name, "Carlo's MacBook Pro");
        assert_eq!(cand.medium, "ble");
        assert_eq!(cand.role, "invite");
        assert!(cand.invite_uri.is_none());

        // Expired beacon rejected
        assert!(parse_ble_beacon_candidate(open_json, 2000).is_none());

        // Closed Pairing Mode (`pair: false`) rejected
        let closed_json = br#"{"v":1,"pair":false}"#;
        assert!(parse_ble_beacon_candidate(closed_json, 1000).is_none());

        // Chunk total validation
        assert_eq!(parse_gatt_chunk_total(b"UQ\x07\x00\x0bhello", 7).unwrap(), 11);
        assert!(parse_gatt_chunk_total(b"UQ\x07\x00\x0bhello", 8).is_err());
    }
}
