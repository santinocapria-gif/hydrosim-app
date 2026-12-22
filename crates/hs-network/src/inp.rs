//! Traducción entre la red de HYDROSIM y el formato `.inp` de SWMM 5.2.
//!
//! Las cámaras se escriben como almacenamientos con su área real, no como
//! `JUNCTIONS`: en una unión SWMM usa un área ficticia que no entra en su
//! propio volumen, y el acoplamiento con la superficie necesita saber cuánta
//! agua hay en cada nodo.

use hs_core::{HsError, HsResult};
use hs_model::network::*;
use hs_model::surface::TimeSeries;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

/// Altura que se agrega sobre la tapa de un nodo que puede entrar en carga (m).
/// Si la carga la supera, el excedente se cuenta como desborde.
pub const HEADROOM: f64 = 10.0;

#[derive(Debug, Clone, PartialEq)]
pub struct InpOptions {
    pub duration_s: f64,
    pub step_s: f64,
    pub report_s: f64,
    /// Nodos cuya carga puede superar la tapa: los acoplados a la superficie.
    /// Las cámaras estancas siempre pueden. En los demás, lo que pasa la tapa
    /// se pierde como desborde, como en SWMM.
    pub surcharge: HashSet<u32>,
    /// Divide los conductos en tramos de a lo sumo este largo (m). SWMM no
    /// conserva bien el volumen de un conducto cuando la carga cambia mucho
    /// entre sus extremos; el error es proporcional al largo del tramo.
    pub max_segment_m: Option<f64>,
}

impl InpOptions {
    /// Para abrir la red sola en SWMM: sin intercambio con la superficie.
    pub fn standalone(duration_s: f64) -> Self {
        Self {
            duration_s,
            step_s: 1.0,
            report_s: 60.0,
            surcharge: HashSet::new(),
            max_segment_m: None,
        }
    }
}

/// Área de los nodos intermedios de un conducto dividido (m²): chica frente al
/// conducto y contada en el volumen de la red.
const JOINT_AREA: f64 = 0.1;

/// Cantidad de tramos en que [`write`] divide un conducto.
pub fn segments(c: &Conduit, max_segment_m: Option<f64>) -> usize {
    max_segment_m.map_or(1, |m| (c.length / m).ceil().max(1.0) as usize)
}

/// Nombre en el motor del tramo `k` de un conducto de `n` tramos.
pub fn segment_name(link: &str, k: usize, n: usize) -> String {
    if n == 1 {
        link.into()
    } else {
        format!("{link}~{}", k + 1)
    }
}

