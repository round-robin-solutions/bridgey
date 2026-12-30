import java.util.Properties
import com.android.build.api.variant.HostTestBuilder

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

// Round Robin edition: the signing env file uses ANDROID_* names; upstream CI uses BRIDGEY_ANDROID_*.
val releaseStoreFile = System.getenv("BRIDGEY_ANDROID_KEYSTORE")
val releaseStorePassword = System.getenv("BRIDGEY_ANDROID_STORE_PASSWORD") ?: System.getenv("ANDROID_STORE_PASSWORD")
val releaseKeyAlias = System.getenv("BRIDGEY_ANDROID_KEY_ALIAS") ?: System.getenv("ANDROID_KEY_ALIAS")
val releaseKeyPassword = System.getenv("BRIDGEY_ANDROID_KEY_PASSWORD") ?: System.getenv("ANDROID_KEY_PASSWORD")

// One release key per app on every public channel (GitHub releases, update feeds, Play App Signing).
// Two more builds use their own, separately named env so the keys cannot be swapped by accident:
//  - "play": Google Play AAB, signed with the Play UPLOAD key (BRIDGEY_PLAY_UPLOAD_*); Play re-signs it
//    with the release key. No self-updater, no install permissions, no SMS.
//  - "qa": test/QA builds (minified like release), signed with the TEST key (BRIDGEY_TEST_*). Never published.
fun signingEnv(prefix: String): List<String>? =
    listOf("KEYSTORE", "STORE_PASSWORD", "KEY_ALIAS", "KEY_PASSWORD").map { System.getenv("${prefix}_$it") ?: return null }
val playSigning = signingEnv("BRIDGEY_PLAY_UPLOAD")
val testSigning = signingEnv("BRIDGEY_TEST")

// Edition settings (app id, update feed) live in rr-edition.properties at the repository root.
val edition = Properties().apply {
    rootProject.projectDir.parentFile.resolve("rr-edition.properties").inputStream().use { load(it) }
}
fun editionValue(key: String): String = requireNotNull(edition.getProperty(key)) { "rr-edition.properties is missing $key" }
// Release builds get BRIDGEY_VERSION_NAME/BRIDGEY_BUILD_NUMBER from scripts/rr; local builds use a dev version.
val editionVersionName = System.getenv("BRIDGEY_VERSION_NAME") ?: "${editionValue("EDITION_NEXT_VERSION")}-dev"
val editionVersionCode = System.getenv("BRIDGEY_BUILD_NUMBER")?.toInt() ?: 1
// Stable releases are "x.y.z" (1.0.0); betas, nightlies and local builds are lab builds. Only lab builds
// show the hidden Code reader test. SMS access itself is in every build since Text messages (off by
// default, asked for only when it is turned on).
val isStableBuild = Regex("""^\d+\.\d+\.\d+$""").matches(editionVersionName)
// Store builds (the "play" build type) get plain numbers: 1.0.0-beta.3 is 1.0.0 on Google Play, with the same
// build number as versionCode (docs/rr-edition.md, "Store versions").
val editionStoreVersionName = Regex("""^\d+\.\d+\.\d+""").find(editionVersionName)?.value ?: editionVersionName

