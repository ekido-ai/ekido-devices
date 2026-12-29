plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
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
        buildConfigField("String", "SITE", "\"https://ekido.xyz\"")
    }
    buildFeatures { buildConfig = true; compose = true }
    buildTypes {
        debug {
            // Installs next to the real app. It talks to the developer's computer: adb reverse tcp:8030 tcp:8030
            applicationIdSuffix = ".debug"
            buildConfigField("String", "SERVER", "\"${providers.gradleProperty("ekido.server").getOrElse("http://127.0.0.1:8030")}\"")
        }
        release { isMinifyEnabled = false }
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.01.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    testImplementation("junit:junit:4.13.2")
}