/// Escribe la red para el motor. Exige una red válida.
pub fn write(n: &Network, o: &InpOptions) -> HsResult<String> {
    n.validate_to_run()?;
    let ok = |v: f64| v.is_finite() && v > 0.0;
    if !ok(o.duration_s) || !ok(o.step_s) || !ok(o.report_s) || !o.max_segment_m.is_none_or(ok) {
        return Err(HsError::InvalidInput(
            "la duración y los pasos deben ser positivos".into(),
        ));
    }
    let name: HashMap<u32, &str> = n.nodes.iter().map(|n| (n.id, n.name.as_str())).collect();
    let mut s = Inp::default();
    s.section(
        "TITLE",
        ";;Generado por HYDROSIM. Las cámaras van como almacenamientos de área constante.",
    );
    if !n.inlets.is_empty() {
        s.line(format!(
            ";;{} sumideros no se incluyen: sólo funcionan acoplados a la superficie 2D.",
            n.inlets.len()
        ));
    }
    options(&mut s, n, o);

    // Se amplía hasta el final para que valga lo último, como en HYDROSIM.
    let end = o.duration_s + 3600.0;
    let mut series: Vec<(String, &TimeSeries)> = Vec::new();
    let mut curves = String::new();
    let mut nodes = String::new();
    s.section(
        "STORAGE",
        ";;Nombre Fondo ProfMax ProfInicial Curva Parametros SobreProf Evap",
    );
    for k in &n.nodes {
        let Some(rim) = k.rim() else { continue };
        let sealed = matches!(
            k.kind,
            NodeKind::Chamber {
                cover: Cover::Sealed,
                ..
            }
        );
        let extra = if sealed || o.surcharge.contains(&k.id) {
            HEADROOM
        } else {
            0.0
        };
        let depth = rim - k.invert + extra;
        let shape = match &k.kind {
            NodeKind::Basin { curve, .. } => {
                let c = format!("AREA_{}", k.name);
                for (i, (d, a)) in curve.iter().enumerate() {
                    let kind = if i == 0 { "STORAGE" } else { "" };
                    let _ = writeln!(curves, "{c} {kind} {d} {a}");
                }
                // Sin esto SWMM prolonga la última pendiente de la curva.
                let (d, a) = curve[curve.len() - 1];
                let _ = writeln!(curves, "{c}  {} {a}", d.max(depth) + 1.0);
                format!("TABULAR {c}")
            }
            _ => format!("FUNCTIONAL 0 0 {}", k.area_at(0.0)),
        };
        s.line(format!(
            "{} {} {depth} {} {shape} 0 0",
            k.name, k.invert, k.initial_depth
        ));
    }
    s.section("OUTFALLS", ";;Nombre Fondo Tipo Nivel Clapeta");
    for k in &n.nodes {
        let NodeKind::Outfall { tailwater, flap } = &k.kind else {
            continue;
        };
        let (kind, flap) = match tailwater {
            Tailwater::Free => ("FREE".to_string(), *flap),
            Tailwater::Surface => ("FREE".to_string(), true),
            Tailwater::Normal => ("NORMAL".to_string(), *flap),
            Tailwater::Fixed(h) => (format!("FIXED {h}"), *flap),
            Tailwater::Series(h) => {
                let name = format!("NIVEL_{}", k.name);
                let r = format!("TIMESERIES {name}");
                series.push((name, h));
                (r, *flap)
            }
        };
        s.line(format!("{} {} {kind} {}", k.name, k.invert, yes(flap)));
    }

    let mut conduits = String::new();
    let mut xsections = String::new();
    let mut joints = String::new();
    let mut losses = String::new();
    let mut weirs = String::new();
    let mut orifices = String::new();
    let mut pumps = String::new();
    let mut controls = String::new();
    for l in &n.links {
        let ends = format!("{} {} {}", l.name, name[&l.from], name[&l.to]);
        match &l.kind {
            LinkKind::Conduit(c) => {
                let (shape, raise) = xsection(c);
                let m = segments(c, o.max_segment_m);
                let ends = [l.from, l.to].map(|k| n.node(k).expect("red validada"));
                let z = [0, 1].map(|k| ends[k].invert + c.offsets[k]);
                let top = ends
                    .iter()
                    .filter_map(|k| k.rim())
                    .fold(z[0].max(z[1]) + c.section.height(), f64::max)
                    + HEADROOM;
                for k in 0..m {
                    let id = segment_name(&l.name, k, m);
                    let joint = |k: usize| format!("{}~n{k}", l.name);
                    let from = if k == 0 {
                        ends[0].name.clone()
                    } else {
                        joint(k)
                    };
                    let to = if k + 1 == m {
                        ends[1].name.clone()
                    } else {
                        let r = (k + 1) as f64 / m as f64;
                        let invert = z[0] + r * (z[1] - z[0]);
                        let _ = writeln!(
                            joints,
                            "{} {invert} {} 0 FUNCTIONAL 0 0 {JOINT_AREA} 0 0",
                            joint(k + 1),
                            top - invert
                        );
                        joint(k + 1)
                    };
                    let offset =
                        |end: usize, here: bool| raise + if here { c.offsets[end] } else { 0.0 };
                    let _ = writeln!(
                        conduits,
                        "{id} {from} {to} {} {} {} {} 0 0",
                        c.length / m as f64,
                        c.manning,
                        offset(0, k == 0),
                        offset(1, k + 1 == m)
                    );
                    let _ = writeln!(xsections, "{id} {shape} {}", c.barrels);
                    let entry = if k == 0 { c.losses[0] } else { 0.0 };
                    let exit = if k + 1 == m { c.losses[1] } else { 0.0 };
                    if c.flap || entry > 0.0 || exit > 0.0 {
                        let _ = writeln!(losses, "{id} {entry} {exit} 0 {}", yes(c.flap));
                    }
                }
                if let Some(t) = c.closed_from {
                    // Alcanza con cerrar la entrada.
                    let _ = writeln!(
                        controls,
                        "RULE CIERRE_{}\nIF SIMULATION TIME >= {}\nTHEN CONDUIT {} STATUS = CLOSED\n",
                        l.name,
                        t / 3600.0,
                        segment_name(&l.name, 0, m)
                    );
                }
            }
            LinkKind::Weir {
                crest,
                height,
                width,
                coefficient,
                flap,
            } => {
                let _ = writeln!(
                    weirs,
                    "{ends} TRANSVERSE {crest} {coefficient} {} 0 0 YES",
                    yes(*flap)
                );
                let _ = writeln!(xsections, "{} RECT_OPEN {height} {width} 0 0 1", l.name);
            }
            LinkKind::Orifice {
                crest,
                bottom,
                height,
                width,
                coefficient,
                flap,
            } => {
                let side = if *bottom { "BOTTOM" } else { "SIDE" };
                let _ = writeln!(
                    orifices,
                    "{ends} {side} {crest} {coefficient} {} 0",
                    yes(*flap)
                );
                let shape = match width {
                    None => format!("CIRCULAR {height} 0"),
                    Some(w) => format!("RECT_CLOSED {height} {w}"),
                };
                let _ = writeln!(xsections, "{} {shape} 0 0 1", l.name);
            }
            LinkKind::Pump {
                curve,
                start_depth,
                stop_depth,
            } => {
                let _ = writeln!(
                    pumps,
                    "{ends} BOMBA_{} ON {start_depth} {stop_depth}",
                    l.name
                );
                for (i, (h, q)) in curve.iter().enumerate() {
                    let kind = if i == 0 { "PUMP3" } else { "" };
                    let _ = writeln!(curves, "BOMBA_{} {kind} {h} {q}", l.name);
                }
            }
        }
    }
    let mut inflows = String::new();
    for k in &n.nodes {
        if let Some(q) = &k.inflow {
            let id = format!("CAUDAL_{}", k.name);
            let _ = writeln!(inflows, "{} FLOW {id} FLOW 1 1", k.name);
            series.push((id, q));
        }
    }
    let mut table = String::new();
    for (id, t) in &series {
        let p = &t.points;
        let first = (p[0].0 > 0.0).then_some((0.0, p[0].1));
        let last = p[p.len() - 1];
        let last = (last.0 < end).then_some((end, last.1));
        for (t, v) in first.into_iter().chain(p.iter().copied()).chain(last) {
            let _ = writeln!(table, "{id} {} {v}", t / 3600.0);
        }
    }
    for k in &n.nodes {
        let _ = writeln!(nodes, "{} {} {}", k.name, k.position[0], k.position[1]);
    }
    for (title, body) in [
        // Continúa la sección: SWMM admite repetirla.
        ("STORAGE", joints),
        ("CONDUITS", conduits),
        ("WEIRS", weirs),
        ("ORIFICES", orifices),
        ("PUMPS", pumps),
        ("XSECTIONS", xsections),
        ("LOSSES", losses),
        ("CONTROLS", controls),
        ("INFLOWS", inflows),
        ("CURVES", curves),
        ("TIMESERIES", table),
        ("COORDINATES", nodes),
    ] {
        if !body.is_empty() {
            s.section(title, "");
            s.0.push_str(&body);
        }
    }
    Ok(s.0)
}