android {
    namespace = "dev.bridgey.android"
    compileSdk = 36

    defaultConfig {
        applicationId = editionValue("EDITION_APP_ID")
        minSdk = 26
        targetSdk = 36
        versionCode = editionVersionCode
        versionName = editionVersionName
        // Performance test: the official BLAKE3 C code through JNI (NEON on arm64).
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
        buildConfigField("String", "UPDATE_FEED_BASE_URL", "\"${editionValue("UPDATE_FEED_BASE_URL")}\"")
        buildConfigField("String", "UPDATE_ASSET_URL_PREFIX", "\"${editionValue("UPDATE_ASSET_URL_PREFIX")}\"")
        // About: the upstream Bridgey release this edition is built on.
        buildConfigField("String", "UPSTREAM_BASE", "\"${editionValue("EDITION_UPSTREAM_BASE")}\"")
        // Codes from messages: the relay the Code reader test may use (the Mac reads codes in the app).
        buildConfigField("String", "OTP_PROXY_URL", "\"${edition.getProperty("OTP_PROXY_URL").orEmpty()}\"")
        buildConfigField("boolean", "CODE_TEST_AVAILABLE", (!isStableBuild).toString())
        // Connect anywhere: the control service. Empty means routes over learned addresses only.
        buildConfigField("String", "CONNECT_CONTROL_URL", "\"${edition.getProperty("CONNECT_CONTROL_URL").orEmpty()}\"")
        // Optional accounts and Continue with Tailscale: at 0 this build has none of it (BuildGates.accounts).
        val accountsEnabled = editionValue("ACCOUNTS_ENABLED").trim() == "1"
        buildConfigField("boolean", "ACCOUNTS_ENABLED", accountsEnabled.toString())
        manifestPlaceholders["accountsEnabled"] = accountsEnabled
        // The sign-in and box services. Empty: Google and email are hidden, Tailscale still works.
        buildConfigField("String", "ACCOUNTS_SIGN_IN_URL", "\"${edition.getProperty("ACCOUNTS_SIGN_IN_URL").orEmpty()}\"")
        buildConfigField("String", "ACCOUNTS_BOX_URL", "\"${edition.getProperty("ACCOUNTS_BOX_URL").orEmpty()}\"")
        // Text messages (READ_SMS/SEND_SMS). Off only in the Play build.
        buildConfigField("boolean", "SMS_AVAILABLE", "true")
        // Calls window: contact search (READ_CONTACTS) and recent calls (READ_CALL_LOG). Off only in the Play build.
        buildConfigField("boolean", "CONTACTS_AVAILABLE", "true")
        buildConfigField("boolean", "CALL_LOG_AVAILABLE", "true")
        buildConfigField("boolean", "PHONE_CONTROL_AVAILABLE", "true")
    }

    signingConfigs {
        if (releaseStoreFile != null && releaseStorePassword != null && releaseKeyAlias != null && releaseKeyPassword != null) {
            create("release") {
                storeFile = file(releaseStoreFile)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
        playSigning?.let { (store, storePw, alias, keyPw) ->
            create("playUpload") { storeFile = file(store); storePassword = storePw; keyAlias = alias; keyPassword = keyPw }
        }
        testSigning?.let { (store, storePw, alias, keyPw) ->
            create("test") { storeFile = file(store); storePassword = storePw; keyAlias = alias; keyPassword = keyPw }
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release")
        }
        // Google Play: no self-update (Play updates the app), no SMS, no Code reader test, and the Calls
        // window without contacts or the call log (keypad and SIM choice only).
        // src/play/AndroidManifest.xml removes the matching permissions.
        create("play") {
            initWith(getByName("release"))
            matchingFallbacks += listOf("release")
            signingConfig = signingConfigs.findByName("playUpload")
            buildConfigField("String", "UPDATE_FEED_BASE_URL", "\"\"")
            buildConfigField("String", "UPDATE_ASSET_URL_PREFIX", "\"\"")
            buildConfigField("boolean", "SMS_AVAILABLE", "false")
            buildConfigField("boolean", "CODE_TEST_AVAILABLE", "false")
            buildConfigField("boolean", "CONTACTS_AVAILABLE", "false")
            buildConfigField("boolean", "CALL_LOG_AVAILABLE", "false")
            // No accessibility service in the Play build (its policy needs a separate declaration).
            buildConfigField("boolean", "PHONE_CONTROL_AVAILABLE", "false")
        }
        create("qa") {
            initWith(getByName("release"))
            matchingFallbacks += listOf("release")
            signingConfig = signingConfigs.findByName("test")
        }
        // Stress tests (scripts/rr/stress-android.sh, docs/testing-stress.md): minified like release, its own app ID so it
        // installs beside any other Bridgey, the local debug key, no update feed, no relays, and the control receiver in
        // src/stress/ that a test runner drives with `adb shell am broadcast` (the sender needs DUMP). Never published.
        create("stress") {
            initWith(getByName("release"))
            matchingFallbacks += listOf("release")
            applicationIdSuffix = ".stress"
            versionNameSuffix = "-stress"
            signingConfig = signingConfigs.getByName("debug")
            buildConfigField("String", "UPDATE_FEED_BASE_URL", "\"\"")
            buildConfigField("String", "UPDATE_ASSET_URL_PREFIX", "\"\"")
            buildConfigField("String", "OTP_PROXY_URL", "\"\"")
            buildConfigField("String", "CONNECT_CONTROL_URL", "\"\"")
            buildConfigField("String", "ACCOUNTS_SIGN_IN_URL", "\"\"")
            buildConfigField("String", "ACCOUNTS_BOX_URL", "\"\"")
        }
    }

    externalNativeBuild {
        cmake {
            path = file("src/main/cpp/CMakeLists.txt")
            version = "3.22.1"
        }
    }
    ndkVersion = "27.1.12297006"

    buildFeatures {
        compose = true
        buildConfig = true
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    // Robolectric screenshot tests read the app's fonts, strings and drawables.
    testOptions.unitTests.isIncludeAndroidResources = true
}

// Each Robolectric test starts the whole app and its threads outlive it. In Gradle's default 512 MB one process ran out
// after about 2,200 tests: more room, and a fresh process now and then.
tasks.withType<Test>().configureEach {
    maxHeapSize = "2g"
    setForkEvery(150)
}

kotlin {
    compilerOptions {
        jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17)
    }
}

dependencies {
    implementation(project(":core:discovery"))
    implementation("androidx.activity:activity-compose:1.13.0")
    implementation("androidx.compose.material3:material3:1.3.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.8.7")
    // Phone camera to Mac: the full-screen camera (preview and one photo).
    implementation("androidx.camera:camera-camera2:1.4.2")
    implementation("androidx.camera:camera-lifecycle:1.4.2")
    implementation("androidx.camera:camera-view:1.4.2")
    // Pair a device away from this network: reads the QR code bridgey pair shows (ZXing core, Apache 2.0).
    implementation("com.google.zxing:core:3.5.3")
    // Home-screen widget (Mac actions): Glance, Compose-style RemoteViews.
    implementation("androidx.glance:glance-appwidget:1.1.1")
    // Glance brings WorkManager 2.7.1 with Room 2.2.5, whose keep rules predate R8 full mode: the
    // minified release then cannot create WorkDatabase and crashes at startup. Pin a current WorkManager.
    implementation("androidx.work:work-runtime-ktx:2.11.0")
    testImplementation("junit:junit:4.13.2")
    // Controlled scheduling for notification-routing races; match core:discovery's coroutine runtime.
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.11.0")
    // Real org.json for JVM unit tests of the update feed parser (android.jar only has stubs).
    testImplementation("org.json:json:20240303")
    // Test only: JVM screenshots of the Stream screens (nothing here ships in the APK).
    testImplementation("org.robolectric:robolectric:4.17")
    testImplementation("io.github.takahirom.roborazzi:roborazzi:1.77.0")
    testImplementation("io.github.takahirom.roborazzi:roborazzi-compose:1.77.0")
    // Test only: Google's Accessibility Test Framework, run on the rendered screens (ui/AccessibilityChecksTest).
    testImplementation("com.google.android.apps.common.testing.accessibility.framework:accessibility-test-framework:4.1.1")
    testImplementation("androidx.test:core-ktx:1.7.0")
    testImplementation("androidx.test.ext:junit-ktx:1.3.0")
}

tasks.withType<org.gradle.api.tasks.testing.Test>().configureEach {
    systemProperty("bridgey.repoRoot", rootProject.projectDir.parentFile.absolutePath)
    // Protocol fuzz tests: -Pfuzz=<cases per property> (or BRIDGEY_FUZZ_ITERATIONS) for long runs, -Pfuzz.seed to replay.
    (project.findProperty("fuzz") as String?)?.let { systemProperty("bridgey.fuzzIterations", it) }
    (project.findProperty("fuzz.seed") as String?)?.let { systemProperty("bridgey.fuzzSeed", it) }
    // Transfer ceiling bench (FastTransferCeilingBench): -Pbench=1, optionally -Pbench.mb=<file size in MB>.
    (project.findProperty("bench") as String?)?.let { systemProperty("bridgey.bench", it) }
    (project.findProperty("bench.mb") as String?)?.let { systemProperty("bridgey.benchMb", it) }
    System.getenv("BRIDGEY_FUZZ_ITERATIONS")?.let { environment("BRIDGEY_FUZZ_ITERATIONS", it) }
    systemProperty("robolectric.pixelCopyRenderMode", "hardware")
    // ./gradlew :app:testDebugUnitTest -Pscreenshots=<dir> writes the screen PNGs to <dir>.
    (project.findProperty("screenshots") as String?)?.let {
        systemProperty("roborazzi.test.record", "true")
        systemProperty("bridgey.screenshots", it)
    }
}

// Connect anywhere: the Rust core (rust/core) as libbridgey_connect.so for arm64-v8a and x86_64,
// built with cargo-ndk (`cargo install cargo-ndk`; targets aarch64-linux-android and
// x86_64-linux-android). Without it, pass -Pbridgey.connectCore=skip: the app still builds and
// Settings says Connect away from home is not available in this build.
val connectCoreSkip = (findProperty("bridgey.connectCore") as String?) == "skip"
val connectRustDir: File = rootProject.projectDir.parentFile.resolve("rust")
val connectJniDir = layout.buildDirectory.dir("connectJniLibs")
val connectSdkDir = androidComponents.sdkComponents.sdkDirectory
val connectNdkVersion = android.ndkVersion
// The app's minSdk and the SDK's CMake (externalNativeBuild above).
val rustAndroidApi = "26"
val rustCmakeVersion = "3.22.1"
/** cargo-ndk in rust/ with the app's own NDK and the SDK's CMake (llama.cpp is built with it). */
fun Exec.rustForAndroid(vararg arguments: String) {
    onlyIf { !connectCoreSkip }
    val toolHome = File(System.getProperty("user.home"))
    val cargoHome = System.getenv("CARGO_HOME")?.takeIf { it.isNotBlank() }?.let(::File) ?: toolHome.resolve(".cargo")
    val rustupHome = System.getenv("RUSTUP_HOME")?.takeIf { it.isNotBlank() }?.let(::File) ?: toolHome.resolve(".rustup")
    val cargoBin = cargoHome.resolve("bin")
    val cargo = System.getenv("CARGO") ?: cargoBin.resolve("cargo").takeIf { it.exists() }?.path ?: "cargo"
    // A runner can isolate HOME while Java still identifies the preinstalled tool directory.
    // Keep Cargo and Rustup together, honoring explicit tool homes in both execution paths.
    val path = cargoBin.path + File.pathSeparator + (System.getenv("PATH") ?: "")
    val rustEnvironment = mapOf("CARGO_HOME" to cargoHome.path, "RUSTUP_HOME" to rustupHome.path, "PATH" to path)
    environment(rustEnvironment)
    workingDir = connectRustDir
    doFirst {
        val sdk = connectSdkDir.get().asFile
        val ndk = sdk.resolve("ndk/$connectNdkVersion").path
        environment("ANDROID_NDK_HOME", ndk)
        // The llama.cpp build script reads these two; without them it takes the newest NDK on the host.
        environment("ANDROID_NDK", ndk)
        environment("ANDROID_API_LEVEL", rustAndroidApi)
        environment("PATH", path + File.pathSeparator + sdk.resolve("cmake/$rustCmakeVersion/bin").path)
        // A host without the toolchain (a fresh CI runner) gets it here instead of failing the build:
        // rustup, the Android targets and cargo-ndk, from scripts/rr/rust-toolchain.sh.
        if (!cargoBin.resolve("cargo-ndk").exists()) {
            val setup = ProcessBuilder("sh", connectRustDir.resolveSibling("scripts/rr/rust-toolchain.sh").path, "android").inheritIO()
            setup.environment().putAll(rustEnvironment)
            setup.environment()["ANDROID_HOME"] = sdk.path
            check(setup.start().waitFor() == 0) { "scripts/rr/rust-toolchain.sh android failed" }
        }
    }
    commandLine(cargo, "ndk", *arguments)
}
val buildConnectCore by tasks.registering(Exec::class) {
    description = "Builds libbridgey_connect.so with cargo-ndk"
    rustForAndroid("-t", "arm64-v8a", "-t", "x86_64", "-o", connectJniDir.get().asFile.path, "build", "--release", "--locked", "-p", "bridgey-connect", "--lib")
    inputs.files(fileTree(connectRustDir) { include("Cargo.toml", "Cargo.lock", "core/**", "proto/**"); exclude("**/target/**") })
    // ACCOUNTS_ENABLED is built into the library too (rust/proto/build.rs).
    inputs.file(connectRustDir.resolveSibling("rr-edition.properties"))
    outputs.dir(connectJniDir)
}

// Codes read on the phone: the shared reader (rust/codes) as libbridgey_codes.so. Phones (arm64-v8a) get the rules and
// the model runner (llama.cpp, about 6 MB); x86_64, which is emulators and a few Chromebooks, gets the rules alone.
// -Pbridgey.codesModel=all builds the runner for x86_64 too, to try the model on an emulator there.
val codesModelEverywhere = (findProperty("bridgey.codesModel") as String?) == "all"
val codesJniDir = layout.buildDirectory.dir("codesJniLibs")
fun Exec.codesLibrary(abi: String, model: Boolean) {
    description = "Builds libbridgey_codes.so for $abi with cargo-ndk"
    val features = if (model) arrayOf("--features", "android") else emptyArray()
    val output = codesJniDir.get().dir(abi).asFile
    rustForAndroid("-t", abi, "--platform", rustAndroidApi, "-o", codesJniDir.get().asFile.path, "build", "--release", "--locked", "-p", "bridgey-codes", "--lib", *features)
    inputs.files(fileTree(connectRustDir) { include("Cargo.toml", "Cargo.lock", "codes/**"); exclude("**/target/**") })
    inputs.property("model", model)
    outputs.dir(output)
}
val buildCodesArm by tasks.registering(Exec::class) { codesLibrary("arm64-v8a", model = true) }
val buildCodesX86 by tasks.registering(Exec::class) { codesLibrary("x86_64", model = codesModelEverywhere) }
// Host tests are opt-in for these release-derived build types in AGP 9.
androidComponents.beforeVariants { variant ->
    if (variant.buildType in setOf("play", "qa")) {
        variant.hostTests.getValue(HostTestBuilder.UNIT_TEST_TYPE).enable = true
    }
}
androidComponents.onVariants { variant ->
    variant.sources.jniLibs?.addStaticSourceDirectory(connectJniDir.get().asFile.path)
    variant.sources.jniLibs?.addStaticSourceDirectory(codesJniDir.get().asFile.path)
    if (variant.buildType == "play") variant.outputs.forEach { it.versionName.set(editionStoreVersionName) }
}
tasks.matching { it.name.startsWith("merge") && it.name.endsWith("JniLibFolders") }.configureEach { dependsOn(buildConnectCore, buildCodesArm, buildCodesX86) }
