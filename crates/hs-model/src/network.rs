//! Red de drenaje (Fase 5): cámaras, sumideros, descargas y conductos.
//!
//! Unidades SI. Posiciones en el CRS de la red; cotas en metros sobre el mismo
//! plano de referencia que el terreno. El motor (SWMM) recibe estos datos
//! traducidos por `hs-network`.

use crate::surface::{TimeSeries, interpolate};
use hs_core::{HsError, HsResult};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

/// Cómo se comunica una cámara con la superficie 2D por su propia tapa.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Cover {
    /// Estanca: no deja pasar agua en ningún sentido.
    Sealed,
    /// Tapa apoyada: el agua puede salir, no entrar.
    Lid { diameter: f64 },
    /// Boca abierta: el agua pasa en los dos sentidos.
    Open { diameter: f64 },
}

/// Nivel aguas abajo de una descarga.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Tailwater {
    /// Caída libre: tirante crítico o normal, el menor.
    Free,
    /// Tirante normal del conducto.
    Normal,
    /// Cota fija (m).
    Fixed(f64),
    /// Cota variable (m).
    Series(TimeSeries),
    /// Vuelca sobre el terreno 2D y recibe su nivel. No admite retorno.
    Surface,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    /// Cámara o tanque de área constante.
    Chamber {
        rim: f64,
        area: f64,
        cover: Cover,
    },
    /// Reservorio: pares (altura sobre el fondo, área), desde altura 0.
    Basin {
        rim: f64,
        curve: Vec<(f64, f64)>,
    },
    Outfall {
        tailwater: Tailwater,
        flap: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: u32,
    pub name: String,
    pub position: [f64; 2],
    /// Cota de fondo (m).
    pub invert: f64,
    /// Tirante inicial (m).
    pub initial_depth: f64,
    /// Caudal externo que entra al nodo (m³/s).
    pub inflow: Option<TimeSeries>,
    pub kind: NodeKind,
}

impl Node {
    /// Cota de tapa; las descargas no tienen.
    pub fn rim(&self) -> Option<f64> {
        match &self.kind {
            NodeKind::Chamber { rim, .. } | NodeKind::Basin { rim, .. } => Some(*rim),
            NodeKind::Outfall { .. } => None,
        }
    }

    pub fn is_outfall(&self) -> bool {
        matches!(self.kind, NodeKind::Outfall { .. })
    }

    /// Área horizontal a una altura sobre el fondo (m²). Por encima de la
    /// curva se mantiene la última.
    pub fn area_at(&self, depth: f64) -> f64 {
        match &self.kind {
            NodeKind::Chamber { area, .. } => *area,
            NodeKind::Basin { curve, .. } => interpolate(curve, depth),
            NodeKind::Outfall { .. } => 0.0,
        }
    }
}

/// Sección de un conducto (m; taludes horizontal/vertical).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Section {
    Circular {
        diameter: f64,
    },
    RectClosed {
        height: f64,
        width: f64,
    },
    RectOpen {
        height: f64,
        width: f64,
    },
    Trapezoidal {
        height: f64,
        bottom: f64,
        left: f64,
        right: f64,
    },
    Egg {
        height: f64,
    },
}

