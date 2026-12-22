# HYDROSIM — Auditoría de licencias

Contexto: uso personal, no comercial, distribución no prevista. Aun así se mantiene una base de licencias permisivas para no bloquear decisiones futuras. Regla: **ninguna dependencia GPL se enlaza al binario**; GPL sólo como herramienta externa invocada como proceso.

| Componente | Licencia | Verificación | Modo de uso | Obligaciones | Estado |
|---|---|---|---|---|---|
| EPA SWMM 5.2.4 | Dominio público | [V] README oficial | Fuente vendorizada, enlace estático | Ninguna legal; no usar logo EPA; citar | ✅ |
| HEC-RAS | Gratuito, código cerrado (USACE) | [V] sin fuente pública | Sólo validación externa | Respetar términos de uso; no redistribuir; no ingeniería inversa | ✅ como referencia |
| GDAL | MIT/X | [P] reconfirmar al fijar versión | Dinámico (DLL) | Aviso de copyright; revisar drivers opcionales (algunos GPL/propietarios) al compilar | ⚠️ revisar build |
| PROJ | MIT | [P] | Dinámico | Aviso | ✅ |
| crate `gdal` / `gdal-sys` / `gdal-src` | MIT | [P] | Rust; GDAL 3.12.1 compilado desde fuente, estático, sólo drivers GTiff/GPKG/SHP/DXF/XYZ/AAIGrid/VRT/MEM/CSV | Aviso | ✅ (Fase 2) |
| crate `proj-sys` (`bundled_proj`) | MIT | [P] | PROJ 9.6.2 estático; `proj.db` se distribuye en `proj/` | Aviso | ✅ (Fase 2) |
| egui, eframe, egui_dock, egui_plot | MIT / Apache-2.0 | [V] egui Apache/MIT | Rust | Aviso | ✅ |
| wgpu 30 (`hs-render`, `hs-gpu`) | MIT / Apache-2.0 | [V] `cargo metadata` | Rust | Aviso | ✅ |
| rayon, serde, tracing, nalgebra, faer | MIT / Apache-2.0 | [P] | Rust | Aviso | ✅ |
| rusqlite / SQLite | MIT / dominio público | [P] | Rust + C estático | Ninguna | ✅ |
| zarrs | MIT / Apache-2.0 | [I] | Rust | Aviso | ⚠️ confirmar |
| spade | MIT / Apache-2.0 | [P] | Rust (TIN) | Aviso | ✅ (Fase 2) |
| sha2, rayon | MIT / Apache-2.0 | [P] | Rust | Aviso | ✅ (Fase 2) |
| glam, bytemuck, pollster | MIT / Apache-2.0 / Zlib | [V] `cargo metadata` | Rust | Aviso | ✅ (Fase 2; `hs-gpu`, Fase 9) |
| acadrust 0.6.9 | MPL-2.0 | [V] Cargo.toml del crate | Rust (`hs-cad`, sin features por defecto) | Cambios a *sus* archivos deben publicarse bajo MPL; nuestro código no se contamina. No se modifica | ✅ (Fase 2) |
| Dependencias de acadrust: nom, oem_cp, phf, byteorder, encoding_rs, memmap2, ryu, whichever | MIT / Apache-2.0 / BSD-3 (encoding_rs) / BSL-1.0 (ryu, alternativa) | [V] `cargo metadata` | Rust | Aviso | ✅ (Fase 2) |
| uuid, chrono, clap, anyhow, thiserror, serde_json, tempfile, cc | MIT / Apache-2.0 | [P] | Rust | Aviso | ✅ (Fase 1) |
| rfd (diálogos nativos) | MIT | [P] | Rust | Aviso | ✅ (Fase 1) |
| typst, typst-pdf, typst-layout 0.15.1 (`hs-report`) | Apache-2.0 | [V] `cargo metadata` | Rust | Aviso, NOTICE | ✅ (Fase 8) |
| typst-assets 0.15.1: fuentes Libertinus Serif, New Computer Modern, DejaVu Sans Mono; Foxit; perfiles ICC | Apache-2.0; las fuentes, OFL-1.1, GUST y Bitstream Vera/Arev; Foxit, BSD-3; perfiles ICC, CC0-1.0 | [V] `NOTICE` del crate | Incluidas en el binario | Avisos. La OFL no alcanza a los documentos hechos con la fuente | ✅ (Fase 8) |
| resvg, usvg 0.47 | Apache-2.0 / MIT | [V] `cargo metadata` | Rust | Aviso | ✅ (Fase 8) |
| krilla, hayagriva, codex y demás dependencias de Typst | MIT / Apache-2.0 / BSD / Unicode-3.0 | [V] `cargo metadata` | Rust | Aviso | ✅ (Fase 8) |
| png, base64 | MIT / Apache-2.0 | [V] `cargo metadata` | Rust | Aviso | ✅ (Fase 8) |
| WhiteboxTools | MIT | [P] | Evaluar | Aviso | ⚠️ confirmar |
| SERGHEI | BSD | [V] paper GMD | Sólo referencia | — | ✅ |
| LISFLOOD-FP | GPL-3 | [P] | **Sólo referencia, no copiar código** | — | ⛔ no integrar |
| TELEMAC | GPL | [P] | Sólo bibliografía | — | ⛔ no integrar |
| LibreDWG | GPL-3 | [V] GNU | Sólo proceso externo, último recurso | — | ⚠️ |
| ODA File Converter | Propietario gratuito | [P] | Herramienta externa instalada por el usuario | Términos ODA | ⚠️ |
| ffmpeg | LGPL-2.1 / GPL (según build) | [P] | Proceso externo que instala el usuario | Ninguna: no se distribuye ni se enlaza | ✅ (Fase 8) |
| Qt (si se adopta) | LGPL-3 | [P] | Dinámico | Enlace dinámico, permitir reemplazo | sólo si se cambia UI |
| Triangle (mallador) | No libre para uso comercial | [P] | **No usar** | — | ⛔ |
| Gmsh | GPL | [P] | Sólo externo | — | ⛔ en binario |