#[derive(Default)]
struct Inp(String);

impl Inp {
    fn section(&mut self, name: &str, header: &str) {
        let _ = writeln!(
            self.0,
            "{}[{name}]",
            if self.0.is_empty() { "" } else { "\n" }
        );
        if !header.is_empty() {
            self.line(header);
        }
    }

    fn line(&mut self, s: impl AsRef<str>) {
        let _ = writeln!(self.0, "{}", s.as_ref());
    }
}

fn yes(v: bool) -> &'static str {
    if v { "YES" } else { "NO" }
}

fn options(s: &mut Inp, n: &Network, o: &InpOptions) {
    let start = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .expect("fecha válida");
    let end = start + chrono::Duration::seconds(o.duration_s.ceil() as i64);
    let area = n
        .nodes
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Chamber { area, .. } => Some(*area),
            NodeKind::Basin { curve, .. } => curve.iter().map(|p| p.1).reduce(f64::min),
            NodeKind::Outfall { .. } => None,
        })
        .chain(o.max_segment_m.map(|_| JOINT_AREA))
        .fold(1.0, f64::min);
    s.section("OPTIONS", "");
    let report = (o.report_s.round() as i64).max(1);
    for (k, v) in [
        ("FLOW_UNITS", "CMS".to_string()),
        ("FLOW_ROUTING", "DYNWAVE".into()),
        ("LINK_OFFSETS", "DEPTH".into()),
        ("START_DATE", start.format("%m/%d/%Y").to_string()),
        ("START_TIME", start.format("%H:%M:%S").to_string()),
        ("REPORT_START_DATE", start.format("%m/%d/%Y").to_string()),
        ("REPORT_START_TIME", start.format("%H:%M:%S").to_string()),
        ("END_DATE", end.format("%m/%d/%Y").to_string()),
        ("END_TIME", end.format("%H:%M:%S").to_string()),
        (
            "REPORT_STEP",
            format!(
                "{}:{:02}:{:02}",
                report / 3600,
                report / 60 % 60,
                report % 60
            ),
        ),
        // SWMM recorta el paso de ruteo a WET_STEP.
        ("WET_STEP", "00:05:00".into()),
        ("DRY_STEP", "01:00:00".into()),
        ("ROUTING_STEP", format!("{}", o.step_s)),
        // Paso fijo: el intercambio con la superficie va en ventanas iguales.
        ("VARIABLE_STEP", "0".into()),
        // Por defecto SWMM no deja bajar el paso de 0,5 s durante la corrida.
        ("MINIMUM_STEP", "0.001".into()),
        // Ranura de Preissmann. Con el método por defecto (EXTRAN) un conducto
        // lleno sigue aportando superficie libre a un nodo de almacenamiento:
        // al subir la carga absorbe agua que no figura en ningún volumen.
        // Costo: la ranura agranda la sección y la pérdida por fricción en
        // carga sale hasta un 5 % menor.
        ("SURCHARGE_METHOD", "SLOT".into()),
        ("ALLOW_PONDING", "NO".into()),
        ("INERTIAL_DAMPING", "PARTIAL".into()),
        ("NORMAL_FLOW_LIMITED", "BOTH".into()),
        // Menor que toda área real, para que no la reemplace.
        ("MIN_SURFAREA", format!("{area}")),
        ("MAX_TRIALS", "20".into()),
        ("HEAD_TOLERANCE", "0.0005".into()),
        ("THREADS", "1".into()),
    ] {
        s.line(format!("{k} {v}"));
    }
    s.section("REPORT", "NODES ALL\nLINKS ALL");
}

/// Forma para `[XSECTIONS]` y cuánto sube el fondo útil por los depósitos.
fn xsection(c: &Conduit) -> (String, f64) {
    let free = 1.0 - c.blockage;
    match c.section {
        // SWMM ya sube el fondo de `FILLED_CIRCULAR`.
        Section::Circular { diameter } if c.blockage > 0.0 => (
            format!(
                "FILLED_CIRCULAR {diameter} {} 0 0",
                diameter * sediment_depth(c.blockage)
            ),
            0.0,
        ),
        Section::Circular { diameter } => (format!("CIRCULAR {diameter} 0 0 0"), 0.0),
        Section::RectClosed { height, width } => (
            format!("RECT_CLOSED {} {width} 0 0", height * free),
            height * c.blockage,
        ),
        Section::RectOpen { height, width } => (
            format!("RECT_OPEN {} {width} 0 0", height * free),
            height * c.blockage,
        ),
        Section::Trapezoidal {
            height,
            bottom,
            left,
            right,
        } => (format!("TRAPEZOIDAL {height} {bottom} {left} {right}"), 0.0),
        Section::Egg { height } => (format!("EGG {height} 0 0 0"), 0.0),
    }
}

