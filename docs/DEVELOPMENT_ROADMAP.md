# HYDROSIM — Roadmap, complejidad y MVP

Complejidad relativa: S (días) · M (1–2 semanas) · L (3–6 semanas) · XL (>6 semanas), estimada para trabajo asistido con Claude Code. Son órdenes de magnitud, no compromisos.

## Clasificación de capacidades

| Capacidad | Estado |
|---|---|
| Red 1D (conductos, cámaras, vertederos, orificios, bombas, descargas) | **[V] reutilizable** (SWMM) |
| Acoplamiento bidireccional vía API SWMM | **[V] API lo permite** · [I] estabilidad |
| Lectura DEM/SHP/GPKG/DXF, CRS POSGAR/Gauss-Krüger | [P] GDAL/PROJ |
| DWG | [P] acadrust · plan B ODA |
| Solver SWE 2D | **[D]** |
| Infiltración por celda (Horton, GA, CN, constante) | **[D]** (oráculo: SWMM) |
| Delimitación automática de cuencas | [D] o [P] WhiteboxTools |
| Aceleración GPU del solver | [I] benchmark |
| Refinamiento local / malla no estructurada | [I] |
| Solver implícito | [I] |
| Render 3D de agua, partículas, vectores | [D] |
| Edición CAD/GIS en egui | [D] · [I] UX a escala |
| Informes PDF | [P] Typst |
| Video MP4 | [P] ffmpeg |

## Fases

| Fase | Contenido | Complejidad | Criterio de salida |
|---|---|---|---|
| 0 Investigación | Estos documentos | M | **Aprobación del usuario** |
| 1 Fundación | Workspace, CI Windows, app egui con layout docking, proyecto SQLite (crear/abrir/guardar/backup/recuperación), logs, worker+CLI esqueleto, spike GDAL en Windows, `swmm-sys` compilando y corriendo un `.inp` de ejemplo | L | Instalable en Win10/11; test de guardar→abrir idéntico; SWMM ejemplo con error de continuidad igual al de EPA |
| 2 Terreno y geometría | Import GeoTIFF/DEM, puntos→TIN→raster, DXF (+DWG evaluado), CRS detectar/elegir/reproyectar, vista 2D y 3D de terreno, edición de polígonos con snapping/undo | XL | Terreno real del usuario visible en 2D/3D con CRS correcto; terreno original intacto + log de ediciones |
| 3 Hidrología | Tormentas (IDF, bloques alternos, hietogramas, archivos), materiales documentados, infiltración 4 métodos, subcuencas manuales y automáticas, análisis estático (etapa 1) | L | Infiltración = SWMM (±0.1 %) en casos de prueba; volumen escurrido verificado a mano |
| 4 Superficie 2D | SWE HLLC CPU f64, bordes, edificios, diagnóstico, balance; luego inercial local | XL | Casos analíticos (lago en reposo, Ritter/Stoker, Thacker, MacDonald) y EA tests 1–8 dentro de tolerancia; error de masa < 1e-8 relativo (f64) |
| 5 Red y acoplamiento | Biblioteca de elementos, generación `.inp`, enlaces sumidero/cámara, desbordes, fallas/obstrucciones | XL | EA test 8A; balance global < 0.5 %; sin pérdida/creación de masa en conexiones |
| 6 Visualización avanzada | Agua 3D, colormaps, vectores, partículas, timeline, vista en vivo, capas | L | Reproducción fluida de tormenta completa en modelo de 1 M celdas |
| 7 Validación | Batería completa, comparación HEC-RAS/SWMM, convergencia de malla, sensibilidad | L | VALIDATION_REPORT con capacidades y límites de cada solver |
| 8 Postproceso | Hidrogramas, perfiles, comparación de escenarios, CSV, PDF, MP4 | L | Informe PDF reproducible de un escenario |
| 9 Optimización | GPU wgpu, bloques refinados, memoria, mallas grandes | XL | Benchmarks reproducibles; GPU activado sólo si cumple ADR-008 |

Estado de la Fase 4: solver, bordes, edificios, balance y casos analíticos cumplidos. EA 1, 2 y 4 cumplidos en la Fase 7; EA 5, en 6 de 7 puntos. El solver inercial local y la curva nivel–caudal se agregaron después. **Falta para cerrarla**: EA 3, 6A, 6B, 7 y 8B (faltan sus datos).

Estado de la Fase 5: elementos, `.inp`, acoplamiento, desbordes, obstrucciones y fallas cumplidos; error conjunto 0,006 % en el evento de prueba, hasta 0,8 % en llenados bruscos. **Falta para cerrarla**: EA test 8A (requiere sus datos).

Estado de la Fase 6: contenido completo. **Falta para cerrarla**: comprobar la fluidez con 1 M de celdas en una placa de video real; el entorno de desarrollo no tiene.

Estado de la Fase 7: cumplida. EA 5 queda 0,2 cm afuera en un punto; las dos opciones aproximadas, ecuación inercial y celdas de distinto tamaño, no llegan a la precisión pedida y se rotulan así. `docs/VALIDATION_REPORT.md` detalla qué está validado y qué no.

Estado de la Fase 8: cumplida. Informe PDF reproducible byte a byte, perfiles y caudales por sección, comparación de corridas, peligrosidad, tablas CSV y video del mapa y de la Vista 3D.

Estado de la Fase 9: contenido completo. Benchmarks reproducibles (`crates/hs-simulation/examples`: `rendimiento` y `malla_grande`, probada con 9 millones de celdas), cálculo en la placa de video, bloques 2:1 y terreno con niveles de detalle. **Cálculo medido en una RTX 3080**: 47 veces más rápido que la CPU. La app lo comprueba en cada computadora con «Probar la placa de video» y la usa sólo si cumple la ADR-008.

Nota: la Fase 7 no es la primera validación; cada fase valida su propio incremento. Fase 7 consolida y compara contra motores externos.

## MVP (fin de Fase 6 recortada)

**Incluye**: proyecto guardable; GeoTIFF + CRS + reproyección; polígonos de material y edificios; lluvia uniforme (hietograma/IDF); infiltración 4 métodos; malla cartesiana uniforme; SWE 2D CPU (f64, rayon); red SWMM con sumideros, cámaras, conductos circulares/rectangulares, vertederos, descargas; acoplamiento bidireccional; vista 3D con superficie de agua y profundidad/velocidad; timeline; consulta puntual e hidrograma; balance de masa e informe de diagnóstico; comparación de dos escenarios.

**Excluye del MVP**: DWG, GPU, refinamiento local, malla no estructurada, partículas, MP4, PDF completo, lluvia espacial, delimitación automática editable avanzada, bombas/compuertas con control.

**Criterio**: ejecutar de punta a punta los 20 pasos del §18 en una versión reducida, con balance global < 0.5 % y validaciones de Fase 4/5 pasando.

## Tolerancias de balance
Justificadas con datos en `docs/VALIDATION_REPORT.md`.
- Solver 2D aislado en f64: error relativo < 1e-8 (es conservativo por construcción; mayor indica bug).
- 2D en GPU f32: < 1e-4 relativo.
- SWMM aislado: el reportado por SWMM; advertencia si > 1 %, error si > 5 % (práctica habitual en modelación SWMM).
- Global acoplado: advertencia > 0.5 %, error > 2 %.