impl Section {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Circular { .. } => "Circular",
            Self::RectClosed { .. } => "Rectangular cerrada",
            Self::RectOpen { .. } => "Rectangular abierta",
            Self::Trapezoidal { .. } => "Trapecial",
            Self::Egg { .. } => "Ovoide",
        }
    }

    pub fn height(&self) -> f64 {
        match *self {
            Self::Circular { diameter } => diameter,
            Self::RectClosed { height, .. }
            | Self::RectOpen { height, .. }
            | Self::Trapezoidal { height, .. }
            | Self::Egg { height } => height,
        }
    }

    /// Área a sección llena (m²).
    pub fn area(&self) -> f64 {
        match *self {
            Self::Circular { diameter } => std::f64::consts::PI * diameter * diameter / 4.0,
            Self::RectClosed { height, width } | Self::RectOpen { height, width } => height * width,
            Self::Trapezoidal {
                height,
                bottom,
                left,
                right,
            } => height * (bottom + 0.5 * height * (left + right)),
            // Ovoide normal: coeficiente de SWMM (`xsect.c`).
            Self::Egg { height } => 0.5105 * height * height,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::RectOpen { .. } | Self::Trapezoidal { .. })
    }

    /// Si se puede representar una obstrucción parcial (depósito en el fondo).
    pub fn supports_blockage(&self) -> bool {
        !matches!(self, Self::Trapezoidal { .. } | Self::Egg { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conduit {
    pub length: f64,
    /// Manning del conducto.
    pub manning: f64,
    pub section: Section,
    /// Conductos iguales en paralelo.
    pub barrels: u32,
    /// Altura del fondo del conducto sobre el del nodo, en cada extremo (m).
    pub offsets: [f64; 2],
    /// Pérdidas localizadas de entrada y salida (coeficientes K).
    pub losses: [f64; 2],
    /// Fracción de la sección ocupada por depósitos, de 0 a menos de 1.
    pub blockage: f64,
    /// Instante desde el que el conducto queda totalmente cerrado (s).
    pub closed_from: Option<f64>,
    /// Clapeta: impide el flujo inverso.
    pub flap: bool,
}

impl Default for Conduit {
    fn default() -> Self {
        Self {
            length: 50.0,
            manning: 0.013,
            section: Section::Circular { diameter: 0.4 },
            barrels: 1,
            offsets: [0.0; 2],
            losses: [0.0; 2],
            blockage: 0.0,
            closed_from: None,
            flap: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LinkKind {
    Conduit(Conduit),
    /// Vertedero rectangular transversal. `coefficient` en m^½/s.
    Weir {
        crest: f64,
        height: f64,
        width: f64,
        coefficient: f64,
        flap: bool,
    },
    /// Orificio. `diameter`, o `height × width` si es rectangular.
    Orifice {
        /// Altura del borde inferior sobre el fondo del nodo (m).
        crest: f64,
        /// En el piso del nodo; si no, en la pared.
        bottom: bool,
        height: f64,
        /// `None` = circular.
        width: Option<f64>,
        coefficient: f64,
        flap: bool,
    },
    /// Bomba con curva (altura a vencer en m, caudal en m³/s).
    Pump {
        curve: Vec<(f64, f64)>,
        /// Tirantes de arranque y parada en el nodo de aspiración (m).
        start_depth: f64,
        stop_depth: f64,
    },
}

impl LinkKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Conduit(_) => "Conducto",
            Self::Weir { .. } => "Vertedero",
            Self::Orifice { .. } => "Orificio",
            Self::Pump { .. } => "Bomba",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub id: u32,
    pub name: String,
    pub from: u32,
    pub to: u32,
    pub kind: LinkKind,
}

/// Geometría de la boca de un sumidero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum InletKind {
    /// Reja horizontal. `curb`: apoyada en el cordón, entra por tres lados.
    Grate {
        length: f64,
        width: f64,
        open_fraction: f64,
        curb: bool,
    },
    /// Boca en el cordón (buzón).
    Curb { length: f64, height: f64 },
}

impl InletKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Grate { .. } => "Reja",
            Self::Curb { .. } => "Boca de cordón",
        }
    }
}

/// Sumidero: toma agua de la celda 2D donde está y la lleva a un nodo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inlet {
    pub id: u32,
    pub name: String,
    pub position: [f64; 2],
    pub node: u32,
    pub kind: InletKind,
    /// Fracción obstruida, de 0 (limpio) a 1 (tapado).
    pub clogging: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Network {
    pub id: Uuid,
    pub name: String,
    pub crs_label: String,
    pub crs_wkt: String,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub inlets: Vec<Inlet>,
    pub next_id: u32,
    /// Informe de importación: qué se convirtió, qué se omitió y por qué.
    #[serde(default)]
    pub import_report: Vec<String>,
}

impl Network {
    pub fn new(name: impl Into<String>, crs_label: String, crs_wkt: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            crs_label,
            crs_wkt,
            nodes: Vec::new(),
            links: Vec::new(),
            inlets: Vec::new(),
            next_id: 1,
            import_report: Vec::new(),
        }
    }

    /// Identificador nuevo; es único entre nodos, enlaces y sumideros.
    pub fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id - 1
    }

    /// Primer nombre libre con ese prefijo: `C1`, `C2`…
    pub fn free_name(&self, prefix: &str) -> String {
        let used: HashSet<String> = self
            .nodes
            .iter()
            .map(|n| &n.name)
            .chain(self.links.iter().map(|l| &l.name))
            .chain(self.inlets.iter().map(|i| &i.name))
            .map(|n| n.to_lowercase())
            .collect();
        (1..)
            .map(|k| format!("{prefix}{k}"))
            .find(|n| !used.contains(&n.to_lowercase()))
            .expect("siempre queda un nombre libre")
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_named(&self, name: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case(name))
    }

    /// Quita un nodo, enlace o sumidero, y lo que dependa de un nodo quitado.
    pub fn remove(&mut self, id: u32) {
        self.nodes.retain(|n| n.id != id);
        self.links
            .retain(|l| l.id != id && l.from != id && l.to != id);
        self.inlets.retain(|i| i.id != id && i.node != id);
    }

    pub fn bounds(&self) -> Option<[f64; 4]> {
        self.nodes
            .iter()
            .map(|n| n.position)
            .chain(self.inlets.iter().map(|i| i.position))
            .map(|[x, y]| [x, y, x, y])
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }

    /// Pendiente de un conducto (m/m), positiva si baja de `from` a `to`.
    pub fn slope(&self, l: &Link) -> Option<f64> {
        let LinkKind::Conduit(c) = &l.kind else {
            return None;
        };
        let a = self.node(l.from)?.invert + c.offsets[0];
        let b = self.node(l.to)?.invert + c.offsets[1];
        Some((a - b) / c.length)
    }

    /// Coherencia interna: lo mínimo para guardar una red a medio dibujar.
    pub fn validate(&self) -> HsResult<()> {
        let mut ids = HashSet::new();
        let mut names: [HashSet<String>; 3] = Default::default();
        let mut identity = |group: usize, id: u32, name: &str| -> HsResult<()> {
            check(
                id < self.next_id && ids.insert(id),
                &format!("'{name}': identificador repetido o inválido"),
            )?;
            valid_name(name)?;
            // El motor no distingue mayúsculas.
            check(
                names[group].insert(name.to_lowercase()),
                &format!("'{name}': nombre repetido"),
            )
        };
        for n in &self.nodes {
            identity(0, n.id, &n.name)?;
        }
        for l in &self.links {
            identity(1, l.id, &l.name)?;
        }
        for i in &self.inlets {
            identity(2, i.id, &i.name)?;
        }
        let nodes: HashSet<u32> = self.nodes.iter().map(|n| n.id).collect();
        for l in &self.links {
            check(
                nodes.contains(&l.from) && nodes.contains(&l.to),
                &format!("'{}': une un nodo que no existe", l.name),
            )?;
        }
        for i in &self.inlets {
            check(
                nodes.contains(&i.node),
                &format!("'{}': desagua en un nodo que no existe", i.name),
            )?;
        }
        Ok(())
    }

    /// Todo lo que hace falta para correr. Los mensajes nombran al elemento.
    pub fn validate_to_run(&self) -> HsResult<()> {
        self.validate()?;
        for n in &self.nodes {
            n.validate().map_err(|e| of(&n.name, e))?;
        }
        let nodes: HashMap<u32, &Node> = self.nodes.iter().map(|n| (n.id, n)).collect();
        let mut degree: HashMap<u32, usize> = HashMap::new();
        for l in &self.links {
            l.validate(&nodes).map_err(|e| of(&l.name, e))?;
            *degree.entry(l.from).or_default() += 1;
            *degree.entry(l.to).or_default() += 1;
        }
        for i in &self.inlets {
            i.validate(&nodes).map_err(|e| of(&i.name, e))?;
        }
        check(
            self.nodes.iter().any(Node::is_outfall),
            "la red necesita al menos una descarga",
        )?;
        for n in self.nodes.iter().filter(|n| n.is_outfall()) {
            check(
                degree.get(&n.id) == Some(&1),
                &format!("la descarga '{}' debe tener exactamente un enlace", n.name),
            )?;
        }
        Ok(())
    }
}

