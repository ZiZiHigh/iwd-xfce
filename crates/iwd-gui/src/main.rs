use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{
    Align, Box as GtkBox, Button, ComboBoxText, Dialog, Entry, Grid, IconSize, Image, InputPurpose,
    Label, ListBox, ListBoxRow, Orientation, PolicyType, ResponseType, ScrolledWindow,
    SelectionMode, ShadowType, Spinner, Window, WindowType,
};
use iwd_core::{Iwd, Network, Status};

const CSS: &str = r#"
window.app-window {
    background-color: #0f141b;
    color: #e6eef7;
    font-family: "Cantarell", "Noto Sans", sans-serif;
    font-size: 10.5pt;
}
.header {
    background-image: linear-gradient(135deg, #1a2837, #151f2b);
    border-radius: 16px;
    border: 1px solid rgba(255, 255, 255, 0.06);
    padding: 14px;
    box-shadow: 0 6px 18px rgba(0, 0, 0, 0.35);
}
.title {
    color: #f1f6fb;
    font-size: 13pt;
    font-weight: 600;
}
.subtitle {
    color: #8ea2b8;
    font-size: 9pt;
}
.signal-icon {
    color: #34d399;
}
.pulse-dot {
    color: #34d399;
    font-size: 8pt;
    animation: pulse 2s ease-in-out infinite;
}
@keyframes pulse {
    0% { opacity: 1; }
    50% { opacity: 0.25; }
    100% { opacity: 1; }
}
.btn {
    background-image: none;
    background-color: #1f2a38;
    color: #dbe7f3;
    border: 1px solid rgba(255, 255, 255, 0.08);
    border-radius: 9px;
    padding: 6px 12px;
    box-shadow: none;
    text-shadow: none;
    -gtk-icon-shadow: none;
    transition: background-color 150ms ease;
}
.btn:hover {
    background-color: #293747;
}
.btn:active {
    background-color: #141d28;
}
.btn:disabled {
    opacity: 0.45;
}
.btn.primary {
    background-color: #0ea5a4;
    color: #06171b;
    font-weight: 600;
    border-color: transparent;
}
.btn.primary:hover {
    background-color: #17b8b6;
}
.btn.primary:disabled {
    background-color: #1b4a4b;
}
.btn.danger {
    color: #fca5a5;
}
.error {
    background-color: rgba(239, 68, 68, 0.14);
    color: #fecaca;
    border: 1px solid rgba(239, 68, 68, 0.35);
    border-radius: 10px;
    padding: 8px 10px;
    font-size: 9pt;
}
.empty {
    color: #73859a;
    padding: 28px 8px;
}
.net-scroll, .net-scroll viewport {
    background-color: transparent;
    border: none;
}
.net-list {
    background-color: transparent;
}
.net-list row {
    background-color: transparent;
    padding: 0;
    border: none;
}
.net-list row:hover, .net-list row:selected {
    background-color: transparent;
}
.row {
    background-color: #161e29;
    border: 1px solid rgba(255, 255, 255, 0.05);
    border-radius: 12px;
    padding: 9px 11px;
    transition: opacity 220ms ease, background-color 150ms ease;
}
.row:hover {
    background-color: #1b2533;
}
.row.connected {
    background-color: #13251f;
    border-color: rgba(52, 211, 153, 0.45);
}
.row.fade-in {
    opacity: 0;
}
.net-name {
    color: #e8f0f8;
    font-weight: 600;
    font-size: 10pt;
}
.net-meta {
    color: #8ea2b8;
    font-size: 8.5pt;
}
.connected-label {
    color: #34d399;
    font-size: 9pt;
    font-weight: 600;
    padding: 4px 8px;
}
dialog {
    background-color: #121923;
    color: #e6eef7;
}
dialog box {
    background-color: #121923;
}
.dialog-info {
    color: #b6c5d6;
}
.form-error {
    color: #fca5a5;
    font-size: 9pt;
}
entry {
    background-color: #0d131b;
    background-image: none;
    color: #e8f0f8;
    border: 1px solid #2a3748;
    border-radius: 8px;
    padding: 6px 8px;
    box-shadow: none;
}
entry:focus {
    border-color: #34d399;
}
.device-row label {
    color: #8ea2b8;
    font-size: 9pt;
}
.device-row combobox button {
    background-image: none;
    background-color: #1f2a38;
    color: #dbe7f3;
    border: 1px solid rgba(255, 255, 255, 0.08);
    border-radius: 8px;
    padding: 4px 8px;
    box-shadow: none;
    text-shadow: none;
}
.device-row combobox button:hover {
    background-color: #293747;
}
.no-anim .pulse-dot, .no-anim .row, .no-anim .btn {
    animation: none;
    transition: none;
}
"#;

#[derive(Clone)]
struct Ui {
    window: Window,
    signal_image: Image,
    title: Label,
    subtitle: Label,
    dot: Label,
    spinner: Spinner,
    scan_btn: Button,
    hidden_btn: Button,
    disconnect_btn: Button,
    power_btn: Button,
    device_row: GtkBox,
    device_combo: ComboBoxText,
    error_label: Label,
    list: ListBox,
    empty_label: Label,
    networks: Rc<RefCell<Vec<Network>>>,
    busy: Rc<Cell<bool>>,
    powered: Rc<Cell<bool>>,
    connected: Rc<Cell<bool>>,
    selected_device: Rc<RefCell<Option<String>>>,
    syncing_device: Rc<Cell<bool>>,
    anim: bool,
}

fn signal_icon_name(percent: u8) -> &'static str {
    match percent {
        75..=100 => "network-wireless-signal-excellent-symbolic",
        50..=74 => "network-wireless-signal-good-symbolic",
        25..=49 => "network-wireless-signal-ok-symbolic",
        _ => "network-wireless-signal-weak-symbolic",
    }
}

