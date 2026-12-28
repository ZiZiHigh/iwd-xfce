use std::collections::{HashMap, HashSet};

use zbus::fdo::{ManagedObjects, ObjectManagerProxy};
use zbus::names::OwnedInterfaceName;
use zbus::{Connection, ObjectPath, OwnedObjectPath, OwnedVariant, Proxy};

use crate::{Error, Network, Result, Status};

const IWD: &str = "net.connman.iwd";
const IWD_PATH: &str = "/net/connman/iwd";
const IWD_STATION: &str = "net.connman.iwd.Station";
const IWD_DEVICE: &str = "net.connman.iwd.Device";
const IWD_NETWORK: &str = "net.connman.iwd.Network";
const IWD_KNOWN: &str = "net.connman.iwd.KnownNetwork";
const AGENT_PATH: &str = "/org/iwd_xfce/Agent";

fn zr<T, E: Into<zbus::Error>>(res: std::result::Result<T, E>) -> Result<T> {
    res.map_err(|e| crate::map_dbus(e.into()))
}

struct Agent {
    passphrase: Option<String>,
}

#[zbus::interface(name = "net.connman.iwd.Agent")]
impl Agent {
    fn request_passphrase(
        &self,
        _network: OwnedObjectPath,
    ) -> std::result::Result<String, zbus::fdo::Error> {
        self.passphrase
            .clone()
            .ok_or_else(|| zbus::fdo::Error::Failed("passphrase unavailable".into()))
    }

    fn request_private_key_passphrase(
        &self,
        _network: OwnedObjectPath,
    ) -> std::result::Result<String, zbus::fdo::Error> {
        Err(zbus::fdo::Error::Failed(
            "private key passphrase is not supported".into(),
        ))
    }

    fn request_user_name_and_password(
        &self,
        _network: OwnedObjectPath,
    ) -> std::result::Result<(String, String), zbus::fdo::Error> {
        Err(zbus::fdo::Error::Failed(
            "802.1X credentials are not supported".into(),
        ))
    }

    fn request_user_password(
        &self,
        _network: OwnedObjectPath,
        _user: &str,
    ) -> std::result::Result<String, zbus::fdo::Error> {
        Err(zbus::fdo::Error::Failed(
            "802.1X credentials are not supported".into(),
        ))
    }

    fn release(&self) {}

    fn cancel(&self, _reason: &str) {}
}

struct Station {
    path: OwnedObjectPath,
    device: String,
    powered: bool,
    state: String,
    scanning: bool,
    connected: Option<OwnedObjectPath>,
}

fn iface_props<'a>(
    ifaces: &'a HashMap<OwnedInterfaceName, HashMap<String, OwnedVariant>>,
    name: &str,
) -> Option<&'a HashMap<String, OwnedVariant>> {
    ifaces
        .iter()
        .find(|(iface, _)| iface.as_str() == name)
        .map(|(_, props)| props)
}

fn get_str(props: &HashMap<String, OwnedVariant>, key: &str) -> Option<String> {
    props
        .get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .map(str::to_string)
}

fn get_bool(props: &HashMap<String, OwnedVariant>, key: &str) -> Option<bool> {
    props.get(key).and_then(|v| bool::try_from(v).ok())
}

fn get_path(props: &HashMap<String, OwnedVariant>, key: &str) -> Option<OwnedObjectPath> {
    props.get(key).and_then(|v| {
        v.try_clone()
            .ok()
            .and_then(|owned| OwnedObjectPath::try_from(owned).ok())
    })
}

fn collect_stations(objects: &ManagedObjects) -> Vec<Station> {
    let mut stations = Vec::new();
    for (path, ifaces) in objects {
        let Some(st) = iface_props(ifaces, IWD_STATION) else {
            continue;
        };
        let Some(dev) = iface_props(ifaces, IWD_DEVICE) else {
            continue;
        };
        let Some(device) = get_str(dev, "Name") else {
            continue;
        };
        stations.push(Station {
            path: path.clone(),
            device,
            powered: get_bool(dev, "Powered").unwrap_or(true),
            state: get_str(st, "State").unwrap_or_else(|| "disconnected".into()),
            scanning: get_bool(st, "Scanning").unwrap_or(false),
            connected: get_path(st, "ConnectedNetwork"),
        });
    }
    stations
}

fn find_station(objects: &ManagedObjects, device: &str) -> Option<Station> {
    collect_stations(objects)
        .into_iter()
        .find(|st| st.device == device)
}

async fn managed(conn: &Connection) -> Result<ManagedObjects> {
    let proxy = zr(ObjectManagerProxy::builder(conn)
        .destination(IWD)
        .path("/")
        .build()
        .await)?;
    zr(proxy.get_managed_objects().await)
}

async fn proxy(conn: &Connection, path: &str, iface: &str) -> Result<Proxy<'static>> {
    zr(Proxy::new(conn, IWD, path.to_string(), iface.to_string()).await)
}

