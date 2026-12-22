#let d = json("datos.json")

#set document(title: d.titulo, author: d.autor)
#set text(font: "Libertinus Serif", size: 10pt, lang: "es", region: "ar", fill: rgb("#1f2328"))
#set page(
  paper: "a4",
  margin: (x: 2.2cm, top: 2.4cm, bottom: 2cm),
  header: context if counter(page).get().first() > 1 {
    set text(8pt, fill: rgb("#656d76"))
    [#d.proyecto · #d.modelo #h(1fr) HYDROSIM #d.version]
  },
  footer: context {
    set text(8pt, fill: rgb("#656d76"))
    [Corrida #d.huella.slice(0, 12) #h(1fr) #counter(page).display("1 / 1", both: true)]
  },
)
#set heading(numbering: "1.1")
#show heading.where(level: 1): set block(above: 1.6em, below: 0.8em)
#show heading.where(level: 2): set block(above: 1.3em, below: 0.7em)
#set par(justify: true)
#show figure.caption: set text(9pt)
#show figure.where(kind: table): set figure.caption(position: top)

// Tabla sobria: líneas finas y cabecera en negrita. Las columnas de números
// van a la derecha; `texto` dice cuáles no lo son.
#let tabla(cab, filas, col: auto, texto: (0,)) = {
  let n = cab.len()
  table(
    columns: if col == auto { n } else { col },
    align: (x, y) => if x in texto { left } else { right },
    stroke: none,
    inset: (x: 6pt, y: 3.5pt),
    table.hline(stroke: 0.8pt),
    table.header(..cab.map(c => strong(c))),
    table.hline(stroke: 0.4pt),
    ..filas.flatten(),
    table.hline(stroke: 0.8pt),
  )
}
#let pares(filas) = table(
  columns: (auto, 1fr),
  align: left,
  stroke: (x, y) => if y > 0 { (top: 0.3pt + rgb("#d0d7de")) },
  inset: (x: 6pt, y: 4pt),
  ..filas.map(f => (text(fill: rgb("#656d76"), f.at(0)), f.at(1))).flatten(),
)
#let clases(filas) = tabla(
  ("", "Clase", "Área (m²)", "% del dominio"),
  filas.map(f => (box(width: 14pt, height: 8pt, fill: rgb(f.color)), f.nombre, f.area, f.parte)),
  texto: (0, 1),
)
#let mapa(m) = block(breakable: false, {
  figure(image(m.archivo, width: 100%), caption: m.titulo)
  align(center, clases(m.clases))
})

#text(20pt, weight: "bold", d.titulo)
#v(-0.6em)
#text(12pt)[#d.proyecto · modelo “#d.modelo”]

#pares(d.ficha)
#if d.notas != "" [
  #v(0.4em)
  #d.notas
]

= Resultados principales
#pares(d.resumen)

#if d.advertencias.len() > 0 [
  == Advertencias de la corrida
  #list(..d.advertencias)
]

= Datos de entrada
== Modelo
#pares(d.entrada)

#if d.lluvia != none [
  == Lluvia
  #d.lluvia.texto
  #figure(image("lluvia.svg", width: 90%), caption: d.lluvia.titulo)
]

== Materiales
#tabla(
  ("Material", "Manning n", "Almacenamiento (mm)", "Infiltración", "Fuente"),
  d.materiales,
  col: (auto, auto, auto, 1fr, 1fr),
  texto: (0, 3, 4),
)

#if d.bordes.len() > 0 [
  == Bordes
  #tabla(("Borde", "Condición", "Detalle"), d.bordes, col: (auto, auto, 1fr), texto: (0, 1, 2))
]

= Mapas
#for m in d.mapas {
  mapa(m)
  if m.nota != "" [#m.nota]
}

= Evolución
#for g in d.graficos {
  figure(image(g.archivo, width: 100%), caption: g.titulo)
}

#if d.secciones.len() > 0 [
  = Secciones
  Cada sección se recorre desde el punto rotulado en el mapa. El perfil muestra el nivel máximo
  de cada celda, que no ocurre a la vez en todas. El caudal es una *estimación* a partir del
  tirante y la velocidad guardados; positivo hacia la derecha de quien recorre la línea.
  #for s in d.secciones [
    == #s.nombre
    #figure(image(s.perfil, width: 100%), caption: [Terreno y nivel máximo en #s.nombre])
    #figure(image(s.caudal, width: 100%), caption: [Caudal estimado que cruza #s.nombre])
    #s.texto
  ]
]

#if d.edificios != none [
  = Edificios
  #d.edificios.texto
  #if d.edificios.filas.len() > 0 {
    figure(
      tabla(
        ("Edificio", "Este (m)", "Norte (m)", "Tirante máx. (m)", "Clase", "Con 5 cm a los"),
        d.edificios.filas,
      ),
      caption: d.edificios.titulo,
    )
  }
]

#if d.red != none [
  = Red de drenaje
  #d.red.texto
  #figure(tabla(
    ("Nodo", "Fondo (m)", "Tapa (m)", "Nivel máx. (m)", "Revancha (m)", "Rebalse (m³)"),
    d.red.nodos,
  ), caption: d.red.titulo_nodos)
  #figure(tabla(("Tramo", "Caudal máx. (m³/s)", "Llenado máx."), d.red.tramos), caption: d.red.titulo_tramos)
  #if d.red.bocas.len() > 0 {
    figure(tabla(
      ("Boca", "Entrada máx. (m³/s)", "Salida máx. (m³/s)", "Captado (m³)", "Devuelto (m³)"),
      d.red.bocas,
    ), caption: d.red.titulo_bocas)
  }
]

#if d.comparacion != none [
  = Comparación con #d.comparacion.nombre
  #d.comparacion.texto
  #pares(d.comparacion.resumen)
  #mapa(d.comparacion.mapa)
]

= Balance de masa
#figure(tabla(("Término", "Volumen (m³)"), d.balance.filas), caption: d.balance.titulo)
#d.balance.texto

= Alcance y limitaciones
#list(..d.limitaciones)

= Reproducción
#pares(d.reproduccion)
