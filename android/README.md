# App Android

Demande un JDK 21 et le SDK Android 37.

```bash
./gradlew testDebugUnitTest lintDebug assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

## Publier

Android n'accepte une mise à jour que si elle est signée avec la même clé. **Perdre cette clé oblige tout le monde à désinstaller l'app.** Elle ne doit jamais entrer dans le dépôt.

```bash
OPENCAM_VERSION=26.13 OPENCAM_KEYSTORE=/chemin/opencam.jks OPENCAM_KEYSTORE_PASSWORD=… ./gradlew assembleRelease
```

Si les secrets `ANDROID_KEYSTORE_BASE64` et `ANDROID_KEYSTORE_PASSWORD` existent sur GitHub, la publication signe l'APK elle-même. Sinon elle crée un brouillon : ajoutez-y `OpenCam-Android.apk` et sa ligne dans `SHA256SUMS.txt`, puis publiez.
