//! BlueZ D-Bus (`org.bluez`) BLE GATT Quick-Start scanner and joiner for offline MinOS laptops.
//!
//! Works seamlessly before Wi-Fi is configured:
//! 1. Scans nearby BLE peripherals advertising UXP service `a3e9827e-0991-4764-acbe-9d85060a369b`.
//! 2. Reads `0992` (`CHAR_BEACON_INFO`) and feeds active Pairing Mode hosts into `uxp-agent`
//!    (`submit_pairing_candidate` with `medium: "ble"`).
//! 3. On Pair: runs quick start v2 (specified in the UXP spec, Identity) over `0993`/`0994`: hello,
//!    reply with the host's commitment, this device's nonce, the host's nonce. `uxp-agent` checks
//!    every message and holds the keys; this module only moves chunks.
//! 4. Once the user has confirmed the same 6-digit code on *both* devices, receives the encrypted
//!    Wi-Fi credentials + `uxp-enrol:` invite + owner profile, connects Wi-Fi via `nmcli`, and
//!    completes full QUIC fabric enrolment.

use crate::firstboot_net::{connect_wifi_network, query_network_summary};
use crate::uxp_identity::{
    IdentityError, PairingCandidate, QuickStartBeginReply, QuickStartBootstrapReply,
    join_via_agent_socket_preconfirmed, pairing_snapshot_via_socket,
    quick_start_accept_host_nonce_via_socket, quick_start_accept_reply_via_socket,
    quick_start_begin_via_socket, quick_start_cancel_via_socket, quick_start_host_read_via_socket,
    quick_start_host_write_via_socket, quick_start_open_bootstrap_via_socket,
    sanitize_mirrored_real_name, sanitize_mirrored_username, submit_pairing_candidate_via_socket,
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const BLE_QUICKSTART_SERVICE_UUID: &str = "a3e9827e-0991-4764-acbe-9d85060a369b";
pub const BLE_CHAR_BEACON_INFO_UUID: &str = "a3e9827e-0992-4764-acbe-9d85060a369b";
pub const BLE_CHAR_KEM_REQUEST_UUID: &str = "a3e9827e-0993-4764-acbe-9d85060a369b";
pub const BLE_CHAR_TRANSFER_UUID: &str = "a3e9827e-0994-4764-acbe-9d85060a369b";

const GATT_STAGE_REPLY: u8 = 1;
const GATT_STAGE_PAYLOAD: u8 = 2;
const GATT_STAGE_HOST_NONCE: u8 = 3;
const GATT_CHUNK_MAGIC: [u8; 2] = *b"UQ";
const GATT_MAX_CHUNKS: u8 = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BleBeaconWire {
    v: u8,
    pair: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fab: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exp: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    peers: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    can_invite: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    online: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
struct BleNudgeWire {
    v: u8,
    nudge_host_id: String,
    nudge_host_name: String,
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
    let can_invite = parsed.can_invite.unwrap_or(true);
    let peer_count = parsed.peers.unwrap_or(0);
    let online = parsed.online.unwrap_or(false);

    Some(PairingCandidate {
        device_id,
        device_name,
        fabric_id,
        role: if can_invite { "invite".into() } else { "join".into() },
        medium: "ble".into(),
        invite_uri: None,
        endpoints: Vec::new(),
        last_seen: now,
        expires_at,
        peer_count,
        can_invite,
        online,
    })
}

/// Read the active NetworkManager Wi-Fi `(ssid, psk)` on this MinOS device (when available) so
/// approving an incoming Bluetooth Quick-Start request can bootstrap an offline peer's Wi-Fi.
pub fn read_active_wifi_credentials_for_quickstart() -> (Option<String>, Option<String>) {
    let Ok(active_out) = Command::new("nmcli")
        .args(["-t", "-f", "TYPE,NAME", "connection", "show", "--active"])
        .output()
    else {
        return (None, None);
    };
    if !active_out.status.success() {
        return (None, None);
    }
    let stdout = String::from_utf8_lossy(&active_out.stdout);
    let conn_name = stdout.lines().find_map(|line| {
        line.strip_prefix("802-11-wireless:")
            .or_else(|| line.strip_prefix("wifi:"))
            .map(str::trim)
            .filter(|s| !s.is_empty())
    });
    let Some(conn_name) = conn_name else {
        return (None, None);
    };
    let Ok(secret_out) = Command::new("nmcli")
        .args([
            "-s",
            "-g",
            "802-11-wireless.ssid,802-11-wireless-security.psk",
            "connection",
            "show",
            conn_name,
        ])
        .output()
    else {
        return (Some(conn_name.to_string()), None);
    };
    if !secret_out.status.success() {
        return (Some(conn_name.to_string()), None);
    }
    let text = String::from_utf8_lossy(&secret_out.stdout);
    let mut lines = text.lines();
    let ssid = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| Some(conn_name.to_string()));
    let psk = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (ssid, psk)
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
        return Err(format!(
            "Invalid Bluetooth Quick-Start chunk count ({total})."
        ));
    }
    Ok(total)
}

#[cfg(unix)]
mod bluez {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Mutex as AsyncMutex;
    use zbus::{
        Array, Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Str, Type, Variant,
        fdo::ObjectManager, interface,
    };

    type ManagedObjects = HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedVariant>>>;

    /// Serializes all BlueZ Central connect/GATT/disconnect operations so a background
    /// `0992` scan probe can never disconnect or race an active Quick-Start handshake.
    static BLE_OP_LOCK: LazyLock<AsyncMutex<()>> = LazyLock::new(|| AsyncMutex::new(()));
    static BLE_PAIR_ACTIVE: AtomicBool = AtomicBool::new(false);
    static LAST_HOST_PROBE_AT: LazyLock<Mutex<Option<Instant>>> =
        LazyLock::new(|| Mutex::new(None));
    static LAST_HOST_SESSION_AT: LazyLock<Mutex<Option<Instant>>> =
        LazyLock::new(|| Mutex::new(None));

    struct PairActiveGuard;

    impl PairActiveGuard {
        fn enter() -> Self {
            BLE_PAIR_ACTIVE.store(true, Ordering::SeqCst);
            Self
        }
    }

    impl Drop for PairActiveGuard {
        fn drop(&mut self) {
            BLE_PAIR_ACTIVE.store(false, Ordering::SeqCst);
        }
    }

    fn note_host_probe_activity() {
        if let Ok(mut g) = LAST_HOST_PROBE_AT.lock() {
            *g = Some(Instant::now());
        }
    }

    fn note_host_session_activity() {
        if let Ok(mut g) = LAST_HOST_SESSION_AT.lock() {
            *g = Some(Instant::now());
        }
    }

    fn host_peripheral_busy() -> bool {
        let probe_busy = LAST_HOST_PROBE_AT
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        let session_busy = LAST_HOST_SESSION_AT
            .lock()
            .ok()
            .and_then(|g| *g)
            .is_some_and(|t| t.elapsed() < Duration::from_secs(15));
        probe_busy || session_busy
    }

