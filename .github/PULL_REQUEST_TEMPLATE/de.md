<!-- Deutsche Fassung der Vorlage. Aufruf: an die Adresse des neuen Pull Requests ?template=de.md anhängen. English: ../pull_request_template.md -->

## Zusammenfassung

<!--
Welches Problem löst dieser Pull Request für den Nutzer? Ein Ergebnis, das
sich in einem Stück prüfen lässt. "Teil von #N" für einen Teilschritt,
"Closes #N" nur, wenn das Issue damit ganz erledigt ist.

Der Titel wird beim Squash-Merge zur Commit-Nachricht und bestimmt die
Version: "feat: ...", "fix: ...", "docs: ..." (siehe CONTRIBUTING_de.md).
-->

Issue: #

## Vorgehen

<!-- Ursache, gewählte Lösung, wichtige Alternativen. -->

## Anforderungen

<!--
UIDs der umgesetzten oder berührten Anforderungen, z. B. ARCH-005, DEL-010.
"Keine" ist in Ordnung. Zu jeder UID der neue STATUS: Implemented (ganze Aussage
erfüllt), Verified (mit Name des Tests) oder weiter Agreed (mit dem,
was fehlt). Neue Anforderungen beginnen mit Proposed.
-->

## Screenshot

<!-- Bei Änderungen an der Weboberfläche. Sonst den Abschnitt löschen. -->

## Geprüft

<!-- Befehle und Ergebnisse. Nenne, womit du nicht prüfen konntest. -->

- [ ] `cargo test --workspace --locked`
- [ ] in `web`: `npm test` und `npm run build`
- [ ] `pytest tests drivers/python/tests drivers/templates/python`
- [ ] `cargo fmt --all -- --check` und `cargo clippy --workspace --locked --all-targets -- -D warnings`
- [ ] `strictdoc export . --output-dir output` (bei Änderungen an den Anforderungen oder an `@relation`-Markern)
- [ ] Mit echter Hardware geprüft. Geräte und Betriebssystem:

## Checkliste

- [ ] Der Diff enthält nur die Arbeit dieses Pull Requests, keine Build-Ausgaben und kein Aufräumen nebenbei.
- [ ] Der `STATUS` der betroffenen Anforderungen in `req/sdoc` ist nachgezogen.
- [ ] Neuer Code und neue Tests verweisen mit `@relation(UID, scope=...)` auf ihre Anforderungen (siehe CONTRIBUTING_de.md).
- [ ] Neues Verhalten und neue Fehlerfälle haben Tests.
- [ ] Das README ist angepasst, wenn sich das Verhalten für Nutzer ändert, in beiden Sprachen.
- [ ] Kein Code aus Quellen, deren Lizenz nicht zur MIT-Lizenz passt.
