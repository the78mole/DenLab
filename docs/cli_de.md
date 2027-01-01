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
| `denlab hold NAME --current "1 A" --highest-voltage "5 V"` | stellt einen Strom statt einer Spannung ein, nur für eine [Source-Measure-Unit](#source-measure-unit-im-aufbau) |
| `denlab generate NAME --frequency "1 kHz" --amplitude "2 V"` | stellt das Signal eines [Funktionsgenerators](#funktionsgenerator) ein |
| `denlab on NAME`, `denlab off NAME` | schaltet den Ausgang |
| `denlab all-off` | schaltet alle Ausgänge aller Geräte im Aufbau ab |
| `denlab capture NAME --channel 1 --time "500 us"` | [zeichnet Signale](#oszilloskop) mit einem Oszilloskop auf |
| `denlab release NAME` | gibt die Bedienung am Gerät frei |
| `denlab record start`, `denlab record stop` | startet und beendet eine [Aufzeichnung](#aufzeichnungen) aller Geräte |
| `denlab record list` | zeigt alle Aufzeichnungen |
| `denlab record export [ID] -o DATEI` | schreibt eine Aufzeichnung als CSV oder JSON, ohne `ID` die neueste |
| `denlab test from-recording [ID] -o DATEI` | macht aus einer Aufzeichnung einen [Test](#test-datei) |
| `denlab test check DATEI` | prüft eine Test-Datei mit dem Aufbau |
| `denlab test run DATEI` | [führt einen Test aus](#einen-test-ausführen) und wartet auf sein Ende, mit `--real` auch an echten Geräten |
| `denlab test stop` | beendet den laufenden Test und schaltet seine Ausgänge ab |
| `denlab test schema` | zeigt das JSON-Schema der Test-Datei |
| `denlab check` | prüft die Aufbau-Datei |
| `denlab schema` | zeigt das JSON-Schema der Aufbau-Datei |
| `denlab serve` | führt den Dienst in diesem Terminal aus, mit `--no-web` ohne Weboberfläche |
| `denlab stop` | schaltet alle Ausgänge ab und beendet den Dienst |

Bei einem Gerät mit [mehreren Ausgängen](#mehrere-ausgänge) ist `NAME` einer
davon, etwa `supply.ch1`. `status`, `measure`, `off` und `release` nehmen auch
das Gerät an. Bei einem mit [mehreren Funktionen](#mehrere-funktionen) ist es ein
Name wie `combo.scope` oder `combo.supply.ch1`.

| Option | Variable | Bedeutung |
| --- | --- | --- |
| `--json` | | Ergebnis als JSON |
| `--setup DATEI` | `DENLAB_SETUP` | Aufbau-Datei, sonst `denlab.yaml` im aktuellen Ordner |
| `--port PORT` | `DENLAB_PORT` | Port des Dienstes auf diesem Rechner, sonst 7370 |
| | `DENLAB_STATE_DIR` | Ordner für Aufzeichnungen, das Protokoll des Dienstes und Dateien der Treiber |

## Weboberfläche

Solange der Dienst läuft, bietet er auf diesem Rechner unter
<http://localhost:7370> die Weboberfläche an. **Test bench** zeigt den Prüfling,
die Geräte und ihre Verbindungen mit Live-Werten: Netzgeräte und
Funktionsgeneratoren links, Oszilloskope rechts. Die Geräte lassen sich dort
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

- **Record** startet eine [Aufzeichnung](#aufzeichnungen), **Recordings** zeigt
  alle mit Download als CSV und JSON.

### Einen Test bearbeiten

**Tests** zeigt die [Tests](#test-datei) im Ordner `tests` neben der Setup-Datei.
**New test** beginnt einen leeren, und **Make test** unter **Recordings** macht
einen aus einer Aufzeichnung. Ein Test öffnet sich als Prüfplatz mit Zeitleiste:

![Editor für Tests mit dem Prüfplatz und einer Zeitleiste für alle Geräte](images/timeline.png)

- Beim Bearbeiten wird **nichts an einem Gerät eingestellt**.
- Der Prüfplatz zeigt die Einstellungen zum gewählten Zeitpunkt. Er lässt sich
  mit dem Schieber, dem Feld **Time**, den Marken oder den Pfeilen ändern, die
  zum nächsten Ereignis springen.
- Eine Änderung an einem Gerät wird ein Ereignis zu diesem Zeitpunkt. Die
  Zeitleiste zeigt die Ereignisse dort und kann sie löschen.
- **Linear ramp** ändert die Werte gleichmäßig vom letzten Ereignis bis zu
  diesem. Für eine Rampe von 12 V bei 10 s auf 24 V bei 20 s bei 10 s 12 V
  einstellen (oder **Hold values** benutzen), dann bei 20 s 24 V, und dort
  **Linear ramp** wählen.
- Ein Doppelklick auf ein Gerät zeigt alle seine Ereignisse in diesem Schritt.
  Dort gibst Du auch die **Erwartungswerte** und das **Modell** des Prüflings an
  diesem Gerät ein, siehe [Testdatei](#test-datei). DenLab füllt beides nicht aus
  den Einstellungen aus. Mit einem Modell lassen sich weitere hinzufügen, etwa mit
  einem Fehler, und angeben, ob der Schritt damit bestehen oder fehlschlagen muss.

  ![Erwartungswerte und Modell des Prüflings im Editor](images/expected-values.png)

- Dort gibt es auch **Add wait point**. Der Schritt wartet dann zum gewählten
  Zeitpunkt, bis ein Messwert in seinen Grenzen liegt. Die Zeitleiste zeigt
  Wartepunkte als gelbe Balken.

  ![Wartepunkt im Editor](images/wait-point.png)

- Die Zeitleiste zeigt [Aufnahmen](#signalverläufe-und-aufnahmen) eines
  Oszilloskops als grüne Punkte, und ein Doppelklick darauf zeigt, was sie
  erwarten. Aufnahmen und Modelle eines Verstärkers lassen sich nur in der Datei
  hinzufügen und ändern. Der Editor zeigt sie, behält sie bei und kann sie löschen.

  ![Aufnahme eines Oszilloskops im Editor](images/capture-in-test.png)

- **Starts** in den Details eines Netzteils oder Generators legt fest, ob sein Signal
  [zusammen mit einem anderen](#trigger-zwischen-geräten) startet. Verschiebst Du
  das andere, verschiebt es sich mit. Über dem Prüfplatz sagt der Editor,
  welchen Trigger es gibt.

  ![Start eines Signals im Editor](images/trigger-in-test.png)

- DenLab prüft den Test nach jeder Änderung gegen das Setup und seine Grenzwerte
  und sagt, warum er nicht laufen kann. Die Treiber prüfen auch,
  ob ihre Geräte die Werte annehmen, ohne sie einzustellen und auch ohne
  angeschlossenes Gerät. Der Editor nennt die Geräte, deren Treiber das nicht
  können.
- **Save** schreibt die Datei, auch wenn der Test noch nicht laufen kann.
  Kommentare in der Datei gehen verloren. Hat jemand anderes die Datei geändert,
  hilft Speichern unter anderem Namen.
- **Run** startet den Test so, wie er zu sehen ist, auch ungespeichert, und
  wechselt zum Prüfplatz mit den Live-Werten. Bei echten Geräten fragt DenLab vor
  jedem Lauf nach.

Läuft ein Test, auch einer von der Kommandozeile, zeigt ihn jede Ansicht mit
**Stop test**. Sein Ergebnis bleibt, bis es geschlossen wird:

![Ergebnis eines Tests in der Simulation über dem Prüfplatz](images/test-result.png)

## Oszilloskop

Ein Gerät der Klasse `Oscilloscope` zeichnet Signale auf:

```sh
denlab capture scope --channel 1 --channel "2=500 mV" --time "500 us" --trigger "1.5 V" -o capture.csv
```

- `--channel` kann mehrfach vorkommen. Die Skala ist die Spannung pro
  Skalenteil, ohne Angabe 1 V. `--time` ist die Zeit pro Skalenteil. Der Treiber
  lehnt Werte ab, die das Gerät nicht hat.
- Mit `--trigger` beginnt die Aufnahme, wenn das Signal diesen Pegel mit
  steigender Flanke kreuzt, mit `--falling` mit fallender. `--trigger-channel`
  wählt einen anderen Kanal als den ersten. Ohne Trigger innerhalb von 2 s, oder
  innerhalb von `--timeout` bis 10 s, schlägt der Befehl fehl.
- `-o` schreibt alle Abtastwerte als CSV, oder als JSON, wenn der Name mit
  `.json` endet. In CSV zählt die Zeit ab dem Trigger. Eine vorhandene Datei wird
  nicht überschrieben.
- Liegt ein Signal außerhalb des Bereichs, erscheint eine Warnung, und in JSON
  `clipped`.
- Die Spannungen sind die am Eingang des Oszilloskops. Bei einem 10:1-Tastkopf
  müssen sie mit 10 multipliziert werden.

Eine Aufnahme ändert keinen Ausgang und ist auch während eines Tests möglich,
außer der Test verwendet das Oszilloskop für eigene
[Aufnahmen](#signalverläufe-und-aufnahmen). Sie ist noch nicht Teil einer [Aufzeichnung](#aufzeichnungen), und die Weboberfläche
zeigt nur, ob das Oszilloskop verbunden ist.

## Funktionsgenerator

Ein Gerät der Klasse `FunctionGenerator` erzeugt Signalverläufe:

```sh
denlab generate generator --shape square --frequency "1 kHz" --amplitude "2 V" --offset "500 mV"
denlab on generator
```

- `--shape` ist `sine`, `square`, `triangle` oder `ramp`, ohne Angabe `sine`.
- `--amplitude` ist der **Spitzenwert**: Dieses Signal geht von -1,5 V bis 2,5 V.
- `--samples DATEI` erzeugt statt einer Standardform einen eigenen Verlauf. Die
  Datei enthält für eine Periode eine Zahl zwischen -1 und 1 pro Zeile, höchstens
  100 000. Die Amplitude skaliert sie.
- `--periods 5` erzeugt fünf Perioden nach dem Einschalten. Der Ausgang bleibt
  danach an. Ohne Angabe läuft das Signal dauernd.
- Jeder Befehl stellt das ganze Signal ein, auch bei eingeschaltetem Ausgang. Was
  fehlt, bekommt den Standardwert, nicht den letzten Wert.
- Der Treiber lehnt Werte ab, die außerhalb des Bereichs des Geräts liegen.

**Alle Spannungen gelten ohne Last**, außer der
[Aufbau](#funktionsgenerator-im-aufbau) nennt die Last. Viele Generatoren zeigen
stattdessen die Spannung mit einer Last von 50 Ohm an: Ohne diese Last ist sie
doppelt so hoch.

![Prüfplatz mit Funktionsgenerator, Netzgerät, Verstärker und Oszilloskop](images/function-generator.png)

Das Bedienfeld in der Weboberfläche hat alle Einstellungen, auch die Datei mit
einem eigenen Verlauf. Der Prüfplatz zeigt Frequenz und Amplitude. DenLab zeigt das
Signal, das am Gerät eingestellt ist. Es misst das Signal nicht.

Eine [Aufzeichnung](#aufzeichnungen) enthält das Signal, ein daraus gemachter Test
aber nicht. [Tests](#signalverläufe-und-aufnahmen) können einen Funktionsgenerator
verwenden.

## Aufzeichnungen

```sh
denlab record start
denlab on supply
denlab off supply
denlab record stop
denlab record export -o test.csv
```

Eine Aufzeichnung enthält jede Messung aller Geräte, je Gerät etwa 10 pro
Sekunde, und was mit ihnen gemacht wurde, egal ob auf der Kommandozeile oder in
der Weboberfläche. Es gibt immer nur eine gleichzeitig. Beim Beenden schaltet
der Dienst erst alle Ausgänge ab und beendet dann die Aufzeichnung.

- **CSV** ist eine Tabelle der Messwerte: Zeit in UTC, Sekunden seit dem Start,
  Gerät, ob der Ausgang an ist, Messwerte und Sollwerte mit der Einheit im
  Spaltennamen, CV oder CC und eine ausgelöste Schutzfunktion.
- **JSON** enthält zusätzlich die Ereignisse, zum Beispiel `set`, `on`, `off`
  oder `disconnected`, mit Zeit, Sollwerten und dem Ergebnis `result`: `ok`,
  `failed` mit Grund, oder `unknown`, wenn die Aufzeichnung vorher endete. Die Einheiten stehen in `units`, auch die
  Aufbau-Datei und die Geräte sind enthalten.
- `sha256` der Aufbau-Datei ist die Version des Aufbaus. In CSV steht sie in
  jeder Zeile.

![Aufzeichnungen in der Weboberfläche mit Download als CSV und JSON](images/recordings.png)

`export` überschreibt keine Datei. Ohne `-o` schreibt es ins Terminal, und ohne
`--format` schreibt es CSV, oder JSON, wenn der Dateiname auf `.json` endet.

Der Dienst schreibt jede Messung sofort. Deshalb lässt sich eine Aufzeichnung
auch lesen, während sie läuft oder nachdem der Dienst gewaltsam beendet wurde.
Fällt der Rechner aus, kann etwa die letzte Sekunde fehlen.
Die Dateien liegen im Ordner, den `denlab record list` zeigt. Eine Stunde
braucht etwa 10 MB je Gerät. Nur Dein Benutzerkonto kann sie lesen. DenLab löscht keine Aufzeichnungen, Du kannst die
Dateien aber löschen.

## Exit-Codes

| Code | Bedeutung |
| --- | --- |
| 0 | ausgeführt, beim Einstellen und Schalten vom Gerät bestätigt |
| 1 | anderer Fehler |
| 2 | falscher Aufruf, Wert ohne Einheit oder unbekanntes Gerät |
| 3 | die Aufbau-Datei oder die Test-Datei fehlt oder ist ungültig |
| 4 | von DenLab abgelehnt, zum Beispiel wegen eines Limits |
| 5 | vom Gerät nicht ausgeführt, oder sein Zustand ist unbekannt |
| 6 | der Dienst startet nicht, antwortet nicht oder läuft mit einem anderen Aufbau |
| 7 | ein Test ist gelaufen, aber ein Messwert war nicht wie erwartet |

Nach `denlab off`, `all-off` und `stop` heißt Code 0 auch, dass die
Abschaltfunktion eines Treibers benutzt wurde, weil der Treiber nicht
reagiert oder das Abschalten nicht bestätigt hat. Die Antwort nennt den Grund.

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
      ratings:        # was das Gerät kann, ohne Angabe unbekannt
        voltage: 30 V
        current: 5 A
        power: 100 W
```

Alle anderen Teile sind optional. Sie beschreiben, was angeschlossen ist, und
die Weboberfläche zeichnet es:

```yaml
station:            # Prüfplatz mit den Geräten
  name: Prüfplatz 2
adapter:            # Prüfadapter, etwa ein Nadelbett oder ein Kabelbaum
  name: Nadelbett Revision B
dut:
  name: Relaisplatine
connections:        # Netze mit Namen, jedes verbindet mindestens zwei Anschlüsse
  supply: [supply.+, adapter.X1, adapter.P7, dut.VIN]
  ground: [supply.-, dut.GND]
```

Ein Netzgerät hat die Anschlüsse `+` und `-`, ein Funktionsgenerator `OUT` und
`GND`, ein Oszilloskop `CH1` bis `CH4` und `GND`. Die Namen der Anschlüsse am
Prüfadapter und am Prüfling (DUT) sind frei. Der Prüfadapter leitet nur weiter:
Seine Anschlüsse in einem Netz sind miteinander verbunden. Ein
Anschluss gehört nur zu einem Netz.

![Prüfplatz mit einem Nadelbett zwischen zwei Netzgeräten und dem Prüfling](images/test-adapter.png)

#### Mehrere Ausgänge

Hat ein Gerät mehrere Ausgänge, nennt der Aufbau die, die er verwendet. Jeder hat
eigene Limits und Anschlüsse:

```yaml
instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs:            # statt limits
      ch1: {limits: {voltage: 12 V}}
      ch2: {limits: {voltage: 5 V, current: 1 A}}
    simulation:         # nur für den Treiber "simulated"
      outputs:          # alle Ausgänge des Geräts, sonst die von oben
        ch1: {load: 10 Ohm}
        ch2: {ratings: {voltage: 6 V}}
        ch3: {}
connections:
  vin: [supply.ch1.+, dut.VIN]
  logik: [supply.ch2.+, dut.VDD]
  masse: [supply.ch1.-, supply.ch2.-, dut.GND]
```

![Prüfplatz mit zwei Ausgängen eines Netzgeräts; ein dritter ist an, den der Aufbau nicht nennt](images/several-outputs.png)

Die Namen bestimmt der Treiber. Passt der Aufbau nicht dazu, zeigt der Zustand
des Geräts, welche Namen möglich sind. In Befehlen, Tests und Aufzeichnungen und
in der Weboberfläche heißt ein Ausgang `supply.ch1`.

Manche Ausgänge haben eine feste Spannung oder nur bestimmte, und manche werden
nicht gemessen. Das gibt der Treiber an. DenLab lehnt dann jede andere Spannung
ab, auch in einem Test, und zeigt die Messwerte als unbekannt. Ein Test muss die
festen Werte nennen, kann also keinen Ausgang verwenden, der seine gewählte
Spannung nicht meldet. DenLab schaltet keinen Ausgang ein, der seine Grenze
überschreiten kann: Wählt ein Schalter am Gerät die Spannung und meldet das
Gerät die gewählte nicht, zählt die höchste. Ein fester Strom muss innerhalb der
Grenze liegen, außer das Gerät hat eine OCP. Ein unbekannter zählt als über der
Grenze. Dasselbe gilt für die Leistung. Auch die Simulation kann das:

```yaml
    simulation:
      outputs:
        logic:
          ratings:
            voltages: [3.3 V, 5 V]    # nur diese, statt voltage
            current: 3 A
            fixed_voltage: true       # wird am Gerät gewählt
            fixed_current: true       # immer auf 3 A begrenzt
            not_measured: true
            without_thresholds: true  # weder OCP noch OPP
```

![Prüfplatz mit einem Netzgerät, das einen einstellbaren Ausgang hat, einen festen ohne Messung und einen mit zwei möglichen Spannungen](images/fixed-voltage.png)

Ein Ausgang, den DenLab nicht schalten kann, ist möglicherweise immer
eingeschaltet, und so zeigt DenLab ihn auch. Ein Test kann ihn nicht verwenden.
`denlab all-off` und `denlab stop` nennen ihn getrennt (`not_switchable` in JSON),
und der Exit-Code gilt nur für die anderen Ausgänge. Können seine festen Werte
seine Grenzen überschreiten, steht dort eine Warnung, solange der Aufbau geladen
ist. Sieh für ihn einen Schalter in Hardware vor. In der Simulation heißt das
`not_switchable: true` in den Nenndaten.

![Prüfplatz nach dem Abschalten aller Ausgänge; einen davon kann DenLab nicht schalten](images/not-switchable.png)

Manche Ausgänge sind ausgeschaltet nicht getrennt, sondern halten zum Beispiel 0 V.
Ein angeschlossener Akku wird dann kurzgeschlossen. `denlab status`, die
Weboberfläche und `denlab all-off` (`not_disconnected` in JSON) zeigen das, auch wenn
der Treiber es nicht weiß. In der Simulation ist es `when_off: zero_volt` in den
Nenndaten. Sonst misst ein ausgeschalteter simulierter Ausgang die Spannung seiner
`source`. Mit `no_external_voltage: true` schaltet DenLab einen Ausgang nicht ein, der
schon eine fremde Spannung misst.

Manche Geräte können mehrere Ausgänge nur gemeinsam schalten. DenLab zeigt, welche
das sind, und `on` und `off` für einen davon gelten für alle. Es schaltet sie nur
ein, wenn der Aufbau alle nennt und die Sollwerte aller innerhalb ihrer Grenzen
liegen. Bleibt einer nicht eingeschaltet, schaltet `on` alle wieder ab. Ein Test,
der einen davon einschaltet, muss alle verwenden und zu denselben Zeiten schalten;
er stellt die Werte aller ein, bevor er sie einschaltet. In der Simulation nennen
die Nenndaten jedes Ausgangs die anderen, zum Beispiel `switched_with: [ch2]`.

![Prüfplatz mit zwei Ausgängen, die nur gemeinsam schalten](images/switch-together.png)

Nennt der Treiber eine höchste Leistung für alle Ausgänge zusammen, addiert DenLab
die höchsten Leistungen, die die Sollwerte aller eingeschalteten Ausgänge zulassen,
auch derer, die der Aufbau nicht nennt. Darüber lehnt es `on`, `set` und einen Test
ab. Eine Warnung gibt es auch, wenn Klemmen, die im Gerät verbunden sind, im Aufbau
in verschiedenen Netzen liegen. In der Simulation:

```yaml
    simulation:
      total_power: 100 W
      connected_terminals: [[ch1.-, ch2.-]]
      outputs: {ch1: {}, ch2: {}}
```

Ausgänge können auch am Gerät selbst gekoppelt sein: in Reihe, parallel oder durch
Tracking. Ein Sollwert für einen ändert dann auch einen anderen. Solche Ausgänge
stellt DenLab nicht ein und schaltet sie nicht ein. Werden sie gekoppelt, während
einer davon an ist, warnt es. Das Abschalten funktioniert immer. Kann ein Treiber
nicht erkennen, ob Ausgänge gekoppelt sind, gibt es eine Warnung; prüfe es dann am
Gerät. In der Simulation schreibst Du `"coupled_with":["ch2"]` in die Datei eines
Ausgangs, siehe [Treiberprotokoll](driver-protocol_de.md#fehler-simulieren).

![Prüfplatz mit zwei Ausgängen, die gekoppelt wurden, während einer davon an ist](images/coupled.png)

Einen Ausgang, den der Aufbau nicht nennt, stellt DenLab nicht ein und schaltet
ihn nicht ein. Ist er an, gibt es eine Warnung. `denlab off supply.ch1` schaltet
einen Ausgang ab. `denlab off supply` und `denlab all-off` schalten alle Ausgänge
des Geräts ab, auch die, die der Aufbau nicht nennt. Dasselbe geschieht
[in jedem Zweifelsfall](#was-der-dienst-von-selbst-tut), zum Beispiel wenn ein
Test abgebrochen wird oder der Treiber das Abschalten eines einzelnen Ausgangs
nicht bestätigt. `release` gibt immer die Bedienung des ganzen Geräts frei.

#### Mehrere Funktionen

Manche Geräte sind mehrere in einem Gehäuse, zum Beispiel ein Netzteil und ein
Oszilloskop. Der Aufbau nennt die Funktionen, die er verwendet, jede mit ihrer
Klasse und mit eigenen Grenzen, Ausgängen und Klemmen:

```yaml
instruments:
  combo:                      # ein Gerät, ein Treiber, eine Verbindung
    driver: simulated
    functions:                # statt class, limits und outputs
      supply:
        class: PowerSupply
        outputs:
          ch1: {limits: {voltage: 12 V, current: 1 A}}
          ch2: {limits: {voltage: 5 V, current: 1 A}}
      scope:
        class: Oscilloscope
    simulation:               # nur für den Treiber "simulated"
      functions:              # alle Funktionen des Geräts, sonst die oben
        supply: {class: PowerSupply, outputs: {ch1: {load: 10 Ohm}, ch2: {}}}
        scope: {class: Oscilloscope}
connections:
  vin: [combo.supply.ch1.+, dut.VIN]
  logic: [combo.supply.ch2.+, combo.scope.CH2, dut.VDD]
  output: [combo.scope.CH1, dut.OUT]
  ground: [combo.supply.ch1.-, combo.supply.ch2.-, combo.scope.GND, dut.GND]
```

![Prüfplatz mit einem Kombigerät: links sein Netzteil, rechts sein Oszilloskop](images/several-functions.png)

Jede Funktion arbeitet wie ein Gerät ihrer Klasse und heißt zum Beispiel
`combo.scope`. Alle teilen sich den Treiber und die Verbindung: Geht sie verloren,
gilt das für alle. `denlab off combo.supply` schaltet eine Funktion ab,
`denlab off combo` und
[jeder Zweifelsfall](#was-der-dienst-von-selbst-tut) alle Ausgänge des Geräts, auch
die einer Funktion, die der Aufbau nicht nennt.

Während das Oszilloskop auf einen Trigger wartet, lassen sich die anderen
Funktionen bedienen und abschalten. Der Treiber bestimmt die Namen und Klassen.
Passt der Aufbau nicht, zeigt der Zustand des Geräts, welche möglich sind. Eine
Funktion, die der Aufbau nicht nennt, bedient DenLab nicht.

Die höchste Leistung aller Ausgänge zusammen gilt für alle Funktionen. Die Namen in
`connected_terminals` und `coupled_with` beginnen dann mit der Funktion, zum
Beispiel `connected_terminals: [[supply.ch1.-, scope.GND]]`.

[`examples/combined.yaml`](../examples/combined.yaml) ist ein Aufbau zum
Ausprobieren.

#### Oszilloskop im Aufbau

Ein Oszilloskop hat keinen Ausgang und kann deshalb keine Limits haben. Das
simulierte sieht ein Rechtecksignal von 0 V bis 2 V, an Kanal 1 mit 1 kHz, an
Kanal 2 mit 2 kHz und so weiter:

```yaml
instruments:
  scope:
    class: Oscilloscope
    driver: simulated   # oder ein Befehl, siehe drivers/hantek-6254bc
```

#### Funktionsgenerator im Aufbau

```yaml
instruments:
  generator:
    class: FunctionGenerator
    driver: simulated
    limits: {voltage: 5 V}  # ohne Angabe 42 V
    load: 50 Ohm            # was angeschlossen ist, falls bekannt
    simulation:             # nur für den Treiber "simulated"
      ratings: {voltage: 20 V, frequency: 25 MHz, output_impedance: 50 Ohm}
```

- Die Spannungsgrenze gilt für **den höchsten und den niedrigsten Wert des
  Signals**, also für Offset und Amplitude zusammen: Mit 5 V ist eine Amplitude von
  3 V bei einem Offset bis 2 V möglich. Auch bei einem eigenen Verlauf zählt die
  Amplitude, selbst wenn seine Abtastwerte sie nicht erreichen.
- Grenzen für Strom und Leistung gibt es nicht, weil DenLab beides an einem
  Generator weder einstellen noch messen kann.
- Mit `load` gelten alle Spannungen dieses Ausgangs mit dieser Last, auch die
  Grenze. DenLab rechnet sie mit der Ausgangsimpedanz um, die der Treiber angibt.
  Fehlt die Last in Wirklichkeit, ist die Spannung höher als die Grenze, bei 50 Ohm
  doppelt so hoch. Gib sie deshalb nur an, wenn sie immer angeschlossen ist.
- Ein Generator kann [mehrere Ausgänge](#mehrere-ausgänge) haben und
  [eine von mehreren Funktionen](#mehrere-funktionen) eines Geräts sein. Die
  Anschlüsse heißen dann zum Beispiel `combo.generator.OUT`.

Das simulierte Oszilloskop sieht das Signal des simulierten Generators noch nicht.
[`examples/generator.yaml`](../examples/generator.yaml) ist ein Aufbau zum
Ausprobieren.

#### Source-Measure-Unit im Aufbau

Eine Source-Measure-Unit (SMU) ist ein Netzteil, dessen Ausgänge auch eine negative
Spannung haben, Leistung aufnehmen oder beides können. Ihre Klasse ist
`SourceMeasureUnit`. Sie funktioniert überall wie ein Netzteil, auch in der
Weboberfläche und in einem Test, und hat mehr Limits:

```yaml
instruments:
  smu:
    class: SourceMeasureUnit
    driver: simulated
    limits:
      voltage: 15 V
      negative_voltage: 5 V  # erlaubt bis -5 V; ohne Angabe keine negative Spannung
      current: 2 A           # aus + heraus
      current_in: 1 A        # in + hinein, ohne Angabe wie current
      power: 20 W            # für Abgeben und Aufnehmen
      lowest_voltage: 10.5 V # der Quelle, während der Ausgang Leistung aufnimmt
    simulation:
      load: 1 Ohm            # Innenwiderstand der Quelle
      source: 12 V           # zum Beispiel ein Akku
      ratings: {voltage: 20 V, negative_voltage: 20 V, current: 3 A, current_in: 3 A, power_in: 12 W}
```

- `denlab set smu --voltage "-5 V"` stellt eine negative Spannung ein. In einem
  Test können Spannungen noch nicht negativ sein.
- Ein gemessener Strom ist negativ, wenn er in `+` hineinfließt. `denlab status` und
  die Weboberfläche zeigen, ob der Ausgang Leistung abgibt oder aufnimmt.
- Der eingestellte Strom ist der höchste in beiden Richtungen. DenLab kann die
  Richtungen noch nicht getrennt einstellen. Ein Sollstrom muss deshalb innerhalb
  beider Limits liegen.
- Während der Ausgang Leistung aufnimmt, bestimmt die Quelle die Spannung. Sie kann
  höher sein als die eingestellte. Hat das Gerät kein OPP, prüft DenLab das
  Leistungslimit deshalb mit dem Spannungslimit. Gib ein Spannungslimit an, das zu
  Deiner Quelle passt.
- Beim Einschalten stellt der Treiber OVP und OCP für beide Vorzeichen ein, soweit
  das Gerät sie hat.

**Einen Strom statt einer Spannung einstellen**, etwa um einen Akku zu laden oder eine
Diode zu prüfen, geht mit `denlab hold`:

```sh
denlab hold smu --current "500 mA" --highest-voltage "14 V"
denlab on smu
denlab hold smu --current "-500 mA"   # in + hinein: entlädt einen Akku
```

- Der Ausgang ändert seine Spannung, um den Strom zu erreichen. Sie bleibt zwischen der
  tiefsten, 0 V ohne `--lowest-voltage`, und der höchsten. **Ist nichts angeschlossen,
  erreicht die Spannung eine davon.** Der Treiber stellt beide im Gerät ein.
- Beide Spannungen müssen innerhalb der Limits im Aufbau liegen. Hat das Gerät nur
  eine Grenze für beide Polaritäten, lehnt DenLab einen Sollstrom ab.
- Bei eingeschaltetem Ausgang bleibt eine Spannung, die Du nicht angibst, wie sie ist.
- `denlab set` wechselt zurück zu einer Sollspannung. DenLab wechselt dazwischen nur bei
  ausgeschaltetem Ausgang.
- Ein Strom in `+` hinein braucht eine `lowest_voltage`, siehe unten.
- `denlab status` und die Weboberfläche zeigen, ob der Ausgang eine Grenze erreicht hat.
  Tests können noch keine Sollströme verwenden, und die Weboberfläche zeigt sie nur an.

**Ein zu tief entladener Akku nimmt Schaden und kann später brennen.** Gib deshalb
seine niedrigste Spannung `lowest_voltage` an, ohne Vorzeichen. DenLab

- schaltet dann den Ausgang aus, wenn die gemessene Spannung darunter liegt, während
  er Leistung aufnimmt, etwa 0,1 s nach der Messung des Geräts. Während der Ausgang den
  Akku lädt, darf sie niedriger sein.
- lehnt eine Sollspannung unter `lowest_voltage` ab, wenn der Ausgang nach einem
  Verbindungsverlust eingeschaltet bleibt und das Gerät das Entladen nicht selbst
  beendet. Ab dieser Spannung beendet die Sollspannung das Entladen ohnehin.
- lehnt im selben Fall einen Sollstrom in `+` hinein ab, weil er den Akku bis 0 V
  entladen würde, und einen aus `+` heraus, dessen höchste Spannung unter
  `lowest_voltage` liegt.
- lehnt das Einschalten ab, wenn der Ausgang ausgeschaltet nicht getrennt ist, weil er
  den Akku dann entladen könnte.
- schaltet aus, wenn es Spannung und Strom 1 s lang nicht lesen kann.

Ohne `lowest_voltage` schaltet DenLab den Ausgang aus, sobald er Leistung aufnimmt, auch
wenn er beim Verbinden schon eingeschaltet war. Das passiert auch bei einem
Kondensator, der sich entlädt, weil Du die Sollspannung senkst. Auch am Ende
des Ladens kann es passieren. Ein Strom bis 1 % des eingestellten, mindestens aber
0,1 mA und höchstens 10 mA, zählt nicht, weil kein Gerät genau 0 A misst. DenLab lehnt
dann auch einen Sollstrom in `+` hinein ab. Der Grund wird angezeigt, bis Du wieder einschaltest.

Zum Ausprobieren ohne echten Akku gibt es für ein simuliertes Gerät
`undervoltage_protection: true` in `ratings`: Es beendet das Entladen dann selbst.

Mit `allow` in den `limits` kannst Du jedes davon erlauben, wenn Du weißt, dass es
sicher ist:

| `allow` | Was DenLab dann nicht mehr ablehnt |
| --- | --- |
| `absorb_without_lowest_voltage` | Leistung bis 0 V aufzunehmen, nur für eine Quelle, die dadurch keinen Schaden nimmt, etwa einen Kondensator |
| `not_disconnected_when_off` | einzuschalten, obwohl der Ausgang ausgeschaltet nicht getrennt ist |
| `discharge_without_own_protection` | eine Sollspannung unter `lowest_voltage` oder einen Sollstrom, der eine Quelle zu tief entladen könnte, obwohl bei einem Verbindungsverlust nichts das Entladen beendet |

![Prüfplatz mit einer Source-Measure-Unit, die Leistung aus einem Akku aufnimmt](images/source-measure-unit.png)

[`examples/smu.yaml`](../examples/smu.yaml) ist ein Aufbau zum Ausprobieren.

#### Echte Geräte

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
also als höchste Leistung, die die Werte zulassen. Ein Treiber kann die
Nenndaten seines Geräts angeben, `denlab status` zeigt sie an. Dann lehnt DenLab
auch Sollwerte außerhalb davon ab, selbst wenn die Limits im Aufbau höher sind.
Eine geänderte Datei gilt nach `denlab stop`.

## Test-Datei

> [!NOTE]
> Das Format kann sich noch ändern.

Ein Test beschreibt Signale an den Anschlüssen des Prüflings, keine Befehle für
ein Gerät. Er ist YAML oder JSON, beschrieben durch
[`schema/test.schema.json`](../schema/test.schema.json):

```yaml
name: Relaisplatine, Einschalten
steps:
  - name: Eingangsspannung steigt
    duration: 30 s
    signals:
      eingang:
        type: dc_supply
        hi: dut.VIN
        lo: dut.GND
        events:
          - {at: 0 s, voltage: 12 V, current_limit: 1 A, output: true}
          - {at: 10 s, voltage: 12 V}
          - {at: 20 s, voltage: 24 V, transition: linear}
          - {at: 25 s, output: false}
    expected:
      - {signal: eingang, from: 21 s, to: 24 s, voltage: {min: 23.8 V, max: 24.2 V}, current: {max: 600 mA}}
    model:
      platine: {type: load, hi: dut.VIN, lo: dut.GND, resistance: 48 Ohm}
    variants:
      Platine braucht zu viel: {must: fail, model: {platine: {type: load, hi: dut.VIN, lo: dut.GND, resistance: 30 Ohm}}}
```

- **Anschlüsse:** `hi` und `lo` sind der positive und der negative Anschluss, wie
  in STD (IEEE 1641). DenLab findet das Gerät über die `connections` des Aufbaus.
  Können mehrere das Signal liefern, wählt `instrument: NAME` eines aus,
  oder einen Ausgang wie `supply.ch1`.
- **Ereignisse:** Jedes nennt, was sich zu seiner Zeit ändert, alles andere
  bleibt. Mit `transition: linear` ändern sich Spannung und Strombegrenzung
  gleichmäßig ab dem letzten Ereignis, das sie nennt. Im Beispiel steigt die
  Spannung von 12 V bei 10 s auf 24 V bei 20 s.
- **Wartepunkte** (`wait_until`): Der Schritt wartet, bis ein Messwert in seinem
  Bereich liegt, zum Beispiel bis die Versorgungsspannung erreicht ist. Siehe
  [Auf einen Messwert warten](#auf-einen-messwert-warten).
- **Erwartungswerte:** Jede Messung zwischen `from` und `to` muss zwischen `min`
  und `max` liegen, und es muss mindestens eine geben. Die Spannung ist die am
  Gerät. Nach einer Änderung brauchen die Werte Zeit, bis sie stabil sind. Misst eine
  Source-Measure-Unit einen negativen Wert, gilt `max` für seinen Betrag.
- **Modell:** beschreibt, wie sich der Prüfling in einer Simulation verhält, bisher
  als Widerstand (`load`) oder als [Verstärker](#signalverläufe-und-aufnahmen)
  (`amplifier`). `model: {}` bedeutet, dass nichts angeschlossen ist.
  Ohne Modell ist eine Simulation ein Trockenlauf: DenLab misst, bewertet die
  Erwartungswerte aber nicht. Es leitet sie nie aus dem Modell ab.
- **Varianten** (`variants`) sind weitere Modelle, etwa von einem defekten
  Prüfling. Eine Simulation führt den Schritt mit jedem davon noch einmal aus,
  dauert also länger. `must` sagt, ob der Schritt mit diesem Modell bestehen
  (`pass`) oder fehlschlagen (`fail`) muss. Finden die Erwartungswerte den Fehler
  nicht, ist der ganze Test nicht bestanden. Ein Schritt mit Varianten braucht
  selbst ein Modell und Erwartungswerte. Löst ein Fehler einen Schutz aus, etwa
  ein Kurzschluss, bricht der Test ab, und der Fehler gilt nicht als gefunden.

  ![Ergebnis: Die Erwartungswerte finden eine offene Verbindung nicht](images/test-variants.png)

- **Schritte** beginnen mit abgeschalteten Ausgängen, und an ihrem Ende werden
  alle abgeschaltet.

`denlab test check` prüft auch die Grenzwerte des Aufbaus, auch während einer
Rampe.

`denlab test from-recording` macht aus einer [Aufzeichnung](#aufzeichnungen)
einen Test mit einem Schritt, der sich danach ändern lässt. Er enthält, was mit
jedem Gerät getan wurde, dessen Ausgang an war. Messwerte enthält er nicht, denn
nur Du kannst sagen, welche Werte erwartet werden. Was fehlt, steht als Kommentar
am Anfang der Datei, etwa ein abgelehnter Sollwert oder ein ausgelöster Schutz.
JSON kennt keine Kommentare, dort wird es nur angezeigt.

### Auf einen Messwert warten

Oft kommt es nur auf die Reihenfolge an: einschalten, warten, bis die Spannung
erreicht ist, dann weiter. Das macht ein Wartepunkt:

```yaml
    wait_until:
      - {at: 5 s, signal: eingang, voltage: {min: 11.5 V}, for: 200 ms, timeout: 10 s}
```

- `voltage` oder `current` nennt den Bereich, mit `min`, `max` oder beiden. Mit
  `for` müssen alle Messungen so lange darin liegen, und mindestens zwei. Ohne
  `for` genügt eine. Ist die Bedingung schon erfüllt, geht es nach der nächsten
  Messung weiter. Wie bei den Erwartungswerten gilt `max` für den Betrag.
- **Solange der Schritt wartet, steht seine Zeit still**, und die Ausgänge
  behalten ihre Werte. Ereignisse zur Zeit des Wartepunkts kommen vorher, alle
  späteren erst danach. Eine lineare Rampe darf nicht über einen Wartepunkt gehen.
- Erwartungswerte werden auch beim Warten geprüft, wenn der Wartepunkt zwischen
  ihrem `from` und `to` liegt. Beginnen oder enden sie genau am Wartepunkt, werden
  sie nur danach oder davor geprüft.
- `timeout` ist die längste Wartezeit. Ist die Bedingung bis dahin nicht erfüllt,
  ist der Schritt fehlgeschlagen, DenLab schaltet ab, und der Test bricht ab. Bei
  einer der `variants` gilt der Fehler damit als gefunden, und der Test läuft
  weiter.
- Ohne Modell gibt es in einer Simulation nichts, worauf man warten könnte.
  DenLab überspringt den Wartepunkt dann und sagt das.
- DenLab wertet dafür die Messungen aus, etwa 5 je Sekunde. Für einen genauen
  gemeinsamen Beginn zweier Signale ist das nicht gedacht.

### Signalverläufe und Aufnahmen

Ein Signal vom Typ `waveform` kommt aus einem Funktionsgenerator, und ein
Oszilloskop nimmt auf, was der Prüfling daraus macht:

```yaml
    signals:
      eingang:
        type: waveform
        hi: dut.IN
        lo: dut.GND
        events:
          - {at: 200 ms, shape: sine, frequency: 1 kHz, amplitude: 500 mV, output: true}
    captures:
      gain:
        at: 500 ms
        time_per_div: 500 us
        trigger: {channel: eingang, level: 0 V}
        channels:
          eingang: {hi: dut.IN, lo: dut.GND, volt_per_div: 500 mV}
          ausgang:
            hi: dut.OUT
            lo: dut.GND
            volt_per_div: 1 V
            expected: {peak_to_peak: {min: 3.8 V, max: 4.2 V}, frequency: {min: 990 Hz, max: 1010 Hz}}
    model:
      eingang: {type: load, hi: dut.IN, lo: dut.GND, resistance: 50 Ohm}
      ausgang: {type: amplifier, signal: eingang, hi: dut.OUT, lo: dut.GND, gain: 4}
```

- **Signalverlauf:** `shape` ist `sine`, `square`, `triangle` oder `ramp`, und
  `amplitude` der **Spitzenwert**. `offset` ist ohne Angabe 0 V. Die Ereignisse
  funktionieren wie bei einem Netzgerät, aber ohne Rampen. Ein Funktionsgenerator
  misst nichts, sein Signal hat also keine Erwartungswerte und keine Wartepunkte.
- **Aufnahme** (`captures`): beginnt zur Zeit `at`, nach den Ereignissen zu dieser
  Zeit. DenLab findet das Oszilloskop und seine Eingänge über die `connections`.
  Der Schritt läuft weiter, während das Oszilloskop auf seinen Trigger wartet,
  höchstens `timeout` lang, ohne Angabe 2 s. `edge: falling` löst bei fallender
  Flanke aus. Der Schritt muss für `timeout`, 10 Skalenteile und 0,5 s für die
  Antwort lang genug sein und darf in dieser Zeit nicht auf einen Messwert warten.
  Benutzt jemand anderes das Oszilloskop und kann die Aufnahme nicht innerhalb von
  0,2 s beginnen, fehlen ihre Werte.
- **Erwartungswerte** eines Kanals sind Bereiche für `minimum`, `maximum`,
  `peak_to_peak` (Spitze-Spitze), `mean` (Mittelwert), `rms` (Effektivwert) und
  `frequency`. Die Frequenz findet DenLab nur, wenn mindestens eine ganze Periode
  auf dem Bildschirm ist. Sonst ist die Frequenz wie jeder andere falsche Wert
  nicht bestanden, sie findet also auch einen toten Ausgang.
- Gab es keinen Trigger oder lag das Signal außerhalb des Bildschirms, fehlen die
  Werte, und der Schritt ist fehlgeschlagen. Bei einer der `variants` gilt der
  Fehler damit **nicht** als gefunden, denn es wurde nichts gemessen.
- **Modell:** Ein `amplifier` gibt die Spannung von `signal` mal `gain` aus. Ein
  Wert unter 1 ist ein Abschwächer, ein negativer kehrt das Signal um, und 0 ist
  ein toter Ausgang. Auch der Widerstand am Eingang zählt: Hat das Modell eine
  andere Last, als der Aufbau nennt, ist das Signal kleiner oder größer.
- In einer Simulation ist jedes Signal so, als läge es schon lange an. Wie ein
  Ausgang eingeschaltet wird, zeigt die Aufnahme nur mit einem
  [Trigger](#trigger-zwischen-geräten).
- Ohne Modell gibt es in einer Simulation nichts aufzunehmen. DenLab überspringt
  die Aufnahme dann und sagt das.

DenLab speichert die Kurven noch nicht. Mit echten Geräten sind Aufnahmen in einem
Test noch nicht erprobt. [`examples/amplifier-test.yaml`](../examples/amplifier-test.yaml)
ist der ganze Test, für den Aufbau `examples/generator.yaml`.

### Trigger zwischen Geräten

Mit `sync` startet ein Signal oder eine Aufnahme zusammen mit einem anderen Signal,
und zwar genau statt nur ungefähr gleichzeitig. Das leistet ein Trigger zwischen
den Geräten:

```yaml
    signals:
      freigabe:
        # ... schaltet seinen Ausgang bei 200 ms ein
      eingang:
        type: waveform
        hi: dut.IN
        lo: dut.GND
        sync: {signal: freigabe, delay: 500 us, max_time_error: 1 us}
        events:
          - {at: 0 s, shape: square, frequency: 100 Hz, amplitude: 1.5 V, offset: 1.5 V, output: true}
    captures:
      edge:
        sync: {signal: freigabe}
        time_per_div: 200 us
        channels:
          ausgang: {hi: dut.OUT, lo: dut.GND, volt_per_div: 2 V, expected: {maximum: {min: 4.9 V}}}
```

- **Das Ereignis** ist das erste Einschalten von `signal`. `delay` ist die Zeit von
  dort bis zum Start, ohne Angabe 0 s.
- **Signal:** Die Zeiten seiner Ereignisse zählen ab seinem Start, und das erste
  Ereignis muss seinen Ausgang bei `0 s` einschalten. Verschiebst Du das andere
  Signal, verschiebt es sich mit.
- **Aufnahme:** hat weder `at` noch `trigger`. Ihr Start liegt in der **Mitte** des
  Bildschirms, sie zeigt also auch, was davor war. Ein Signal, das mit demselben
  Trigger beginnt, hat bis zu seinem Start 0 V. Sonst darf sich kein Signal der
  Aufnahme ändern, solange sie dauert, und jenes nicht zwischen seinem Start und dem
  Ende der Aufnahme.
- Der Schritt darf zwischen dem Ereignis und dem, was es startet, nicht auf einen
  Messwert warten.
- **Weg:** Der Test nennt keine Trigger-Leitung. DenLab sucht eine und sagt im
  Ergebnis und in der Weboberfläche, welche es ist und wie groß ihr Zeitfehler ist.
  Bisher kennt es nur Trigger im Inneren eines Geräts mit mehreren Funktionen. Gibt
  es keinen, oder ist sein Fehler unbekannt oder größer als `max_time_error`, sagt
  DenLab das. Eine **Simulation** läuft trotzdem.

Bisher geht das nur in einer Simulation. Mit echten Geräten startet DenLab einen
solchen Test nicht. Trigger-Kabel, Software-Trigger, Pegel als Ereignis und `gate`
fehlen noch. [`examples/trigger-test.yaml`](../examples/trigger-test.yaml) ist ein
ganzer Test, für den Aufbau `examples/trigger.yaml`.

### Einen Test ausführen

`denlab test run` startet einen Test im Dienst und wartet auf sein Ende. Strg+C
beendet ihn. Das Ergebnis nennt zu jedem Wartepunkt, wie lange der Test gewartet
hat, zu jedem Erwartungswert, was gemessen wurde, und
ob das ein Trockenlauf, eine Simulation oder ein echtes Gerät war. Der Exit-Code
ist 0, wenn nichts falsch war, 7, wenn ein Messwert nicht wie erwartet war, und 5,
wenn der Test abgebrochen wurde. Die Ausgänge des Tests müssen am Anfang aus sein.

Dieselbe Datei läuft in einer Simulation und an echten Geräten, je nach den
Treibern im Aufbau. Ist einer davon nicht `simulated`, startet der Test nur mit
`--real`. Prüfe dann, dass der Prüfling so angeschlossen ist, wie es im Aufbau
steht. Das Modell ignoriert DenLab dort, und die Varianten laufen nicht.

- Während einer Rampe stellt DenLab etwa 10-mal je Sekunde neue Werte ein.
- Solange ein Test läuft, kann nur er seine Geräte einstellen, einschalten und
  freigeben. Abschalten kann sie jeder, und das bricht den Test ab.
- Der Test wird auch abgebrochen, wenn ein Befehl fehlschlägt, ein Schutz auslöst
  oder die Verbindung zu einem Gerät des Aufbaus verloren geht. DenLab schaltet
  dann alle Ausgänge der Geräte im Test ab.
- Kam eine Änderung mehr als 0,1 s zu spät, etwa weil der Rechner ausgelastet war,
  steht das im Ergebnis.

Eine laufende [Aufzeichnung](#aufzeichnungen) enthält auch den Test.

`--junit DATEI` und `--html DATEI` schreiben das Ergebnis zusätzlich als Bericht,
mit den Grenzwerten, dem niedrigsten und dem höchsten Messwert und bestanden oder
nicht bestanden:

```sh
denlab test run tests/board.yaml --junit result.xml --html result.html
```

Build-Server lesen JUnit-XML. Ein abgebrochener Test ist dort ein Fehler (error),
ein Wert aus einem Trockenlauf übersprungen (skipped). Die HTML-Datei ist für
Menschen und braucht nichts weiter, sie lässt sich also archivieren. Eine Datei mit
diesem Namen wird ersetzt, und gelöscht, wenn der Test nicht startet. Die Weboberfläche bietet beide Berichte unter dem
Ergebnis des letzten Tests an.

![HTML-Bericht eines Tests mit zu hohem Strom](images/test-report.png)

## Was der Dienst von selbst tut

- **Verbinden** ändert nichts am Gerät. Ist ein Ausgang schon eingeschaltet und
  über einem Limit, gibt es eine Warnung.
- **Einschalten:** Der Dienst prüft zuerst die Sollwerte am Gerät gegen die
  Limits. Der Treiber setzt dann OVP, OCP und OPP auf die Limits, liest die
  Sollwerte zurück und schaltet ein.
- **Verbindung verloren oder Treiber ausgefallen:** Der Zustand ist unbekannt,
  der Dienst versucht dieses Gerät abzuschalten und schaltet alle anderen
  ab. Danach versucht er alle 2 Sekunden, sich neu zu verbinden.
- **Dienst ausgefallen:** Jeder Treiber schaltet seine Ausgänge nach 1
  Sekunde ab.
- **Beenden**, auch mit Strg+C, schaltet zuerst alle Ausgänge ab.

## REST-Schnittstelle

Kommandozeile und Weboberfläche benutzen diese Schnittstelle. Sie nimmt nur
Verbindungen von diesem Rechner an und keine von anderen Webseiten. Werte sind
in Volt, Ampere und Watt.

| Adresse | Wirkung |
| --- | --- |
| `GET /api/v1/service` | Version und Aufbau |
| `GET /api/v1/status` | alle Geräte |
| `GET /api/v1/setup` | Prüfplatz, Prüfadapter, Prüfling und Verbindungen |
| `GET /api/v1/instruments/NAME` | ein Gerät oder ein Ausgang wie `supply.ch1`; eine Liste bei einem Gerät oder einer Funktion mit mehreren Ausgängen, auch bei `/read`, `/off` und `/release` |
| `POST /api/v1/instruments/NAME/read` | sofort messen |
| `POST /api/v1/instruments/NAME/set` | `{"volt": 5, "ampere": 0.1}`, einer oder beide Werte |
| `POST /api/v1/instruments/NAME/generate` | `{"shape": "sine", "hertz": 1000, "peak_volt": 2, "offset_volt": 0.5, "periods": 5}`, die letzten beiden sind optional. Für einen eigenen Verlauf `"shape": "samples"` und `"samples": [0, 1, 0, -1]`. Mit dem zuletzt gesehenen Signal in `based_on` wird nichts eingestellt, wenn es sich seitdem geändert hat |
| `POST /api/v1/instruments/NAME/on`, `/off`, `/release` | wie die Befehle |
| `POST /api/v1/instruments/NAME/capture` | `{"channels": [{"number": 1, "volt_per_div": 1}], "second_per_div": 0.0005, "trigger": {"channel": 1, "volt": 1.5}}`, `trigger` auch mit `falling` und `timeout_second` |
| `GET /api/v1/recordings` | alle Aufzeichnungen und die laufende |
| `POST /api/v1/recordings/start`, `/stop` | wie die Befehle |
| `GET /api/v1/recordings/ID/csv`, `/json` | eine Aufzeichnung als Datei |
| `GET /api/v1/recordings/ID/test` | ein Test aus der Aufzeichnung, und was er nicht enthält |
| `GET /api/v1/test` | der laufende Test oder der letzte, `null`, wenn es keinen gab |
| `POST /api/v1/test/start` | Inhalt einer Test-Datei als JSON, `?real=true` erlaubt echte Geräte. Antwortet, wenn der Test gestartet ist |
| `POST /api/v1/test/stop` | wie der Befehl, mit `?id=…` nur dieser Test |
| `GET /api/v1/test/{id}/html`, `…/junit` | Bericht des letzten Tests, `id` wie in seinem Ergebnis |
| `POST /api/v1/test/check` | Inhalt einer Test-Datei als JSON, nennt in `problem`, warum er nicht laufen kann, und in `unchecked` die Geräte, deren Treiber die Werte nicht geprüft haben, und in `synced` die Wege der Trigger; die Treiber werden nur gefragt, wenn sonst nichts falsch ist |
| `GET /api/v1/tests` | Namen der Tests im Ordner `tests` neben der Setup-Datei |
| `GET /api/v1/tests/NAME`, `PUT` | liest oder schreibt einen Test: `{"version": …, "test": …}`. Die Version aus der letzten Antwort, `null` für eine neue Datei |
| `POST /api/v1/all-off`, `POST /api/v1/stop` | wie die Befehle |
| `GET /api/v1/live` | WebSocket: sendet alle Geräte, die laufende Aufzeichnung und den Test nach einer Änderung, höchstens alle 0,1 s und mindestens alle 0,5 s |