    const UXP_GATT_APP_PATH: &str = "/org/minos/uxp";
    const UXP_GATT_PROFILE_PATH: &str = "/org/minos/uxp/gatt_profile";
    const UXP_HOST_APP_PATH: &str = "/org/minos/uxp_host";
    const UXP_HOST_SERVICE_PATH: &str = "/org/minos/uxp_host/service0";
    const UXP_HOST_CHAR_BEACON_PATH: &str = "/org/minos/uxp_host/service0/char0";
    const UXP_HOST_CHAR_KEM_PATH: &str = "/org/minos/uxp_host/service0/char1";
    const UXP_HOST_CHAR_XFER_PATH: &str = "/org/minos/uxp_host/service0/char2";
    const UXP_HOST_ADV_PATH: &str = "/org/minos/uxp_host/adv0";

    struct UxpBleGattProfile;

    #[interface(name = "org.bluez.GattProfile1")]
    impl UxpBleGattProfile {
        fn release(&self) {}

        #[zbus(property, name = "UUIDs")]
        fn uuids(&self) -> Vec<String> {
            vec![BLE_QUICKSTART_SERVICE_UUID.to_string()]
        }
    }

    struct UxpHostGattService;

    #[interface(name = "org.bluez.GattService1")]
    impl UxpHostGattService {
        #[zbus(property, name = "UUID")]
        fn uuid(&self) -> &'static str {
            BLE_QUICKSTART_SERVICE_UUID
        }

