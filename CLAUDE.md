# CLAUDE.md — reglas para trabajar en HYDROSIM

Plataforma de modelado hidrológico/hidráulico 2D/3D para Windows 10/11, en Rust.
Las decisiones viven en `docs/` — **no** en la memoria de la conversación.

## Antes de cambiar algo
1. Leer `docs/ARCHITECTURE.md` (capas y reglas de dependencias) y `docs/TECHNOLOGY_DECISIONS.md` (ADR).
2. Ver la fase actual en `docs/DEVELOPMENT_ROADMAP.md`. No adelantar fases sin interfaces definidas.
3. Toda dependencia nueva: revisar licencia y registrarla en `docs/LICENSE_AUDIT.md` en el mismo commit.

## Reglas obligatorias
- Cálculo y visualización desacoplados: `hs-render`/`hs-ui` nunca dependen de solvers, ni al revés.
- No sacrificar conservación de masa por rendimiento. Todo volumen pasa por `hs_core::MassLedger`.
- No presentar aproximaciones como resultados hidráulicos rigurosos; etiquetarlas en UI e informes.
- No declarar validado lo que no tenga un caso en `docs/VALIDATION_REPORT.md`. Al cambiar un solver, correr `hydrosim-validate` y actualizar el informe.
- No dejar botones/funciones simuladas como si estuvieran terminadas: lo no implementado se muestra como tal, con su fase.
- No copiar código GPL ni propietario. Algoritmos publicados: citar el artículo.
- SWMM: una simulación por proceso (estado global). Usar `hydrosim-worker` para correr en paralelo.
- Acoplamiento con SWMM: **limitar la extracción por API al caudal/volumen disponible** (test `unlimited_negative_inflow_breaks_swmm_balance`).
- Unidades SI internas; convertir sólo en los bordes. `.inp` siempre en `FLOW_UNITS CMS`.
- `third_party/swmm-5.2.4` no se modifica; si hiciera falta un parche, documentarlo en `VENDORED.txt` con test.

## Flujo
- Rama por fase/feature, commits lógicos, PR a `main`.
- Antes de cada commit: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Actualizar `CHANGELOG.md` y la documentación afectada en el mismo PR.

## Mapa rápido
- `crates/hs-core` errores, logging, balance de masa
- `crates/hs-model` modelo de dominio (datos puros)
- `crates/hs-project` persistencia `.hsim` (SQLite, migraciones, backups, recuperación)
- `crates/swmm-sys` FFI SWMM · `crates/hs-network` API segura, lectura y escritura de `.inp`
- `crates/hs-gis` GDAL/PROJ · `crates/hs-terrain` DEM/TIN · `crates/hs-render` 3D wgpu
- `crates/hs-terrain/src/hydro.rs` análisis topográfico (D8, depresiones, cuencas): no es hidráulica
- `crates/hs-hydrology` tormentas, infiltración (= SWMM), lluvia neta sin tránsito
- `crates/hs-coupling` superficie 2D + red en una corrida (bocas, ubicación, balance conjunto)
- `crates/hs-mesh` malla cartesiana y bloques 2:1 (`blocks.rs`) · `crates/hs-surface` solver 2D · `crates/hs-gpu` sus pasos en la placa de video (mismo esquema: cambiar los dos juntos) · `crates/hs-simulation` corrida, resultados y protocolo del worker
- `crates/hs-validation` batería de validación (`hydrosim-validate`) · `validation/` sus datos y licencias
- `crates/hs-vector` geometría, snapping, deshacer · `crates/hs-cad` DXF/DWG (acadrust)
- `crates/hs-simulation/src/frames.rs` lectura de instantes para el visor · `apps/desktop/src/playback.rs` reloj de reproducción · `view3d.rs` escena 3D
- `crates/hs-post` perfiles, comparación, peligrosidad, mapas y gráficos SVG, CSV · `crates/hs-report` PDF (Typst) y video
- `apps/desktop/src/drop_ui.rs` recorrido de una gota en la vista 2D
- `apps/desktop/src/post_ui.rs` secciones, comparación y exportación
- `apps/desktop` GUI egui · `apps/worker` proceso de simulación · `apps/cli` headless
