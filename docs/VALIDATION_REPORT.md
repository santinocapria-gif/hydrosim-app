# Informe de validación

Qué se comprobó de los motores de HYDROSIM, contra qué y con qué resultado. Las secciones de
resultados las escribe el programa: no se editan a mano.

```bash
cargo run --release -p hs-validation -- --fetch --report docs/VALIDATION_REPORT.md
```

## Resumen

<!-- resumen -->
| Caso | Contra qué | Resultado |
|---|---|---|
| [Lago en reposo](#reposo) | Solución exacta | Cumple |
| [Rotura de presa sobre lecho seco (Ritter)](#ritter) | Solución exacta | Cumple |
| [Rotura de presa sobre lecho mojado (Stoker)](#stoker) | Solución exacta | Cumple |
| [Plano que rota en un cuenco (Thacker)](#thacker) | Solución exacta | Cumple |
| [Canal con fricción (MacDonald)](#macdonald) | Solución exacta | Cumple |
| [Flujo sobre una lomada, con y sin resalto](#lomada) | Solución exacta | Cumple |
| [Agua que pasa sobre un cordón o un muro](#cordon) | Solución exacta | Cumple |
| [Resalto oblicuo contra una pared](#resalto-oblicuo) | Solución exacta | Cumple |
| [Lámina delgada en una ladera](#lamina) | Solución exacta | Cumple |
| [Cámara que rebalsa sobre una calle](#camara-calle) | Solución exacta | Cumple |
| [Patio inundado que desagota por un conducto](#patio-conducto) | Solución exacta | Cumple |
| [Rebalse y retorno por la misma cámara](#ida-vuelta) | Solución exacta | Cumple |
| [Captación por una boca de cámara (Rubinato)](#rubinato) | Ensayo de laboratorio | Cumple |
| [Ola sobre la costa de Monai](#monai) | Ensayo de laboratorio | Cumple |
| [Inundación urbana de Merewether, 2007](#merewether) | Inundación medida | Cumple |
| [EA 1 · Llenado de una zona desconectada](#ea1) | Otros motores | Cumple |
| [EA 2 · Llenado de hondonadas](#ea2) | Otros motores | Cumple |
| [EA 4 · Avance sobre una llanura](#ea4) | Otros motores | Cumple |
| [EA 5 · Rotura de una presa en un valle](#ea5) | Otros motores | **No cumple** |
| [Ecuación inercial local](#inercial) | Otros motores | **No cumple** |
| [Celdas más grandes donde el detalle no hace falta](#bloques) | Estudio propio | **No cumple** |
| [Tamaño de celda en un valle real](#convergencia) | Estudio propio | Cumple |
| [Qué datos y parámetros pesan más](#sensibilidad) | Estudio propio | Cumple |
<!-- /resumen -->

**Cómo leerlo.** Los tipos de comparación no valen lo mismo:

- *Solución exacta*: prueba que las ecuaciones están bien resueltas en ese régimen.
- *Laboratorio* y *crecida real*: prueban que las ecuaciones representan el fenómeno, con el error propio
  de lo medido.
- *Otros motores*: muestra que HYDROSIM da lo mismo que programas usados en la práctica. **No prueba
  que todos tengan razón.**
- *Estudio*: no hay un valor correcto; mide cuánto pesan la malla y los datos.

Los límites se fijaron antes de correr cada caso. Las excepciones están dichas en el caso.

**Los casos que no cumplen.**

- *EA 5.* En el punto 6, HYDROSIM se aparta del grupo 13,3 cm y el motor más apartado, 13,1 cm. El nivel máximo
  y la llegada sí caen dentro del rango de los otros. En ese valle angosto el máximo varía hasta 10 cm entre
  celdas de 50, 25 y 12,5 m (ver el estudio de tamaño de celda): los 0,2 cm que faltan son mucho menos de lo
  que pesa la malla. El límite no se aflojó.
- *Ecuación inercial local.* Coincide con LISFLOOD-FP, que resuelve lo mismo, en EA 2 y EA 4. Se aparta en dos
  lugares: de las ecuaciones completas, hasta 5 cm en EA 2, por la aproximación; y de LISFLOOD-FP, 10 cm en el
  punto 6 de EA 5, un tramo rápido donde la ecuación no vale (los demás motores también difieren allí entre
  sí en 29 cm). Por eso no es la opción por defecto y cada resultado lo avisa.
- *Celdas más grandes.* El criterio pedía el mismo nivel que con todas las celdas chicas, y no se logra: cambia hasta
  4 cm en EA 2 y 10 cm en EA 5, y la llegada del agua, hasta 2,7 horas en EA 2 (de 48). La causa es el error
  propio de una celda grande y no el cambio de tamaño, que en las soluciones exactas no agrega error; salvo en
  un punto de EA 4, el resultado queda más cerca del de celdas chicas que el de una malla toda gruesa. Es una
  opción para tantear: el resultado final conviene hacerlo con todas las celdas chicas. Si se agrandan pocas,
  además tarda más (EA 5): el programa lo avisa.

## Qué puede y qué no puede cada motor

### Superficie 2D

| Situación | Estado | Respaldo |
|---|---|---|
| Agua quieta sobre terreno irregular | Validado | Lago en reposo, EA 1 |
| Rotura de presa, frentes sobre seco y sobre mojado | Validado | Ritter, Stoker, Thacker |
| Flujo permanente con fricción, sub y supercrítico | Validado | MacDonald, lomada |
| Resalto hidráulico | Validado | Lomada, resalto oblicuo |
| Agua que pasa por encima de un cordón, un muro o un terraplén | Validado como corriente promediada en la vertical | Cordón o muro |
| Lámina delgada en ladera | Validado | Lámina, onda cinemática (`hs-surface`) |
| Inundación lenta de una llanura y llenado de bajos | Coincide con cuatro motores | EA 1, EA 2, EA 4 |
| Crecida rápida en un valle | Coincide con cuatro motores en 6 de 7 puntos | EA 5 |
| Flujo lento con la ecuación inercial local | Aproximado: coincide con LISFLOOD-FP; con las completas, hasta 5 cm de diferencia en EA 2 | Ecuación inercial local |
| Celdas de distinto tamaño en una misma malla | Aproximado: hasta 10 cm frente a todas chicas | Celdas más grandes |
| Cálculo en la placa de video | Concuerda con la CPU, parte en una RTX 3080 y parte en un emulador | `--gpu` (abajo) |
| Trepada de una ola sobre una costa irregular | Contrastado con laboratorio | Monai |
| Calle inundada entre casas | Contrastado con marcas de una crecida | Merewether |

Límites:

- **Paredes en diagonal.** La malla es cuadrada: un muro oblicuo queda escalonado. En el resalto oblicuo
  el error pasa de 0,01 % a cerca de 1 %. Un edificio más angosto que dos celdas no está representado.
- **El tamaño de celda pesa.** Ver el estudio de convergencia: hay que repetir la corrida con otra celda antes
  de sacar conclusiones.
- **Agua poco profunda.** Las ecuaciones suponen presión hidrostática y velocidad pareja en la vertical. No valen
  al pie de una caída, contra una pared que recibe un chorro ni sobre un vertedero de cresta aguda.
- **Curva nivel-caudal** como borde: el caudal sale como dice la curva (probado en `hs-surface`). Que la curva
  represente la obra es responsabilidad de quien la carga.
- **Placa de video**: los 13 primeros casos corridos con `--gpu` en una RTX 3080 y los seis siguientes (Monai,
  Merewether, EA 1, 2, 4 y 5) sobre un emulador, el 22/12/2026. Dan el mismo veredicto que en la CPU, salvo el lago en
  reposo: allí queda una velocidad de 0,04 mm/s, el redondeo de 32 bits, y no cumple el límite pensado para 64 bits. El
  volumen cierra dentro de 1e-8. La lluvia y la infiltración en la placa dan lo mismo que en la CPU dentro de 0,1 %
  (test `infiltration_agrees_with_the_cpu`). Los estudios y las opciones aproximadas no se corrieron. La app compara la
  placa con la CPU en cada computadora antes de habilitarla.
- **Ecuación inercial local**: es una opción aproximada. Sirve para llanuras con flujo lento (EA 2 y EA 4). No
  representa resaltos ni régimen supercrítico: el programa avisa cuando los hay.

### Infiltración y lluvia

Horton, Green-Ampt, número de curva e infiltración constante dan lo mismo que SWMM 5.2.4 (diferencia
≤ 0,02 %, `hs-hydrology`). Eso prueba las fórmulas, no los parámetros: los valores de cada suelo son del
usuario.

### Red de conductos

Es SWMM 5.2.4 sin modificar. No se volvió a validar el motor; se comprobó que recibe la red dibujada y que da el
error de continuidad que informa EPA en su ejemplo.

- En carga, la pérdida por fricción sale hasta 5 % menor que Manning (ranura de Preissmann).
- El llenado brusco de un conducto seco puede crear o perder hasta 1 % del volumen de ese tramo.

### Intercambio entre calle y red

| Situación | Estado | Respaldo |
|---|---|---|
| Cámara que desborda a la calle | Validado en su versión ideal | Cámara a calle |
| Patio que drena a un conducto | Validado en su versión ideal | Patio a conducto |
| El agua sale y vuelve a entrar | Validado en su versión ideal | Ida y vuelta |
| Entrada por una boca de cámara | Contrastado con laboratorio: capta de más | Rubinato |

Límites:

- **La captación sale alta con láminas finas**: 16 % en promedio contra el laboratorio (de 13 a 22 %). La fórmula de
  vertedero de HEC-22 supone un tirante mayor. En un proyecto conviene probar con obstrucción parcial.
- La cresta de la boca se toma a la cota media de la celda: un cordón más chico que la celda no se ve.
- El desborde de una cámara en carga con agua ya en la calle **no está contrastado con mediciones**.

## Balance de volumen

<!-- balance -->
En las 72 corridas de la batería, el mayor error relativo de volumen de la superficie fue 2,5e-14. Un caso con más de 1,0e-8 no cumple.
<!-- /balance -->

Tolerancias que usa el programa, y por qué:

| Balance | Aviso | Error | Respaldo |
|---|---|---|---|
| Superficie sola (f64) | — | 1e-8 | El esquema conserva por construcción. Lo medido queda varios órdenes por debajo: si se supera, hay un defecto |
| SWMM solo | 1 % | 5 % | Práctica habitual; el ejemplo de EPA da menos de 1 % |
| Superficie y red | 0,5 % | 2 % | Lo medido va de 0,001 a 0,3 % en la batería, 0,006 % en un evento completo y hasta 0,8 % en llenados bruscos, que quedan con aviso |

## Lo que no está validado

| Capacidad | Qué falta |
|---|---|
| Flujo con inercia sobre un obstáculo (EA 3) | Datos de entrada |
| Rotura de presa contra un edificio (EA 6A y 6B) | Datos de entrada. Ritter, Stoker y el resalto oblicuo cubren los regímenes, no la forma |
| Río con desborde a la llanura (EA 7) | Datos de entrada. HYDROSIM no tiene cauces 1D |
| Lluvia y desborde en una ciudad (EA 8A y 8B) | Datos de entrada |
| Cámara en carga con agua en la calle | Mediciones con licencia abierta en un formato utilizable |

Los datos de EA son públicos, pero el sitio que los publica no es accesible desde el entorno donde se
desarrolla. Para estas situaciones los resultados son **una aproximación sin contrastar**.

<!-- detalle -->
## Solución exacta

<a id="reposo"></a>
### Lago en reposo

Agua quieta sobre un lecho irregular con una isla y obstáculos, a 500 m de cota. No debe moverse.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Velocidad espuria máxima | 2,5e-14 m/s | ≤ 1e-10 m/s | Cumple |

<a id="ritter"></a>
### Rotura de presa sobre lecho seco (Ritter)

1 m de agua se libera sobre un canal seco y sin fricción. Ejercita el frente que avanza en seco.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error medio de tirante, 800 celdas | 0,65 mm | ≤ 2,00 mm | Cumple |
| Orden de convergencia | 0,98 | ≥ 0,7 | Cumple |

**Error medio de tirante**

| Celdas | Error (mm) | Orden |
|---|---|---|
| 200 | 2,538 | — |
| 400 | 1,283 | 0,98 |
| 800 | 0,649 | 0,98 |

<a id="stoker"></a>
### Rotura de presa sobre lecho mojado (Stoker)

Como el anterior, sobre 10 cm de agua: se forma un salto que viaja aguas abajo.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error medio de tirante, 800 celdas | 0,68 mm | ≤ 1,00 mm | Cumple |
| Orden de convergencia | 1,07 | ≥ 0,7 | Cumple |

**Error medio de tirante**

| Celdas | Error (mm) | Orden |
|---|---|---|
| 200 | 2,777 | — |
| 400 | 1,418 | 0,97 |
| 800 | 0,676 | 1,07 |

<a id="thacker"></a>
### Plano que rota en un cuenco (Thacker)

El agua gira en un cuenco parabólico sin fricción, con la orilla en movimiento permanente. Se compara tras una vuelta completa.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error relativo, 200 × 200 | 0,47 % | ≤ 3,00 % | Cumple |
| Orden de convergencia | 1,51 | ≥ 0,7 | Cumple |

**Error relativo tras una vuelta**

| Celdas por lado | Error (%) | Orden |
|---|---|---|
| 50 | 4,946 | — |
| 100 | 1,326 | 1,90 |
| 200 | 0,466 | 1,51 |

<a id="macdonald"></a>
### Canal con fricción (MacDonald)

Régimen permanente en 1 km de canal con fricción de Manning y tirante variable, en régimen subcrítico y supercrítico (MacDonald et al., 1997).

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error de tirante, subcrítico, 200 celdas | 0,015 % | ≤ 0,030 % | Cumple |
| Error de caudal, subcrítico, 200 celdas | 0,03 % | ≤ 1,00 % | Cumple |
| Error de tirante, supercrítico, 200 celdas | 0,070 % | ≤ 0,500 % | Cumple |
| Error de caudal, supercrítico, 200 celdas | 0,00 % | ≤ 1,00 % | Cumple |

**Error de tirante, régimen subcrítico**

| Celdas | Error (%) | Orden |
|---|---|---|
| 50 | 0,106 | — |
| 100 | 0,042 | 1,32 |
| 200 | 0,015 | 1,52 |

**Error de tirante, régimen supercrítico**

| Celdas | Error (%) | Orden |
|---|---|---|
| 50 | 0,081 | — |
| 100 | 0,064 | 0,34 |
| 200 | 0,070 | −0,12 |

En régimen supercrítico el error casi no baja al refinar: queda hacia el final del tramo, donde el perfil elegido es casi crítico y el tirante, muy sensible.

<a id="lomada"></a>
### Flujo sobre una lomada, con y sin resalto

Canal de 25 m con una lomada de 20 cm. En el primer caso el agua pasa en régimen subcrítico; en el segundo se acelera sobre la lomada y vuelve a frenar en un resalto hidráulico.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error de tirante, subcrítico, 250 celdas | 0,003 % | ≤ 0,100 % | Cumple |
| Error de tirante, con resalto, 250 celdas | 0,116 % | ≤ 1,000 % | Cumple |
| Posición del resalto | 3,4 cm | ≤ 20,0 cm | Cumple |

**Error de tirante, subcrítico**

| Celdas | Error (%) | Orden |
|---|---|---|
| 60 | 0,047 | — |
| 125 | 0,012 | 2,00 |
| 250 | 0,003 | 1,92 |

**Error de tirante, con resalto**

| Celdas | Error (%) | Orden |
|---|---|---|
| 60 | 1,294 | — |
| 125 | 0,236 | 2,45 |
| 250 | 0,116 | 1,02 |

<a id="cordon"></a>
### Agua que pasa sobre un cordón o un muro

Un cordón de 15 cm y un muro de 1 m, de una sola celda de 1 m de ancho, como los que salen de las líneas de quiebre. En régimen permanente y sin fricción, la carga aguas arriba es la de la corriente crítica sobre el coronamiento.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error de la carga sobre el coronamiento | 0,0 % | ≤ 10,0 % | Cumple |
| Agua que pasa con el nivel 1 cm por debajo | 0,000 m³/m | ≤ 0,000 m³/m | Cumple |

**Carga sobre el coronamiento**

| Altura (m) | Caudal (m³/s por m) | Exacta (cm) | Calculada (cm) | Error |
|---|---|---|---|---|
| 0,15 | 0,0191 | 5,0 | 5,00 | 0,0 % |
| 0,15 | 0,1525 | 20,0 | 20,00 | 0,0 % |
| 1,00 | 0,0191 | 5,0 | 5,00 | 0,0 % |
| 1,00 | 0,1525 | 20,0 | 20,00 | 0,0 % |

Es la solución de las ecuaciones promediadas en la vertical. Sobre un muro delgado de verdad la lámina se despega y pasa más agua con la misma carga: 6 % más si el muro es alto, y más si es bajo frente a la lámina (fórmula de Rehbock).

<a id="resalto-oblicuo"></a>
### Resalto oblicuo contra una pared

Una corriente rápida (1 m, 8,57 m/s) se desvía 8,95° contra una pared y forma un resalto oblicuo. Con la pared alineada a la malla se mide el esquema; con la pared oblicua, el efecto de representarla con celdas en escalera.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error de tirante, pared alineada | 0,01 % | ≤ 1,00 % | Cumple |
| Error de tirante, pared escalonada | 1,0 % | ≤ 10,0 % | Cumple |

**Tirante detrás del resalto (exacto: 1,500 m)**

| Celda (m) | Pared alineada (m) | Pared escalonada (m) |
|---|---|---|
| 0,50 | 1,497 | 1,521 |
| 0,25 | 1,500 | 1,515 |

<a id="lamina"></a>
### Lámina delgada en una ladera

1 l/s por metro sobre césped al 2 %, con desnivel entre celdas mayor que el tirante. Debe dar el tirante normal de Manning.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error máximo de tirante | 0,000 % | ≤ 0,500 % | Cumple |

<a id="camara-calle"></a>
### Cámara que rebalsa sobre una calle

0,5 m³/s llegan a una cámara sin salida y suben a una calle de 10 m de ancho al 0,5 %. En régimen, la calle lleva todo el caudal con el tirante normal de Manning, 77,7 mm. El gráfico muestra además SWMM acoplado con ANUGA y OpenSWMM 2D.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error del caudal que sube a la calle | 0,000 % | ≤ 1,000 % | Cumple |
| Error del tirante a 75 m de la cámara | 0,000 % | ≤ 1,000 % | Cumple |
| Error del tirante a 125 m de la cámara | 0,000 % | ≤ 1,000 % | Cumple |
| Error de volumen del conjunto | 0,079 % | ≤ 1,000 % | Cumple |

![Cámara que rebalsa sobre una calle](validation/camara-calle.svg)

<a id="patio-conducto"></a>
### Patio inundado que desagota por un conducto

Un patio de 30 × 30 m con 30 cm de agua desagota por una boca elevada 5 cm y un conducto de 30 cm. Deben salir 225 m³ y quedar los 5 cm bajo la boca. El gráfico muestra además SWMM acoplado con ANUGA y OpenSWMM 2D.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Nivel final sobre la boca (tiende a 0) | 7,2 mm | ≤ 10,0 mm | Cumple |
| Diferencia entre lo que salió y lo que falta en el patio | 0,323 % | ≤ 1,000 % | Cumple |
| Error de volumen del conjunto | 0,261 % | ≤ 1,000 % | Cumple |

![Patio inundado que desagota por un conducto](validation/patio-conducto.svg)

HYDROSIM ubica la boca a la cota del terreno de su celda: para elevarla 5 cm se levantó esa celda (1 m²).

Salieron 218,9 m³ en dos horas; el vaciado sigue, cada vez más lento.

<a id="ida-vuelta"></a>
### Rebalse y retorno por la misma cámara

180 m³ llegan en 20 min a una cámara cuyo conducto de salida no alcanza. El agua sube a una hondonada y vuelve a bajar por la misma boca. A las 3 h debe haber salido todo. El gráfico muestra además SWMM acoplado con ANUGA y OpenSWMM 2D.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Diferencia entre lo que entró (180 m³) y lo que salió | 0,002 % | ≤ 1,000 % | Cumple |
| Agua que queda en superficie | 0,004 m³ | ≤ 0,100 m³ | Cumple |
| Error de volumen del conjunto | 0,001 % | ≤ 1,000 % | Cumple |

![Rebalse y retorno por la misma cámara](validation/ida-vuelta.svg)

## Ensayo de laboratorio

<a id="rubinato"></a>
### Captación por una boca de cámara (Rubinato)

Agua en lámina de 8 a 11 mm que cae a una cámara de 24 cm de diámetro, con el conducto sin llenar. Se compara el caudal medido con la ley que usa HYDROSIM (vertedero de HEC-22) para el tirante medido.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Diferencia media | 16,3 % | ≤ 25,0 % | Cumple |

**Caudal captado**

| Tirante (mm) | Medido (l/s) | HYDROSIM (l/s) | Diferencia |
|---|---|---|---|
| 7,7 | 0,69 | 0,84 | +22 % |
| 8,2 | 0,77 | 0,93 | +20 % |
| 8,5 | 0,83 | 0,98 | +18 % |
| 8,8 | 0,88 | 1,03 | +17 % |
| 9,0 | 0,90 | 1,07 | +18 % |
| 9,2 | 0,93 | 1,10 | +18 % |
| 9,4 | 0,97 | 1,14 | +17 % |
| 9,7 | 1,06 | 1,19 | +13 % |
| 9,9 | 1,09 | 1,23 | +13 % |
| 10,0 | 1,11 | 1,25 | +13 % |
| 10,2 | 1,14 | 1,29 | +13 % |
| 10,4 | 1,15 | 1,32 | +15 % |
| 10,7 | 1,20 | 1,38 | +15 % |
| 10,8 | 1,21 | 1,40 | +16 % |
| 11,0 | 1,25 | 1,44 | +15 % |

El mismo ensayo trae 21 mediciones con el conducto en carga. No se comparan: ahí manda la pérdida de carga del chorro dentro de la cámara, que ni SWMM ni HYDROSIM representan. En carga, el caudal por una cámara chica con mucho flujo pasante puede diferir varias veces.

<a id="monai"></a>
### Ola sobre la costa de Monai

Modelo físico 1:400 del valle de Monai (CRIEPI, Japón): una ola entra por un borde y trepa por la costa. Se comparan los niveles medidos en tres sensores. Celdas de 1,4 cm, 25 s.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Sensor 5: error medio cuadrático sobre el máximo medido | 10,3 % | ≤ 20,0 % | Cumple |
| Sensor 5: error del máximo | 6,2 % | ≤ 20,0 % | Cumple |
| Sensor 7: error medio cuadrático sobre el máximo medido | 8,9 % | ≤ 20,0 % | Cumple |
| Sensor 7: error del máximo | 0,1 % | ≤ 20,0 % | Cumple |
| Sensor 9: error medio cuadrático sobre el máximo medido | 8,1 % | ≤ 20,0 % | Cumple |
| Sensor 9: error del máximo | 2,9 % | ≤ 20,0 % | Cumple |

**Sensores (cm)**

| Sensor | Máximo medido | Máximo HYDROSIM | Error medio cuadrático | Atraso del máximo (s) |
|---|---|---|---|---|
| 5 | 3,69 | 3,46 | 0,38 | 0,15 |
| 7 | 3,90 | 3,89 | 0,34 | 0,05 |
| 9 | 4,54 | 4,40 | 0,37 | 0,30 |

![Ola sobre la costa de Monai](validation/monai.svg)

## Inundación medida

<a id="merewether"></a>
### Inundación urbana de Merewether, 2007

Barrio de Newcastle, Australia, inundado en junio de 2007 (proyecto ARR 15). 19,7 m³/s corren entre 58 casas. Manning 0,02 en calles y 0,04 en el resto. Se comparan los niveles con cinco marcas relevadas y con el modelo TUFLOW del mismo estudio.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Mayor diferencia con las marcas, 1 m | 0,22 m | ≤ 0,30 m | Cumple |
| Mayor diferencia con TUFLOW, 1 m | 0,07 m | ≤ 0,30 m | Cumple |

**Niveles (m)**

| Marca | Medido | HYDROSIM 4 m | HYDROSIM 2 m | HYDROSIM 1 m | Agua más cercana, 1 m | TUFLOW |
|---|---|---|---|---|---|---|
| 0 | 19,98 | 20,21 | 20,14 | 20,13 | a 0,4 m | 20,08 |
| 1 | 18,38 | 18,44 | 18,44 | 18,41 | a 0,5 m | 18,36 |
| 2 | 23,36 | 23,55 | 23,53 | 23,49 | a 4,2 m | 23,56 |
| 3 | 23,14 | 23,10 | 23,06 | 23,05 | a 0,7 m | 23,11 |
| 4 | 23,01 | 22,87 | 22,80 | 22,79 | a 0,2 m | 22,77 |

Contra las mismas marcas, la mayor diferencia de TUFLOW es de 0,24 m.

La marca 2 está en la orilla: el terreno del modelo en ese punto (23,56 m) supera en 20 cm el nivel medido y coincide con el de TUFLOW. Se compara con el agua más cercana, como hace el ejemplo original. Un primer criterio propio, que descartaba el agua a más de 3 m, la dejaba sin dato.

El caudal es una estimación del estudio original y las marcas se relevaron después de la crecida: parte de la diferencia es de los datos, no del modelo.

## Otros motores

<a id="ea1"></a>
### EA 1 · Llenado de una zona desconectada

Canal de 700 m con una hondonada detrás de un umbral a 10,25 m. El nivel sube, la llena y baja: el agua debe quedar retenida a la cota del umbral. Celdas de 10 m, 20 h. Grupo de comparación: HEC-RAS 7.0.1 (dos formulaciones), TELEMAC-2D 9.1.1, ANUGA 4.0.1 y LISFLOOD-FP 8.3 (FV1 y DG2).

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Apartamiento del grupo no mayor que el del motor más apartado (mínimo 1 cm) | 2 de 2 puntos | todos los puntos | Cumple |
| Nivel máximo dentro del rango de los otros (± 2 cm o 5 % del tirante) | 2 de 2 puntos | todos los puntos | Cumple |
| Diferencia entre el nivel final retenido y el umbral | 0,27 cm | ≤ 1,00 cm | Cumple |

**Niveles por punto (m)**

| Punto | Máximo HYDROSIM | Máximo de los otros | Apartamiento de HYDROSIM | Mayor apartamiento de otro motor |
|---|---|---|---|---|
| 1 | 10,352 | 10,350 a 10,351 | 0,002 | 0,012 (LISFLOOD-FP 8.3 (FV1)) |
| 2 | 10,352 | 10,350 a 10,351 | 0,001 | 0,012 (LISFLOOD-FP 8.3 (FV1)) |

![EA 1 · Llenado de una zona desconectada](validation/ea1.svg)

<a id="ea2"></a>
### EA 2 · Llenado de hondonadas

Llanura de 2 × 2 km con 16 hondonadas de medio metro. Entran 97 200 m³ por una esquina y se reparten durante 48 h. Celdas de 20 m. Grupo de comparación: HEC-RAS 7.0.1 (dos formulaciones), TELEMAC-2D 9.1.1, ANUGA 4.0.1 y LISFLOOD-FP 8.3 (FV1 y DG2).

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Apartamiento del grupo no mayor que el del motor más apartado (mínimo 1 cm) | 11 de 11 puntos | todos los puntos | Cumple |
| Nivel máximo dentro del rango de los otros (± 2 cm o 5 % del tirante) | 11 de 11 puntos | todos los puntos | Cumple |
| Puntos que la mayoría da secos | 5 secos | secos (menos de 1 cm) | Cumple |

**Niveles por punto (m)**

| Punto | Máximo HYDROSIM | Máximo de los otros | Apartamiento de HYDROSIM | Mayor apartamiento de otro motor |
|---|---|---|---|---|
| 1 | 8,589 | 8,580 a 8,592 | 0,008 | 0,044 (LISFLOOD-FP 8.3 (DG2)) |
| 2 | 8,919 | 8,916 a 8,925 | 0,010 | 0,014 (LISFLOOD-FP 8.3 (DG2)) |
| 3 | 9,341 | 9,335 a 9,343 | 0,005 | 0,012 (LISFLOOD-FP 8.3 (DG2)) |
| 4 | 9,748 | 9,735 a 9,756 | 0,004 | 0,006 (LISFLOOD-FP 8.3 (FV1)) |
| 5 | 8,244 | 8,104 a 8,242 | 0,061 | 0,113 (LISFLOOD-FP 8.3 (DG2)) |
| 6 | 8,639 | 8,633 a 8,642 | 0,009 | 0,030 (LISFLOOD-FP 8.3 (DG2)) |
| 7 | 9,018 | 9,011 a 9,019 | 0,005 | 0,017 (LISFLOOD-FP 8.3 (DG2)) |
| 8 | 9,377 | 9,372 a 9,379 | 0,005 | 0,008 (LISFLOOD-FP 8.3 (DG2)) |
| 10 | 8,093 | 8,067 a 8,112 | 0,004 | 0,033 (LISFLOOD-FP 8.3 (DG2)) |
| 11 | 8,546 | 8,490 a 8,546 | 0,018 | 0,044 (LISFLOOD-FP 8.3 (DG2)) |
| 12 | 8,890 | 8,855 a 8,893 | 0,013 | 0,032 (LISFLOOD-FP 8.3 (DG2)) |

![EA 2 · Llenado de hondonadas](validation/ea2.svg)

<a id="ea4"></a>
### EA 4 · Avance sobre una llanura

Rotura de una defensa: hasta 20 m³/s entran por 20 m de borde a una llanura seca y plana de 1 × 2 km. Mide la velocidad del frente. Celdas de 5 m, 5 h. Grupo de comparación: HEC-RAS 7.0.1 (dos formulaciones), TELEMAC-2D 9.1.1, ANUGA 4.0.1 y LISFLOOD-FP 8.3 (FV1 y DG2). Los tiempos de llegada y las velocidades se comparan sólo con ANUGA, único con resultados cada 20 s.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Apartamiento del grupo no mayor que el del motor más apartado (mínimo 1 cm) | 6 de 6 puntos | todos los puntos | Cumple |
| Nivel máximo dentro del rango de los otros (± 2 cm o 5 % del tirante) | 6 de 6 puntos | todos los puntos | Cumple |
| Tiempo de llegada dentro del rango (± 5 % o 6 min) | 6 de 6 puntos | todos los puntos | Cumple |

**Niveles por punto (m)**

| Punto | Máximo HYDROSIM | Máximo de los otros | Apartamiento de HYDROSIM | Mayor apartamiento de otro motor |
|---|---|---|---|---|
| 1 | 0,326 | 0,327 a 0,330 | 0,002 | 0,003 (TELEMAC-2D 9.1.1) |
| 2 | 0,275 | 0,272 a 0,278 | 0,002 | 0,007 (TELEMAC-2D 9.1.1) |
| 3 | 0,228 | 0,222 a 0,229 | 0,001 | 0,008 (TELEMAC-2D 9.1.1) |
| 4 | 0,201 | 0,194 a 0,201 | 0,001 | 0,008 (TELEMAC-2D 9.1.1) |
| 5 | 0,181 | 0,174 a 0,180 | 0,001 | 0,014 (TELEMAC-2D 9.1.1) |
| 6 | 0,177 | 0,169 a 0,176 | 0,000 | 0,007 (TELEMAC-2D 9.1.1) |

**Llegada de 5 cm de agua (min)**

| Punto | HYDROSIM | Otros |
|---|---|---|
| 1 | 11,7 | 11,1 |
| 2 | 18,3 | 17,8 |
| 3 | 32,8 | 32,0 |
| 4 | 48,3 | 48,1 |
| 5 | 64,6 | 64,3 |
| 6 | 68,3 | 68,2 |

**Velocidad máxima (m/s)**

| Punto | HYDROSIM | ANUGA |
|---|---|---|
| 1 | 0,42 | 0,41 |
| 2 | 0,25 | 0,25 |
| 3 | 0,16 | 0,16 |
| 4 | 0,12 | 0,12 |
| 5 | 0,11 | 0,11 |
| 6 | 0,10 | 0,11 |

![EA 4 · Avance sobre una llanura](validation/ea4.svg)

<a id="ea5"></a>
### EA 5 · Rotura de una presa en un valle

3 000 m³/s bajan por un valle real de 17 km, con tramos rápidos y lentos. Celdas de 50 m, 30 h. Grupo de comparación: HEC-RAS 7.0.1 (dos formulaciones), TELEMAC-2D 9.1.1, ANUGA 4.0.1 y LISFLOOD-FP 8.3 (FV1 y DG2).

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Apartamiento del grupo no mayor que el del motor más apartado (mínimo 1 cm) | 6 de 7 puntos (fuera: 6) | todos los puntos | **No cumple** |
| Nivel máximo dentro del rango de los otros (± 2 cm o 5 % del tirante) | 7 de 7 puntos | todos los puntos | Cumple |
| Tiempo de llegada dentro del rango (± 5 % o 6 min) | 7 de 7 puntos | todos los puntos | Cumple |

**Niveles por punto (m)**

| Punto | Máximo HYDROSIM | Máximo de los otros | Apartamiento de HYDROSIM | Mayor apartamiento de otro motor |
|---|---|---|---|---|
| 1 | 174,838 | 174,689 a 174,859 | 0,022 | 0,089 (LISFLOOD-FP 8.3 (DG2)) |
| 2 | 166,193 | 166,055 a 166,322 | 0,045 | 0,166 (LISFLOOD-FP 8.3 (DG2)) |
| 3 | 155,938 | 155,866 a 156,019 | 0,073 | 0,151 (HEC-RAS 7.0.1 (SWE-EM)) |
| 4 | 152,293 | 152,157 a 152,332 | 0,087 | 0,192 (HEC-RAS 7.0.1 (SWE-EM)) |
| 5 | 148,691 | 148,515 a 148,686 | 0,114 | 0,200 (LISFLOOD-FP 8.3 (DG2)) |
| 6 | 173,830 | 173,553 a 173,839 | 0,133 | 0,131 (LISFLOOD-FP 8.3 (DG2)) |
| 7 | 155,736 | 155,674 a 155,783 | 0,141 | 0,192 (LISFLOOD-FP 8.3 (DG2)) |

**Llegada de 5 cm de agua (min)**

| Punto | HYDROSIM | Otros |
|---|---|---|
| 1 | 25,1 | 18,5 a 24,2 |
| 2 | 42,1 | 36,2 a 42,1 |
| 3 | 54,1 | 48,1 a 59,1 |
| 4 | 88,1 | 78,8 a 95,2 |
| 5 | 193,3 | 180,4 a 215,4 |
| 6 | 30,1 | 24,4 a 30,2 |
| 7 | 58,3 | 54,2 a 64,4 |

**Velocidad máxima de HYDROSIM (m/s)**

| Punto | Velocidad |
|---|---|
| 1 | 2,34 |
| 2 | 1,91 |
| 3 | 2,13 |
| 4 | 1,91 |
| 5 | 0,78 |
| 6 | 2,60 |
| 7 | 1,47 |

![EA 5 · Rotura de una presa en un valle](validation/ea5.svg)

<a id="inercial"></a>
### Ecuación inercial local

La opción aproximada en los casos EA 2 y EA 4 (flujo lento) y EA 5 (con tramos rápidos). Debe dar lo mismo que LISFLOOD-FP 8.3 con esa ecuación, y parecerse a las completas donde el flujo es lento.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| EA2: nivel máximo como LISFLOOD-FP y las completas | fuera: 5, 10, 11 | ± 2 cm o 5 % del tirante | **No cumple** |
| EA4: nivel máximo como LISFLOOD-FP y las completas | 6 de 6 puntos | ± 2 cm o 5 % del tirante | Cumple |
| EA5: nivel máximo como LISFLOOD-FP | fuera: 6 | ± 2 cm o 5 % del tirante | **No cumple** |

**Mayor diferencia de nivel máximo entre los puntos (m)**

| Caso | Con LISFLOOD-FP inercial | Con las ecuaciones completas | Área con Froude mayor que 0,5 | Tiempo de cálculo frente a las completas |
|---|---|---|---|---|
| EA2 | 0,017 | 0,046 | 3 % | 1/2,9 |
| EA4 | 0,006 | 0,000 | 0 % | 1/5,2 |
| EA5 | 0,103 | 0,087 | 75 % | 1/3,0 |

## Estudio propio

<a id="bloques"></a>
### Celdas más grandes donde el detalle no hace falta

La opción que agranda celdas lejos del contorno, donde el terreno es parejo. En el cuenco de Thacker, la mitad del dominio tiene celdas del doble y el agua cruza el cambio de tamaño en cada vuelta. En EA 2, EA 4 y EA 5 se compara con la misma malla sin agrandar y, para saber cuánto aporta el cambio de tamaño, con una de celdas todas grandes.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| Error en el cuenco, mitad de 200 × 200 y mitad de 100 × 100: no mayor que con todas grandes | 1,13 % | ≤ 1,33 % | Cumple |
| EA 2: nivel máximo y llegada como con todas las celdas finas | fuera: 1, 2, 3, 5, 6, 7, 8, 10, 11, 12 | ± 2 cm o 5 % del tirante; ± 2 min o 5 % | **No cumple** |
| EA 2: no más lejos de la malla fina que con todas las celdas grandes | 11 de 11 puntos | cada punto, + 1 mm y + 20 s | Cumple |
| EA 4: nivel máximo y llegada como con todas las celdas finas | fuera: 3, 5 | ± 2 cm o 5 % del tirante; ± 2 min o 5 % | **No cumple** |
| EA 4: no más lejos de la malla fina que con todas las celdas grandes | fuera: 2 | cada punto, + 1 mm y + 20 s | **No cumple** |
| EA 5: nivel máximo y llegada como con todas las celdas finas | fuera: 6 | ± 2 cm o 5 % del tirante; ± 2 min o 5 % | **No cumple** |
| EA 5: no más lejos de la malla fina que con todas las celdas grandes | 7 de 7 puntos | cada punto, + 1 mm y + 20 s | Cumple |

**Frente a la malla con todas las celdas finas**

| Caso | Celdas (m) | Desnivel admitido (m) | Celdas usadas | Tiempo de cálculo | Mayor diferencia de nivel máximo (m) | Con todas grandes (m) | Mayor diferencia de llegada (min) | Con todas grandes (min) |
|---|---|---|---|---|---|---|---|---|
| EA 2 | 20 a 40 | 0,1 | 42 % | 34 % | 0,042 | 0,044 | 161,6 | 164,1 |
| EA 4 | 5 a 40 | 0,1 | 18 % | 44 % | 0,007 | 0,023 | 4,0 | 4,9 |
| EA 5 | 25 a 100 | 1,0 | 80 % | 124 % | 0,095 | 0,398 | 0,5 | 0,5 |

Con todas las celdas finas el error en el cuenco es 0,47 %.

<a id="convergencia"></a>
### Tamaño de celda en un valle real

El caso EA 5 con celdas de 100 a 12,5 m sobre un terreno de 10 m. Muestra cuánto cambian los resultados sólo por la malla. Primeras 4 h.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| La diferencia con la malla más fina baja al refinar | 0,18 → 0,04 → 0,02 m | decreciente | Cumple |

**Diferencia media con la malla de 12,5 m, en los siete puntos**

| Celda (m) | Nivel máximo (m) | Tirante máximo (m) | Llegada (min) | Área inundada (km²) |
|---|---|---|---|---|
| 100,0 | 0,18 | 0,09 | 0,3 | 8,20 |
| 50,0 | 0,04 | 0,04 | 0,3 | 8,48 |
| 25,0 | 0,02 | 0,03 | 0,1 | 8,53 |
| 12,5 | — | — | — | 8,54 |

**Nivel máximo por punto (m)**

| Punto | 100 m | 50 m | 25 m | 12,5 m |
|---|---|---|---|---|
| 1 | 174,91 | 174,84 | 174,82 | 174,80 |
| 2 | 166,29 | 166,19 | 166,19 | 166,18 |
| 3 | 156,05 | 155,94 | 155,90 | 155,89 |
| 4 | 152,62 | 152,29 | 152,23 | 152,20 |
| 5 | 147,20 | 147,26 | 147,25 | 147,25 |
| 6 | 174,05 | 173,83 | 173,93 | 173,86 |
| 7 | 155,92 | 155,74 | 155,74 | 155,72 |

<a id="sensibilidad"></a>
### Qué datos y parámetros pesan más

El caso EA 5 con celdas de 50 m, cambiando una cosa por vez. Primeras 4 h.

| Criterio | Obtenido | Límite | |
|---|---|---|---|
| El paso de tiempo y el umbral seco pesan menos que cualquier dato de entrada | 0,000 m contra 0,143 m | menos de un décimo | Cumple |

**Cambio medio respecto de la corrida base, en los siete puntos**

| Cambio | Nivel máximo (m) | Llegada (min) | Área inundada |
|---|---|---|---|
| Manning +20 % | 0,148 | 6,4 | −3,1 % |
| Manning −20 % | 0,143 | 6,6 | 1,5 % |
| Caudal +20 % | 0,395 | 6,3 | 5,6 % |
| Caudal −20 % | 0,605 | 9,7 | −10,6 % |
| Esquema de primer orden | 0,044 | 0,8 | 1,6 % |
| Paso de tiempo a la mitad (Courant 0,2) | 0,000 | 0,0 | 0,0 % |
| Umbral seco de 1 mm (base: 0,01 mm) | 0,000 | 0,0 | 0,0 % |
<!-- /detalle -->
