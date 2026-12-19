# Heffy

[English](../../README.md) · [Русский](README.ru.md) · [Español](README.es.md) · [Português (Brasil)](README.pt-BR.md) · **Deutsch** · [Français](README.fr.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [العربية](README.ar.md)

> Dies ist eine Übersetzung der englischen README mit dem Stand von Commit 4f0ff43. Wenn sich die beiden unterscheiden, gilt die englische Fassung.

Heffy ist ein Sprach- und Bildschirmassistent für Windows. Du hältst Ctrl+Space gedrückt (auf deutschen Tastaturen Strg+Leertaste), sagst, was erledigt werden soll, und Heffy macht es auf deinem Bildschirm: Es findet den Button, klickt ihn an, tippt den Text und scrollt die Seite. Bevor es etwas tut, das sich nicht rückgängig machen lässt, etwa eine Nachricht senden, eine Datei löschen oder bezahlen, hält es an und fragt dich zuerst.

Heffy ist kostenlos und Open Source unter der MIT-Lizenz. Mehr darüber erfährst du auf [heffy.dev](https://heffy.dev).

![Heffy — talk to your PC, and it clicks for you](../../docs/assets/heffy-product.png)

## Für wen es gedacht ist

Heffy ist für Leute, die den ganzen Tag in Windows-Apps verbringen und lieber sagen „öffne meine letzte Rechnung und schick sie an Anna“, als sich dafür durch fünf Fenster zu klicken. Es hilft auch, wenn du gerade die Hände nicht frei hast, wenn dir die Maus schwerfällt oder wenn du einfach nicht weißt, wo eine Einstellung steckt, und dir jemand die Stelle zeigen soll. Im Modus Guide handelt es überhaupt nicht selbst: Es zeigt auf die richtige Stelle auf dem Bildschirm und erklärt sie, und klicken tust du selbst.

## Installation

Du brauchst Windows 10 oder 11 auf einem 64-Bit-PC. Lade `Heffy-windows-x64.msi` von der [Releases-Seite](https://github.com/arcticloud/heffy/releases) herunter und starte die Datei. Im Installer steckt alles, auch das Python, mit dem Heffys Gehirn (Brain) läuft, du musst also nichts weiter installieren.

Der Installer ist noch nicht signiert, deshalb warnt dich Windows SmartScreen, bevor er startet. Bevor du **More info** (Weitere Informationen) und dann **Run anyway** (Trotzdem ausführen) wählst, prüf, ob die Datei wirklich die ist, die unser Release gebaut hat. Lade dazu `SHA256SUMS` aus demselben Release in denselben Ordner herunter und führe dann in diesem Ordner in PowerShell Folgendes aus:

```powershell
$f = "Heffy-windows-x64.msi"   # the file you downloaded
$line = @(Select-String -LiteralPath .\SHA256SUMS -SimpleMatch "  $f")
$hash = if (Test-Path -LiteralPath $f) { (Get-FileHash -LiteralPath $f -Algorithm SHA256).Hash }
if ($hash -and $line.Count -eq 1 -and $line[0].Line.Split(" ")[0] -eq $hash) { "OK: matches SHA256SUMS" } else { "STOP: does not match, do not run it" }
```

Beide Dateien kommen von derselben Seite. Damit erkennst du also einen kaputten oder ausgetauschten Download, aber keine Releases-Seite, die jemand anderes kontrolliert. Wenn du die GitHub CLI hast, prüft `gh attestation verify Heffy-windows-x64.msi --repo arcticloud/heffy --signer-workflow arcticloud/heffy/.github/workflows/release.yml` zusätzlich, dass die Datei von GitHubs eigenem Build dieses Repositorys stammt. Starte den Installer erst, wenn die Prüfung OK meldet.

Heffy wird für alle Benutzer in `Program Files\Heffy` installiert und legt **Heffy** im Startmenü an. Wenn du es zum ersten Mal öffnest, bittet es dich, ein Modell auszuwählen, dessen Schlüssel einzufügen und nachzulesen, was es an wen senden wird. Erst wenn du zustimmst, fängt es an, deinen Bildschirm anzusehen.

Bei einem Upgrade oder einer Deinstallation versucht der Installer, das installierte Heffy in der Windows-Sitzung zu schließen, in der er selbst läuft. Wenn Heffy danach noch läuft, bittet Windows dich womöglich, es zu schließen.

Heffy sucht auf GitHub nach einer neuen Version, wenn du in Settings > About (Info) auf Check now klickst oder im Tray-Menü auf Check for updates, und einmal am Tag, wenn du das eingeschaltet lässt. Es lädt nur eine Version herunter, die mit Heffys eigenem Update-Schlüssel signiert ist, und installiert sie, wenn du Heffy beendest oder auf Restart drückst – von selbst startet es nie neu. Du kannst eine neue Version auch von der Releases-Seite über die alte installieren; Einstellungen und Schlüssel bleiben erhalten.

## Was es kann

- **Sprich mit ihm.** Halte Ctrl+Space gedrückt, sag, was zu tun ist, und lass los. Wenn deine chinesische, japanische oder koreanische Eingabemethode Ctrl+Space schon belegt, nimmt Heffy beim ersten Start stattdessen Ctrl+Shift+Space. Beide Tastenkürzel kannst du in Settings ändern. Alt+Shift+Space öffnet das Panel, in dem du deine Anfrage auch eintippen kannst.
- **Ruf es beim Namen.** Sag „Heffy, öffne den Browser“. Bei einer Neuinstallation ist das Kästchen für das Aktivierungswort im Sprachschritt der Ersteinrichtung schon angehakt. Du kannst den Haken dort entfernen oder die Funktion später unter Settings > Voice ausschalten. Nichts hört zu, bevor du diesen Schritt abgeschlossen hast, und nichts hört zu, solange kein Gehirn verbunden ist. Während Heffy zuhört, zeigt das Symbol im Infobereich der Taskleiste einen roten Punkt, und ein kleiner Detektor auf deinem PC wartet auf den Namen. Bevor du ihn sagst, verlässt also nichts den Computer. „Heffy, stop“ hält es immer an.
- **Sieh, was es gerade tut.** Ein kleiner Begleiter auf dem Bildschirm (ein Papierflieger, ein Papierpfeil oder gar keiner, ganz wie du willst) zeigt, ob Heffy zuhört, nachdenkt oder arbeitet, und deutet auf die Stelle, die es gleich anklicken wird. Wenn ein Schritt dein OK braucht, fragt es genau dort, und als Antwort zählt nur dein eigener Mausklick.
- **Bestimme, wie viel es darf.** Bei einer Neuinstallation fragt die Einrichtung einmal: **Do it for me** (Background, die empfohlene Standardeinstellung) oder **Only show me** (Dry-run). Background arbeitet in einer App, die du auswählst, während du den Rest des PCs ganz normal weiterbenutzt. Dry-run zeigt, wo es klicken würde, und fasst nichts an. Drive bewegt deine echte Maus und tippt, und diesen Modus musst du vorher in Settings einschalten. Guide erklärt und zeigt, handelt aber nie selbst.
- **Nimm das Modell, das du magst.** Im ersten Schritt der Einrichtung verbindest du ein Gehirn, und Heffy prüft, ob es antwortet, bevor es weitergeht. Das kann der ChatGPT-Tarif sein, den du sowieso schon bezahlst, angemeldet über die Codex-App. Es kann auch OpenRouter, OpenAI, Anthropic, Google Gemini, DeepSeek, Groq oder dein eigener OpenAI-kompatibler Server mit deinem eigenen Schlüssel sein, oder ein Modell, das über Ollama oder LM Studio auf deinem PC läuft und gar keinen Schlüssel braucht.
- **Bestimme, wohin deine Stimme geht.** Unter Settings > Voice kannst du einmalig ein Sprachmodell herunterladen (Parakeet, GigaAM für Russisch, Canary oder Whisper). Ab dann wird deine Stimme direkt auf diesem Computer zu Text, ohne Internet. Du kannst auch Groq, AssemblyAI, Deepgram, Gemini oder OpenAI mit deinem Schlüssel nutzen oder deinen eigenen Sprachserver. Wenn dein Gehirn DeepSeek ist und du keinen anderen Schlüssel für die Spracherkennung hast, macht DeepSeek mit dem Schlüssel des Gehirns aus deiner Stimme Text.
- **Hör dir die Antwort an.** Antworten erscheinen auf dem Bildschirm. Wenn du gesprochene Antworten einschaltest, liest Heffy sie zusätzlich mit einer Windows-Stimme vor. Mit dem Sprech-Tastenkürzel oder mit Esc brichst du das Vorlesen ab.
- **Schau zurück.** History zeigt, worum du gebeten hast und was Heffy getan hat. Dort steht, wie viele Zeichen es getippt hat, aber nie der Text selbst.

## Wie es dich schützt

- **Es fragt vor allem, was sich nicht rückgängig machen lässt.** Eine Nachricht oder E-Mail senden, löschen, kaufen oder bezahlen, ein Passwort eingeben und einen Befehl im Terminal ausführen: All das wartet auf dein Ja. Manche Schritte fragen immer, auch wenn du die Bestätigungen ausschaltest: die Tastenkürzel, die eine App, ein Fenster oder einen Tab schließen (Alt+F4, Ctrl+W, Ctrl+F4, Ctrl+Q), alles, was in ein Terminal, das Run-Fenster (Ausführen) oder den Task-Manager getippt wird, und das Öffnen eines Programms oder einer Skriptdatei.
- **Du kannst es jederzeit anhalten.** Drück zweimal Esc, und alles stoppt. In Drive und Dry-run hält es auch an, sobald du die Maus oder die Tastatur berührst.
- **Passwörter bleiben draußen.** Heffy liest nie, was in einem Passwortfeld steht. Bevor ein Screenshot rausgeht, prüft es den Bildschirm mit Windows UI Automation und malt Passwortfelder schwarz an. Wenn es nicht erkennen kann, wo so ein Feld ist, schickt es diesen Screenshot gar nicht erst. Das Fenster im Vordergrund prüft es jede Sekunde neu, die anderen Fenster alle 5 Sekunden. Ein Feld, das zwischen zwei Prüfungen auftaucht, kann deshalb bis zur nächsten Prüfung sichtbar sein, und Felder, die eine App nicht an UI Automation meldet, werden nicht abgedeckt. Wenn die Verbindung abbricht, während du sprichst, bittet Heffy dich, deine Anfrage noch einmal zu sagen.
- **Es hält sich von sich selbst fern.** Heffy klickt und tippt nie in seine eigenen Fenster, und seine eigenen Fenster landen nicht auf den Screenshots, außer du erlaubst es in Settings. Solange eine Aufgabe läuft, kann niemand die Einstellungen ändern, die Heffy weniger vorsichtig machen, auch der Agent selbst nicht. Halte also zuerst die Aufgabe an und ändere die Einstellungen danach.
- **Deine Schlüssel bleiben in Windows.** Die Schlüssel der Anbieter liegen im Windows Credential Manager (Anmeldeinformationsverwaltung) und gehen nur an das Gehirn, das Heffy startet. Sie werden nie in Dateien oder Logs geschrieben. Denk aber daran, dass der Credential Manager sie vor anderen Windows-Benutzern schützt, nicht vor anderen Programmen, die du unter deinem eigenen Konto ausführst.
- **Keine Telemetrie.** Heffy schickt uns nichts. Dein Bildschirm, deine Stimme und der Text der App, die du gerade benutzt, gehen nur an die Modellanbieter, die du ausgewählt hast. Und wenn das Modell und das Sprachmodell auf deinem eigenen PC laufen, verlässt überhaupt nichts den Computer.

Hier siehst du, was wohin geht:

| Was | Wann | An wen |
|---|---|---|
| Ein Screenshot deines Bildschirms (oder einer einzelnen App in Background) | Jedes Mal, wenn das Modell den nächsten Schritt plant | Das Modell, das du ausgewählt hast |
| Deine Stimme | Solange du das Sprech-Tastenkürzel hältst oder nachdem du den Namen gesagt hast | Dein Anbieter für Spracherkennung (standardmäßig OpenAI) oder niemand, wenn du ein Sprachmodell auf diesem PC nutzt |
| Die Namen von Buttons und Feldern in der App, in der es arbeitet | Jedes Mal, wenn das Modell den nächsten Schritt plant | Das Modell, das du ausgewählt hast |

Wenn du ein Sicherheitsproblem findest, melde es bitte vertraulich, so wie es in [SECURITY.md](../../SECURITY.md) beschrieben ist.

## Wo Heffy seine Daten ablegt

Die Einstellungen liegen in `%APPDATA%\Heffy`. Der Verlauf (History), die Notizen des Assistenten zu deinen Apps (sie werden 30 Tage aufbewahrt) und die Logs liegen in `%LOCALAPPDATA%\Heffy`. Das Gehirn speichert seine Daten und die heruntergeladenen Sprachmodelle in `%USERPROFILE%\.heffy`. Die Schlüssel stehen im Credential Manager unter `dev.heffy.app`.

Bei der Deinstallation werden das Programm, der Eintrag im Startmenü und die Option **Open Heffy when I sign in** entfernt. Deine Einstellungen, dein Verlauf und deine Schlüssel bleiben erhalten, falls du Heffy später wieder installierst. Wenn du auch sie loswerden willst, lösch die oben genannten Ordner und die Einträge, die mit `dev.heffy.app/` beginnen, unter Control Panel > Credential Manager > Windows Credentials (auf Deutsch: Systemsteuerung > Anmeldeinformationsverwaltung > Windows-Anmeldeinformationen).

## Für die Kommandozeile

Der Installer fügt außerdem zwei Befehle zu PATH hinzu. `heffy-brain.cmd` startet ein Gehirn auf deinem eigenen Computer, und `heffy-cli` schickt ihm eine Anfrage. Das Gehirn in der App nimmt nur Anfragen von der App an, starte für die Kommandozeile also ein eigenes:

```powershell
heffy-brain.cmd --port 8799
heffy-cli --brain ws://127.0.0.1:8799/v1/session --text "open Notepad"
```

`heffy-cli` läuft im Modus Dry-run, solange du keinen anderen Modus verlangst. Die Optionen findest du in [`clients/windows/README.md`](../../clients/windows/README.md).

## Selbst bauen

Du brauchst Windows 10 oder 11 x64, [Rust](https://rustup.rs) mit der MSVC-Toolchain, das Windows SDK (es liefert `rc.exe`, das das Icon in die exe einbaut) und Python 3.13. Spracherkennung auf dem eigenen PC und das Aktivierungswort brauchen Python 3.12 oder 3.13, deshalb ist 3.13 die sichere Wahl. Wenn du den Installer bauen willst, brauchst du außerdem PowerShell 7.

Leg die Ausgabe von Cargo in einen Ordner mit kurzem Pfad, denn ein tief verschachtelter Checkout stößt an das Windows-Limit von 260 Zeichen pro Pfad:

```powershell
git clone https://github.com/arcticloud/heffy
cd heffy
python -m venv .venv
.venv\Scripts\Activate.ps1
pip install -e ".[local-stt]"          # the brain, which the app starts from this environment
$env:CARGO_TARGET_DIR = "C:\ft"
cargo build --locked --manifest-path clients/Cargo.toml -p freefall-app
C:\ft\debug\heffy.exe
```

Um den Installer zu bauen, führ `pwsh clients/windows/packaging/build-msi.ps1 -HostPython python` aus. Das Skript baut die Datei und sonst nichts: Es signiert nichts, lädt nichts hoch und veröffentlicht nichts.

Die Tests laufen offline. Sie nutzen ein Fake-Modell und fassen deine echte Maus, deine Tastatur und deine Einstellungen nie an:

```powershell
pip install -e ".[dev]"
pytest
cargo test --locked --manifest-path clients/Cargo.toml -p freefall-app -p freefall-windows
```

Wie die App aufgebaut ist, steht in [`clients/windows-app/README.md`](../../clients/windows-app/README.md), und wie der Installer gebaut wird, steht in [`clients/windows/README.md`](../../clients/windows/README.md). Lies [CONTRIBUTING.md](../../CONTRIBUTING.md), bevor du einen Pull Request schickst.

## Sponsoren und Partner

Heffy ist kostenlos und Open Source. Wenn es dir nützt, kannst du seine Entwicklung über GitHub Sponsors unterstützen: https://github.com/sponsors/arcticloud. Heffy ist offen für Sponsoren und Partner: Schreib einfach an nikpopovai@proton.me.

## Lizenz

MIT, siehe [LICENSE](../../LICENSE). Die Lizenzen von allem, was der Installer mitliefert, stehen in [THIRD-PARTY-NOTICES.txt](../../clients/windows/packaging/THIRD-PARTY-NOTICES.txt), und die App öffnet dieselbe Datei unter About > Open-source licences.
