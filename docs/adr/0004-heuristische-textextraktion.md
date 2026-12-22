# 0004 – Heuristische Textextraktion aus Webseiten

Status: angenommen

## Kontext
Aus Webseiten soll der Haupttext als Quelle übernommen werden, ohne dass dafür ein Browser oder ein fremder Dienst läuft.

## Entscheidung
Wir implementieren eine eigene heuristische Extraktion des Haupttextes aus HTML statt einen Browser oder einen externen Dienst zu nutzen. Anfragen haben einen Timeout, ein Größenlimit, einen User-Agent ohne persönliche Daten und blockieren private Adressbereiche.

## Folgen
- Seiten, die JavaScript benötigen, liefern wenig Text
- Kein Browser und kein weiterer Dienst nötig
