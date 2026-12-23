use std::process::ExitCode;

use iwd_core::{Iwd, Status};

const CLICK: &str = "iwd-gui";

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        None | Some("--genmon") => {
            print!("{}", run_genmon());
            ExitCode::SUCCESS
        }
        Some("--json") => match Iwd::new().and_then(|iwd| iwd.status()) {
            Ok(status) => {
                match serde_json::to_string_pretty(&status) {
                    Ok(json) => println!("{json}"),
                    Err(e) => {
                        eprintln!("chyba serializace: {e}");
                        return ExitCode::from(1);
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                let err = serde_json::json!({ "error": e.to_string() });
                println!("{err}");
                ExitCode::from(1)
            }
        },
        Some("--toggle") => match Iwd::new().and_then(|iwd| iwd.toggle_power()) {
            Ok(true) => {
                println!("Wi-Fi zapnuto");
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("Wi-Fi vypnuto");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("chyba: {e}");
                ExitCode::from(1)
            }
        },
        Some("-h") | Some("--help") => {
            println!(
                "iwd-applet [--genmon|--json|--toggle]\n\
                 \n\
                 --genmon   XML pro xfce4-genmon-plugin (výchozí)\n\
                 --json     stav jako JSON\n\
                 --toggle   zapne/vypne Wi-Fi radio"
            );
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("neznámý argument: {other} (zkuste --help)");
            ExitCode::from(2)
        }
    }
}

fn run_genmon() -> String {
    match Iwd::new().and_then(|iwd| iwd.status()) {
        Ok(status) => render_genmon(&status),
        Err(e) => render_error(&e.to_string()),
    }
}

fn render_genmon(status: &Status) -> String {
    let icon = match status.state.as_str() {
        "connected" => signal_icon(status.signal.unwrap_or(0)),
        "connecting" | "disconnecting" => "network-wireless-acquiring-symbolic",
        _ => "network-wireless-disconnected-symbolic",
    };

    let mut tool = format!("Stav: {}", state_label(status));
    if let Some(ssid) = &status.ssid
        && !ssid.trim().is_empty()
    {
        tool.push_str(&format!("\nSSID: {ssid}"));
    }
    if let Some(ip) = &status.ipv4 {
        tool.push_str(&format!("\nIP adresa: {ip}"));
    }
    if let Some(pct) = status.signal {
        let rssi = status
            .rssi
            .map(|r| format!(" ({r} dBm)"))
            .unwrap_or_default();
        tool.push_str(&format!("\nSignál: {pct} %{rssi}"));
    }
    if let Some(sec) = &status.security {
        tool.push_str(&format!("\nZabezpečení: {sec}"));
    }
    tool.push_str(&format!("\nZařízení: {}", status.device));
    if status.scanning {
        tool.push_str("\nSkenování: probíhá");
    }

    format!(
        "<icon>{}</icon>\n<iconclick>{}</iconclick>\n<tool>{}</tool>\n",
        icon,
        CLICK,
        escape_xml(&tool)
    )
}

fn render_error(message: &str) -> String {
    let tool = format!("Stav: chyba\n{message}");
    format!(
        "<icon>network-wireless-disconnected-symbolic</icon>\n<iconclick>{}</iconclick>\n<tool>{}</tool>\n",
        CLICK,
        escape_xml(&tool)
    )
}

fn state_label(status: &Status) -> &str {
    if !status.powered {
        "Wi-Fi vypnuto"
    } else {
        match status.state.as_str() {
            "connected" => "připojeno",
            "connecting" => "připojování",
            "disconnecting" => "odpojování",
            "disconnected" => "odpojeno",
            other => other,
        }
    }
}

fn signal_icon(percent: u8) -> &'static str {
    match percent {
        75..=100 => "network-wireless-signal-excellent-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        _ => "network-wireless-signal-weak-symbolic",
    }
}

/// Escapes XML text and drops control characters invalid in XML 1.0.
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for c in input.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_xml_entities_and_control_chars() {
        assert_eq!(
            escape_xml("A&B <C> \u{1}ok"),
            "A&amp;B &lt;C&gt; ok"
        );
    }

    #[test]
    fn genmon_connected_escapes_ssid() {
        let status = Status {
            device: "wlan0".into(),
            state: "connected".into(),
            ssid: Some("Kav&rna <5G>".into()),
            ipv4: Some("10.0.0.2".into()),
            rssi: Some(-50),
            signal: Some(100),
            security: Some("WPA2".into()),
            scanning: false,
            powered: true,
        };
        let xml = render_genmon(&status);
        assert!(!xml.contains("<txt>"));
        assert!(!xml.contains("📶"));
        assert!(xml.contains("<icon>network-wireless-signal-excellent-symbolic</icon>"));
        assert!(xml.contains("<iconclick>iwd-gui</iconclick>"));
        assert!(xml.contains("<tool>Stav: připojeno\nSSID: Kav&amp;rna &lt;5G&gt;"));
        assert!(!xml.contains("Kav&rna"));
    }

    #[test]
    fn genmon_disconnected_and_connecting() {
        let mut status = Status {
            device: "wlan0".into(),
            state: "disconnected".into(),
            powered: true,
            ..Default::default()
        };
        let xml = render_genmon(&status);
        assert!(!xml.contains("<txt>"));
        assert!(xml.contains("<icon>network-wireless-disconnected-symbolic</icon>"));
        assert!(xml.contains("<iconclick>iwd-gui</iconclick>"));

        status.state = "connecting".into();
        let xml = render_genmon(&status);
        assert!(xml.contains("<icon>network-wireless-acquiring-symbolic</icon>"));
    }

    #[test]
    fn signal_icon_thresholds() {
        assert_eq!(signal_icon(0), "network-wireless-signal-weak-symbolic");
        assert_eq!(signal_icon(25), "network-wireless-signal-ok-symbolic");
        assert_eq!(signal_icon(50), "network-wireless-signal-good-symbolic");
        assert_eq!(signal_icon(75), "network-wireless-signal-excellent-symbolic");
    }
}
