# Versuch: Treiberprotokoll

> 🇬🇧 English version: [README.md](README.md)

Ein Dienst in Rust spricht über ZeroMQ mit nachgebildeten Treibern in Python,
die Nachrichten sind in Protobuf definiert. Der Versuch prüft die Vorschläge
ARCH-008, ARCH-009, SAF-009, SAF-010 und SAF-012. Er ist kein Teil von DenLab:
Der Kern hängt nicht davon ab.

## Ausführen

```sh
python -m venv .venv && . .venv/bin/activate
pip install -r driver/requirements.txt
mkdir -p driver/generated
python -m grpc_tools.protoc -Iproto --python_out=driver/generated proto/denlab/driver/v1/driver.proto
PYTHON=python cargo run --release --locked -- tcp   # oder: ipc
```

## Ergebnisse

GitHub-Runner, 23. Dezember 2026, je ein Lauf. Ein echtes Gerät ist nicht
beteiligt: Dessen Reaktionszeit kommt hinzu. Der Versuch schlägt fehl, wenn eine
Messung länger als 200 ms dauert (OPS-007) oder eine Grenze aus SAF-012
überschritten wird.

| Plattform | Transport | Messwert, Median / 99 % | Rohdaten in MB/s | Aus hinter 500 MiB Rohdaten | Alles aus: funktionierender Treiber | Alles aus: hängende Treiber | Dienst ist weg: aus nach |
| --- | --- | --- | --- | --- | --- | --- | --- |
| linux x86_64 | tcp | 72 µs / 133 µs | 7362 | 69 ms | 2 ms | 233 ms | 221 ms |
| linux x86_64 | ipc | 65 µs / 124 µs | 5624 | 92 ms | 2 ms | 236 ms | 222 ms |
| linux aarch64 | tcp | 124 µs / 186 µs | 6316 | 81 ms | 2 ms | 231 ms | 223 ms |
| linux aarch64 | ipc | 96 µs / 139 µs | 5651 | 85 ms | 3 ms | 229 ms | 226 ms |
| macos aarch64 | tcp | 192 µs / 509 µs | 5387 | 107 ms | 2 ms | 266 ms | 240 ms |
| macos aarch64 | ipc | 152 µs / 1012 µs | 354 | 246 ms (*) | 2 ms | 252 ms | 240 ms |
| windows x86_64 | tcp | 229 µs / 310 µs | 2575 | 265 ms (*) | 15 ms | 269 ms | 240 ms |

(*) Der Treiber hat nicht innerhalb von 200 ms bestätigt. Der Dienst hat ihn
deshalb beendet und seine Abschaltfunktion gestartet.

„Alles aus“ läuft mit drei Treibern. Einer funktioniert, einer hängt, und einer
hängt mit voller Warteschlange. Die Zeit der hängenden enthält 200 ms Warten auf
eine Antwort. Auf allen Plattformen blieb der andere Treiber vom Absturz eines
Treibers unberührt, der abgestürzte ließ sich neu starten, und ein Treiber mit
einer anderen Protokollversion wurde abgelehnt.

## Folgerungen

- **ZeroMQ und Protobuf sind schnell genug.** Bei 5 Messungen pro Sekunde
  bleiben je Messung 200 ms; das Protokoll braucht im Median deutlich unter 1 ms.
- **TCP auf localhost ist der Transport, der überall geht.** Das pyzmq-Paket für
  Windows enthält kein ipc, Python-Treiber können sich dort also nicht verbinden.
  Unter Linux bringt ipc wenig.
- **Der Dienst muss seine Treiber erkennen.** Jeder Benutzer des Rechners kann
  eine TCP-Verbindung zu ihm öffnen. Der Versuch prüft nicht, wer sich verbindet.
  Das ist zu lösen, bevor echte Geräte angeschlossen werden.
- **Rohdaten können Befehle aufhalten.** Unter macOS mit ipc brauchte ein Treiber
  bis zu 2063 ms, um hinter Rohdaten abzuschalten. Die Abschaltfunktion hält die
  Grenze ein, kostet aber den Treiber und den Rest seiner Daten. Rohdaten sollten
  eine eigene Verbindung bekommen, oder der Treiber darf nur eine begrenzte Menge
  vorausschicken. Das ist noch nicht erprobt.
- **SAF-009 und SAF-010 funktionieren mit der Nachbildung.** Höchstens 269 der
  500 ms wurden gebraucht, für ein echtes Gerät bleiben also rund 230 ms.
- **Ein Treiber muss das Lebenszeichen unabhängig von seinem Gerät überwachen.**
  Wartet er im selben Thread auf ein langsames Gerät, merkt er zu spät, dass der
  Dienst weg ist.
- **Die Rust-Bibliothek `zeromq` hat ausgereicht, braucht aber Vorsicht.** Während
  ihr `send` auf eine volle Warteschlange wartet, hält es eine Sperre, die auch
  andere Treiber brauchen können. In 4 von 60 lokalen Läufen wurde deshalb ein
  funktionierender Treiber zu spät abgeschaltet. Der Dienst darf nicht in `send`
  warten; damit trat es in 400 lokalen Läufen nicht mehr auf. Die Bibliothek hält
  je Treiber bis zu 100.000 Nachrichten vor, und ihr fehlt die Verschlüsselung
  (CURVE), was wichtig wird, sobald Treiber über das Netzwerk kommen.
