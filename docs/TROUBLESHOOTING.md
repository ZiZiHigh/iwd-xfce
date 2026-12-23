# Troubleshooting

Practical notes from development and operation on Arch Linux with XFCE4. Most
commands are read-only; those that change system state are marked.

## NetworkManager vs iwd

Typical symptom: `iwctl station wlan0 connect ...` finishes, but the connection
drops shortly after, or networks behave strangely in `iwctl`. Two managers are
running at once (NetworkManager, `wpa_supplicant`, `dhcpcd`, and `iwd`).

```bash
systemctl is-active iwd NetworkManager wpa_supplicant dhcpcd
rfkill list
iwctl device list
```

What to do (changes system state):

```bash
sudo systemctl disable --now NetworkManager
sudo systemctl disable --now wpa_supplicant
sudo systemctl enable --now iwd
sudo rfkill unblock wifi
```

`net.connman.iwd` on the system bus uses its own D-Bus policy. On Arch it is in
`/usr/share/dbus-1/system.d/iwd-dbus.conf` and only allows `root` and the
`wheel` and `network` groups. Check your groups:

```bash
id
# uid=1000(jirka) gid=1000(jirka) groups=...,998(wheel)
```

If the user is in neither `wheel` nor `network`, `iwctl` and the applet/GUI
get access denied. Add the user to a group and log in again (or restart the
session). Network operations then go through the system D-Bus with no `sudo`
or `pkexec` needed.

## Connected but no IP address

`iwctl station wlan0 show` says `State: connected`, but `ip -br addr show
wlan0` has no IPv4. That means DHCP failed, not Wi-Fi.

On the development machine IP addresses are assigned by `systemd-networkd`
(`/etc/systemd/network/20-wlan.network`, `DHCP=yes`) and `iwd` has
`EnableNetworkConfiguration` off (default). Check:

```bash
systemctl is-active systemd-networkd
networkctl status wlan0
journalctl -u iwd -u systemd-networkd -b --no-pager | tail -50
```

The other option is to let `iwd` handle DHCP:

```ini
# /etc/iwd/main.conf
[General]
EnableNetworkConfiguration=true

[Network]
NameResolvingService=systemd
```

But then the same interface must not also be managed by `systemd-networkd` or
`dhcpcd`. Pick one path. After changing the configuration:

```bash
sudo systemctl restart iwd
```

