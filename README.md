# 📷 OpenCam

**OpenCam** transforme un téléphone en webcam pour PC, par le Wi-Fi, sans compte ni serveur extérieur. Le PC peut être sous Windows ou Linux.

- **App Android** : retient le PC, se reconnecte en un appui, filme jusqu'en 4K selon le téléphone.
- **iPhone, ou sans app** : la caméra s'ouvre dans le navigateur.
- **Webcam virtuelle** : visible dans Discord, OBS, Zoom, Teams et les navigateurs.
- **Cadrage intelligent** : garde le visage au centre de l'image.

## 📂 Organisation

```text
├── crates/
│   ├── app-desktop/        # Programme PC : liaison, décodage, cadrage, interface
│   ├── camera-capture/     # Suivi du visage
│   ├── core-protocol/      # Types partagés
│   └── vcam-sink/          # Webcam virtuelle (v4l2loopback, DirectShow)
├── android/                # App Android (Kotlin)
├── installer/              # Installateur Windows et décodeur vidéo réduit
├── docs/releases/          # Notes de version
└── website/                # Site de présentation
```

---

## 🚀 Démarrage Rapide

### 1. Préparation de la Caméra Virtuelle sous Linux (`v4l2loopback`)
Pour injecter le flux dans Discord, OBS, Zoom, Teams ou Chromium :
```bash
# Installer le module kernel
sudo apt install v4l2loopback-dkms   # Debian/Ubuntu
sudo pacman -S v4l2loopback-dkms     # Arch Linux

# Charger 2 caméras virtuelles
sudo modprobe v4l2loopback devices=2 video_nr=10,11 card_label="OpenCam 1","OpenCam 2" exclusive_caps=1
```

### 2. Lancer la Régie Desktop
```bash
cargo run --bin app-desktop --release
```

L'app Android demande `ffmpeg` sur le PC pour décoder la vidéo (`sudo pacman -S ffmpeg` ou `sudo apt install ffmpeg`). La version Windows l'inclut déjà.

### 3. Lancer les Tests Unitaires & d'Intégration
```bash
cargo test --all
```

---

## 🪟 Installer sous Windows
Téléchargez `OpenCam-Setup.exe` depuis la [dernière version](https://github.com/Julien0ff/OpenCam/releases/latest) et ouvrez-le. Les droits administrateur ne sont pas nécessaires, et la caméra virtuelle est ajoutée automatiquement.

- **« Windows a protégé votre ordinateur »** : l'installateur n'est pas signé. Cliquez sur *Informations complémentaires*, puis *Exécuter quand même*.
- **Pare-feu** : au premier lancement, autorisez les réseaux privés, sinon le téléphone ne pourra pas joindre le PC.
- **Mise à jour** : fermez OpenCam et ouvrez le nouvel installateur. Vos réglages sont conservés.
- **Problème** : le journal et le rapport de plantage sont dans `%APPDATA%\OpenCam`.

---

## 📱 Connecter un téléphone
Le téléphone et le PC doivent être sur le même réseau.

**Android** : installez `OpenCam-Android.apk` depuis la [dernière version](https://github.com/Julien0ff/OpenCam/releases/latest) (Android 8 ou plus récent). Touchez « Ajouter un PC », puis visez le QR code affiché par OpenCam. Les fois suivantes, touchez le nom du PC. Pour compiler l'app, voir [android/README.md](android/README.md).

**iPhone, ou sans app** : visez le QR code avec l'appareil photo et ouvrez le lien. Le navigateur affiche un avertissement, car le PC crée lui-même son certificat.

---

## 📄 Licence
Ce projet est un logiciel libre distribué sous licence **GNU General Public License v3.0 (GPL-3.0)**. Voir le fichier [`LICENSE`](LICENSE) pour plus de détails.

La version Windows contient [FFmpeg](https://ffmpeg.org), sous licence LGPL 2.1 ou ultérieure, compilé par [`installer/ffmpeg/build.sh`](installer/ffmpeg/build.sh). Son code source est joint à chaque version.
