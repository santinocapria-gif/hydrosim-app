# HYDROSIM — Arquitectura propuesta

Estado: **aprobada** (2026-12-20). Cada sección dice qué quedó distinto al implementar. Certeza: [V] verificado · [P] posible · [I] investigar · [D] desarrollo propio.

## 1. Principios
1. **Cálculo y visualización desacoplados**: los solvers escriben resultados; el render sólo lee resultados. Ninguna crate de render depende de una de solver ni viceversa.
2. **Proceso separado para simular**: la simulación corre en `hydrosim-worker` (proceso hijo). Un crash numérico o de SWMM no tumba la app ni el proyecto. Además, SWMM es de instancia única por proceso [V].
3. **Ruta CPU f64 = referencia**; GPU es una aceleración opcional que debe reproducir la referencia dentro de tolerancia.
4. **Balance de masa como ciudadano de primera clase**: cada fuente/sumidero de agua pasa por un `MassLedger` en f64.
5. **Grafo de dependencias acíclico y en capas** (verificado en `cargo test`: `apps/cli/tests/workspace.rs`).
6. **Headless primero**: todo flujo de cálculo se puede ejecutar por CLI (`hydrosim-cli`) para tests, validación y benchmarks reproducibles.

## 2. Estructura del repositorio

```
hydrosim/
├─ apps/
│  ├─ desktop/          # binario GUI (egui/eframe)
│  ├─ worker/           # proceso de simulación
│  └─ cli/              # ejecución headless, validación, benchmarks
├─ crates/
│  ├─ hs-core/          # unidades (uom), IDs, errores, tiempo, tipos numéricos, MassLedger
│  ├─ hs-vector/        # (implementado como hs-geometry) polígonos, snapping, validación, deshacer/rehacer
│  ├─ hs-gis/           # wrapper GDAL/PROJ: CRS, lectura/escritura raster/vector, reproyección
│  ├─ hs-cad/           # DXF/DWG (acadrust) → geometría
│  ├─ hs-terrain/       # DEM, TIN, interpolación, pendientes, D8/D∞, priority-flood, cuencas, historial de ediciones
│  ├─ hs-mesh/          # malla hidráulica estructurada (+bloques refinados), calidad, rasterización de obstáculos
│  ├─ hs-model/         # modelo de dominio: materiales, subcuencas, edificios, red, tormentas (datos puros)
│  ├─ hs-project/       # persistencia: SQLite + migraciones de esquema, autosave, backups, bloqueo
│  ├─ hs-hydrology/     # lluvia (IDF, hietogramas), infiltración (Horton, GA, CN, constante), abstracciones
│  ├─ hs-surface/       # solver 2D: etapa1 (estático), inercial local, SWE HLLC (CPU f64)
│  ├─ hs-gpu/           # pasos hidráulicos, lluvia e infiltración en la placa de video (wgpu compute)
│  ├─ swmm-sys/         # FFI cruda a SWMM 5.2.4 vendorizado (cc build)
│  ├─ hs-network/       # API segura sobre swmm-sys + escritor .inp desde hs-model
│  ├─ hs-coupling/      # intercambio 1D/2D (vertedero/orificio, limitadores, sincronización)
│  ├─ hs-simulation/    # orquestador: config, pasos, checkpoints, diagnóstico, IPC con la GUI
│  ├─ hs-results/       # almacén de resultados (Zarr), índices temporales, máximos, streaming
│  ├─ hs-post/          # consultas puntuales, perfiles, hidrogramas, comparación de corridas, peligrosidad
│  ├─ hs-report/        # informes PDF (Typst), CSV, gráficos, video (ffmpeg externo)
│  ├─ hs-render/        # renderer wgpu: terreno LOD, agua, colormaps, vectores, partículas
│  ├─ hs-ui/            # paneles egui, herramientas CAD/GIS, comandos undo/redo
│  └─ hs-validation/    # casos de referencia, soluciones analíticas, métricas de error
├─ assets/              # fuentes, iconos, bibliotecas por defecto (materiales documentados)
├─ tests/               # tests de integración cross-crate
├─ benchmarks/          # criterion + escenarios grandes
├─ validation/          # datos de casos de referencia y resultados esperados
├─ examples/            # proyectos de ejemplo
├─ third_party/swmm/    # fuente SWMM 5.2.4 fijada
└─ docs/
```

Cambios respecto de la estructura orientativa: `project` se divide en `hs-model` (datos) y `hs-project` (persistencia); `hydraulics` se descompone en `hs-surface`/`hs-network`/`hs-coupling`; `visualization` en `hs-render` (GPU) y `hs-ui` (interacción); se agregan `hs-cad`, `swmm-sys` y los binarios `worker`/`cli`.