/// Altura relativa de un segmento circular que ocupa la fracción de área `f`.
fn sediment_depth(f: f64) -> f64 {
    let (mut a, mut b) = (0.0, 1.0);
    for _ in 0..60 {
        let y: f64 = 0.5 * (a + b);
        if segment_fraction(y) < f {
            a = y
        } else {
            b = y
        }
    }
    0.5 * (a + b)
}

/// Fracción de área de un círculo por debajo de la altura relativa `y`.
fn segment_fraction(y: f64) -> f64 {
    let t = 2.0 * (1.0 - 2.0 * y).clamp(-1.0, 1.0).acos();
    (t - t.sin()) / (2.0 * std::f64::consts::PI)
}

// ------------------------------------------------------------- lectura

/// Área de cámara que se asigna a las uniones importadas (diámetro 1,20 m).
pub const DEFAULT_CHAMBER_AREA: f64 = std::f64::consts::PI * 0.36;

type Line = Vec<String>;

struct Sections(HashMap<String, Vec<Line>>);

impl Sections {
    fn parse(text: &str) -> Self {
        let mut map: HashMap<String, Vec<Line>> = HashMap::new();
        let mut current = String::new();
        for l in text.lines() {
            let l = l.split(';').next().unwrap_or("").trim();
            if l.is_empty() {
                continue;
            }
            if let Some(h) = l.strip_prefix('[') {
                current = h.trim_end_matches(']').trim().to_uppercase();
                map.entry(current.clone()).or_default();
                continue;
            }
            map.entry(current.clone()).or_default().push(tokens(l));
        }
        Self(map)
    }

    /// SWMM reconoce las secciones por sus primeras letras.
    fn get(&self, name: &str) -> &[Line] {
        self.0
            .iter()
            .find(|(k, _)| k.starts_with(name))
            .map_or(&[], |(_, v)| v)
    }
}

/// Separa por espacios respetando comillas; un nombre con espacios pasa a
/// llevar guiones bajos.
fn tokens(l: &str) -> Line {
    let mut out = Vec::new();
    let (mut cur, mut quoted, mut any) = (String::new(), false, false);
    for c in l.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(if c.is_whitespace() { '_' } else { c });
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

struct Fields<'a> {
    section: &'a str,
    line: &'a [String],
}

impl Fields<'_> {
    fn str(&self, k: usize) -> HsResult<&str> {
        self.line.get(k).map(String::as_str).ok_or_else(|| {
            HsError::InvalidInput(format!(
                "[{}]: faltan datos en '{}'",
                self.section,
                self.line.join(" ")
            ))
        })
    }

    fn num(&self, k: usize) -> HsResult<f64> {
        let s = self.str(k)?;
        s.parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| {
                HsError::InvalidInput(format!(
                    "[{}]: '{s}' no es un número en '{}'",
                    self.section,
                    self.line.join(" ")
                ))
            })
    }

    /// Número opcional; 0 si falta o es `*`.
    fn opt(&self, k: usize) -> HsResult<f64> {
        match self.line.get(k).map(String::as_str) {
            None | Some("*") => Ok(0.0),
            _ => self.num(k),
        }
    }

    fn yes(&self, k: usize) -> bool {
        self.line
            .get(k)
            .is_some_and(|s| s.eq_ignore_ascii_case("YES"))
    }
}

fn unsupported<T>(m: String) -> HsResult<T> {
    Err(HsError::InvalidInput(m))
}

/// Texto de un `.inp`. SWMM no fija codificación: si no es UTF-8 se lee como
/// Latin-1, lo habitual en archivos guardados con programas de Windows.
pub fn read_text(path: &std::path::Path) -> HsResult<String> {
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|e| e.into_bytes().into_iter().map(char::from).collect()))
}

