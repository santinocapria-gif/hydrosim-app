# HYDROSIM — Comparación de motores y tecnologías

Escala: 1 (bajo) – 5 (alto). Certeza: [V] verificado · [P] posible · [I] investigar · [D] desarrollo propio.

## 1. Motores hidráulicos/hidrológicos

| Motor | Reutilización | Rendimiento | Madurez | Licencia | Complejidad integración | Decisión |
|---|---|---|---|---|---|---|
| EPA SWMM 5.2.4 (red 1D) | 5 — API C paso a paso con set/get [V] | 4 | 5 (estándar de facto) | Dominio público [V] | 2 — FFI estática, 1 instancia/proceso | **Integrar** como solver de red |
| EPA SWMM (hidrología agregada) | 4 | 4 | 5 | Dominio público | 2 | **Integrar** modo agregado + oráculo de tests |
| HEC-RAS 6.x / RAS 2025 | 1 — sin fuente, sin API 2D paso a paso [V] | 4 | 5 | Gratuito, cerrado | 5 | **Sólo validación externa** |
| SERGHEI-SWE | 2 — C++/Kokkos/MPI | 5 | 3 | BSD [V] | 4 | Referencia/benchmark |
| TRITON | 2 — C++/CUDA | 5 | 3 | Open source, licencia [I] | 4 | Referencia/benchmark |
| LISFLOOD-FP 8 | 2 | 4 | 4 | GPL-3 [P] | 4 | Referencia/validación |
| ANUGA | 2 — Python | 2 | 4 | [I] | 4 | Referencia no estructurada |
| **Solver propio Rust (FV HLLC)** | — | 4–5 (CPU+GPU) | 1 al inicio → validar | Propia | 4 | **Desarrollar** [D] |

## 2. GIS / terreno

| Componente | Reutilización | Madurez | Licencia | Riesgo | Decisión |
|---|---|---|---|---|---|
| GDAL (crate `gdal` 0.18/0.19) | 5 | 5 | MIT [V del proyecto GDAL] | Empaquetado Windows [I] | **Integrar** |
| PROJ | 5 | 5 | MIT | Idem (viene con GDAL) | **Integrar** |
| QGIS | 1 (app, no lib) | 5 | GPL | — | Externo, no integrar |
| WhiteboxTools | 3 | 4 | MIT [P] | ¿uso como lib? [I] | Evaluar; si no, [D] |
| `spade` (TIN) | 4 | 4 | MIT/Apache | Bajo | **Integrar** |
| `acadrust` (DWG/DXF) | 4 | 2 (joven) | MPL-2.0 [V] | Archivos reales [I] | **Evaluar en Fase 2** |
| ODA File Converter | 3 (externo) | 5 | Propietario gratuito | Instalación aparte | Plan B DWG |
| LibreDWG | 3 | 3 | GPL-3 | Licencia | Sólo proceso externo, último recurso |

## 3. Escritorio / UI

| Opción | Docking | 3D integrado | Productividad | Madurez | Licencia | Decisión |
|---|---|---|---|---|---|---|
| **egui + eframe + egui_dock** | 4 | 5 (callback wgpu nativo) | 5 | 4 | MIT/Apache | **Elegida** |
| Qt 6 + cxx-qt | 5 | 4 | 3 | 5 (Qt) / 3 (puente) | LGPL-3 | Alternativa si egui no escala |
| Tauri + web | 3 | 2 (proceso separado) | 4 | 4 | MIT/Apache | Descartada |
| iced | 2 | 4 | 3 | 3 (API cambiante) | MIT | Descartada |
| Slint | 2 | 3 | 3 | 4 | GPL/royalty-free/comercial | Descartada |
| Bevy | 2 | 5 | 2 | 3 | MIT/Apache | Descartada (motor de juego) |

## 4. Cómputo

| Opción | Uso | Portabilidad | Precisión | Decisión |
|---|---|---|---|---|
| rayon (CPU) | Solver referencia f64, preprocesos | Total | f64 | **Base obligatoria** |
| wgpu compute (WGSL) | Kernel SWE, partículas, postproceso | DX12/Vulkan, cualquier GPU | f32 | **Principal GPU tras benchmark** [I] |
| CUDA (`cudarc`) | Kernel SWE optimizado | Sólo NVIDIA | f32/f64 | Plan B si wgpu < objetivo |
| Vulkan compute directo (`ash`) | — | Alta | f32 | Descartado (wgpu lo cubre) |
| faer / nalgebra | Álgebra lineal (implícito futuro, ajuste) | Total | f64 | **Integrar cuando haga falta** |

## 5. Almacenamiento y salida

| Opción | Uso | Licencia | Decisión |
|---|---|---|---|
| SQLite (`rusqlite`) | Modelo, metadatos, versionado de esquema | Dominio público | **Elegida** |
| Zarr v3 (`zarrs`) | Resultados espacio-temporales por chunks | MIT/Apache | **Elegida** [P: validar rendimiento] |
| HDF5 | Resultados / lectura HEC-RAS | BSD | Sólo lectura de HEC-RAS en validación |
| serde + JSON/TOML | Bibliotecas de materiales, configuraciones | MIT/Apache | **Elegida** |
| Typst (lib) | Informes PDF | Apache-2.0 | **Elegida** [P] |
| ffmpeg (proceso) | MP4 | LGPL/GPL | Externo [P] |
| tracing | Logs estructurados | MIT | **Elegida** |
