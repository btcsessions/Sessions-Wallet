import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.library")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "io.btcsessions.siteview"
    compileSdk = 36

    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

dependencies {
    // Window insets (the view sits under the status bar and above the keyboard).
    implementation("androidx.core:core:1.13.1")
    implementation("androidx.activity:activity:1.8.0")
    // Sending the view through Tor's port (ProxyController). The same version the app itself uses.
    implementation("androidx.webkit:webkit:1.14.0")
    implementation(project(":tauri-android"))
}