/// Lee la red de un `.inp` en unidades métricas. Lo que HYDROSIM no representa
/// se omite y queda anotado en `import_report`.
pub fn read(text: &str, name: &str, crs_label: String, crs_wkt: String) -> HsResult<Network> {
    let s = Sections::parse(text);
    let mut n = Network::new(name, crs_label, crs_wkt);
    let mut report: Vec<String> = Vec::new();
    let option = |k: &str| {
        s.get("OPTIONS")
            .iter()
            .find(|l| l[0].eq_ignore_ascii_case(k))
            .and_then(|l| l.get(1))
            .map(|v| v.to_uppercase())
    };
    let q = match option("FLOW_UNITS").as_deref() {
        Some("CMS") => 1.0,
        Some("LPS") => 1e-3,
        Some("MLD") => 1e3 / 86_400.0,
        u => {
            return unsupported(format!(
                "el .inp está en unidades {}: guardalo en SWMM con unidades métricas (CMS, LPS o MLD)",
                u.unwrap_or("CFS (por defecto)")
            ));
        }
    };
    let elevations = option("LINK_OFFSETS").as_deref() == Some("ELEVATION");
    let start = parse_time(
        &option("START_DATE").unwrap_or_default(),
        &option("START_TIME").unwrap_or_else(|| "0".into()),
    );
    let positions: HashMap<String, [f64; 2]> = s
        .get("COORD")
        .iter()
        .filter_map(|l| {
            Some((
                l[0].to_lowercase(),
                [l.get(1)?.parse().ok()?, l.get(2)?.parse().ok()?],
            ))
        })
        .collect();
    let curves = read_curves(&s)?;
    let series = read_series(&s, start, &mut report);
    let mut unplaced = 0;
    let mut add = |n: &mut Network, f: &Fields, depth0: f64, kind: NodeKind| -> HsResult<()> {
        let name = f.str(0)?.to_string();
        let position = positions
            .get(&name.to_lowercase())
            .copied()
            .unwrap_or_else(|| {
                unplaced += 1;
                [0.0, 0.0]
            });
        let id = n.new_id();
        n.nodes.push(Node {
            id,
            name,
            position,
            invert: f.num(1)?,
            initial_depth: depth0,
            inflow: None,
            kind,
        });
        Ok(())
    };

    // Uniones sin profundidad: SWMM usa la corona más alta que llega.
    let crown = crowns(&s, elevations)?;
    let (mut no_depth, mut surcharge, mut dividers) = (0, 0, 0);
    let chamber = |rim: f64, area: f64| NodeKind::Chamber {
        rim,
        area,
        cover: Cover::Lid { diameter: 0.6 },
    };
    for (section, lines) in [("JUNCTIONS", s.get("JUNC")), ("DIVIDERS", s.get("DIVID"))] {
        for line in lines {
            let f = Fields { section, line };
            let divider = section == "DIVIDERS";
            dividers += usize::from(divider);
            let (mut depth, first) = if divider {
                (0.0, 0.0)
            } else {
                (f.opt(2)?, f.opt(3)?)
            };
            surcharge += usize::from(!divider && (f.opt(4)? > 0.0 || f.opt(5)? > 0.0));
            if depth <= 0.0 {
                no_depth += 1;
                depth = crown.get(&f.str(0)?.to_lowercase()).copied().unwrap_or(1.0);
            }
            let rim = f.num(1)? + depth;
            add(
                &mut n,
                &f,
                first.min(depth),
                chamber(rim, DEFAULT_CHAMBER_AREA),
            )?;
        }
    }
    for line in s.get("STORAGE") {
        let f = Fields {
            section: "STORAGE",
            line,
        };
        let depth = f.num(2)?;
        let rim = f.num(1)? + depth;
        let kind = f.str(4)?.to_uppercase();
        let area: Box<dyn Fn(f64) -> f64> = match kind.as_str() {
            "TABULAR" => {
                let c = curves.get(&f.str(5)?.to_lowercase());
                let Some(c) = c.filter(|c| !c.is_empty()) else {
                    return unsupported(format!("[STORAGE]: falta la curva '{}'", f.str(5)?));
                };
                let mut c: Vec<(f64, f64)> = c.iter().map(|p| (p.0, p.1.max(1e-3))).collect();
                if c[0].0 > 0.0 {
                    c.insert(0, (0.0, c[0].1));
                }
                if c.len() == 1 {
                    c.push((depth.max(1.0), c[0].1));
                }
                add(&mut n, &f, f.opt(3)?, NodeKind::Basin { rim, curve: c })?;
                continue;
            }
            "FUNCTIONAL" => {
                let (a1, a2, a0) = (f.num(5)?, f.num(6)?, f.num(7)?);
                Box::new(move |d: f64| a0 + if a1 == 0.0 { 0.0 } else { a1 * d.powf(a2) })
            }
            "CYLINDRICAL" | "CONICAL" => {
                let (a, b, z) = (f.num(5)?, f.num(6)?, f.num(7)?);
                let z = if kind == "CONICAL" { z } else { 0.0 };
                Box::new(move |d: f64| {
                    std::f64::consts::PI * (a / 2.0 * b / 2.0 + b * z * d + b / a * (z * d).powi(2))
                })
            }
            "PARABOLIC" => {
                let (a, b, h) = (f.num(5)?, f.num(6)?, f.num(7)?);
                Box::new(move |d: f64| std::f64::consts::PI * a * b / 4.0 * d / h)
            }
            "PYRAMIDAL" => {
                let (a, b, z) = (f.num(5)?, f.num(6)?, f.num(7)?);
                Box::new(move |d: f64| (a + 2.0 * z * d) * (b + 2.0 * z * d))
            }
            _ => {
                return unsupported(format!(
                    "[STORAGE]: la forma {kind} de '{}' no está implementada",
                    f.str(0)?
                ));
            }
        };
        let kind = if area(0.0) == area(depth) {
            chamber(rim, area(0.0))
        } else {
            NodeKind::Basin {
                rim,
                curve: (0..=20)
                    .map(|k| depth * k as f64 / 20.0)
                    .map(|d| (d, area(d).max(1e-3)))
                    .collect(),
            }
        };
        add(&mut n, &f, f.opt(3)?, kind)?;
    }
    for line in s.get("OUTFALLS") {
        let f = Fields {
            section: "OUTFALLS",
            line,
        };
        let (tailwater, gate) = match f.str(2)?.to_uppercase().as_str() {
            "FREE" => (Tailwater::Free, 3),
            "NORMAL" => (Tailwater::Normal, 3),
            "FIXED" => (Tailwater::Fixed(f.num(3)?), 4),
            "TIMESERIES" => match series.get(&f.str(3)?.to_lowercase()) {
                Some(t) => (Tailwater::Series(t.clone()), 4),
                None => {
                    report.push(format!(
                        "Descarga '{}': no se pudo leer su serie de niveles; quedó como caída libre.",
                        f.str(0)?
                    ));
                    (Tailwater::Free, 4)
                }
            },
            t => {
                report.push(format!(
                    "Descarga '{}': el tipo {t} no está implementado; quedó como caída libre.",
                    f.str(0)?
                ));
                (Tailwater::Free, 4)
            }
        };
        let flap = f.yes(gate);
        add(&mut n, &f, 0.0, NodeKind::Outfall { tailwater, flap })?;
    }
    read_links(&s, &mut n, &curves, q, elevations, &mut report)?;

    let mut patterns = 0;
    let end = option("END_DATE")
        .zip(option("END_TIME"))
        .and_then(|(d, t)| Some(parse_time(&d, &t)? - start?));
    for line in s.get("INFLOWS") {
        let f = Fields {
            section: "INFLOWS",
            line,
        };
        let Some(k) = n
            .nodes
            .iter()
            .position(|k| k.name.eq_ignore_ascii_case(&line[0]))
        else {
            continue;
        };
        if !f.str(1)?.eq_ignore_ascii_case("FLOW") {
            continue;
        }
        let factor = if line.len() > 5 { f.num(5)? } else { 1.0 };
        let base = f.opt(6)?;
        patterns += usize::from(line.len() > 7);
        let id = f.str(2)?;
        let t = match series.get(&id.to_lowercase()) {
            Some(t) => {
                // Fuera de la serie SWMM toma caudal nulo; HYDROSIM mantiene
                // el valor del extremo.
                let mut p = t.points.clone();
                if p[0].0 > 1.0 && p[0].1 != 0.0 {
                    p.insert(0, (p[0].0 - 1.0, 0.0));
                }
                let last = p[p.len() - 1];
                if last.1 != 0.0 && end.is_none_or(|e| last.0 < e) {
                    p.push((last.0 + 1.0, 0.0));
                }
                p
            }
            None if id.is_empty() => vec![(0.0, 0.0)],
            None => {
                report.push(format!(
                    "Nodo '{}': no se pudo leer la serie de caudal '{id}'.",
                    line[0]
                ));
                vec![(0.0, 0.0)]
            }
        };
        n.nodes[k].inflow = Some(TimeSeries::new(
            t.iter()
                .map(|p| (p.0, ((p.1 * factor + base) * q).max(0.0)))
                .collect(),
        )?);
    }

    if no_depth > 0 {
        report.push(format!(
            "{no_depth} nodos no indican profundidad: se tomó la corona del conducto más alto. Revisá la cota de tapa."
        ));
    }
    let junctions = s.get("JUNC").len() + dividers;
    if junctions > 0 {
        report.push(format!(
            "{junctions} uniones pasaron a cámaras de 1,20 m de diámetro con tapa apoyada de 0,60 m: el .inp no trae esas medidas."
        ));
    }
    if dividers > 0 {
        report.push(format!(
            "{dividers} divisores pasaron a cámaras: en onda dinámica SWMM los trata igual."
        ));
    }
    if surcharge > 0 {
        report.push(format!(
            "{surcharge} uniones tenían sobreprofundidad o área de encharcamiento: no se usan (lo resuelve la superficie 2D)."
        ));
    }
    if patterns > 0 {
        report.push(format!(
            "{patterns} caudales base tienen patrón horario: se importaron constantes."
        ));
    }
    if unplaced > 0 {
        report.push(format!(
            "{unplaced} nodos no tienen coordenadas y quedaron en (0, 0)."
        ));
    }
    let read = [
        "TITLE",
        "OPTIONS",
        "JUNCTIONS",
        "DIVIDERS",
        "STORAGE",
        "OUTFALLS",
        "CONDUITS",
        "WEIRS",
        "ORIFICES",
        "PUMPS",
        "XSECTIONS",
        "LOSSES",
        "INFLOWS",
        "CURVES",
        "TIMESERIES",
        "COORDINATES",
        "REPORT",
        "MAP",
        "TAGS",
        "VERTICES",
        "LABELS",
        "BACKDROP",
        "SYMBOLS",
        "PROFILES",
        "POLYGONS",
    ];
    let mut skipped: Vec<_> =
        s.0.iter()
            .filter(|(k, v)| !v.is_empty() && !read.contains(&k.as_str()))
            .map(|(k, v)| format!("[{k}] ({} líneas)", v.len()))
            .collect();
    skipped.sort();
    if !skipped.is_empty() {
        report.push(format!("Secciones no importadas: {}.", skipped.join(", ")));
    }
    if !s.get("VERTICES").is_empty() {
        report.push("Los quiebres de los conductos no se dibujan; su longitud se conserva.".into());
    }
    if n.nodes.is_empty() {
        return unsupported("el .inp no tiene nodos de red".into());
    }
    n.import_report = report;
    n.validate()?;
    Ok(n)
}

