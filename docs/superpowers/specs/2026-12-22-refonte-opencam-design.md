# Refonte OpenCam : app PC, app Android et page web

Statut : à valider

## Pourquoi

- Sur Android, Brave refuse de demander l'accès à la caméra quand une autre app s'affiche par-dessus l'écran. L'utilisateur ne peut pas couper ces apps. Firefox fonctionne sur son téléphone (testé le 2026-12-22).
- La page annonce « En direct » alors qu'aucune image ne part.
- La 4K passe mal par le navigateur : une image JPEG complète par trame, décodée par le processeur du PC.
- Windows n'a pas d'installateur, seulement un `.exe` à lancer.
- Le cadrage intelligent est saccadé, et le nom de la caméra virtuelle n'est pas conservé.
- L'interface a un look « généré par IA ».

## Objectifs

- Installer OpenCam sous Windows comme un logiciel normal.
- Un cadrage qui suit le visage sans à-coups.
- Diffuser en 4K à 30 fps stable depuis Android, puis 60 fps si le matériel suit.
- Se reconnecter à un PC connu en un clic.
- Conserver les réglages.
- Ne jamais afficher un état faux.
- Donner au PC et au téléphone l'allure d'un outil vidéo sobre.

## Hors périmètre

- App iPhone : l'iPhone garde la page web.
- Site web (`website/`), sauf les liens et textes de téléchargement.
- Certificat de signature Windows payant.

## Approches étudiées

| Sujet | Retenu | Écarté |
|---|---|---|
| 4K | App Android native, compression par la puce | Page web (JPEG par trame) ; mini-app affichant la page web (même limite) |
| Langage Android | Kotlin, Camera2 et MediaCodec | Rust NDK : l'existant n'est qu'une ébauche, autorisations et interface plus lourdes |
| Suivi du visage | Petit modèle de détection local | Ajuster la détection par couleur de peau : la cause resterait |
| Windows | Installateur | `.exe` seul |

## A. Installateur Windows

- `OpenCam-Setup.exe` : installation par utilisateur, menu Démarrer, raccourci bureau facultatif, caméra virtuelle, mise à jour par-dessus, désinstallation qui retire aussi la caméra virtuelle.
- Les réglages et téléphones associés survivent aux mises à jour.
- Sans signature, l'avertissement « éditeur inconnu » peut apparaître.
- Le journal et le rapport de plantage vont dans le dossier de données, pas dans le dossier courant.

## B. Cadrage intelligent

### Causes trouvées

- `detect_face_bbox` ne détecte pas un visage mais la couleur de peau, sur une grille de 64×36 points. Mains, bois ou murs peuvent l'attirer.
- La hauteur du visage est arrondie par neuvièmes d'image : en plan Visage, le zoom visé saute par exemple de 2,33 à 1,58 puis 1,05.
- Un zoom minimal s'applique seulement quand un visage est détecté (`web_server.rs`), d'où un saut à chaque perte.
- `process_frame` applique le centre avant miroir et rotation : avec le miroir, le cadre part du mauvais côté.
- L'échantillonnage au pixel le plus proche fait trembler l'image pendant les mouvements lents.
- Le chemin de l'app native n'applique pas le cadrage.

### Conception

- Modèle local (YuNet ou équivalent, licence à vérifier), sur image réduite, 10 à 15 fois par seconde, hors du fil vidéo.
- Mouvement calculé à chaque image, avec zone morte, vitesse limitée et amortissement sans dépassement.
- Visage perdu : le cadre tient 1,5 s, puis s'élargit lentement.
- Plusieurs visages : garder le visage suivi, sauf en plan Large qui les inclut tous.
- Miroir et rotation pris en compte dans le calcul du centre, interpolation bilinéaire.
- Un seul traitement d'image pour l'app Android et la page web.

## C. Réglages conservés et nom de la caméra

### Cause trouvée

Rien n'est enregistré sur disque. Le champ « Cible » modifie seulement la connexion en cours, et sous Windows le nom est fixé dans le code.

### Conception

- Un fichier de réglages dans le dossier de données : nom de la caméra virtuelle, sortie choisie, réglages par téléphone, téléphones associés. Écriture atomique, valeurs par défaut si le fichier est corrompu.
- « Nom de la caméra » et « Sortie » deviennent deux réglages distincts.
- Windows : le nom est enregistré avec la caméra virtuelle. Les logiciels déjà ouverts doivent être relancés pour le voir.
- Linux : le nom dépend du module `v4l2loopback` et demande les droits administrateur. L'app affiche le nom réel et fournit la commande.

## D. App Android et 4K

### Vidéo

- Téléphone : Camera2 vers MediaCodec, HEVC si possible, sinon H.264.
- PC : décodage matériel, repli sur le processeur. Les étapes suivantes évitent les copies RGBA inutiles.
- Une image clé est redemandée après une perte. Une image en retard est abandonnée.
- Résolutions et fps proposés selon ce que le téléphone annonce vraiment.
- Le débit baisse si le Wi-Fi ou la température l'exigent, et l'app l'affiche.

### Connexion

- Chaque PC a un identifiant stable et une clé. Le QR code transmet les deux avec un code d'association à usage unique.
- L'app retient plusieurs PC : toucher un nom suffit pour se connecter. Le PC est retrouvé sur le réseau même si son IP a changé.
- Connexion automatique facultative, désactivée par défaut. « Oublier » disponible des deux côtés.
- Seuls les téléphones associés peuvent se connecter. Contrôle et vidéo sont chiffrés.
- Le QR code reste utilisable par la page web.

