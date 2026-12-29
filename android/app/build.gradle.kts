plugins {
    id("com.android.application")
}

android {
    namespace = "xyz.ekido.app"
    compileSdk = 37
    defaultConfig {
        applicationId = "xyz.ekido.app"
        minSdk = 28
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += "arm64-v8a" }
        buildConfigField("String", "SERVER", "\"https://api.ekido.xyz/devices\"")
    }
    buildFeatures { buildConfig = true }
    buildTypes {
        debug {
            // Installs next to the real app. It talks to the developer's computer: adb reverse tcp:8030 tcp:8030
            applicationIdSuffix = ".debug"
            buildConfigField("String", "SERVER", "\"${providers.gradleProperty("ekido.server").getOrElse("http://127.0.0.1:8030")}\"")
        }
        release { isMinifyEnabled = false }
    }
}
