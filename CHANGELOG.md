# Changelog

## [Sin publicar] — Simulación 2D más rápida
### Cambiado
- La lluvia y la infiltración se calculan en la placa de video. Antes iban y venían de la CPU en cada segundo simulado. Con 1,14 millones de celdas en una RTX 3080, una tormenta de prueba tarda 3,7 veces menos, y 2,9 veces menos con red de drenaje. La ventaja depende del caso: es menor si el agua corre rápido.
- Cada paso en la placa lee menos memoria, y la placa espera menos a la CPU.
- El volumen de agua que se ve durante la corrida se actualiza cada tanto, no en cada aviso de avance.
- Los tres mapas de cada instante se guardan a la vez.
- `hs-gpu`: ejemplo `tormenta`, que mide el tiempo por etapas.

## [Sin publicar] — Lluvia y agua en la Vista 3D
### Agregado
- Lluvia visual en la Vista 3D: más o menos intensa según la tormenta de la corrida, con el máximo en el pico. Se muestra la intensidad del instante en mm/h.
- Agua de aspecto real («Real», junto a Tirante y Velocidad): corre en la dirección calculada y más rápido donde hay más velocidad, con reflejos, transparencia según el tirante y anillos de las gotas. También se mueve en pausa.
- El video de la Vista 3D incluye la lluvia y el agua animada.

### Cambiado
- La Vista 3D arranca con el agua «Real» y sin partículas. Es un efecto visual: para leer valores están Tirante y Velocidad.

## [Sin publicar] — Fase 9: Optimización
### Agregado
- Vista 2D, herramienta «Gota»: se toca un punto del terreno y una gota baja por la pendiente dejando una línea azul, con la distancia, el desnivel y la cota final. Cruza los pozos como si estuvieran llenos y termina en el punto más bajo del terreno; si la ladera lleva a otro lado, dice por dónde sale.
- Cálculo en la placa de video. La app no lo supone: «Probar la placa de video» lo compara con la CPU en esa computadora y sólo lo habilita si es al menos 5 veces más rápido y da lo mismo. `hydrosim gpu` hace la prueba sin interfaz.
- Celdas más grandes (hasta 8 veces) donde el terreno es parejo, optativas por modelo, y clase «Zona de detalle» para los polígonos que deben quedar finos.
- Vista 3D: el terreno se ve con todo el detalle del DEM de cerca, hasta 8192 puntos por lado.
- Cordones, muros y terraplenes: las capas «Línea de quiebre» levantan las celdas que cruzan, con la cota dibujada o con una altura sobre el terreno. El armado de la malla avisa si la celda es muy grande para las calles dibujadas.
- Análisis topográfico: área aportante con D∞ (Tarboton, 1997).
- Deshacer y rehacer en Hidrología y Superficie 2D.
- Quitar del proyecto terrenos, capas y redes, con confirmación y sólo si nada los usa. El archivo original queda en la carpeta del proyecto.
- Duplicar un modelo 2D: es la forma de armar un escenario.
- `hydrosim-validate`: casos `bloques` y `cordon`, y opción `--gpu`.
- Control automático de licencias y de capas en `cargo test`.

### Cambiado
- El solver no recorre el terreno seco: mismo resultado, menos tiempo. Usa menos memoria: 9 millones de celdas entran en 3,4 GB.
- Los proyectos guardados pasan a la versión 7: una versión anterior de HYDROSIM avisa que no los puede abrir.
- **La llegada del agua se cuenta desde los 5 cm.** Con lluvia, la primera gota marcaba la llegada en todas las celdas a la vez. El mapa de llegada de las corridas anteriores no se muestra.
- Se quita la lista de escenarios del proyecto: no intervenía en ningún cálculo.
- Validación: un caso con un valor inválido o con error de volumen mayor que 1e-8 no cumple.

### Corregido
- Los campos numéricos aceptan la coma decimal: al escribir «0,5» se ignoraba lo que seguía a la coma, y no se podía achicar la celda.
- Tamaño de celda: se afina al arrastrar y, si la malla pasa de 20 millones de celdas, se indica la celda mínima para esa extensión antes de simular.

