// SPDX-License-Identifier: MIT

import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.gradle.api.artifacts.result.ResolvedArtifactResult
import org.gradle.maven.MavenModule
import org.gradle.maven.MavenPomArtifact
import org.w3c.dom.Element
import javax.xml.parsers.DocumentBuilderFactory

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

/**
 * The licences screen's Android half (OSS-1): every Maven library in the app with the licence
 * its POM (or a parent POM) declares, as SPDX ids, and the typeface. The Rust half is the
 * bindings module's rust.json.
 */
abstract class AndroidLicencesTask : DefaultTask() {
    /** "group:name:version" to its licence, an SPDX expression. */
    @get:Input abstract val libraries: MapProperty<String, String>

    @get:InputDirectory
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val standardTexts: DirectoryProperty

    @get:InputDirectory
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val font: DirectoryProperty

    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val texts = mutableListOf<String>()

        fun textIndex(text: String): Int = texts.indexOf(text).takeIf { it >= 0 } ?: texts.size.also { texts += text }
        val entries =
            libraries.get().entries.sortedBy { it.key }.map { (coordinates, licence) ->
                val (group, name, version) = coordinates.split(":")
                // The texts there are for the licences named: a POM declaring two offers either.
                val found =
                    licence.split(" OR ").mapNotNull { id ->
                        standardTexts
                            .get()
                            .asFile
                            .resolve("$id.txt")
                            .takeIf { it.isFile }
                            ?.readText()
                            ?.trimEnd()
                    }
                if (found.isEmpty()) throw GradleException("$coordinates ($licence): add its licence text to third_party/spdx")
                mapOf("name" to "$group:$name", "version" to version, "licence" to licence, "texts" to found.map(::textIndex))
            }
        val dir = font.get().asFile
        val selawik =
            mapOf(
                "name" to "Selawik",
                "version" to dir.resolve("VERSION").readText().trim(),
                "licence" to "OFL-1.1",
                "texts" to listOf(textIndex(dir.resolve("LICENSE.txt").readText().trimEnd())),
                "kind" to "font",
            )
        val out = outputDir.get().asFile.resolve("licences")
        out.deleteRecursively()
        out.mkdirs()
        out
            .resolve(
                "android.json",
            ).writeText(groovy.json.JsonOutput.toJson(mapOf("libraries" to listOf(selawik) + entries, "texts" to texts)))
    }
}

/** A module's POM, from the repositories the build already resolves from (and their cache). */
fun pom(
    group: String,
    name: String,
    version: String,
): File =
    dependencies
        .createArtifactResolutionQuery()
        .forModule(group, name, version)
        .withArtifacts(MavenModule::class.java, MavenPomArtifact::class.java)
        .execute()
        .resolvedComponents
        .flatMap { it.getArtifacts(MavenPomArtifact::class.java) }
        .filterIsInstance<ResolvedArtifactResult>()
        .firstOrNull()
        ?.file ?: throw GradleException("no POM for $group:$name:$version")

fun Element.child(tag: String): Element? =
    (0 until childNodes.length).map { childNodes.item(it) }.filterIsInstance<Element>().firstOrNull { it.tagName == tag }

/** A module's licence as an SPDX expression, from its POM or the nearest parent that has one. */
fun pomLicence(
    group: String,
    name: String,
    version: String,
): String {
    val root =
        DocumentBuilderFactory
            .newInstance()
            .apply {
                // POMs come from the network: no DOCTYPE, so no external entities.
                setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
                isExpandEntityReferences = false
            }.newDocumentBuilder()
            .parse(pom(group, name, version))
            .documentElement
    val names =
        root
            .child("licenses")
            ?.let { list ->
                (0 until list.childNodes.length).map { list.childNodes.item(it) }.filterIsInstance<Element>().map { licence ->
                    val title =
                        licence
                            .child("name")
                            ?.textContent
                            ?.trim()
                            .orEmpty()
                    when {
                        Regex("[A-Za-z0-9.+-]+").matches(title) -> title // already an SPDX id
                        title.contains("Apache", ignoreCase = true) && title.contains("2.0") -> "Apache-2.0"
                        else -> throw GradleException("$group:$name:$version: licence \"$title\" isn't known here; add it")
                    }
                }
            }.orEmpty()
    if (names.isNotEmpty()) return names.joinToString(" OR ") // Maven: any one of them
    val parent = root.child("parent") ?: throw GradleException("$group:$name:$version declares no licence")
    return pomLicence(
        parent
            .child("groupId")
            ?.textContent
            ?.trim()
            .orEmpty(),
        parent
            .child("artifactId")
            ?.textContent
            ?.trim()
            .orEmpty(),
        parent
            .child("version")
            ?.textContent
            ?.trim()
            .orEmpty(),
    )
}

val androidLicences =
    tasks.register<AndroidLicencesTask>("androidLicences") {
        // Both flavours have the same libraries.
        libraries.set(
            configurations
                .named("standardReleaseRuntimeClasspath")
                .flatMap { it.incoming.resolutionResult.rootComponent }
                .map { root ->
                    val seen = mutableSetOf<ModuleComponentIdentifier>()

                    fun walk(component: org.gradle.api.artifacts.result.ResolvedComponentResult) {
                        for (dependency in component.dependencies) {
                            if (dependency !is org.gradle.api.artifacts.result.ResolvedDependencyResult) continue
                            val next = dependency.selected
                            val id = next.id
                            if (id is ModuleComponentIdentifier && !seen.add(id)) continue
                            walk(next)
                        }
                    }
                    walk(root)
                    seen.associate { "${it.group}:${it.module}:${it.version}" to pomLicence(it.group, it.module, it.version) }
                },
        )
        standardTexts.set(layout.projectDirectory.dir("../third_party/spdx"))
        font.set(layout.projectDirectory.dir("third_party/selawik"))
        outputDir.set(layout.buildDirectory.dir("generated/licences"))
    }

androidComponents {
    onVariants { variant ->
        variant.sources.assets?.addGeneratedSourceDirectory(androidLicences, AndroidLicencesTask::outputDir)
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