/// Altura de la corona más alta que llega a cada nodo, sobre su fondo.
fn crowns(s: &Sections, elevations: bool) -> HsResult<HashMap<String, f64>> {
    let heights: HashMap<String, f64> = s
        .get("XSECT")
        .iter()
        .filter_map(|l| Some((l[0].to_lowercase(), l.get(2)?.parse().ok()?)))
        .collect();
    let inverts: HashMap<String, f64> = ["JUNC", "DIVID"]
        .iter()
        .flat_map(|k| s.get(k))
        .filter_map(|l| Some((l[0].to_lowercase(), l.get(1)?.parse().ok()?)))
        .collect();
    let mut out: HashMap<String, f64> = HashMap::new();
    for line in s.get("CONDUITS") {
        let f = Fields {
            section: "CONDUITS",
            line,
        };
        let h = heights
            .get(&f.str(0)?.to_lowercase())
            .copied()
            .unwrap_or(0.0);
        for (k, off) in [(1, 5), (2, 6)] {
            let node = f.str(k)?.to_lowercase();
            let mut d = f.opt(off)?;
            if elevations {
                let given = line.get(off).is_some_and(|v| v != "*");
                d = if given {
                    d - inverts.get(&node).copied().unwrap_or(d)
                } else {
                    0.0
                };
            }
            let c = out.entry(node).or_insert(0.1);
            *c = c.max(h + d.max(0.0));
        }
    }
    Ok(out)
}