Cambian resultados. **Hay que repetir las corridas en que el agua pasa por encima de cordones, muros o escalones, y reimportar los DWG o DXF con bloques:**
- **Sobre un cordón o un muro de una celda de ancho pasaba un tercio menos de agua que la debida.** El agua que sube un escalón ahora conserva su energía.
- Bloques de AutoCAD con punto base distinto de cero: quedaban corridos.
- Celdas de borde: con un solo vecino, una película de agua cuesta arriba cambiaba el flujo de golpe. Los resultados cerca del contorno cambian apenas.
- El paso de tiempo no tenía en cuenta un nivel o caudal impuesto que estaba por subir.
- Ecuación inercial: oscilaba con pasos largos; ahora usa un número de Courant de 0,6.
- Series de caudal importadas de un `.inp`: fuera de la serie el caudal es cero, como en SWMM.

Proyecto y archivos:
- Duplicar un proyecto no copiaba los terrenos, tomaba lo guardado en lugar de lo que se ve y fallaba con «/» o «:» en el nombre.
- Dos ventanas podían abrir el mismo proyecto y pisarse.
- Cerrar sin responder la recuperación borraba el autoguardado; el de una versión anterior no se podía recuperar.
- Si fallaba sólo la copia de respaldo, el guardado figuraba como fallido.
- Borrar una tormenta o un material en uso impedía guardar. Ahora no se pueden borrar.
- Puntos: las comas decimales se leían como separador, y una columna de más se tomaba como cota.
- DEM con factor de escala, con infinitos o con las filas de sur a norte. Uno sin ninguna celda con dato se rechaza.
- La primera línea ilegible de una tormenta pasaba por encabezado; ahora es un error. Se leen archivos que no son UTF-8.
- La línea de comandos guardaba mal un sistema de coordenadas sin código EPSG.
- CSV: un texto que empieza como fórmula ya no se ejecuta al abrirlo en Excel.

Aplicación:
- Un terreno ilegible se volvía a intentar sin fin.
- Los colores de una corrida se veían sobre otra red con los mismos nombres.
- Los polígonos con huecos se pintaban enteros.
- Arrastrar un vértice ignoraba objetos de otra capa con el mismo número.
- El registro mostraba la hora UTC.

### Limitaciones conocidas
- Las celdas más grandes son una aproximación: en la validación el nivel máximo cambió hasta 10 cm y la llegada, hasta 2,7 horas de 48. Si se agrandan pocas, la corrida tarda más; el armado de la malla lo avisa. No se combinan con la ecuación inercial ni con la placa de video.

## [Sin publicar] — Fase 8: Postproceso
### Agregado
- Informe PDF de una corrida: resumen, balance, advertencias, mapas de tirante, velocidad y peligrosidad, edificios alcanzados, secciones, red y comparación opcional con otra corrida. El mismo informe sale igual, byte a byte.
- Secciones de resultados: líneas dibujadas en la vista 2D con esa clase. Perfil con terreno, agua en el instante de la línea de tiempo y nivel máximo; caudal estimado en el tiempo.
- Comparación de dos corridas: mapa de diferencia y superficies que cambian.
- Mapa de peligrosidad H1 a H6 (AIDR 7-3).
- Tablas CSV para abrir en Excel (punto y coma, coma decimal).
- Video del mapa de tirantes y de la Vista 3D: MP4 si ffmpeg está instalado; si no, imágenes PNG.
- CLI: `runs`, `report`, `export-csv`, `compare` y `video`.
- `hs-post` y `hs-report`.

### Corregido
- La CLI borraba el bloqueo y la recuperación de un proyecto abierto o cerrado de golpe: podía perderse lo no guardado. Ahora sólo lee, y se niega a modificar un proyecto en uso.
- El valor bajo el cursor a la derecha del último píxel de un ráster era el de la fila siguiente.

### Limitaciones conocidas
- El caudal por una sección se estima con los resultados guardados: es aproximado.
- El video de la Vista 3D no incluye las partículas.

## [Sin publicar] — Pendientes de la Fase 4
### Agregado
- Ecuación inercial local, a elección en cada modelo 2D: aproximada y más rápida, para flujo lento. El resultado avisa en qué parte del área mojada el flujo fue demasiado rápido para usarla.
- Borde de salida con curva nivel–caudal.
- `hydrosim-validate`: caso `inercial`, contra LISFLOOD-FP con la misma ecuación y contra las ecuaciones completas.

## [Sin publicar] — Fase 7: Validación
### Agregado
- `hs-validation` y el programa `hydrosim-validate`: 20 casos contra soluciones exactas, ensayos de laboratorio, una crecida medida y otros motores, más un estudio de convergencia y otro de sensibilidad.
- `docs/VALIDATION_REPORT.md`: resultados, capacidades y límites de cada motor. Lo actualiza el programa.
- `validation/`: datos de los casos con licencia abierta; el resto se baja con `--fetch` y suma de control.

