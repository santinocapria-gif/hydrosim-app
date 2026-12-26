# HYDROSIM — Decisiones tecnológicas (ADR resumidos)

Estado de cada ADR: **Propuesta** hasta aprobación del usuario.

## ADR-001 Rust como lenguaje principal
- **Decisión**: Rust (edición 2024, toolchain estable fijada con `rust-toolchain.toml`, target `x86_64-pc-windows-msvc`).
- **Razones**: rendimiento nativo, seguridad de memoria en código numérico concurrente, rayon/wgpu maduros, FFI C directa para SWMM/GDAL.
- **Excepciones aceptadas**: C (SWMM, GDAL, PROJ, SQLite) vía FFI; WGSL para kernels GPU.

## ADR-002 Red de drenaje 1D: EPA SWMM 5.2.4 vía FFI
- **Decisión**: vendorizar fuente, compilar estático con `cc`, exponer API segura en `hs-network`.
- **Razones**: dominio público [V]; API paso a paso con `setValue(NODE_LATFLOW)` que admite negativos y registra balance [V]; estándar profesional ampliamente validado.
- **Consecuencias**: una simulación por proceso (estado global) → worker separado; HYDROSIM genera `.inp`; parche mínimo sólo si es imprescindible, documentado y con tests.
- **Alternativa rechazada**: reescribir onda dinámica en Rust (meses de trabajo sin ventaja en la primera etapa). Reevaluar en Fase 9 si el acoplamiento lo exige.

## ADR-003 HEC-RAS sólo como referencia de validación
- **Razones**: código cerrado [V]; sin API 2D paso a paso; términos de uso.
- **Uso**: `hs-validation` compara con resultados publicados de HEC-RAS 7.0.1 (Benchmark1d2d, Apache-2.0). No hace falta tener HEC-RAS ni leer sus archivos.

## ADR-004 Solver 2D propio: FV Godunov HLLC + reconstrucción hidrostática, explícito
- **Razones**: conservación exacta, captura sub/supercrítico y frentes secos, well-balanced, masivamente paralelo (CPU/GPU); esquema estándar en la literatura y en TRITON/SERGHEI/HiPIMS. Ninguna biblioteca Rust equivalente; integrar C++/CUDA externo perdería control del acoplamiento y del balance.
- **Riesgos**: dt pequeño en celdas finas con láminas profundas; mitigado con GPU y sub-ciclado.
- **Pendiente [I]**: 2º orden MUSCL; implícito para eventos largos.

## ADR-005 Malla estructurada cartesiana primero
- **Razones**: simplicidad, coalescencia de memoria en GPU, rasterización directa de DEM y obstáculos, verificación sencilla.
- **Evolución**: bloques anidados 2:1; no estructurada sólo con benchmark que muestre ventaja.
- **Bloques 2:1, implementados (Fase 9)**: grupos de 4 × 4 celdas que pueden ser 2, 4 u 8 veces más grandes. Son fijos durante la corrida. Se agrandan sólo donde el desnivel que no sigue un plano es menor que el admitido y no hay contorno, edificio, cambio de material, boca de la red ni polígono «Zona de detalle». Entre vecinos, incluso en diagonal, el tamaño cambia a lo sumo al doble.
  - Con grupos de 8 × 8 los márgenes ocupaban casi todo el dominio; con 4 × 4, EA 4 pasa a usar el 18 % de las celdas.
  - El mismo esquema numérico en todas las caras: con todos los bloques finos el resultado es idéntico bit a bit al de la malla uniforme. El volumen cierra al redondeo y el lago en reposo queda quieto a través de los cambios de tamaño.
  - **Es una aproximación optativa**: una celda grande tiene más error de truncamiento. El caso `bloques` del informe de validación mide cuánto. No se combina con la ecuación inercial ni con la placa de video.

## ADR-006 GUI: egui + eframe + egui_dock
- **Razones**: Rust puro, MIT/Apache, docking maduro, comparte dispositivo wgpu con el viewport 3D (sin copias), iteración rápida con Claude Code, precedente en visualización científica (Rerun).
- **Riesgos**: tablas grandes y edición de texto rica. Mitigación: hs-ui aislado; prototipo temprano.
- **Alternativa**: Qt 6 + cxx-qt (LGPL) si en Fase 1–2 egui no satisface la UX CAD.

## ADR-007 Render 3D propio sobre wgpu
- **Razones**: control total sobre derivación agua←resultados; compute + render en un API; backends DX12/Vulkan en Windows.
- **Rechazados**: Bevy (motor de juego, API inestable), three.js/Tauri (copias de buffers entre procesos), VTK (C++, integración pesada).