fn read_links(
    s: &Sections,
    n: &mut Network,
    curves: &HashMap<String, Vec<(f64, f64)>>,
    q: f64,
    elevations: bool,
    report: &mut Vec<String>,
) -> HsResult<()> {
    let ids: HashMap<String, (u32, f64, bool)> = n
        .nodes
        .iter()
        .map(|k| (k.name.to_lowercase(), (k.id, k.invert, k.is_outfall())))
        .collect();
    let find = |f: &Fields, k: usize| {
        let name = f.str(k)?;
        ids.get(&name.to_lowercase()).copied().ok_or_else(|| {
            HsError::InvalidInput(format!("'{}' une el nodo inexistente '{name}'", f.line[0]))
        })
    };
    let offset = |f: &Fields, k: usize, invert: f64| -> HsResult<f64> {
        let given = f.line.get(k).is_some_and(|v| v != "*");
        let v = f.opt(k)?;
        Ok(if elevations && given { v - invert } else { v }.max(0.0))
    };
    let shapes: HashMap<String, &Line> = s
        .get("XSECT")
        .iter()
        .map(|l| (l[0].to_lowercase(), l))
        .collect();
    let losses: HashMap<String, &Line> = s
        .get("LOSS")
        .iter()
        .map(|l| (l[0].to_lowercase(), l))
        .collect();
    let push = |n: &mut Network, f: &Fields, mut kind: LinkKind| -> HsResult<()> {
        let (mut a, mut b) = (find(f, 1)?, find(f, 2)?);
        // SWMM admite descargas aguas arriba; HYDROSIM pide el otro sentido.
        if a.2 && !b.2 {
            std::mem::swap(&mut a, &mut b);
            if let LinkKind::Conduit(c) = &mut kind {
                c.offsets.swap(0, 1);
                c.losses.swap(0, 1);
            }
        }
        let id = n.new_id();
        n.links.push(Link {
            id,
            name: f.str(0)?.into(),
            from: a.0,
            to: b.0,
            kind,
        });
        Ok(())
    };
    let shape = |name: &str| {
        shapes.get(&name.to_lowercase()).map(|line| Fields {
            section: "XSECTIONS",
            line,
        })
    };
    let mut omitted = Vec::new();
    let mut ignored: Vec<String> = Vec::new();
    for line in s.get("CONDUITS") {
        let f = Fields {
            section: "CONDUITS",
            line,
        };
        let name = f.str(0)?;
        if f.opt(8)? > 0.0 {
            ignored.push(format!("{name} (caudal máximo)"));
        }
        let Some(x) = shape(name) else {
            omitted.push(format!("{name} (sin sección)"));
            continue;
        };
        let kind = x.str(1)?.to_uppercase();
        let (a, b, c, d) = (x.opt(2)?, x.opt(3)?, x.opt(4)?, x.opt(5)?);
        let mut blockage = 0.0;
        let section = match kind.as_str() {
            "CIRCULAR" => Section::Circular { diameter: a },
            "FILLED_CIRCULAR" => {
                blockage = segment_fraction(b / a);
                Section::Circular { diameter: a }
            }
            "RECT_CLOSED" => Section::RectClosed {
                height: a,
                width: b,
            },
            "RECT_OPEN" => Section::RectOpen {
                height: a,
                width: b,
            },
            "TRAPEZOIDAL" => Section::Trapezoidal {
                height: a,
                bottom: b,
                left: c,
                right: d,
            },
            "TRIANGULAR" => Section::Trapezoidal {
                height: a,
                bottom: 0.0,
                left: b / a / 2.0,
                right: b / a / 2.0,
            },
            "EGG" => Section::Egg { height: a },
            _ => {
                omitted.push(format!("{name} ({kind})"));
                continue;
            }
        };
        let l = losses.get(&name.to_lowercase()).map(|line| Fields {
            section: "LOSSES",
            line,
        });
        if let Some(l) = &l
            && (l.opt(3)? > 0.0 || l.opt(5)? > 0.0)
        {
            ignored.push(format!("{name} (pérdida media o infiltración)"));
        }
        if x.line.len() > 7 {
            ignored.push(format!("{name} (control de alcantarilla)"));
        }
        let (from, to) = (find(&f, 1)?, find(&f, 2)?);
        push(
            n,
            &f,
            LinkKind::Conduit(Conduit {
                length: f.num(3)?,
                manning: f.num(4)?,
                section,
                barrels: (x.opt(6)? as u32).max(1),
                offsets: [offset(&f, 5, from.1)?, offset(&f, 6, to.1)?],
                losses: match &l {
                    Some(l) => [l.opt(1)?, l.opt(2)?],
                    None => [0.0; 2],
                },
                blockage,
                closed_from: None,
                flap: l.is_some_and(|l| l.yes(4)),
            }),
        )?;
    }
    for line in s.get("WEIRS") {
        let f = Fields {
            section: "WEIRS",
            line,
        };
        let name = f.str(0)?;
        let kind = f.str(3)?.to_uppercase();
        let x = shape(name).filter(|_| kind == "TRANSVERSE");
        let Some(x) = x else {
            omitted.push(format!("{name} (vertedero {kind})"));
            continue;
        };
        if f.opt(7)? > 0.0 {
            ignored.push(format!("{name} (contracciones laterales)"));
        }
        let crest = offset(&f, 4, find(&f, 1)?.1)?;
        push(
            n,
            &f,
            LinkKind::Weir {
                crest,
                height: x.num(2)?,
                width: x.num(3)?,
                coefficient: f.num(5)?,
                flap: f.yes(6),
            },
        )?;
    }
    for line in s.get("ORIFICES") {
        let f = Fields {
            section: "ORIFICES",
            line,
        };
        let name = f.str(0)?;
        let Some(x) = shape(name) else {
            omitted.push(format!("{name} (sin sección)"));
            continue;
        };
        let round = x.str(1)?.eq_ignore_ascii_case("CIRCULAR");
        let crest = offset(&f, 4, find(&f, 1)?.1)?;
        push(
            n,
            &f,
            LinkKind::Orifice {
                crest,
                bottom: f.str(3)?.eq_ignore_ascii_case("BOTTOM"),
                height: x.num(2)?,
                width: (!round).then(|| x.num(3)).transpose()?,
                coefficient: f.num(5)?,
                flap: f.yes(6),
            },
        )?;
    }
    for line in s.get("PUMPS") {
        let f = Fields {
            section: "PUMPS",
            line,
        };
        let name = f.str(0)?;
        let curve = curves.get(&format!("pump3:{}", f.str(3)?.to_lowercase()));
        let Some(curve) = curve.filter(|c| c.last().is_some_and(|p| p.1 == 0.0)) else {
            omitted.push(format!("{name} (bomba sin curva altura–caudal hasta 0)"));
            continue;
        };
        push(
            n,
            &f,
            LinkKind::Pump {
                curve: curve.iter().map(|p| (p.0, p.1 * q)).collect(),
                start_depth: f.opt(5)?,
                stop_depth: f.opt(6)?,
            },
        )?;
    }
    for line in s.get("OUTLETS") {
        omitted.push(format!("{} (descargador)", line[0]));
    }
    if !omitted.is_empty() {
        report.push(format!(
            "Enlaces omitidos, sin equivalente todavía: {}.",
            omitted.join(", ")
        ));
    }
    if !ignored.is_empty() {
        report.push(format!(
            "Datos de enlaces que no se usan: {}.",
            ignored.join(", ")
        ));
    }
    Ok(())
}

