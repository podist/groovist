// SPDX-License-Identifier: MIT

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.ktlint)
}

android {
    namespace = "io.github.groovist.app"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "io.github.groovist.app" // never change (CLAUDE.md)
        minSdk = 31 // PLT-1
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        // The ABIs we build Rust for. Without this, JNA's extra ABIs (x86, mips, ...) would
        // make Android pick a folder that lacks libgroovist_ffi.so.
        ndk { abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64") }
    }

    // PRV-8: the offline flavour has no INTERNET permission, so it can't reach the network
    // whatever the code does. Only the standard flavour's manifest adds the permission. The
    // offline one has its own application ID so both can be published and installed.
    flavorDimensions += "network"
    productFlavors {
        create("standard") { dimension = "network" }
        create("offline") {
            dimension = "network"
            applicationIdSuffix = ".offline"
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
        }
    }

    buildFeatures {
        compose = true
    }

    // Android's classes in JVM tests answer defaults (the browse tree's Bundle extras).
    testOptions { unitTests.isReturnDefaultValues = true }

    lint {
        warningsAsErrors = true
        abortOnError = true
        // "A newer version exists" checks ask the network: they fail an unchanged tree
        // whenever something upstream releases. Updates are their own changes.
        disable += setOf("NewerVersionAvailable", "AndroidGradlePluginVersion", "GradleDependency")
        checkDependencies = true
    }
}

dependencies {
    implementation(project(":bindings"))
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.foundation)
    implementation(libs.activity.compose)
    implementation(libs.media3.session)
    testImplementation(libs.junit)
}
