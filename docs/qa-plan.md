# QA-Plan für Cloudsave

**Freigegeben und am 14. Dezember 2026 ausgeführt.** Der
[QA-Bericht](qa-bericht-2026-12-14.md) dokumentiert die Ergebnisse und Grenzen.

Die zentrale Frage ist, ob sich die erwarteten Dateien nach einem Ausfall
vollständig wiederherstellen lassen und vorhandene Daten geschützt bleiben.
Der erste Durchlauf prüft den lokalen Quellstand unter Linux. Grundlage des
Plans ist `e84fbce`. Der Bericht nennt den tatsächlich getesteten Commit und
ggf. lokale Änderungen.

## Ablauf

1. **Umgebung vorbereiten.** Für jeden Lauf ein neues Arbeitsverzeichnis mit
   eigenem HOME, XDG-Verzeichnissen, SQLite-Zustand und Testzielen anlegen.
   GTK unter Xvfb starten, den Tray über einen privaten Sitzungs-D-Bus prüfen.
   Für WebDAV nur den lokalen Testserver mit Testpasswort zulassen. Die
   Testprozesse vom externen Netz trennen. Falls die Isolation fehlt, den
   betroffenen Teil auslassen und als blockiert dokumentieren.
2. **Bestehende Tests ausführen.** Den [Rust-Workflow](../.github/workflows/rust.yml)
   für Formatierung, Clippy, Workspace-Tests und `cargo deny` sowie die
   [beiden nativen GTK-Suiten](../tests/ui/README.md) als Vorlage nutzen.
   Mit `--locked` bauen und die frisch gebauten Programme verwenden.
   Fehlt Nextest, die Rust-Tests mit `cargo test --workspace --locked` ausführen.
   Ignorierte Tests und fehlende Werkzeuge einzeln ausweisen.
3. **Lücken gezielt schließen.** Die unten als „neu“ markierten Fälle als
   wiederholbare Tests oder Skripte ergänzen. Bestehende Tests weiterverwenden.
   Für die CLI immer eine explizite Testkonfiguration und ein eigenes
   Zustandsverzeichnis verwenden.
4. **Befunde bestätigen.** Fehler mit frischen Testdaten wiederholen und beide
   Ergebnisse festhalten. Unabhängige Fälle weiterprüfen. Bei gefährdeten
   Daten den betroffenen Lauf sofort stoppen und die Belege sichern.

## Pflichtfälle

| ID | Versuch | Messbares Soll | Grundlage |
|---|---|---|---|
| QA-01 | Frisch starten, Quellen auswählen, ungültige WebDAV-Adresse und abgebrochene Ordnerwahl probieren, zwei lokale Ziele einrichten. | Keine Vorauswahl, ungültige Eingaben blockieren den nächsten Schritt, Abbruch erhält die Auswahl. Der erste Sync erreicht beide Ziele. | GTK |
| QA-02 | CLI mit fehlender Konfiguration, danach mit gültigem Profil starten. Zweimal sichern, eine Datei ändern, ein Ziel blockieren und wieder freigeben. | Fehler liefern einen Exitcode ungleich null. Beim zweiten unveränderten Lauf gibt es keine neuen Nutzdatei-Uploads. Das intakte Ziel bleibt aktuell. Nach erneutem Sync stimmen beide Ziele. | Neu, CLI |
| QA-03 | Dateien anlegen, ändern, umbenennen und löschen. Backup und Spiegelung auf getrennten Zielen vergleichen. Quelle pausieren, unzugänglich machen oder nur teilweise lesen, dann neu starten. | Neue Profile behalten gelöschte Dateien im Backup. Nur die Spiegelung entfernt regulär gelöschte Kopien nach vollständigem Scan der zugehörigen aktiven Quelle. Bei fehlender oder pausierter Quelle bleiben Kopien erhalten. | Core, GTK |
| QA-04 | Ausschlüsse setzen, Quelle abwählen, Entfernung abbrechen oder bestätigen, Endpunkt entfernen. Auch fremde Dateien im Ziel ablegen. | Neue ausgeschlossene Dateien fehlen, bestehende ausgeschlossene Kopien bleiben beim Sync erhalten. Nur die bestätigte Ordnerentfernung entfernt zugehörige Kopien. Originale und fremde Dateien bleiben intakt. Das Entfernen eines Endpunkts lässt dessen Daten stehen. | Core, GTK |
| QA-05 | WebDAV-Erstsicherung, automatischer Lauf ohne Änderung, eine Änderung, danach eine Zielkopie entfernen und eine weitere kürzen. „Jetzt synchronisieren“ auslösen. | Automatisch keine Verzeichnisabfragen für unveränderte bekannte Dateien, nur die geänderte Nutzdatei hochladen. Manuell beide Defekte reparieren. Fortschritt für zwei geprüfte Zielordner von 0/2 bis 2/2 im Core und sichtbare Prüfphase im Dashboard. | Core, neu für GTK mit lokalem Testserver |
| QA-06 | Schreibfehler, HTTP 401, temporären Serverfehler, fehlgeschlagenes PUT/MOVE und abgebrochenen Download provozieren. Schlüsselbund nicht verfügbar machen. | Fehler dem richtigen Ziel zuordnen. Temporäre Fehler begrenzt wiederholen. Vorherige Sicherung bewahren, keine unvollständige Datei als fertiges Ergebnis ablegen, kein Klartextpasswort in der Konfiguration. | Core, GTK |
| QA-07 | Einzeldatei und ganze Ordner wiederherstellen. Bestehende lokale Datei, ungültigen Zielpfad und Neustart während ausstehender Wiederherstellung einbeziehen. | Lokale Änderungen bleiben erhalten. Keine Schreibzugriffe außerhalb des gewählten Ziels. Sync bleibt bei ausstehendem Restore, Konflikten oder separatem Ausgabeordner pausiert. Erfolgreicher konfliktfreier Restore an den Ursprungsort aktiviert den Backup-Modus. | Core, GTK |
| QA-08 | Live-Sync an und aus, Schließen in den Hintergrund, erneutes Öffnen, Tray-Neustart, Transfer pausieren, fortsetzen und abbrechen. | Bei deaktivierter Automatik kein selbstständiger Transfer. Im Hintergrund mit aktiver Automatik kommen Änderungen an. Nur ein Fenster, korrekter Auftragsstatus. Pause greift zwischen Dateien, Fortsetzen schließt den Auftrag ab, Abbruch meldet keinen Erfolg. | Lifecycle, neu für Pause und Fortsetzen |
| QA-09 | Den unten beschriebenen Wiederherstellungstest aus einem frischen Profil durchführen. | Alle erwarteten Nutzdateien aus beiden Zielen lassen sich unabhängig und bytegenau wiederherstellen. | Neu, durchgängiger Test |

