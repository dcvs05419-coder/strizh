# Стриж

Неофициальный клиент для Android, использует Telegram API. Не связан с Telegram.
Готово: этап 0 (запуск, версия TDLib) и этап 1 (вход: ключи API, телефон, код, пароль 2FA, выход).

## Что поставить на чистую Windows 11

1. Android Studio. В SDK Manager: Android SDK Platform 36, Build-Tools 36.0.0,
   Platform-Tools, CMake, **NDK r30 или новее** (с более старым Slint падает при старте).
2. Visual Studio Build Tools (C++): нужны для build-скриптов Rust на хосте.
3. Rust stable через rustup, затем:

       rustup target add aarch64-linux-android
       cargo install cargo-ndk

4. WSL2 с Ubuntu (только для сборки TDLib).

Переменные окружения Windows:

    ANDROID_HOME      = %LOCALAPPDATA%\Android\Sdk
    ANDROID_NDK_HOME  = %ANDROID_HOME%\ndk\<версия>
    ANDROID_NDK_ROOT  = то же, что ANDROID_NDK_HOME
    JAVA_HOME         = C:\Program Files\Android\Android Studio\jbr

## 1. TDLib (один раз, долго)

В WSL2:

    sudo apt update
    sudo apt install -y git build-essential default-jdk php perl gperf unzip wget
    cd /mnt/c/путь/к/strizh
    bash scripts/build-tdlib.sh ~/tdlib-build

Версия зафиксирована в скрипте: TDLib 1.8.70, коммит `c8828d5`.

## 2. Gradle wrapper (один раз)

Бинарного `gradle-wrapper.jar` в репозитории нет. Поставь Gradle 9.6.0
и выполни в папке `android`:

    gradle wrapper --gradle-version 9.6.0

## 3. APK

    powershell -ExecutionPolicy Bypass -File scripts\build-apk.ps1
    adb install -r android\app\build\outputs\apk\debug\app-debug.apk

На телефоне должна быть включена отладка по USB. Нужен Android 8.0+ на arm64.

Логи: `adb logcat -s strizh`

## Проверки

    cargo fmt --all --check
    cargo test -p tg-core
    $env:TDJSON_LIB_DIR = "$PWD\android\app\src\main\jniLibs"
    cargo ndk -t arm64-v8a clippy --workspace -- -D warnings

## Лицензия Slint

Используется Slint Royalty-free License 2.0: бесплатно для мобильных и десктопных
приложений при условии атрибуции. Виджет `AboutSlint` стоит на стартовом экране;
когда появится экран «О программе», его нужно держать там.

## Без компьютера: сборка в GitHub Actions

Файл `.github/workflows/apk.yml` собирает APK на серверах GitHub.
Запуск: любой push или вкладка Actions, workflow «APK», кнопка Run workflow.
Первый запуск долгий, потому что собирается TDLib; потом она берётся из кэша.
Готовый файл: открыть запуск, раздел Artifacts, `strizh-apk` (zip с APK внутри).

## Вход (этап 1)

При первом запуске приложение просит `api_id` и `api_hash` с my.telegram.org.
Они сохраняются в закрытой папке приложения на телефоне и в репозиторий не попадают.
Переключатель «Тестовый сервер» включает тестовые серверы Telegram: для первых проверок
не используйте основной аккаунт. Отдельная база для тестового и обычного сервера.

Известные ограничения этапа: ключ шифрования базы случайный, но лежит файлом рядом с базой
(защита только песочницей Android, Keystore запланирован); регистрация нового аккаунта,
вход по e-mail и подтверждение на другом устройстве не поддерживаются.
