//! Minimal abstraction over iwd (iNet Wireless Daemon).
//!
//! Primary backend is D-Bus via zbus, fallback is the `iwctl` CLI.
//! Everything is synchronous; the GUI is expected to call it from worker threads.

mod dbus;
mod iwctl;

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("iwd is not available ({0})")]
    Unavailable(String),
    #[error("no Wi-Fi device in station mode found")]
    NoDevice,
    #[error("network '{0}' not found")]
    NotFound(String),
    #[error("network '{0}' requires a passphrase")]
    PassphraseRequired(String),
    #[error("iwd: {0}")]
    Iwd(String),
    #[error("iwctl: {0}")]
    Iwctl(String),
    #[error("timed out waiting ({0:?})")]
    Timeout(Duration),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Network {
    /// SSID, empty string for a hidden network (see `hidden`).
    pub ssid: String,
    /// Signal quality 0..=100 derived from RSSI.
    pub signal: u8,
    /// RSSI in dBm when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i32>,
    /// Normalized security label: Open, WEP, WPA2, WPA3, OWE, WPA2-Enterprise.
    pub security: String,
    pub connected: bool,
    pub known: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Status {
    pub device: String,
    /// iwd station state: connected, connecting, disconnecting, disconnected, off.
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ipv4: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rssi: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<String>,
    pub scanning: bool,
    pub powered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    Dbus,
    Iwctl,
}

pub struct Iwd {
    device: String,
    backend: Backend,
}

impl Iwd {
    /// Lists all wireless interfaces in station mode. Prefers D-Bus, falls back to `iwctl`.
    pub fn devices() -> Result<Vec<String>> {
        let dbus_err = match dbus::list_devices() {
            Ok(devices) => return Ok(devices),
            Err(e) => e,
        };
        match iwctl::list_devices() {
            Ok(devices) => Ok(devices),
            Err(iwctl_err) => Err(match dbus_err {
                Error::NoDevice => Error::NoDevice,
                other => Error::Unavailable(format!("D-Bus: {other}; iwctl: {iwctl_err}")),
            }),
        }
    }

    /// Opens the first wireless station. Prefers D-Bus, falls back to `iwctl device list`.
    pub fn new() -> Result<Self> {
        let device = Self::devices()?.into_iter().next().ok_or(Error::NoDevice)?;
        Self::with_device(&device)
    }

    /// Opens a specific wireless interface (e.g. `wlan0`, `wlan2`).
    pub fn with_device(device: &str) -> Result<Self> {
        if let Ok(devices) = dbus::list_devices()
            && devices.iter().any(|d| d == device)
        {
            return Ok(Self {
                device: device.to_string(),
                backend: Backend::Dbus,
            });
        }
        if let Ok(devices) = iwctl::list_devices()
            && devices.iter().any(|d| d == device)
        {
            return Ok(Self {
                device: device.to_string(),
                backend: Backend::Iwctl,
            });
        }
        Err(Error::NotFound(device.to_string()))
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn status(&self) -> Result<Status> {
        let mut status = match self.backend {
            Backend::Dbus => dbus::status(&self.device)?,
            Backend::Iwctl => iwctl::status(&self.device)?,
        };
        status.device = self.device.clone();
        Ok(status)
    }

    pub fn list_networks(&self) -> Result<Vec<Network>> {
        match self.backend {
            Backend::Dbus => dbus::list_networks(&self.device),
            Backend::Iwctl => iwctl::list_networks(&self.device),
        }
    }

    /// Triggers a scan. A scan that is already running counts as success.
    pub fn scan(&self) -> Result<()> {
        let res = match self.backend {
            Backend::Dbus => dbus::scan(&self.device),
            Backend::Iwctl => iwctl::scan(&self.device),
        };
        match res {
            Err(Error::Iwd(msg)) if is_scan_busy(&msg) => Ok(()),
            other => other,
        }
    }

    /// Triggers a scan and waits until iwd reports `Scanning == false`.
    pub fn scan_and_wait(&self, timeout: Duration) -> Result<()> {
        self.scan()?;
        std::thread::sleep(Duration::from_millis(350));
        let deadline = Instant::now() + timeout;
        loop {
            match self.status() {
                Ok(st) if !st.scanning => return Ok(()),
                Ok(_) | Err(_) => {}
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout(timeout));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn connect(&self, ssid: &str, passphrase: Option<&str>) -> Result<()> {
        match self.backend {
            Backend::Dbus => dbus::connect(&self.device, ssid, passphrase),
            Backend::Iwctl => iwctl::connect(&self.device, ssid, passphrase),
        }
    }

    pub fn connect_hidden(&self, ssid: &str, passphrase: Option<&str>) -> Result<()> {
        match self.backend {
            Backend::Dbus => dbus::connect_hidden(&self.device, ssid, passphrase),
            Backend::Iwctl => iwctl::connect_hidden(&self.device, ssid, passphrase),
        }
    }

    pub fn disconnect(&self) -> Result<()> {
        match self.backend {
            Backend::Dbus => dbus::disconnect(&self.device),
            Backend::Iwctl => iwctl::disconnect(&self.device),
        }
    }

    pub fn forget(&self, ssid: &str) -> Result<()> {
        match self.backend {
            Backend::Dbus => dbus::forget(ssid),
            Backend::Iwctl => iwctl::forget(ssid),
        }
    }

    pub fn set_powered(&self, on: bool) -> Result<()> {
        match self.backend {
            Backend::Dbus => dbus::set_powered(&self.device, on),
            Backend::Iwctl => iwctl::set_powered(&self.device, on),
        }
    }

    pub fn toggle_power(&self) -> Result<bool> {
        let status = self.status()?;
        let on = !status.powered;
        self.set_powered(on)?;
        Ok(on)
    }
}

fn is_scan_busy(msg: &str) -> bool {
    let m = msg.to_lowercase();
    m.contains("busy") || m.contains("inprogress")
}

fn map_dbus(err: zbus::Error) -> Error {
    match err {
        zbus::Error::MethodError(name, detail, _) => {
            let n = name.as_str();
            let msg = match n {
                "net.connman.iwd.Failed" => {
                    "iwd rejected the operation (check the passphrase or network availability)"
                        .to_string()
                }
                "net.connman.iwd.Busy" => "iwd is busy (a scan is already running)".to_string(),
                "net.connman.iwd.InProgress" => "operation already in progress".to_string(),
                "net.connman.iwd.NoAgent" => {
                    "iwd has no registered agent for the passphrase".to_string()
                }
                "net.connman.iwd.NotFound" => "object not found in iwd".to_string(),
                "net.connman.iwd.Aborted" => "operation was aborted".to_string(),
                "net.connman.iwd.Timeout" => "iwd timed out".to_string(),
                _ => match detail {
                    Some(d) if !d.is_empty() => format!("{d} ({n})"),
                    _ => n.to_string(),
                },
            };
            Error::Iwd(msg)
        }
        other => Error::Iwd(other.to_string()),
    }
}

/// Normalizes iwd's network type (`psk`, `open`, ...) to a label shown in UI.
pub fn security_label(iwd_type: &str) -> String {
    let t = iwd_type.trim();
    let base = t.strip_suffix(" (unsupported)").unwrap_or(t);
    match base {
        "open" => "Open".into(),
        "wep" => "WEP".into(),
        "psk" => "WPA2".into(),
        "sae" => "WPA3".into(),
        "owe" => "OWE".into(),
        "8021x" => "WPA2-Enterprise".into(),
        other if other.starts_with("WPA") || other.starts_with("WEP") => other.into(),
        other => other.into(),
    }
}

/// Converts RSSI (dBm) to a 0..=100 percentage using the usual 100 dB window.
pub fn rssi_to_percent(rssi: i32) -> u8 {
    (((rssi + 100) * 2).clamp(0, 100)) as u8
}

/// First IPv4 address assigned to `device`, read via getifaddrs.
pub fn ipv4_for(device: &str) -> Option<String> {
    use std::net::Ipv4Addr;
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return None;
        }
        let mut found = None;
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null()
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
                && !ifa.ifa_name.is_null()
            {
                let name = std::ffi::CStr::from_ptr(ifa.ifa_name).to_string_lossy();
                if name == device {
                    let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    found = Some(Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes()).to_string());
                    break;
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifap);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rssi_mapping() {
        assert_eq!(rssi_to_percent(-44), 100);
        assert_eq!(rssi_to_percent(-80), 40);
        assert_eq!(rssi_to_percent(-100), 0);
        assert_eq!(rssi_to_percent(-30), 100);
    }

    #[test]
    fn security_mapping() {
        assert_eq!(security_label("open"), "Open");
        assert_eq!(security_label("psk"), "WPA2");
        assert_eq!(security_label("sae"), "WPA3");
        assert_eq!(security_label("wep (unsupported)"), "WEP");
        assert_eq!(security_label("8021x"), "WPA2-Enterprise");
    }
}