## Entscheidender Nachweis für QA-09

1. Zwei Quellen mit verschachtelten Ordnern, gleichnamigen Dateien in
   verschiedenen Pfaden, Umlauten, Leerzeichen, einer leeren Datei und
   Binärdaten anlegen. Einen leeren Ordner als eigene dritte Quelle auswählen.
   Eine weitere Datei vor der ersten Sicherung ausschließen.
2. Die erwarteten relativen Pfade, Größen und SHA-256-Prüfsummen direkt aus den
   Quelldaten erfassen. Das Verzeichnis der Sollwerte außerhalb der Testprofile
   und Sicherungsziele aufbewahren.
3. Lokal und auf dem WebDAV-Testserver sichern. Eine Datei ändern und eine
   andere im Backup-Modus löschen. Die Sollwerte für die Änderung aktualisieren
   und die letzte gesicherte Version der gelöschten Datei im Soll behalten.
4. Erneut sichern. Die ursprünglichen Quellen und die bisherige Zustandsdatenbank
   für die Wiederherstellung unzugänglich machen. Jedes Ziel einzeln mit
   frischem Profil in einen eigenen leeren Ausgabeordner wiederherstellen.
5. Fehlende, zusätzliche und inhaltlich abweichende Dateien getrennt ausweisen.
   Den leeren Quellordner, Ausschlüsse und die letzte Kopie der gelöschten
   Datei explizit prüfen.
   Die Prüfsummen ermittelt die QA unabhängig von Cloudsaves Zielprüfung.

**Regressionstest zu QA-05.** Je ein Byte in einer lokalen und einer
WebDAV-Testkopie ändern, ohne die Dateigröße zu verändern. Manuell
synchronisieren und aus beiden Zielen getrennt wiederherstellen.
Beide reparierten Kopien und beide Ausgaben müssen im unabhängigen
SHA-256-Vergleich mit dem Original übereinstimmen.

## Bewertung und Bericht

- **Bestanden** setzt voraus, dass alle Pflichtfälle und Basisprüfungen erfolgreich
  durchlaufen wurden. Fehlende Voraussetzungen ergeben **blockiert**. Ein
  beobachteter Produktfehler ergibt **fehlgeschlagen**. Sporadische Fehler
  bleiben auch nach einem erfolgreichen zweiten Versuch sichtbar.
- **Kritisch** sind Datenverlust, ungewolltes Überschreiben oder Löschen und
  eine fälschlich als erfolgreich gemeldete unvollständige Sicherung. Diese
  Befunde haben im Bericht Vorrang.
- Der Bericht enthält pro Fall Soll, Ist, Status, Reproduktionsschritte und
  passende Belege wie Prüfsummendifferenzen, bereinigte Logs, JSON oder
  Screenshots. Dazu kommen eine Gesamtbewertung und offene Prüflücken.

## Grenzen des ersten Durchlaufs

Die QA nutzt ausschließlich synthetische Daten. Sie verändert weder das
installierte Cloudsave noch persönliche Profile, Schlüsselbund oder Autostart.
Produktkorrekturen und Veröffentlichungen gehören nicht zum Durchlauf.

Ein installiertes Flatpak mit echten Portalrechten, Wayland-Fensterverhalten,
das Desktop-Panel, ein echter Schlüsselbund und ein externer HTTPS-WebDAV-Dienst
benötigen gesonderte Integrationstests. Der Bericht weist diese als ungeprüft aus.