fn spawn_bg<T, F, D>(work: F, done: D)
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
    D: FnOnce(T) + 'static,
{
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    gtk::glib::spawn_future_local(async move {
        if let Ok(result) = rx.recv().await {
            done(result);
        }
    });
}

fn validate_hidden(ssid: &str, pass: &str) -> Result<(String, Option<String>), &'static str> {
    let ssid = ssid.trim();
    if ssid.is_empty() {
        return Err("SSID cannot be empty.");
    }
    if !pass.is_empty() && pass.chars().count() < 8 {
        return Err("Passphrase must be at least 8 characters.");
    }
    let pass = if pass.is_empty() {
        None
    } else {
        Some(pass.to_string())
    };
    Ok((ssid.to_string(), pass))
}

fn open_selected(device: Option<&str>) -> Result<Iwd, String> {
    match device {
        Some(d) => Iwd::with_device(d),
        None => Iwd::new(),
    }
    .map_err(|e| e.to_string())
}

impl Ui {
    fn set_error(&self, msg: Option<&str>) {
        match msg {
            Some(text) => {
                self.error_label.set_text(text);
                self.error_label.set_visible(true);
            }
            None => self.error_label.set_visible(false),
        }
    }

    fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.scan_btn.set_sensitive(!busy && self.powered.get());
        self.hidden_btn.set_sensitive(!busy && self.powered.get());
        self.disconnect_btn
            .set_sensitive(!busy && self.connected.get());
        self.power_btn.set_sensitive(!busy);
        self.device_combo.set_sensitive(!busy);
        if busy && self.anim {
            self.spinner.set_visible(true);
            self.spinner.start();
        } else {
            self.spinner.stop();
            self.spinner.set_visible(false);
        }
    }

    fn apply_status(&self, status: &Status) {
        self.powered.set(status.powered);
        let active = status.state == "connected" || status.state == "connecting";
        self.connected.set(active);

        let (icon, title, subtitle) = match status.state.as_str() {
            "connected" => {
                let ssid = status
                    .ssid
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("(hidden network)");
                let mut parts: Vec<String> = Vec::new();
                if let Some(ip) = &status.ipv4 {
                    parts.push(format!("IP {ip}"));
                } else {
                    parts.push("waiting for IP address".to_string());
                }
                if let Some(pct) = status.signal {
                    let rssi = status
                        .rssi
                        .map(|r| format!(" ({r} dBm)"))
                        .unwrap_or_default();
                    parts.push(format!("signal {pct} %{rssi}"));
                }
                if let Some(sec) = &status.security {
                    parts.push(sec.clone());
                }
                (
                    signal_icon_name(status.signal.unwrap_or(0)),
                    ssid.to_string(),
                    parts.join(" · "),
                )
            }
            "connecting" | "disconnecting" => {
                let ssid = status
                    .ssid
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!("Connecting to {s}…"))
                    .unwrap_or_else(|| "Connecting…".to_string());
                (
                    "network-wireless-acquiring-symbolic",
                    ssid,
                    "Establishing connection".to_string(),
                )
            }
            _ if !status.powered => (
                "network-wireless-disconnected-symbolic",
                "Wi-Fi off".to_string(),
                "Radio is turned off".to_string(),
            ),
            _ => (
                "network-wireless-disconnected-symbolic",
                "Disconnected".to_string(),
                if status.device.is_empty() {
                    "Select a network from the list".to_string()
                } else {
                    format!("Device {} · select a network", status.device)
                },
            ),
        };

        self.signal_image
            .set_from_icon_name(Some(icon), IconSize::LargeToolbar);
        self.title.set_text(&title);
        self.subtitle.set_text(&subtitle);
        self.dot.set_visible(active);
        self.disconnect_btn.set_visible(active);
        self.power_btn.set_visible(!status.powered);
        if !self.busy.get() {
            self.scan_btn.set_sensitive(status.powered);
            self.disconnect_btn.set_sensitive(active);
        }
    }

    fn render_networks(&self, nets: &[Network]) {
        *self.networks.borrow_mut() = nets.to_vec();
        for child in self.list.children() {
            self.list.remove(&child);
        }
        if nets.is_empty() {
            self.empty_label.set_text(if self.powered.get() {
                "No networks. Click Scan."
            } else {
                "Wi-Fi is turned off."
            });
            self.empty_label.set_visible(true);
            return;
        }
        self.empty_label.set_visible(false);

        let mut rows = Vec::new();
        for net in nets {
            let row = build_row(self, net);
            self.list.add(&row);
            rows.push(row);
        }
        if self.anim {
            for row in &rows {
                row.style_context().add_class("fade-in");
            }
            gtk::glib::timeout_add_local_once(Duration::from_millis(30), move || {
                for row in rows {
                    row.style_context().remove_class("fade-in");
                }
            });
        }
        self.list.show_all();
    }

    fn populate_devices(&self, devices: &[String]) {
        self.syncing_device.set(true);
        self.device_combo.remove_all();
        for device in devices {
            self.device_combo.append_text(device);
        }
        if let Some(first) = devices.first() {
            self.device_combo.set_active(Some(0));
            *self.selected_device.borrow_mut() = Some(first.clone());
        }
        if devices.len() > 1 {
            self.device_row.show_all();
        } else {
            self.device_row.hide();
        }
        self.syncing_device.set(false);
    }

    fn load_devices(&self) {
        let ui = self.clone();
        spawn_bg(
            || Iwd::devices().map_err(|e| e.to_string()),
            move |res| match res {
                Ok(devices) => ui.populate_devices(&devices),
                Err(e) => ui.set_error(Some(&e)),
            },
        );
        self.refresh(false);
    }

    fn refresh(&self, scan: bool) {
        if self.busy.get() {
            return;
        }
        self.set_error(None);
        self.set_busy(true);
        self.subtitle.set_text(if scan {
            "Scanning nearby networks…"
        } else {
            "Loading…"
        });
        let ui = self.clone();
        let device = self.selected_device.borrow().clone();
        spawn_bg(
            move || -> Result<(Status, Vec<Network>, Option<String>), String> {
                let iwd = open_selected(device.as_deref())?;
                let scan_err = if scan {
                    iwd.scan_and_wait(Duration::from_secs(10))
                        .err()
                        .map(|e| e.to_string())
                } else {
                    None
                };
                let status = iwd.status().map_err(|e| e.to_string())?;
                let nets = if status.powered {
                    iwd.list_networks().map_err(|e| e.to_string())?
                } else {
                    Vec::new()
                };
                Ok((status, nets, scan_err))
            },
            move |res| {
                ui.set_busy(false);
                match res {
                    Ok((status, nets, scan_err)) => {
                        ui.apply_status(&status);
                        ui.render_networks(&nets);
                        if let Some(e) = scan_err {
                            ui.set_error(Some(&format!("Scan: {e}")));
                        }
                    }
                    Err(e) => {
                        ui.set_error(Some(&e));
                        ui.title.set_text("Wi-Fi");
                        ui.subtitle.set_text("Failed to connect to iwd");
                    }
                }
            },
        );
    }

    fn finish_reload(&self, res: Result<(Status, Vec<Network>), String>) {
        self.set_busy(false);
        match res {
            Ok((status, nets)) => {
                self.set_error(None);
                self.apply_status(&status);
                self.render_networks(&nets);
            }
            Err(e) => {
                self.set_error(Some(&e));
                self.title.set_text("Wi-Fi");
                self.subtitle.set_text("Operation failed");
            }
        }
    }

    fn run_and_reload<F>(&self, busy_text: &str, work: F)
    where
        F: FnOnce(&Iwd) -> Result<(), String> + Send + 'static,
    {
        if self.busy.get() {
            return;
        }
        self.set_error(None);
        self.set_busy(true);
        self.subtitle.set_text(busy_text);
        let ui = self.clone();
        let device = self.selected_device.borrow().clone();
        spawn_bg(
            move || -> Result<(Status, Vec<Network>), String> {
                let iwd = open_selected(device.as_deref())?;
                work(&iwd)?;
                let status = iwd.status().map_err(|e| e.to_string())?;
                let nets = if status.powered {
                    iwd.list_networks().map_err(|e| e.to_string())?
                } else {
                    Vec::new()
                };
                Ok((status, nets))
            },
            move |res| ui.finish_reload(res),
        );
    }

    fn request_connect(&self, net: Network) {
        if self.busy.get() || net.hidden {
            return;
        }
        if net.security == "Open" || net.known {
            self.connect_now(net.ssid, None);
        } else {
            self.show_password_dialog(&net);
        }
    }

    fn show_password_dialog(&self, net: &Network) {
        let display_name = if net.ssid.trim().is_empty() {
            "hidden network"
        } else {
            &net.ssid
        };
        let dialog = Dialog::new();
        dialog.set_title(&format!("Connect to {display_name}"));
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_default_size(350, -1);
        dialog.add_button("Cancel", ResponseType::Cancel);
        let accept = dialog.add_button("Connect", ResponseType::Accept);
        accept.style_context().add_class("suggested-action");

        let content = dialog.content_area();
        content.set_spacing(10);
        content.set_border_width(16);

        let info = Label::new(Some(&format!(
            "Enter the passphrase for {display_name} ({}).",
            net.security
        )));
        info.set_xalign(0.0);
        info.set_line_wrap(true);
        info.set_max_width_chars(40);
        info.style_context().add_class("dialog-info");

        let entry = Entry::new();
        entry.set_placeholder_text(Some("Passphrase"));
        entry.set_visibility(false);
        entry.set_input_purpose(InputPurpose::Password);
        entry.set_activates_default(true);
        entry.set_width_chars(24);

        let err = Label::new(None);
        err.set_xalign(0.0);
        err.set_line_wrap(true);
        err.style_context().add_class("form-error");
        err.set_no_show_all(true);
        err.set_visible(false);

        content.pack_start(&info, false, false, 0);
        content.pack_start(&entry, false, false, 0);
        content.pack_start(&err, false, false, 0);
        dialog.set_default_response(ResponseType::Accept);
        dialog.show_all();
        err.set_visible(false);
        entry.grab_focus();

        let ui = self.clone();
        let ssid = net.ssid.clone();
        dialog.connect_response(move |dlg, resp| {
            if resp == ResponseType::Accept {
                let text = entry.text().to_string();
                if text.chars().count() < 8 {
                    err.set_text("Passphrase must be at least 8 characters.");
                    err.set_visible(true);
                    return;
                }
                dlg.close();
                ui.connect_now(ssid.clone(), Some(text));
            } else {
                dlg.close();
            }
        });
    }

    fn show_hidden_dialog(&self) {
        if self.busy.get() {
            return;
        }
        let dialog = Dialog::new();
        dialog.set_title("Connect to hidden network");
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_default_size(350, -1);
        dialog.add_button("Cancel", ResponseType::Cancel);
        let accept = dialog.add_button("Connect", ResponseType::Accept);
        accept.style_context().add_class("suggested-action");

        let content = dialog.content_area();
        content.set_spacing(10);
        content.set_border_width(16);

        let info = Label::new(Some(
            "Enter the hidden network's SSID. Leave the passphrase empty for an open network.",
        ));
        info.set_xalign(0.0);
        info.set_line_wrap(true);
        info.set_max_width_chars(40);
        info.style_context().add_class("dialog-info");

        let ssid_entry = Entry::new();
        ssid_entry.set_placeholder_text(Some("SSID"));
        ssid_entry.set_width_chars(24);
        ssid_entry.set_hexpand(true);
        let pass_entry = Entry::new();
        pass_entry.set_placeholder_text(Some("Passphrase (optional)"));
        pass_entry.set_visibility(false);
        pass_entry.set_input_purpose(InputPurpose::Password);
        pass_entry.set_activates_default(true);
        pass_entry.set_width_chars(24);
        pass_entry.set_hexpand(true);

        let err = Label::new(None);
        err.set_xalign(0.0);
        err.set_line_wrap(true);
        err.style_context().add_class("form-error");
        err.set_no_show_all(true);
        err.set_visible(false);

        content.pack_start(&info, false, false, 0);
        content.pack_start(&ssid_entry, false, false, 0);
        content.pack_start(&pass_entry, false, false, 0);
        content.pack_start(&err, false, false, 0);
        dialog.set_default_response(ResponseType::Accept);
        dialog.show_all();
        err.set_visible(false);
        ssid_entry.grab_focus();

        let ui = self.clone();
        dialog.connect_response(move |dlg, resp| {
            if resp == ResponseType::Accept {
                match validate_hidden(&ssid_entry.text(), &pass_entry.text()) {
                    Ok((ssid, pass)) => {
                        dlg.close();
                        ui.connect_hidden_now(ssid, pass);
                    }
                    Err(msg) => {
                        err.set_text(msg);
                        err.set_visible(true);
                    }
                }
            } else {
                dlg.close();
            }
        });
    }

    fn connect_hidden_now(&self, ssid: String, passphrase: Option<String>) {
        let busy_text = "Connecting to hidden network…".to_string();
        self.run_and_reload(&busy_text, move |iwd| {
            iwd.connect_hidden(&ssid, passphrase.as_deref())
                .map_err(|e| e.to_string())
        });
    }

    fn connect_now(&self, ssid: String, passphrase: Option<String>) {
        let busy_text = format!("Connecting to {ssid}…");
        self.run_and_reload(&busy_text, move |iwd| {
            iwd.connect(&ssid, passphrase.as_deref())
                .map_err(|e| e.to_string())
        });
    }

    fn disconnect_now(&self) {
        self.run_and_reload("Disconnecting…", |iwd| {
            iwd.disconnect().map_err(|e| e.to_string())
        });
    }

    fn power_on(&self) {
        self.run_and_reload("Turning Wi-Fi on…", |iwd| {
            iwd.set_powered(true).map_err(|e| e.to_string())
        });
    }

    fn confirm_forget(&self, ssid: String) {
        if self.busy.get() {
            return;
        }
        let label = if ssid.trim().is_empty() {
            "hidden network".to_string()
        } else {
            ssid.clone()
        };
        let dialog = Dialog::new();
        dialog.set_title("Forget network");
        dialog.set_transient_for(Some(&self.window));
        dialog.set_modal(true);
        dialog.set_default_size(340, -1);
        dialog.add_button("Cancel", ResponseType::Cancel);
        let accept = dialog.add_button("Forget", ResponseType::Accept);
        accept.style_context().add_class("destructive-action");
        let content = dialog.content_area();
        content.set_spacing(12);
        content.set_border_width(16);
        let msg = Label::new(Some(&format!(
            "Forget network {label}? The saved passphrase will be deleted."
        )));
        msg.set_xalign(0.0);
        msg.set_line_wrap(true);
        msg.set_max_width_chars(40);
        msg.style_context().add_class("dialog-info");
        content.pack_start(&msg, false, false, 0);
        dialog.show_all();

        let ui = self.clone();
        dialog.connect_response(move |dlg, resp| {
            dlg.close();
            if resp == ResponseType::Accept {
                let ssid = ssid.clone();
                ui.run_and_reload("Forgetting saved network…", move |iwd| {
                    iwd.forget(&ssid).map_err(|e| e.to_string())
                });
            }
        });
    }
}

