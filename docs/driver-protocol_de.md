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
  schaltet alle seine Ausgänge ab, liest sie zurück und endet, mit Exit-Code 0
  nur, wenn alle aus sind. Das muss ohne den Dienst gehen und auch, nachdem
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
| `DENLAB_DRIVER_CONFIG` | JSON mit `name` und `class` des Geräts (oder `functions`, eine Liste mit `name` und `class` derer, die der Aufbau verwendet), `state_dir` für Dateien des Treibers, `connection` und `simulation` wie im Aufbau, `outputs` mit den Namen der Ausgänge, die der Aufbau verwendet, falls er welche nennt |

## Ablauf

1. Der Treiber sendet `Hello`. Der Dienst antwortet mit `Welcome`, oder mit
   `Reject`, wenn die Protokollversion oder die Klasse nicht passt.
2. Der Treiber verbindet sich mit seinem Gerät, **ohne etwas zu ändern**, und
   antwortet mit `Connected` oder `Failed`.
3. Der Dienst liest das Gerät etwa 10-mal pro Sekunde. Der Treiber beantwortet
   jede Anfrage innerhalb von 1 Sekunde. Sonst gilt er als ausgefallen.

Die Klasse `Oscilloscope` bekommt nur `Read`, das fragt, ob das Gerät noch
antwortet, und `Capture`. Eine Aufnahme darf 6 Sekunden länger dauern als die
Wartezeit auf den Trigger und 10 Skalenteile. Die Aufnahme eines Tests muss
innerhalb von 0,2 Sekunden beginnen, `Read` sollte also deutlich schneller sein.
Hängt ein Treiber während einer Aufnahme, fällt das erst
danach auf. Ein Oszilloskop hat keinen Ausgang: Die Regeln zum
Abschalten gelten nicht, und der Dienst startet `switch-off` nicht.

## Regeln für jeden Treiber

- **Lebenszeichen:** Kommt für die Zeit aus `Welcome` keine Nachricht an,
  schaltet der Treiber alle seine Ausgänge selbst ab und endet. Das muss auch
  gehen, während das Gerät nicht antwortet. Überwache es deshalb in einem
  eigenen Thread.
- **Abschalten hat Vorrang** vor allen wartenden Anfragen und muss innerhalb
  von 200 ms bestätigt sein. Sonst beendet der Dienst den Treiber und startet
  `switch-off`.
- **Sollwerte zurücklesen.** Vergleiche sie vor dem Einschalten mit den Werten
  in `SwitchOn` und schalte nicht ein, wenn sie abweichen.
- **Nenndaten angeben**, wenn du sie kennst: die des Modells in `Hello` und
  in `Connected` die Werte, in denen das tatsächliche Gerät abweicht. Der Dienst
  lehnt dann   Sollwerte außerhalb davon ab, auch während jemand einen Test ohne das Gerät
  bearbeitet.
- **Gib an, was DenLab nicht kann**, in denselben Nenndaten: `volts`, wenn nur
  bestimmte Spannungen möglich sind, `fixed_volt` und `fixed_ampere` für das, was
  sich nicht einstellen lässt, `unmeasured_volt` und `unmeasured_ampere` für das,
  was nicht gemessen wird. Unbekannte Werte im Zustand sind "keine Zahl" (NaN).
  Für einen festen Wert schickt der Dienst kein `Set`. In `SwitchOn` kann er
  "keine Zahl" sein: Dann vergleiche ihn nicht. Ist der Strom fest, gib auch an, ob das Gerät OCP (`has_ocp`) und OPP
  (`has_opp`) hat: Sonst müssen sein höchster Strom und seine höchste Leistung
  innerhalb der Grenzen liegen.
- **OVP, OCP und OPP** werden beim Einschalten gesetzt, nicht beim Verbinden.
- **Verbindung verloren:** Antworte mit `Failed` und `connection_lost`. Der
  Dienst schaltet dann auch die anderen Ausgänge ab.

## Mehrere Ausgänge

Die Ausgänge eines Geräts können Namen haben. Der Treiber

- sendet dann in `Hello` die Version 2 des Protokolls und alle Ausgänge mit ihren
  Nenndaten, auch die, die der Aufbau nicht verwendet. Der Dienst weist den
  Treiber ab, wenn der Aufbau einen anderen Ausgang oder gar keinen nennt.
- beantwortet jede Anfrage mit `PowerSupplyStates`, das alle Ausgänge enthält.
- findet den Namen in `output` von `Set`, `SwitchOn`, `SwitchOff` und `Simulate`
  und als `"output": "ch1"` in der Liste für `check`.
