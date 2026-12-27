# Mitmachen bei DenLab

> 🇬🇧 English version: [CONTRIBUTING.md](CONTRIBUTING.md)

Danke für dein Interesse! Fehlerberichte, Wünsche und Pull Requests sind
willkommen.

## Bevor du anfängst

- Lies die [Anforderungen](https://the78mole.github.io/DenLab/requirements/). Sie
  beschreiben, was DenLab können soll. Das Feld `STAGE` zeigt, was zum ersten
  Umfang gehört (`Base`) und was bewusst später kommt (`Later`). Vielleicht
  ist deine Idee dort schon geplant.
- Eröffne für alles, was über eine Kleinigkeit hinausgeht, zuerst ein
  [Issue](https://github.com/the78mole/DenLab/issues) oder eine
  [Diskussion](https://github.com/the78mole/DenLab/discussions). So
  einigen wir uns auf den Weg, bevor du Zeit investierst.
- Halte jeden Pull Request bei einem Ergebnis, das sich in einem Stück prüfen
  lässt. Trenne Kern, Weboberfläche, Anforderungen und Infrastruktur in
  eine kurze Folge von Pull Requests, wenn sie nicht zusammengehören.
- Die Hauptsprache des Projekts ist Englisch: Anforderungen, Dokumentation,
  Kommentare im Code, Fehlermeldungen, Commit-Nachrichten und Bezeichner. Die
  Dokumente gibt es zusätzlich auf Deutsch (`*_de.md`), die Anforderungen
  tragen ihre deutsche Fassung in einem Kommentar `[DE]`. Wer ein Dokument
  ändert, zieht die deutsche Fassung nach oder nennt im Pull Request, dass sie
  fehlt. Issues und Pull Requests auf Deutsch sind in Ordnung.

## Branches und Pull Requests

- Zweige von aktuellem `main` ab, nicht von einem Release-Tag.
- Baut ein Pull Request auf einem anderen auf, nenne die Reihenfolge und öffne
  den zweiten erst, wenn der erste gemergt ist. Mehrere Pull Requests, die
  dieselben ungemergten Commits enthalten, lassen sich nicht einzeln prüfen.
- Pull Requests werden per Squash gemergt. Der Titel des Pull Requests wird
  damit zur Commit-Nachricht auf `main`, und aus ihr berechnet der Workflow
  die nächste Version (siehe
  [Versionen und Releases](README_de.md#versionen-und-releases)). Der Titel folgt
  deshalb den Conventional Commits, zum Beispiel
  `feat: show connected instruments` oder
  `fix(core): report a lost connection`. `feat:` erhöht die
  mittlere Stelle, `!:` die erste, alles andere die letzte.
- Jeder Merge auf `main` geht ohne weiteren Schritt in ein Release. Folgen mehrere Merges dicht
  aufeinander, können sie in einem gemeinsamen Release landen. `main` muss
  deshalb immer benutzbar sein.
- Lass bei einem Pull Request aus einem Fork **Allow edits by maintainers**
  eingeschaltet.

## Entwicklungsumgebung

Du brauchst Rust (stable), Node.js 26 und Python 3.

```sh
cargo test --workspace
(cd web && npm ci && npm test && npm run build)
pip install -r requirements-dev.txt -e drivers/python
cargo build --workspace
pytest tests drivers/python/tests drivers/templates/python
```

`npm run dev` in `web` baut die Weboberfläche nach jeder Änderung neu. Ein
Debug-Build von `denlab serve` liefert sie aus `web/dist` unter
<http://localhost:7370> aus; lade die Seite neu, um die Änderung zu sehen. Ein
Release-Build enthält die Dateien, führe davor also `npm run build` aus.

Für die Arbeit an den Anforderungen:

```sh
pip install -r req/requirements.txt
strictdoc export . --output-dir output
```

Das [README](README_de.md) beschreibt den Aufbau des Repositorys.

## Aufbau, an den sich Änderungen halten

- **Der Kern ist ein eigenes Programm.** Er läuft nahe am Prüfling (DUT) und
  an den Geräten.
- **Rust, wo die Performance entscheidend ist, Python, wo viele Beiträge von
  Nutzern erwartet werden.** Der Kern ist in Rust geschrieben. Welche Teile in
  Python entstehen, wird in den Anforderungen noch geklärt.
- **Die Oberfläche läuft im Browser.** Sie ist in TypeScript mit
  React geschrieben. Der grafische Editor wird
  [React Flow](https://reactflow.dev/) (`@xyflow/react`) nutzen.
- **Logik ohne Oberfläche bleibt ohne Oberfläche.** Alles, was sich ohne
  Browserfenster testen lässt, steht außerhalb der Ansichten.

## Anforderungen

Die Anforderungen stehen als StrictDoc-Dokumente in [`req/sdoc`](req/sdoc),
[`req/README_de.md`](req/README_de.md) beschreibt Aufbau, Export und das Ändern im
Browser.

- Nenne im Pull Request die UIDs der Anforderungen, die er umsetzt oder
  berührt (zum Beispiel `ARCH-005`, `DEL-010`).
- **Pflege den `STATUS` der betroffenen Anforderungen im selben Pull
  Request.** Die
  [Statistik](https://the78mole.github.io/DenLab/requirements/choice_statistics.html)
  zeigt sonst einen Stand, der nicht zum Code passt.
  - `Implemented`: Der Code auf `main` erfüllt nach dem Merge die ganze Aussage.
    Ist nur ein Teil erfüllt, bleibt die Anforderung `Agreed`, und der
    Pull Request nennt, was fehlt.
  - `Verified`: Ein automatischer Test im Repository weist die Aussage
    nach. Nenne den Test im Pull Request.
  - Erfüllt eine Änderung eine Anforderung nicht mehr, geht der Status
    zurück auf `Agreed`.
- **Verknüpfe Code und Tests mit den Anforderungen**, und zwar mit einem
  `@relation`-Marker von StrictDoc im Kommentar. Eine UID nur im Fließtext
  eines Kommentars reicht nicht: Erst der Marker lässt die Stelle im Export
  bei der Anforderung erscheinen (Zeile `RELATIONS (File)`) und umgekehrt.
  - TypeScript: nur die ganze Datei, im Kopfkommentar.
  - Funktion, Methode, Test, in Rust auch Struktur, Feld und Variante: im
    Doc-Kommentar (`///`) oder Docstring
    `@relation(ARCH-001, ARCH-002, scope=function)`.
  - Python-Klasse: im Docstring `@relation(DEL-012, scope=class)`.
  - Ganze Datei: im Kopfkommentar (`//!`) oder im Docstring des Moduls
    `@relation(ARCH-001, scope=file)`.
  - Einzelne Konstante oder einzelnes Attribut in Python: als letzte
    Kommentarzeile davor `# @relation(DEL-011, scope=line)`. Die Zeile
    beginnt mit `# `, nicht mit `#:`, sonst erkennt StrictDoc den Marker
    nicht.
  - `scope=line` gilt nur für die eine Zeile nach dem Marker. Gehören mehrere
    Zeilen dazu (mehrzeiliger Wert, mehrere Konstanten oder Methoden), dann
    klammere sie mit `# @relation(DEL-013, scope=range_start)` davor und
    `# @relation(DEL-013, scope=range_end)` danach.
  - Mehrere UIDs stehen durch Komma und Leerzeichen getrennt in einem Marker.
    Bereiche wie "DEL-010 bis DEL-013" schreibst du aus.
  - Ein Test verweist auf die Anforderung, die er nachweist.
- Verhalten, das keine Anforderung deckt, braucht zuerst eine Anforderung.
  Neue Anforderungen beginnen mit dem Status `Proposed`. Bist du unsicher, in
  welches Dokument sie gehört, nimm `03_proposals.sdoc`. Schreibe sie auf
  Englisch und gib die deutsche Fassung in einem Kommentar mit, der mit
  `[DE]` beginnt.
- Ändere die Aussage einer abgestimmten Anforderung nicht nebenbei. Schlage
  die neue Formulierung im Pull Request vor und begründe sie.
- Führe nach Änderungen an den Anforderungen oder an den Markern
  `strictdoc format .` und `strictdoc export . --output-dir output` aus. Der
  Export bricht bei unbekannten UIDs ab, auch bei solchen in einem
  `@relation`-Marker.

## Checkliste für den Pull Request

Das sind die Befehle, die auch der Workflow ausführt. Laufen sie lokal durch,
sollte der Workflow grün sein:

- `cargo test --workspace --locked` läuft durch
- in `web`: `npm ci`, `npm test` und `npm run build` laufen durch
- `pytest tests drivers/python/tests drivers/templates/python` läuft durch
- bei Änderungen an den Anforderungen oder an `@relation`-Markern:
  `strictdoc export . --output-dir output`

Der Workflow prüft sie noch nicht, erwartet werden sie trotzdem:

- `cargo fmt --all -- --check` ist sauber
- `cargo clippy --workspace --locked --all-targets -- -D warnings` ist sauber

Bei geänderten Abhängigkeiten: `python tools/check_licenses.py` läuft durch.
Dafür müssen die Pakete aus `requirements-dev.txt`, `req/requirements.txt` und
`drivers/python` installiert sein.

Außerdem:

- Neues Verhalten und neue Fehlerfälle haben Tests.
- README.md und README_de.md sind angepasst, wenn sich das Verhalten für Nutzer ändert.
- Der Diff enthält nur die Arbeit dieses Pull Requests: keine Build-Ausgaben
  (`target/`, `web/dist/`, `output/`), keine persönlichen Einstellungen, kein
  Aufräumen nebenbei.
- Die Versionsnummer änderst du nicht von Hand. Sie entsteht beim Bauen.

Erster Pull Request aus einem Fork? Der Workflow wartet dann unter Umständen
auf eine Freigabe. Das ist eine Einstellung von GitHub für neue Mitwirkende
und kein Fehler von dir.

## Lizenz der Beiträge

DenLab steht unter der [MIT-Lizenz](LICENSE), und Beiträge stehen
ebenfalls unter ihr ("inbound = outbound"). Es gibt keine
Beitragsvereinbarung (CLA). Das Urheberrecht an deinem Beitrag bleibt bei dir.

Mit einem Beitrag bestätigst du, dass du ihn unter der MIT-Lizenz einreichen
darfst. Übernimm keinen Code aus einer Quelle, deren Lizenz nicht zur
MIT-Lizenz passt (zum Beispiel GPL). Das Verhalten eines anderen Werkzeugs
nachzubauen ist in Ordnung, den Code zu übersetzen oder abzuschreiben nicht.

Dasselbe gilt für Abhängigkeiten. `tools/check_licenses.py` enthält die
erlaubten Lizenzen, bei jeder anderen schlägt der Workflow fehl. Bestandteile
von DenLab brauchen eine Lizenz ohne Bedingungen für den Code von DenLab, etwa
MIT, Apache-2.0 oder BSD. Werkzeuge, die DenLab nur bauen oder testen, dürfen
auch unter der MPL-2.0 stehen. Um eine weitere Lizenz zu erlauben, trage sie
dort ein und nenne im Pull Request den Grund.

## Sicherheitslücken

Melde Sicherheitslücken nicht als öffentliches Issue, sondern wie in
[SECURITY_de.md](SECURITY_de.md) beschrieben.