impl Node {
    fn validate(&self) -> HsResult<()> {
        check(
            self.position.iter().all(|v| v.is_finite()) && self.invert.is_finite(),
            "posición o cota de fondo inválida",
        )?;
        check(
            self.initial_depth.is_finite() && self.initial_depth >= 0.0,
            "el tirante inicial no puede ser negativo",
        )?;
        if let Some(rim) = self.rim() {
            check(
                rim.is_finite() && rim > self.invert,
                "la cota de tapa debe estar por encima del fondo",
            )?;
            check(
                self.initial_depth <= rim - self.invert,
                "el tirante inicial supera la tapa",
            )?;
        }
        if let Some(q) = &self.inflow {
            q.validate()?;
            check(
                q.points.iter().all(|p| p.1 >= 0.0),
                "el caudal externo no puede ser negativo",
            )?;
        }
        match &self.kind {
            NodeKind::Chamber { area, cover, .. } => {
                check(positive(*area), "el área debe ser positiva")?;
                match cover {
                    Cover::Sealed => Ok(()),
                    Cover::Lid { diameter } | Cover::Open { diameter } => check(
                        positive(*diameter),
                        "el diámetro de la tapa debe ser positivo",
                    ),
                }
            }
            NodeKind::Basin { curve, .. } => check(
                curve.len() >= 2
                    && curve[0].0 == 0.0
                    && curve.windows(2).all(|w| w[1].0 > w[0].0)
                    && curve.iter().all(|p| p.0.is_finite() && positive(p.1)),
                "la curva altura–área necesita alturas crecientes desde 0 y áreas positivas",
            ),
            NodeKind::Outfall { .. } if self.inflow.is_some() => {
                check(false, "una descarga no admite caudal externo")
            }
            NodeKind::Outfall { tailwater, .. } => match tailwater {
                Tailwater::Fixed(h) => check(h.is_finite(), "cota de descarga inválida"),
                Tailwater::Series(s) => s.validate(),
                Tailwater::Free | Tailwater::Normal | Tailwater::Surface => Ok(()),
            },
        }
    }
}

