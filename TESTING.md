# TESTING

## Cómo correr
```bash
cargo test --workspace            # unitarios + integración
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```
Los tests de SWMM se serializan con un mutex: el motor admite una instancia por proceso.

## Cobertura actual (Fase 1)
| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-core::mass` | suma compensada, balance cerrado, detección de creación de masa, rechazo de volúmenes negativos | El libro de balance no introduce error propio |
| `hs-model` | validación de nombre y escenarios | No se guardan modelos inválidos |
| `hs-project::schema` | migraciones idempotentes, rechazo de esquema futuro | Compatibilidad hacia adelante segura |
| `hs-project` (integración) | guardar→abrir idéntico (incl. UTF-8), cierre inesperado + recuperación, rotación de backups, duplicado, archivo corrupto, carpeta no vacía | No perder proyectos |
| `swmm-sys` | enlace y versión 5.2.x | El motor compila y enlaza |
| `hs-network` (integración) | ejemplo con continuidad < 1 %, aporte lateral por API, extracción limitada vs. ilimitada, instancia única | Base del acoplamiento 1D/2D |

## Cobertura agregada en Fase 2
| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-gis` | lista de CRS argentinos contra `proj.db`, metadatos, faja 5 → meridiano −60°, GeoTIFF ida y vuelta, diagnóstico, bilineal, reproyección | CRS y rasters correctos |
| `hs-terrain` | importación con copia de sólo lectura y SHA-256, CRS obligatorio, puntos→TIN, arista máxima | El terreno original nunca se altera |
| `hs-project` | migración v1→v3, terreno y capas vectoriales ida y vuelta | Se guarda todo lo importado |
| `hs-render` | malla y selección por rayo, submuestreo, render fuera de pantalla | La vista 3D no inventa cotas |
| `hs-vector` | área/orientación, *bulge* (semicírculo y 90°), flecha de arcos, autointersección, triangulación cóncava, snapping (vértice > arista, exclusión), deshacer/rehacer exacto, validación | Edición reversible y geometría válida |
| `hs-cad` | DXF y DWG generados (bloques rotados/escalados, arco en polilínea, 3D, círculo, spline omitida), DXF escrito a mano con normal −Z (OCS), escala y exclusión de capas, copia de sólo lectura | Lo importado coincide con el dibujo |

## Cobertura agregada en Fase 3
| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-hydrology` contra SWMM | 9 juegos de parámetros × 30, 45 y 720 min; al menos 18 casos con escurrimiento parcial | Infiltración = SWMM 5.2.4 (tolerancia 0,1 %; medido ≤ 0,02 %) |
| `hs-hydrology` a mano | volumen escurrido de material y subcuenca, CN contra P²/(P+S), bloques alternos contra la IDF en cada duración, tablas en SI | Volúmenes verificados por cuenta independiente |
| `hs-terrain::hydro` | volumen de un pozo a mano, cada celda sale una sola vez, volumen de depresiones = relleno, cuencas que particionan el terreno, polígonos que conservan el área, laderas que salen por el borde | Análisis topográfico consistente |
| `hs-project` | migración a v4, hidrología ida y vuelta, rechazo de materiales inexistentes y datos inválidos | No se guardan modelos inconsistentes |

El contraste con SWMM valida la infiltración, no la lluvia neta como predicción de caudal: no hay tránsito.

Validación manual con un DWG real de AutoCAD (AC1032, 7 MB, 70 mil entidades en espacio modelo): lectura en <1 s, plano coherente en la vista 2D. No se versiona por ser un archivo del usuario. Halló dos defectos, ya cubiertos por tests: polilíneas cerradas sin área (se importan como líneas) y rayas espurias al dibujar trazos (ahora sin uniones).

## Política
- Cada módulo nuevo llega con tests; cada bug corregido, con un test que lo reproduce.
- Solvers: no se declaran validados sin los casos de referencia del roadmap (lago en reposo, Ritter/Stoker, Thacker, MacDonald, EA 2D benchmarks 1–8, 8A para 1D/2D).
- Tolerancias de balance: ver `docs/DEVELOPMENT_ROADMAP.md`.
