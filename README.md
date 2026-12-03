# APFK-rs

Rust-версия [APFK](https://github.com/bogigri/APFK): клиент-оболочка для прокси- и VPN-серверов на базе [Xray-core](https://github.com/XTLS/Xray-core). Интерфейс перенесён из Electron-версии, вся логика переписана на Rust с Tauri 2.

[![Release](https://img.shields.io/github/v/release/bogigri/APFK-rs?style=flat&label=release&color=brightgreen)](https://github.com/bogigri/APFK-rs/releases) [![Downloads](https://img.shields.io/github/downloads/bogigri/APFK-rs/total?style=flat&label=downloads&color=brightgreen)](https://github.com/bogigri/APFK-rs/releases) [![Stars](https://img.shields.io/github/stars/bogigri/APFK-rs?style=flat&label=Stars&logo=github)](https://github.com/bogigri/APFK-rs/stargazers) [![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=flat&logo=windows&logoColor=white)](#) [![Rust](https://img.shields.io/badge/Rust-2021-000000?style=flat&logo=rust&logoColor=white)](#) [![License](https://img.shields.io/badge/license-MIT-green?style=flat)](#лицензия)

## Отличия от Electron-версии

- Нет Node.js и Electron: один exe, рендер через WebView2.
- Работа с Xray, подписками, системным прокси и статистикой — на Rust.
- Каталог данных тот же: `%APPDATA%\APFK`. Файл `apfk.json` совместим со старой версией.
- Профили VLESS, VMess, Trojan, Shadowsocks, SOCKS5, HTTP и подписки сохраняются как раньше.
- Системный прокси Windows настраивается напрямую через реестр, без PowerShell-скрипта.

## Возможности

- Профили VLESS, VMess, Trojan, Shadowsocks, SOCKS5, HTTP.
- Импорт одиночных ссылок и подписок (plain-список или base64).
- Reality / TLS, WebSocket, gRPC, HTTP/2, HTTPUpgrade, XHTTP, mKCP, QUIC.
- Генерация конфигурации Xray и запуск ядра дочерним процессом.
- Системный прокси Windows (WinINET) с резервным сохранением прежних настроек.
- Задержка серверов по TCP и проверка через активный SOCKS5-туннель.
- Статистика трафика через Stats API Xray.
- Скачивание ядра Xray из приложения или выбор своего `xray.exe`.
- Автоподключение, сворачивание в трей, один экземпляр приложения.
- Авто-подбор свободных локальных портов, если стандартные заняты.
- Кнопки «Не работает» и «Что улучшить»: диагностика и issue на GitHub.
- Восемь тем, шесть акцентов, сезонные анимации.

## Скриншоты

<img src="docs/screenshots/home.png" alt="Главный экран APFK" width="820">

| Серверы | Настройки |
| --- | --- |
| ![Серверы](docs/screenshots/servers.png) | ![Настройки](docs/screenshots/settings.png) |

| Оформление | Зимняя тема |
| --- | --- |
| ![Темы](docs/screenshots/themes.png) | ![Зимняя тема](docs/screenshots/winter-home.png) |

## Установка

1. Скачайте `APFK_1.1.2_x64-setup.exe` из [Releases](https://github.com/bogigri/APFK-rs/releases) и запустите.
2. Установщик поставит приложение в профиль пользователя и при необходимости скачает WebView2 Runtime.
3. При первом запуске APFK сам скачает ядро Xray в `%APPDATA%\APFK\core`.
4. Добавьте ссылку или подписку своего VPN-провайдера в разделе «Серверы» и нажмите кнопку питания.

Ключ провайдера в установщик не входит: без подписки или ссылки `vless://`, `vmess://`, `trojan://`, `ss://` туннель не поднимется. Установщик и exe не подписаны, SmartScreen может показать предупреждение.

## Сообщить о проблеме

В «Настройках» есть кнопки **«Не работает»** и **«Что улучшить»**. Приложение соберёт версию, статус, порты, путь к ядру и последние строки лога, скопирует отчёт в буфер обмена и откроет готовый issue на GitHub. Отправку подтверждает сам пользователь кнопкой Submit.

Скрытой телеметрии нет: без нажатия и отправки issue данные никуда не уходят. Имена серверов и домашний путь пользователя в отчёте маскируются.

## Сборка

Нужны [Rust](https://rustup.rs/) (stable MSVC), Visual Studio Build Tools с компонентом C++ и WebView2 Runtime (в Windows 11 уже есть).

```bat
cargo build --release --manifest-path src-tauri\Cargo.toml
```

Готовый файл: `src-tauri\target\release\APFK.exe`. Интерфейс встроен в exe, рядом ничего не нужно. Ядро Xray скачивается автоматически при первом запуске.

Установщик:

```bat
npm install
npm run installer
```

Результат: `src-tauri\target\release\bundle\nsis\APFK_1.1.2_x64-setup.exe`.

Запуск в режиме разработки:

```bat
cargo run --manifest-path src-tauri\Cargo.toml
```

## Где хранятся данные

| Что | Путь |
| --- | --- |
| Профили, подписки, настройки | `%APPDATA%\APFK\apfk.json` |
| Ядро Xray | `%APPDATA%\APFK\core\xray.exe` |
| Рабочий конфиг ядра | `%APPDATA%\APFK\runtime\config.json` |
| Резервная копия прокси Windows | `%LOCALAPPDATA%\APFK\proxy-backup.json` |

## Структура проекта

```
src-tauri/src/main.rs      точка входа
src-tauri/src/lib.rs       окно, трей, жизненный цикл
src-tauri/src/commands.rs  IPC-команды для интерфейса
src-tauri/src/state.rs     настройки, профили, состояние
src-tauri/src/uri.rs       разбор ссылок и сборка конфига Xray
src-tauri/src/xray.rs      запуск ядра, статистика, пинг, загрузка ядра
src-tauri/src/proxy.rs     системный прокси Windows
ui/                        HTML, CSS и JS интерфейса
```

## Ограничения

- **Нет TUN-режима.** Туннелируются приложения, соблюдающие системный прокси Windows.
- Нет плагинов Shadowsocks (`obfs-local`, `v2ray-plugin`).
- Нет Clash/YAML-подписок и провайдерских API.
- Только Windows x64.
- Exe не подписан: SmartScreen может показать предупреждение.

## Лицензия

MIT. Xray-core распространяется отдельно под Mozilla Public License 2.0.