### Corregido
- **El agua no entraba por un borde con caudal o nivel si el dominio era un polígono.** El limitador de vaciado tomaba como donante a la celda de afuera, siempre seca. Afecta a las corridas anteriores con esos bordes: **hay que repetirlas**. Las de lluvia no cambian. El caudal entrante informado en el balance salía 0.
- Un nivel impuesto podía acelerar el agua sin límite: en una celda de esquina con dos caras de borde y al llenar de golpe un dominio seco.

### Limitaciones conocidas
- 19 de 20 casos cumplen. EA 5 se aparta 0,1 cm más que el límite en uno de sus siete puntos.
- Sin datos para EA 3, 6A, 6B, 7, 8A y 8B: esas situaciones no están validadas.
- La captación por bocas sale 16 % alta con láminas finas, contra ensayos de laboratorio.

## [Sin publicar] — Fase 6: Visualización avanzada
### Agregado
- Vista 3D de resultados: superficie del agua coloreada por tirante o velocidad, fondo del modelo, flechas de velocidad, partículas trazadoras, edificios, geometría apoyada en el terreno y red enterrada con el nivel de cada cámara y el llenado de los conductos en el instante mostrado.
- Panel Línea de tiempo: reproducir, pausar, velocidad, instante anterior y siguiente, y arrastre sobre la lluvia. Mueve a la vez las vistas 2D y 3D.
- Consulta en un punto: curva de tirante con clic en la vista 3D o clic derecho en la 2D.
- Corrida en vivo: las vistas muestran cada instante apenas se guarda.
- `hs-simulation::frames`: lectura de instantes y de la escena simulada (fondo, edificios y red), con la corrida terminada o en marcha. Las corridas guardan además el fondo de la malla (`fondo.tif`); para las anteriores se rearma.

### Cambiado
- El instante de los mapas 2D se elige con la línea de tiempo.
- ADR-016: los resultados siguen en GeoTIFF; la lectura medida alcanza para reproducir.

### Limitaciones conocidas
- **Fluidez con 1 millón de celdas sin medir en una placa de video**: el entorno de desarrollo no tiene. La línea de tiempo muestra los cuadros por segundo para comprobarlo.
- La transición entre instantes es una interpolación lineal para ver el movimiento, no un resultado. Se puede desactivar.
- Los edificios se dibujan con una altura fija elegida por el usuario.
- El terreno se dibuja con hasta 1024 vértices por lado; el fondo del modelo, completo. Sin niveles de detalle.

## [Sin publicar] — Fase 5: Red de drenaje y acoplamiento
### Agregado
- `hs-model::network`: cámaras, reservorios, descargas, conductos (circular, rectangular, trapecial, ovoide), vertederos, orificios, bombas y sumideros. Obstrucción parcial, cierre total en un instante y clapetas.
- `hs-network::inp`: genera el `.inp` y lo importa (sólo unidades métricas). Lo que no se puede traer queda en el informe de importación.
- `hs-coupling`: la superficie 2D y SWMM avanzan juntas. Captación por sumideros y bocas (HEC-22), salida por tapas cuando la red entra en carga y descargas que vuelcan al terreno.
- Corridas con red: `red_niveles.csv`, `red_caudales.csv`, `red_intercambio.csv`, máximos por elemento y balance de superficie y red en `resumen.json`; además `red.inp`, `red.rpt` y `red.out` de SWMM.
- Escritorio: panel Red de drenaje, herramientas para dibujarla en la vista 2D con deshacer propio, elección de la red en el modelo 2D y resultados por elemento con curvas y colores en el mapa.
- CLI: `network-import`, `network-export`; `surface` corre con la red del modelo e informa el balance conjunto.
- Esquema de proyecto v6 (tabla `network`), migración con backup previo.

### Corregido
- SWMM no abría archivos en carpetas con acentos en Windows.
- Panel Propiedades sin desplazamiento vertical.

### Limitaciones conocidas
- **Acoplamiento sin contrastar con el EA test 8A** (faltan los datos) ni con otro motor.
- Bocas ahogadas: aproximación. HEC-22 no las cubre.
- En carga, la pérdida por fricción sale hasta 5 % menor que Manning (ranura de Preissmann, ADR-017).
- Al llenarse de golpe un conducto seco, SWMM puede perder o crear hasta cerca de 1 % del volumen. El error queda informado en cada corrida.
- Una descarga que vuelca al terreno no admite que el agua vuelva a entrar.
- Las subcuencas no descargan en nodos: la lluvia entra por la superficie o por caudales externos. Bombas con arranque y parada por tirante, sin otras reglas.