- schaltet **alle** Ausgänge des Geräts ab, auch die, die der Aufbau nicht
  verwendet, wenn `output` in `SwitchOff` leer ist, ohne Lebenszeichen und in der
  Funktion `switch-off`. Schlägt einer fehl, versucht er trotzdem die anderen.
- ersetzt bei `SwitchOff` für einen Ausgang nur wartende `Set` und `SwitchOn` für
  denselben Ausgang.

Ein Treiber für ein Gerät mit einem Ausgang lässt das alles weg und sendet die
Version 1. So läuft er auch mit einem älteren Dienst.

## Alle Ausgänge zusammen

Kann das Gerät nicht an allen Ausgängen gleichzeitig die höchste Leistung liefern,
gib seine höchste Gesamtleistung in `instrument.max_watt` von `Hello` an, und
`limits_power`, wenn es sie selbst einhält. Sonst lehnt DenLab Sollwerte und das
Einschalten darüber ab. Nenne in `connected` auch die Klemmen verschiedener
Ausgänge, die im Gerät verbunden sind, zum Beispiel `ch1.-` und `ch2.-`. DenLab
warnt, wenn sie im Aufbau in verschiedenen Netzen liegen. `Connected` kann für das
tatsächliche Gerät andere Werte nennen.

## Nicht schaltbare Ausgänge

Lässt sich ein Ausgang nicht aus der Ferne schalten, gib das als `unswitchable` in
seinen Nenndaten an, schon in `Hello`, und sende die Version 3 des Protokolls,
auch wenn die Ausgänge keine Namen haben. Der Treiber lässt diesen Ausgang dann
beim Abschalten aus, auch in der Funktion `switch-off`, und zählt ihn nicht als
noch eingeschaltet.

## Ausgeschaltete Ausgänge

Gib in `when_off` der Nenndaten an, was ein Ausgang eines Netzteils tut, während er
ausgeschaltet ist: `WHEN_OFF_DISCONNECTED` (getrennt), `WHEN_OFF_ZERO_VOLT`, wenn er
0 V hält und damit einen angeschlossenen Akku kurzschließt, oder `WHEN_OFF_OTHER`.
Ist er nicht getrennt, zeigt DenLab das an, auch nach `denlab all-off`. Weißt Du es
nicht, lass es weg: DenLab zeigt dann, dass der Ausgang vielleicht nicht getrennt ist.

Misst das Gerät bei ausgeschaltetem Ausgang, melde diese Werte. Darf der Ausgang nicht
eingeschaltet werden, während eine fremde Spannung an ihm anliegt, gib
`no_external_voltage` an. DenLab lehnt das Einschalten dann oberhalb von 0,1 V ab,
und auch, wenn die Spannung fehlt. Ein noch geladener Kondensator zählt mit. Misst das
Gerät bei ausgeschaltetem Ausgang nicht die Spannung an den Klemmen, zum Beispiel weil
sein Relais offen ist, gib `unmeasured_when_off` an. DenLab zeigt die Einschränkung
dann nur an. Ein Ausgang, der 0 V hält, sieht eine solche Spannung nie. Prüfe deshalb
im Treiber den Strom.

## Ausgänge, die nur gemeinsam schalten

Kann das Gerät mehrere Ausgänge nur gemeinsam schalten, nennen die Nenndaten jedes
dieser Ausgänge alle anderen in `switched_with`, schon in `Hello`, und der Treiber
sendet die Version 4 des Protokolls. `SwitchOn` enthält die anderen dann in
`together`: Der Treiber setzt die Schwellen aller, vergleicht die Sollwerte aller
und schaltet dann einmal. `SwitchOff` für einen davon schaltet alle ab und ersetzt
auch ein wartendes `SwitchOn`, das diesen Ausgang in `together` nennt.

## Source-Measure-Units

Die Klasse `SourceMeasureUnit` ist für ein Netzteil, dessen Ausgänge eine negative
Spannung haben, Leistung aufnehmen oder beides können. Alle Regeln für ein Netzteil
gelten. Dazu kommt:

- Eine Spannung ist positiv, wenn `+` das höhere Potential hat, ein Strom, wenn er
  aus `+` herausfließt. Der Treiber rechnet die Werte um, wenn das Gerät es anders
  macht.
