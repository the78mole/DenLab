# Treiberprotokoll

> 🇬🇧 English version: [driver-protocol.md](driver-protocol.md)

Ein Treiber ist ein eigenes Programm in einer beliebigen Sprache. Der Dienst
startet ihn, und beide tauschen Protobuf-Nachrichten über ZeroMQ aus. Die
Nachrichten sind in
[`driver.proto`](../proto/denlab/driver/v1/driver.proto) festgelegt und dort
auf Englisch erklärt. Das Protokoll ist noch nicht stabil.

> [!WARNING]
> Ein Treiber läuft mit den Rechten des Dienstes. Trage im Aufbau nur Befehle
> ein, denen Du vertraust. Über das Netzwerk nimmt der Dienst keine Programme
> an.

## Start

Der Aufbau nennt den Befehl des Treibers. Relative Pfade beginnen beim Ordner
der Aufbau-Datei.

```yaml
instruments:
  supply:
    class: PowerSupply
    driver: [python3, my_driver.py]
```

Der Dienst hängt ein weiteres Argument an:

- `run`: mit dem Dienst verbinden und bis `Stop` arbeiten.
- `switch-off`: die Abschaltfunktion. Sie öffnet die Verbindung zum Gerät,
  schaltet den Ausgang ab, liest ihn zurück und endet, mit Exit-Code 0 nur,
  wenn der Ausgang aus ist. Das muss ohne den Dienst gehen und auch, nachdem
  der Treiber selbst mitten in der Arbeit beendet wurde. Sie ist das letzte
  Mittel: Versuche es etwa 2 Sekunden lang erneut, wenn es nicht klappt. Der
  Dienst beendet sie nach 5 Sekunden.
- `check`: nur, wenn der Treiber in `Hello` das Feld `checks_values` setzt, was
  empfohlen ist. Er sagt, ob Sollwerte gültig sind, zum Beispiel während jemand
  einen Test bearbeitet. Lies von der Standardeingabe eine Liste wie
  `[{"volt": 12.0, "ampere": 1.0}]`; nicht gesetzte Werte fehlen darin. Schreibe
  als JSON eine Liste auf die Standardausgabe, mit einer Begründung auf Englisch
  für jeden ungültigen Eintrag und `null` für die anderen. Öffne nicht die
  Verbindung zum Gerät: Es kann fehlen oder in Benutzung sein. Der Dienst wartet
  5 Sekunden.

| Variable | Inhalt |
| --- | --- |
| `DENLAB_DRIVER_ENDPOINT` | ZeroMQ-Adresse des Dienstes (nur bei `run`) |
| `DENLAB_DRIVER_TOKEN` | Geheimnis, an dem der Dienst den Treiber erkennt; es muss die Identität des DEALER-Sockets sein (nur bei `run`) |
| `DENLAB_DRIVER_CONFIG` | JSON mit `name` und `class` des Geräts, `state_dir` für Dateien des Treibers, `connection` und `simulation` wie im Aufbau |

## Ablauf

1. Der Treiber sendet `Hello`. Der Dienst antwortet mit `Welcome`, oder mit
   `Reject`, wenn die Protokollversion oder die Klasse nicht passt.
2. Der Treiber verbindet sich mit seinem Gerät, **ohne etwas zu ändern**, und
   antwortet mit `Connected` oder `Failed`.
3. Der Dienst liest das Gerät etwa 10-mal pro Sekunde. Der Treiber beantwortet
   jede Anfrage innerhalb von 1 Sekunde. Sonst gilt er als ausgefallen.

Die Klasse `Oscilloscope` bekommt nur `Read`, das fragt, ob das Gerät noch
antwortet, und `Capture`. Eine Aufnahme darf 6 Sekunden länger dauern als die
Wartezeit auf den Trigger. Hängt ein Treiber während einer Aufnahme, fällt das erst
danach auf. Ein Oszilloskop hat keinen Ausgang: Die Regeln zum
Abschalten gelten nicht, und der Dienst startet `switch-off` nicht.

## Regeln für jeden Treiber

- **Lebenszeichen:** Kommt für die Zeit aus `Welcome` keine Nachricht an,
  schaltet der Treiber seinen Ausgang selbst ab und endet. Das muss auch
  gehen, während das Gerät nicht antwortet. Überwache es deshalb in einem
  eigenen Thread.
- **Abschalten hat Vorrang** vor allen wartenden Anfragen und muss innerhalb
  von 200 ms bestätigt sein. Sonst beendet der Dienst den Treiber und startet
  `switch-off`.
- **Sollwerte zurücklesen.** Vergleiche sie vor dem Einschalten mit den Werten
  in `SwitchOn` und schalte nicht ein, wenn sie abweichen.
- **OVP, OCP und OPP** werden beim Einschalten gesetzt, nicht beim Verbinden.
- **Verbindung verloren:** Antworte mit `Failed` und `connection_lost`. Der
  Dienst schaltet dann auch die anderen Ausgänge ab.

Zwei Bibliotheken erledigen das alles. [Vorlagen](../drivers/templates/README_de.md)
zeigen, wie Du damit einen Treiber schreibst:

- Python: [`drivers/python`](../drivers/python/README_de.md), mit dem Treiber
  für das FNIRSI DPS-150 als Beispiel
- Rust: [`core/src/driver.rs`](../core/src/driver.rs), mit
  [`core/src/mock.rs`](../core/src/mock.rs) als Beispiel. Für ein Oszilloskop
  siehe [`drivers/hantek-6254bc`](../drivers/hantek-6254bc/README_de.md)

## Fehler simulieren

Der Treiber `simulated` speichert sein Gerät in `simulated/NAME.json` im
Ordner für den Zustand. Solange daneben `simulated/NAME.fault` existiert, fällt
das Gerät aus: Der Inhalt der Datei ist `hang`, `lost`, `crash` oder
`ignore-set`.
