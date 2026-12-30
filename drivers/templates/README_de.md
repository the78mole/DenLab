# Vorlagen für eigene Treiber

> 🇬🇧 English version: [README.md](README.md)

Beide Vorlagen sind vollständige Treiber für ein Netzteil mit einem Ausgang, das
SCPI über eine serielle Schnittstelle spricht. Sie wurden nur mit einem
simulierten Gerät getestet. Kopiere eine davon und ändere, was bei Deinem Gerät
anders ist.

| Vorlage | Nimm sie, wenn |
| --- | --- |
| [`python`](python) | Du den einfachen Weg willst. Sie findet USB-Geräte über Seriennummer oder USB-Steckplatz. |
| [`rust`](rust) | der Treiber schnell sein oder ohne Python laufen muss. Sie kennt nur den Namen des Ports. |

In einer anderen Sprache hältst Du Dich an das
[Treiberprotokoll](../../docs/driver-protocol_de.md).

## Schritte

1. Kopiere den Ordner und benenne den Treiber um.
2. Suche nach `CHANGE`: Release von DenLab, Kennung, Befehle, höchste
   Sollwerte, Leistung und Schwellen, Auflösung.
3. Lass das simulierte Gerät sich wie Deines verhalten und starte die Tests:

   ```sh
   # Python
   pip install -e '.[test]'
   pytest

   # Rust
   cargo test
   cargo build --release
   ```

4. Trage den Treiber im Aufbau ein:

   ```yaml
   instruments:
     supply:
       class: PowerSupply
       driver: [denlab-my-supply]  # oder der Pfad des Programms
       connection:
         port: /dev/ttyUSB0        # oder COM3
       limits:
         voltage: 12 V
         current: 1 A
   ```

Unter Linux bleibt ein Name aus `/dev/serial/by-id/` gleich, wenn das Gerät neu
eingesteckt wird.

## Bevor Du eine Last anschließt

Probiere das mit Deinem echten Gerät aus, ohne Last und mit kleinen Werten. Die
Geräte unterscheiden sich darin, und in Anleitungen steht es oft nicht:

- Ändert das Verbinden etwas, schaltet es zum Beispiel den Ausgang ab?
- Ist der Ausgang wirklich aus, wenn das Gerät es meldet? Miss nach.
- Bleibt der Ausgang an, wenn Du das Kabel ziehst oder den Treiber beendest?
- Löst der OVP aus, auch ein zweites Mal nach dem ersten Auslösen?
- Nimmt das Gerät einen Sollwert an, den es nicht erreichen kann?
- Wie lange braucht es für eine Antwort? `denlab all-off` soll nach 200 ms
  fertig sein.
- Funktionieren die Tasten am Gerät nach `denlab release supply` wieder?

## Regeln, an die sich die Vorlagen halten

- Verbinden und Lesen ändern nichts.
- `switch` kehrt erst zurück, wenn das Gerät den Zustand bestätigt hat.
- `check` prüft Sollwerte ohne das Gerät, während ein Test bearbeitet wird. Es
  darf fehlen.
- `ratings` nennt die höchste Spannung, den höchsten Strom und die höchste
  Leistung. DenLab lehnt Sollwerte und Tests ab, die darüber liegen.
- `set_protection` liest die Schwellen zurück. Spannung und Strom vergleicht
  DenLab selbst.
- Fehlt eine Antwort oder ergibt sie keinen Sinn, meldet der Treiber `Lost`. Der
  Dienst startet dann die Abschaltfunktion und später den Treiber neu.
- Kein Zugriff auf das Gerät wartet länger als 0,3 Sekunden.