Estado: `hs-geometry` quedó como `hs-vector`. **`hs-ui` y `hs-results` no se crearon**: los paneles están en `apps/desktop` y los resultados, en `hs-simulation` (GeoTIFF y CSV, ADR-016). Los tests de integración y las mediciones de rendimiento están en cada crate (`tests/` y `examples/`). El diagrama que sigue es el del diseño; las dependencias reales las controla `apps/cli/tests/workspace.rs`.

**Escenarios**: un escenario es un modelo 2D (terreno, red, tormenta, materiales, bordes y malla). Se arma otro con «Duplicar» y se comparan sus corridas. Cada corrida guarda todo lo que usó (`corrida.json`).

## 3. Diagrama de módulos (capas, dependencias hacia abajo)

```mermaid
graph TD
  subgraph Apps
    desktop[apps/desktop]
    worker[apps/worker]
    cli[apps/cli]
  end
  subgraph Presentacion
    ui[hs-ui]
    render[hs-render]
    report[hs-report]
  end
  subgraph Orquestacion
    sim[hs-simulation]
    post[hs-post]
    val[hs-validation]
  end
  subgraph Fisica
    hyd[hs-hydrology]
    surf[hs-surface]
    net[hs-network]
    coup[hs-coupling]
    gpu[hs-gpu]
    swmm[swmm-sys]
  end
  subgraph Datos
    proj[hs-project]
    res[hs-results]
    model[hs-model]
    mesh[hs-mesh]
    terr[hs-terrain]
    cad[hs-cad]
    gis[hs-gis]
    geo[hs-geometry]
    core[hs-core]
  end

  desktop --> ui & render & sim & proj & post & report
  worker --> sim
  cli --> sim & val & report & proj
  ui --> model & post & res
  render --> gis
  report --> post
  val --> post
  sim --> coup & surf & net & hyd & res & proj
  post --> res & model
  val --> sim & post
  coup --> surf & net
  surf --> hyd & mesh
  gpu --> surf
  sim --> gpu
  val --> gpu
  net --> swmm & model
  hyd --> model
  proj --> model & res & terr
  mesh --> terr & model
  model --> geo & core
  terr --> gis & geo
  cad --> geo
  gis --> core
  geo --> core
  res --> core
```

Reglas: `hs-render` nunca importa `hs-surface`/`hs-network`; `hs-surface` nunca importa `hs-render`/`hs-ui`. `hs-surface` no conoce a `hs-gpu`: define el trait `accel::Accelerator` y quien arma la corrida le pasa el dispositivo.

## 4. Separación de datos

| Categoría | Dueño | Persistencia | Mutabilidad |
|---|---|---|---|
| Datos de proyecto (metadatos, CRS) | hs-model | SQLite | Editable |
| Geometría (polígonos, líneas, red) | hs-model + hs-geometry | SQLite (WKB) | Editable |
| Terreno original | hs-terrain | GeoTIFF inmutable + hash | **Nunca se modifica** |
| Terreno de cálculo | hs-terrain | GeoTIFF derivado + log de operaciones | Regenerable |
| Hidrología y modelos 2D | hs-model | SQLite | Editable con undo/redo |
| Malla hidráulica | hs-mesh | Binario cacheado + parámetros | Regenerable |
| Estado de simulación | hs-simulation | Checkpoints binarios | Interno al worker |
| Resultados | hs-results | Zarr por corrida | Inmutable tras finalizar |
| Visualización (capas, colormaps, cámaras) | hs-ui | SQLite (tabla aparte) | Editable, nunca afecta cálculo |

Un objeto de biblioteca/visual sin propiedades hidráulicas completas tiene `hydraulic: None` y el ensamblador de simulación lo ignora explícitamente (y lo informa como advertencia).

## 5. Motor de superficie 2D

### 5.1 Etapa 1 — análisis estático del terreno (no hidrodinámico)
Priority-flood (Barnes 2014) para depresiones, D8 y D∞, acumulación de flujo, volumen/cota de llenado de depresiones, trayectorias. Resultados etiquetados en UI y en informes como **"análisis topográfico, no hidráulico"**.

Estado: implementado con D8 (Fase 3) y con D∞ para el área aportante (Fase 9). Las cuencas se delimitan con D8, que da a cada celda una sola salida. El borde del DEM y las celdas junto a NoData son salidas; allí la pendiente se prolonga hacia afuera para no crear falsos colectores a lo largo del borde.

