# Modèle de détection de visage

`yunet_2023mar.f32` contient les poids de YuNet (`face_detection_yunet_2023mar.onnx`,
[OpenCV Zoo](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet)), licence MIT (`yunet_LICENSE`).

Format : `f32` petit-boutistes, poids puis biais de chaque convolution dans l'ordre du graphe ONNX,
sans les têtes `kps` (points du visage), inutiles ici. Le réseau est décrit dans `src/face_detect.rs`.

SHA-256 du fichier ONNX d'origine :
`8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`
