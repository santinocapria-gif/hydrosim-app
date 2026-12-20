# HYDROSIM — Investigación técnica (Fase 0)

Fecha: 2026-12-20 · Estado: borrador para aprobación

Convención de certeza usada en todos los documentos de Fase 0:

- **[V] Verificado**: comprobado en código fuente, repositorio oficial o documentación primaria durante esta fase.
- **[P] Posible**: técnicamente viable según conocimiento del dominio, no probado aún.
- **[I] Requiere investigación**: hay dudas reales; se resuelve con un spike/benchmark antes de comprometerse.
- **[D] Desarrollo propio**: no existe componente reutilizable adecuado; se implementa en Rust.

---

## 1. EPA SWMM

### 1.1 Hechos verificados
- **[V] Licencia: dominio público.** El README oficial (`USEPA/Stormwater-Management-Model`) declara: *"SWMM source code is written in the C Programming Language and released in the Public Domain"*. Se provee "as is". No se puede usar el logo/sello de EPA para sugerir aval.
- **[V] Última versión estable del motor: 5.2.4 (agosto 2023).** Existe rama `develop`. La documentación de la GUI ya menciona 5.3.0 (GUI separada, `USEPA/SWMM-GUI`); el motor 5.3 no fue verificado como release estable → **[I]**.
- **[V] API C exportada (`swmm5.h`, build 5.2)**: `swmm_open/start/step/stride/end/report/close`, `swmm_getValue`, `swmm_setValue`, `swmm_getSavedValue`, `swmm_getMassBalErr`, `swmm_getCount/getName/getIndex`, `swmm_getError/getWarnings`. Convención `__stdcall` + `__declspec(dllexport)` en Windows.
- **[V] Propiedades escribibles en tiempo de ejecución** (`swmm_setValue`, leído en `swmm5.c`): lluvia de pluviómetro (`GAGE_RAINFALL`), **caudal lateral de nodo (`NODE_LATFLOW`)**, **cota de descarga en outfalls (`NODE_HEAD`, sólo OUTFALL → la fija como FIXED)**, consigna de enlaces (`LINK_SETTING`: bombas, orificios, compuertas), paso de cálculo (`ROUTESTEP`).
- **[V] El caudal lateral impuesto por API admite valores negativos** y se contabiliza en el balance de masa de SWMM (`routing.c::addExternalInflows`: positivo → `massbal_addInflowFlow(EXTERNAL_INFLOW)`, negativo → `massbal_addOutflowFlow`). Esto habilita el acoplamiento bidireccional sin modificar el motor.
- **[V] Lectura de estado**: profundidad, carga, volumen, caudal de desborde de nodo (`NODE_OVERFLOW`), caudal/profundidad/velocidad de enlace.

### 1.2 Motor hidrológico de SWMM
- Subcuencas como reservorio no lineal (Manning sobre plano equivalente), almacenamiento en depresiones, % impermeable, infiltración Horton / Horton modificado / Green-Ampt / Green-Ampt modificado / Curva Número. **[V conocido del manual; código en `infil.c`, `runoff.c`, `subcatch.c`]**.
- Es *agregado* (lumped): no distribuye la lámina sobre el terreno. Útil para el modo "hidrología agregada" de HYDROSIM y como **referencia de validación** de nuestras rutinas de infiltración.

### 1.3 Motor hidráulico de SWMM
- Onda dinámica 1D (Saint-Venant) con nodos de almacenamiento, sobrecarga (Preissmann slot opcional desde 5.1/5.2), vertederos, orificios, bombas, outlets, secciones transversales estándar y especiales (transectos, formas personalizadas). **[V del manual]**.
- No tiene hidráulica superficial 2D. **[V]**.

### 1.4 Limitaciones de integración
- **[V por diseño del código]** Estado global en variables estáticas (`Node[]`, `Link[]`, flags `IsOpenFlag`…): **una instancia por proceso**, no reentrante, no thread-safe. Consecuencia: cada simulación (escenario) corre en su propio proceso worker.
- Entrada sólo por archivo `.inp` → HYDROSIM debe **generar `.inp`** desde su propio modelo (escritor propio en Rust, [D]).
- Unidades internas en pies; la API convierte a las unidades de caudal del `.inp`. Fijar siempre `FLOW_UNITS CMS` y validar conversiones en tests.
- Acoplamiento explícito con retraso de un paso: el intercambio se calcula con el estado del paso anterior → requiere control de estabilidad (ver §6).

