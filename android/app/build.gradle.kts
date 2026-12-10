plugins {
    id("com.android.application")
}

android {
    namespace = "dev.strizh.client"
    compileSdk = 36

    defaultConfig {
        applicationId = "dev.strizh.client"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk {
            abiFilters += "arm64-v8a"
        }
    }
}
