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
| `hs-model` | validación de nombre, referencias y uso de cada elemento | No se guardan modelos inválidos |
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
| `hs-terrain::hydro` | volumen de un pozo a mano, cada celda sale una sola vez, volumen de depresiones = relleno, cuencas que particionan el terreno, polígonos que conservan el área, laderas que salen por el borde, recorrido de una gota (plano, pozos, borde y huecos) | Análisis topográfico consistente |
| `hs-project` | migración a v4, hidrología ida y vuelta, rechazo de materiales inexistentes y datos inválidos | No se guardan modelos inconsistentes |

El contraste con SWMM valida la infiltración, no la lluvia neta como predicción de caudal: no hay tránsito.

## Cobertura agregada en Fase 4
Casos con solución exacta (ahora en `crates/hs-validation`; L1 relativo salvo indicación, valores medidos):

| Caso | Mallas | Error | Qué ejercita |
|---|---|---|---|
| Lago en reposo, lecho irregular con isla y obstáculos | 40×30 | velocidad < 1e-10 m/s | equilibrio, 1.º y 2.º orden |
| Ritter (rotura sobre seco) | 200 / 400 / 800 | 2,5 / 1,3 / 0,65 mm medio sobre 1 m | frente seco |
| Stoker (rotura sobre mojado) | 200 / 400 / 800 | 2,8 / 1,4 / 0,68 mm medio sobre 1 m | salto |
| Thacker (plano que rota, un período) | 50² / 100² / 200² | 4,9 / 1,3 / 0,5 % | seco/mojado 2D |
| MacDonald subcrítico | 50 / 100 / 200 | 0,11 / 0,04 / 0,015 % | fricción, caudal y nivel impuestos |
| MacDonald supercrítico | 50 / 100 / 200 | 0,08 / 0,06 / 0,07 % | fricción, descarga libre |
| Lámina delgada en ladera | 60 | < 0,5 % del tirante normal | escalones mayores que el tirante |
| Onda cinemática (lluvia sobre plano) | 50 | −2,7 / −1,5 / −1,0 % de caudal a 0,4 / 0,6 / 0,8 tc; < 0,2 % en equilibrio | lluvia y salida |

En MacDonald supercrítico el error casi deja de bajar al refinar. Con 200 celdas el resto (hasta 3 mm) está hacia el final del tramo, donde el perfil elegido es casi crítico (Froude ≈ 1) y el tirante es muy sensible; no cambia con más tiempo de simulación.

| Área | Tests | Qué garantizan |
|---|---|---|
| Balance | terreno rugoso con lluvia, infiltración, obstáculos, entrada y salida | Error relativo < 1e-11 |
| Infiltración 2D | contra el balance vertical de Fase 3; nunca más que el agua disponible | Mismo modelo que SWMM |
| Simetría | el mismo caso girado 90°, 180° y 270° | El esquema no distingue ejes |
| `hs-mesh` | cota promedio, NoData, recorte, techos que conservan lluvia, zonas, bordes, rechazos | La malla representa lo dibujado |
| `hs-simulation` | proyecto → resultados en disco: volumen de los mapas = balance, integral del hidrograma = volumen salido, corridas incompletas no listadas, capas en otro CRS | Lo guardado es lo calculado |
| `hs-project` | migración a v5, modelo 2D ida y vuelta exacta | No se guardan modelos inconsistentes |

## Cobertura agregada en Fase 5
| Caso (`crates/hs-coupling/tests`) | Resultado | Qué ejercita |
|---|---|---|
| Vaciado por orificio y por vertedero contra la solución exacta | dentro de 3 % | leyes de captación |
| Dos cubetas unidas por un conducto | mismo nivel (< 2 mm), sin oscilar; error 0,78 % | paso en los dos sentidos |
| Conducto tapado: todo el caudal sale por la tapa | caudal dentro de 1 %; error 0,65 % | excedencia |
| Captación aguas arriba y descarga sobre el terreno | se conserva en cada tramo | descarga a la superficie |
| Evento completo: lluvia, red en carga y vaciado | error 0,006 % (criterio 0,5 %) | balance conjunto |
| Mismo caso con pasos de 1, 0,5 y 0,25 s | la diferencia baja con el paso | convergencia |

El segundo y el tercero son llenados bruscos de conductos secos, el caso más exigente para SWMM: superan el criterio de 0,5 % de la hoja de ruta y se aceptan hasta 1 %.

| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-network` | caudal con Manning a superficie libre y en carga, obstrucción, cierre, tapas, división en tramos, ida y vuelta de todos los elementos, `.inp` ajenos, rutas con acentos | El motor recibe la red dibujada |
| `hs-coupling::layout` | bocas en celdas bloqueadas o fuera del dominio, tapas que no coinciden con el terreno | Los problemas de ubicación se avisan |
| `hs-simulation` | integral de las tablas = volúmenes del resumen, red desconectada = sin red, red en otro CRS y con caudal propio, corridas de la Fase 4 legibles | Lo guardado es lo calculado |
| `hs-project` | migración a v6, red ida y vuelta exacta | No se pierden datos |

Validación manual con un DWG real de AutoCAD (AC1032, 7 MB, 70 mil entidades en espacio modelo): lectura en <1 s, plano coherente en la vista 2D. No se versiona por ser un archivo del usuario. Halló dos defectos, ya cubiertos por tests: polilíneas cerradas sin área (se importan como líneas) y rayas espurias al dibujar trazos (ahora sin uniones).

## Cobertura agregada en Fase 6
| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-render` agua | color exacto de cada celda contra la escala; vecinas secas, umbral y celda aislada; interpolación entre instantes; 1 cm de agua a 1,2 km | No se dibuja agua donde no hay ni se pierde la que hay |
| `hs-render` partículas | desplazamiento = velocidad × tiempo simulado (< 1 mm en 3 m); quietas en pausa; estelas que no salen del agua | Los trazadores siguen el campo calculado |
| `hs-render` escena | fondo del modelo sólo dentro de la malla, edificios, red a través del terreno, flechas sólo con agua en movimiento, datos de otra malla rechazados | |
| `hs-simulation::frames` | instantes leídos durante la corrida = los finales; valores = GeoTIFF; serie en un punto; fondo rearmado en corridas viejas | La vista en vivo no lee archivos a medio escribir |
| `hs-vector` | prismas con patios: área exacta del techo y normales hacia afuera | |
| Reproducción (`apps/desktop`) | el reloj espera instantes no leídos; sólo interpola entre contiguos; escala sin picos aislados; niveles de la red | No se saltean ni inventan instantes |