Note: the IPv4 address cannot be read directly from iwd's D-Bus `Station`
properties (it isn't there in iwd 3.12). `iwd-core` reads it via `getifaddrs`
and matches by device name. `iwctl station show` prints it the same way.

## `iwctl scan` returns stale or empty results

`Scan` is asynchronous. `iwctl station wlan0 scan` just sends the request and
exits immediately. If you call `get-networks` right away, you get the previous
list (or an empty one). iwd also rate-limits scans and returns
`Busy`/`InProgress` when called too often.

`iwd-core::scan_and_wait()` therefore:

1. calls `Scan`,
2. waits 350 ms,
3. polls `Station.Scanning` every 250 ms until it is `false` (timeout 10 s).

For manual debugging:

```bash
iwctl station wlan0 scan
sleep 3
iwctl station wlan0 get-networks rssi-dbms
```

`get-networks rssi-dbms` is important: instead of stars it prints the value in
hundredths of dBm (`-4400` = -44 dBm). The fallback parser in `iwctl.rs` uses
it.

## Interactive `iwctl` passphrase prompt

`iwctl station wlan0 connect MyNet` prompts for a passphrase on stdin. From a
GUI or script that means waiting forever or a broken output. Always use the
non-interactive form:

```bash
iwctl --dont-ask --passphrase 'secret-pass' station wlan0 connect 'My Net'
```

Order matters: `--passphrase` and `--dont-ask` must come before the command
(`getopt_long` processes them at the beginning). The SSID is passed as a
single argument, so spaces work without extra escaping. In Rust that is
`Command::arg(ssid)`, not a shell string.

The primary path in `iwd-core` is the D-Bus agent: on `Network.Connect()` iwd
asks for `RequestPassphrase(o)` on our object `/org/iwd_xfce/Agent`. The
`iwctl` fallback is only used when D-Bus is completely unavailable.

## Parsing `iwctl` output

`iwctl` output is not a machine format. Things to watch out for:

- **ANSI codes** — tables contain `\x1b[1;90m`, `\x1b[90m`, `\x1b[0m`. Before
  parsing, `strip_ansi()` removes them (CSI and OSC sequences).
- **Fixed columns** — the header `Network name  Security  Signal` defines the
  column positions. Data rows have 6 characters before the name (2 spaces +
  optional `>` marker). Beware: UTF-8 characters are bytes and columns are
  byte-based too, so naive `char` indexing breaks names with diacritics.
  `slice()` respects char boundaries.
- **Long SSIDs** — when an SSID exceeds the column width (32 bytes), `printf
  %-32s` doesn't truncate it and shifts `Security` and `Signal` to the right.
  The parser detects this from line length and switches to a right-side
  fallback: the last token is signal, before it security (including
  `wep (unsupported)`), the rest is the SSID.
- **Hidden networks** — the row has an empty name. `Network { hidden: true,
  ssid: "" }` and the GUI shows "Hidden network" without a Connect button.
- **Stars instead of dBm** — older output or without `rssi-dbms`: `*` = 25 %,
  `**` = 50 %, `***` = 75 %, `****` = 100 %. The exact RSSI is then missing
  (`rssi: None`).
- **`No networks available`** — the table may have a header and zero rows;
  the parser returns an empty `Vec`, not an error.

Parser tests are in `crates/iwd-core/src/iwctl.rs` (`cargo test -p iwd-core`)
and include real fixtures with ANSI codes, UTF-8, spaces, and long SSIDs.

## GTK3 and threads

GTK is not thread-safe. Calling `gtk::Label::set_text`, creating widgets, or
opening a dialog from a worker thread crashes (`SIGSEGV`) or randomly corrupts
state. This also applies to `glib::idle_add_local_once` — it may only be called
from the thread that owns the main context.

How `iwd-gui` does it:

- the worker thread only does `Iwd::new()`, `scan_and_wait()`,
  `list_networks()`, etc., and sends the result over
  `async_channel::bounded(1)`,
- the main thread has `glib::spawn_future_local(async move { rx.recv().await
  ... })` and updates widgets there.

Why not `glib::MainContext::invoke`: it requires `FnOnce() + Send + 'static`,
but `gtk::Widget` is not `Send` in gtk-rs 0.19. `async-channel` is a small
dependency and solves it without polling or `unsafe`.

Network operations can take a long time: `Network.Connect()` also waits for
DHCP (iwd documentation mentions ~30 s per BSS). That's why it must not run on
the GTK main thread. While busy, a spinner is shown and buttons are disabled.

## XFCE Genmon XML

`xfce4-genmon-plugin` reads stdout as XML. If data contains `&`, `<`, or `>`
(e.g. SSID `Kav&rna <5G>` in the tooltip), it must be escaped, otherwise the
plugin rejects the XML and the panel shows nothing or a stale value.

`iwd-applet` prints only `<icon>`, `<iconclick>`, and `<tool>` — no `<txt>`.
It escapes `tool` (`escape_xml`) and drops control characters < 0x20 except
`\t`, `\n`, `\r`, which aren't valid in XML 1.0. Verify:

```bash
iwd-applet --genmon | xmllint --noout -
iwd-applet --genmon
```

If newlines are missing in `tool` or text runs together, check that the output
isn't wrapped by a shell and that "Run in terminal" isn't checked in Genmon
properties. Icon clicks are handled by `<iconclick>iwd-gui</iconclick>` (in
genmon 4.3.0 `<click>` refers to `<img>`, not `<icon>` — that's why clicking
the icon did nothing with `<click>`). It launches `iwd-gui` from the panel's
`PATH`; if the panel can't find the binary, put it in `/usr/local/bin` and
restart the panel (`xfce4-panel -r`).

## Build: missing `pkg-config` or `gtk3`

`cargo build` may fail with:

```
error: failed to run custom build command for `gtk-sys v0.19.0`
The system library `gtk+-3.0` required by crate `gtk-sys` was not found.
The file `gtk+-3.0.pc` needs to be installed...
```

Install `pkgconf` (provides `pkg-config`) and GTK3 development files:

```bash
sudo pacman -S --needed pkgconf gtk3
pkg-config --modversion gtk+-3.0   # 3.24.52 on this machine
```

The same error appears when `PKG_CONFIG_PATH` is broken. `cargo-audit` and
`cargo-deny` are in the Arch repos:

```bash
sudo pacman -S --needed cargo-audit cargo-deny
```

## Rust toolchain

After a fresh `rustup` install with no toolchain:

```
error: rustup could not choose a version of rustc to run, because one wasn't specified explicitly, and no default is configured.
```

Fix:

```bash
rustup default stable
rustc --version   # 1.100.1 (20ddd0171 2026-11-25)
```

If the first `rustup default stable` is interrupted (e.g. Ctrl+C), a partial
directory remains and `rustc --version` reports `error reading rustc version`.
`rustup update stable` fixes the components.

## Permissions, polkit, and launching from the panel

`xfce4-panel` inherits the session environment, but not the environment of the
terminal where you exported something. Typical issues:

- `iwd-applet` works in the panel, `--toggle` from a terminal doesn't:
  different `PATH` or the user isn't in `wheel`/`network`.
- clicking the icon does nothing: the XML has `<click>` instead of
  `<iconclick>`, or `iwd-gui` isn't in the panel's `PATH`.
- the applet works from a terminal but reports an error in the panel
  (`AccessDenied` in the tooltip): the D-Bus policy only allows `root`,
  `wheel`, `network`.
- iwd's D-Bus is on the system bus (`/run/dbus/system_bus_socket`). If your
  environment sets `DBUS_SYSTEM_BUS_ADDRESS` to something else, `zbus` and
  `iwctl` won't reach iwd.

Our apps don't use `pkexec`. In fact `pkexec` in a non-interactive shell often
fails with `Error creating textual authentication agent: Error opening current
controlling terminal`; that's not an applet bug. Install packages with `sudo
pacman` from a terminal.

## Network device changes name (wlan0 → wlan1/wlan2)

Turning the radio off and on (`iwd-applet --toggle`, `iwctl device ... Powered
off`) re-registers the adapter and the interface name may change, e.g. `wlan0`
to `wlan2`. Never hardcode the interface name. `iwd-core` discovers it on
every run via `GetManagedObjects` (D-Bus) or `iwctl device list` (fallback).

Warning: `iwd-applet --toggle` turns the radio off and disconnects the current
Wi-Fi. That's intentional (a "Wi-Fi on/off" shortcut), but don't bind it to a
panel click without thinking. A panel click should use
`<iconclick>iwd-gui</iconclick>`.

## `cargo-audit` / `cargo-deny` findings

Current project status (2026-12-23): `cargo audit` and `cargo deny check
advisories` are clean (0 vulnerable dependencies, 116 crates in `Cargo.lock`).
`cargo deny check` also passes `bans`, `licenses`, and `sources`; it only warns
about duplicate versions of `windows-sys`/`windows-link` (Windows-only
dependencies of `zbus`/`rustix`, not linked on Linux).

When an advisory appears, output looks like:

```
error[vulnerability]: Marvin Attack: potential key recovery through timing sidechannels
   ┌─ /.../Cargo.lock:...
   │ rsa 0.9.6 registry+https://github.com/rust-lang/crates.io-index
   │ RUSTSEC-2023-0071
```

Workflow:

1. Find out who pulls the crate: `cargo tree -i rsa`.
2. Try an upgrade: `cargo update -p rsa`. If `Cargo.toml` has an old
   major/minor, change it to a newer compatible version.
3. If no fix exists or the dependency is only build-time/unused, replace the
   crate or remove the feature. For example `proc-macro-error`
   (RUSTSEC-2024-0370) is unmaintained; newer crate versions often don't use
   it anymore.
4. Only as a last resort, add an exception with a reason and review date to
   `deny.toml`:

   ```toml
   [advisories]
   ignore = ["RUSTSEC-2023-0071"]
   ```

   For `cargo audit` the same can be done in `.cargo/audit.toml` or one-off
   with `cargo audit --ignore RUSTSEC-2023-0071`. Always treat exceptions as
   debt, not a fix.
5. After changes rerun `cargo audit`, `cargo deny check`, and `cargo test`.

Other common findings:

- **Yanked crate** (`warning: package ... was yanked`): the crate was pulled
  from crates.io but remained in the lockfile. `cargo update -p <crate>`
  usually picks another version.
- **Unmaintained** (`RUSTSEC-2024-0384` etc.): not a CVE, but the crate has no
  maintainer. Upgrade or replace it; take the long-term risk seriously.
- **`cargo deny` licenses**: disallowed license (e.g. a GPL dependency) —
  change `[licenses].allow` only if you actually accept the license, otherwise
  replace the crate.

## Development errors (gtk-rs 0.19 / zbus 6.8)

These errors appeared while writing the code and are resolved:

- `error[E0599]: no method named 'builder' found for struct 'Proxy'` — zbus 6
  removed the blocking API and `Proxy::builder`. Use
  `Proxy::new(&conn, dest, path, iface).await` and `zbus::block_on(...)`.
  `Builder` setters in zbus 6 return `Self`, not `Result`, so no `?` on them.
- `String: TryFrom<&OwnedVariant> is not satisfied` — `TryFrom<&OwnedVariant>`
  only exists for `&str`; for `String`/`OwnedObjectPath` use `v.try_clone()`
  or `<&str>::try_from(v)`.
- `cannot find function Inhibit in crate gtk` — gtk-rs 0.19 uses
  `glib::Propagation::Proceed|Stop` instead of `gtk::Inhibit`.
- `Dialog::with_buttons` is unimplemented in gtk-rs 0.19 (`Unimplemented`);
  build dialogs from `Dialog::new()` + `add_button()`.
- `CSS error: <data>:116:13 'transform' is not a valid property name` — GTK3
  CSS doesn't know `transform`. Row fade-in is therefore only `opacity` +
  `transition: opacity 220ms ease`; pulsing is `@keyframes` on `opacity`.
  `box-shadow` is accepted by GTK3 CSS.
- `gtk::Settings::default().is_gtk_enable_animations()` needs the
  `gtk::prelude::*` import; the value can be `None` when there is no default
  screen yet.