### 5.2 Solver principal — SWE 2D
- Ecuaciones: aguas someras 2D en forma conservativa (h, hu, hv) con términos fuente de pendiente de fondo, fricción de Manning, lluvia neta e intercambio con red.
- Discretización: volúmenes finitos tipo Godunov en malla cartesiana; flujo numérico **HLLC**; **reconstrucción hidrostática** (Audusse 2004) → well-balanced (lago en reposo exacto) y positividad de h.
- Orden: 1er orden (robusto, base de validación); 2º orden opcional MUSCL + limitador minmod + Runge-Kutta 2 (Heun) [I sobre costo/beneficio en urbano].
- Tiempo: explícito, dt adaptativo por CFL (Courant ≤ 0.5 configurable), reducción global de dt.
- Fricción: tratamiento semi-implícito (punto implícito), con límite para no invertir el sentido del flujo.
- Seco/mojado: umbral h_dry configurable (p. ej. 1e-4 m en f64); velocidades anuladas bajo umbral; masa nunca se descarta (se conserva en h).
- Edificios: celdas bloqueadas (obstáculo sólido) o elevación de fondo; techo con aporte opcional dirigido a un punto de descarga.
- Bordes: pared, descarga libre (crítico/normal), caudal impuesto Q(t), nivel impuesto η(t), curva h-Q.
- Precisión: f64 en CPU. f32 en GPU con datum local.
- Diagnóstico por paso: dt, celda limitante, Froude máximo, celdas con h negativa corregida (debe ser 0), error de masa acumulado.

Estado (Fase 4): implementado en CPU f64, con estas diferencias respecto del diseño:
- Reconstrucción hidrostática de **Chen y Noelle (2017)** en lugar de Audusse: ésta frena láminas delgadas cuando el escalón entre celdas supera al tirante, el caso normal de lluvia sobre ladera.
- **Segundo orden por defecto**; el primero queda como opción.
- `h_dry` = 1e-5 m: el agua por debajo no se mueve, pero se conserva y puede infiltrar.
- Lluvia e infiltración se aplican cada 1 s, no en cada paso hidráulico.
- Edificios: sólo celdas bloqueadas; la lluvia del techo se reparte en las celdas vecinas.
- **Curva nivel–caudal** como borde de salida: el nivel es el promedio de las celdas mojadas del borde y el caudal se reparte según el tirante de cada una. Sobre el último punto rige el último caudal, con aviso.
- Validación: `docs/VALIDATION_REPORT.md`.

Estado (Fase 9):
- **Lo seco no se recorre**: cada fila guarda el tramo con agua y sus vecinas, y los pasos sólo pasan por ahí. El resultado es idéntico bit a bit.
- **Agua que sube un escalón**: la reconstrucción hidrostática da reposo exacto pero descarta la energía de velocidad del agua que se acerca a un escalón. Cuando el flujo sube, el tirante sobre el escalón se calcula ahora conservando la energía, sin pasar del crítico; en reposo es idéntica a la anterior. Además, la pendiente de segundo orden no se usa sobre un cordón aislado, porque lo levantaba. Caso de validación `cordon`.
- **Paso de tiempo**: también tiene en cuenta el nivel o caudal impuesto que rige al final del paso.
- **Celdas de borde con un solo vecino**: la reconstrucción pesa la pendiente por cuán mojado está ese vecino. Antes, una película de agua cuesta arriba cambiaba el flujo de golpe al cruzar `h_dry`.
- **Placa de video** (`hs-gpu`, ADR-008): optativa, sólo con las ecuaciones completas de segundo orden y malla uniforme. La CPU en f64 es la referencia.
- Limitación de f32: una película de menos de unos 0,04 mm puede no avanzar en la placa, porque su cambio por paso es menor que la unidad de volumen. El agua no se pierde.

### 5.3 Solver intermedio opcional — inercial local (Bates 2010)
Para dominios rurales grandes y flujo lento. Advertencia automática cuando Fr > 0.5 o pendientes fuertes.

Estado: implementado (`hs-surface/src/inertial.rs`), con el promedio espacial de de Almeida et al. (2012) y el caudal limitado al crítico, porque la ecuación no vale más allá. Comparte malla, bordes, infiltración, red y balance con el solver principal. El avance es de primer orden. Todo resultado lleva el aviso de aproximado, con el porcentaje de área mojada donde Fr > 0,5.

### 5.4 Malla
- MVP: cartesiana uniforme, tamaño independiente del DEM (remuestreo con estadística por celda: mínimo/medio/cota de cordón por línea de rotura).
- Detección de incompatibilidad: advertir si celda > 2× ancho de calle/cordón detectado, o si la celda es menor que la resolución del DEM (falsa precisión).
- Refinamiento local: **bloques anidados 2:1** (block-structured AMR estático) en Fase 9 [I]; no estructurada triangular sólo si los benchmarks lo justifican [I].

