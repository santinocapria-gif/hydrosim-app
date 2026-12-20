# Changelog

## [Sin publicar] — Fase 1: Fundación
### Agregado
- Documentos de Fase 0 en `docs/`.
- Workspace Rust con capas `hs-core`, `hs-model`, `hs-project`, `swmm-sys`, `hs-network` y apps `desktop`, `worker`, `cli`.
- `MassLedger` con suma compensada para balance de volumen.
- Formato de proyecto `.hsim` (SQLite WAL, `schema_version` 1, backups rotativos, autoguardado, recuperación, duplicado, registro de operaciones).
- EPA SWMM 5.2.4 vendorizado y compilado estáticamente; API segura con control de instancia única.
- Worker de simulación con protocolo JSON por línea; la GUI lo lanza y muestra progreso y continuidad.
- GUI egui con docking, tema oscuro sobrio, edición de metadatos y escenarios, registro de actividad.
- CI en Windows.

### Hallazgos
- Extraer por `swmm_setValue(NODE_LATFLOW)` más agua de la que llega al nodo rompe la continuidad de SWMM (−23,5 % en el ejemplo). El acoplamiento 1D/2D debe limitar la extracción.
