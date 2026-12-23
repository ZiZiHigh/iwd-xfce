# Troubleshooting

Praktické poznámky z vývoje a provozu na Arch Linuxu s XFCE4. Většina příkazů je
read-only; ty, co mění stav sítě, jsou označené.

## NetworkManager vs iwd

Typický symptom: `iwctl station wlan0 connect ...` doběhne, ale spojení za chvíli
spadne, nebo se sítě v `iwctl` chovají podivně. Na stroji běží dva správci
najednou (NetworkManager, `wpa_supplicant`, `dhcpcd` a `iwd`).

```bash
systemctl is-active iwd NetworkManager wpa_supplicant dhcpcd
rfkill list
iwctl device list
```

Co s tím (měnit stav systému):

```bash
sudo systemctl disable --now NetworkManager
sudo systemctl disable --now wpa_supplicant
sudo systemctl enable --now iwd
sudo rfkill unblock wifi
```

`net.connman.iwd` na system busu používá vlastní D-Bus policy. Na Archu je v
`/usr/share/dbus-1/system.d/iwd-dbus.conf` povolený přístup jen pro `root` a
skupiny `wheel` a `network`. Ověř si skupiny:

```bash
id
# uid=1000(jirka) gid=1000(jirka) skupiny=...,998(wheel)
```

Když uživatel není ve `wheel` ani `network`, `iwctL` i applet/GUI dostanou
přístup odmítnutý. Řešení je přidat uživatele do skupiny a znovu se přihlásit
(nebo restartovat session). Síťové operace pak jdou přes system D-Bus, žádný
`sudo` ani `pkexec` není potřeba.

## Po připojení není IP adresa

`iwctl station wlan0 show` ukáže `State: connected`, ale `ip -br addr show wlan0`
nemá IPv4. To znamená, že se nepovedl DHCP, ne že selhalo Wi-Fi.

Na tomto stroji IP přiděluje `systemd-networkd` (`/etc/systemd/network/20-wlan.network`,
`DHCP=yes`) a `iwd` má `EnableNetworkConfiguration` vypnuté (default). Kontrola:

```bash
systemctl is-active systemd-networkd
networkctl status wlan0
journalctl -u iwd -u systemd-networkd -b --no-pager | tail -50
```

Druhá varianta je nechat DHCP na `iwd`:

```ini
# /etc/iwd/main.conf
[General]
EnableNetworkConfiguration=true

[Network]
NameResolvingService=systemd
```

Pak ale nesmí stejné rozhraní řešit ještě `systemd-networkd` nebo `dhcpcd`.
Vyber si jednu cestu. Po změně konfigurace:

```bash
sudo systemctl restart iwd
```

Pozn.: z `iwd` D-Bus rozhraní se IPv4 adresa nedá přečíst přímo ze
`Station` properties (v iwd 3.12 tam není). `iwd-core` ji čte přes `getifaddrs`
a páruje podle názvu zařízení. `iwctl station show` ji vypisuje stejně.

## `iwctl scan` vrací staré nebo prázdné výsledky

`Scan` je asynchronní. `iwctl station wlan0 scan` jen pošle požadavek a hned
skončí. Když hned zavoláš `get-networks`, dostaneš předchozí seznam (nebo
prázdný). Navíc iwd scan rate-limituje a při častém volání vrátí chybu
`Busy`/`InProgress`.

`iwd-core::scan_and_wait()` proto:

1. zavolá `Scan`,
2. počká 350 ms,
3. polluje `Station.Scanning` každých 250 ms, dokud není `false` (timeout 10 s).

Pro ruční ladění:

```bash
iwctl station wlan0 scan
sleep 3
iwctl station wlan0 get-networks rssi-dbms
```

`get-networks rssi-dbms` je důležitý: místo hvězdiček vypíše hodnotu v
setinách dBm (`-4400` = -44 dBm). Toho využívá fallback parser v `iwctl.rs`.

## Interaktivní prompt `iwctl` na heslo

`iwctl station wlan0 connect MojeSit` se na heslo zeptá na stdin. Z GUI nebo
skriptu to znamená věčné čekání nebo rozbitý výstup. Vždy použij neinteraktivní
formu:

```bash
iwctl --dont-ask --passphrase 'tajne-heslo' station wlan0 connect 'Moje Sit'
```

Pořadí je důležité: `--passphrase` a `--dont-ask` musí být před příkazy
(`getopt_long` je zpracuje na začátku). SSID se předává jako jeden argument,
takže mezery v názvu fungují bez dalšího escapování. V Rustu je to
`Command::arg(ssid)`, ne skládání shellového řetězce.

Primární cesta v `iwd-core` je D-Bus agent: při `Network.Connect()` si iwd
vyžádá `RequestPassphrase(o)` na našem objektu `/org/iwd_xfce/Agent`. Fallback
přes `iwctl` se použije jen tehdy, když D-Bus vůbec nejde.

## Parsování `iwctl` výstupu

Výstup `iwctl` není strojový formát. Na co si dát pozor:

- **ANSI kódy** — tabulky mají `\x1b[1;90m`, `\x1b[90m`, `\x1b[0m`. Před parsováním
  je `strip_ansi()` odstraní (CSI i OSC sekvence).
- **Pevné sloupce** — hlavička `Network name  Security  Signal` určuje pozice
  sloupců. Data mají před názvem 6 znaků (2 mezery + případný marker `>`).
  Pozor: UTF-8 znaky jsou v bajtech, ale sloupce jsou také bajtové, takže
  naivní `char` indexování rozbije názvy s diakritikou. `slice()` hlídá
  char boundaries.
- **Dlouhé SSID** — když SSID přesáhne šířku sloupce (32 bajtů), `printf %-32s`
  sloupec nezkrátí a posune `Security` i `Signal` doprava. Parser to pozná
  podle délky řádku a přejde na fallback „zprava“: poslední token je signál,
  před ním security (včetně `wep (unsupported)`), zbytek je SSID.
- **Skryté sítě** — řádek má prázdný název. `Network { hidden: true, ssid: "" }`
  a GUI zobrazí „Skrytá síť“ bez tlačítka Připojit.
- **Hvězdičky místo dBm** — starší výstup nebo bez `rssi-dbms`: `*` = 25 %,
  `**` = 50 %, `***` = 75 %, `****` = 100 %. Přesná hodnota RSSI pak chybí
  (`rssi: None`).
- **`No networks available`** — tabulka může mít hlavičku a nulový počet řádků;
  parser vrátí prázdný `Vec`, ne chybu.

Testy parseru jsou ve `crates/iwd-core/src/iwctl.rs` (`cargo test -p iwd-core`)
a obsahují reálné fixtury včetně ANSI kódů, UTF-8, mezer a dlouhého SSID.

## GTK3 a vlákna

GTK není thread-safe. Volání `gtk::Label::set_text`, vytváření widgetů nebo
otevření dialogu z pracovního vlákna skončí pádem (`SIGSEGV`) nebo náhodným
poškozením stavu. Platí i pro `glib::idle_add_local_once` — to smí být volané
jen z vlákna, které vlastní main context.

Jak je to v `iwd-gui`:

- pracovní vlákno dělá jen `Iwd::new()`, `scan_and_wait()`, `list_networks()`
  atd. a výsledek pošle přes `async_channel::bounded(1)`,
- hlavní vlákno má `glib::spawn_future_local(async move { rx.recv().await ... })`
  a teprve tam aktualizuje widgety.

Proč ne `glib::MainContext::invoke`: vyžaduje `FnOnce() + Send + 'static`, ale
`gtk::Widget` v gtk-rs 0.19 není `Send`. `async-channel` je malá závislost a
řeší to bez pollování a bez `unsafe`.

Síťové operace mohou trvat dlouho: `Network.Connect()` čeká i na DHCP (iwd
dokumentace uvádí ~30 s na BSS). Proto nesmí běžet v GTK main threadu. Během
čekání je vidět spinner a tlačítka jsou disabled.

## XFCE Genmon XML

`xfce4-genmon-plugin` čte stdout jako XML. Když data obsahují `&`, `<` nebo `>`
(např. SSID `Kav&rna <5G>` v tooltipu), musí se escapovat, jinak plugin XML
odmítne a panel nezobrazí nic nebo starou hodnotu.

