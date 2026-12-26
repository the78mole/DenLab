# Kommandozeile und Dienst

> 🇬🇧 English version: [cli.md](cli.md)

`denlab` ist ein einziges Programm: Es ist die Kommandozeile und mit `denlab
serve` der Dienst mit der [Weboberfläche](#weboberfläche). Nur der Dienst
spricht mit den Geräten. Ein Befehl, der ihn braucht, startet ihn im
Hintergrund.

> [!WARNING]
> „Alle Ausgänge aus“ (`all-off`) ist **kein Not-Aus**. Es braucht einen
> funktionierenden Rechner, eine Verbindung und ein funktionierendes Gerät und
> ersetzt keinen Schutz in Hardware. Wo Menschen gefährdet sind, muss getrennte
> Hardware abschalten.

## Ohne Gerät ausprobieren

```sh
export DENLAB_SETUP=examples/simulated.yaml
denlab set supply --voltage "5 V" --current "1 A"
denlab on supply
denlab measure supply --json
denlab all-off
denlab stop
```

## Befehle

| Befehl | Wirkung |
| --- | --- |
| `denlab status [NAME]` | zeigt den Zustand aller Geräte oder eines Geräts |
| `denlab measure NAME` | misst Spannung und Strom sofort |
| `denlab set NAME --voltage "5 V" --current "100 mA"` | stellt einen oder beide Werte ein |
| `denlab on NAME`, `denlab off NAME` | schaltet den Ausgang |
| `denlab all-off` | schaltet alle Ausgänge des Aufbaus ab |
| `denlab release NAME` | gibt die Bedienung am Gerät frei |
| `denlab check` | prüft die Aufbau-Datei |
| `denlab schema` | zeigt das JSON-Schema der Aufbau-Datei |
| `denlab serve` | führt den Dienst in diesem Terminal aus, mit `--no-web` ohne Weboberfläche |
| `denlab stop` | schaltet alle Ausgänge ab und beendet den Dienst |

| Option | Variable | Bedeutung |
| --- | --- | --- |
| `--json` | | Ergebnis als JSON |
| `--setup DATEI` | `DENLAB_SETUP` | Aufbau-Datei, sonst `denlab.yaml` im aktuellen Ordner |
| `--port PORT` | `DENLAB_PORT` | Port des Dienstes auf diesem Rechner, sonst 7370 |
| | `DENLAB_STATE_DIR` | Ordner für das Protokoll des Dienstes und Dateien der Treiber |

## Weboberfläche

Solange der Dienst läuft, bietet er auf diesem Rechner unter
<http://localhost:7370> die Weboberfläche an. **Test bench** zeigt den Prüfling,
die Geräte und ihre Verbindungen mit Live-Werten. Die Geräte lassen sich dort
bedienen, ein Doppelklick öffnet alle Einstellungen. **Panels** zeigt für jedes
Gerät ein Bedienfeld:

![Prüfplatz in der Weboberfläche mit zwei simulierten Netzgeräten und dem Prüfling](images/test-bench.png)

- Es zeigt Messwerte, CV oder CC, eine ausgelöste Schutzfunktion und Warnungen.
  Sie folgen dem Gerät ohne Neuladen, auch wenn die Kommandozeile oder jemand
  anderes etwas geändert hat.
- Sollwerte lassen sich als `5`, `3,3 V` oder `100 mA` eingeben und gelten nach
  **Set** oder der Eingabetaste. **On** geht nur, wenn kein eingegebener Wert
  mehr wartet.
- **Off** und **All Outputs Off** gehen immer, auch während ein anderer Befehl
  noch läuft.
- Ohne Verbindung zum Dienst verschwinden die Bedienfelder, weil der Zustand der
  Ausgänge unbekannt ist. Sie kommen von selbst wieder.

## Exit-Codes

| Code | Bedeutung |
| --- | --- |
| 0 | ausgeführt, beim Einstellen und Schalten vom Gerät bestätigt |
| 1 | anderer Fehler |
| 2 | falscher Aufruf, Wert ohne Einheit oder unbekanntes Gerät |
| 3 | die Aufbau-Datei fehlt oder ist ungültig |
| 4 | von DenLab abgelehnt, zum Beispiel wegen eines Limits |
| 5 | vom Gerät nicht ausgeführt, oder sein Zustand ist unbekannt |
| 6 | der Dienst startet nicht, antwortet nicht oder läuft mit einem anderen Aufbau |

Nach `denlab off`, `all-off` und `stop` heißt Code 0 auch, dass die
Abschaltfunktion eines Treibers benutzt wurde, weil der Treiber nicht
reagiert hat.

## Aufbau-Datei

Der Aufbau ist YAML oder JSON.
[`schema/setup.schema.json`](../schema/setup.schema.json) beschreibt ihn, auch
Editoren können dieses Schema nutzen.

```yaml
instruments:
  supply:
    class: PowerSupply
    driver: simulated
    limits:
      voltage: 12 V   # ohne Angabe 60 V
      current: 1 A    # ohne Angabe kein Limit
      power: 10 W     # ohne Angabe kein Limit
    simulation:       # nur für den Treiber "simulated"
      load: 10 Ohm
```

`dut` und `connections` sind optional. Sie beschreiben, was angeschlossen ist,
und die Weboberfläche zeichnet es:

```yaml
dut:
  name: Relaisplatine
connections:        # Netze mit Namen, jedes verbindet mindestens zwei Anschlüsse
  supply: [supply.+, dut.VIN]
  ground: [supply.-, dut.GND]
```

Ein Netzgerät hat die Anschlüsse `+` und `-`. Die Namen der Anschlüsse am
Prüfling (DUT) sind frei. Ein Anschluss gehört nur zu einem Netz.

Der Treiber für ein echtes Gerät ist ein Befehl, zum Beispiel
`driver: [denlab-fnirsi-dps-150]` (siehe
[Treiber in Python](../drivers/python/README_de.md)). `connection` sagt ihm,
welches Gerät er benutzen soll, mit genau einer dieser Angaben:

```yaml
    connection:
      serial_number: "0123456789AB"  # unabhängig vom Port
      # usb_slot: 1-4.2              # ohne eindeutige Seriennummer
      # port: /dev/ttyUSB0           # oder COM3
```

Die Leistung wird als eingestellte Spannung mal eingestellter Strom geprüft,
also als höchste Leistung, die die Werte zulassen. Eine geänderte Datei gilt
nach `denlab stop`.

## Was der Dienst von selbst tut

- **Verbinden** ändert nichts am Gerät. Ist ein Ausgang schon eingeschaltet und
  über einem Limit, gibt es eine Warnung.
- **Einschalten:** Der Dienst prüft zuerst die Sollwerte am Gerät gegen die
  Limits. Der Treiber setzt dann OVP, OCP und OPP auf die Limits, liest die
  Sollwerte zurück und schaltet ein.
- **Verbindung verloren oder Treiber ausgefallen:** Der Zustand ist unbekannt,
  der Dienst versucht diesen Ausgang abzuschalten und schaltet alle anderen
  ab. Danach versucht er alle 2 Sekunden, sich neu zu verbinden.
- **Dienst ausgefallen:** Jeder Treiber schaltet seinen Ausgang nach 1 Sekunde
  ab.
- **Beenden**, auch mit Strg+C, schaltet zuerst alle Ausgänge ab.

## REST-Schnittstelle

Kommandozeile und Weboberfläche benutzen diese Schnittstelle. Sie nimmt nur
Verbindungen von diesem Rechner an und keine von anderen Webseiten. Werte sind
in Volt, Ampere und Watt.

| Adresse | Wirkung |
| --- | --- |
| `GET /api/v1/service` | Version und Aufbau |
| `GET /api/v1/status` | alle Geräte |
| `GET /api/v1/setup` | Prüfling und Verbindungen |
| `GET /api/v1/instruments/NAME` | ein Gerät |
| `POST /api/v1/instruments/NAME/read` | sofort messen |
| `POST /api/v1/instruments/NAME/set` | `{"volt": 5, "ampere": 0.1}`, einer oder beide Werte |
| `POST /api/v1/instruments/NAME/on`, `/off`, `/release` | wie die Befehle |
| `POST /api/v1/all-off`, `POST /api/v1/stop` | wie die Befehle |
| `GET /api/v1/live` | WebSocket: sendet alle Geräte nach einer Änderung, höchstens alle 0,1 s und mindestens alle 0,5 s |
