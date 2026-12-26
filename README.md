# HYDROSIM

Plataforma de escritorio para modelado hidrológico e hidráulico 2D/3D de drenaje pluvial, escurrimiento superficial e inundaciones. Windows 10/11, ejecución 100 % local.

> Estado: **Fase 9 — Optimización** (ver [roadmap](docs/DEVELOPMENT_ROADMAP.md)). El [informe de validación](docs/VALIDATION_REPORT.md) dice qué situaciones están respaldadas y cuáles no: leerlo antes de usar un resultado.

## Qué funciona hoy
- Aplicación de escritorio con paneles acoplables (proyecto, capas, vistas, propiedades, simulación, registro).
- Proyectos `.hsim`: crear, abrir, guardar, duplicar, backups rotativos, autoguardado y recuperación tras cierre inesperado, migraciones de esquema.
- Motor de red EPA SWMM 5.2.4 integrado (dominio público), ejecutado en un proceso separado, con balance de continuidad.
- Terreno (GeoTIFF, puntos→TIN), sistemas de coordenadas, DXF/DWG y edición de polígonos, en 2D y 3D.
- Tormentas, materiales, infiltración, subcuencas, análisis topográfico (D8 y D∞) y lluvia neta (sin tránsito).
- Simulación 2D de aguas someras con lluvia, infiltración, edificios, cordones, muros y bordes; mapas de tirante y velocidad, caudales y balance de volumen.
- Red de drenaje editable (cámaras, sumideros, conductos, vertederos, bombas, descargas), importación y exportación `.inp`, y simulación conjunta con la superficie.
- Resultados en 3D: agua en movimiento, por tirante o por velocidad, lluvia según la tormenta, flechas, partículas, red enterrada con su llenado y edificios. Línea de tiempo con reproducción, consulta en un punto y corrida en vivo.
- Batería de validación con 23 casos (`hydrosim-validate`).
- Informe PDF, tablas CSV, video (MP4 con [ffmpeg](https://ffmpeg.org) instalado, o imágenes), perfiles y caudales por sección, comparación de corridas y mapa de peligrosidad.
- Cálculo en la placa de video, si en esa computadora resulta al menos 5 veces más rápido y da lo mismo; celdas más grandes donde el terreno es parejo (aproximado).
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
.\target\release\hydrosim.exe network-import C:\Proyectos\Barrio.hsim red.inp
.\target\release\hydrosim.exe surface C:\Proyectos\Barrio.hsim
.\target\release\hydrosim.exe runs C:\Proyectos\Barrio.hsim
.\target\release\hydrosim.exe report C:\Proyectos\Barrio.hsim informe.pdf
```

Logs de la app: `%LOCALAPPDATA%\HYDROSIM\logs`. Nivel con `HYDROSIM_LOG=debug`.

## Documentación
- [Investigación técnica](docs/TECHNICAL_RESEARCH.md) · [Comparación de motores](docs/ENGINE_COMPARISON.md) · [Licencias](docs/LICENSE_AUDIT.md)
- [Arquitectura](docs/ARCHITECTURE.md) · [Decisiones](docs/TECHNOLOGY_DECISIONS.md) · [Roadmap](docs/DEVELOPMENT_ROADMAP.md)
- [Informe de validación](docs/VALIDATION_REPORT.md) · [Pruebas](TESTING.md) · [Cambios](CHANGELOG.md)

## Licencias de terceros
EPA SWMM es de dominio público; HYDROSIM no está avalado por la EPA. Ver [LICENSE_AUDIT](docs/LICENSE_AUDIT.md).
