// SPDX-License-Identifier: MIT
// Builds the Rust library with cargo-ndk and generates its Kotlin bindings with UniFFI.
// Nothing generated is committed.

import org.gradle.process.ExecOperations
import java.io.ByteArrayOutputStream
import javax.inject.Inject

plugins {
    alias(libs.plugins.android.library)
    alias(libs.plugins.ktlint)
}

val rustRoot: Directory = layout.projectDirectory.dir("../../rust")

// Every input that changes the native library or its bindings.
val rustSources =
    files(
        rustRoot.dir("crates").asFileTree.matching { exclude("**/target/**") },
        rustRoot.file("Cargo.toml"),
        rustRoot.file("Cargo.lock"),
        rustRoot.file("rust-toolchain.toml"),
    )

// rustup's default bin dir, appended to PATH: IDE-launched Gradle daemons often lack it.
val cargoBin = "${System.getProperty("user.home")}/.cargo/bin"

fun pathWithCargo(): String = listOfNotNull(System.getenv("PATH"), cargoBin).joinToString(":")

// Gradle resolves an executable with its own PATH, not the child's, so find cargo here.
fun cargoExecutable(): String =
    pathWithCargo()
        .split(":")
        .map { File(it, "cargo") }
        .firstOrNull { it.canExecute() }
        ?.path ?: "cargo"

abstract class CargoNdkTask : DefaultTask() {
    companion object {
        // Android ABI → Rust target triple (what cc reads in CFLAGS_<triple>).
        val ABI_TRIPLES =
            mapOf(
                "arm64-v8a" to "aarch64-linux-android",
                "armeabi-v7a" to "armv7-linux-androideabi",
                "x86_64" to "x86_64-linux-android",
            )
    }

    @get:Inject abstract val exec: ExecOperations

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Input abstract val abis: ListProperty<String>

    @get:Input abstract val minSdk: Property<Int>

    /** An input so that changing `ndkVersion` rebuilds the libraries. */
    @get:Input abstract val ndkVersion: Property<String>

    @get:Internal abstract val rustDir: DirectoryProperty

    @get:Internal abstract val ndkDir: DirectoryProperty

    @get:Internal abstract val cargo: Property<String>

    @get:Internal abstract val searchPath: Property<String>

    @get:Internal abstract val cargoHome: Property<String>

    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun build() {
        val out = outputDir.get().asFile
        out.deleteRecursively()
        // Reproducible output: map machine-specific paths (crate registry, checkout, NDK)
        // to fixed names, for Rust panic locations and C/C++ __FILE__ strings alike.
        val ndk = ndkDir.get().asFile.path
        val maps =
            mapOf(cargoHome.get() to "/cargo", rustDir.get().asFile.path to "/groovist", ndk to "/ndk")
        // Shell-quoted (with CC_SHELL_ESCAPED_FLAGS) so paths containing spaces stay one flag.
        val ccFlags =
            maps.entries.joinToString(" ") { (from, to) ->
                "'" + "-ffile-prefix-map=$from=$to".replace("'", "'\\''") + "'"
            }
        exec.exec {
            workingDir = rustDir.get().asFile
            environment("ANDROID_NDK_HOME", ndk)
            environment("PATH", searchPath.get())
            // Replaces any RUSTFLAGS or cargo-config rustflags for this build.
            environment(
                "CARGO_ENCODED_RUSTFLAGS",
                maps.entries.joinToString("\u001f") { (from, to) -> "--remap-path-prefix=$from=$to" },
            )
            // Per-target keys only: plain CFLAGS would also reach host-side C builds, where
            // cargo-ndk adds the Android --target flag to it.
            environment("CC_SHELL_ESCAPED_FLAGS", "1")
            for (triple in abis.get().map(ABI_TRIPLES::getValue)) {
                environment("CFLAGS_$triple", ccFlags)
                environment("CXXFLAGS_$triple", ccFlags)
            }
            commandLine(
                listOf(cargo.get(), "ndk", "--platform", minSdk.get().toString()) +
                    abis.get().flatMap { listOf("-t", it) } +
                    listOf("-o", out.path, "build", "-p", "groovist-ffi", "--lib", "--release", "--locked"),
            )
        }
    }
}

abstract class UniffiBindgenTask : DefaultTask() {
    @get:Inject abstract val exec: ExecOperations

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:Internal abstract val rustDir: DirectoryProperty

    @get:Internal abstract val searchPath: Property<String>

