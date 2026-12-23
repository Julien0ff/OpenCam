# Installateur Windows : plan

**But :** `OpenCam-Setup.exe` installe, met à jour et désinstalle OpenCam comme un logiciel normal, sans droits administrateur.

**Architecture :** Inno Setup 6.7 pose le programme. Le programme installe et retire lui-même la caméra virtuelle (`--register-camera`, `--unregister-camera`), pour qu'un seul code connaisse le registre.

**Spec :** `docs/superpowers/specs/2026-12-22-refonte-opencam-design.md`, section A.

## Contraintes

- Par utilisateur, x64, Windows 10 et plus, français et anglais.
- Réglages (`%APPDATA%\OpenCam`) conservés à la mise à jour et, par défaut, à la désinstallation.
- L'ancien `.exe` seul reste publié sous le même nom : le site en ligne pointe dessus.

## Points à surveiller

- Mise à jour pendant que Discord utilise la caméra : la nouvelle DLL doit quand même être prise en compte.
- OpenCam ouvert pendant la mise à jour ou la désinstallation : demander de le fermer.
- Échec de la caméra : le dire, ne pas annoncer une réussite.
- Nom de caméra choisi : conservé après mise à jour.
- Dossier utilisateur avec espaces ou accents.

## Tâches

- [x] 1. `vcam-sink` : DLL nommée d'après son contenu, `unregister_virtual_camera()`, nettoyage des anciennes DLL.
- [x] 2. `app-desktop` : options de ligne de commande, instance unique, journal et rapport de plantage dans le dossier de données.
- [x] 3. Icône et informations de version de l'exécutable.
- [x] 4. `installer/windows/opencam.iss`.
- [x] 5. Essai sous Wine : installation, mise à jour, désinstallation, dossier accentué.
- [x] 6. CI : même essai sur un vrai Windows, et caméra vue par DirectShow. Publication de `OpenCam-Setup.exe`.
- [x] 7. README et page de téléchargement.

## Constats

- Tâche 6 : installation, mise à jour, désinstallation et caméra DirectShow vérifiées sur Windows Server 2025 (CI du 23 décembre 2026). Discord et OBS restent à essayer.
- Wine n'expose pas à DirectShow une caméra enregistrée par utilisateur. L'ouverture de la caméra n'y a été vérifiée qu'avec un enregistrement pour toute la machine.
- Wine relie son Bureau et ses menus à ceux du système : désactiver `winemenubuilder.exe` et remplacer les liens avant tout essai.
- Le site ne doit être mis en ligne qu'après la publication de la version qui contient `OpenCam-Setup.exe`.