fn build_row(ui: &Ui, net: &Network) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.set_activatable(false);
    row.set_selectable(false);

    let hbox = GtkBox::new(Orientation::Horizontal, 10);
    hbox.style_context().add_class("row");
    if net.connected {
        hbox.style_context().add_class("connected");
    }

    let icon = Image::from_icon_name(Some(signal_icon_name(net.signal)), IconSize::LargeToolbar);
    hbox.pack_start(&icon, false, false, 0);

    let text_box = GtkBox::new(Orientation::Vertical, 2);
    text_box.set_hexpand(true);
    let display_name = if net.hidden {
        "Hidden network".to_string()
    } else {
        net.ssid.clone()
    };
    let name = Label::new(Some(&display_name));
    name.set_xalign(0.0);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    name.set_max_width_chars(22);
    name.style_context().add_class("net-name");

    let meta_box = GtkBox::new(Orientation::Horizontal, 4);
    let lock_icon = Image::from_icon_name(
        Some(if net.security == "Open" {
            "network-wireless-symbolic"
        } else {
            "network-wireless-encrypted-symbolic"
        }),
        IconSize::Menu,
    );
    let meta = Label::new(Some(&format!("{} · {} %", net.security, net.signal)));
    meta.set_xalign(0.0);
    meta.style_context().add_class("net-meta");
    meta_box.pack_start(&lock_icon, false, false, 0);
    meta_box.pack_start(&meta, false, false, 0);

    text_box.pack_start(&name, false, false, 0);
    text_box.pack_start(&meta_box, false, false, 0);
    hbox.pack_start(&text_box, true, true, 0);

    if net.connected {
        let label = Label::new(Some("Connected"));
        label.style_context().add_class("connected-label");
        hbox.pack_end(&label, false, false, 0);
    } else {
        if net.known {
            let forget = Button::with_label("Forget");
            forget.style_context().add_class("btn");
            forget.style_context().add_class("danger");
            let ui2 = ui.clone();
            let ssid = net.ssid.clone();
            forget.connect_clicked(move |_| ui2.confirm_forget(ssid.clone()));
            hbox.pack_end(&forget, false, false, 0);
        }
        if !net.hidden {
            let connect = Button::with_label("Connect");
            connect.style_context().add_class("btn");
            connect.style_context().add_class("primary");
            let ui2 = ui.clone();
            let net2 = net.clone();
            connect.connect_clicked(move |_| ui2.request_connect(net2.clone()));
            hbox.pack_end(&connect, false, false, 0);
        }
    }

    row.add(&hbox);
    row
}

