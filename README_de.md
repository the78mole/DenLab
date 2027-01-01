# DenLab

> 🇬🇧 English version: [README.md](README.md)

[![Build](https://github.com/the78mole/DenLab/actions/workflows/build.yml/badge.svg?branch=main)](https://github.com/the78mole/DenLab/actions/workflows/build.yml)
[![Release](https://img.shields.io/github/v/release/the78mole/DenLab?label=release)](https://github.com/the78mole/DenLab/releases/latest)
[![GitHub Pages](https://img.shields.io/github/deployments/the78mole/DenLab/github-pages?label=pages)](https://the78mole.github.io/DenLab/)
[![License: MIT](https://img.shields.io/github/license/the78mole/DenLab)](LICENSE)
[![Renovate](https://img.shields.io/badge/renovate-enabled-brightgreen.svg)](https://renovatebot.com)

Modulare Laborwerkbank, um Testaufbauten grafisch zu modellieren, Geräte von
Hand über Kommandozeile oder Weboberfläche zu steuern und Tests zu
automatisieren. Der Kern läuft auf Hardware nahe am Prüfling (DUT) und an den
Geräten, die Oberfläche läuft im Browser.

**Stand:** In Entwicklung. Der Dienst, die Kommandozeile und eine einfache
Weboberfläche bedienen ein simuliertes Netzgerät, siehe
[Kommandozeile und Dienst](docs/cli_de.md). Es gibt
[Treiber](drivers/python/README_de.md) für das FNIRSI DPS-150 und, noch nicht
mit einem echten Gerät getestet, für das EA-PS 2084-10B, dazu einen für das
Oszilloskop [Hantek 6254BC](drivers/hantek-6254bc/README_de.md). Was DenLab können soll,
beschreiben die
[Anforderungen](https://the78mole.github.io/DenLab/requirements/).

## Aufbau

| Pfad | Inhalt |
| --- | --- |
| [`core`](core) | Programm `denlab` in Rust: Dienst, Kommandozeile und simuliertes Netzgerät |
| [`proto`](proto) | Nachrichten zwischen Dienst und Treibern, siehe [Treiberprotokoll](docs/driver-protocol_de.md) |
| [`drivers/python`](drivers/python) | Treiber in Python |
| [`drivers/hantek-6254bc`](drivers/hantek-6254bc/README_de.md) | Treiber für das Oszilloskop Hantek 6254BC in Rust |
| [`drivers/templates`](drivers/templates/README_de.md) | Vorlagen für eigene Treiber in Python oder Rust |
| [`schema`](schema) | JSON-Schemas der Aufbau-Datei und der Test-Datei |
| [`examples`](examples) | Beispiel für einen Aufbau |
| [`web`](web) | Weboberfläche in TypeScript mit React, gebaut mit Vite |
| [`tools/build_site.py`](tools/build_site.py) | Baut die Übersichtsseite für GitHub Pages |
| [`tools/check_licenses.py`](tools/check_licenses.py) | Prüft die Lizenzen aller Abhängigkeiten |
| [`tools/third_party_licenses.py`](tools/third_party_licenses.py) | Sammelt die Lizenztexte für das Release |
| [`req`](req) | Anforderungen als StrictDoc-Dokumente |
| [`tests`](tests) | Python-Tests für die Werkzeuge |

## Lokal bauen

Du brauchst Rust (stable), Node.js 26 und Python 3.

```sh
# Kern
cargo test --workspace
cargo run -- --setup examples/simulated.yaml status
cargo run -- stop

# Weboberfläche
cd web
npm ci
npm test
npm run build
cd ..
cargo run -- --setup examples/simulated.yaml serve  # http://localhost:7370

# Werkzeuge und Treiber in Python
pip install -r requirements-dev.txt -e drivers/python
cargo build --workspace
pytest tests drivers/python/tests drivers/templates/python
```

## Versionen und Releases

Jeder Push auf `main` ergibt eine neue Version. Der Workflow
[`Build`](.github/workflows/build.yml) berechnet sie mit
[`paulhatch/semantic-version`](https://github.com/PaulHatch/semantic-version)
aus den Commit-Nachrichten seit dem letzten Tag:

| Commit-Nachricht | Wirkung | Beispiel |
| --- | --- | --- |
| enthält `!:` oder `BREAKING CHANGE:` | erste Stelle | aus 1.4.2 wird 2.0.0 |
| enthält `feat:` oder `feat(bereich):` | mittlere Stelle | aus 1.4.2 wird 1.5.0 |
| alles andere | letzte Stelle | aus 1.4.2 wird 1.4.3 |

Der Workflow setzt den Tag `v<version>`, erstellt ein Release und
veröffentlicht GitHub Pages neu:

- **Release:** `denlab-<version>-<plattform>` für Linux (x86_64,
  aarch64), Windows (x86_64) und macOS (Intel und Apple Silicon) sowie
  `DenLab-Requirements-v<version>.html` (Anforderungen in einer Datei). Jedes
  Archiv enthält auch die Lizenztexte der Bestandteile.
- **GitHub Pages:** die [Übersichtsseite](https://the78mole.github.io/DenLab/)
  mit Anforderungen, Testbericht und Coverage.

Bei einem Pull Request baut der Workflow alles, veröffentlicht aber nichts.
Die Übersichtsseite hängt als Artefakt `site` am Lauf.

### Übersichtsseite

Die Startseite auf GitHub Pages zeigt Kennzahlen auf Kacheln: Stand der
Umsetzung der Anforderungen, Verknüpfung mit dem Code, Tests und
Testabdeckung für Rust, die Weboberfläche und Python. Jede Kachel führt zu den
Details. Die Kennzahlen gibt es auch in `/metrics.json`.

## Anforderungen

Die Anforderungen stehen als StrictDoc-Dokumente in [`req/sdoc`](req/sdoc).
[`req/README_de.md`](req/README_de.md) beschreibt den Export und das Ändern im
Browser. Der aktuelle Stand von `main` steht unter
<https://the78mole.github.io/DenLab/requirements/>.

## Mitmachen

Fehlerberichte, Wünsche und Pull Requests sind willkommen.
[CONTRIBUTING_de.md](CONTRIBUTING_de.md) beschreibt den Ablauf, die
Entwicklungsumgebung und die Checkliste für Pull Requests. Melde
Sicherheitslücken bitte wie in [SECURITY_de.md](SECURITY_de.md) beschrieben.

## Lizenz

DenLab steht unter der [MIT-Lizenz](LICENSE).