async fn ordered_networks(
    conn: &Connection,
    station: &OwnedObjectPath,
) -> Result<Vec<(OwnedObjectPath, i16)>> {
    let p = proxy(conn, station.as_str(), IWD_STATION).await?;
    zr(p.call("GetOrderedNetworks", &()).await)
}

fn is_direct_child(parent: &str, child: &str) -> bool {
    child
        .strip_prefix(parent)
        .and_then(|rest| rest.strip_prefix('/'))
        .map(|rest| !rest.is_empty() && !rest.contains('/'))
        .unwrap_or(false)
}

pub fn list_devices() -> Result<Vec<String>> {
    zbus::block_on(async {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let mut devices: Vec<String> = collect_stations(&objects)
            .into_iter()
            .map(|st| st.device)
            .collect();
        devices.sort();
        if devices.is_empty() {
            return Err(Error::NoDevice);
        }
        Ok(devices)
    })
}

pub fn status(device: &str) -> Result<Status> {
    zbus::block_on(async {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, device).ok_or(Error::NoDevice)?;

        let mut status = Status {
            device: device.to_string(),
            state: if !station.powered {
                "off".into()
            } else {
                station.state.clone()
            },
            scanning: station.scanning,
            powered: station.powered,
            ..Default::default()
        };

        if let Some(conn_path) = &station.connected {
            if let Some(props) = objects
                .get(conn_path)
                .and_then(|ifaces| iface_props(ifaces, IWD_NETWORK))
            {
                status.ssid = Some(get_str(props, "Name").unwrap_or_default());
                status.security = get_str(props, "Type").map(|t| crate::security_label(&t));
            }
            if station.state == "connected" || station.state == "connecting" {
                status.ipv4 = crate::ipv4_for(&station.device);
            }
            if let Ok(ordered) = ordered_networks(&conn, &station.path).await
                && let Some((_, signal)) = ordered.iter().find(|(p, _)| p == conn_path)
            {
                let rssi = (*signal as f32 / 100.0).round() as i32;
                status.rssi = Some(rssi);
                status.signal = Some(crate::rssi_to_percent(rssi));
            }
        }

        Ok(status)
    })
}

pub fn list_networks(device: &str) -> Result<Vec<Network>> {
    zbus::block_on(async {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, device).ok_or(Error::NoDevice)?;
        if !station.powered {
            return Ok(Vec::new());
        }

        let known_names: HashSet<String> = objects
            .values()
            .filter_map(|ifaces| iface_props(ifaces, IWD_KNOWN))
            .filter_map(|props| get_str(props, "Name"))
            .collect();

        let ordered = ordered_networks(&conn, &station.path).await?;
        let mut networks = Vec::with_capacity(ordered.len());
        for (path, signal) in ordered {
            let Some(props) = objects
                .get(&path)
                .and_then(|ifaces| iface_props(ifaces, IWD_NETWORK))
            else {
                continue;
            };
            let name = get_str(props, "Name").unwrap_or_default();
            let hidden = name.trim().is_empty();
            let rssi = (signal as f32 / 100.0).round() as i32;
            let net_type = get_str(props, "Type").unwrap_or_else(|| "open".into());
            networks.push(Network {
                ssid: name.clone(),
                signal: crate::rssi_to_percent(rssi),
                rssi: Some(rssi),
                security: crate::security_label(&net_type),
                connected: get_bool(props, "Connected").unwrap_or(false),
                known: !hidden && known_names.contains(&name),
                hidden,
            });
        }
        Ok(networks)
    })
}

pub fn scan(device: &str) -> Result<()> {
    zbus::block_on(async {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, device).ok_or(Error::NoDevice)?;
        let p = proxy(&conn, station.path.as_str(), IWD_STATION).await?;
        zr(p.call::<_, _, ()>("Scan", &()).await)
    })
}

pub fn disconnect(device: &str) -> Result<()> {
    zbus::block_on(async {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, device).ok_or(Error::NoDevice)?;
        let p = proxy(&conn, station.path.as_str(), IWD_STATION).await?;
        zr(p.call::<_, _, ()>("Disconnect", &()).await)
    })
}

