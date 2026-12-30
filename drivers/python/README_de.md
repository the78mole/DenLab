# Treiber in Python

> 🇬🇧 English version: [README.md](README.md)

Das Paket `denlab-drivers` enthält die Treiber für DenLab, die in Python
geschrieben sind. Es braucht Python 3.11 oder neuer.

```sh
pip install "denlab-drivers @ git+https://github.com/the78mole/DenLab#subdirectory=drivers/python"
```

## FNIRSI DPS-150

Verbinde die **Micro-USB**-Buchse mit dem Rechner. Die USB-C-Buchse versorgt
das Gerät nur.

1. Seriennummer und USB-Steckplatz anzeigen: `denlab-fnirsi-dps-150 list`
2. Das Gerät im Aufbau eintragen:

   ```yaml
   instruments:
     supply:
       class: PowerSupply
       driver: [denlab-fnirsi-dps-150]
       connection:
         serial_number: "0123456789AB"  # oder usb_slot: 1-4.2
       limits:
         voltage: 12 V
         current: 1 A
   ```

   Bei nur einem DPS-150 kann `connection` entfallen.

Gut zu wissen:

- **Der Ausgang bleibt eingeschaltet**, wenn die USB-Verbindung abbricht.
  DenLab kann ihn dann nicht mehr abschalten.
- Die Tasten sind gesperrt, solange DenLab verbunden ist.
  `denlab release supply` gibt sie frei. DenLab liest das Gerät dann nur noch
  einmal pro Sekunde und sperrt es dabei jeweils kurz.
- Hat eine Schutzfunktion ausgelöst, schützt das Gerät von sich aus erst wieder,
  wenn das zurückgesetzt ist. Der Treiber sorgt dafür und verweigert sonst das
  Einschalten. Wie sich die Tasten am Gerät verhalten, ist nicht geprüft.
- Das Gerät übernimmt jeden Sollwert, sogar 40 V. Der Treiber lehnt deshalb mehr
  ab, als das Gerät nach eigener Angabe erreichen kann. Mit einer
  USB-C-Versorgung von 20 V sind das etwa 19,8 V. DenLab liest diese Spannung
  beim Verbinden und zeigt sie in den Nenndaten, auf 0,1 V abgerundet. Ändert die
  USB-C-Versorgung ihre Spannung später, verbinde das Gerät neu. Der Treiber selbst
  prüft beim Bearbeiten eines Tests nur 30 V und 5,1 A, weil er dann nicht das
  Gerät fragt.
- Das Gerät sagt nicht, wie viel Leistung die USB-C-Versorgung liefern kann, und
  nennt auch mit einer kleinen 150 W. Trage dafür eine Grenze im Aufbau ein, zum
  Beispiel `power: 55 W` bei einem Netzteil mit 65 W. Das ist eine Schätzung, die
  Platz für Verluste lässt, kein gemessener Wert.
- DenLab lehnt Sollwerte ab, die zusammen mehr als 150 W zulassen, etwa 30 V und
  5,1 A. Das Gerät würde bei dieser Leistung abschalten.
- Das Protokoll stammt aus
  [cho45/fnirsi-dps-150](https://github.com/cho45/fnirsi-dps-150) und eigenen
  Messungen, nicht vom Hersteller.

## EA-PS 2084-10B

Noch nicht mit einem echten Gerät getestet. Der Treiber soll auch zu den anderen
Modellen der Serie EA-PS 2000 B mit einem Ausgang passen.

1. Verbinde die USB-Buchse an der Vorderseite mit dem Rechner. Unter Windows
   kann der Treiber des Herstellers nötig sein.
2. Zeige Seriennummer und USB-Steckplatz: `denlab-ea-ps-2000-b list`
3. Trage das Gerät wie das DPS-150 in den Aufbau ein, mit
   `driver: [denlab-ea-ps-2000-b]`.

Gut zu wissen:

- Die Bedienung am Gerät ist gesperrt, sobald DenLab etwas einstellt oder
  schaltet, noch nicht beim Verbinden. `denlab release supply` gibt sie frei.
- Das Gerät hat keinen Schutz gegen zu hohe Leistung (OPP). DenLab lehnt
  Sollwerte über dem Limit für die Leistung ab, aber das Gerät schaltet deswegen
  nicht ab.
- Das Protokoll stammt aus der Programmieranleitung des Herstellers. Sie
  verlangt 50 ms zwischen zwei Telegrammen.

## Linux

Kopiere [`udev/70-denlab.rules`](udev/70-denlab.rules) nach
`/etc/udev/rules.d/`. Die Datei gibt Dir Zugriff auf die Ports und hält den
ModemManager davon ab, Befehle an die Geräte zu senden.

## Eigenen Treiber schreiben

[`denlab_drivers/driver.py`](denlab_drivers/driver.py) kümmert sich um das
[Treiberprotokoll](../../docs/driver-protocol_de.md), das Lebenszeichen und die
Abschaltfunktion. Dein Treiber implementiert die Klasse `PowerSupply` und ruft
`main` auf. Bei einem Gerät mit mehreren Ausgängen implementiert er stattdessen
`PowerSupplies`, wie in [`tests/two_outputs.py`](tests/two_outputs.py). Können
die Ausgänge auch eine negative Spannung haben oder Leistung aufnehmen, heißen die
Klassen `SourceMeasureUnit` und `SourceMeasureUnits`, wie in
[`tests/unit.py`](tests/unit.py). Beginne mit der [Vorlage](../templates/README_de.md).
[`denlab_drivers/fnirsi_dps_150.py`](denlab_drivers/fnirsi_dps_150.py) ist ein
Beispiel für ein Gerät mit binärem Protokoll.

## Tests

```sh
cargo build --workspace
pip install -r requirements-dev.txt -e drivers/python
pytest drivers/python/tests
```

Sie benutzen simulierte Geräte. Nach einer Änderung am Treiberprotokoll
erzeugt `drivers/python/generate.sh` die Nachrichten neu.
