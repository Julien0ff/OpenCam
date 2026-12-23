plugins { id("com.android.application") }

// Version donnée par la publication : 26.13 devient 2613.
val appVersion = providers.environmentVariable("OPENCAM_VERSION").orElse("26.13").get()
val keystore = providers.environmentVariable("OPENCAM_KEYSTORE")

android {
    namespace = "org.opencam.app"
    compileSdk = 37
    defaultConfig {
        applicationId = "org.opencam.app"
        minSdk = 26
        targetSdk = 36
        versionName = appVersion
        versionCode = appVersion.split(".").map { it.filter(Char::isDigit).toIntOrNull() ?: 0 }
            .let { (it.getOrElse(0) { 0 } * 10_000) + it.getOrElse(1) { 0 } * 100 + it.getOrElse(2) { 0 } }
            .coerceAtLeast(1)
    }
    signingConfigs {
        if (keystore.isPresent) {
            create("release") {
                storeFile = file(keystore.get())
                storePassword = providers.environmentVariable("OPENCAM_KEYSTORE_PASSWORD").get()
                keyAlias = "opencam"
                keyPassword = storePassword
            }
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
            signingConfig = signingConfigs.findByName("release")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    lint { disable += listOf("SetTextI18n") }
}

dependencies {
    implementation("com.squareup.okhttp3:okhttp:5.5.1")
    implementation("com.google.zxing:core:3.6.0")
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20250517")
}