### 1.5 Conclusión SWMM
**Reutilizar el motor de red 1D (Dynamic Wave) vía FFI estática** (compilado con `cc` desde fuente vendorizada, fijando versión 5.2.4). No reescribir la hidráulica de red en la primera etapa. Las rutinas de infiltración se **reimplementan en Rust** (necesitamos aplicarlas por celda 2D, no por subcuenca), usando el código público de SWMM como referencia y oráculo de tests.

---

## 2. HEC-RAS

- **[V] HEC-RAS es software del USACE de descarga gratuita; no se publica su código fuente.** Descarga pública ≠ código reutilizable. No hay nada que integrar como biblioteca.
- **[V] HEC-RAS 6.6** es la versión de producción reciente; **RAS 2025** es un programa nuevo en etapa **Alpha** (anunciado ~fines 2024; artículo USACE dic-2025), con mallado, terreno y rendimiento mejorados y nuevas funciones planificadas para 2026. Detalles de solver/GPU de RAS 2025: **[I]** (fuente primaria no accesible en esta fase).
- Conocido del dominio (no re-verificado hoy, **[P]**): 2D con ecuación de onda difusiva y SWE (Eulerian-Lagrangian / Eulerian), esquema **implícito** sobre malla no estructurada con subgrid bathymetry; resultados en **HDF5**; automatización 1D vía `HECRASController` (COM) y ecosistema Python (p. ej. `ras-commander`).
- **Uso propuesto: sólo como referencia externa de validación.** Correr los mismos casos en HEC-RAS 6.x de forma manual o automatizada, leer HDF5 con la crate `hdf5` y comparar. **No** acoplar HEC-RAS al runtime de HYDROSIM (licencia, cierre, dependencia de Windows/COM, sin API 2D paso a paso).

---

## 3. Solvers 2D de aguas someras de referencia

| Proyecto | Esquema | Plataforma | Licencia | Uso para HYDROSIM |
|---|---|---|---|---|
| SERGHEI-SWE | FV 1er orden, Riemann aumentado tipo Roe, Euler explícito, malla cartesiana uniforme, Kokkos (OpenMP/CUDA), MPI | C++ | **BSD [V]** | Referencia de diseño + benchmark cruzado |
| TRITON (ORNL) | FV explícito, multi-GPU | C++/CUDA/HIP | Open source **[V]**, licencia exacta **[I]** | Referencia de rendimiento GPU |
| LISFLOOD-FP 8 | Inercial local (ACC), DG2/FV1 en GPU | C++/CUDA | GPL-3 **[P]** | Referencia de validación; no copiar código |
| ANUGA | FV no estructurado (triángulos) | Python/C | Apache-2/otro **[I]** | Referencia para mallas no estructuradas |
| HEC-RAS 2D | Implícito, no estructurado | Propietario cerrado | Gratuito, sin fuente | Sólo validación |
| TELEMAC-2D | FE/FV | Fortran | GPL **[P]** | Sólo bibliografía |

**Conclusión [D]**: no existe un solver SWE en Rust, maduro, GPU, con licencia permisiva e integrable como biblioteca. Integrar un C++/CUDA (SERGHEI/TRITON) implicaría Kokkos/CUDA toolchain, MPI y un modelo de datos ajeno, y perdería el control de acoplamiento con SWMM y el balance de masa. **Se desarrolla un solver propio en Rust**, siguiendo esquemas publicados y validados (no inventados), y se usan SERGHEI/LISFLOOD-FP/HEC-RAS como oráculos.

### 3.1 Selección del esquema numérico
Comparativa (resumen; detalle en ARCHITECTURE §5):

| Esquema | Conservación | Sub/supercrítico | Seco/mojado | Costo | Veredicto |
|---|---|---|---|---|---|
| Direcciones D8/D∞ + llenado de depresiones | No es hidrodinámica | No | N/A | Muy bajo | **Etapa 1** (diagnóstico, no hidráulica) |
| Inercial local (Bates 2010) | Sí (FV) | Inestable en supercrítico / baja fricción | Bueno | Bajo | **Etapa intermedia opcional** para áreas rurales lentas |
| Onda difusiva | Sí | No | Bueno | Bajo, dt muy restrictivo a alta resolución | Descartado como solver principal |
| **SWE completas, FV Godunov, HLLC + reconstrucción hidrostática (Audusse 2004), explícito con CFL** | Sí, exacta a máquina | Sí, captura choques/resaltos | Positividad garantizada | Medio; altamente paralelizable | **Solver principal** |
| SWE implícito (tipo HEC-RAS) | Sí | Sí | Más complejo | Sistema lineal por paso; difícil en GPU | Evaluar más adelante para eventos largos [I] |

