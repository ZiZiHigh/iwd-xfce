# iwd-xfce

Wi-Fi applet for the XFCE panel and a small GTK3 app for managing connections
through [iwd](https://iwd.wiki.kernel.org/) (iNet Wireless Daemon) on Arch
Linux. Everything is written in Rust, edition 2024.

![iwd-gui screenshot](docs/assets/screenshot.png)

The workspace has three crates:

| Crate | What it is |
|-------|------------|
| `iwd-core` | Library: D-Bus backend via `zbus` (primary) and an `iwctl` fallback. Synchronous API. |
| `iwd-applet` | CLI for `xfce4-genmon-plugin` (`--genmon` default, `--json`, `--toggle`). |
| `iwd-gui` | GTK3 window 400×520 with a dark theme, network list, scan, connect, and forget. |

The applet is stateless: each invocation reads the state from iwd, prints XML,
and exits. Genmon calls it periodically (default 5 s), so no daemon is running.

## Requirements

- Arch Linux with `iwd` (tested with 3.12) and XFCE (X11)
- `xfce4-genmon-plugin` (4.3.0)
- Build dependencies: `rustc`/`cargo` 1.100+, `pkgconf`, `gtk3`
- The user must be in the `wheel` or `network` group — the D-Bus policy in
  `/usr/share/dbus-1/system.d/iwd-dbus.conf` only allows `root` and those two
  groups to talk to `net.connman.iwd`. Check with `id`.

```bash
sudo pacman -S --needed iwd xfce4-genmon-plugin gtk3 pkgconf
rustc --version   # 1.100.1 (edition 2024)
```

Build:

```bash
cargo build --release
# binaries: target/release/iwd-applet and target/release/iwd-gui
```

Tests and audit:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo audit
cargo deny check
```

`cargo-audit` and `cargo-deny` are in the Arch repos (`sudo pacman -S --needed
cargo-audit cargo-deny`). The `cargo deny` configuration is in `deny.toml`.

## Installing the applet in the XFCE panel

1. Put the binaries somewhere in the panel's `PATH` (e.g. `/usr/local/bin`).
   The `<iconclick>` tag in the XML runs `iwd-gui` from the panel's `PATH`, so
   both binaries must be there. On this machine the panel's `PATH` does not
   include `~/.local/bin`, but it does include `/usr/local/bin`:
   ```bash
   sudo install -m755 target/release/iwd-applet target/release/iwd-gui /usr/local/bin/
   ```
2. Right-click the panel → **Panel** → **Add New Items…** → **Generic Monitor
   (Genmon)**.
3. Open the item's properties (right-click → **Properties**):
   - **Command**: `iwd-applet --genmon` (or just `iwd-applet`)
   - **Period**: `5` s
   - **Label**: leave empty
   - **Run in terminal**: off
4. Clicking the icon launches `iwd-gui`.

The applet prints only `<icon>`, `<iconclick>`, and `<tool>` — the panel shows
just the Wi-Fi icon with no text. The icon is symbolic from the theme
(`network-wireless-signal-*-symbolic`) and changes with signal strength:
≥75 % excellent, ≥50 % good, ≥25 % ok, otherwise weak; connecting and
disconnected states have their own icons. The tooltip shows SSID, IP address,
signal percentage and dBm, security, device, and state. Both tooltip text and
error messages are XML-escaped. Quick check without the panel:

```bash
iwd-applet --genmon | xmllint --noout -    # or just look at it
iwd-applet --json | python3 -m json.tool
```

`--toggle` turns the Wi-Fi radio on or off. Note: turning the radio off
disconnects the current network and the adapter may get a different interface
name after powering back on (`wlan0` → `wlan2`). Don't bind it to a panel click
unless you want that.

## GUI

`iwd-gui` opens a window with the connection status, current network, nearby
networks sorted by signal, and buttons **Scan**, **Hidden network**,
**Disconnect**, **Turn Wi-Fi on**, plus **Forget** for known networks. Connecting to a secured
network asks for a passphrase (validated to at least 8 characters); open
networks connect directly. **Hidden network** opens a dialog for a hidden network's
SSID and an optional passphrase (at least 8 characters when present).

When the machine has more than one Wi-Fi interface, an **Interface** selector
appears at the top and all GUI operations act on the selected interface. With
a single interface the selector is hidden.

Network operations run on a worker thread outside the GTK main loop; while
busy, a spinner is shown and buttons are disabled.

Animations (row fade-in and pulsing dot) are turned off when `GTK_ANIMATION=0`
or when animations are disabled in GTK (`gtk-enable-animations=false`).

## iwd and DHCP configuration

This project does not modify any system configuration. On the development
machine `iwd` manages Wi-Fi and IP addresses are assigned by
`systemd-networkd` (`/etc/systemd/network/20-wlan.network`, `DHCP=yes`); `iwd`
has `EnableNetworkConfiguration` off (the default).

Two options (pick one, don't mix them):

- **DHCP via `systemd-networkd`** (current setup): `iwd` only connects the
  link, `20-wlan.network` with `DHCP=yes` assigns the address. Nothing else is
  needed in `/etc/iwd/main.conf`.
- **DHCP directly in `iwd`**:

  ```ini
  # /etc/iwd/main.conf
  [General]
  EnableNetworkConfiguration=true

  [Network]
  NameResolvingService=systemd
  ```

  In that case the same interface must not be managed by `systemd-networkd` or
  `dhcpcd`. After changing the config: `sudo systemctl restart iwd`.

`NetworkManager` and `wpa_supplicant` must not be running at the same time
(they fight with iwd over the interface). Check:

```bash
systemctl is-active iwd systemd-networkd NetworkManager wpa_supplicant dhcpcd
iwctl device list
iwctl station wlan2 show
```

## How it works

- **`iwd-core`** first tries D-Bus (`zbus`) on the system bus: it finds the
  `Station` via `GetManagedObjects` at `/` (object `net.connman.iwd`), reads
  state from `Station` properties and the network list from
  `GetOrderedNetworks` (RSSI in hundredths of dBm). For passphrases it
  registers its own `net.connman.iwd.Agent` at `/org/iwd_xfce/Agent`, so there
  is no need to parse `iwctl` output. IPv4 isn't exposed as a `Station`
  property, so it is read via `libc::getifaddrs` by interface name.
- If D-Bus is unavailable (e.g. missing permissions or iwd not running),
  `iwd-core` falls back to the `iwctl` CLI. The parser handles ANSI codes,
  UTF-8, spaces in SSIDs, long names, and hidden networks; it uses
  `get-networks rssi-dbms`. When connecting it calls
  `iwctl --dont-ask --passphrase ...` so it never prompts on stdin.
- The interface name is never hardcoded — available interfaces are discovered
  on every run (`Iwd::devices()`), and operations target a specific interface
  (`Iwd::with_device()`); the GUI lets you pick one when there are several.
- Hidden networks can be joined via `Iwd::connect_hidden()` (D-Bus
  `Station.ConnectHiddenNetwork`, `iwctl station <dev> connect-hidden`).

## Performance (measured 2026-12-23 on the development machine)

| | Target | Measured |
|---|---|---|
| `iwd-applet --genmon` time | < 50 ms | ~4–5 ms (5 runs, including the D-Bus call) |
| `iwd-applet` RSS | < 5 MB | ~3.0 MB (max RSS via `wait4`) |
| `iwd-gui` RSS | < 35 MB | 48 MB VmRSS; PSS 12.7 MB, private anonymous 8.4 MB |
| `iwd-gui` window size | 400×520 | 400×520 |

The GUI's VmRSS is high mainly because of shared GTK3 libraries (`RssFile`
~39 MB, `Pss` ~4 MB). The app's private memory is 8.4 MB. Applet numbers are
from the release build (`opt-level = "z"`, `lto = "fat"`, `strip = true`).

## Security

- **`cargo audit`** (2026-12-23): 0 vulnerabilities, 116 crates in
  `Cargo.lock`, advisory DB 1689 entries.
- **`cargo deny check`** (advisories, bans, licenses, sources): all `ok`.
  Allowed licenses: MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception,
  Unicode-3.0. The duplicate `windows-sys`/`windows-link` versions are only
  warnings — they are Windows-only dependencies of `zbus`/`rustix` and are
  not linked on Linux.
- `cargo deny check` also enforces `deny.toml` (wildcard dependencies denied,
  unknown registries/git denied). `Cargo.lock` is tracked, so builds are
  reproducible; Dependabot (`.github/dependabot.yml`) reports new versions
  weekly.
- **Passphrases**: the D-Bus backend never puts the passphrase on a command
  line (it goes through the D-Bus agent); with the `iwctl` fallback it is
  visible in `argv` for the lifetime of the process, but `iwctl` has no other
  non-interactive way. It is never stored or logged by this project.
- **Permissions**: the app does not run as root and does not use
  `pkexec`/`sudo`. It relies on the iwd D-Bus policy (`wheel`/`network`
  groups).
- **Input**: SSID and passphrase from the GUI go to D-Bus/`Command::arg`, not
  through a shell. The applet XML escapes `&`, `<`, `>` and drops control
  characters outside `\t \n \r`, so an SSID like `Kav&rna <5G>` doesn't break
  genmon.
- **Unsafe**: the only `unsafe` is the `libc::getifaddrs`/`freeifaddrs` call
  in `iwd-core::ipv4_for` (null checks and proper deallocation).
- Advisory/audit workflow and findings are in
  [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md).

## Documentation

- [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md) — real issues from
  development and operation: NetworkManager vs iwd, missing IP, scan timing,
  parsing `iwctl`, GTK threads, genmon XML/clicks, CSS in GTK3, cargo audit.
- [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md) — architecture, build, tests,
  where to add things.

## Limitations and untested paths

- Connecting with a passphrase through the D-Bus agent, `connect_hidden`,
  and `forget` have not been tested against a real network (it would
  disconnect the development machine).
- `--toggle` was run once by mistake during development: it turned the radio
  off and the adapter was renamed from `wlan0` to `wlan2`. The code does not
  bind to interface names, but treat the radio behavior as intentional.
- The GUI targets X11 (no Wayland). It should work on Wayland through XWayland,
  but that is untested.
- Wi-Fi standards beyond WPA2/WPA3/open (802.1x enterprise, OWE, WEP) are only
  displayed as labels from the iwd network type; enterprise login is not
  implemented.

## License

MIT — see [`LICENSE`](LICENSE).