### Datos de validación
Procedencia y atribución completas en `validation/README.md`.

| Datos | Licencia | Verificación | Uso | Estado |
|---|---|---|---|---|
| Casos 2D de la Environment Agency (entradas) | OGL v3.0 | [V] registro de Benchmark1d2d | En el repositorio, con atribución | ✅ |
| Resultados de HEC-RAS, TELEMAC-2D, ANUGA y LISFLOOD-FP (Benchmark1d2d) | Apache-2.0 | [V] LICENSE | En el repositorio. Son números, no código: la GPL de TELEMAC y LISFLOOD no los alcanza | ✅ |
| ANUGA, resultados del caso EA 4 | Apache-2.0 | [V] LICENSE | En el repositorio | ✅ |
| Rubinato et al., intercambio por boca de cámara | CC BY 4.0 | [V] registro de Benchmark1d2d | En el repositorio, con atribución | ✅ |
| Monai (CRIEPI) y Merewether (WRL, UNSW) | Sin licencia general | [V] repositorio de ANUGA | Se bajan aparte, no se redistribuyen | ⚠️ sólo local |
| Informe SC120002 | Todos los derechos reservados | [V] | No se copia nada | ⛔ |

## Procedimiento continuo
1. `apps/cli/tests/workspace.rs` controla en cada `cargo test` la licencia de todo lo que se enlaza en Windows, con lista blanca: MIT, Apache-2.0, BSD, ISC, Zlib, BSL-1.0, MPL-2.0, Unicode-3.0, dominio público/Unlicense/CC0, y OFL/Ubuntu para las fuentes.
2. Toda dependencia nueva se agrega a esta tabla en el mismo commit.
3. Pendiente si algún día se distribuye: `THIRD_PARTY_NOTICES.md` generado con `cargo-about`, junto al instalador. Hoy el uso es personal.
4. Ninguna línea de código copiada de proyectos GPL o propietarios. Las implementaciones de algoritmos publicados citan el artículo, no el código.
