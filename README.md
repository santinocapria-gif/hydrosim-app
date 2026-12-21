# HYDROSIM

Plataforma de escritorio para modelado hidrológico e hidráulico 2D/3D de drenaje pluvial, escurrimiento superficial e inundaciones. Windows 10/11, ejecución 100 % local.

> Estado: **Fase 3 — Hidrología** (ver [roadmap](docs/DEVELOPMENT_ROADMAP.md)). Todavía no hay solver 2D: no usar para ingeniería.

## Qué funciona hoy
- Aplicación de escritorio con paneles acoplables (proyecto, capas, vistas, propiedades, simulación, registro).
- Proyectos `.hsim`: crear, abrir, guardar, duplicar, backups rotativos, autoguardado y recuperación tras cierre inesperado, migraciones de esquema.
- Motor de red EPA SWMM 5.2.4 integrado (dominio público), ejecutado en un proceso separado, con balance de continuidad.
- Terreno (GeoTIFF, puntos→TIN), sistemas de coordenadas, DXF/DWG y edición de polígonos, en 2D y 3D.
- Tormentas, materiales, infiltración, subcuencas, análisis topográfico y lluvia neta (sin tránsito).
- CLI `hydrosim` para uso sin interfaz.

## Compilar (Windows)
Requisitos: [Rust](https://rustup.rs) (la versión se fija en `rust-toolchain.toml`) y Visual Studio Build Tools (C++).

```powershell
git clone https://github.com/santinocapria-gif/hydrosim
cd hydrosim
cargo build --release
.\target\release\hydrosim-desktop.exe
```
`hydrosim-worker.exe` debe quedar junto a `hydrosim-desktop.exe` (cargo ya lo hace).

CLI:
```powershell
.\target\release\hydrosim.exe swmm examples\swmm\red_simple.inp --out-dir salida
.\target\release\hydrosim.exe new C:\Proyectos\Barrio.hsim --name "Barrio"
```

Logs de la app: `%LOCALAPPDATA%\HYDROSIM\logs`. Nivel con `HYDROSIM_LOG=debug`.

## Documentación
- [Investigación técnica](docs/TECHNICAL_RESEARCH.md) · [Comparación de motores](docs/ENGINE_COMPARISON.md) · [Licencias](docs/LICENSE_AUDIT.md)
- [Arquitectura](docs/ARCHITECTURE.md) · [Decisiones](docs/TECHNOLOGY_DECISIONS.md) · [Roadmap](docs/DEVELOPMENT_ROADMAP.md)
- [Pruebas](TESTING.md) · [Cambios](CHANGELOG.md)

## Licencias de terceros
EPA SWMM es de dominio público; HYDROSIM no está avalado por la EPA. Ver [LICENSE_AUDIT](docs/LICENSE_AUDIT.md).