- In den Nenndaten kann `min_volt` negativ sein. `max_ampere_in` und `max_watt_in`
  sind der höchste Strom in `+` hinein und die höchste Leistung, die er aufnehmen
  kann. Der Dienst lehnt einen Treiber einer anderen Klasse ab, der sie angibt.
  Der Sollstrom muss innerhalb beider Nennwerte liegen. `max_watt_in` wird bisher nur
  angezeigt.
- Gib an, ob das Gerät OPP hat (`has_opp`). Während ein Ausgang Leistung aufnimmt,
  bestimmt eine Quelle seine Spannung. Ohne OPP prüft der Dienst die Leistung deshalb
  mit dem Spannungslimit statt mit der Sollspannung.
- Der Sollstrom hat kein Vorzeichen und gilt für beide Richtungen. Hat das Gerät
  dafür getrennte Werte, stellt der Treiber beide ein.
- `SwitchOn` enthält auch `ovp_negative_volt`, ohne Vorzeichen, und `ocp_in_ampere`
  für den Strom in `+` hinein. Der Treiber stellt sie ein, soweit das Gerät sie hat.
  Bei 0 V darf keine negative Spannung auftreten.
- Gib `has_uvp` an, wenn das Gerät selbst unter einer Spannung abschalten kann, während
  der Ausgang Leistung aufnimmt, etwa am Ende des Entladens. `SwitchOn` enthält diese
  Spannung dann in `uvp_volt`, ohne Vorzeichen, wenn der Aufbau eine nennt. Der Treiber
  muss sie einstellen. Gib `has_uvp` nicht an, wenn das nur mit verbundenem Treiber
  funktioniert.
- Gib `holds_current` an, wenn der Ausgang einen Sollstrom halten kann und das Gerät dabei
  getrennte Grenzen für positive und negative Spannungen hat. `Set` kann dann `held` statt
  `volt` und `ampere` enthalten: einen Strom mit Vorzeichen, eine höchste und eine
  tiefste Spannung. Der Treiber stellt alle drei ein und meldet sie zurückgelesen in
  `held`, auch bei ausgeschaltetem Ausgang. `set_volt` und `set_ampere` sind dann „keine
  Zahl“. Ein `Set` ohne `held` wechselt zurück zu einer Sollspannung. Der Treiber lehnt
  einen solchen Wechsel bei eingeschaltetem Ausgang ab. `SwitchOn` enthält `held` mit den
  geprüften Werten, die der Treiber vergleicht.
- Das Gerät muss Spannung und Strom messen. Sonst lehnt der Dienst das Einschalten
  ab. Fehlt ein Wert oder lassen sich die Werte 1 s lang nicht lesen, schaltet er aus,
  weil eine Quelle unbemerkt entladen werden könnte.
- Gib `WHEN_OFF_DISCONNECTED` an, wenn es stimmt. Sonst lehnt der Dienst das Einschalten
  mit einem Akku ab.

## Funktionsgeneratoren

Die Klasse `FunctionGenerator` bekommt dieselben Anfragen wie `PowerSupply`, mit
`Generate` statt `Set`. Auch die Regeln zum Abschalten und zum Lebenszeichen gelten.
Der Treiber

- gibt in `signals` der Nenndaten an, was seine Ausgänge können, mindestens die
  Impedanz `output_ohm`. Ohne sie kann der Aufbau keine Last nennen.
- **rechnet alle Spannungen in die an den Klemmen ohne Last um.** Ein Gerät, das auf
  eine Last von 50 Ohm eingestellt ist, erzeugt das Doppelte der angezeigten Spannung.
- beantwortet jede Anfrage mit dem Signal, das er aus dem Gerät gelesen hat, auch bei
  ausgeschaltetem Ausgang. Ein Signal, das das Protokoll nicht kennt, etwa Rauschen,
  meldet er mit `SHAPE_UNSPECIFIED`.
- rundet einen Wert auf die nächste Stufe des Geräts und lehnt einen Wert außerhalb
  seines Bereichs oder eine Form ab, die es nicht hat.
- wählt die Reihenfolge seiner Befehle so, dass bei eingeschaltetem Ausgang **kein
  Wert auf dem Weg außerhalb des alten und des neuen Signals liegt**. Er senkt zum
  Beispiel erst die Amplitude und erhöht dann den Offset.
- beantwortet `Generate` innerhalb von 1 Sekunde, auch bei vielen Abtastwerten.
- vergleicht vor dem Einschalten das Signal mit dem in `SwitchOn`. Hat das Gerät einen
  Schutz gegen zu hohe Spannung, ist `ovp_volt` der höchste Wert für beide Polaritäten.