Justificación: en drenaje urbano con celdas de 1–5 m el paso explícito por CFL es pequeño pero el problema es local y masivamente paralelo; esta es la elección de TRITON, SERGHEI, HiPIMS, TUFLOW HPC e Infoworks 2D GPU. El esquema implícito gana con celdas grandes y eventos largos, no en el caso de uso principal. La fricción de Manning se trata **semi-implícita** (punto implícito) para evitar inestabilidad en láminas finas sin restringir dt.

---

## 4. GIS, CRS y terreno

- **GDAL** (licencia MIT/X) — lectura/escritura GeoTIFF/DEM, SHP, GeoPackage, DXF (driver OGR), reproyección de rasters (warp). Crate Rust `gdal` (georust) con versiones 0.18/0.19 **[V]**; en Windows requiere binarios GDAL (vcpkg u OSGeo4W). Riesgo de empaquetado **[I]**: hacer spike de build+instalador en Fase 1.
- **PROJ** (MIT) — transformaciones de coordenadas; viene con GDAL. Sistemas argentinos: POSGAR 2007 / Argentina fajas 1–7 (EPSG:5343–5349), POSGAR 98 (22171–22177), POSGAR 94 (22181–22187), Campo Inchauspe (22191–22197), POSGAR 2007 / CABA 2019 (9498). **[V] verificados contra `proj.db` de PROJ 9.6 (Fase 2)**; la versión inicial de este documento tenía invertidos los códigos de POSGAR 94 y 98.
- **QGIS** (GPL-2+) — no se integra; útil como herramienta externa del usuario para preparar/inspeccionar datos.
- **WhiteboxTools** (MIT, escrito en Rust) — algoritmos maduros de hidrología de terreno (priority-flood, D8, D∞, acumulación, cuencas). Opción: reutilizar algoritmos/consultar implementación con licencia compatible, o invocarlo como binario externo. **[I]** si se puede usar como biblioteca; si no, implementar en Rust los algoritmos publicados (Barnes et al. 2014 priority-flood; Tarboton 1997 D∞) [D].
- **TIN**: crate `spade` (Delaunay restringido, MIT/Apache) **[P]**.
- **DWG**:
  - `acadrust` (Rust puro, MPL-2.0) lee/escribe DXF R12+ y DWG R13–R2018, joven (0.x, 2026) **[V]**. Candidata con evaluación sobre archivos reales del usuario **[I]**.
  - Plan B: ODA File Converter (gratuito, propietario, externo) DWG→DXF. LibreDWG es GPL-3 (sólo como proceso externo).
- **DXF**: `acadrust` o crate `dxf` (MIT) **[P]**.

## 5. GPU (RTX 3080)

- **wgpu** (MIT/Apache): compute + render con un solo API, backends DX12/Vulkan en Windows. Sin dependencia del toolkit CUDA. **f64 en shaders no es portable** y la RTX 3080 tiene FP64 a 1/64 de FP32 → el kernel GPU será **f32**.
- **CUDA vía `cudarc`** [P]: máximo rendimiento y herramientas (Nsight), pero ata a NVIDIA y añade toolchain.
- **Decisión provisional**: ruta CPU de referencia en **f64 con rayon** (oráculo numérico) + kernel GPU en **wgpu/WGSL f32**. Habilitar GPU por defecto sólo tras benchmark que demuestre (a) speed-up ≥5× en mallas ≥1 M celdas y (b) diferencias con la ruta f64 dentro de tolerancia en todos los casos de validación. **[I]**
- Mitigación de f32: variables conservadas como profundidad `h` (no cota de superficie), cotas referidas a un datum local (restar mínimo del dominio), balance de masa acumulado en f64 en CPU (reducciones por bloques).

## 6. Acoplamiento 1D/2D (diseño basado en hallazgos verificados)

