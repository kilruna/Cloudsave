# Cloudsave QA vom 14. Dezember 2026

## Nachtest der Korrekturen

**Alle drei Befunde des Erstlaufs sind im lokalen Arbeitsstand behoben.**
Der Nachtest bezieht sich auf die Änderungen auf Basis von `e84fbce`.
Die folgenden Ergebnisse ergänzen den ursprünglichen Bericht.

Im Nachtest bestanden **111 Prüfungen** aus vier Suiten. Das Ergebnisarchiv
`cloudsave-qa-nachtest-2026-12-14.zip` enthält die Einzelergebnisse.

| Suite | Bestanden | Beleg |
|---|---:|---|
| Rust mit Nextest | 51 | `logs/tests` |
| Native GTK-Oberfläche | 39 | `native-final/results.json` |
| Tray, Fenster und Hintergrundbetrieb | 16 | `lifecycle-final/results.json` |
| CLI, WebDAV, Pause, Restore und Integrität | 5 | `regression/results.json` |

Build, Format, Clippy, Markdown-Lint und Abhängigkeitsprüfung bestanden.
Der Test mit echtem Schlüsselbund blieb wie im Erstlauf ausgenommen.

| Befund | Nachweis der Korrektur |
|---|---|
| Gleich große Änderungen | Nach „Jetzt synchronisieren“ lieferten die reparierten Kopien und beide unabhängigen Wiederherstellungen denselben SHA-256-Wert wie das Original `correct`. Bei einem Abbruch während der WebDAV-Prüfung blieb die Zielkopie unverändert. Der erneute Lauf reparierte sie. |
| Abhängigkeiten | `serde_json` 1.0.157, `serde`, `serde_core` und `serde_derive` 1.0.230 sowie `pin-project-lite` 0.2.19. `cargo deny check` bestand. Die erneut erzeugte Flatpak-Quellliste war bytegleich mit der aktualisierten Projektdatei. |
| Singular und Plural | Die GTK-Tests prüfen „1 Datei wiederhergestellt“ und „4 Dateien wiederhergestellt“ im echten Dialog. |

Die manuelle Inhaltsprüfung verwendet BLAKE3 und liest die zu prüfenden
WebDAV-Kopien vollständig. Im automatischen WebDAV-Test wurden keine
unveränderten Nutzdateien heruntergeladen. Bei HTTP 403 blieb die Kopie
unangetastet und die Spiegelung löschte keine weiteren Dateien der Quelle.
Ein abgebrochener Download wurde mit einer neuen Prüfsumme erneut gestartet.

Bei fehlendem Sitzungs-D-Bus überspringt die Anwendung die Desktop-Benachrichtigung.
Im Test mit privatem D-Bus funktionierten Benachrichtigungen weiterhin.
Die Warnungen zur Textbreite ließen sich in den beiden angepassten
Entfernungsdialogen nicht mehr reproduzieren.

Die Abdeckung bleibt auf die unten beschriebene native Testumgebung beschränkt.
Zur Prüfung einer bestehenden Kopie benötigt Cloudsave die aktive Quelle und
den gespeicherten Vergleichswert. Ein neues Profil kann ohne diese Referenz
keine früheren Beschädigungen allein aus dem Backup erkennen.

## Erstlauf vor den Korrekturen

**Ursprüngliche Empfehlung war, das Release zurückzustellen.** Alle neun funktionalen Pflichtfälle
aus dem [QA-Plan](qa-plan.md) bestanden. Bei der zusätzlichen Integritätsprobe
meldete Cloudsave jedoch zwei gezielt veränderte Sicherungen als geprüft.
Beide lieferten beim Restore die falschen Bytes. Außerdem scheiterte die
vorgesehene Abhängigkeitsprüfung in zwei Läufen.

## 1. Hohe Priorität – Gleich große Änderungen am Ziel bleiben unbemerkt

**Auswirkung.** Eine Sicherung kann seit dem Upload beschädigt worden sein.
Die grüne Meldung „Sicherung geprüft“ lässt dann mehr Sicherheit erwarten,
als die Prüfung liefert. Im Test wurde die Beschädigung gezielt am Ziel
erzeugt. Die ursprüngliche Übertragung war korrekt.

**Reproduktion mit dem Test `same_size`**

1. Die sieben Bytes `correct` lokal und per WebDAV sichern. Per SHA-256
   bestätigen, dass beide Kopien anfangs mit dem Original übereinstimmen.
2. In beiden Sicherungskopien nur das erste Byte ändern, sodass sie
   `Correct` enthalten. Die Quelle unverändert lassen.
3. Im Dashboard „Jetzt synchronisieren“ wählen. Cloudsave zeigt
   „Alles synchronisiert“ und zweimal „Sicherung geprüft“ an.