    @get:Internal abstract val cargo: Property<String>

    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    @TaskAction
    fun generate() {
        val rust = rustDir.get().asFile
        val out = outputDir.get().asFile
        out.deleteRecursively()
        val hostLib = if (System.getProperty("os.name").startsWith("Mac")) "libgroovist_ffi.dylib" else "libgroovist_ffi.so"
        // Explicit, so CARGO_TARGET_DIR or a cargo config can't move the outputs we read.
        val targetDir = rust.resolve("target")
        // One host (debug) build gives both the library to read and the generator binary.
        exec.exec {
            workingDir = rust
            environment("PATH", searchPath.get())
            commandLine(
                cargo.get(),
                "build",
                "-p",
                "groovist-ffi",
                "--features",
                "bindgen",
                "--locked",
                "--target-dir",
                targetDir.path,
            )
        }
        exec.exec {
            workingDir = rust
            environment("PATH", searchPath.get()) // the generator runs `cargo metadata`
            commandLine(
                targetDir.resolve("debug/uniffi-bindgen").path,
                "generate",
                "--library",
                targetDir.resolve("debug/$hostLib").path,
                "--language",
                "kotlin",
                "--no-format",
                "--out-dir",
                out.path,
            )
        }
    }
}

/**
 * The licences screen's Rust half (OSS-1): every crate libgroovist_ffi.so is built from, with
 * its licence and the licence files it ships, as assets/licences/rust.json. A crate without
 * one gets the files vendored for it in `crateTexts` (upstream's, from its repository), else
 * the standard text of each licence it names that `standardTexts` has; a text still holding
 * a template's placeholders fails the build. The Rust standard library, linked in too but not
 * a crate cargo lists, comes first, with the toolchain's version and `crateTexts`/rust-std.
 */
abstract class RustLicencesTask : DefaultTask() {
    @get:Inject abstract val exec: ExecOperations

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    @get:InputDirectory
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val standardTexts: DirectoryProperty

    @get:InputDirectory
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val crateTexts: DirectoryProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val toolchain: RegularFileProperty

    @get:Input abstract val triples: ListProperty<String>

    @get:Internal abstract val rustDir: DirectoryProperty

    @get:Internal abstract val searchPath: Property<String>

    @get:Internal abstract val cargo: Property<String>

    @get:OutputDirectory abstract val outputDir: DirectoryProperty

    private fun cargo(vararg args: String): String {
        val out = ByteArrayOutputStream()
        exec.exec {
            workingDir = rustDir.get().asFile
            environment("PATH", searchPath.get())
            commandLine(listOf(cargo.get()) + args)
            standardOutput = out
        }
        return out.toString(Charsets.UTF_8)
    }

