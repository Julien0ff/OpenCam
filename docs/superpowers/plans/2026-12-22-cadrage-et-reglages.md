# Cadrage intelligent et réglages conservés — plan d'implémentation

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Suivre le visage sans à-coups et conserver les réglages, dont le nom de la caméra virtuelle.

**Architecture:** Un fil dédié détecte les visages sur une image réduite. Un suiveur calcule la vue à chaque image, dans le repère de la source. Une seule fonction traite les images de la page web et de l'app Android. Les réglages vivent dans un fichier JSON écrit de façon atomique.

**Tech Stack:** Rust 2021, egui 0.37, YuNet (ONNX, MIT), serde_json.

**Spec:** `docs/superpowers/specs/2026-12-22-refonte-opencam-design.md`, sections B et C.

## Global Constraints

- Détection locale, 10 à 15 fois par seconde au plus, hors du fil vidéo.
- Visage perdu : vue tenue 1,5 s, puis élargie lentement.
- Aucun changement du protocole réseau.
- Textes en français, sans emoji ni majuscules d'emphase.
- Pas de commit sans demande de l'utilisateur.

## Review Focus

- Fichier de réglages corrompu ou écrit à moitié : valeurs par défaut, l'app démarre.
- Nom de caméra vide ou trop long : retour au nom par défaut ou troncature.
- Téléphone en portrait avec rotation 90° : le visage reste centré.
- Image plus petite que l'entrée du modèle, ou taille incohérente : aucun plantage.
- Deux visages de taille proche : la vue ne saute pas de l'un à l'autre.

---

### Task 1: Géométrie de l'image

**Files:** Modify `crates/app-desktop/src/frame_proc.rs`

**Produces:** `process_frame(...)` (signature inchangée, `center_x/center_y` dans le repère source) ; `source_to_output(x, y, orientation, mirror_h, mirror_v, zoom, cx, cy) -> (f32, f32)`.

- [x] Tests : point coloré décentré, toutes rotations et miroirs, zoom 2 ; le point visé arrive à ±2 px du centre. Un déplacement d'un quart de pixel change l'image de façon progressive.
- [x] Les voir échouer, puis calculer la vue après l'inversion miroir/rotation et interpoler en bilinéaire.
- [x] `cargo test -p app-desktop frame_proc`

### Task 2: Détection de visage

**Files:** Create `crates/app-desktop/src/face_detect.rs`, `crates/app-desktop/assets/face_detection_yunet_2023mar.onnx` et sa licence. Modify `frame_proc.rs` (retirer `detect_face_bbox`).

**Produces:** `FaceDetector::new() -> anyhow::Result<Self>` ; `detect(&self, rgba: &[u8], w: usize, h: usize) -> Vec<FaceBox>` ; `FaceWorker::submit(Arc<Vec<u8>>, u32, u32)` ; `FaceWorker::take_result() -> Option<Vec<FaceBox>>`.

- [x] Tests : photo avec visage trouvée au bon endroit ; aplat couleur peau sans détection ; tailles incohérentes sans plantage.
- [x] Implémenter avec suppression des doublons, puis `cargo test -p app-desktop face_detect`.

### Task 3: Suiveur

**Files:** Modify `crates/camera-capture/src/face_tracking.rs`, `generator.rs`

**Produces:** `FaceBox { cx, cy, w, h, score }` ; `HeadTracker::observe(&mut self, &[FaceBox])` ; `HeadTracker::step(&mut self, dt: f32) -> (f32, f32, f32)`.

- [x] Tests : bruit de ±1 % sans mouvement de vue ; saut de cible sans dépassement et variation de zoom bornée par image ; perte tenue 1,5 s puis retour vers 1,0 ; deux visages proches sans bascule ; même trajectoire à 30 et 60 fps.
- [x] Implémenter : zone morte, ressort à amortissement critique, vitesse limitée.
- [x] `cargo test -p camera-capture`

### Task 4: Traitement commun

**Files:** Create `crates/app-desktop/src/pipeline.rs`. Modify `web_server.rs`, `network.rs`, `state.rs`, `ui.rs` (cadre du visage).

**Produces:** `pipeline::ingest_frame(state: &AppState, device_id: &str, rgba: Vec<u8>, w: u32, h: u32)`.

- [x] Test : une image reçue met à jour la caméra visée, avec rotation et zoom ; un identifiant inconnu est ignoré.
- [x] Ne pas garder le verrou des caméras pendant le calcul de l'image. Retirer le zoom minimal conditionnel.

### Task 5: Réglages

**Files:** Create `crates/app-desktop/src/settings.rs`. Modify `state.rs`, `ui.rs`, `main.rs`, `Cargo.toml`.

**Produces:** `Settings { vcam_name, vcam_output, devices: BTreeMap<String, DeviceSettings> }` ; `Settings::load(&Path) -> Settings` ; `Settings::save(&self, &Path) -> io::Result<()>` ; `clean_vcam_name(&str) -> String`.

- [x] Tests : aller-retour ; fichier absent ou corrompu ; nom vide ou trop long ; réglages rendus à un téléphone qui revient.
- [x] La page web garde un identifiant stable dans le navigateur et l'envoie à la connexion.
- [x] Sauvegarde après modification, sans écriture à chaque image.

### Task 6: Nom de la caméra virtuelle

**Files:** Modify `crates/vcam-sink/src/windows.rs`, `linux.rs`, `main.rs`, `ui.rs`.

**Produces:** `windows::ensure_virtual_camera_registered(name: &str)` ; `linux::rename_command(name: &str, video_nr: u32) -> String`.

- [x] Test Linux : un nom contenant guillemets ou `$()` ne peut pas injecter de commande.
- [x] Interface : « Nom de la caméra » et « Sortie » séparés. Sous Linux, nom réel et commande à copier.
- [ ] Windows : code vérifié à la compilation depuis Linux (DLL factice). Reste la CI et un essai réel.

### Task 7: Vérification

- [x] Tests de chaque crate, `cargo clippy`, app lancée avec un téléphone simulé, réglages relus après redémarrage.
- [x] Ancien et nouveau cadrage comparés sur la même séquence.

## Écarts constatés pendant la réalisation

- YuNet est exécuté par un petit module maison : la bibliothèque `tract` ajoutait plus de 9 minutes de compilation. Résultat comparé à `tract` dans les tests.
- La vue est exprimée dans l'image redressée, pas dans la source : le modèle ne reconnaît pas un visage couché.
- L'app mobile actuelle cadre elle-même ses images. Elle partage la publication, pas le cadrage, jusqu'à sa réécriture.
- La sauvegarde a son propre fil : l'interface ne se dessine pas quand l'écran est éteint.
- Rendu de l'interface testé sans écran, mais pas encore contrôlé à l'œil.
