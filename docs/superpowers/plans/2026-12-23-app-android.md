# App Android et 4K : plan

**But :** diffuser jusqu'en 4K depuis une app Android qui retrouve son PC en un clic, puis publier la version 26.13.

**Spec :** `docs/superpowers/specs/2026-12-22-refonte-opencam-design.md`, sections D, F et H.

## Choix, mesures à l'appui

| Sujet | Choix | Raison |
|---|---|---|
| Transport | WebSocket sur le serveur HTTPS existant (port 8766, `/app`) | Chiffré, un seul port. L'ancien canal TCP/UDP est en clair et sans association : retiré. |
| Confiance | Empreinte SHA-256 de la clé publique du PC, donnée par le QR code | Survit à un changement d'IP et de certificat. |
| Codec | H.264 | Décodé par toutes les puces. HEVC reporté. |
| Décodage | Processus ffmpeg | 4K : 137 images/s par la puce, 94 sans, 14 ms de retard. OpenH264 : 17 images/s. |
| Images | NV12 jusqu'à la sortie, aperçu réduit à 1280 px | Évite les copies RGBA 4K. |

## Protocole `/app`

Le téléphone parle en premier. Messages texte en JSON, champ `type` :

- Téléphone : `hello` (`phone_id`, `name`, `os`, `cameras`, et `code` ou `token`), `stream` (`width`, `height`, `fps`, `camera_id`, `bt709`), `status` (`battery`, `bitrate_kbps`).
- PC : `welcome` (`pc_name`, `token` si nouvelle association), `denied` (`reason` : `code`, `unknown`, `decoder`), `ack` (`n` images prises en charge), `keyframe`, `camera` (`id`), `torch` (`on`).

Images en binaire : 1 octet d'indicateurs (bit 0 : image clé), 1 octet de rotation (quarts de tour horaires), puis H.264 Annex B.

QR code : `https://IP:8766/#k=<empreinte>&c=<code>&n=<nom du PC>`. Le navigateur n'envoie pas la partie après `#`, et la page web continue de fonctionner.

## Points à surveiller

- Code d'association réutilisé, ou téléphone oublié pendant qu'il diffuse.
- PC dont l'IP a changé.
- Changement de résolution ou rotation du téléphone en direct.
- Wi-Fi qui ralentit : le retard ne doit pas s'accumuler.
- ffmpeg absent ou puce incapable : le dire, ou basculer sur le processeur.

## Tâches

- [x] 1. PC : identité et certificat persistants, association, QR code, mDNS.
- [x] 2. PC : décodage et chaîne NV12.
- [x] 3. PC : liaison `/app`, liste des téléphones associés, test de bout en bout.
- [x] 4. Android : projet, association, accueil, caméra, encodage, adaptation du débit.
- [x] 5. Essai sur émulateur avec une vraie superposition, relié au vrai PC.
- [x] 6. ffmpeg réduit pour Windows, installateur, CI.
- [x] 7. Version 26.13.