Estado (Fase 4): cartesiana uniforme con cota **promedio** por celda, y aviso si la celda es menor que la del DEM. Un cordón, muro o terraplén se agrega con una línea de quiebre (Fase 9): levanta la cota de las celdas que cruza, nunca la baja. La cresta queda de una celda de ancho. Se avisa si la celda es muy grande para las calles dibujadas.

Estado (Fase 9): bloques 2:1 fijos (ADR-005), optativos por modelo. `hs_mesh::Blocks` ubica cada grupo de 4 × 4 celdas; `Grid::len()` cuenta sólo las celdas que existen, y su posición y tamaño salen de `center(c)` y `size(c)`. Los resultados se guardan en el ráster de la malla fina: una celda grande ocupa varios píxeles iguales.

## 6. Acoplamiento 1D/2D

```
para cada ventana Δt_1D (p.ej. 1 s):
  sub-ciclar 2D con dt_CFL hasta completar Δt_1D
     ─ en cada subpaso, para cada conexión i:
         η2D = z_celda + h_celda ; H1D = carga nodo (estado de la ventana previa)
         Q_i = f(η2D, H1D, geometría, Cd, obstrucción)   # vertedero / orificio
         Q_i = limitar(Q_i, volumen disponible / dt)
         aplicar −Q_i·dt a la celda; acumular V_i += Q_i·dt
  swmm_setValue(NODE_LATFLOW, i, V_i/Δt_1D)          # [V] admite negativo
  swmm_step()
  leer NODE_OVERFLOW, NODE_HEAD → inyectar desbordes en celdas 2D en la siguiente ventana
  ledger: registrar V_i, desbordes, error SWMM (swmm_getMassBalErr)
```
Riesgos: oscilaciones con retraso de un paso → relajación/amortiguación configurable y límite de Δt_1D; validar con EA test 8A [I].

Estado (Fase 5, `hs-coupling`):
- **Ubicación**: cada sumidero, tapa y descarga al terreno va a la celda que la contiene; si está bloqueada, a la libre más cercana (hasta 3 celdas, con aviso).
- **Caudal de la boca**: menor entre vertedero y orificio según HEC-22, con `√(ΔH/d)` cuando el nodo está en carga (aproximación).
- **Límites por subpaso**: el agua de la celda y el volumen que iguala los dos niveles. La carga del nodo se estima con lo ya entregado en la ventana; por eso no hace falta relajación.
- **Paso de la red**: 0,2 veces el menor entre el límite de la onda en los conductos y el de la oscilación cámara–conducto. Se puede fijar en el modelo.
- **SWMM integra el caudal lateral por trapecios**: la mitad del volumen de una ventana entra en el paso siguiente. Ese volumen figura como agua en tránsito.
- **Cámaras** como almacenamientos de área real y conductos divididos en tramos de hasta 10 m (ADR-017).
- **Desbordes**: los nodos comunicados pueden superar la tapa y el agua sale por la boca. En los demás se pierde, y se informa cuánto y dónde.
- **Balance**: el volumen que cambia en la celda es el que se anota para la red; el intercambio no crea ni pierde agua. El error restante es el de SWMM.

## 7. Hidrología
- Modo **distribuido** (rain-on-grid): lluvia uniforme (MVP) → por celda: almacenamiento en depresiones → infiltración (método por material) → lluvia neta como fuente en el SWE.
- Modo **agregado**: subcuencas SWMM (reservorio no lineal) descargando a nodos o a celdas 2D.
- Interfaz preparada para lluvia espacialmente variable: `trait RainfallField { fn intensity(&self, t, cell) -> f64 }`; MVP implementa `UniformRainfall`.
- Infiltración: `enum InfiltrationModel { Horton{f0,fc,k,…}, GreenAmpt{ψ,Ks,Δθ}, CurveNumber{cn,…}, Constant{f} }` — parámetros tipados, unidades con `uom`, sin mezcla entre métodos.

## 8. Simulación y resultados
- GUI ↔ worker: IPC por named pipe (mensajes `postcard`) para control y progreso; datos de campo por archivos Zarr + memoria compartida para el último frame (vista "en vivo").
- Resultados: arrays por variable (h, u, v, η) chunked en (t, y, x) con compresión; máximos/tiempo de llegada/duración calculados en línea; red 1D como series temporales por elemento. Nunca se cargan todos los pasos en RAM.
- Checkpoints periódicos → reanudar o diagnosticar una corrida fallida.

