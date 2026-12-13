plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val releaseName = providers.environmentVariable("PTF_VERSION").orElse(
    providers.exec {
        commandLine("git", "describe", "--tags", "--match", "v*-ptfenhanced*", "--abbrev=0")
        isIgnoreExitValue = true
    }.standardOutput.asText.map { it.trim().removePrefix("v").ifBlank { "0.0.0-dev" } }
).get()

// Reserve three digits for the fork revision so a new upstream patch outranks every
// revision of the previous patch. CI snapshots keep their commit in the version name.
val versionParts = requireNotNull(
    Regex("""(\d{1,2})\.(\d{1,3})\.(\d{1,2})(?:-ptfenhanced(?:\.(\d{1,3}))?|-ci-[0-9a-f]+|-dev)?""")
        .matchEntire(releaseName)
) { "invalid Android release version $releaseName" }.groupValues
val (major, minor, patch, revision) = versionParts.drop(1).map { it.ifEmpty { "0" }.toLong() }
val releaseCode = ((major * 1000 + minor) * 100 + patch) * 1000 + revision + 1
require(releaseCode <= 2_100_000_000) { "Android version code out of range for $releaseName" }

android {
    namespace = "io.unom.punktfunk.custom"
    compileSdk = 35

    defaultConfig {
        applicationId = "io.unom.punktfunk.custom"
        minSdk = 29 // Android 10+
        targetSdk = 35
        versionCode = releaseCode.toInt()
        versionName = releaseName

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    buildFeatures {
        aidl = true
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

tasks.register("verifyReleaseVersion") {
    dependsOn("assembleRelease")
    val apk = layout.buildDirectory.file("outputs/apk/release/app-release.apk")
    doLast {
        fun manifest(field: String) = providers.exec {
            commandLine("apkanalyzer", "manifest", field, apk.get().asFile)
        }.standardOutput.asText.get().trim()
        val name = manifest("version-name")
        val code = manifest("version-code")
        check(name == releaseName && code == releaseCode.toString()) {
            "expected Android version $releaseName ($releaseCode), got $name ($code)"
        }
    }
}

dependencies {
    testImplementation("junit:junit:4.13.2")
    implementation("dev.rikka.shizuku:api:13.1.5")
    implementation("dev.rikka.shizuku:provider:13.1.5")
    implementation("androidx.core:core-ktx:1.15.0")
    implementation("androidx.activity:activity-ktx:1.10.0")
    implementation("androidx.appcompat:appcompat:1.7.0")
}