/// Curvas por nombre; las de bomba tipo 3 llevan el prefijo `pump3:`.
fn read_curves(s: &Sections) -> HsResult<HashMap<String, Vec<(f64, f64)>>> {
    let mut kinds: HashMap<String, String> = HashMap::new();
    let mut out: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    for line in s.get("CURVES") {
        let f = Fields {
            section: "CURVES",
            line,
        };
        let name = f.str(0)?.to_lowercase();
        let mut from = 1;
        if f.str(1)?.parse::<f64>().is_err() {
            kinds.insert(name.clone(), f.str(1)?.to_uppercase());
            from = 2;
        }
        let key = match kinds.get(&name).map(String::as_str) {
            Some("PUMP3") => format!("pump3:{name}"),
            _ => name,
        };
        let points = out.entry(key).or_default();
        for k in (from..line.len().saturating_sub(1)).step_by(2) {
            points.push((f.num(k)?, f.num(k + 1)?));
        }
    }
    Ok(out)
}

/// Series con tiempos en segundos desde el inicio de la simulación.
fn read_series(
    s: &Sections,
    start: Option<f64>,
    report: &mut Vec<String>,
) -> HashMap<String, TimeSeries> {
    let mut raw: HashMap<String, Vec<(f64, f64)>> = HashMap::new();
    let mut dates: HashMap<String, f64> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    for line in s.get("TIMESERIES") {
        let name = line[0].to_lowercase();
        let mut k = 1;
        let mut points = Vec::new();
        let ok = (|| {
            while k < line.len() {
                if let Some(d) = parse_date(&line[k]) {
                    dates.insert(name.clone(), d - start?);
                    k += 1;
                }
                let t = parse_clock(line.get(k)?)? + dates.get(&name).copied().unwrap_or(0.0);
                points.push((t, line.get(k + 1)?.parse::<f64>().ok()?));
                k += 2;
            }
            Some(())
        })();
        if ok.is_none() {
            failed.insert(name);
        } else {
            raw.entry(name).or_default().extend(points);
        }
    }
    let mut out = HashMap::new();
    for (k, p) in raw {
        match TimeSeries::new(p) {
            Ok(t) if !failed.contains(&k) => {
                out.insert(k, t);
            }
            _ => {
                failed.insert(k);
            }
        }
    }
    if !failed.is_empty() {
        let mut f: Vec<_> = failed.into_iter().collect();
        f.sort();
        report.push(format!("Series que no se pudieron leer: {}.", f.join(", ")));
    }
    out
}

/// Fecha `MM/DD/AAAA` en segundos.
fn parse_date(s: &str) -> Option<f64> {
    let s = s.replace('-', "/");
    let d = chrono::NaiveDate::parse_from_str(&s, "%m/%d/%Y").ok()?;
    Some(d.and_hms_opt(0, 0, 0)?.and_utc().timestamp() as f64)
}

/// Horas decimales o `H:MM[:SS]`, en segundos.
fn parse_clock(s: &str) -> Option<f64> {
    if let Ok(h) = s.parse::<f64>() {
        return Some(h * 3600.0);
    }
    let mut t = 0.0;
    let mut unit = 3600.0;
    for p in s.split(':') {
        t += p.parse::<f64>().ok()? * unit;
        unit /= 60.0;
    }
    Some(t)
}

fn parse_time(date: &str, time: &str) -> Option<f64> {
    Some(parse_date(date)? + parse_clock(time)?)
}