4. Beide Ziele getrennt in je einem neuen Profil wiederherstellen.
   Beide Ausgaben enthalten `Correct`. Auch der zweite Durchlauf mit
   frischen Profilen und Zielen reproduzierte das Ergebnis.

| Datei | Bytes | SHA-256 |
|---|---:|---|
| Original | 7 | `15a596e3c98c407e043751ff3b21ff0358a1bdfdf3fe948b1523893a8e5de2e8` |
| Beide veränderten Zielkopien und beide Wiederherstellungen | 7 | `aca01a1a3a27d35c264a8104b0f2817aa31a8a29f8eec1e6cceddc6ac208c723` |

![Beide Ziele melden nach der Änderung „Sicherung geprüft“](images/qa-2026-12-14-zielpruefung.png)

Die [Sync-Engine](../crates/cloudsave-core/src/engine.rs) prüft in Phase 3
bei unveränderter Quelle, ob der Zielpfad vorhanden ist und die bekannte
Länge passt. Die [Statusanzeige](../crates/cloudsave-app/src/dashboard.rs)
meldet danach einen erfolgreichen manuellen Abgleich. Der Test zeigt eine
Grenze der Prüfung. Er belegt keinen von Cloudsave verursachten Datenverlust.

**Empfehlung.** Die Statusmeldung sollte den Prüfumfang klar benennen.
Für eine Inhaltsprüfung sollten die tatsächlich gesicherten Bytes mit einem
vertrauenswürdigen Vergleichswert geprüft werden. Einen vollständigen
WebDAV-Download bei jedem automatischen Lauf würde ich vermeiden.
Abnahmekriterium für eine Inhaltsprüfung ist, dass sie die Abweichung
meldet oder die Kopien nachweisbar repariert. Eine reine Textänderung
verbessert die Anzeige, lässt den Prüfsummenbefund aber bestehen.

## 2. Release-Blocker im bestehenden Abhängigkeitscheck

`cargo deny check` endete zweimal mit Exitcode 1. Lizenzen, Paketquellen
und Verbotsregeln bestanden. Die sieben Fehler betreffen die folgenden Pakete.

