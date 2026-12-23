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
beteiligt: Dessen Reaktionszeit kommt hinzu.

| Plattform | Transport | Messwert, Median / 99 % | Rohdaten in MB/s | Abschalten, Maximum aus 200 | Abschalten hinter 500 MiB Rohdaten | Treiber hängt: aus nach | Dienst ist weg: aus nach |
| --- | --- | --- | --- | --- | --- | --- | --- |
| linux x86_64 | tcp | 103 µs / 148 µs | 4819 | 68,4 ms | 105 ms | 286 ms | 224 ms |
| linux x86_64 | ipc | 88 µs / 137 µs | 6721 | 15,6 ms | 71 ms | 286 ms | 222 ms |
| linux aarch64 | tcp | 137 µs / 197 µs | 5846 | 0,6 ms | 82 ms | 282 ms | 223 ms |
| linux aarch64 | ipc | 100 µs / 148 µs | 6028 | 0,6 ms | 89 ms | 283 ms | 225 ms |
| macos aarch64 | tcp | 268 µs / 1154 µs | 2587 | 3,5 ms | 126 ms | 356 ms | 238 ms |
| macos aarch64 | ipc | 169 µs / 1203 µs | 247 | 19,9 ms | **2063 ms** | 346 ms | 228 ms |
| windows x86_64 | tcp | 226 µs / 301 µs | 2659 | 1,1 ms | 188 ms | 308 ms | 208 ms |

Überall blieb der andere Treiber vom Absturz eines Treibers unberührt, der
abgestürzte Treiber ließ sich neu starten, und ein Treiber mit einer anderen
Protokollversion wurde abgelehnt. „Treiber hängt“ enthält 250 ms Warten auf eine
Antwort.

## Folgerungen

- **ZeroMQ und Protobuf sind schnell genug.** Bei 5 Messungen pro Sekunde
  bleiben je Messung 200 ms; das Protokoll braucht im Median deutlich unter 1 ms.
- **TCP auf localhost ist der Transport, der überall geht.** Das pyzmq-Paket für
  Windows enthält kein ipc, Python-Treiber konnten sich dort also nicht
  verbinden. Unter Linux bringt ipc wenig. TCP steht allen Benutzern des
  Rechners offen, der Dienst muss seine Treiber also erkennen können.
- **Rohdaten dürfen Befehle nicht aufhalten.** Unter macOS mit ipc dauerte das
  Abschalten hinter Rohdaten 2063 ms, mehr als die 500 ms aus SAF-012. Der
  Versuch meldet diese Zeit nur, er schlägt deshalb nicht fehl. Rohdaten sollten
  eine eigene Verbindung bekommen, oder der Treiber darf nur eine begrenzte Menge
  vorausschicken. Das ist noch nicht erprobt.
- **SAF-009 und SAF-010 funktionieren mit der Nachbildung.** Ein hängender
  Treiber wird beendet und sein Ausgang innerhalb von 356 ms abgeschaltet. Von
  den 500 ms bleiben damit rund 140 ms für ein echtes Gerät.
- **Ein Treiber muss das Lebenszeichen unabhängig von seinem Gerät überwachen.**
  Wartet er im selben Thread auf ein langsames Gerät, merkt er zu spät, dass der
  Dienst weg ist.
- **Die Rust-Bibliothek `zeromq` hat ausgereicht.** Ihr fehlt die
  Verschlüsselung (CURVE), was wichtig wird, sobald Treiber über das Netzwerk
  kommen.
