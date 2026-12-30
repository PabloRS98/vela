# Vela Browser

[![CI](https://github.com/PabloRS98/vela/actions/workflows/ci.yml/badge.svg)](https://github.com/PabloRS98/vela/actions/workflows/ci.yml)
[![Release](https://github.com/PabloRS98/vela/actions/workflows/release.yml/badge.svg)](https://github.com/PabloRS98/vela/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Website](https://img.shields.io/badge/web-pablors.net-111827)](https://pablors.net)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-pablors-FFDD00?logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/pablors)

> **Estado:** Desarrollo temprano (`v0.1.1`) — compilación nativa para Windows 11 disponible en GitHub Releases. Los backends de macOS y Linux están planificados.

**English:** [README.md](README.md)

## Descargas

| Plataforma | Estado | Descarga |
| --- | --- | --- |
| **Windows 11 (x64)** | Disponible (`.exe`, instalador, `.zip` portable + `SHA256SUMS.txt`) | [Última versión](https://github.com/PabloRS98/vela/releases/latest) |
| **macOS 14+** | Planificado (`engine-wkwebview`) | — |
| **Linux** | Planificado (`engine-webkitgtk` / CEF) | — |

Vela es un navegador web de escritorio open source (MIT) y ultraligero para **Windows 11** escrito en **Rust**, diseñado desde el primer día para portarse limpiamente a **macOS** y **Linux** sin reescribir el núcleo.

## Filosofía

- **Ultraligero en RAM/CPU y arranque instantáneo:** Interfaz nativa Win32/Direct2D/DirectComposition (< 30 MB PWS en el proceso host, ≤ 150 ms de arranque en frío) e hibernación agresiva inteligente de pestañas.
- **UI limpia y nativa:** Modos oscuro y claro coherentes y sincronizados con Windows 11 (Mica Alt, Acrylic en overlays, Snap Layouts nativos, `PerMonitorV2` HiDPI).
- **Privacidad por defecto:** Cero telemetría, cero bloatware, cero IA/cripto/feeds, bloqueo híbrido de anuncios y rastreadores (`declarativeNetRequest` + `adblock-rust` FlatBuffers), HTTPS-First, limpieza curada de parámetros URL, GPC y `Autoconsent`.
- **Productividad integrada:** Barra lateral vertical con Compact Mode, Essentials, Pinned Tabs (con «Restablecer a URL original»), Workspaces vinculados a Contenedores aislados, sesiones efímeras en 1 clic, Split View de 2 paneles, Command Palette con búsqueda local FTS5, Glance/Quick Peek, Link Hinting opt-in y gestos rápidos de ratón opt-in.
- **Vela Store:** Catálogo abierto y ligero respaldado por GitHub (firmado con Minisign Ed25519 + verificación SHA-256) para userscripts/estilos rápidos, packs de filtros/temas y extensiones MV3 verificadas compatibles con WebView2.

## Resumen de arquitectura

Vela desacopla todo el estado y la lógica de producto en un crate `browser-core` independiente del sistema operativo (`Send + Sync`), comunicándose con adaptadores `!Send` específicos de cada plataforma detrás de `engine-api`:

- **Windows 11 (v0.x):** `engine-webview2` (`webview2-com`, WebView2 Evergreen — 0 USD/año en CI, instalador < 10 MB, parches automáticos de Microsoft, H.264/PlayReady nativos) + chrome Win32/Direct2D directo (`ui-win32` / `platform-win`).
- **macOS 14+ (planificado):** `engine-wkwebview` (`objc2-web-kit`, `WKContentRuleList` particionado, `interactionState`, Data Protection Keychain).
- **Linux (planificado):** `engine-cef` o `engine-webkitgtk` vía Flatpak + `oo7` Secret Service/portal.

## Documentación

- [Hoja de ruta (Fases 0–4)](docs/roadmap.md) *(en inglés)*
- [Arquitectura y decisiones técnicas](docs/architecture.md) *(en inglés)*
- [Modelo de privacidad y amenazas](docs/privacy-model.md) *(en inglés)*
- [Licencia y avisos de terceros](LICENSE)

## Apoyar el proyecto

Vela es gratuito y open source. Más proyectos en [pablors.net](https://pablors.net). Si te resulta útil:

[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-pablors-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/pablors)

## Licencia

Vela Browser se distribuye bajo la [Licencia MIT](LICENSE). Microsoft Edge WebView2 Runtime es un componente propietario del sistema operativo proporcionado por Microsoft y no se redistribuye bajo MIT.