impl Link {
    fn validate(&self, nodes: &HashMap<u32, &Node>) -> HsResult<()> {
        check(self.from != self.to, "empieza y termina en el mismo nodo")?;
        check(
            !nodes[&self.from].is_outfall(),
            "sale de una descarga: invertí el sentido del enlace",
        )?;
        let not_negative = |v: f64| v.is_finite() && v >= 0.0;
        match &self.kind {
            LinkKind::Conduit(c) => {
                check(positive(c.length), "la longitud debe ser positiva")?;
                check(positive(c.manning), "el Manning debe ser positivo")?;
                check(c.barrels >= 1, "debe tener al menos un conducto")?;
                check(
                    c.offsets.iter().chain(&c.losses).all(|v| not_negative(*v)),
                    "los desniveles y las pérdidas no pueden ser negativos",
                )?;
                let s = match c.section {
                    Section::Circular { diameter } => positive(diameter),
                    Section::RectClosed { height, width } | Section::RectOpen { height, width } => {
                        positive(height) && positive(width)
                    }
                    Section::Trapezoidal {
                        height,
                        bottom,
                        left,
                        right,
                    } => {
                        positive(height)
                            && not_negative(bottom)
                            && not_negative(left)
                            && not_negative(right)
                            && bottom + left + right > 0.0
                    }
                    Section::Egg { height } => positive(height),
                };
                check(s, "las medidas de la sección deben ser positivas")?;
                check(
                    (0.0..1.0).contains(&c.blockage),
                    "la obstrucción debe estar entre 0 y menos de 100 % (para cerrarlo, usá el cierre)",
                )?;
                check(
                    c.blockage == 0.0 || c.section.supports_blockage(),
                    "la obstrucción parcial sólo está disponible en secciones circulares y rectangulares",
                )?;
                check(
                    c.closed_from.is_none_or(not_negative),
                    "el instante de cierre no puede ser negativo",
                )
            }
            LinkKind::Weir {
                crest,
                height,
                width,
                coefficient,
                ..
            } => check(
                not_negative(*crest)
                    && positive(*height)
                    && positive(*width)
                    && positive(*coefficient),
                "las medidas del vertedero deben ser positivas",
            ),
            LinkKind::Orifice {
                crest,
                height,
                width,
                coefficient,
                ..
            } => check(
                not_negative(*crest)
                    && positive(*height)
                    && width.is_none_or(positive)
                    && positive(*coefficient),
                "las medidas del orificio deben ser positivas",
            ),
            LinkKind::Pump {
                curve,
                start_depth,
                stop_depth,
            } => {
                check(
                    !curve.is_empty()
                        && curve.iter().all(|p| not_negative(p.0) && not_negative(p.1))
                        && curve.windows(2).all(|w| w[1].0 > w[0].0 && w[1].1 < w[0].1)
                        && curve.last().is_some_and(|p| p.1 == 0.0),
                    "la curva de la bomba necesita alturas crecientes y caudales decrecientes hasta 0",
                )?;
                check(
                    not_negative(*stop_depth) && start_depth >= stop_depth,
                    "la bomba debe arrancar con un tirante mayor o igual que el de parada",
                )
            }
        }
    }
}

