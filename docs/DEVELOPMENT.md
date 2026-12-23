# Vývoj

Poznámky pro údržbu. Uživatelská dokumentace je v [`../README.md`](../README.md)
a problémy z provozu v [`TROUBLESHOOTING.md`](TROUBLESHOOTING.md).

## Struktura

```
Cargo.toml                 workspace, release profil, sdílené závislosti
Cargo.lock                 trackovaný (reprodukovatelný build)
deny.toml                  cargo-deny: advisories, bans, licenses, sources
crates/iwd-core/
  src/lib.rs               veřejné API, typy Status/Network, Error, testy
  src/dbus.rs              zbus backend + D-Bus agent pro passphrase
  src/iwctl.rs             iwctl fallback a parsery výstupu + testy
crates/iwd-applet/
  src/main.rs              --genmon (výchozí), --json, --toggle, --help
crates/iwd-gui/
  src/main.rs              GTK3 okno, CSS, dialogy, worker vlákna
docs/                      tento soubor a troubleshooting
```

Závislosti jsou v `[workspace.dependencies]` v kořenovém `Cargo.toml`.
Crates používají `workspace = true`; výjimka je `async-channel` jen v
`iwd-gui`. `iwd-core` je v crate manifestech uvedené s `version = "0.1.0"` i
`path` — `cargo deny` jinak hlásí wildcard závislost.

Toolchain: Rust 1.100.1, edition 2024 (workspace `resolver = "3"`).
`rust-version = "1.100"` je v `[workspace.package]`.

## Build a kontrola

```bash
cargo check --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --release
cargo audit
cargo deny check
```

Release profil v kořenovém `Cargo.toml`:

```toml
[profile.release]
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

LTO je pomalé (~2,5 minuty na tomto stroji), ale binárky mají ~1,2–1,3 MB.

Ověření výstupu appletu:

```bash
target/release/iwd-applet --genmon | python3 -c \
  'import sys,xml.etree.ElementTree as ET; ET.fromstring("<r>"+sys.stdin.read()+"</r>"); print("OK")'
target/release/iwd-applet --json | python3 -m json.tool >/dev/null
```

Měření appletu (bez `/usr/bin/time`, ten na stroji není): použij
`python3` s `os.wait4` a `ru_maxrss`, případně `time.perf_counter()`.
Měření GUI: spusť `target/release/iwd-gui` na pozadí, přečti
`/proc/$PID/status` (`VmRSS`) a `/proc/$PID/smaps_rollup` (`Pss`), pak `kill`.

## iwd-core

Všechno je synchronní. GUI si `Iwd` vytváří ve worker vlákně, applet je
krátkodobý proces. Datové typy (`Status`, `Network`) jsou `Serialize` i
`Deserialize` — `--json` je jen `serde_json::to_string_pretty(&status)`.

### D-Bus backend (`dbus.rs`)

- `discover()`: `org.freedesktop.DBus.ObjectManager.GetManagedObjects` na `/`
  v destinaci `net.connman.iwd`, najde první objekt implementující
  `net.connman.iwd.Station`.
- `status()`: čte properties `Station` (`State`, `ConnectedNetwork`,
  `Scanning`, `Powered`), `ConnectedNetwork` je object path na `Network`
  objekt, ze kterého bere `Name`, `Type`, `SignalStrength`; IPv4 doplní
  `ipv4_for(device)`.
- `list_networks()`: `Station.GetOrderedNetworks` vrací pole dvojic
  `(object_path, int16 rssi)` kde RSSI je v setinách dBm (`-5600` = -56 dBm).
  Pro každý objekt přečte `Name`, `Type`, `KnownNetwork`; jméno porovná se
  stavem kvůli `connected`.
- `scan()`: `Station.Scan()`. Chybu `Busy`/`InProgress` bere `lib.rs` jako
  úspěch. `scan_and_wait()` pošle scan, počká 350 ms, pak polluje `Scanning`
  každých 250 ms do timeoutu (výchozí 10 s v GUI).
- `connect(device, ssid, passphrase)`: vytvoří `Proxy` na `net.connman.iwd.AgentManager`
  na `/net/connman/iwd`, zaregistruje lokální agent objekt
  (`Agent::new(passphrase)`) na `/org/iwd_xfce/Agent` a zavolá
  `Station.Connect(network_path)`. Agent implementuje
  `RequestPassphrase(object)` přes `#[zbus::interface]`. Po dokončení se
  registrace zruší.
- `forget(ssid)`: `KnownNetwork.Forget()` na objektu známé sítě.
- `set_powered(device, on)`: `Station.Powered` přes `Properties.Set`.

Pozor na zbus 6: blocking API neexistuje, používá se `zbus::block_on`;
`Proxy::new(&conn, dest, path, iface).await`; builder settery vrací `Self`,
ne `Result`; `OwnedVariant` umí `TryFrom<&OwnedVariant>` jen pro `&str`/`bool`,
pro `String` je potřeba `try_clone()`.

### iwctl fallback (`iwctl.rs`)

Použije se, když D-Bus `discover()` selže. Parsery jsou testované na
fixturách z reálného `iwctl`:

- `strip_ansi()` odstraní CSI i OSC sekvence.
- `parse_networks()` čte sloupce z hlavičky tabulky; když je řádek delší než
  hlavička (dlouhé SSID posunou sloupce), parsuje zprava: poslední token je
  signál, před ním security (i víceslovné `wep (unsupported)`), zbytek SSID.
- Signál: `rssi-dbms` dává `-4400` = -44 dBm, `rssi_to_percent()` přepočítá
  na 0..=100. Starší výstup s hvězdičkami dá `rssi: None` a odhad procent.
