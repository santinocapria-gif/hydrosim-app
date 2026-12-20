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

## Política
- Cada módulo nuevo llega con tests; cada bug corregido, con un test que lo reproduce.
- Solvers: no se declaran validados sin los casos de referencia del roadmap (lago en reposo, Ritter/Stoker, Thacker, MacDonald, EA 2D benchmarks 1–8, 8A para 1D/2D).
- Tolerancias de balance: ver `docs/DEVELOPMENT_ROADMAP.md`.