Estado (Fases 4 y 5): `hs-simulation` incluye preparación, corrida, resultados y protocolo (JSON por línea en stdout; el trabajo entra por stdin). La interfaz usa de ese crate sólo la vista previa de malla, la lectura y el protocolo: toda corrida va en el worker. Resultados en GeoTIFF (ADR-016). Sin checkpoints.

Vista en vivo (Fase 6): el worker avisa cuántos instantes guardó (`Progress::saved`) recién cuando sus archivos están completos, y la interfaz los lee del disco. No hizo falta memoria compartida.

## 9. Visualización 3D (hs-render)
- Terreno: mosaicos de 64 × 64 celdas en un árbol cuaternario (`tiles.rs`). Cerca de la cámara se usa cada celda del DEM; de lejos, una de cada 2, 4, 8…, siempre que la separación en pantalla no pase de 3 píxeles. La transición entre niveles es continua y no deja grietas. Hasta 8192 puntos por lado; un DEM más grande se submuestrea y la vista lo avisa.
- Dentro del modelo se ve el fondo por celda que usó el cálculo, siempre completo. Los bloques de 128 × 128 celdas que quedan fuera de la pantalla no se dibujan.
- Agua, vectores y partículas: ADR-018.
- Red: tubos con el llenado medio según el nivel en sus extremos (libre, > 80 %, en carga), cámaras con su nivel. Se ve a través del terreno.
- Restricción: con Tirante o Velocidad el render no suaviza valores. En ningún modo extrapola ni inventa agua donde el solver tiene h ≤ umbral. El agua «Real» y la lluvia son efectos visuales (ADR-018).
- `hs-render` recibe vectores de números: no conoce corridas ni solvers. La escena la arma `apps/desktop/src/view3d.rs` con lo que lee `hs_simulation::frames`.
- `apps/desktop/src/playback.rs` es el reloj único de las vistas 2D y 3D. Lee hasta 8 instantes por adelantado y guarda hasta 768 MB.

### Postproceso (Fase 8)
- `hs-post` lee las corridas del disco: perfiles y caudal por una línea, comparación de dos corridas, peligrosidad, edificios alcanzados, mapas y gráficos SVG, tablas CSV. No conoce la interfaz ni el solver.
- `hs-report` arma el PDF (Typst) y codifica el video (ffmpeg externo). `video::Writer` recibe imágenes: el mapa 2D se dibuja allí y la Vista 3D llega ya dibujada desde `apps/desktop`.
- El caudal por una sección se estima con el tirante y la velocidad **guardados** en cada celda que cruza la línea. No es el flujo numérico de las caras: puede diferir unos puntos por ciento, y así se rotula.
- Dos corridas con mallas distintas se comparan en la más fina, y se avisa que parte de la diferencia es de la malla.
- La línea de comandos lee los proyectos con `ProjectStore::read`, que no toca el bloqueo ni la recuperación de una sesión abierta.

## 10. Persistencia y robustez
- Proyecto `Nombre.hsim/` (carpeta-paquete): `project.sqlite`, `terrain/`, `meshes/`, `runs/<id>/`, `backups/`, `logs/`.
- Guardado atómico (transacción SQLite WAL), autosave cada N minutos en archivo de recuperación, backups rotativos, `schema_version` + migraciones probadas.
- Exportar/importar a `.hsimz` (zip) para respaldo.
- Logs: `tracing` → archivo rotativo por sesión + log por simulación.

## 11. Riesgos principales
| Riesgo | Impacto | Prob. | Mitigación |
|---|---|---|---|
| Estabilidad del acoplamiento explícito SWMM↔2D | Alto | Media | Limitadores, relajación, EA 8A, Δt_1D pequeño |
| Precisión f32 en GPU | Alto | Media | Datum local, h como variable, comparación vs f64 obligatoria |
| egui insuficiente para UI CAD densa | Medio | Media | Encapsular UI en hs-ui; prototipo temprano de herramientas de edición; plan B Qt |
| Empaquetado GDAL en Windows | Medio | Media | Spike Fase 1 con vcpkg; fijar versión |
| DWG real del usuario no soportado por acadrust | Bajo | Media | ODA Converter |
| Alcance enorme para un desarrollador | Alto | Alta | MVP estricto, fases con criterios de salida |
| Falta de datos de validación urbana real | Medio | Media | EA benchmarks + comparación HEC-RAS/SWMM |
| Rendimiento de resultados (disco) en mallas grandes | Medio | Media | Intervalos de salida configurables, compresión, chunking |
