# Changelog

## [Sin publicar] — Fase 2: Terreno y geometría
### Agregado
- `hs-gis`: GDAL 3.12.1 + PROJ 9.6.2 compilados desde fuente y enlazados estáticamente.
- CRS: entrada por EPSG/WKT/PROJ, tipo y unidades, lista de sistemas argentinos verificada contra `proj.db`, transformación de coordenadas.
- Rasters: lectura (GeoTIFF y otros), escritura GeoTIFF comprimido, NoData como NaN, diagnóstico de calidad (CRS ausente o geográfico, unidades, rotación, NoData, cotas implausibles).
- Reproyección propia con interpolación bilineal que nunca inventa cotas junto a NoData.
- `hs-terrain`: importación de DEM al paquete con copia literal de sólo lectura (incl. .tfw/.prj), GeoTIFF de trabajo verificado por SHA-256, capas derivadas con linaje y operaciones registradas, CRS obligatorio y explícito cuando falta.
- Puntos topográficos (CSV/TXT, ID opcional) → TIN Delaunay → raster, con arista máxima para no interpolar a través de huecos.
- Esquema de proyecto v2 (tabla `terrain`), migración desde v1 con backup previo.
- `hs-render`: malla de terreno (submuestreada sólo para visualizar), cámara orbital, render 3D wgpu fuera de pantalla con rampa hipsométrica, exageración vertical y curvas de nivel; selección de punto por rayo.
- Escritorio: menú Terreno (importar DEM, importar puntos → TIN, reproyectar), selector de CRS con sistemas argentinos, panel de capas y propiedades, vista 2D (sombreado, escala, norte, lectura X/Y/Z) y vista 3D. Tareas pesadas en segundo plano.
- CLI: `terrain-import <proyecto> <archivo> [--crs EPSG:x]`; `info` lista terrenos.
- Ejemplo `hs-terrain/examples/dem_sintetico.rs` (DEM ficticio para pruebas).
- `hs-model::vector`: capas vectoriales con clase hidráulica (edificio, calle, cauce, línea de quiebre, borde, sin clasificar). Esquema v3 (tabla `vector_layer`).
- `hs-vector`: algoritmos planos, referencia a objetos (vértice/arista), validación (autointersección, área nula, vértices repetidos) y edición con deshacer/rehacer exacto.
- `hs-cad`: DXF y DWG con acadrust 0.6.9 (MPL-2.0). Polilíneas con arcos, polilíneas 3D, líneas, arcos, círculos, puntos y bloques explotados; OCS; unidades por INSUNITS; lo no soportado se omite y se informa por tipo. Copia literal de sólo lectura en `cad/source/`.
- Escritorio: menú Geometría (importar DXF/DWG con mapeo capa→clase y escala, capa de dibujo, deshacer/rehacer), herramientas Seleccionar/Polígono/Línea en la vista 2D con referencia a objetos, mover/insertar/borrar vértices, propiedades del elemento.
- CLI: `cad-import <proyecto> <archivo> [--scale] [--crs]`; `info` lista capas vectoriales.
- Ejemplo `hs-cad/examples/plano_sintetico.rs` (plano ficticio alineado al DEM sintético).

### Corregido
- Códigos EPSG de POSGAR 94/98 invertidos en `TECHNICAL_RESEARCH.md`.
- CAD real: 6407 polilíneas "cerradas" de 2 vértices se descartaban; ahora entran como líneas. El informe detalla lo degenerado por tipo y nombra MLINE.
- Vista 2D: rayas que cruzaban toda la vista por ingletes del teselado de egui; los trazos se dibujan como segmentos sueltos.
- Los metadatos de terreno no se guardaban en `project.sqlite` (test `terrain_metadata_roundtrip`).

### Cambiado
- `rusqlite` 0.44 → 0.37 (compatibilidad de SQLite con GDAL).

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