pub fn connect(device: &str, ssid: &str, passphrase: Option<&str>) -> Result<()> {
    let device = device.to_string();
    let ssid = ssid.to_string();
    let passphrase = passphrase.map(str::to_string);
    zbus::block_on(async move {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, &device).ok_or(Error::NoDevice)?;

        let mut found = None;
        for (path, ifaces) in &objects {
            if !is_direct_child(station.path.as_str(), path.as_str()) {
                continue;
            }
            let Some(props) = iface_props(ifaces, IWD_NETWORK) else {
                continue;
            };
            if get_str(props, "Name").as_deref() != Some(ssid.as_str()) {
                continue;
            }
            let net_type = get_str(props, "Type").unwrap_or_else(|| "open".into());
            let known = get_path(props, "KnownNetwork").is_some();
            found = Some((path.clone(), net_type, known));
            break;
        }
        let (net_path, net_type, known) = found.ok_or_else(|| Error::NotFound(ssid.clone()))?;

        if !known && net_type != "open" && passphrase.is_none() {
            return Err(Error::PassphraseRequired(ssid.clone()));
        }

        let mut agent_registered = false;
        if passphrase.is_some() {
            let agent = Agent {
                passphrase: passphrase.clone(),
            };
            zr(conn.object_server().at(AGENT_PATH, agent).await)?;
            let obj_path =
                ObjectPath::try_from(AGENT_PATH).map_err(|e| Error::Iwd(e.to_string()))?;
            let mgr = proxy(&conn, IWD_PATH, "net.connman.iwd.AgentManager").await?;
            zr(mgr.call::<_, _, ()>("RegisterAgent", &(obj_path,)).await)?;
            agent_registered = true;
        }

        let net_proxy = proxy(&conn, net_path.as_str(), IWD_NETWORK).await?;
        let result: zbus::Result<()> = net_proxy.call("Connect", &()).await;

        if agent_registered
            && let Ok(mgr) = proxy(&conn, IWD_PATH, "net.connman.iwd.AgentManager").await
            && let Ok(obj_path) = ObjectPath::try_from(AGENT_PATH)
        {
            let _ = mgr.call::<_, _, ()>("UnregisterAgent", &(obj_path,)).await;
        }
        zr(result)?;

        // Network.Connect returns after the attempt; make sure we did not end disconnected.
        let after = managed(&conn).await?;
        if let Some(st) = find_station(&after, &device)
            && (st.state == "disconnected" || st.state == "disconnecting")
        {
            return Err(Error::Iwd(format!(
                "connection to '{ssid}' failed (check the passphrase)"
            )));
        }
        Ok(())
    })
}

pub fn connect_hidden(device: &str, ssid: &str, passphrase: Option<&str>) -> Result<()> {
    let device = device.to_string();
    let ssid = ssid.trim().to_string();
    if ssid.is_empty() {
        return Err(Error::Iwd("SSID cannot be empty".into()));
    }
    let passphrase = passphrase.filter(|p| !p.is_empty()).map(str::to_string);
    zbus::block_on(async move {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, &device).ok_or(Error::NoDevice)?;

        let mut agent_registered = false;
        if passphrase.is_some() {
            let agent = Agent {
                passphrase: passphrase.clone(),
            };
            zr(conn.object_server().at(AGENT_PATH, agent).await)?;
            let obj_path =
                ObjectPath::try_from(AGENT_PATH).map_err(|e| Error::Iwd(e.to_string()))?;
            let mgr = proxy(&conn, IWD_PATH, "net.connman.iwd.AgentManager").await?;
            zr(mgr.call::<_, _, ()>("RegisterAgent", &(obj_path,)).await)?;
            agent_registered = true;
        }

        let station_proxy = proxy(&conn, station.path.as_str(), IWD_STATION).await?;
        let result: zbus::Result<()> = station_proxy
            .call("ConnectHiddenNetwork", &(ssid.as_str(),))
            .await;

        if agent_registered
            && let Ok(mgr) = proxy(&conn, IWD_PATH, "net.connman.iwd.AgentManager").await
            && let Ok(obj_path) = ObjectPath::try_from(AGENT_PATH)
        {
            let _ = mgr.call::<_, _, ()>("UnregisterAgent", &(obj_path,)).await;
        }
        zr(result)?;

        let after = managed(&conn).await?;
        if let Some(st) = find_station(&after, &device)
            && (st.state == "disconnected" || st.state == "disconnecting")
        {
            return Err(Error::Iwd(format!(
                "connection to hidden network '{ssid}' failed (check SSID and passphrase)"
            )));
        }
        Ok(())
    })
}

pub fn forget(ssid: &str) -> Result<()> {
    let ssid = ssid.to_string();
    zbus::block_on(async move {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        for (path, ifaces) in &objects {
            let Some(props) = iface_props(ifaces, IWD_KNOWN) else {
                continue;
            };
            if get_str(props, "Name").as_deref() == Some(ssid.as_str()) {
                let p = proxy(&conn, path.as_str(), IWD_KNOWN).await?;
                return zr(p.call::<_, _, ()>("Forget", &()).await);
            }
        }
        Err(Error::NotFound(ssid))
    })
}

pub fn set_powered(device: &str, on: bool) -> Result<()> {
    zbus::block_on(async {
        let conn = Connection::system().await.map_err(crate::map_dbus)?;
        let objects = managed(&conn).await?;
        let station = find_station(&objects, device).ok_or(Error::NoDevice)?;
        let p = proxy(&conn, station.path.as_str(), IWD_DEVICE).await?;
        p.set_property("Powered", on)
            .await
            .map_err(|e| Error::Iwd(e.to_string()))
    })
}
