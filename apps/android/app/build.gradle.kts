import javax.inject.Inject
plugins {
    id("com.android.application") version "9.3.1"
    id("org.jetbrains.kotlin.plugin.compose") version "2.4.10"
}

val androidApi = 33
val nativeAbis = listOf("arm64-v8a", "x86_64")
val nativeNdkVersion = "28.2.13676358"

android {
    namespace = "com.marspot.remote"
    compileSdk = 37
    ndkVersion = nativeNdkVersion

    defaultConfig {
        applicationId = "com.marspot.remote"
        minSdk = androidApi
        targetSdk = 37
        versionCode = 1
        versionName = "0.1.0"
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        ndk.abiFilters += nativeAbis
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlin {
        compilerOptions {
            jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
            allWarningsAsErrors.set(true)
        }
    }

    buildFeatures.compose = true
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.08.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.0")

    testImplementation("junit:junit:4.13.2")
    // Android's own org.json, which the app uses, is only stubs that throw in local unit tests
    testImplementation("org.json:json:20250517")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    androidTestImplementation("androidx.test:runner:1.7.0")
}

abstract class BuildNativeLibraries : DefaultTask() {
    @get:InputFiles
    abstract val sourceFiles: ConfigurableFileCollection

    @get:Internal
    abstract val ndkDirectory: DirectoryProperty

    @get:Input
    abstract val ndkVersion: Property<String>

    @get:Input
    abstract val apiLevel: Property<Int>

    @get:Input
    abstract val abis: ListProperty<String>

    @get:Internal
    abstract val repository: DirectoryProperty

    @get:OutputDirectory
    abstract val libraries: DirectoryProperty

    @get:LocalState
    abstract val cargoTarget: DirectoryProperty

    @get:Inject
    abstract val execOperations: org.gradle.process.ExecOperations

    @TaskAction
    fun build() {
        val root = repository.get().asFile
        execOperations.exec {
            workingDir(root)
            commandLine(
                listOf(
                    "bash", root.resolve("apps/android/bin/build-native.sh").absolutePath,
                    ndkDirectory.get().asFile.absolutePath, apiLevel.get().toString(),
                    cargoTarget.get().asFile.absolutePath, libraries.get().asFile.absolutePath,
                ) + abis.get(),
            )
        }
    }
}

val root = rootProject.layout.projectDirectory.dir("../..")
val buildNativeLibraries = tasks.register<BuildNativeLibraries>("buildNativeLibraries") {
    repository.set(root)
    sourceFiles.from(
        root.file("Cargo.toml"), root.file("Cargo.lock"), root.file(".cargo/config.toml"),
        root.dir("crates/marspot-remote-client"),
        root.dir("crates/marspot-remote-proto"),
        root.dir("crates/marspot-json"),
        root.file("apps/android/bin/build-native.sh"),
        layout.projectDirectory.dir("src/main/cpp"),
    )
    ndkDirectory.set(androidComponents.sdkComponents.sdkDirectory.map { it.dir("ndk/$nativeNdkVersion") })
    ndkVersion.set(nativeNdkVersion)
    apiLevel.set(androidApi)
    abis.set(nativeAbis)
    libraries.set(layout.buildDirectory.dir("generated/marspot/jniLibs"))
    cargoTarget.set(layout.buildDirectory.dir("cargo"))
}

androidComponents.onVariants { variant ->
    variant.sources.jniLibs?.addGeneratedSourceDirectory(buildNativeLibraries, BuildNativeLibraries::libraries)
}