        #[zbus(property, name = "Primary")]
        fn primary(&self) -> bool {
            true
        }
    }

    fn opt_offset(options: &HashMap<String, OwnedVariant>) -> usize {
        options
            .get("offset")
            .and_then(|v| u16::try_from(v.clone()).ok())
            .map(usize::from)
            .unwrap_or(0)
    }

    fn opt_peer_key(options: &HashMap<String, OwnedVariant>) -> String {
        options
            .get("device")
            .and_then(|v| OwnedObjectPath::try_from(v.clone()).ok())
            .map(|p| p.to_string())
            .unwrap_or_else(|| "bluez-central".into())
    }

    static CACHED_ONLINE_STATE: LazyLock<Mutex<Option<(bool, Instant)>>> =
        LazyLock::new(|| Mutex::new(None));

    fn cached_network_online() -> bool {
        if let Ok(guard) = CACHED_ONLINE_STATE.lock()
            && let Some((online, ts)) = *guard
            && ts.elapsed() < Duration::from_secs(5)
        {
            return online;
        }
        let online = query_network_summary().online;
        if let Ok(mut guard) = CACHED_ONLINE_STATE.lock() {
            *guard = Some((online, Instant::now()));
        }
        online
    }

    struct UxpHostBeaconChar {
        agent_sock: PathBuf,
    }

    #[interface(name = "org.bluez.GattCharacteristic1")]
    impl UxpHostBeaconChar {
        #[zbus(property, name = "UUID")]
        fn uuid(&self) -> &'static str {
            BLE_CHAR_BEACON_INFO_UUID
        }

        #[zbus(property, name = "Service")]
        fn service(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from(UXP_HOST_SERVICE_PATH).unwrap()
        }

        #[zbus(property, name = "Flags")]
        fn flags(&self) -> Vec<String> {
            vec!["read".into()]
        }

        async fn read_value(
            &self,
            options: HashMap<String, OwnedVariant>,
        ) -> zbus::fdo::Result<Vec<u8>> {
            note_host_probe_activity();
            let sock = self.agent_sock.clone();
            let offset = opt_offset(&options);
            let bytes = tokio::time::timeout(
                Duration::from_millis(1500),
                tokio::task::spawn_blocking(move || {
                    let now = now_unix();
                    if let Some(snap) = pairing_snapshot_via_socket(&sock)
                        && let Some(ref p) = snap.pairing
                        && p.active
                        && p.expires_at.unwrap_or(0) > now
                        && !snap.device_id.is_empty()
                    {
                        let online = cached_network_online();
                        let wire = BleBeaconWire {
                            v: 1,
                            pair: true,
                            id: Some(snap.device_id),
                            name: Some(snap.device_name),
                            fab: Some(snap.fabric_id),
                            exp: p.expires_at,
                            peers: Some(snap.peer_count),
                            can_invite: Some(snap.can_invite),
                            online: Some(online),
                        };
                        return serde_json::to_vec(&wire)
                            .unwrap_or_else(|_| b"{\"v\":1,\"pair\":false}".to_vec());
                    }
                    b"{\"v\":1,\"pair\":false}".to_vec()
                }),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(|| b"{\"v\":1,\"pair\":false}".to_vec());
            if offset > bytes.len() {
                return Err(zbus::fdo::Error::InvalidArgs("invalid read offset".into()));
            }
            Ok(bytes[offset..].to_vec())
        }
    }

    struct UxpHostKemReqChar {
        agent_sock: PathBuf,
    }

    #[interface(name = "org.bluez.GattCharacteristic1")]
    impl UxpHostKemReqChar {
        #[zbus(property, name = "UUID")]
        fn uuid(&self) -> &'static str {
            BLE_CHAR_KEM_REQUEST_UUID
        }

        #[zbus(property, name = "Service")]
        fn service(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from(UXP_HOST_SERVICE_PATH).unwrap()
        }

        #[zbus(property, name = "Flags")]
        fn flags(&self) -> Vec<String> {
            vec!["write".into()]
        }

        async fn write_value(
            &self,
            value: Vec<u8>,
            options: HashMap<String, OwnedVariant>,
        ) -> zbus::fdo::Result<()> {
            note_host_session_activity();
            let sock = self.agent_sock.clone();
            let peer = opt_peer_key(&options);
            let b64 = B64.encode(&value);
            let res = tokio::task::spawn_blocking(move || {
                quick_start_host_write_via_socket(&sock, &peer, &b64)
            })
            .await
            .map_err(|e| zbus::fdo::Error::Failed(e.to_string()))?;
            res.map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
        }
    }

    struct UxpHostTransferChar {
        agent_sock: PathBuf,
        cursors: Arc<Mutex<HashMap<String, (u8, u8, u8, Instant)>>>,
    }

    #[interface(name = "org.bluez.GattCharacteristic1")]
    impl UxpHostTransferChar {
        #[zbus(property, name = "UUID")]
        fn uuid(&self) -> &'static str {
            BLE_CHAR_TRANSFER_UUID
        }

        #[zbus(property, name = "Service")]
        fn service(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from(UXP_HOST_SERVICE_PATH).unwrap()
        }

        #[zbus(property, name = "Flags")]
        fn flags(&self) -> Vec<String> {
            vec!["read".into(), "write".into()]
        }

        async fn write_value(
            &self,
            value: Vec<u8>,
            options: HashMap<String, OwnedVariant>,
        ) -> zbus::fdo::Result<()> {
            note_host_session_activity();
            if value.len() < 3 {
                return Err(zbus::fdo::Error::InvalidArgs(
                    "expected [stage, chunk_idx, session_tag]".into(),
                ));
            }
            let peer = opt_peer_key(&options);
            if let Ok(mut map) = self.cursors.lock() {
                if map.len() >= 32
                    && !map.contains_key(&peer)
                    && let Some(oldest_key) = map
                        .iter()
                        .min_by_key(|(_, (_, _, _, ts))| *ts)
                        .map(|(k, _)| k.clone())
                {
                    map.remove(&oldest_key);
                }
                map.insert(peer, (value[0], value[1], value[2], Instant::now()));
            }
            Ok(())
        }

        async fn read_value(
            &self,
            options: HashMap<String, OwnedVariant>,
        ) -> zbus::fdo::Result<Vec<u8>> {
            note_host_session_activity();
            let peer = opt_peer_key(&options);
            let offset = opt_offset(&options);
            let Some((stage, idx, tag, _)) =
                self.cursors.lock().ok().and_then(|m| m.get(&peer).copied())
            else {
                return Ok(Vec::new());
            };
            let sock = self.agent_sock.clone();
            let bytes = tokio::task::spawn_blocking(move || {
                quick_start_host_read_via_socket(&sock, tag, stage, idx).unwrap_or_default()
            })
            .await
            .unwrap_or_default();
            if offset > bytes.len() {
                return Err(zbus::fdo::Error::InvalidArgs("invalid read offset".into()));
            }
            Ok(bytes[offset..].to_vec())
        }
    }

    struct UxpHostLeAdvertisement {
        local_name: String,
    }

    #[interface(name = "org.bluez.LEAdvertisement1")]
    impl UxpHostLeAdvertisement {
        fn release(&self) {}

        #[zbus(property, name = "Type")]
        fn adv_type(&self) -> &'static str {
            "peripheral"
        }

        #[zbus(property, name = "ServiceUUIDs")]
        fn service_uuids(&self) -> Vec<String> {
            vec![BLE_QUICKSTART_SERVICE_UUID.to_string()]
        }

        #[zbus(property, name = "LocalName")]
        fn local_name(&self) -> String {
            self.local_name.clone()
        }
    }

    struct ActiveScanSession {
        conn: Connection,
        adapter_path: Option<String>,
        gatt_app_registered: bool,
        host_gatt_registered: bool,
        host_adv_registered: bool,
        host_lock_file: Option<std::fs::File>,
    }

    fn try_acquire_ble_host_lock() -> Option<std::fs::File> {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;

        let lock_path = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(dir) => PathBuf::from(dir).join("uxp-ble-host.lock"),
            None => {
                let uid = unsafe { libc::geteuid() };
                PathBuf::from(format!("/tmp/uxp-ble-host-{uid}.lock"))
            }
        };
        let file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(lock_path)
            .ok()?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            Some(file)
        } else {
            None
        }
    }

    static ACTIVE_SCAN_SESSION: LazyLock<AsyncMutex<Option<ActiveScanSession>>> =
        LazyLock::new(|| AsyncMutex::new(None));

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

    async fn register_gatt_profile_app(conn: &Connection, adapter_path: &str) -> bool {
        let _ = conn
            .object_server()
            .at(UXP_GATT_APP_PATH, ObjectManager)
            .await;
        let _ = conn
            .object_server()
            .at(UXP_GATT_PROFILE_PATH, UxpBleGattProfile)
            .await;
        let Ok(app_obj) = ObjectPath::try_from(UXP_GATT_APP_PATH) else {
            return false;
        };
        let opts: HashMap<&str, Variant<'_>> = HashMap::new();
        match tokio::time::timeout(
            Duration::from_secs(3),
            conn.call_method(
                Some("org.bluez"),
                adapter_path,
                Some("org.bluez.GattManager1"),
                "RegisterApplication",
                &(app_obj, opts),
            ),
        )
        .await
        {
            Ok(Ok(_)) => true,
            Ok(Err(e)) => {
                let msg = e.to_string();
                if msg.contains("AlreadyExists") {
                    true
                } else {
                    tracing::debug!(
                        "[ble-quickstart] GattManager1.RegisterApplication skipped: {e}"
                    );
                    false
                }
            }
            Err(_) => false,
        }
    }

    async fn ensure_scan_session() -> Result<Connection, String> {
        let mut guard = ACTIVE_SCAN_SESSION.lock().await;
        if let Some(sess) = guard.as_ref() {
            return Ok(sess.conn.clone());
        }
        let conn = system_bus().await?;
        *guard = Some(ActiveScanSession {
            conn: conn.clone(),
            adapter_path: None,
            gatt_app_registered: false,
            host_gatt_registered: false,
            host_adv_registered: false,
            host_lock_file: None,
        });
        Ok(conn)
    }

    async fn ensure_host_peripheral_registered(
        conn: &Connection,
        adapter_path: &str,
        objects: &ManagedObjects,
        agent_sock: &Path,
    ) {
        let already_hosted_elsewhere = objects
            .iter()
            .find(|(p, _)| p.as_str() == adapter_path)
            .and_then(|(_, ifaces)| ifaces.get("org.bluez.Adapter1"))
            .is_some_and(|props| {
                prop_string_vec(props, "UUIDs")
                    .iter()
                    .any(|u| u.eq_ignore_ascii_case(BLE_QUICKSTART_SERVICE_UUID))
            });
        let sock_buf = agent_sock.to_path_buf();
        let snap_opt = tokio::task::spawn_blocking(move || pairing_snapshot_via_socket(&sock_buf))
            .await
            .ok()
            .flatten();
        let pairing_open = snap_opt
            .as_ref()
            .and_then(|s| s.pairing.as_ref())
            .is_some_and(|p| p.active && p.expires_at.unwrap_or(0) > now_unix());
        if !pairing_open {
            return;
        }
        let local_name: String = snap_opt
            .as_ref()
            .map(|s| s.device_name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or("minos")
            .chars()
            .filter(|c| c.is_ascii() && !c.is_control())
            .take(18)
            .collect();
        let adv_name = if local_name.is_empty() {
            "minos".into()
        } else {
            local_name
        };

        let (need_gatt, need_adv) = {
            let mut guard = ACTIVE_SCAN_SESSION.lock().await;
            match guard.as_mut() {
                Some(s) => {
                    if !s.host_gatt_registered && already_hosted_elsewhere {
                        return;
                    }
                    if s.host_lock_file.is_none() {
                        s.host_lock_file = try_acquire_ble_host_lock();
                        if s.host_lock_file.is_none() {
                            // Another local process (e.g. `minos-launcher` vs `cosmic-applet-uxp`)
                            // currently owns the UXP BLE Peripheral GATT server & advertisement.
                            return;
                        }
                    }
                    (!s.host_gatt_registered, !s.host_adv_registered)
                }
                None => return,
            }
        };

        if need_gatt {
            let _ = conn
                .object_server()
                .at(UXP_HOST_APP_PATH, ObjectManager)
                .await;
            let _ = conn
                .object_server()
                .at(UXP_HOST_SERVICE_PATH, UxpHostGattService)
                .await;
            let _ = conn
                .object_server()
                .at(
                    UXP_HOST_CHAR_BEACON_PATH,
                    UxpHostBeaconChar {
                        agent_sock: agent_sock.to_path_buf(),
                    },
                )
                .await;
            let _ = conn
                .object_server()
                .at(
                    UXP_HOST_CHAR_KEM_PATH,
                    UxpHostKemReqChar {
                        agent_sock: agent_sock.to_path_buf(),
                    },
                )
                .await;
            let _ = conn
                .object_server()
                .at(
                    UXP_HOST_CHAR_XFER_PATH,
                    UxpHostTransferChar {
                        agent_sock: agent_sock.to_path_buf(),
                        cursors: Arc::new(Mutex::new(HashMap::new())),
                    },
                )
                .await;
            if let Ok(app_obj) = ObjectPath::try_from(UXP_HOST_APP_PATH) {
                let opts: HashMap<&str, Variant<'_>> = HashMap::new();
                let reg_ok = match tokio::time::timeout(
                    Duration::from_secs(3),
                    conn.call_method(
                        Some("org.bluez"),
                        adapter_path,
                        Some("org.bluez.GattManager1"),
                        "RegisterApplication",
                        &(app_obj, opts),
                    ),
                )
                .await
                {
                    Ok(Ok(_)) => true,
                    Ok(Err(e)) if e.to_string().contains("AlreadyExists") => true,
                    Ok(Err(e)) => {
                        eprintln!(
                            "[ble-quickstart] Host GattManager1.RegisterApplication failed: {e}"
                        );
                        false
                    }
                    Err(_) => false,
                };
                if reg_ok && let Some(s) = ACTIVE_SCAN_SESSION.lock().await.as_mut() {
                    s.host_gatt_registered = true;
                }
            }
        }

        if need_adv {
            let _ = conn
                .object_server()
                .at(
                    UXP_HOST_ADV_PATH,
                    UxpHostLeAdvertisement {
                        local_name: adv_name,
                    },
                )
                .await;
            if let Ok(adv_obj) = ObjectPath::try_from(UXP_HOST_ADV_PATH) {
                let opts: HashMap<&str, Variant<'_>> = HashMap::new();
                let adv_ok = match tokio::time::timeout(
                    Duration::from_secs(3),
                    conn.call_method(
                        Some("org.bluez"),
                        adapter_path,
                        Some("org.bluez.LEAdvertisingManager1"),
                        "RegisterAdvertisement",
                        &(adv_obj, opts),
                    ),
                )
                .await
                {
                    Ok(Ok(_)) => true,
                    Ok(Err(e)) if e.to_string().contains("AlreadyExists") => true,
                    Ok(Err(e)) => {
                        eprintln!(
                            "[ble-quickstart] LEAdvertisingManager1.RegisterAdvertisement failed: {e}"
                        );
                        false
                    }
                    Err(_) => false,
                };
                if adv_ok && let Some(s) = ACTIVE_SCAN_SESSION.lock().await.as_mut() {
                    s.host_adv_registered = true;
                }
            }
        }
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
        props.get(key).and_then(|v| bool::try_from(v.clone()).ok())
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

        {
            let mut guard = ACTIVE_SCAN_SESSION.lock().await;
            if let Some(sess) = guard.as_mut() {
                sess.adapter_path = Some(adapter_str.clone());
                if !sess.gatt_app_registered {
                    sess.gatt_app_registered = register_gatt_profile_app(conn, &adapter_str).await;
                }
            }
        }

        if let Some(props) = adapter_ifaces.get("org.bluez.Adapter1") {
            if prop_bool(props, "Powered") == Some(false)
                && let Err(e) = conn
                    .call_method(
                        Some("org.bluez"),
                        adapter_str.as_str(),
                        Some("org.freedesktop.DBus.Properties"),
                        "Set",
                        &("org.bluez.Adapter1", "Powered", Variant::from(true)),
                    )
                    .await
            {
                eprintln!("[ble-quickstart] Failed to power on BlueZ adapter {adapter_str}: {e}");
            }

            let mut filter: HashMap<&str, Variant<'_>> = HashMap::new();
            filter.insert("Transport", Variant::from("le"));
            let mut uuids = Array::new(Str::SIGNATURE);
            let _ = uuids.append(Variant::from(BLE_QUICKSTART_SERVICE_UUID));
            filter.insert("UUIDs", Variant::Array(uuids));
            filter.insert("DuplicateData", Variant::from(true));

            if let Err(e) = conn
                .call_method(
                    Some("org.bluez"),
                    adapter_str.as_str(),
                    Some("org.bluez.Adapter1"),
                    "SetDiscoveryFilter",
                    &(filter,),
                )
                .await
            {
                eprintln!("[ble-quickstart] SetDiscoveryFilter(le) failed on {adapter_str}: {e}");
            }

            if prop_bool(props, "Discovering") != Some(true)
                && let Err(e) = conn
                    .call_method(
                        Some("org.bluez"),
                        adapter_str.as_str(),
                        Some("org.bluez.Adapter1"),
                        "StartDiscovery",
                        &(),
                    )
                    .await
            {
                let msg = e.to_string();
                if !msg.contains("InProgress") {
                    eprintln!("[ble-quickstart] StartDiscovery failed on {adapter_str}: {e}");
                }
            }
        }
        Some(adapter_str)
    }

    pub async fn stop_discovery_best_effort() {
        let prev = {
            let mut guard = ACTIVE_SCAN_SESSION.lock().await;
            guard.take()
        };
        let conn = match prev {
            Some(sess) => {
                if let Some(ref adapter_path) = sess.adapter_path {
                    if sess.host_adv_registered
                        && let Ok(adv_obj) = ObjectPath::try_from(UXP_HOST_ADV_PATH)
                    {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(2),
                            sess.conn.call_method(
                                Some("org.bluez"),
                                adapter_path.as_str(),
                                Some("org.bluez.LEAdvertisingManager1"),
                                "UnregisterAdvertisement",
                                &(adv_obj,),
                            ),
                        )
                        .await;
                    }
                    if sess.host_gatt_registered
                        && let Ok(host_obj) = ObjectPath::try_from(UXP_HOST_APP_PATH)
                    {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(2),
                            sess.conn.call_method(
                                Some("org.bluez"),
                                adapter_path.as_str(),
                                Some("org.bluez.GattManager1"),
                                "UnregisterApplication",
                                &(host_obj,),
                            ),
                        )
                        .await;
                    }
                    if sess.gatt_app_registered
                        && let Ok(app_obj) = ObjectPath::try_from(UXP_GATT_APP_PATH)
                    {
                        let _ = tokio::time::timeout(
                            Duration::from_secs(2),
                            sess.conn.call_method(
                                Some("org.bluez"),
                                adapter_path.as_str(),
                                Some("org.bluez.GattManager1"),
                                "UnregisterApplication",
                                &(app_obj,),
                            ),
                        )
                        .await;
                    }
                }
                sess.conn
            }
            None => match system_bus().await {
                Ok(c) => c,
                Err(_) => return,
            },
        };
        let tracked_paths: Vec<String> = BLE_DEVICE_PATHS
            .lock()
            .ok()
            .map(|mut m| m.drain().map(|(_, p)| p).collect())
            .unwrap_or_default();
        if let Ok(mut cache) = BLE_BEACON_CACHE.lock() {
            cache.clear();
        }
        for dev_path in tracked_paths {
            disconnect_device_best_effort(&conn, &dev_path).await;
        }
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

    fn device_le_connected(
        ifaces: &HashMap<String, HashMap<String, OwnedVariant>>,
        objects: &ManagedObjects,
        dev_path: &str,
    ) -> bool {
        if let Some(le_props) = ifaces.get("org.bluez.Bearer.LE1") {
            return prop_bool(le_props, "Connected").unwrap_or(false);
        }
        let dev_connected = ifaces
            .get("org.bluez.Device1")
            .and_then(|p| prop_bool(p, "Connected"))
            .unwrap_or(false);
        // Never mistake a Classic BR/EDR audio connection (`Device1.Connected == true` with zero
        // GATT characteristics) for an active BLE GATT link.
        dev_connected && find_gatt_char_path(objects, dev_path, BLE_CHAR_BEACON_INFO_UUID).is_some()
    }

    fn find_uxp_device_paths(objects: &ManagedObjects) -> Vec<(String, bool)> {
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
                let dev_str = path.as_str().to_string();
                let le_connected = device_le_connected(ifaces, objects, &dev_str);
                out.push((dev_str, le_connected));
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

    fn is_benign_connect_err(err_msg: &str) -> bool {
        err_msg.contains("AlreadyConnected") || err_msg.contains("InProgress")
    }

    /// Connect strictly over Bluetooth Low Energy (GATT) — NEVER over Classic BR/EDR (`a2dp-source`
    /// / `Hands-Free`), which dual-mode peers like macOS also advertise on the same controller.
    async fn connect_and_resolve_gatt(
        conn: &Connection,
        dev_path: &str,
    ) -> Result<ManagedObjects, String> {
        let initial = get_managed_objects(conn).await?;
        let dev_ifaces = initial
            .iter()
            .find(|(p, _)| p.as_str() == dev_path)
            .map(|(_, ifaces)| ifaces);
        let has_le_bearer = dev_ifaces.is_some_and(|i| i.contains_key("org.bluez.Bearer.LE1"));
        let le_connected = dev_ifaces.is_some_and(|i| device_le_connected(i, &initial, dev_path));
        let has_beacon_char =
            find_gatt_char_path(&initial, dev_path, BLE_CHAR_BEACON_INFO_UUID).is_some();

        if le_connected && has_beacon_char {
            return Ok(initial);
        }

        // 1. Force PreferredBearer="le" when supported by BlueZ (`Experimental = true`).
        let _ = conn
            .call_method(
                Some("org.bluez"),
                dev_path,
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &("org.bluez.Device1", "PreferredBearer", Variant::from("le")),
            )
            .await;

        if !le_connected {
            let mut connected_ok = false;
            let mut last_err = String::new();

            // 2a. Prefer explicit LE bearer (`org.bluez.Bearer.LE1.Connect`) when available.
            if has_le_bearer {
                match tokio::time::timeout(
                    Duration::from_secs(6),
                    conn.call_method(
                        Some("org.bluez"),
                        dev_path,
                        Some("org.bluez.Bearer.LE1"),
                        "Connect",
                        &(),
                    ),
                )
                .await
                {
                    Ok(Ok(_)) => connected_ok = true,
                    Ok(Err(e)) if is_benign_connect_err(&e.to_string()) => connected_ok = true,
                    Ok(Err(e)) => {
                        last_err = format!("Bearer.LE1.Connect: {e}");
                    }
                    Err(_) => {
                        last_err = "Bearer.LE1.Connect timed out".into();
                    }
                }
            }

            // 2b. Connect specifically to our registered LE `GattProfile1` UUID via `ConnectProfile`
            // so BlueZ never selects BR/EDR A2DP/HFP profiles on dual-mode MacBooks.
            if !connected_ok {
                match tokio::time::timeout(
                    Duration::from_secs(6),
                    conn.call_method(
                        Some("org.bluez"),
                        dev_path,
                        Some("org.bluez.Device1"),
                        "ConnectProfile",
                        &(BLE_QUICKSTART_SERVICE_UUID,),
                    ),
                )
                .await
                {
                    Ok(Ok(_)) => connected_ok = true,
                    Ok(Err(e)) if is_benign_connect_err(&e.to_string()) => connected_ok = true,
                    Ok(Err(e)) => {
                        last_err = format!("ConnectProfile(UXP-BLE): {e}");
                    }
                    Err(_) => {
                        last_err = "ConnectProfile(UXP-BLE) timed out".into();
                    }
                }
            }

            // 2c. Final fallback (with PreferredBearer="le" set above) for pure-LE single-mode peers.
            if !connected_ok {
                match tokio::time::timeout(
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
                {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) if is_benign_connect_err(&e.to_string()) => {}
                    Ok(Err(e)) => {
                        let msg = format!(
                            "Bluetooth LE connect failed ({last_err}; Device1.Connect: {e})"
                        );
                        eprintln!("[ble-quickstart] {dev_path}: {msg}");
                        return Err(msg);
                    }
                    Err(_) => {
                        let msg = format!("Bluetooth LE connection timed out ({last_err}).");
                        eprintln!("[ble-quickstart] {dev_path}: {msg}");
                        return Err(msg);
                    }
                }
            }
        }

        // Wait until the actual UXP GATT characteristics (`0992`) appear in ObjectManager —
        // `Device1.ServicesResolved` alone can already be `true` from cached BR/EDR SDP records!
        let deadline = Instant::now() + Duration::from_secs(7);
        while Instant::now() < deadline {
            let objs = get_managed_objects(conn).await?;
            if find_gatt_char_path(&objs, dev_path, BLE_CHAR_BEACON_INFO_UUID).is_some() {
                return Ok(objs);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let msg = "Timed out waiting for UXP BLE GATT characteristics to resolve.".to_string();
        eprintln!("[ble-quickstart] {dev_path}: {msg}");
        Err(msg)
    }

    async fn pause_adapter_discovery(conn: &Connection) {
        let Ok(objects) = get_managed_objects(conn).await else {
            return;
        };
        for (path, ifaces) in &objects {
            if let Some(props) = ifaces.get("org.bluez.Adapter1")
                && prop_bool(props, "Discovering") == Some(true)
            {
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    conn.call_method(
                        Some("org.bluez"),
                        path.as_str(),
                        Some("org.bluez.Adapter1"),
                        "StopDiscovery",
                        &(),
                    ),
                )
                .await;
            }
        }
    }

    async fn resume_adapter_discovery(conn: &Connection) {
        if let Ok(objects) = get_managed_objects(conn).await {
            let _ = ensure_adapter_discovering(conn, &objects).await;
        }
    }

    async fn disconnect_device_best_effort(conn: &Connection, dev_path: &str) {
        let has_le_bearer = get_managed_objects(conn)
            .await
            .ok()
            .and_then(|objs| {
                objs.into_iter()
                    .find(|(p, _)| p.as_str() == dev_path)
                    .map(|(_, ifaces)| ifaces.contains_key("org.bluez.Bearer.LE1"))
            })
            .unwrap_or(false);

        if has_le_bearer {
            // BlueZ `Bearer.LE1.Disconnect` uses a 2s internal `DISCONNECT_TIMER`; wait 3.5s
            // so the disconnect completes before any subsequent connect attempt.
            let _ = tokio::time::timeout(
                Duration::from_millis(3500),
                conn.call_method(
                    Some("org.bluez"),
                    dev_path,
                    Some("org.bluez.Bearer.LE1"),
                    "Disconnect",
                    &(),
                ),
            )
            .await;
        } else {
            // Disconnect only the UXP BLE GATT profile so we don't drop unrelated Classic audio links.
            let res = tokio::time::timeout(
                Duration::from_secs(2),
                conn.call_method(
                    Some("org.bluez"),
                    dev_path,
                    Some("org.bluez.Device1"),
                    "DisconnectProfile",
                    &(BLE_QUICKSTART_SERVICE_UUID,),
                ),
            )
            .await;
            if !matches!(res, Ok(Ok(_))) {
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
        }

        for _ in 0..4 {
            let still_connected = get_managed_objects(conn)
                .await
                .ok()
                .is_some_and(|objs| {
                    objs.iter()
                        .find(|(p, _)| p.as_str() == dev_path)
                        .is_some_and(|(_, ifaces)| device_le_connected(ifaces, &objs, dev_path))
                });
            if !still_connected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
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

    async fn write_chunks(
        conn: &Connection,
        char_path: &str,
        chunks_b64: &[String],
    ) -> Result<(), IdentityError> {
        for b64 in chunks_b64 {
            let raw = B64
                .decode(b64.trim())
                .map_err(|e| IdentityError::Format(e.to_string()))?;
            gatt_write_value(conn, char_path, &raw)
                .await
                .map_err(IdentityError::Invite)?;
        }
        Ok(())
    }

    fn is_transient_ble_link_error(err: &IdentityError) -> bool {
        let msg = err.to_string();
        msg.contains("Not connected")
            || msg.contains("NotConnected")
            || msg.contains("Disconnected")
            || msg.contains("Software caused connection abort")
            || msg.contains("Connection reset")
            || msg.contains("Input/output error")
            || msg.contains("Bluetooth GATT write timed out")
            || msg.contains("Bluetooth GATT read timed out")
    }

    /// Exchange the pre-SAS handshake messages (`hello`, `reply`, `joiner_nonce`, `host_nonce`) so
    /// both screens display the 6-digit code. Safe to retry once on transient BLE link drop.
    async fn handshake_until_sas(
        conn: &Connection,
        kem_req_char: &str,
        transfer_char: &str,
        begin: &QuickStartBeginReply,
        agent_sock: &Path,
    ) -> Result<(), IdentityError> {
        let read = async |stage| {
            read_staged_chunks(conn, transfer_char, stage, begin.session_tag)
                .await
                .map_err(IdentityError::Invite)
        };
        write_chunks(conn, kem_req_char, &begin.hello_chunks_b64).await?;
        let reply = read(GATT_STAGE_REPLY).await?;
        let nonce = quick_start_accept_reply_via_socket(agent_sock, &begin.session_id, &reply)?;
        write_chunks(conn, kem_req_char, &nonce).await?;
        let host_nonce = read(GATT_STAGE_HOST_NONCE).await?;
        quick_start_accept_host_nonce_via_socket(agent_sock, &begin.session_id, &host_nonce)?;
        Ok(())
    }

    /// Wait until the user has confirmed the 6-digit code on both devices and return the opened
    /// encrypted bootstrap payload.
    async fn poll_bootstrap_payload(
        conn: &Connection,
        transfer_char: &str,
        begin: &QuickStartBeginReply,
        agent_sock: &Path,
    ) -> Result<QuickStartBootstrapReply, IdentityError> {
        // `uxp-agent` ends the session after two minutes, or when the user says the codes differ.
        loop {
            tokio::time::sleep(Duration::from_millis(750)).await;
            let frame = read_staged_chunks(conn, transfer_char, GATT_STAGE_PAYLOAD, begin.session_tag)
                .await
                .map_err(IdentityError::Invite)?;
            let reply =
                quick_start_open_bootstrap_via_socket(agent_sock, &begin.session_id, &frame)?;
            match reply.status.as_str() {
                "pending" => continue,
                "approved" => return Ok(reply),
                "declined" => {
                    return Err(IdentityError::Invite(
                        "Pairing was declined or ended on your other device.".into(),
                    ));
                }
                other => {
                    return Err(IdentityError::Invite(format!(
                        "Unexpected Quick-Start status '{other}'"
                    )));
                }
            }
        }
    }

    async fn scan_and_submit_candidates_locked(
        conn: &Connection,
        agent_sock: &Path,
        allow_during_pair_init: bool,
    ) -> Vec<PairingCandidate> {
        if !allow_during_pair_init && BLE_PAIR_ACTIVE.load(Ordering::Acquire) {
            return Vec::new();
        }
        let Ok(mut objects) = get_managed_objects(conn).await else {
            // Reset cached D-Bus connection if system bus restarted.
            let _ = ACTIVE_SCAN_SESSION.lock().await.take();
            return Vec::new();
        };
        let Some(adapter_str) = ensure_adapter_discovering(conn, &objects).await else {
            return Vec::new();
        };
        ensure_host_peripheral_registered(conn, &adapter_str, &objects, agent_sock).await;

        let mut uxp_devs = find_uxp_device_paths(&objects);
        if uxp_devs.is_empty() {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if !allow_during_pair_init && BLE_PAIR_ACTIVE.load(Ordering::Acquire) {
                return Vec::new();
            }
            if let Ok(refreshed) = get_managed_objects(conn).await {
                objects = refreshed;
                uxp_devs = find_uxp_device_paths(&objects);
            }
        }

        let mut found = Vec::new();
        for (dev_path, was_le_connected) in uxp_devs {
            if !allow_during_pair_init && BLE_PAIR_ACTIVE.load(Ordering::Acquire) {
                break;
            }
            let now = now_unix();
            if let Ok(cache) = BLE_BEACON_CACHE.lock()
                && let Some((cached_opt, ts)) = cache.get(&dev_path)
            {
                let cache_valid = match cached_opt {
                    // Valid open Pairing Mode beacons stay cached for 45s (up to expiry) so
                    // background scans don't churn the shared BLE ACL link every 10s.
                    Some(c) => ts.elapsed() < Duration::from_secs(45) && c.expires_at > now + 2,
                    None => ts.elapsed() < Duration::from_secs(6),
                };
                if cache_valid {
                    if let Some(mut cand) = cached_opt.clone() {
                        cand.last_seen = now;
                        let _ = submit_pairing_candidate_via_socket(agent_sock, &cand);
                        found.push(cand);
                    }
                    continue;
                }
            }

            // Avoid colliding on the shared BLE controller link right while a remote peer is
            // probing or running Quick-Start against our local GATT server.
            if !allow_during_pair_init && host_peripheral_busy() {
                continue;
            }

            let Ok(resolved_objs) = connect_and_resolve_gatt(conn, &dev_path).await else {
                continue;
            };
            let cand_opt = if let Some(beacon_char) =
                find_gatt_char_path(&resolved_objs, &dev_path, BLE_CHAR_BEACON_INFO_UUID)
            {
                match gatt_read_value(conn, &beacon_char).await {
                    Ok(raw) => parse_ble_beacon_candidate(&raw, now_unix()),
                    Err(e) => {
                        eprintln!("[ble-quickstart] {dev_path}: beacon 0992 read failed: {e}");
                        None
                    }
                }
            } else {
                None
            };

            // Release the BLE link immediately after reading `0992` (unless a pairing join just started).
            if !was_le_connected && (allow_during_pair_init || !BLE_PAIR_ACTIVE.load(Ordering::Acquire)) {
                disconnect_device_best_effort(conn, &dev_path).await;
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

    pub async fn scan_and_submit_candidates(agent_sock: &Path) -> Vec<PairingCandidate> {
        if BLE_PAIR_ACTIVE.load(Ordering::Acquire) {
            return Vec::new();
        }
        let Ok(_op_guard) = BLE_OP_LOCK.try_lock() else {
            return Vec::new();
        };
        let Ok(conn) = ensure_scan_session().await else {
            return Vec::new();
        };
        scan_and_submit_candidates_locked(&conn, agent_sock, false).await
    }

    pub async fn run_join_flow(
        host_device_id: &str,
        joiner_device_name: Option<&str>,
        agent_sock: &Path,
    ) -> Result<serde_json::Value, IdentityError> {
        let _pair_guard = PairActiveGuard::enter();
        let map_err = |msg: String| IdentityError::Invite(msg);

        let conn = match ensure_scan_session().await {
            Ok(c) => c,
            Err(_) => system_bus().await.map_err(map_err)?,
        };

        // Wait for any in-flight background scan probe + disconnect to finish completely.
        let bootstrap = {
            let _op_guard = BLE_OP_LOCK.lock().await;

            let mut dev_path = BLE_DEVICE_PATHS
                .lock()
                .ok()
                .and_then(|m| m.get(host_device_id).cloned());
            if dev_path.is_none() {
                let _ = scan_and_submit_candidates_locked(&conn, agent_sock, true).await;
                dev_path = BLE_DEVICE_PATHS
                    .lock()
                    .ok()
                    .and_then(|m| m.get(host_device_id).cloned());
            }
            let Some(dev_path) = dev_path else {
                resume_adapter_discovery(&conn).await;
                return Err(IdentityError::Invite(
                    "Bluetooth device is out of range or closed Pairing Mode.".into(),
                ));
            };

            // Pause active LE scanning during GATT connection & chunk writes to eliminate
            // 2.4 GHz combo-controller scan/connect contention.
            pause_adapter_discovery(&conn).await;

            let mut active_session: Option<(String, QuickStartBeginReply)> = None;
            let mut last_handshake_err: Option<IdentityError> = None;

            for attempt in 0..2 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                }
                let objects = match connect_and_resolve_gatt(&conn, &dev_path).await {
                    Ok(o) => o,
                    Err(e) => {
                        let err = map_err(e);
                        if attempt == 0 {
                            disconnect_device_best_effort(&conn, &dev_path).await;
                            last_handshake_err = Some(err);
                            continue;
                        }
                        resume_adapter_discovery(&conn).await;
                        return Err(err);
                    }
                };

                let Some(kem_req_char) =
                    find_gatt_char_path(&objects, &dev_path, BLE_CHAR_KEM_REQUEST_UUID)
                else {
                    disconnect_device_best_effort(&conn, &dev_path).await;
                    resume_adapter_discovery(&conn).await;
                    return Err(IdentityError::Invite(
                        "Remote device does not expose UXP Bluetooth Quick-Start.".into(),
                    ));
                };
                let Some(transfer_char) =
                    find_gatt_char_path(&objects, &dev_path, BLE_CHAR_TRANSFER_UUID)
                else {
                    disconnect_device_best_effort(&conn, &dev_path).await;
                    resume_adapter_discovery(&conn).await;
                    return Err(IdentityError::Invite(
                        "Remote device missing Quick-Start transfer characteristic.".into(),
                    ));
                };

                let begin = match quick_start_begin_via_socket(
                    agent_sock,
                    host_device_id,
                    joiner_device_name,
                ) {
                    Ok(b) => b,
                    Err(e) => {
                        disconnect_device_best_effort(&conn, &dev_path).await;
                        resume_adapter_discovery(&conn).await;
                        return Err(e);
                    }
                };

                match handshake_until_sas(&conn, &kem_req_char, &transfer_char, &begin, agent_sock)
                    .await
                {
                    Ok(()) => {
                        active_session = Some((transfer_char, begin));
                        break;
                    }
                    Err(e) => {
                        quick_start_cancel_via_socket(agent_sock);
                        disconnect_device_best_effort(&conn, &dev_path).await;
                        if attempt == 0 && is_transient_ble_link_error(&e) {
                            eprintln!(
                                "[ble-quickstart] {dev_path}: transient link drop during handshake ({e}); retrying once"
                            );
                            last_handshake_err = Some(e);
                            continue;
                        }
                        resume_adapter_discovery(&conn).await;
                        return Err(e);
                    }
                }
            }

            let Some((transfer_char, begin)) = active_session else {
                resume_adapter_discovery(&conn).await;
                return Err(last_handshake_err.unwrap_or_else(|| {
                    IdentityError::Invite("Bluetooth Quick-Start handshake failed.".into())
                }));
            };

            let bootstrap =
                match poll_bootstrap_payload(&conn, &transfer_char, &begin, agent_sock).await {
                    Ok(b) => b,
                    Err(e) => {
                        quick_start_cancel_via_socket(agent_sock);
                        disconnect_device_best_effort(&conn, &dev_path).await;
                        resume_adapter_discovery(&conn).await;
                        return Err(e);
                    }
                };

            // Release active BLE link + scanning before Wi-Fi association to avoid 2.4 GHz coexistence contention.
            disconnect_device_best_effort(&conn, &dev_path).await;
            bootstrap
        };
        stop_discovery_best_effort().await;

        store_ble_owner_hint(
            bootstrap.owner_user.as_deref(),
            bootstrap.owner_full_name.as_deref(),
        );

        // Automatically join the shared Wi-Fi network if needed.
        if let Some(ref ssid) = bootstrap
            .wifi_ssid
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let net = query_network_summary();
            let already_on_ssid =
                net.online && net.label.strip_prefix("Wi-Fi · ") == Some(ssid.as_str());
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

        // Complete pure-PQ QUIC fabric enrolment (retrying briefly while DHCP/ARP settles).
        let mut last_err = None;
        for attempt in 0..6 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(1400)).await;
            }
            let sock = agent_sock.to_path_buf();
            let uri = invite_uri.clone();
            match tokio::task::spawn_blocking(move || {
                join_via_agent_socket_preconfirmed(&sock, &uri)
            })
            .await
            {
                Ok(Ok(val)) => return Ok(val),
                Ok(Err(e)) => last_err = Some(e),
                Err(e) => last_err = Some(IdentityError::Invite(e.to_string())),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            IdentityError::Invite("Could not reach peer over Wi-Fi after Bluetooth setup.".into())
        }))
    }

    pub async fn run_bidirectional_pair_flow(
        candidate: PairingCandidate,
        joiner_device_name: Option<&str>,
        agent_sock: &Path,
    ) -> Result<serde_json::Value, IdentityError> {
        let sock_snap = agent_sock.to_path_buf();
        let snap_opt = tokio::task::spawn_blocking(move || pairing_snapshot_via_socket(&sock_snap))
            .await
            .ok()
            .flatten();
        let local_online = query_network_summary().online;

        let local_should_host = snap_opt.as_ref().is_some_and(|snap| {
            snap.can_invite
                && !snap.device_id.is_empty()
                && (!candidate.can_invite
                    || (snap.peer_count > 0 && candidate.peer_count == 0)
                    || (local_online && !candidate.online))
        });

        if !local_should_host {
            return run_join_flow(&candidate.device_id, joiner_device_name, agent_sock).await;
        }

        let _pair_guard = PairActiveGuard::enter();
        let snap = snap_opt.unwrap();
        let map_err = |msg: String| IdentityError::Invite(msg);
        let conn = match ensure_scan_session().await {
            Ok(c) => c,
            Err(_) => system_bus().await.map_err(map_err)?,
        };

        {
            let _op_guard = BLE_OP_LOCK.lock().await;
            let mut dev_path = BLE_DEVICE_PATHS
                .lock()
                .ok()
                .and_then(|m| m.get(&candidate.device_id).cloned());
            if dev_path.is_none() {
                let _ = scan_and_submit_candidates_locked(&conn, agent_sock, true).await;
                dev_path = BLE_DEVICE_PATHS
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&candidate.device_id).cloned());
            }
            let Some(dev_path) = dev_path else {
                resume_adapter_discovery(&conn).await;
                return Err(IdentityError::Invite(
                    "Bluetooth device is out of range or closed Pairing Mode.".into(),
                ));
            };

            pause_adapter_discovery(&conn).await;

            let nudge = BleNudgeWire {
                v: 1,
                nudge_host_id: snap.device_id.clone(),
                nudge_host_name: snap.device_name.chars().take(40).collect(),
            };
            let nudge_bytes =
                serde_json::to_vec(&nudge).map_err(|e| IdentityError::Format(e.to_string()))?;

            let mut nudge_err: Option<IdentityError> = None;
            for attempt in 0..2 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(450)).await;
                }
                let objects = match connect_and_resolve_gatt(&conn, &dev_path).await {
                    Ok(o) => o,
                    Err(e) => {
                        disconnect_device_best_effort(&conn, &dev_path).await;
                        nudge_err = Some(map_err(e));
                        continue;
                    }
                };
                let Some(kem_req_char) =
                    find_gatt_char_path(&objects, &dev_path, BLE_CHAR_KEM_REQUEST_UUID)
                else {
                    disconnect_device_best_effort(&conn, &dev_path).await;
                    resume_adapter_discovery(&conn).await;
                    return Err(IdentityError::Invite(
                        "Remote device does not expose UXP Bluetooth Quick-Start.".into(),
                    ));
                };
                let write_res = gatt_write_value(&conn, &kem_req_char, &nudge_bytes).await;
                disconnect_device_best_effort(&conn, &dev_path).await;
                match write_res {
                    Ok(()) => {
                        nudge_err = None;
                        break;
                    }
                    Err(e) => {
                        let err = map_err(e);
                        if attempt == 0 && is_transient_ble_link_error(&err) {
                            nudge_err = Some(err);
                            continue;
                        }
                        resume_adapter_discovery(&conn).await;
                        return Err(err);
                    }
                }
            }
            if let Some(err) = nudge_err {
                resume_adapter_discovery(&conn).await;
                return Err(err);
            }
        }

        // Wait for the nudged peer to connect back to our BLE `QuickStartHost`, confirm the
        // 6-digit SAS code on both screens, and complete Phase-2 QUIC enrolment onto us.
        let deadline = Instant::now() + Duration::from_secs(125);
        while Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(400)).await;
            let s_sock = agent_sock.to_path_buf();
            let Some(cur) =
                tokio::task::spawn_blocking(move || pairing_snapshot_via_socket(&s_sock))
                    .await
                    .ok()
                    .flatten()
            else {
                continue;
            };
            if let Some((pid, alias)) = cur
                .peers
                .iter()
                .find(|(pid, _)| pid == &candidate.device_id)
            {
                let alias_out = alias.clone();
                let pid_out = pid.clone();
                let fab_out = cur.fabric_id;
                stop_discovery_best_effort().await;
                return Ok(serde_json::json!({
                    "joined_peer": alias_out,
                    "device_id": pid_out,
                    "fabric_id": fab_out,
                }));
            }
            if !cur.pairing.as_ref().is_some_and(|p| p.active)
                && cur.pending_quick_starts.is_empty()
                && cur.pending_enrols.is_empty()
            {
                return Err(IdentityError::Invite(
                    "Pairing Mode closed before confirmation finished.".into(),
                ));
            }
        }
        Err(IdentityError::Invite(
            "Timed out waiting for Bluetooth pairing confirmation.".into(),
        ))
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

#[cfg(unix)]
pub async fn execute_ble_quickstart_pair(
    candidate: PairingCandidate,
    joiner_device_name: Option<&str>,
    agent_sock: &Path,
) -> Result<serde_json::Value, IdentityError> {
    bluez::run_bidirectional_pair_flow(candidate, joiner_device_name, agent_sock).await
}

#[cfg(not(unix))]
pub async fn execute_ble_quickstart_pair(
    _candidate: PairingCandidate,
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
        assert_eq!(
            parse_gatt_chunk_total(b"UQ\x07\x00\x0bhello", 7).unwrap(),
            11
        );
        assert!(parse_gatt_chunk_total(b"UQ\x07\x00\x0bhello", 8).is_err());
    }
}