`iwd-applet` vypisuje jen `<icon>`, `<iconclick>` a `<tool>` — žádný `<txt>`.
Escapuje `tool` (`escape_xml`) a navíc zahazuje kontrolní znaky < 0x20 kromě
`\t`, `\n`, `\r`, které nejsou v XML 1.0 platné. Ověření:

```bash
iwd-applet --genmon | xmllint --noout -
iwd-applet --genmon
```

Když v `tool` chybí nové řádky nebo se text slije, zkontroluj, že výstup není
zalomený shellem a že v Genmon properties není zaškrtnuté „Run in terminal“.
Klik na ikonu řeší `<iconclick>iwd-gui</iconclick>` (v genmon 4.3.0 se `<click>`
vztahuje k `<img>`, ne k `<icon>` — proto s `<click>` klik na ikonu nic nedělal).
Spouští `iwd-gui` podle `PATH` panelu; pokud panel binárku nenajde, dej ji do
`/usr/local/bin` a restartuj panel (`xfce4-panel -r`).

## Build: chybí `pkg-config` nebo `gtk3`

Při `cargo build` se může objevit:

```
error: failed to run custom build command for `gtk-sys v0.19.0`
The system library `gtk+-3.0` required by crate `gtk-sys` was not found.
The file `gtk+-3.0.pc` needs to be installed...
```

Chybí `pkgconf` (poskytuje `pkg-config`) nebo vývojové soubory GTK3:

```bash
sudo pacman -S --needed pkgconf gtk3
pkg-config --modversion gtk+-3.0   # 3.24.52 na tomto stroji
```

Stejná chyba nastane, když `PKG_CONFIG_PATH` je rozbité. `cargo-audit` a
`cargo-deny` jsou v Arch repu:

```bash
sudo pacman -S --needed cargo-audit cargo-deny
```

## Rust toolchain

Po čerstvé instalaci `rustup` bez toolchainu:

```
error: rustup could not choose a version of rustc to run, because one wasn't specified explicitly, and no default is configured.
```

Řešení:

```bash
rustup default stable
rustc --version   # 1.100.1 (20ddd0171 2026-11-25)
```

Když se první `rustup default stable` přeruší (např. Ctrl+C), zůstane
rozpracovaný adresář a `rustc --version` hlásí `error reading rustc version`.
Pomůže `rustup update stable`, které komponenty přestahne.

## Práva, polkit a spouštění z panelu

`xfce4-panel` dědí prostředí session, ale ne prostředí terminálu, ve kterém jsi
něco exportoval. Typické problémy:

- `iwd-applet` v panelu funguje, `--toggle` z terminálu ne: jiný `PATH` nebo
  uživatel není ve `wheel`/`network`.
- klik na ikonu nic neudělá: v XML je `<click>` místo `<iconclick>`, nebo
  `iwd-gui` není v `PATH` panelu.
- Applet z terminálu běží, z panelu hlásí chybu (`AccessDenied` v tooltipu): D-Bus
  policy pustí jen `root`, `wheel`, `network`.
- `iwd` D-Bus je na system busu (`/run/dbus/system_bus_socket`). Pokud máš v
  prostředí nastavené `DBUS_SYSTEM_BUS_ADDRESS` na něco jiného, `zbus` i
  `iwctl` se nedostanou k iwd.

Naše aplikace `pkexec` nepoužívají. Naopak `pkexec` v neinteraktivním shellu
často selže s `Error creating textual authentication agent: Error opening
current controlling terminal`; není to chyba appletu. Pro instalaci balíčků
použij `sudo pacman` z terminálu.

## Síťové zařízení změní jméno (wlan0 → wlan1/wlan2)

Při vypnutí a zapnutí rádia (`iwd-applet --toggle`, `iwctl device ... Powered off`)
iwd adaptér znovu zaregistruje a jméno rozhraní se může změnit, např. `wlan0`
na `wlan2`. Nikdy nehardcoduj jméno rozhraní. `iwd-core` ho zjišťuje při každém
spuštění přes `GetManagedObjects` (D-Bus) nebo `iwctl device list` (fallback).

Pozor: `iwd-applet --toggle` vypne rádio a tím odpojí i aktuální Wi-Fi. Je to
záměrné (klávesová zkratka „Wi-Fi on/off“), ale nedávej ho na klik panelu bez
rozmyslu. Pro klik na panel je `<iconclick>iwd-gui</iconclick>`.

