# 0007 – Sitzungs-Cookie ohne Secure-Attribut

Status: angenommen

## Kontext
Der Server ist für das Heimnetz oder ein privates Overlay-Netz vorgesehen und läuft üblicherweise ohne TLS.

## Entscheidung
Das Sitzungs-Cookie ist HttpOnly und SameSite=Strict, aber nicht Secure. Als Alternative steht ein Bearer-Token zur Verfügung.

## Folgen
- Funktioniert über einfaches HTTP im privaten Netzwerk
- Muss hinter einem TLS-Proxy sitzen, sobald der Server von außen erreichbar ist
- In der Dokumentation als Einschränkung genannt
