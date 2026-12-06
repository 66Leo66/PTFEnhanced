plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "io.unom.punktfunk.custom"
    compileSdk = 35

    defaultConfig {
        applicationId = "io.unom.punktfunk.custom"
        minSdk = 29 // Android 10+
        targetSdk = 35
        versionCode = 5
        versionName = "0.48.0-ptfenhanced.5"

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    signingConfigs {
        create("sideload") {
            val envPath = System.getenv("PTF_KEYSTORE_PATH")
            storeFile = if (!envPath.isNullOrBlank()) file(envPath) else file("ptfenhanced-sideload.jks")
            storePassword = System.getenv("PTF_KEYSTORE_PASSWORD") ?: "ptfenhanced"
            keyAlias = System.getenv("PTF_KEY_ALIAS") ?: "ptfenhanced"
            keyPassword = System.getenv("PTF_KEY_PASSWORD") ?: "ptfenhanced"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("sideload")
        }
        debug {
            signingConfig = signingConfigs.getByName("sideload")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    packaging {
        jniLibs {
            useLegacyPackaging = false
        }
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-ktx:1.10.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
}