### Écrans

- Accueil : PC connus avec leur disponibilité, et « Ajouter un PC ».
- Caméra : image plein écran, état réel, objectif, résolution, torche, arrêter.
- Demande caméra : superpositions masquées pendant la demande (Android 12 et plus), puis rétablies. À valider avec une vraie superposition avant le reste de l'app.

## E. Page web (iPhone et secours)

Limitée à 1080p.

### Parcours

1. Écran d'accueil : une phrase et un bouton « Démarrer la caméra ».
2. La page demande la caméra. La connexion au PC ne s'ouvre qu'une fois la caméra obtenue.
3. L'image s'affiche en plein écran, commandes en bas.

### États affichés

| État | Condition |
|---|---|
| Connexion au PC… | caméra obtenue, liaison pas encore ouverte |
| En direct | au moins une image envoyée dans les 2 dernières secondes |
| Pas d'image | liaison ouverte, aucune image envoyée depuis 2 s |
| PC injoignable, nouvel essai… | liaison perdue |

### Caméra refusée ou bloquée

Un écran remplace les alertes du navigateur. La page ne peut pas distinguer avec certitude un refus d'un blocage par superposition : le texte couvre les deux cas.

- Sur Android, hors Firefox : bouton principal « Ouvrir dans Firefox », bouton secondaire « Réessayer ». Une ligne explique qu'une app affichée par-dessus l'écran peut bloquer la demande.
- « Ouvrir dans Firefox » utilise un lien `intent://` visant `org.mozilla.firefox`. L'adresse reste affichée avec un bouton « Copier », au cas où le lien échoue.
- Ailleurs : « Réessayer » et le rappel de vérifier l'autorisation caméra du site.
- Messages distincts pour caméra absente et caméra déjà utilisée.
- L'écran d'accueil propose aussi un lien discret « Ouvrir dans Firefox » sur Android hors Firefox, car la fenêtre de blocage peut rester sans réponse.

### Commandes

- Changer de caméra, résolution, torche. La torche est masquée si le navigateur ne la prend pas en charge.
- Les ordres du PC appliquent la valeur demandée (caméra avant ou arrière, torche allumée ou éteinte) au lieu d'inverser l'état courant.
- Une seule demande caméra et une seule boucle d'envoi à la fois.

## F. Certificat de la page web

- Certificat et clé conservés dans le dossier de données de l'utilisateur, clé lisible par lui seul (0600 sous Unix).
- Réutilisés tant que l'adresse IP est couverte et que le certificat est valide, sinon recréés.
- Fichier illisible ou corrompu : recréation, avec une ligne dans le journal.
- L'avertissement reste à accepter la première fois dans chaque navigateur, et après un changement d'adresse IP.

## G. Interface PC

```
┌──────────────────────────────────────────┬──────────────┐
│ OpenCam                    [ Diffuser ]  │ Cadrage      │
├──────────────────────────────────────────┤  Suivi    ○  │
│                                          │  Plan   Buste│
│              image caméra                │ ──────────── │
│                                          │ Image        │
│                                          │  Zoom  1.0×  │
├──────────────────────────────────────────┤  Miroir   ○  │
│ [cam 1] [cam 2] [+]                      │ ──────────── │
│                                          │ Sortie       │
└──────────────────────────────────────────┴──────────────┘
```

- Fond gris neutre foncé. L'image domine. Vignettes des caméras dessous, « + » affiche le QR code.
- Réglages dans une colonne, séparés par des filets : pas de cartes, d'emojis ni de paragraphes explicatifs.
- Un seul bouton principal : « Diffuser » / « Arrêter ». Rouge réservé au direct.
- « Viseur IA » devient « Afficher le cadre du visage », rangé dans Cadrage.
- Réseau, débit et résolution passent dans une ligne de détails discrète.
- Sans caméra : QR code, adresse et une phrase. Mention : « Sur Android, si la caméra est bloquée, ouvrez l'adresse dans Firefox. »
- Toutes les fonctions actuelles restent accessibles.

## H. Style commun (PC, Android, page web)

| Rôle | Valeur |
|---|---|
| Fond | `#1B1C1E` |
| Panneau | `#242528` |
| Contrôle | `#323438` |
| Texte | `#ECEDEE` |
| Texte secondaire | `#A6A9AE` |
| Direct | `#E5484D` |

- Coins de 4 à 6 px. Pas de verre dépoli, de halo ni de dégradé.
- Police : IBM Plex Sans embarquée sur PC et Android, police système sur la page web.
- `docs/design/DESIGN_SYSTEM.md` est mis à jour : l'ancien style ne vaut plus que pour le site.

## Vérification

- Tests automatiques : centre du cadre avec miroir et rotation, absence de saut de zoom, réglages, certificat, association.
- Cadrage comparé avant et après sur les mêmes vidéos : visage fixe, en mouvement, perdu, mains visibles.
- Installateur : installation, mise à jour et désinstallation testées sous Windows, puis caméra vue dans Discord et OBS.
- Android : émulateur avec superposition, puis téléphone de l'utilisateur.
- 4K : 10 minutes sur le vrai matériel, avec fps, latence, pertes et température relevés.
- Page web : succès, refus, perte de liaison, absence d'image.

## Ordre

1. Cadrage intelligent et réglages conservés
2. Installateur Windows
3. App Android et 4K
4. Interface PC, puis page web

Chaque étape donne une version utilisable, avec son propre plan.