Los tests de render se omiten si no hay adaptador gráfico (aviso en la salida). Medición, no criterio:
`cargo test --release -p hs-render --test scene -- --ignored --nocapture`.

Prueba manual con 960 000 celdas y 61 instantes: se reproduce entera sin saltear instantes, a 2 cuadros/s dibujando por software en 4 núcleos. **Falta medirlo en una placa de video**: es el criterio de salida de la fase.

## Cobertura agregada en Fase 7
`docs/VALIDATION_REPORT.md` tiene los casos, los criterios y los resultados.

```bash
cargo run --release -p hs-validation -- --list                 # casos
cargo run --release -p hs-validation -- ritter ea1             # algunos
cargo run --release -p hs-validation -- --fetch --report docs/VALIDATION_REPORT.md  # todos
```

- `cargo test` corre los casos cortos (`crates/hs-validation/tests/battery.rs`): un cambio que empeore el solver rompe la suite.
- Correr todos los casos y actualizar el informe cuando cambie el solver, el acoplamiento o la malla.
- Tests nuevos en `hs-surface`: entrada de agua junto a celdas fuera del dominio (cuatro lados, caudal y nivel), nivel impuesto en una esquina, llenado brusco.

## Cobertura agregada en Fase 8
| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-post` | perfil y caudal contra cuentas a mano, línea que sale de la malla o cruza un edificio, comparación con mallas iguales y distintas, límites de cada clase de peligrosidad, CSV con coma decimal | Lo informado sale de los archivos de la corrida |
| `hs-report` | dos informes iguales byte a byte, textos con caracteres especiales, MP4 (si hay ffmpeg) y PNG, cancelación sin restos | El informe es reproducible |
| `hs-project` | leer un proyecto abierto no toca su bloqueo ni su recuperación | La CLI no hace perder datos |
| `apps/cli` | recorrido completo: correr, listar, informe, CSV, comparación | |

## Cobertura agregada en Fase 9
| Área | Tests | Qué garantizan |
|---|---|---|
| `hs-gpu` | mismo caso que en la CPU, volumen exacto, bordes, red, máximos, los cuatro modelos de infiltración | La placa de video calcula lo mismo |
| Bloques (`hs-mesh`, `hs-surface`) | tamaños contiguos a lo sumo al doble, zonas que quedan finas, bloques iguales = malla uniforme, lago en reposo, flujo uniforme, volumen, refinar parte del dominio | Los cambios de tamaño no agregan agua ni la mueven |
| `hs-render` terreno | los niveles vecinos coinciden en su borde, sin grietas en 16 vistas, una torre de una celda se ve de cerca, vacíos sin dato | De lejos se simplifica, de cerca no |
| `apps/cli/tests/workspace.rs` | licencias de todo lo enlazado en Windows; el cálculo no depende de la visualización ni al revés | Reglas de `LICENSE_AUDIT` y `ARCHITECTURE` |

| `hs-surface` escalones | energía conservada al subir, reposo exacto, cordones y muros contra la corriente crítica (caso `cordon`), nivel impuesto que sube de golpe | El agua que pasa por encima de un cordón es la debida |
| `hs-mesh` cordones | sólo levantan, fuera de la malla no cambian nada, aviso de calles angostas | |
| `hs-terrain` D∞ | plano inclinado en cualquier ángulo, conservación del área | |
| `hs-project` | migración a v7, recuperación desde una versión anterior, dos ventanas, duplicado con terrenos | No se pierden datos |
| `apps/desktop` edición | escribir es un solo paso de deshacer y agregar es otro; nombres libres; nombre de carpeta válido | |
| `hs-validation` | un valor inválido o agua perdida hacen fallar el caso | La batería no esconde errores |

Los tests de placa de video usan el emulador si no hay otra, y se omiten si no hay ninguno.

Tiempo de una tormenta por etapas, en la placa: `cargo run --release -p hs-gpu --example tormenta [lado] [segundos]`.
Con 1 136 356 celdas en una RTX 3080 y un Ryzen 5 2600, por segundo simulado:

| Caso | Fuentes en la CPU | Fuentes en la placa |
|---|---|---|
| Sólo hidráulica | 11,2 ms | 8,8 ms |
| Con lluvia e infiltración | 33,5 ms | 9,0 ms |
| Con lluvia, infiltración y 40 bocas | 34,2 ms | 11,8 ms |

Es un terreno sintético con pasos de 0,12 s. Con agua más rápida los pasos son más cortos y la ventaja, menor.

## Política
- Cada módulo nuevo llega con tests; cada bug corregido, con un test que lo reproduce.
- Solvers: no se declara validada una capacidad que no tenga un caso en `docs/VALIDATION_REPORT.md`.
- Tolerancias de balance: ver `docs/VALIDATION_REPORT.md`.
