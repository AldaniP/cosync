plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("app.cash.paparazzi")
}

android {
    namespace = "com.cosync.android"
    compileSdk = 34

    defaultConfig {
        applicationId = "com.cosync.android"
        minSdk = 26
        targetSdk = 34
        // The release workflow derives both from the git tag, so every tagged
        // build has a higher version code than the one before it. Without
        // this, an in-app update could never be installed over the old APK.
        versionCode = providers.gradleProperty("cosyncVersionCode").orNull?.toIntOrNull() ?: 1
        versionName = providers.gradleProperty("cosyncVersionName").orNull ?: "0.1.0"

        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"

        ndk {
            abiFilters.addAll(listOf("arm64-v8a"))
        }
    }

    // The release key comes from the environment, so the same key signs every
    // build. Without it, Android refuses to install an update over the app it
    // replaces ("package conflicts with an existing package"), because each
    // CI run would otherwise generate a throwaway key.
    //
    // The key itself is in ~/.cosync/release-signing on the maintainer's
    // machine and in the repository secrets as ANDROID_KEYSTORE_BASE64.
    val keystorePath = System.getenv("COSYNC_KEYSTORE_PATH")
    val hasReleaseKey = !keystorePath.isNullOrBlank() && file(keystorePath).exists()

    signingConfigs {
        if (hasReleaseKey) {
            create("release") {
                storeFile = file(keystorePath!!)
                storePassword = System.getenv("COSYNC_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("COSYNC_KEY_ALIAS") ?: "cosync"
                keyPassword = System.getenv("COSYNC_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            signingConfig = if (hasReleaseKey) {
                signingConfigs.getByName("release")
            } else {
                // A debug key is fine for a local build, but an APK signed
                // with it cannot replace one signed with another key.
                signingConfigs.getByName("debug")
            }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }

    testOptions {
        // Robolectric needs the merged resources and manifest to start an
        // activity on the JVM.
        unitTests.isIncludeAndroidResources = true
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.12.0")
    implementation("androidx.appcompat:appcompat:1.6.1")
    implementation("com.google.android.material:material:1.11.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.7.3")

    // Plain JVM tests for the logic that has no Android dependency (the
    // shared UI state and the version comparison).
    testImplementation("junit:junit:4.13.2")
    // The Android framework on the JVM, for the screens that do not call JNI.
    testImplementation("org.robolectric:robolectric:4.12.2")
}