    @TaskAction
    fun generate() {
        // Normal edges without proc macros: what's linked into the library on each ABI, not
        // what only runs while building it.
        val linked =
            triples
                .get()
                .flatMap { triple ->
                    cargo(
                        "tree",
                        "-p",
                        "groovist-ffi",
                        "--target",
                        triple,
                        "-e",
                        "normal,no-proc-macro",
                        "--prefix",
                        "none",
                        "-f",
                        "{p}",
                        "--locked",
                    ).lines()
                }.filter { it.isNotBlank() }
                .map { line -> line.split(" ").let { it[0] to it[1].removePrefix("v") } }
                .toSet()
        // Only these targets' packages: cargo needn't fetch other platforms' crates for it.
        val metadata =
            cargo(
                *(
                    listOf(
                        "metadata",
                        "--format-version",
                        "1",
                        "--locked",
                    ) + triples.get().flatMap { listOf("--filter-platform", it) }
                ).toTypedArray(),
            )

        @Suppress("UNCHECKED_CAST")
        val packages = (groovy.json.JsonSlurper().parseText(metadata) as Map<String, Any?>)["packages"] as List<Map<String, Any?>>
        val texts = mutableListOf<String>()

        fun textIndex(text: String): Int = texts.indexOf(text).takeIf { it >= 0 } ?: texts.size.also { texts += text }
        val licenceFile = Regex("(?i)^(licen[cs]e|copying|copyright|notice|unlicense)([-_.].*)?$")
        val crates =
            packages
                .filter { (it["name"] as String) to (it["version"] as String) in linked }
                .sortedWith(compareBy({ it["name"] as String }, { it["version"] as String }))
                .map { pkg ->
                    val name = pkg["name"] as String
                    val licence =
                        pkg["license"] as String?
                            ?: throw GradleException("crate $name names no licence: list it by hand or drop it")
                    var dir: File? = File(pkg["manifest_path"] as String).parentFile
                    var files = emptyList<File>()
                    while (dir != null) {
                        files =
                            dir
                                .listFiles()
                                .orEmpty()
                                .filter { it.isFile && licenceFile.matches(it.name) }
                                .sortedBy { it.name }
                        // A crate in this repository has its licence at the top of it.
                        if (files.isNotEmpty() || pkg["source"] != null || File(dir, ".git").exists()) break
                        dir = dir.parentFile
                    }
                    val found = files.ifEmpty { vendored(name) }.map { it.readText().trimEnd() }.ifEmpty { standardTexts(licence) }
                    if (found.isEmpty()) throw GradleException("crate $name ($licence) has no licence file and no standard text here")
                    checked(name, found)
                    mapOf("name" to name, "version" to pkg["version"], "licence" to licence, "texts" to found.map(::textIndex))
                }
        val out = outputDir.get().asFile.resolve("licences")
        out.deleteRecursively()
        out.mkdirs()
        val channel =
            Regex("""channel\s*=\s*"([^"]+)"""").find(toolchain.get().asFile.readText())?.groupValues?.get(1)
                ?: throw GradleException("rust-toolchain.toml names no channel")
        val std = vendored("rust-std").map { it.readText().trimEnd() }
        if (std.isEmpty()) throw GradleException("the Rust standard library's licence files aren't in ${crateTexts.get()}")
        val rust =
            mapOf(
                "name" to "Rust standard library",
                "version" to channel,
                "licence" to "MIT OR Apache-2.0",
                "texts" to std.map(::textIndex),
            )
        out.resolve("rust.json").writeText(groovy.json.JsonOutput.toJson(mapOf("libraries" to listOf(rust) + crates, "texts" to texts)))
    }

    /** The licence files vendored for a crate that ships none. */
    private fun vendored(name: String): List<File> =
        crateTexts
            .get()
            .asFile
            .resolve(name)
            .listFiles()
            .orEmpty()
            .filter { it.isFile }
            .sortedBy { it.name }

    /** Fails on a template's unfilled copyright line, as the standard MIT text has. */
    private fun checked(
        name: String,
        found: List<String>,
    ) {
        val placeholder = Regex("<year>|<copyright holders?>|\\[yyyy]|\\[name of copyright owner]", RegexOption.IGNORE_CASE)
        // Apache-2.0's appendix shows its placeholders as how-to, after "END OF TERMS".
        val bad = found.any { text -> placeholder.containsMatchIn(text.substringBefore("END OF TERMS AND CONDITIONS")) }
        if (bad) throw GradleException("crate $name's licence text is a template: vendor upstream's in third_party/crate-licences")
    }

    /** The standard texts of the licences an SPDX expression names, those there are. */
    private fun standardTexts(expression: String): List<String> =
        expression
            .split(' ', '/', '(', ')')
            .filter { it.isNotEmpty() && it !in setOf("OR", "AND", "WITH") }
            .distinct()
            .mapNotNull { id ->
                standardTexts
                    .get()
                    .asFile
                    .resolve("$id.txt")
                    .takeIf { it.isFile }
                    ?.readText()
                    ?.trimEnd()
            }
}

val cargoNdk =
    tasks.register<CargoNdkTask>("cargoNdk") {
        sources.from(rustSources)
        abis.set(listOf("arm64-v8a", "armeabi-v7a", "x86_64"))
        minSdk.set(31)
        rustDir.set(rustRoot)
        ndkVersion.set(android.ndkVersion)
        ndkDir.set(androidComponents.sdkComponents.ndkDirectory)
        searchPath.set(pathWithCargo())
        cargo.set(cargoExecutable())
        cargoHome.set(System.getenv("CARGO_HOME") ?: "${System.getProperty("user.home")}/.cargo")
        outputDir.set(layout.buildDirectory.dir("generated/rustJniLibs"))
    }

val uniffiBindgen =
    tasks.register<UniffiBindgenTask>("uniffiBindgen") {
        sources.from(rustSources)
        rustDir.set(rustRoot)
        searchPath.set(pathWithCargo())
        cargo.set(cargoExecutable())
        outputDir.set(layout.buildDirectory.dir("generated/uniffi"))
    }

val rustLicences =
    tasks.register<RustLicencesTask>("rustLicences") {
        sources.from(rustSources)
        standardTexts.set(layout.projectDirectory.dir("../third_party/spdx"))
        crateTexts.set(layout.projectDirectory.dir("../third_party/crate-licences"))
        toolchain.set(rustRoot.file("rust-toolchain.toml"))
        triples.set(CargoNdkTask.ABI_TRIPLES.values.toList())
        rustDir.set(rustRoot)
        searchPath.set(pathWithCargo())
        cargo.set(cargoExecutable())
        outputDir.set(layout.buildDirectory.dir("generated/licences"))
    }

android {
    namespace = "io.github.groovist.app.core"
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }
    ndkVersion = "30.0.16248370"

    defaultConfig {
        minSdk = 31
        consumerProguardFiles("consumer-rules.pro")
    }

    lint {
        warningsAsErrors = true
        abortOnError = true
        // "A newer version exists" checks ask the network: they fail an unchanged tree
        // whenever something upstream releases. Updates are their own changes.
        disable += setOf("NewerVersionAvailable", "AndroidGradlePluginVersion", "GradleDependency")
    }
}

androidComponents {
    onVariants { variant ->
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoNdk, CargoNdkTask::outputDir)
        variant.sources.kotlin?.addGeneratedSourceDirectory(uniffiBindgen, UniffiBindgenTask::outputDir)
        variant.sources.assets?.addGeneratedSourceDirectory(rustLicences, RustLicencesTask::outputDir)
    }
}

ktlint {
    filter {
        exclude { it.file.path.contains("/build/") }
    }
}

dependencies {
    implementation(libs.jna) { artifact { type = "aar" } }
}
