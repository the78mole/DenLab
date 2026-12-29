# Treiber für das Hantek 6254BC

> 🇬🇧 English version: [README.md](README.md)

DenLab-Treiber für das USB-Oszilloskop Hantek 6254BC (4 Kanäle, 250 MHz,
1 GSa/s). Er nutzt die Bibliothek
[`hantek6xx4-lib`](https://github.com/DKrepsky/hantek6xx4-lib) (MIT).

## Installieren

Die Releases von DenLab enthalten diesen Treiber noch nicht. Baue ihn mit Rust:

```sh
cargo install --path drivers/hantek-6254bc
```

Unter Linux braucht Dein Benutzerkonto Zugriff auf das Gerät:

```sh
sudo cp drivers/hantek-6254bc/udev/70-denlab-hantek.rules /etc/udev/rules.d/
sudo udevadm control --reload
```

Stecke das Oszilloskop danach neu an. Der Treiber wurde nur unter Linux
ausprobiert.

## Aufbau

```yaml
instruments:
  scope:
    class: Oscilloscope
    driver: [denlab-hantek-6254bc]
    # connection:
    #   usb_slot: 1-4.2   # nur bei mehr als einem nötig
```

```sh
denlab capture scope --channel 1 --time "500 us" --trigger "1 V" -o capture.csv
```

[Kommandozeile und Dienst](../../docs/cli_de.md#oszilloskop) beschreibt den
Befehl. Ohne das Gerät springt `driver: simulated` ein.

Die Masse der Eingänge ist über USB mit der Masse des Rechners verbunden. Hängt
das zu messende Gerät am selben Rechner, kann eine Masseklemme dessen Ausgang
kurzschließen, auch am Minuspol. Nimm dann für jeden Pol einen eigenen Kanal ohne
Masseklemme und ziehe die Kanäle voneinander ab.

## Was er kann

- 1 bis 4 Kanäle mit je 4096 Abtastwerten (4080, wenn das Gerät bei einer Aufnahme
  ohne `--trigger` selbst keine Flanke findet), DC-Kopplung, 0 V in der Mitte des
  Bildschirms
- 2 mV bis 10 V pro Skalenteil, das zeigt etwa 5 Skalenteile über und unter 0 V
- 2 ns bis 200 ms pro Skalenteil. Längere Aufnahmen würden mehr als 4 Sekunden
  dauern.
- Trigger auf steigende oder fallende Flanke

| Kanäle | höchste Abtastrate |
| --- | --- |
| 1 | 1 GSa/s bis 200 ns pro Skalenteil |
| 2 | 500 MSa/s bis 500 ns pro Skalenteil |
| 3 oder 4 | 250 MSa/s bis 1 µs pro Skalenteil |

AC-Kopplung, Bandbreitenbegrenzung, Puls- und Video-Trigger fehlen noch.

## Genauigkeit

Abweichungen von der Bibliothek, und was zu erwarten ist:

- **Skala:** Die Bibliothek wurde an einer Platine der Revision 1.06 vermessen.
  Bei Revision 1.08 wären ihre Spannungen bei 500 MSa/s und 1 GSa/s um etwa 16
  bis 18 % zu hoch, bei den langsameren Raten um etwa 4 %. Dieser Treiber nutzt bei allen Revisionen außer 1.06
  für alle Raten dieselbe Skala. Gemessen ist nur 1.08. Mit 1 V
  bis 12 V Gleichspannung stimmt die Steigung auf allen Kanälen bei 0,5, 1, 2 und
  5 V pro Skalenteil auf 1,6 %. Referenz war ein Netzgerät, das bei 2 V und 10 V
  mit einem Multimeter verglichen wurde. Die anderen Bereiche sind nicht geprüft.
- **Nullpunkt:** Bei 2 V und 5 V pro Skalenteil kann 0 V um bis zu
  0,07 Skalenteile daneben liegen, das sind knapp zwei Stufen des Wandlers. Der
  Fehler ist je Kanal verschieden. Der Treiber
  korrigiert das nicht.
- **Trigger:** Das Gerät meldet den Trigger etwa 230 ns zu spät. Der Treiber
  sucht die Flanke in den Abtastwerten und meldet den ersten Wert dahinter.
  Findet er keine, meldet er die erwartete Stelle, die um einige Werte abweichen
  kann.

Der Treiber schreibt nie in die Speicher des Geräts mit Firmware und
Kalibrierung.

## Lizenz

Der Treiber steht unter der [MIT-Lizenz](../../LICENSE). Er nutzt libusb
(LGPL-2.1-or-later): die des Systems, oder eine Kopie, die ins Programm gelinkt
wird, wenn beim Bauen keine gefunden wird. Beachte die LGPL, wenn Du ein solches
Programm weitergibst.