## ADR-008 GPU: wgpu compute (f32) con ruta CPU f64 obligatoria
- **Razones**: portable, sin toolkit CUDA, mismo contexto que el render.
- **Criterio de activación**: benchmark reproducible ≥5× vs CPU en ≥1 M celdas y concordancia con f64 en toda la batería de validación.
- **Plan B**: CUDA vía `cudarc` si wgpu no alcanza el objetivo.
- **Implementado (Fase 9, `hs-gpu`)**: el mismo esquema de segundo orden, en f32. La lluvia y la infiltración también se calculan en la placa; la red y el balance siguen en la CPU en f64.
  - Al principio la lluvia y la infiltración quedaban en la CPU. Con 1 millón de celdas, llevar y traer los tirantes en cada segundo simulado ocupaba dos tercios del tiempo.
  - Los acumulados del suelo se llevan en unidades enteras más un resto, y los incrementos se calculan directamente: restar dos acumulados casi iguales en f32 no alcanza.
  - El agua de cada celda se guarda en unidades enteras y cada cara resta de un lado lo que suma del otro: el volumen no se pierde por redondeo.
  - Las cotas se guardan sobre un nivel de referencia, en metros enteros más un resto: así f32 no las redondea.
  - Los pasos se envían en tandas de unos 0,1 s: Windows corta las que pasan de 2 s.
- **Activación**: la app no la supone. «Probar la placa» mide las dos rutas en la computadora del usuario con 62 500 y con 1 millón de celdas, y sólo queda habilitada si alcanza 5× con 1 millón y los resultados concuerdan. `hydrosim gpu` hace lo mismo sin interfaz.
- **Estado del criterio**: la concordancia se comprobó con la batería sobre un emulador (`hydrosim-validate --gpu`; ver el informe de validación). En una RTX 3080 contra un Ryzen 5 2600, 47 veces más rápido con 1 millón de celdas (22/12/2026).

## ADR-009 GIS: GDAL + PROJ
- **Razones**: estándar de facto, MIT, soporta GeoTIFF/SHP/GPKG/DXF y todos los CRS argentinos.
- **Resultado del spike (Fase 2)**: GDAL 3.12.1 y PROJ 9.6.2 se compilan **desde fuente y se enlazan estáticamente** con `gdal-src`/`proj-sys` (sin DLLs ni vcpkg). Requisitos de build: CMake y el binario `sqlite3` (para generar `proj.db`). En ejecución sólo hace falta `proj/proj.db` junto al ejecutable (`hs_gis::init`).
- **Consecuencia**: `rusqlite` fijado en 0.37 para compartir `libsqlite3-sys` (<0.36) con `gdal-src`; una sola SQLite enlazada.
- **Hallazgo**: los códigos EPSG de POSGAR 94 (22181–22187) y POSGAR 98 (22171–22177) estaban invertidos en la investigación inicial; ahora los verifica un test contra `proj.db`.

## ADR-010 CAD: acadrust (MPL-2.0) con ODA File Converter como plan B
- **Probado** con un DWG real de AutoCAD (AC1032, 7 MB). Está en coordenadas locales: no hay georreferenciación de planos.

## ADR-011 Persistencia: carpeta-paquete con SQLite + GeoTIFF + Zarr
- **Razones**: transacciones atómicas, migraciones versionadas, resultados chunked comprimidos sin cargar todo en RAM.
- **Serialización**: serde; JSON/TOML para bibliotecas editables; `postcard` para IPC y checkpoints.

## ADR-012 Procesos: GUI + worker + CLI
- **Razones**: aislamiento de fallos, SWMM de instancia única, corridas en paralelo, ejecución headless para validación.

## ADR-013 Informes y exportación
- PDF con Typst (lib), gráficos propios en SVG, CSV nativo, MP4 con ffmpeg externo.
- **Implementado en Fase 8** (`hs-post` calcula y dibuja; `hs-report` arma el PDF y el video):
  - **Mismo archivo, byte a byte**: el PDF lleva la fecha de la corrida, no la del momento, y sólo las fuentes incluidas en `typst-assets`. Dos informes iguales vienen de la misma corrida y las mismas opciones.
  - Gráficos SVG propios en lugar de plotters: 300 líneas, sin dependencia, los mismos en el informe de validación.
  - **ffmpeg no se distribuye**: se usa el instalado (`HYDROSIM_FFMPEG` o el `PATH`). Si no está, se guardan imágenes PNG numeradas. Así su licencia no alcanza al programa.
  - Un cuadro por instante guardado, sin interpolar: el video muestra sólo lo calculado.
- **Peligrosidad**: clases H1 a H6 de la guía australiana AIDR 7-3 (2017), con el máximo simultáneo de tirante por velocidad. Es una clasificación publicada, no una norma argentina.

