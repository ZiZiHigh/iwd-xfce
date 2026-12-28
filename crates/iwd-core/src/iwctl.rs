use std::collections::HashSet;
use std::process::Command;

use crate::{Error, Network, Result, Status, rssi_to_percent, security_label};

fn run(args: &[&str]) -> Result<String> {
    let out = Command::new("iwctl")
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| Error::Iwctl(format!("cannot run iwctl: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() {
        let mut msg = stdout.trim().to_string();
        if !stderr.trim().is_empty() {
            if !msg.is_empty() {
                msg.push(' ');
            }
            msg.push_str(stderr.trim());
        }
        if msg.is_empty() {
            msg = format!("iwctl exited with {}", out.status);
        }
        return Err(Error::Iwctl(msg));
    }
    // iwctl sometimes reports failures on stdout while still exiting 0.
    for marker in [
        "Invalid network name",
        "No station on device",
        "Failed to ",
        "No such device",
        "Not available",
    ] {
        if stdout.contains(marker) {
            return Err(Error::Iwctl(stdout.trim().to_string()));
        }
    }
    Ok(stdout)
}

/// Removes ANSI CSI/OSC escape sequences and carriage returns from terminal output.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    for n in chars.by_ref() {
                        if ('@'..='~').contains(&n) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(n) = chars.next() {
                        if n == '\u{7}' {
                            break;
                        }
                        if n == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

fn clean_lines(output: &str) -> Vec<String> {
    strip_ansi(output)
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect()
}

fn find_header(lines: &[String], names: &[&str]) -> Option<(usize, Vec<usize>)> {
    for (i, line) in lines.iter().enumerate() {
        let mut from = 0;
        let mut cols = Vec::with_capacity(names.len());
        let mut ok = true;
        for name in names {
            match line[from..].find(name) {
                Some(off) => {
                    let col = from + off;
                    cols.push(col);
                    from = col + name.len();
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            return Some((i, cols));
        }
    }
    None
}

fn floor_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

/// Byte slice with safe UTF-8 boundaries (columns come from ASCII headers).
fn slice(line: &str, start: usize, end: Option<usize>) -> &str {
    let a = ceil_boundary(line, start);
    let b = match end {
        Some(e) => floor_boundary(line, e.max(a)),
        None => line.len(),
    };
    if a <= b && line.is_char_boundary(a) && line.is_char_boundary(b) {
        &line[a..b]
    } else {
        ""
    }
}

fn is_separator(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| c == '-' || c == '=')
}

fn parse_signal(text: &str, dbms: bool) -> Option<(Option<i32>, u8)> {
    let t = text.trim();
    if dbms && let Ok(raw) = t.parse::<i32>() {
        let rssi = (raw as f32 / 100.0).round() as i32;
        return Some((Some(rssi), rssi_to_percent(rssi)));
    }
    let stars = t.chars().filter(|&c| c == '*').count();
    if stars > 0 {
        return Some((None, (stars as u8 * 25).min(100)));
    }
    None
}

fn plausible_security(sec: &str) -> bool {
    let s = sec.trim();
    if s.is_empty() || s == "wep (unsupported)" {
        return !s.is_empty();
    }
    !s.chars().any(char::is_whitespace)
}

struct ParsedRow {
    ssid: String,
    security: String,
    rssi: Option<i32>,
    signal: u8,
    connected: bool,
}

fn parse_network_row(line: &str, cols: &[usize], dbms: bool) -> Option<ParsedRow> {
    let name_col = cols[0];
    let sec_col = cols[1];
    let sig_col = cols[2];
    if line.len() <= name_col || line.trim().is_empty() || is_separator(line) {
        return None;
    }
    let connected = slice(line, 0, Some(name_col)).contains('>');
    let row = slice(line, name_col, None);
    if row.trim().is_empty() {
        return None;
    }
    let name_w = sec_col.saturating_sub(name_col);
    let sec_w = sig_col.saturating_sub(sec_col);

    let mut parsed: Option<(String, String, Option<i32>, u8)> = None;

    // Fixed columns work for normal rows; long SSIDs shift the columns.
    if row.len() <= name_w + sec_w + 10
        && row.is_char_boundary(name_w)
        && row.is_char_boundary(name_w + sec_w)
    {
        let name = row[..name_w].trim_end();
        let sec = row[name_w..name_w + sec_w].trim();
        let sig = row[name_w + sec_w..].trim();
        if plausible_security(sec)
            && let Some((rssi, signal)) = parse_signal(sig, dbms)
        {
            parsed = Some((name.to_string(), sec.to_string(), rssi, signal));
        }
    }

    if parsed.is_none() {
        // Fallback: parse signal and security from the right, name is the rest.
        let trimmed = row.trim_end();
        let sig_start = trimmed.rfind(char::is_whitespace)? + 1;
        let sig = &trimmed[sig_start..];
        let (rssi, signal) = parse_signal(sig, dbms)?;
        let before = trimmed[..sig_start].trim_end();
        let (name, sec) = if let Some(rest) = before.strip_suffix("wep (unsupported)") {
            (rest.trim_end(), "wep (unsupported)")
        } else {
            let sec_start = before.rfind(char::is_whitespace)? + 1;
            (&before[..sec_start], before[sec_start..].trim())
        };
        if !plausible_security(sec) {
            return None;
        }
        parsed = Some((name.to_string(), sec.to_string(), rssi, signal));
    }

    let (ssid, sec, rssi, signal) = parsed?;
    Some(ParsedRow {
        ssid,
        security: sec,
        rssi,
        signal,
        connected,
    })
}

pub fn parse_networks(output: &str, dbms: bool) -> Vec<Network> {
    let lines = clean_lines(output);
    let Some((header_idx, cols)) = find_header(&lines, &["Network name", "Security", "Signal"])
    else {
        return Vec::new();
    };
    let mut nets = Vec::new();
    for line in lines.iter().skip(header_idx + 1) {
        if is_separator(line) {
            continue;
        }
        let Some(row) = parse_network_row(line, &cols, dbms) else {
            continue;
        };
        let hidden = row.ssid.trim().is_empty();
        nets.push(Network {
            ssid: if hidden {
                String::new()
            } else {
                row.ssid.trim_end().to_string()
            },
            signal: row.signal,
            rssi: row.rssi,
            security: security_label(&row.security),
            connected: row.connected,
            known: false,
            hidden,
        });
    }
    nets
}

pub fn parse_known_names(output: &str) -> Vec<String> {
    let lines = clean_lines(output);
    let Some((header_idx, cols)) = find_header(&lines, &["Name", "Security", "Hidden"]) else {
        return Vec::new();
    };
    let name_col = cols[0];
    let sec_col = cols[1];
    let mut names = Vec::new();
    for line in lines.iter().skip(header_idx + 1) {
        if is_separator(line) || line.trim().is_empty() || line.len() <= name_col {
            continue;
        }
        let name = slice(line, name_col, Some(sec_col)).trim_end();
        if !name.is_empty() {
            names.push(name.to_string());
        }
    }
    names
}

/// Returns (name, powered, mode) for each device row.
fn parse_devices(output: &str) -> Vec<(String, bool, String)> {
    let lines = clean_lines(output);
    let Some((header_idx, cols)) =
        find_header(&lines, &["Name", "Address", "Powered", "Adapter", "Mode"])
    else {
        return Vec::new();
    };
    let name_col = cols[0];
    let powered_col = cols[2];
    let adapter_col = cols[3];
    let mode_col = cols[4];
    let mut devices = Vec::new();
    for line in lines.iter().skip(header_idx + 1) {
        if is_separator(line) || line.trim().is_empty() || line.len() <= name_col {
            continue;
        }
        let name = slice(line, name_col, Some(cols[1])).trim();
        let powered = slice(line, powered_col, Some(adapter_col)).trim() == "on";
        let mode = slice(line, mode_col, None).trim();
        if !name.is_empty() && !mode.is_empty() {
            devices.push((name.to_string(), powered, mode.to_string()));
        }
    }
    devices
}

pub fn parse_station_show(output: &str, device: &str) -> Status {
    let lines = clean_lines(output);
    let mut status = Status {
        device: device.to_string(),
        state: "disconnected".into(),
        powered: true,
        ..Default::default()
    };
    let Some((header_idx, cols)) = find_header(&lines, &["Property", "Value"]) else {
        return status;
    };
    let prop_col = cols[0];
    let val_col = cols[1];
    for line in lines.iter().skip(header_idx + 1) {
        if is_separator(line) || line.trim().is_empty() || line.len() <= prop_col {
            continue;
        }
        let prop = slice(line, prop_col, Some(val_col)).trim();
        let value = slice(line, val_col, None).trim();
        match prop {
            "Scanning" => status.scanning = value == "yes",
            "State" => status.state = value.to_string(),
            "Connected network" if !value.is_empty() => {
                status.ssid = Some(value.to_string());
            }
            "IPv4 address" if !value.is_empty() => {
                status.ipv4 = Some(value.to_string());
            }
            "Security" if !value.is_empty() => {
                status.security = Some(security_label(value));
            }
            "RSSI" => {
                if let Some(tok) = value.split_whitespace().next()
                    && let Ok(rssi) = tok.parse::<i32>()
                {
                    status.rssi = Some(rssi);
                    status.signal = Some(rssi_to_percent(rssi));
                }
            }
            _ => {}
        }
    }
    status
}

pub fn list_devices() -> Result<Vec<String>> {
    let out = run(&["device", "list"])?;
    let mut devices: Vec<String> = parse_devices(&out)
        .into_iter()
        .filter(|(_, _, mode)| mode == "station")
        .map(|(name, _, _)| name)
        .collect();
    devices.sort();
    if devices.is_empty() {
        return Err(Error::NoDevice);
    }
    Ok(devices)
}

fn device_powered(device: &str) -> Option<bool> {
    let out = run(&["device", "list"]).ok()?;
    parse_devices(&out)
        .into_iter()
        .find(|(name, _, _)| name == device)
        .map(|(_, powered, _)| powered)
}

pub fn status(device: &str) -> Result<Status> {
    let out = run(&["station", device, "show"])?;
    let mut st = parse_station_show(&out, device);
    if let Some(powered) = device_powered(device) {
        st.powered = powered;
        if !powered {
            st.state = "off".into();
        }
    }
    Ok(st)
}

pub fn list_networks(device: &str) -> Result<Vec<Network>> {
    let mut nets = match run(&["station", device, "get-networks", "rssi-dbms"]) {
        Ok(out) => parse_networks(&out, true),
        Err(_) => {
            let out = run(&["station", device, "get-networks"])?;
            parse_networks(&out, false)
        }
    };
    let known: HashSet<String> = run(&["known-networks", "list"])
        .map(|out| parse_known_names(&out).into_iter().collect())
        .unwrap_or_default();
    let station = status(device).ok();
    for net in &mut nets {
        net.known = !net.hidden && known.contains(&net.ssid);
        if let Some(st) = &station
            && !net.hidden
            && st.ssid.as_deref() == Some(net.ssid.as_str())
        {
            net.connected = true;
        }
    }
    Ok(nets)
}

pub fn scan(device: &str) -> Result<()> {
    run(&["station", device, "scan"]).map(|_| ())
}

pub fn connect(device: &str, ssid: &str, passphrase: Option<&str>) -> Result<()> {
    let mut cmd = Command::new("iwctl");
    cmd.arg("--dont-ask");
    if let Some(p) = passphrase {
        cmd.arg("--passphrase").arg(p);
    }
    cmd.args(["station", device, "connect"]).arg(ssid);
    let out = cmd
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| Error::Iwctl(format!("cannot run iwctl: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() || stdout.contains("Invalid network name") || stdout.contains("Failed")
    {
        let msg = format!("{} {}", stdout.trim(), stderr.trim())
            .trim()
            .to_string();
        return Err(Error::Iwctl(if msg.is_empty() {
            format!("iwctl exited with {}", out.status)
        } else {
            msg
        }));
    }
    Ok(())
}

pub fn connect_hidden(device: &str, ssid: &str, passphrase: Option<&str>) -> Result<()> {
    let ssid = ssid.trim();
    if ssid.is_empty() {
        return Err(Error::Iwctl("SSID cannot be empty".into()));
    }
    let mut cmd = Command::new("iwctl");
    cmd.arg("--dont-ask");
    if let Some(p) = passphrase.filter(|p| !p.is_empty()) {
        cmd.arg("--passphrase").arg(p);
    }
    cmd.args(["station", device, "connect-hidden"]).arg(ssid);
    let out = cmd
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| Error::Iwctl(format!("cannot run iwctl: {e}")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if !out.status.success() || stdout.contains("Invalid network name") || stdout.contains("Failed")
    {
        let msg = format!("{} {}", stdout.trim(), stderr.trim())
            .trim()
            .to_string();
        return Err(Error::Iwctl(if msg.is_empty() {
            format!("iwctl exited with {}", out.status)
        } else {
            msg
        }));
    }
    Ok(())
}

pub fn disconnect(device: &str) -> Result<()> {
    run(&["station", device, "disconnect"]).map(|_| ())
}

pub fn forget(ssid: &str) -> Result<()> {
    run(&["known-networks", ssid, "forget"]).map(|_| ())
}

pub fn set_powered(device: &str, on: bool) -> Result<()> {
    run(&[
        "device",
        device,
        "set-property",
        "Powered",
        if on { "on" } else { "off" },
    ])
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NETWORKS: &str = "\
                               Available networks\x1b[1;90m                              \x1b[0m
\x1b[90m--------------------------------------------------------------------------------
\x1b[0m\x1b[1;90m      Network name                      Security            Signal
\x1b[0m\x1b[90m--------------------------------------------------------------------------------
\x1b[0m  \x1b[1;90m> \x1b[0m  Kakamila                          psk                 -4400
      KnezaCottageCZ                    psk                 -8000
      Moje Sit  UTF8 \u{2013} kav\u{e1}rna            psk                 -6700
      Velmi dlouhy nazev site ktery preleze sloupec  open                -5500
                                          psk                 -8100
";

    #[test]
    fn strips_ansi() {
        let s = strip_ansi("\x1b[1;90mfoo\x1b[0m \x1b[90mbar\x1b[0m\r\n");
        assert_eq!(s, "foo bar\n");
    }

    #[test]
    fn parses_networks_with_spaces_utf8_long_names_and_hidden() {
        let nets = parse_networks(NETWORKS, true);
        assert_eq!(nets.len(), 5);
        assert_eq!(nets[0].ssid, "Kakamila");
        assert!(nets[0].connected);
        assert_eq!(nets[0].security, "WPA2");
        assert_eq!(nets[0].rssi, Some(-44));
        assert_eq!(nets[0].signal, 100);

        assert_eq!(nets[1].ssid, "KnezaCottageCZ");
        assert_eq!(nets[1].rssi, Some(-80));
        assert_eq!(nets[1].signal, 40);

        assert_eq!(nets[2].ssid, "Moje Sit  UTF8 \u{2013} kav\u{e1}rna");
        assert_eq!(nets[2].rssi, Some(-67));
        assert_eq!(nets[2].signal, 66);

        assert_eq!(
            nets[3].ssid,
            "Velmi dlouhy nazev site ktery preleze sloupec"
        );
        assert_eq!(nets[3].security, "Open");
        assert_eq!(nets[3].rssi, Some(-55));

        assert!(nets[4].hidden);
        assert_eq!(nets[4].ssid, "");
        assert_eq!(nets[4].security, "WPA2");
    }

    #[test]
    fn parses_star_signal_without_dbms() {
        let out = "\
                               Available networks
--------------------------------------------------------------------------------
      Network name                      Security            Signal
--------------------------------------------------------------------------------
  >   Kakamila                          psk                 ****
      Slabsi                            open                *
";
        let nets = parse_networks(out, false);
        assert_eq!(nets.len(), 2);
        assert_eq!(nets[0].signal, 100);
        assert!(nets[0].connected);
        assert_eq!(nets[1].ssid, "Slabsi");
        assert_eq!(nets[1].signal, 25);
    }

    #[test]
    fn parses_known_networks() {
        let out = "\
                                 Known Networks\x1b[1;90m                                \x1b[0m
\x1b[90m--------------------------------------------------------------------------------
\x1b[0m\x1b[1;90m  Name                              Security     Hidden     Last connected
\x1b[0m\x1b[90m--------------------------------------------------------------------------------
\x1b[0m  Kakamila                          psk                     Dec 23,  9:19 PM
  jebatCigany                       psk                     Nov 29,  1:38 PM
";
        assert_eq!(parse_known_names(out), vec!["Kakamila", "jebatCigany"]);
    }

    #[test]
    fn parses_station_show() {
        let out = "\
                                 Station: wlan0
--------------------------------------------------------------------------------
  Settable  Property              Value
--------------------------------------------------------------------------------
            Scanning              no
            State                 connected
            Connected network     Kakamila
            IPv4 address          192.168.88.19
            Security              WPA2-Personal
            RSSI                  -44 dBm
";
        let st = parse_station_show(out, "wlan0");
        assert_eq!(st.state, "connected");
        assert_eq!(st.ssid.as_deref(), Some("Kakamila"));
        assert_eq!(st.ipv4.as_deref(), Some("192.168.88.19"));
        assert_eq!(st.rssi, Some(-44));
        assert_eq!(st.signal, Some(100));
        assert!(!st.scanning);
    }

    #[test]
    fn parses_device_list() {
        let out = "\
                                    Devices\x1b[1;90m                                    \x1b[0m
\x1b[90m--------------------------------------------------------------------------------
\x1b[0m\x1b[1;90m  Name                  Address               Powered     Adapter     Mode
\x1b[0m\x1b[90m--------------------------------------------------------------------------------
\x1b[0m  wlan0                 d0:37:45:0c:54:2e     on          phy0        station
";
        let devs = parse_devices(out);
        assert_eq!(devs.len(), 1);
        assert_eq!(devs[0].0, "wlan0");
        assert!(devs[0].1);
        assert_eq!(devs[0].2, "station");
    }
}
