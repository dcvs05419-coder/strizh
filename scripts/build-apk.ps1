# Builds the Rust library and the debug APK. Run from any directory.
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$jni = Join-Path $repo 'android\app\src\main\jniLibs'

if (-not (Test-Path (Join-Path $jni 'arm64-v8a\libtdjson.so'))) {
    throw "libtdjson.so is missing in $jni\arm64-v8a, see README.md"
}
$env:TDJSON_LIB_DIR = $jni

Push-Location $repo
try {
    cargo ndk -t arm64-v8a -o $jni build --release -p app
    if ($LASTEXITCODE -ne 0) { throw 'cargo ndk failed' }
} finally {
    Pop-Location
}

Push-Location (Join-Path $repo 'android')
try {
    if (-not (Test-Path '.\gradlew.bat')) {
        throw 'Gradle wrapper is missing, see README.md'
    }
    .\gradlew.bat assembleDebug
    if ($LASTEXITCODE -ne 0) { throw 'gradle failed' }
} finally {
    Pop-Location
}
Write-Host 'APK: android\app\build\outputs\apk\debug\app-debug.apk'