## ADR-014 Calidad
- `cargo test` + `nextest`, `proptest` para invariantes (masa, positividad), `criterion` para benchmarks, `insta` para snapshots de informes, `clippy -D warnings`, `cargo-deny` (licencias + capas), CI en GitHub Actions `windows-latest`.

## ADR-015 Unidades
- SI interno (m, s, m³/s) con crate `uom` en interfaces públicas; conversiones sólo en bordes (importación, UI, `.inp`).

## ADR-016 Resultados 2D en GeoTIFF
- **Decisión**: cada instante y cada máximo es un GeoTIFF Float32 comprimido; series en CSV. Reemplaza provisoriamente a Zarr (ADR-011).
- **Razones**: se abren directamente en QGIS para revisar el solver, sin dependencia nueva; la app muestra un instante por vez.
- **Límite**: hasta 1000 instantes por corrida. Leer una celda en todo el tiempo obliga a abrir todos los archivos.
- **Revisado en Fase 6: se mantiene.** Un mapa de 1 M de celdas se lee en 16 a 21 ms y se escribe en unos 100 ms (4 núcleos). Los tres mapas de un instante se leen a la vez, en segundo plano y por adelantado. En una corrida real de 960 000 celdas y 61 instantes (180 MB): 33 a 38 ms por instante, y 155 ms la curva completa de un punto, que lee sólo un bloque de cada archivo. Un formato propio leería más rápido, pero duplicaría los datos o dejaría de abrirse en QGIS.
- **Revisar** si hacen falta mallas de más de 10 M de celdas o más de 1000 instantes (Fase 9).

## ADR-017 Representación de la red en SWMM
- **Decisión**: cámaras como `STORAGE` de área constante, `SURCHARGE_METHOD SLOT`, conductos divididos en tramos de hasta 10 m y paso fijo.
- **Razones** (medido en `hs-coupling/tests` y `hs-network/tests`):
  - En una `JUNCTION`, SWMM usa un área ficticia que no figura en su volumen; el acoplamiento necesita saber cuánta agua hay en cada nodo.
  - Con `EXTRAN`, un conducto lleno sigue aportando superficie libre a un `STORAGE` y el agua que sube no se cuenta: 3,1 % de error con un conducto tapado, contra 0,65 % con `SLOT` (tramos de 10 m).
  - El volumen perdido al llenar un conducto seco es proporcional al largo del tramo: 1,6 / 0,65 / 0,32 % con 40 / 10 / 5 m.
- **Costo**: con `SLOT` la sección en carga crece con la presión y la pérdida por fricción sale hasta 5 % menor que Manning. Con `EXTRAN` coincide (0,03 %), pero se priorizó conservar el agua.
- **Captación**: ecuaciones de HEC-22 (las mismas que usa SWMM 5.2), con el tirante del modelo 2D en vez de las fórmulas de eficiencia en pendiente.
- **Revisado en Fase 7**: tres casos acoplados con solución exacta y un ensayo de laboratorio lo confirman. EA 8A sigue pendiente por falta de datos.

## ADR-018 Superficie del agua en la GPU
- **Decisión**: fondo y dos instantes van como texturas de una celda por texel. Los vértices son las esquinas de celda y se calculan en el shader; no hay malla en memoria. Las partículas se mueven en un compute shader.
- **Qué se dibuja**: sólo celdas con tirante ≥ umbral (1 cm por defecto, editable). El color usa el valor exacto de la celda. La cota de cada esquina promedia sólo las celdas mojadas que la tocan: es para que la superficie sea continua, no cambia ningún valor mostrado.
- **Tiempo**: entre dos instantes guardados se interpola linealmente, sólo si los dos están leídos, y la interfaz lo indica. Nunca más allá del último. El reloj espera la lectura, no saltea instantes.
- **Aspecto real**: efecto visual, no un resultado; la interfaz lo dice y no muestra escala. La dirección es la calculada y la rapidez crece con la velocidad, pero el tamaño y el paso de las ondas se adaptan a la distancia para que se vean. Interpola tirante y velocidad entre centros de celda; la orilla se desvanece dentro de la última celda mojada, nunca en una seca.
- **Lluvia**: la cantidad de gotas depende de la intensidad del instante sobre la del pico de esa tormenta. No interviene en el cálculo. Con Tirante o Velocidad no se vela la imagen, para no alterar los colores de la escala.
- **Partículas**: avanzan con la velocidad del agua durante el tiempo simulado (punto medio, hasta 64 subpasos por cuadro). Mueren al llegar a seco.
- **Profundidad invertida** en `f32`: con la convencional, 1 cm de agua se confundía con el fondo al ver un modelo de 600 m entero.
- **Límite**: 8192 celdas por lado, el tamaño de textura garantizado.