## `cargo-audit` / `cargo-deny` nálezy

Aktuální stav projektu (2026-12-23): `cargo audit` i
`cargo deny check advisories` jsou čisté (0 zranitelných závislostí, 116 crate
v `Cargo.lock`). `cargo deny check` navíc projde `bans`, `licenses` a `sources`;
u `windows-sys`/`windows-link` jen varuje o duplicitních verzích (jsou to
Windows-only závislosti `zbus`/`rustix`, na Linuxu se nelinkují).

Když se objeví advisory, výstup vypadá např. takto:

```
error[vulnerability]: Marvin Attack: potential key recovery through timing sidechannels
   ┌─ /.../Cargo.lock:...
   │ rsa 0.9.6 registry+https://github.com/rust-lang/crates.io-index
   │ RUSTSEC-2023-0071
```

Postup:

1. Zjisti, kdo crate tahá: `cargo tree -i rsa`.
2. Zkus upgrade: `cargo update -p rsa`. Pokud je v `Cargo.toml` starý
   major/minor, uprav ho na novější kompatibilní verzi.
3. Když oprava neexistuje nebo je závislost jen build-time/unused, vyměň crate
   nebo odstraň feature. Např. `proc-macro-error` (RUSTSEC-2024-0370) je
   unmaintained; novější verze crate ho často už nepoužívají.
4. Teprve když není jiná cesta, přidej výjimku s odůvodněním a datem revize do
   `deny.toml`:

   ```toml
   [advisories]
   ignore = ["RUSTSEC-2023-0071"]
   ```

   Pro `cargo audit` lze totéž udělat v `.cargo/audit.toml` nebo jednorázově
   `cargo audit --ignore RUSTSEC-2023-0071`. Výjimku vždy ber jako dluh, ne
   jako řešení.
5. Po změnách znovu spusť `cargo audit`, `cargo deny check` a `cargo test`.

Další časté nálezy:

- **Yanked crate** (`warning: package ... was yanked`): crate byl stažen
  z crates.io, ale v lockfile zůstal. `cargo update -p <crate>` obvykle vybere
  jinou verzi.
- **Unmaintained** (`RUSTSEC-2024-0384` apod.): není to CVE, ale crate nemá
  maintainera. Řeš upgradem nebo náhradou; long-term riziko ber vážně.
- **`cargo deny` licences**: nepovolená licence (např. GPL dependency) —
  uprav `[licenses].allow` jen pokud licenci skutečně akceptuješ, jinak vyměň
  crate.

## Chyby z vývoje (gtk-rs 0.19 / zbus 6.8)

Tyto chyby se objevily při psaní kódu a jsou vyřešené:

- `error[E0599]: no method named 'builder' found for struct 'Proxy'` — zbus 6
  zrušil blocking API i `Proxy::builder`. Používá se
  `Proxy::new(&conn, dest, path, iface).await` a `zbus::block_on(...)`.
  Settery `Builder` v zbus 6 vrací `Self`, ne `Result`, takže na ně nepatří `?`.
- `String: TryFrom<&OwnedVariant> is not satisfied` — `TryFrom<&OwnedVariant>`
  je jen pro `&str`; pro `String`/`OwnedObjectPath` použij `v.try_clone()` nebo
  `<&str>::try_from(v)`.
- `cannot find function Inhibit in crate gtk` — gtk-rs 0.19 používá
  `glib::Propagation::Proceed|Stop` místo `gtk::Inhibit`.
- `Dialog::with_buttons` je v gtk-rs 0.19 neimplementované (`Unimplemented`);
  dialog se skládá z `Dialog::new()` + `add_button()`.
- `chyba CSS: <data>:116:13 'transform' is not a valid property name` — GTK3
  CSS nezná `transform`. Fade-in řádků je proto jen přes `opacity` +
  `transition: opacity 220ms ease`; pulzování je `@keyframes` na `opacity`.
  `box-shadow` GTK3 CSS naopak přijímá.
- `gtk::Settings::default().is_gtk_enable_animations()` je potřeba brát z
  `gtk::prelude::*`; hodnota může být `None`, když ještě není default screen.
