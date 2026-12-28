# Development

Maintenance notes. User documentation is in [`../README.md`](../README.md) and
operational issues in [`TROUBLESHOOTING.md`](TROUBLESHOOTING.md).

## Structure

```
Cargo.toml                 workspace, release profile, shared dependencies
Cargo.lock                 tracked (reproducible builds)
deny.toml                  cargo-deny: advisories, bans, licenses, sources
crates/iwd-core/
  src/lib.rs               public API, Status/Network types, Error, tests
  src/dbus.rs              zbus backend + D-Bus agent for passphrases
  src/iwctl.rs             iwctl fallback and output parsers + tests
crates/iwd-applet/
  src/main.rs              --genmon (default), --json, --toggle, --help
crates/iwd-gui/
  src/main.rs              GTK3 window, CSS, dialogs, worker threads
docs/                      this file, troubleshooting, screenshot
```

Dependencies are in `[workspace.dependencies]` in the root `Cargo.toml`.
Crates use `workspace = true`; the exception is `async-channel` only in
`iwd-gui`. `iwd-core` is listed in crate manifests with both `version = "0.1.0"`
and `path` — otherwise `cargo deny` reports a wildcard dependency.

Toolchain: Rust 1.100.1, edition 2024 (workspace `resolver = "3"`).
`rust-version = "1.100"` is in `[workspace.package]`.

