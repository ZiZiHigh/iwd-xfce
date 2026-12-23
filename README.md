# iwd-xfce

Wi-Fi applet pro XFCE panel a malá GTK3 aplikace pro správu připojení přes
[iwd](https://iwd.wiki.kernel.org/) (iNet Wireless Daemon) na Arch Linuxu.
Všechno je v Rustu, edice 2024.

Workspace obsahuje tři crates:

| Crate | Co to je |
|-------|----------|
| `iwd-core` | Knihovna: D-Bus backend přes `zbus` (primární) a `iwctl` fallback. Synchronní API. |
| `iwd-applet` | CLI pro `xfce4-genmon-plugin` (`--genmon` výchozí, `--json`, `--toggle`). |
| `iwd-gui` | GTK3 okno 400×520 s tmavým tématem, seznamem sítí, skenem, připojením a zapomenutím sítě. |

Applet je bezstavový: při každém zavolání načte stav z iwd, vypíše XML a skončí.
Genmon ho volá periodicky (výchozí interval 5 s), takže neběží žádný démon.

## Požadavky

- Arch Linux s `iwd` (testováno s 3.12) a XFCE (X11)
- `xfce4-genmon-plugin` (4.3.0)
- Pro build: `rustc`/`cargo` 1.100+, `pkgconf`, `gtk3`
- Uživatel musí být ve skupině `wheel` nebo `network` — D-Bus policy v
  `/usr/share/dbus-1/system.d/iwd-dbus.conf` pustí k `net.connman.iwd` jen
  `root` a tyhle dvě skupiny. Ověř `id`.

```bash
sudo pacman -S --needed iwd xfce4-genmon-plugin gtk3 pkgconf
rustc --version   # 1.100.1 (edition 2024)
```

Build:

```bash
cargo build --release
# binárky: target/release/iwd-applet a target/release/iwd-gui
```

Pro testy a audit:

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo audit
cargo deny check
```

`cargo-audit` a `cargo-deny` jsou v Arch repu (`sudo pacman -S --needed
cargo-audit cargo-deny`). Konfigurace pro `cargo deny` je v `deny.toml`.

## Instalace appletu do XFCE panelu

1. Binárky dej někam do `PATH` (např. `~/.local/bin` nebo `/usr/local/bin`).
   `<iconclick>` v XML volá `iwd-gui` podle `PATH` panelu, takže tam musí být obě.
2. Pravé tlačítko na panel → **Panel** → **Přidat nové položky…** →
   **Generic Monitor (Genmon)**.
3. V nastavení položky (pravé tlačítko → **Vlastnosti**):
   - **Příkaz**: `iwd-applet --genmon` (nebo jen `iwd-applet`)
   - **Perioda**: `5` s
   - **Popisek**: nechat prázdné (applet zobrazuje jen ikonu)
   - **Run in terminal**: vypnuto
4. Kliknutí na applet spustí `iwd-gui`.

Applet vypisuje jen `<icon>`, `<iconclick>` a `<tool>` — v panelu je vidět
samotná ikona Wi-Fi bez textu. Ikony jsou symbolické z tématu
(`network-wireless-signal-*-symbolic`), tooltip je XML-escapovaný. Pro rychlou
kontrolu bez panelu:

```bash
iwd-applet --genmon | xmllint --noout -    # nebo jen vizuálně
iwd-applet --json | python3 -m json.tool
```

`--toggle` přepne rádio Wi-Fi (zapnuto/vypnuto). Pozor: vypnutí rádia odpojí
aktuální spojení a adaptér může po zapnutí dostat jiné jméno rozhraní
(`wlan0` → `wlan2`). Nedávej ho na klik appletu, pokud to nechceš záměrně.

## GUI

`iwd-gui` otevře okno se stavem připojení, aktuální sítí, seznamem okolních
sítí (seřazený podle signálu), tlačítky **Skenovat**, **Odpojit**, **Zapnout
Wi-Fi** a u známých sítí **Zapomenout**. Při připojení k zabezpečené síti se
zeptá na heslo (validace aspoň 8 znaků); otevřené sítě se připojí rovnou.
Síťové operace běží ve vlákně mimo GTK main loop, během operace je spinner a
tlačítka jsou neaktivní.

Animace (fade-in řádků a pulzující tečka) se vypnou, když je nastavené
`GTK_ANIMATION=0` nebo v GTK vypnuté animace (`gtk-enable-animations=false`).

## Konfigurace iwd a DHCP

Tenhle projekt žádný systémový konfigurační soubor nemění. Na tomto stroji
běží `iwd` jako správce Wi-Fi a IP adresy přiděluje `systemd-networkd`
(`/etc/systemd/network/20-wlan.network`, `DHCP=yes`), `iwd` má
`EnableNetworkConfiguration` vypnuté (výchozí hodnota).

Možné varianty (vyber jednu, nemíchej je):

- **DHCP přes `systemd-networkd`** (aktuální stav): `iwd` jen spojí linku,
  `20-wlan.network` s `DHCP=yes` přidělí adresu. V `/etc/iwd/main.conf` nic
  dalšího není potřeba.
- **DHCP přímo v `iwd`**:

  ```ini
  # /etc/iwd/main.conf
  [General]
  EnableNetworkConfiguration=true

  [Network]
  NameResolvingService=systemd
  ```

  Pak by stejné rozhraní nemělo být spravované ještě `systemd-networkd` ani
  `dhcpcd`. Po změně `sudo systemctl restart iwd`.

Zároveň nesmí běžet `NetworkManager` ani `wpa_supplicant` (přetahují se s iwd
o rozhraní). Kontrola:

```bash
systemctl is-active iwd systemd-networkd NetworkManager wpa_supplicant dhcpcd
iwctl device list
iwctl station wlan2 show
```

## Jak to funguje

- **`iwd-core`** se nejdřív zkusí připojit přes D-Bus (`zbus`) na system bus:
  najde `Station` v `GetManagedObjects` na `/` (objekt `net.connman.iwd`),
  stav čte z properties `Station`, seznam sítí z `GetOrderedNetworks`
  (RSSI v setinách dBm). Pro zadání hesla si zaregistruje vlastní agenta
  `net.connman.iwd.Agent` na `/org/iwd_xfce/Agent`, takže není potřeba
  parsovat výstup `iwctl`. IPv4 adresu `Station` properties nemají, čte se
  přes `libc::getifaddrs` podle názvu rozhraní.
- Když D-Bus nejde (např. chybí oprávnění nebo iwd neběží), `iwd-core` spadne
  na `iwctl` CLI. Parser počítá s ANSI kódy, UTF-8, mezerami v SSID, dlouhými
  názvy a skrytými sítěmi; používá `get-networks rssi-dbms`. Při připojování
  volá `iwctl --dont-ask --passphrase ...`, aby se nezeptal na stdin.
- Jméno rozhraní se nikde nehardcoduje — zjišťuje se při každém spuštění.

## Výkon (měřeno 2026-12-23 na tomto stroji)

| | Cíl | Naměřeno |
|---|---|---|
| `iwd-applet --genmon` čas | < 50 ms | ~4–5 ms (5 spuštění za sebou, včetně D-Bus dotazu) |
| `iwd-applet` RSS | < 5 MB | ~3,0 MB (max RSS procesu přes `wait4`) |
| `iwd-gui` RSS | < 35 MB | 48 MB VmRSS; PSS 12,7 MB, privátní anonymní paměť 8,4 MB |
| `iwd-gui` velikost okna | 400×520 | 400×520 |

U GUI je VmRSS vysoké hlavně kvůli sdíleným knihovnám GTK3 (`RssFile` ~39 MB,
`Pss` ~4 MB). Privátní paměť aplikace je 8,4 MB. Čísla appletu jsou z
release buildu (`opt-level = "z"`, `lto = "fat"`, `strip = true`).

## Security

- **`cargo audit`** (2026-12-23): 0 zranitelností, 116 crate v `Cargo.lock`,
  advisory DB 1689 záznamů.
- **`cargo deny check`** (advisories, bans, licenses, sources): vše `ok`.
  Povolené licence: MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception,
  Unicode-3.0. Duplicity `windows-sys`/`windows-link` jsou jen warning —
  jsou to Windows-only závislosti `zbus`/`rustix`, na Linuxu se nelinkují.
- **`cargo deny check`** hlídá i `deny.toml` (wildcard závislosti zakázané,
  neznámé registry/git zakázané). `Cargo.lock` je v gitu, takže build je
  reprodukovatelný; Dependabot (`.github/dependabot.yml`) hlásí nové verze
  jednou týdně.
- **Hesla**: passphrase se nepředává přes příkazovou řádku D-Bus backendu
  (jde přes D-Bus agenta); u `iwctl` fallbacku je vidět v `argv` po dobu
  běhu procesu, ale `iwctl` jinou neinteraktivní cestu nemá. Nikde se
  neukládá ani neloguje.
- **Oprávnění**: aplikace neběží jako root a nepoužívá `pkexec`/`sudo`.
  Spoléhá na D-Bus policy iwd (skupiny `wheel`/`network`).
- **Vstupy**: SSID a heslo z GUI jdou do D-Bus/`Command::arg`, ne do shellu.
  XML výstup appletu escapuje `& < >` a zahazuje kontrolní znaky mimo
  `\t \n \r`, takže SSID typu `Kav&rna <5G>` nerozbije genmon.
- **Unsafe**: jediné `unsafe` je volání `libc::getifaddrs`/`freeifaddrs` v
  `iwd-core::ipv4_for` (ověření null pointerů a korektní uvolnění).
- Advisory/audit postup a řešení nálezů je v
  [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md).

## Dokumentace

- [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md) — skutečné problémy z
  vývoje a provozu: NetworkManager vs iwd, chybějící IP, scan časování,
  parsování `iwctl`, GTK vlákna, genmon XML, CSS v GTK3, cargo audit.
- [`docs/DEVELOPMENT.md`](docs/DEVELOPMENT.md) — architektura, build, testy,
  kde co přidat.

## Omezení a co nebylo testováno

- Připojení s heslem přes D-Bus agenta a `forget` nebyly vyzkoušené proti
  reálné síti (na vývojovém stroji by to odpojilo uživatele).
- `--toggle` byl omylem jednou spuštěn při vývoji: vypnul rádio a adaptér se
  přejmenoval z `wlan0` na `wlan2`. Kód se na jméno rozhraní neváže, ale
  chování rádia je potřeba brát jako záměrné.
- GUI je dělané pro X11 (žádný Wayland). Na Waylandu by mělo fungovat přes
  XWayland, ale netestováno.
- Wi-Fi standardy nad rámec WPA2/WPA3/open (802.1x enterprise, OWE, WEP) jsou
  v UI jen zobrazené podle typu z iwd; enterprise přihlášení není
  implementované.

## Licence

MIT — viz [`LICENSE`](LICENSE).