- Für `serde_json 1.0.154` enthält die Lockdatei drei Treffer. RustSec nennt
  korrigierte Versionen ab 1.0.157 für
  [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html)
  und [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html)
  sowie ab 1.0.156 für
  [RUSTSEC-2026-0659](https://rustsec.org/advisories/RUSTSEC-2026-0659.html).
  `cargo tree --locked -i serde_json` zeigt im nativen Linux-Build keinen
  Abhängigkeitspfad. Mit `--target all` erscheint das Paket über `reqwest`.
  Die Prüfung belegt keine Ausnutzbarkeit in der getesteten Linux-Anwendung.
- Zurückgezogen wurden `pin-project-lite 0.2.17`, `serde 1.0.229`,
  `serde_core 1.0.229` und `serde_derive 1.0.229`. Die Projektregel
  in [deny.toml](../deny.toml) wertet dies als Fehler.

**Empfehlung.** Abhängigkeiten gezielt aktualisieren, die Flatpak-Quellliste
neu erzeugen und die Prüfungen mit der aktualisierten Lockdatei wiederholen.

## 3. Ergebnisse der Pflichtfälle

| Fall | Soll und Versuch | Beobachtung | Status |
|---|---|---|---|
| QA-01 | Nur gültige Eingaben zulassen und ausgewählte Ziele nutzen | Leere Auswahl und fehlerhafte URLs blockiert, Abbruch erhält Auswahl. Erstsicherung und zweites Ziel funktionieren. | Bestanden |
| QA-02 | CLI soll Teilausfälle melden und aufholen | Fehlende Konfiguration und blockiertes Ziel ergaben Exitcode 1. Erst zwei Uploads, unverändert null, beim Ausfall einer und nach Rückkehr genau einer. | Bestanden |
| QA-03 | Löschungen und Umbenennungen je Modus behandeln | Backup behielt nach Umbenennung beide Namen, Spiegelung nur den neuen. Fehlende, abgewählte und unvollständig gescannte Quellen blieben geschützt. | Bestanden |
| QA-04 | Ausschlüsse, Pausieren und Entfernen trennen | Regeln blieben nach Neustart erhalten. Abbruch schützte Kopien. Bestätigtes Entfernen betraf zugeordnete Daten. Entfernen eines Endpunkts ließ seine Dateien stehen. | Bestanden |
| QA-05 | WebDAV automatisch sparsam und manuell auf fehlende oder verkürzte Kopien prüfen | Automatisch keine Verzeichnisabfrage, nur eine geänderte Nutzdatei übertragen. Manuell zwei Ordner geprüft und beide Defekte repariert. GTK zeigte die Prüfphase, der Core meldete 0/2, 1/2 und 2/2. Siehe Zusatzbefund in Abschnitt 1. | Bestanden |
| QA-06 | Fehler und Abbrüche sicher behandeln | HTTP 401, temporäre Fehler, fehlgeschlagene PUT/MOVE, Schreibfehler und verkürzter Download wie erwartet behandelt. Bei Schlüsselbundausfall keine Klartextablage. | Bestanden |
| QA-07 | Beim Restore lokale Dateien und ausstehende Aufträge schützen | Konflikte blieben erhalten. Ungültige Pfade wurden abgewiesen. Neustart, pausierter separater Restore und Wiederaufnahme im Backup-Modus funktionierten. | Bestanden |
| QA-08 | Hintergrundbetrieb und Transfersteuerung prüfen | Verborgene App synchronisierte weiter. Fünf Fensterzyklen, Tray-Neustart, Verlauf und Abbruch bestanden. Pause hielt nach 4 von 12 Dateien, Fortsetzen übertrug alle 12. | Bestanden |
| QA-09 | Nur aus der Sicherung in ein neues Profil wiederherstellen | Pro Ziel vier Dateien mit identischen Pfaden, Größen und SHA-256-Werten sowie ein leerer Quellordner. Keine fehlenden oder zusätzlichen Dateien. | Bestanden |

Für QA-09 wurde das ursprüngliche Testprofil einschließlich Quellen und
SQLite-Datenbank vor dem Restore gelöscht. Die Sollwerte stammten aus
den Quelldateien. Beide Ziele enthielten die aktuelle Unicode-Datei und
die letzte Sicherung der lokal gelöschten Datei. Die ausgeschlossene
`.tmp`-Datei fehlte wie erwartet. Dieser Versuch nutzte eigene, intakte
Sicherungen unabhängig von der Fehlerprobe in Abschnitt 1.

## 4. Testumfang und Nachweise

Getestet wurde Commit `e84fbced295aebe48244602ef7d0760c0b4863b6` mit
unverändertem Produktcode. Der native Build lief unter Debian 13, Rust
1.100.1, GTK 4.18.6, libadwaita 1.7.6 und Python 3.13.5. Die Testprozesse
liefen in isolierten Namespaces mit Xvfb und ausschließlich Loopback.
Die Tray-Suite nutzte einen privaten D-Bus.

| Prüfung | Ergebnis | Beleg im Ergebnisarchiv |
|---|---|---|
| Build, Format, Clippy mit Warnungen als Fehler | Bestanden | `logs/build`, `logs/status`, `logs/clippy` |
| Rust mit Nextest | 49 bestanden, 1 bewusst ausgelassen | `logs/tests` |
| Native GTK-Suite | 39 von 39 bestanden, zweimal | `native/results.json`, `logs/dashboard` |
| Fenster, Tray und Hintergrundbetrieb | 16 von 16 bestanden | `lifecycle/results.json` |
| Neue Zusatzsuite | 4 bestanden, 1 Integritätsbefund, Exitcode 1 | `final/results.json`, `repeat/results.json` |
| Vergleich der Wiederherstellungen | Beide ohne Abweichung im regulären Versuch | `final/expected.json`, `final/local-diff.json`, `final/webdav-diff.json` |
| Abhängigkeiten | Zweimal fehlgeschlagen | `logs/deny`, `logs/deny-repeat`, `logs/tree-linux`, `logs/tree-all` |

Die [Anleitung zur Zusatzsuite](../tests/ui/README.md#sicherungen-und-wiederherstellung)
beschreibt die Wiederholung. Der erste GTK-Lauf meldete anfangs fehlende
SVG-Unterstützung. Nach Aufbau des MIME-Caches in der Testumgebung bestand
der vollständige zweite Lauf. In den isolierten Sitzungen gab es Meldungen
zu fehlenden Desktop-Diensten und bei Entfernungsdialogen GTK-Warnungen
zur Textbreite. Die geprüften Aktionen funktionierten.

**Kleiner Textfehler.** Bei genau einer wiederhergestellten Datei zeigt
der [Wiederherstellungsdialog](../crates/cloudsave-app/src/recovery.rs)
„1 Dateien wiederhergestellt“. Erwartet wird „1 Datei wiederhergestellt“.
Beleg im Archiv ist `final/changed-local-complete.png`.

**Offen bleiben** das installierte Flatpak mit echten Portalrechten,
Wayland, ein reales Desktop-Panel, produktiver Autostart, der ausdrücklich
ignorierte Test mit entsperrtem Secret Service und ein externer HTTPS-WebDAV-Server.
Der lokale HTTP-Testserver belegt das Verhalten der getesteten WebDAV-Operationen.
Er liefert keine Aussage zu TLS oder der Kompatibilität einzelner Anbieter.