In Rust hat der Trait `PowerSupplies` dafür die Methode `generate`. Die Bibliothek für
Python unterstützt diese Klasse noch nicht.

## Mehrere Funktionen

Ein Gerät kann mehrere Funktionen haben, zum Beispiel ein Netzteil und ein
Oszilloskop in einem Gehäuse. Der Treiber

- sendet dann die Version 5 des Protokolls und in `functions` von `Hello` alle
  Funktionen mit Namen und Klasse, auch die, die der Aufbau nicht verwendet.
  `instrument_class` bleibt leer. Der Dienst weist den Treiber ab, wenn der Aufbau
  keine, eine andere oder eine andere Klasse nennt.
- benennt jeden Ausgang nach seiner Funktion: `supply`, wenn die Funktion nur einen
  hat, sonst `supply.ch1` und so weiter. Dieser Name steht in `outputs` von `Hello`
  und überall, wo eine Nachricht oder `check` einen Ausgang nennt, auch in `outputs`
  von `DENLAB_DRIVER_CONFIG`.
- beantwortet `Read` und alle Anfragen für einen Ausgang mit `PowerSupplyStates`
  für die Ausgänge aller Funktionen. Gibt es keine, ist die Liste leer.
- findet den Namen des Oszilloskops in `function` von `Capture`.
- **beantwortet alle anderen Anfragen, während er auf einen Trigger wartet**, so
  schnell wie immer. Kann das Gerät dabei nicht abschalten, bricht der Treiber die
  Aufnahme ab und beantwortet sie mit `Failed`.
- nennt in `connected` auch die Klemmen des Oszilloskops, zum Beispiel `scope.GND`,
  wenn es mit `supply.-` verbunden ist.
- beantwortet eine Anfrage, die wegen einer anderen Funktion nicht möglich ist, mit
  `Failed` und dem Grund.
- nennt in `trigger_connections` von `Hello`, welcher Ausgang im Inneren des Geräts
  einen anderen Ausgang oder eine Aufnahme starten kann, mit der Verzögerung und
  ihrer Schwankung, soweit bekannt. DenLab verwendet das bisher nur in Simulationen,
  um zu sagen, welchen Trigger ein Test hätte.

Schaltet der Treiber alle Ausgänge ab, gilt das für alle Funktionen. In Rust hat
die Bibliothek dafür den Trait `Combined`. Die Bibliothek für Python unterstützt
mehrere Funktionen noch nicht.

## Gekoppelte Ausgänge

Manche Geräte können ihre Ausgänge in Reihe oder parallel verbinden oder einen
Ausgang einem anderen folgen lassen (Tracking). Ein Sollwert ändert dann auch den
anderen Ausgang, dessen Grenzen niemand geprüft hat. Gib in `coupling` von `Hello`
an, ob der Treiber das bemerkt:

- `COUPLING_DETECTED`: Jede Antwort nennt die gekoppelten Ausgänge in
  `coupled_with`, auch wenn sie aus sind. Unmittelbar vor `Set` und `SwitchOn`
  liest der Treiber das aus dem Gerät und antwortet mit `Failed`, wenn der Ausgang
  gekoppelt ist. Abschalten muss er gekoppelte Ausgänge trotzdem.
- `COUPLING_IMPOSSIBLE`: Das Gerät kann seine Ausgänge nicht koppeln.
- Sonst zeigt DenLab bei jedem Ausgang eine Warnung, schon bevor etwas
  eingeschaltet wird.

Zwei Bibliotheken erledigen das alles. [Vorlagen](../drivers/templates/README_de.md)
zeigen, wie Du damit einen Treiber schreibst:

- Python: [`drivers/python`](../drivers/python/README_de.md), mit dem Treiber
  für das FNIRSI DPS-150 als Beispiel
- Rust: [`core/src/driver.rs`](../core/src/driver.rs), mit
  [`core/src/mock.rs`](../core/src/mock.rs) als Beispiel. Für ein Oszilloskop
  siehe [`drivers/hantek-6254bc`](../drivers/hantek-6254bc/README_de.md)

## Fehler simulieren

Der Treiber `simulated` speichert sein Gerät in `simulated/NAME.json` im
Ordner für den Zustand, oder jeden Ausgang in `simulated/NAME.AUSGANG.json`. Solange daneben `simulated/NAME.fault` existiert, fällt
das Gerät aus: Der Inhalt der Datei ist `hang`, `lost`, `crash`,
`ignore-set`, `trip` oder, bei einem Oszilloskop, `lost-capture` oder `crash-capture`.