- Intercambio por conexión (sumidero, boca de tormenta, cámara): ecuaciones de **vertedero** (lámina baja) / **orificio** (sumergido) según cotas de superficie 2D y carga del nodo SWMM, con coeficientes y factor de obstrucción por elemento (patrón usado en PCSWMM 2D, TUFLOW, Infoworks; ref. EA benchmark test 8A).
- Superficie → red: `swmm_setValue(NODE_LATFLOW, +Q)`; red → superficie: `Q<0` o desborde `NODE_OVERFLOW` inyectado en la celda 2D. **[V que la API lo permite]**; estabilidad **[I]**.
- **Limitador de volumen**: |Q·dt| ≤ volumen disponible en la celda (o en el nodo) → no crear ni destruir agua.
- Sincronización: paso de red `Δt_1D` fijo; el 2D sub-cicla con su dt CFL y acumula volumen intercambiado; se aplica el promedio en la ventana. Registro de cada transferencia en un **libro de balance (f64)**.
- Desactivar "ponding" interno de SWMM en nodos acoplados (el desborde lo maneja el 2D).

## 7. Interfaz de escritorio y visualización

- **egui + eframe + egui_dock** (MIT/Apache) — modo inmediato, render sobre wgpu, docking maduro (egui_dock 0.19–0.21 [V]). Caso de éxito en ciencia: Rerun (visualizador multimodal egui+wgpu). Debilidades: tablas extensas y tipografía rica requieren más trabajo.
- **Qt 6 vía cxx-qt** (LGPL-3) [P]: docking y widgets maduros, pero puente C++/Rust complejo y build pesado en Windows.
- **Tauri (web UI)** [P]: UI rápida de construir, pero 3D en WebGL/WebGPU separado del proceso Rust → copias masivas de buffers; descartado para el visor.
- **Slint**: licencia GPL/royalty-free/comercial, ecosistema chico para vistas densas.
- **Bevy**: motor de juego ECS; UI de ingeniería inmadura y API inestable.
- **Motor 3D**: renderer propio sobre **wgpu** (terreno con LOD por tiles, superficie de agua derivada de `h+z`, mapas de color, vectores instanciados, partículas advectadas en compute shader usando el campo de velocidad del solver). No se usa un motor de juego.

## 8. Almacenamiento, informes y exportación

- Proyecto: **SQLite** (`rusqlite`, dominio público) en modo WAL para modelo y metadatos + rasters GeoTIFF + resultados en **Zarr v3** (`zarrs`, MIT/Apache) comprimidos por chunks (zstd). Alternativa HDF5 (`hdf5` crate, BSD, depende de libhdf5 C) [P].
- Informes PDF: **Typst** como biblioteca (Apache-2.0) [P]. Gráficos: `plotters` (MIT) / `egui_plot`.
- Video MP4: **ffmpeg** como proceso externo (LGPL/GPL según build) [P]; alternativa `openh264` (BSD) [I].

## 9. Bibliografía clave (a citar en el código y docs de cada módulo)

- Audusse et al. (2004) *A fast and stable well-balanced scheme with hydrostatic reconstruction for shallow water flows*. SIAM J. Sci. Comput.
- Toro (2009) *Riemann Solvers and Numerical Methods for Fluid Dynamics* (HLLC).
- Bates, Horritt & Fewtrell (2010) *A simple inertial formulation of the shallow water equations*. J. Hydrol.
- Barnes, Lehman & Mulla (2014) *Priority-flood*. Computers & Geosciences.
- Tarboton (1997) *D∞*. WRR.
- Néelz & Pender (2013) *Benchmarking the latest generation of 2D hydraulic modelling packages*. UK Environment Agency SC120002 (tests 1–8, incl. 8A acoplamiento 1D/2D).
- Rossman (2015/2022) *SWMM Reference Manual Vol. I (Hidrología) y Vol. II (Hidráulica)*. EPA.
- Caviedes-Voullième et al. (2023) *SERGHEI*. GMD 16, 977.
- Morales-Hernández et al. (2021) *TRITON*. Environ. Model. Softw.

## Fuentes consultadas en esta fase
- https://github.com/USEPA/Stormwater-Management-Model (README, `swmm5.h`, `swmm5.c`, `routing.c`, rama master)
- https://usepa.github.io/Stormwater-Management-Model
- https://ost.ecosyste.ms/projects/80847/releases
- https://www.dvidshub.net/news/555375/new-software-signals-shift-future-hydraulic-modeling
- https://wettingthewhetstone.substack.com/p/hec-ras-66-and-2025-alpha
- https://gmd.copernicus.org/articles/16/977/2023/
- https://www.ornl.gov/publication/triton-multi-gpu-open-source-2d-hydrodynamic-flood-model
- https://docs.rs/crate/gdal/latest · https://docs.rs/crate/acadrust/0.4.0 · https://docs.rs/crate/egui_dock/latest
- https://www.pistack.xyz/posts/2026-12-10-rust-gui-frameworks-egui-iced-slint-comparison/
