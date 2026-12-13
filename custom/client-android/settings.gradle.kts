pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        // Shared runners can exhaust Maven Central's rate limit during unit tests.
        if (System.getenv("GITHUB_ACTIONS") == "true") {
            maven("https://maven-central.storage-download.googleapis.com/maven2") {
                content {
                    includeGroup("junit")
                    includeGroup("org.hamcrest")
                    includeGroup("dev.rikka.shizuku")
                }
            }
        }
        mavenCentral()
    }
}

rootProject.name = "PTFEnhancedAndroid"
include(":app")