- Skryté sítě: prázdný název → `ssid: ""`, `hidden: true`. GUI je zobrazí jako
  „Skrytá síť“ bez tlačítka Připojit.
- `connect()` volá `iwctl --dont-ask --passphrase <heslo> station <dev> connect <ssid>`
  (nebo bez `--passphrase` pro otevřené sítě). SSID je samostatný argument
  `Command::arg`, žádný shell.

### Přidávání nových operací

Do `Iwd` přidej metodu, která přepne podle `self.backend`, a implementuj ji v
`dbus.rs` i `iwctl.rs`. Chybové stavy mapuj na `Error` v `lib.rs` (D-Bus
`MethodError` názvy `net.connman.iwd.*` jsou přeložené v `map_dbus`).
Když přidáš typ s poli, dej jim `#[serde(skip_serializing_if = "Option::is_none")]`
jako u `Status`, ať JSON není plný `null`.

## iwd-applet

`main.rs` je malý dispatcher podle `std::env::args().nth(1)`:

- bez argumentu nebo `--genmon`: `Iwd::new().and_then(|i| i.status())`, výstup
  `render_genmon` — `<icon>`, `<iconclick>iwd-gui</iconclick>`, `<tool>` (žádný
  `<txt>`, panel zobrazí jen ikonu). Při chybě `render_error` vypíše
  disconnected ikonu se stejným `<iconclick>`.
- `--json`: stav jako pretty JSON; při chybě `{"error": "..."}` a exit 1.
- `--toggle`: `toggle_power()` (přepne rádio) a vypíše stav.
- `-h`/`--help` a neznámý argument (exit 2).

`escape_xml` v `main.rs` escapuje `& < >` i v tooltipu a nahrazuje kontrolní
znaky < 0x20 (mimo `\t \n \r`, které XML 1.0 nepovoluje jinde než v textu —
stejně se hodí je nahradit mezerou). Ikony podle procent: ≥75 excellent,
≥50 good, ≥25 ok, jinak weak; disconnected/acquiring mají vlastní ikonu.
Testy pokrývají escaping a renderování stavů (včetně toho, že výstup
neobsahuje `<txt>`).

## iwd-gui

GTK3 (`gtk` 0.19, `glib` 0.22). Jediný soubor `main.rs`, žádné `.ui` soubory.
Styly jsou v `const CSS` (tmavé barvy, `@keyframes pulse` na opacity,
`.fade-in` s `transition: opacity`). GTK3 CSS neumí `transform`, takže žádné
posuny/scale v CSS nejsou; `box-shadow` funguje.

### Vlákna

GTK widgety nejsou `Send`. Vzor pro každou síťovou operaci:

```rust
fn spawn_bg<T, F, D>(work: F, done: D)
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
    D: FnOnce(Result<T, String>) + 'static,
{
    // bounded(1) kanál, std::thread::spawn(work), výsledek pošle tx,
    // hlavní vlákno poslouchá přes glib::spawn_future_local(async move { ... })
}
```

`done` se volá v hlavním vlákně (přes `glib::spawn_future_local`), takže v
něm můžeš sahat na widgety. `glib::MainContext::invoke` nejde použít — chce
`Send + 'static` closure, a widgety `Send` nejsou.

`refresh(scan)` vytvoří nový `Iwd`, případně zavolá `scan_and_wait(10 s)`,
pak `status()` a `list_networks()`. Během toho `set_busy(true)` zobrazí
spinner a vypne tlačítka. Chyby jdou do error labelu (`set_error`).

### Dialog pro heslo

`show_password_dialog` vytvoří `gtk::Dialog::new()` (ne
`Dialog::with_buttons` — v gtk-rs 0.19 je neimplementované), přidá tlačítka
`add_button`, vstup s `visibility(false)`, error label a validuje aspoň
8 znaků před zavoláním `connect_now`. Po úspěchu se dialog zavře a reload.
Pro otevřenou síť se `connect_now` volá rovnou s `None`.

### Animace

`animations_enabled()` kontroluje `GTK_ANIMATION` (0/false/off → vypnuto) a
`gtk::Settings::default().is_gtk_enable_animations()`. Když jsou vypnuté, okno
dostane CSS třídu `no-anim` a spinner se nezobrazuje.

### Ladění UI

```bash
GDK_BACKEND=x11 target/release/iwd-gui
```

CSS chyby se vypisují na stderr (`chyba CSS: ...`) — při startu zkontroluj,
že log je prázdný. Rychlý test, že okno naběhne a nespadne:

```bash
GDK_BACKEND=x11 timeout 3 target/release/iwd-gui; echo "exit=$?"   # 124 = OK
```

## Co nedělat při testování na vývojovém stroji

- Nespouštět `iwd-applet --toggle`, `iwctl station ... disconnect/connect`
  ani `forget` proti reálnému HW — odpojí to stroj a `--toggle` navíc mění
  jméno rozhraní.
- Neměnit `/etc/iwd/main.conf`, `/etc/systemd/network/*` ani DHCP nastavení.
  Síť na tomto stroji je funkční přes `systemd-networkd`.
- Read-only jsou: `iwd-applet --genmon`, `--json`, `iwctl device list`,
  `iwctl station <dev> show`, `iwctl station <dev> get-networks rssi-dbms`,
  `cargo test`, `cargo audit`, `cargo deny check`.

Pro testování connect/forget bez HW existuje `iwd` testovací režim s
`mac80211_hwsim` (virtuální rádia), ale vyžaduje root a nehodí se na
produkční stroj, kde iwd spravuje skutečný adaptér.