## [Sin publicar] — Fase 4: Superficie 2D
### Agregado
- `hs-surface`: solver de aguas someras completas en CPU f64. Volúmenes finitos HLLC, segundo orden (MUSCL + Heun), reconstrucción hidrostática de Chen y Noelle, seco/mojado sin descartar agua, fricción de Manning implícita, paso adaptativo por CFL.
- Lluvia e infiltración por celda (los cuatro métodos de `hs-hydrology`) y retención en depresiones.
- Bordes: pared, descarga libre, tirante normal, caudal Q(t) y nivel η(t).
- `hs-mesh`: malla cartesiana desde el terreno (cota promedio por celda), dominio por polígono, edificios que bloquean el flujo y descargan su lluvia en las celdas vecinas, zonas de material, bordes por línea o polígono.
- `hs-simulation`: arma, corre y guarda. Resultados en `runs/2d/<corrida>/`: GeoTIFF de tirante y velocidad por instante, máximos (tirante, velocidad, h·v) y llegada; `serie.csv`; `corrida.json` para repetirla; `resumen.json` sólo si terminó.
- Escritorio: panel Superficie 2D (modelo, malla, corrida con avance y cancelación) y Resultados (balance, caudal por borde, mapas en la vista 2D con escala y lectura bajo el cursor).
- CLI: `surface <proyecto> [--model] [--out-dir]`. Worker: `surface`.
- Esquema de proyecto v5 (tabla `surface_model`), migración con backup previo.
- Las capas en otro CRS se transforman al del terreno al armar la malla.
- `hs-surface/examples/rendimiento.rs`: celdas·paso por segundo.

### Corregido
- Los números guardados en JSON podían cambiar en el último dígito al releerlos.
- Los diálogos se abrían sobre el menú; ahora, centrados.

### Limitaciones conocidas
- **Solver sin contrastar con los EA 2D benchmarks** (faltan los datos): validado sólo con soluciones analíticas y balance. Falta además compararlo con otro motor.
- Pendientes: solver inercial local, curva h–Q, lluvia variable en el espacio, reanudar una corrida.
- La celda usa la cota promedio: cordones y muros más angostos que la celda se pierden (se agregan con líneas de quiebre desde la Fase 9).
- Los techos descargan en todo su perímetro, sin retención.
- El agua no se ve todavía en 3D (Fase 6).

## [Sin publicar] — Fase 3: Hidrología
### Agregado
- `hs-hydrology`: tormentas por bloques alternos (IDF por fórmula o tabla, sin extrapolar), uniformes y desde archivo (intensidad, incremental o acumulada; coma decimal).
- Infiltración constante, Horton, Green-Ampt y Número de Curva, contrastada con SWMM 5.2.4 (27 comparaciones, diferencia ≤ 0,02 %).
- Lluvia neta por material y subcuenca con balance de volumen. Es un balance vertical sin tránsito: no da caudales ni hidrogramas.
- Tablas de referencia citadas para completar materiales: suelos (Rawls 1983), Manning superficial (McCuen 1996), almacenamiento en depresiones (ASCE 1992).
- `hs-terrain::hydro`: depresiones cerradas (priority-flood), direcciones D8, acumulación, cuencas por tramo de cauce y sus polígonos.
- Esquema de proyecto v4 (tablas `material`, `storm`, `subcatchment`), migración con backup previo.
- Escritorio: panel Hidrología (materiales, tormentas con hietograma, análisis del terreno, subcuencas manuales y automáticas, lluvia neta) y superposición en la vista 2D, rotulada "Análisis topográfico, no hidráulico".
- CLI: `info` cuenta materiales, tormentas y subcuencas.

### Corregido
- El área de un polígono seleccionado no descontaba los huecos y perdía precisión con coordenadas grandes.
- Advertencias con un símbolo que la fuente no tiene.

### Limitaciones conocidas
- Sin D∞ (agregado en la Fase 9).
- La cobertura de cada subcuenca se carga a mano: no se deduce de los polígonos.
- El área de una subcuenca es una copia; no sigue cambios del polígono.
- Los cambios de hidrología no entran en deshacer/rehacer (agregado en la Fase 9).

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
