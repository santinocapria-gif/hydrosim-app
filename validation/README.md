# Datos de validación

Los usa `crates/hs-validation`. Los resultados están en `docs/VALIDATION_REPORT.md`.

```bash
cargo run --release -p hs-validation -- --list           # casos
cargo run --release -p hs-validation -- ea1 ea2          # algunos
cargo run --release -p hs-validation -- --fetch --report docs/VALIDATION_REPORT.md  # todos + informe
```

## Lo que está en el repositorio (`data/`)

| Carpeta | Qué es | Origen | Licencia |
|---|---|---|---|
| `ea1`, `ea2`, `ea4`, `ea5`: `terrain.tif`, `inflow.csv`, `boundary_level.csv`, `output_points.csv`, `active_area.csv` | Datos de entrada de los casos 2D de la Environment Agency (SC120002) | `Benchmarking_Model_Data.zip`, tomados de Benchmark1d2d | Open Government Licence v3.0 |
| `ea*/engines.json` | Niveles calculados por HEC-RAS 7.0.1, TELEMAC-2D 9.1.1, ANUGA 4.0.1 y LISFLOOD-FP 8.3 | [scott-jeffers/benchmark1d2d](https://github.com/scott-jeffers/benchmark1d2d), commit `e2c84018` | Apache-2.0 |
| `ea4/anuga_1min.csv` | Niveles y velocidades de ANUGA (DE1) | [GeoscienceAustralia/anuga_core](https://github.com/GeoscienceAustralia/anuga_core), commit `2eb1c9b8` | Apache-2.0 |
| `coupled/A12-*.json` | Definición y solución exacta de tres casos acoplados | Benchmark1d2d | Apache-2.0 |
| `rubinato/steady_exchange.csv` | Caudal medido por una boca de cámara en laboratorio | Rubinato et al., Universidad de Sheffield, vía Benchmark1d2d | CC BY 4.0 |

*Contains public sector information licensed under the Open Government Licence v3.0.*

Los terrenos conservan sus valores. Se guardaron como GeoTIFF con el sistema EPSG:27700 sólo como
soporte: las coordenadas de estos casos son locales. Los niveles de los otros motores se
reescribieron en un solo archivo por caso, sin cambiar los números.

## Lo que se baja aparte (`external/`)

`--fetch` baja 63 archivos del repositorio de ANUGA y comprueba su suma SHA-256
(`external.txt`). No se versionan porque sus dueños permiten publicarlos allí, pero no consta un
permiso general para redistribuirlos:

- **Monai** (Okushiri, 1993): ensayo a escala 1:400, © CRIEPI.
- **Merewether** (Newcastle, 2007): © Water Research Laboratory, UNSW.

## Lo que no se usó

- El informe SC120002 y sus figuras: todos los derechos reservados.
- Los datos de los casos EA 3, 6A, 6B, 7, 8A y 8B: el sitio que los publica no es accesible desde el
  entorno de desarrollo. Ver las capacidades sin validar en el informe.