## Build and checks

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
cargo audit
cargo deny check
```

Release profile in the root `Cargo.toml`:

```toml
[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

LTO is slow (~2.5 minutes on this machine), but the binaries are ~1.2–1.3 MB.

Checking the applet output:

```bash
target/release/iwd-applet --genmon | python3 -c \
  'import sys,xml.etree.ElementTree as ET; ET.fromstring("<r>"+sys.stdin.read()+"</r>"); print("OK")'
target/release/iwd-applet --json | python3 -m json.tool >/dev/null
```

Measuring the applet (there is no `/usr/bin/time` on the machine): use
`python3` with `os.wait4` and `ru_maxrss`, or `time.perf_counter()`.
Measuring the GUI: start `target/release/iwd-gui` in the background, read
`/proc/$PID/status` (`VmRSS`) and `/proc/$PID/smaps_rollup` (`Pss`), then `kill`.

## iwd-core

Everything is synchronous. The GUI creates `Iwd` in a worker thread; the
applet is a short-lived process. Data types (`Status`, `Network`) are both
`Serialize` and `Deserialize` — `--json` is just
`serde_json::to_string_pretty(&status)`.

### D-Bus backend (`dbus.rs`)

- `list_devices()`: `org.freedesktop.DBus.ObjectManager.GetManagedObjects` at
  `/` on destination `net.connman.iwd`, collects every object implementing
  `net.connman.iwd.Station` and returns the sorted interface names from its
  `Device.Name`. `find_station(objects, device)` selects the station by name;
  every operation (`status`, `list_networks`, `scan`, `connect`,
  `connect_hidden`, `disconnect`, `set_powered`) uses it, so multiple adapters
  are addressed independently.
- `status()`: reads `Station` properties (`State`, `ConnectedNetwork`,
  `Scanning`, `Powered`); `ConnectedNetwork` is an object path to the `Network`
  object, from which it reads `Name`, `Type`, `SignalStrength`; IPv4 is filled
  in by `ipv4_for(device)`.
- `list_networks()`: `Station.GetOrderedNetworks` returns an array of pairs
  `(object_path, int16 rssi)` where RSSI is in hundredths of dBm (`-5600` =
  -56 dBm). For each object it reads `Name`, `Type`, `KnownNetwork`; compares
  the name with the current state for `connected`.
- `scan()`: `Station.Scan()`. A `Busy`/`InProgress` error is treated as success
  by `lib.rs`. `scan_and_wait()` sends the scan, waits 350 ms, then polls
  `Scanning` every 250 ms until timeout (default 10 s in the GUI).
- `connect(device, ssid, passphrase)`: creates a `Proxy` for
  `net.connman.iwd.AgentManager` at `/net/connman/iwd`, registers a local agent
  object (`Agent::new(passphrase)`) at `/org/iwd_xfce/Agent`, and calls
  `Station.Connect(network_path)`. The agent implements
  `RequestPassphrase(object)` via `#[zbus::interface]`. The registration is
  removed when done.
- `connect_hidden(device, ssid, passphrase)`: trims and validates the SSID,
  registers the agent when a passphrase is supplied, and calls
  `Station.ConnectHiddenNetwork(ssid)` on the selected station.
- `forget(ssid)`: `KnownNetwork.Forget()` on the known network object.
- `set_powered(device, on)`: `Station.Powered` via `Properties.Set`.

Watch out for zbus 6: there is no blocking API, use `zbus::block_on`;
`Proxy::new(&conn, dest, path, iface).await`; builder setters return `Self`,
not `Result`; `OwnedVariant` implements `TryFrom<&OwnedVariant>` only for
`&str`/`bool`, for `String` use `try_clone()`.

### iwctl fallback (`iwctl.rs`)

Used when D-Bus `discover()` fails. Parsers are tested against fixtures from
real `iwctl`:

- `strip_ansi()` removes CSI and OSC sequences.
- `parse_networks()` reads columns from the table header; when a row is longer
  than the header (long SSIDs shift columns), it parses from the right: the
  last token is signal, before it security (including multi-word `wep
  (unsupported)`), the rest is the SSID.
- Signal: `rssi-dbms` gives `-4400` = -44 dBm, `rssi_to_percent()` converts to
  0..=100. Older output with stars gives `rssi: None` and estimated percent.
- Hidden networks: empty name → `ssid: ""`, `hidden: true`. The GUI shows them
  as "Hidden network" without a Connect button.
- `list_devices()` returns sorted station-mode interfaces from `iwctl device
  list`.
- `connect()` calls `iwctl --dont-ask --passphrase <pass> station <dev>
  connect <ssid>` (or without `--passphrase` for open networks).
  `connect_hidden()` uses `connect-hidden <ssid>` the same way. The SSID is a
  separate `Command::arg` argument, no shell.

### Adding new operations

Add a method to `Iwd` that dispatches on `self.backend`, and implement it in
both `dbus.rs` and `iwctl.rs`. Map error states to `Error` in `lib.rs` (D-Bus
`MethodError` names `net.connman.iwd.*` are translated in `map_dbus`). For new
types with optional fields, add
`#[serde(skip_serializing_if = "Option::is_none")]` like in `Status`, so JSON
isn't full of `null`s.

## iwd-applet

`main.rs` is a small dispatcher on `std::env::args().nth(1)`:

- no argument or `--genmon`: `Iwd::new().and_then(|i| i.status())`, output from
  `render_genmon` — `<icon>`, `<iconclick>iwd-gui</iconclick>`, `<tool>` (no
  `<txt>`, so the panel shows only the icon). On error `render_error` prints a
  disconnected icon with the same `<iconclick>`.
- `--json`: state as pretty JSON; on error `{"error": "..."}` and exit 1.
- `--toggle`: `toggle_power()` (toggles the radio) and prints the new state.
- `-h`/`--help` and unknown argument (exit 2).

`escape_xml` in `main.rs` escapes `& < >` in the tooltip and removes control
characters < 0x20 (they aren't valid in XML 1.0; `\t \n \r` are kept). The icon
depends on signal percent: ≥75 excellent, ≥50 good, ≥25 ok, otherwise weak;
disconnected/acquiring states have their own icons. Tests cover escaping and
state rendering (including that the output contains no `<txt>`).

## iwd-gui

GTK3 (`gtk` 0.19, `glib` 0.22). A single `main.rs`, no `.ui` files. Styles are
in `const CSS` (dark colors, `@keyframes pulse` on opacity, `.fade-in` with
`transition: opacity`). GTK3 CSS doesn't support `transform`, so there are no
CSS shifts/scales; `box-shadow` works.

### Threads

GTK widgets are not `Send`. Pattern for every network operation:

```rust
fn spawn_bg<T, F, D>(work: F, done: D)
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
    D: FnOnce(Result<T, String>) + 'static,
{
    // bounded(1) channel, std::thread::spawn(work), sends result via tx,
    // main thread listens via glib::spawn_future_local(async move { ... })
}
```

`done` runs on the main thread (via `glib::spawn_future_local`), so it can
touch widgets. `glib::MainContext::invoke` cannot be used — it requires a
`Send + 'static` closure, and widgets aren't `Send`.

On startup `load_devices()` fetches `Iwd::devices()` in a worker and fills the
**Interface** combo box; the row is hidden when there is only one interface.
The selected device is stored in `selected_device` (`Rc<RefCell<Option<String>>>`)
and every worker opens its backend through `open_selected()` (`Iwd::with_device`
or `Iwd::new`). `syncing_device` suppresses the combo's `changed` handler while
the list is populated programmatically.

`refresh(scan)` opens `Iwd` for the selected interface, optionally calls
`scan_and_wait(10 s)`, then `status()` and `list_networks()`. During that `set_busy(true)` shows a
spinner and disables buttons. Errors go to the error label (`set_error`).

### Passphrase dialog

`show_password_dialog` creates `gtk::Dialog::new()` (not
`Dialog::with_buttons` — that's unimplemented in gtk-rs 0.19), adds buttons
with `add_button`, an entry with `visibility(false)`, an error label, and
validates at least 8 characters before calling `connect_now`. On success the
dialog closes and reloads. For an open network `connect_now` is called directly
with `None`.

### Hidden network dialog

**Hidden network** opens `show_hidden_dialog` with an SSID entry and an optional
passphrase entry. `validate_hidden()` trims the SSID, rejects an empty SSID and
a non-empty passphrase shorter than 8 characters, and returns the values for
`connect_hidden_now()` / `Iwd::connect_hidden()`.

### Animations

`animations_enabled()` checks `GTK_ANIMATION` (0/false/off → disabled) and
`gtk::Settings::default().is_gtk_enable_animations()`. When disabled, the
window gets the `no-anim` CSS class and the spinner is not shown.

### UI debugging

```bash
GDK_BACKEND=x11 target/release/iwd-gui
```

CSS errors are printed to stderr (`CSS error: ...`) — check that the log is
empty on startup. Quick test that the window opens and doesn't crash:

```bash
GDK_BACKEND=x11 timeout 3 target/release/iwd-gui; echo "exit=$?"   # 124 = OK
```

## What not to do when testing on the development machine

- Don't run `iwd-applet --toggle`, `iwctl station ... disconnect/connect`, or
  `forget` against real hardware — it disconnects the machine and `--toggle`
  also changes the interface name.
- Don't change `/etc/iwd/main.conf`, `/etc/systemd/network/*`, or DHCP
  settings. Networking on this machine works through `systemd-networkd`.
- Read-only: `iwd-applet --genmon`, `--json`, `iwctl device list`,
  `iwctl station <dev> show`, `iwctl station <dev> get-networks rssi-dbms`,
  `cargo test`, `cargo audit`, `cargo deny check`.

For testing connect/forget without hardware, iwd supports a test mode with
`mac80211_hwsim` (virtual radios), but it requires root and is not suitable for
a production machine where iwd manages a real adapter.