impl Inlet {
    fn validate(&self, nodes: &HashMap<u32, &Node>) -> HsResult<()> {
        check(
            self.position.iter().all(|v| v.is_finite()),
            "posición inválida",
        )?;
        check(
            !nodes[&self.node].is_outfall(),
            "debe desaguar en una cámara o un reservorio, no en una descarga",
        )?;
        check(
            (0.0..=1.0).contains(&self.clogging),
            "la obstrucción debe estar entre 0 y 100 %",
        )?;
        check(
            match self.kind {
                InletKind::Grate {
                    length,
                    width,
                    open_fraction,
                    ..
                } => {
                    positive(length)
                        && positive(width)
                        && open_fraction > 0.0
                        && open_fraction <= 1.0
                }
                InletKind::Curb { length, height } => positive(length) && positive(height),
            },
            "las medidas de la boca deben ser positivas",
        )
    }
}

/// El motor separa por espacios y usa `;` y `"` con otro sentido.
pub fn valid_name(name: &str) -> HsResult<()> {
    check(
        !name.is_empty()
            && name.len() <= 60
            && !name.starts_with('[')
            && !name
                .chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == ';' || c == '"'),
        &format!(
            "'{name}': los nombres de la red no pueden estar vacíos ni llevar espacios, ';' o comillas"
        ),
    )
}

fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

fn check(ok: bool, msg: &str) -> HsResult<()> {
    if ok {
        Ok(())
    } else {
        Err(HsError::InvalidInput(msg.into()))
    }
}

fn of(name: &str, e: HsError) -> HsError {
    match e {
        HsError::InvalidInput(m) => HsError::InvalidInput(format!("'{name}': {m}")),
        e => e,
    }
}