fn animations_enabled() -> bool {
    if let Ok(v) = std::env::var("GTK_ANIMATION")
        && (v == "0" || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("off"))
    {
        return false;
    }
    gtk::Settings::default()
        .map(|s| s.is_gtk_enable_animations())
        .unwrap_or(true)
}

fn main() {
    if let Err(e) = gtk::init() {
        eprintln!("cannot initialize GTK3: {e}");
        std::process::exit(1);
    }

    let anim = animations_enabled();
    let provider = gtk::CssProvider::new();
    if let Err(e) = provider.load_from_data(CSS.as_bytes()) {
        eprintln!("CSS error: {e}");
    }
    if let Some(screen) = gtk::gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let window = Window::new(WindowType::Toplevel);
    window.set_title("iwd-gui");
    window.set_default_size(400, 520);
    window.set_size_request(360, 420);
    window.style_context().add_class("app-window");
    if !anim {
        window.style_context().add_class("no-anim");
    }

    let root = GtkBox::new(Orientation::Vertical, 10);
    root.set_margin_top(12);
    root.set_margin_bottom(12);
    root.set_margin_start(12);
    root.set_margin_end(12);
    window.add(&root);

    let header = GtkBox::new(Orientation::Vertical, 10);
    header.style_context().add_class("header");

    let top = GtkBox::new(Orientation::Horizontal, 12);
    let signal_image = Image::from_icon_name(
        Some("network-wireless-disconnected-symbolic"),
        IconSize::LargeToolbar,
    );
    signal_image.style_context().add_class("signal-icon");
    signal_image.set_valign(Align::Center);

    let text_box = GtkBox::new(Orientation::Vertical, 2);
    text_box.set_hexpand(true);
    let title = Label::new(Some("Wi-Fi"));
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_max_width_chars(24);
    title.style_context().add_class("title");
    let subtitle = Label::new(Some("Loading…"));
    subtitle.set_xalign(0.0);
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
    subtitle.set_max_width_chars(34);
    subtitle.style_context().add_class("subtitle");
    text_box.pack_start(&title, false, false, 0);
    text_box.pack_start(&subtitle, false, false, 0);

    let dot = Label::new(Some("●"));
    dot.set_valign(Align::Center);
    dot.style_context().add_class("pulse-dot");
    dot.set_tooltip_text(Some("Connected"));

    let spinner = Spinner::new();
    spinner.set_valign(Align::Center);
    spinner.set_no_show_all(true);
    spinner.set_visible(false);

    top.pack_start(&signal_image, false, false, 0);
    top.pack_start(&text_box, true, true, 0);
    top.pack_start(&dot, false, false, 0);
    top.pack_start(&spinner, false, false, 0);

    let device_row = GtkBox::new(Orientation::Horizontal, 8);
    device_row.style_context().add_class("device-row");
    let device_label = Label::new(Some("Interface"));
    let device_combo = ComboBoxText::new();
    device_combo.set_hexpand(true);
    device_row.pack_start(&device_label, false, false, 0);
    device_row.pack_start(&device_combo, true, true, 0);

    // 2x2 grid instead of one row so four buttons fit and adapt to the window width.
    let actions = Grid::new();
    actions.set_column_homogeneous(true);
    actions.set_row_homogeneous(true);
    actions.set_column_spacing(8);
    actions.set_row_spacing(8);
    let scan_btn = Button::with_label("Scan");
    scan_btn.style_context().add_class("btn");
    scan_btn.style_context().add_class("primary");
    let hidden_btn = Button::with_label("Hidden network");
    hidden_btn.style_context().add_class("btn");
    hidden_btn.set_tooltip_text(Some("Connect to a hidden network"));
    let disconnect_btn = Button::with_label("Disconnect");
    disconnect_btn.style_context().add_class("btn");
    let power_btn = Button::with_label("Turn Wi-Fi on");
    power_btn.style_context().add_class("btn");
    power_btn.style_context().add_class("primary");
    for btn in [&scan_btn, &hidden_btn, &disconnect_btn, &power_btn] {
        btn.set_hexpand(true);
    }
    actions.attach(&scan_btn, 0, 0, 1, 1);
    actions.attach(&hidden_btn, 1, 0, 1, 1);
    actions.attach(&disconnect_btn, 0, 1, 1, 1);
    actions.attach(&power_btn, 1, 1, 1, 1);

    header.pack_start(&top, false, false, 0);
    header.pack_start(&device_row, false, false, 0);
    header.pack_start(&actions, false, false, 0);
    root.pack_start(&header, false, false, 0);

    let error_label = Label::new(None);
    error_label.set_xalign(0.0);
    error_label.set_line_wrap(true);
    error_label.set_max_width_chars(44);
    error_label.set_no_show_all(true);
    error_label.set_visible(false);
    error_label.style_context().add_class("error");
    root.pack_start(&error_label, false, false, 0);

    let empty_label = Label::new(Some("Loading…"));
    empty_label.set_line_wrap(true);
    empty_label.set_justify(gtk::Justification::Center);
    empty_label.set_no_show_all(true);
    empty_label.set_visible(false);
    empty_label.style_context().add_class("empty");
    root.pack_start(&empty_label, false, false, 0);

    let scroll = ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_shadow_type(ShadowType::None);
    scroll.set_vexpand(true);
    scroll.style_context().add_class("net-scroll");
    let list = ListBox::new();
    list.set_selection_mode(SelectionMode::None);
    list.set_activate_on_single_click(false);
    list.style_context().add_class("net-list");
    scroll.add(&list);
    root.pack_start(&scroll, true, true, 0);

    let ui = Ui {
        window: window.clone(),
        signal_image,
        title,
        subtitle,
        dot,
        spinner,
        scan_btn: scan_btn.clone(),
        hidden_btn: hidden_btn.clone(),
        disconnect_btn: disconnect_btn.clone(),
        power_btn: power_btn.clone(),
        device_row,
        device_combo: device_combo.clone(),
        error_label,
        list,
        empty_label,
        networks: Rc::new(RefCell::new(Vec::new())),
        busy: Rc::new(Cell::new(false)),
        powered: Rc::new(Cell::new(true)),
        connected: Rc::new(Cell::new(false)),
        selected_device: Rc::new(RefCell::new(None)),
        syncing_device: Rc::new(Cell::new(false)),
        anim,
    };

    {
        let ui = ui.clone();
        scan_btn.connect_clicked(move |_| ui.refresh(true));
    }
    {
        let ui = ui.clone();
        hidden_btn.connect_clicked(move |_| ui.show_hidden_dialog());
    }
    {
        let ui = ui.clone();
        device_combo.connect_changed(move |combo| {
            if ui.syncing_device.get() {
                return;
            }
            let Some(text) = combo.active_text() else {
                return;
            };
            let device = text.to_string();
            if ui.selected_device.borrow().as_deref() == Some(device.as_str()) {
                return;
            }
            *ui.selected_device.borrow_mut() = Some(device);
            ui.refresh(false);
        });
    }
    {
        let ui = ui.clone();
        disconnect_btn.connect_clicked(move |_| ui.disconnect_now());
    }
    {
        let ui = ui.clone();
        power_btn.connect_clicked(move |_| ui.power_on());
    }
    window.connect_delete_event(|_, _| {
        gtk::main_quit();
        gtk::glib::Propagation::Proceed
    });

    window.show_all();
    ui.device_row.hide();
    ui.set_busy(false);
    ui.apply_status(&Status {
        device: String::new(),
        state: "disconnected".into(),
        powered: true,
        ..Default::default()
    });
    ui.load_devices();
    gtk::main();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_input_validation() {
        assert_eq!(
            validate_hidden("  cafe  ", ""),
            Ok(("cafe".to_string(), None))
        );
        assert_eq!(
            validate_hidden("cafe", "correct-horse"),
            Ok(("cafe".to_string(), Some("correct-horse".to_string())))
        );
        assert!(validate_hidden("   ", "").is_err());
        assert!(validate_hidden("cafe", "short").is_err());
    }
}
