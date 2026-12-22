//! `hs-report`: informe PDF y video de una corrida terminada.
//!
//! El informe sale sólo de lo que hay en la carpeta de la corrida: la misma
//! corrida con las mismas opciones da el mismo archivo.

mod text;
pub mod video;
mod world;

use chrono::{Datelike, Timelike};
use hs_core::{HsError, HsResult};
use hs_model::Project;
use hs_model::surface::{BoundaryCondition, SurfaceModel};
use hs_model::vector::{FeatureClass, VectorLayer};
use hs_post::chart::{self, Line};
use hs_post::map::{self, Map, Overlay, Scale};
use hs_post::{Hazard, When, num};
use hs_simulation::results::JOB_FILE;
use hs_simulation::{Field, Run, RunScene, load_job, load_scene};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use text::{condition, duration, infiltration, sentence, volume};

pub use hs_post::map::Section;

/// Filas de una tabla larga; las demás se cuentan en el texto.
const ROWS: usize = 25;
/// Puntos por curva.
const POINTS: usize = 1500;

pub struct Options<'a> {
    /// Tirante desde el que una celda se considera con agua (m).
    pub wet: f64,
    pub sections: &'a [Section],
    /// Otra corrida para comparar.
    pub compare: Option<&'a Run>,
    pub notes: String,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            wet: 0.05,
            sections: &[],
            compare: None,
            notes: String::new(),
        }
    }
}

struct Report<'a> {
    run: &'a Run,
    o: &'a Options<'a>,
    model: &'a SurfaceModel,
    project: &'a Project,
    scene: &'a RunScene,
    files: Vec<(String, Vec<u8>)>,
}

/// La escala de tirantes empieza en el mínimo y su segundo corte es 0,10 m.
fn check_wet(wet: f64) -> HsResult<()> {
    if 0.0 < wet && wet < 0.1 {
        Ok(())
    } else {
        Err(HsError::InvalidInput(
            "el tirante mínimo tiene que estar entre 0 y 0,10 m".into(),
        ))
    }
}

/// Informe en PDF.
pub fn pdf(run: &Run, o: &Options) -> HsResult<Vec<u8>> {
    check_wet(o.wet)?;
    let job = load_job(&run.dir)?;
    let scene = load_scene(&run.dir)?;
    let hash = sha256(&run.dir.join(JOB_FILE))?;
    let mut r = Report {
        run,
        o,
        model: job.surface_model()?,
        project: &job.project,
        scene: &scene,
        files: Vec::new(),
    };
    let data = r.data(&hash)?;
    let mut files = r.files;
    let data = serde_json::to_vec(&data).map_err(|e| HsError::Engine(e.to_string()))?;
    files.push(("datos.json".into(), data));
    let t = run.summary.finished_utc;
    let date = typst::foundations::Datetime::from_ymd_hms(
        t.year(),
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
    );
    world::pdf(include_str!("informe.typ"), files, hash, date)
}

fn sha256(path: &std::path::Path) -> HsResult<String> {
    let d = Sha256::digest(std::fs::read(path)?);
    Ok(d.iter().map(|b| format!("{b:02x}")).collect())
}

/// Eje de tiempo: factor desde segundos y rótulo.
fn time_axis(duration_s: f64) -> (f64, &'static str) {
    if duration_s > 3.0 * 3600.0 {
        (1.0 / 3600.0, "Tiempo (h)")
    } else {
        (1.0 / 60.0, "Tiempo (min)")
    }
}

impl Report<'_> {
    fn data(&mut self, hash: &str) -> HsResult<Value> {
        let s = &self.run.summary;
        let info = &self.project.info;
        let maps = self.maps()?;
        let inundated = maps.1;
        let mut card = vec![
            row("Corrida terminada", text::date(s.finished_utc)),
            row("Programa", format!("HYDROSIM {}", s.version)),
        ];
        if !info.author.is_empty() {
            card.insert(0, row("Autor", &info.author));
        }
        if !info.description.is_empty() {
            card.push(row("Proyecto", &info.description));
        }
        Ok(json!({
            "titulo": "Informe de simulación hidráulica 2D",
            "autor": info.author,
            "proyecto": info.name,
            "modelo": s.model,
            "version": s.version,
            "huella": hash,
            "notas": self.o.notes,
            "ficha": card,
            "resumen": self.main_results(inundated),
            "advertencias": s.warnings,
            "entrada": self.inputs(),
            "lluvia": self.rain(),
            "materiales": self.materials(),
            "bordes": self.boundaries(),
            "mapas": maps.0,
            "graficos": self.series()?,
            "secciones": self.sections()?,
            "edificios": self.buildings()?,
            "red": self.network(),
            "comparacion": self.comparison()?,
            "balance": self.balance(),
            "limitaciones": self.limits(),
            "reproduccion": self.reproduction(hash)?,
        }))
    }

    fn main_results(&self, inundated: f64) -> Vec<Value> {
        let s = &self.run.summary;
        let domain = s.domain_m2();
        let b = &s.balance;
        let entered = b.rain + b.inflow + b.from_network;
        let mut out = vec![
            row(
                "Superficie con agua",
                format!(
                    "{} m² ({} % del dominio) con {} m o más en algún momento",
                    num(inundated, 0),
                    num(100.0 * inundated / domain, 1),
                    num(self.o.wet, 2)
                ),
            ),
            row("Tirante máximo", format!("{} m", num(s.max_depth, 2))),
            row(
                "Velocidad máxima",
                format!(
                    "{} m/s (Froude máximo {})",
                    num(s.max_speed, 2),
                    num(s.max_froude, 2)
                ),
            ),
            row("Agua que entró a la superficie", volume(entered)),
        ];
        if let Some(n) = &s.network {
            out.push(row("Captada por la red", volume(n.balance.captured)));
            out.push(row(
                "Devuelta por bocas de la red",
                volume(n.balance.surcharged),
            ));
        }
        let e = s
            .network
            .as_ref()
            .map_or(b.relative_error, |n| n.balance.relative_error);
        out.push(row(
            "Error del balance de masa",
            format!("{} del agua que entró", text::scientific(e)),
        ));
        out
    }

    fn inputs(&self) -> Vec<Value> {
        let (s, m) = (&self.run.summary, self.model);
        let mut out = Vec::new();
        if let Some(t) = self.project.terrains.iter().find(|t| t.id == m.terrain) {
            out.push(row(
                "Terreno",
                format!(
                    "{}: {} × {} celdas de {} m, {}",
                    t.name,
                    t.width,
                    t.height,
                    num(t.cell_size(), 2),
                    t.crs_label
                ),
            ));
            if !t.operations.is_empty() {
                let ops: Vec<String> = t.operations.iter().map(|o| o.describe()).collect();
                out.push(row("Ediciones del terreno", ops.join("; ")));
            }
        }
        let from = if s.uniform_cells.is_some() {
            "desde "
        } else {
            ""
        };
        out.push(row(
            "Malla",
            format!(
                "{} celdas de {from}{} m ({} bloqueadas por edificios)",
                num(s.active_cells as f64, 0),
                num(s.cell_size, 2),
                num(s.blocked_cells as f64, 0)
            ),
        ));
        if let (Some(c), Some(n)) = (&m.coarsening, s.uniform_cells) {
            out.push(row(
                "Celdas más grandes",
                format!(
                    "Hasta {} veces, donde el terreno se aparta menos de {} m de un plano. \
                     Con todas finas serían {} celdas",
                    c.factor(),
                    num(c.relief_m, 2),
                    num(n as f64, 0)
                ),
            ));
        }
        for c in &m.crests {
            let name = self.project.vectors.iter().find(|v| v.id == c.layer);
            let name = name.map_or("(capa eliminada)", |v| &v.name);
            out.push(row(
                "Cordones y muros",
                match c.height_m {
                    Some(h) => format!("{name}: {} m sobre el terreno", num(h, 2)),
                    None => format!("{name}: con la cota de sus líneas"),
                },
            ));
        }
        out.push(row("Ecuaciones", s.equations.label()));
        let device = s.device.as_deref().unwrap_or("CPU");
        out.push(row("Calculado en", device));
        out.push(row("Duración simulada", duration(s.duration_s)));
        let perimeter = match &m.perimeter {
            Some(c) => condition(c),
            None => "Cerrado".into(),
        };
        out.push(row("Resto del contorno", perimeter));
        if let Some(n) = self.scene.network.as_ref() {
            out.push(row(
                "Red de drenaje",
                format!(
                    "{}: {} nodos, {} tramos, {} bocas; intercambio cada {} s",
                    n.name,
                    n.nodes.len(),
                    n.links.len(),
                    n.inlets.len(),
                    num(s.network.as_ref().map_or(f64::NAN, |k| k.step_s), 2)
                ),
            ));
        }
        out
    }

    fn rain(&mut self) -> Value {
        let Some(s) = self
            .project
            .storms
            .iter()
            .find(|s| Some(s.id) == self.model.storm)
        else {
            return Value::Null;
        };
        let h = &s.hyetograph;
        let (f, label) = time_axis(h.duration_s());
        let edges: Vec<f64> = h.edges_s.iter().map(|t| t * f).collect();
        let mm: Vec<f64> = h.intensity_m_s.iter().map(|i| i * 3.6e6).collect();
        let svg = chart::bars(label, "Intensidad (mm/h)", &edges, &mm);
        self.files.push(("lluvia.svg".into(), svg.into_bytes()));
        json!({
            "titulo": format!("Hietograma de “{}”", s.name),
            "texto": sentence(&[
                format!(
                    "“{}”: {} mm en {}, con {} mm/h de intensidad máxima, uniforme en todo el dominio",
                    s.name,
                    num(1000.0 * h.total_depth_m(), 1),
                    duration(h.duration_s()),
                    num(h.peak_m_s() * 3.6e6, 1)
                ),
                s.description.clone(),
            ]),
        })
    }

    fn materials(&self) -> Vec<Value> {
        let m = self.model;
        self.project
            .materials
            .iter()
            .filter(|k| k.id == m.default_material || m.zones.iter().any(|z| z.material == k.id))
            .map(|k| {
                json!([
                    k.name,
                    num(k.manning_n, 3),
                    num(1000.0 * k.depression_m, 1),
                    infiltration(&k.infiltration),
                    k.source
                ])
            })
            .collect()
    }

    fn boundaries(&self) -> Vec<Value> {
        self.model
            .boundaries
            .iter()
            .map(|b| json!([b.name, b.condition.label(), text::detail(&b.condition)]))
            .collect()
    }

    fn save(&mut self, file: &str, title: String, note: &str, m: Map) -> Value {
        self.files.push((file.into(), m.svg.into_bytes()));
        let s = &self.run.summary;
        let domain = s.domain_m2();
        let classes: Vec<Value> = m
            .classes
            .iter()
            .map(|c| {
                let [r, g, b] = c.color;
                json!({
                    "color": format!("#{r:02x}{g:02x}{b:02x}"),
                    "nombre": c.label,
                    "area": num(c.area, 0),
                    "parte": num(100.0 * c.area / domain, 1),
                })
            })
            .collect();
        json!({"archivo": file, "titulo": title, "nota": note, "clases": classes})
    }

    /// Mapas y superficie alcanzada (m²).
    fn maps(&mut self) -> HsResult<(Vec<Value>, f64)> {
        let wet = self.o.wet;
        let over = Overlay {
            sections: self.o.sections,
            network: self.scene.network.as_ref(),
        };
        let depth = self.run.load(Field::MaxDepth)?;
        let speed = self.run.load(Field::MaxSpeed)?;
        let is_wet = |k: usize| depth.data[k] as f64 >= wet;
        let mut out = Vec::new();

        let scale = Scale::depth(wet);
        let class: Vec<Option<u8>> = (0..depth.data.len())
            .map(|k| is_wet(k).then(|| scale.class(depth.data[k] as f64)))
            .collect();
        let m = map::draw(self.scene, &class, &scale, over)?;
        let inundated = m.classes.iter().map(|c| c.area).sum();
        out.push(self.save(
            "mapa_tirante.svg",
            "Tirante máximo. En gris claro, terreno sin agua; en gris oscuro, edificios; en blanco, \
             fuera del cálculo.".into(),
            "",
            m,
        ));

        let scale = Scale::speed();
        let class: Vec<Option<u8>> = (0..depth.data.len())
            .map(|k| is_wet(k).then(|| scale.class(speed.data[k] as f64)))
            .collect();
        let bare = Overlay::default();
        let m = map::draw(self.scene, &class, &scale, bare)?;
        let title = "Velocidad máxima donde hay agua.".into();
        out.push(self.save("mapa_velocidad.svg", title, "", m));

        let class: Vec<Option<u8>> = hs_post::hazard_map(self.run, wet)?
            .1
            .into_iter()
            .map(|h| h.map(|h| h as u8))
            .collect();
        let m = map::draw(self.scene, &class, &Scale::hazard(), bare)?;
        out.push(self.save(
            "mapa_peligrosidad.svg",
            "Peligrosidad según la guía australiana 7-3 (AIDR, 2017).".into(),
            "Cada celda toma la clase que resulta de su tirante, su velocidad y su producto \
             máximos. Los dos primeros pueden no coincidir en el tiempo: la clase queda del \
             lado seguro.",
            m,
        ));
        Ok((out, inundated))
    }

    fn series(&mut self) -> HsResult<Vec<Value>> {
        let (_, cols) = self.run.series()?;
        let (f, label) = time_axis(self.run.summary.duration_s);
        let n = cols[0].len();
        let step = n.div_ceil(POINTS).max(1);
        // El último punto siempre está.
        let keep: Vec<usize> = (0..n).filter(|k| k % step == 0 || k + 1 == n).collect();
        let line = |name: &str, c: usize| Line {
            name: name.into(),
            points: keep
                .iter()
                .map(|k| (cols[0][*k] * f, Some(cols[c][*k])))
                .collect(),
        };
        let mut out = Vec::new();
        // Columnas fijas antes de las de los bordes.
        let first = cols.len() - self.run.summary.boundaries.len();
        let mut by_peak: Vec<(usize, f64)> = (first..cols.len())
            .map(|c| (c, cols[c].iter().fold(0.0, |m: f64, v| m.max(v.abs()))))
            .collect();
        by_peak.sort_by(|a, b| b.1.total_cmp(&a.1));
        by_peak.truncate(chart::SERIES.len());
        by_peak.sort_by_key(|p| p.0);
        if !by_peak.is_empty() {
            let lines: Vec<Line> = by_peak
                .iter()
                .map(|(c, _)| line(&self.run.summary.boundaries[c - first], *c))
                .collect();
            let svg = chart::lines(label, "Caudal que sale (m³/s)", &lines, true);
            self.files.push(("bordes.svg".into(), svg.into_bytes()));
            let peaks: Vec<String> = by_peak
                .iter()
                .map(|(c, p)| {
                    format!(
                        "{}: {} m³/s",
                        self.run.summary.boundaries[c - first],
                        num(*p, 3)
                    )
                })
                .collect();
            let all = if by_peak.len() < self.run.summary.boundaries.len() {
                " Se muestran los de mayor caudal."
            } else {
                ""
            };
            out.push(json!({
                "archivo": "bordes.svg",
                "titulo": format!(
                    "Caudal neto por los bordes; negativo si entra. Máximos: {}.{all}",
                    peaks.join("; ")
                ),
            }));
        }
        let svg = chart::lines(label, "Volumen (m³)", &[line("", 1)], true);
        self.files.push(("volumen.svg".into(), svg.into_bytes()));
        out.push(json!({
            "archivo": "volumen.svg",
            "titulo": "Agua almacenada en la superficie.",
        }));
        Ok(out)
    }

    fn sections(&mut self) -> HsResult<Vec<Value>> {
        let mut out = Vec::new();
        for (k, s) in self.o.sections.iter().enumerate() {
            let p = hs_post::profile(self.run, &s.points, When::Max)?;
            let q = hs_post::discharge(self.run, &s.points)?;
            let (f, label) = time_axis(self.run.summary.duration_s);
            let line = Line {
                name: String::new(),
                points: q.iter().map(|(t, q)| (t * f, Some(*q))).collect(),
            };
            let (a, b) = (format!("perfil_{k}.svg"), format!("caudal_{k}.svg"));
            let svg = chart::section(&p, self.o.wet);
            self.files.push((a.clone(), svg.into_bytes()));
            let svg = chart::lines(label, "Caudal (m³/s)", &[line], true);
            self.files.push((b.clone(), svg.into_bytes()));
            let peak =
                q.iter().copied().fold(
                    (0.0, 0.0),
                    |m: (f64, f64), v| if v.1.abs() > m.1.abs() { v } else { m },
                );
            out.push(json!({
                "nombre": s.name,
                "perfil": a,
                "caudal": b,
                "texto": format!(
                    "Longitud {} m. Mayor caudal entre los instantes guardados: {} m³/s a los {}.",
                    num(p.length(), 1),
                    num(peak.1, 3),
                    duration(peak.0)
                ),
            }));
        }
        Ok(out)
    }

    fn buildings(&self) -> HsResult<Value> {
        let all = &self.scene.buildings;
        if all.is_empty() {
            return Ok(Value::Null);
        }
        let hit = hs_post::affected_buildings(self.run, all, self.o.wet)?;
        let worst = hit.iter().filter(|a| a.hazard >= Hazard::H5).count();
        let rows: Vec<Value> = hit
            .iter()
            .take(ROWS)
            .map(|a| {
                json!([
                    (a.index + 1).to_string(),
                    num(a.at[0], 1),
                    num(a.at[1], 1),
                    num(a.depth, 2),
                    a.hazard.label(),
                    a.arrival.map_or("—".into(), duration)
                ])
            })
            .collect();
        Ok(json!({
            "texto": format!(
                "{} de {} edificios tienen {} m de agua o más contra sus paredes; {} en clase H5 \
                 o H6. El modelo no calcula agua adentro.",
                hit.len(),
                all.len(),
                num(self.o.wet, 2),
                worst
            ),
            "titulo": listed(rows.len(), hit.len(), "Edificios alcanzados, por tirante"),
            "filas": rows,
        }))
    }

    fn network(&self) -> Value {
        let Some(n) = &self.run.summary.network else {
            return Value::Null;
        };
        let mut nodes: Vec<_> = n.nodes.iter().collect();
        nodes.sort_by(|a, b| {
            (b.flooded.total_cmp(&a.flooded))
                .then((a.rim - a.max_level).total_cmp(&(b.rim - b.max_level)))
        });
        let mut links: Vec<_> = n.links.iter().collect();
        links.sort_by(|a, b| {
            let f = |l: &hs_simulation::results::LinkResult| l.max_fill.unwrap_or(-1.0);
            f(b).total_cmp(&f(a))
                .then(b.max_flow.total_cmp(&a.max_flow))
        });
        let mut openings: Vec<_> = n.openings.iter().collect();
        openings.sort_by(|a, b| b.captured.total_cmp(&a.captured));
        let full = links.iter().filter(|l| l.max_fill >= Some(1.0)).count();
        let over = nodes.iter().filter(|k| k.max_level >= k.rim).count();
        json!({
            "texto": format!(
                "“{}”, resuelta con SWMM 5.2.4 (onda dinámica). {} tramos llegan a llenarse y en \
                 {} nodos el nivel alcanza la tapa. Error de continuidad que informa SWMM: {} %.",
                n.name, full, over, num(n.swmm_continuity_pct, 3)
            ),
            "titulo_nodos": listed(ROWS.min(nodes.len()), nodes.len(), "Nodos, del más al menos comprometido"),
            "nodos": nodes.iter().take(ROWS).map(|k| json!([
                k.name, num(k.invert, 2), num(k.rim, 2), num(k.max_level, 2),
                num(k.rim - k.max_level, 2), num(k.flooded, 1)
            ])).collect::<Vec<_>>(),
            "titulo_tramos": listed(ROWS.min(links.len()), links.len(), "Tramos, del más al menos lleno"),
            "tramos": links.iter().take(ROWS).map(|l| json!([
                l.name, num(l.max_flow, 3),
                l.max_fill.map_or("—".into(), |f| format!("{} %", num(100.0 * f, 0)))
            ])).collect::<Vec<_>>(),
            "titulo_bocas": listed(ROWS.min(openings.len()), openings.len(), "Bocas, por volumen captado"),
            "bocas": openings.iter().take(ROWS).map(|k| json!([
                k.name, num(k.max_in, 3), num(k.max_out, 3), num(k.captured, 1), num(k.returned, 1)
            ])).collect::<Vec<_>>(),
        })
    }

    fn comparison(&mut self) -> HsResult<Value> {
        let Some(other) = self.o.compare else {
            return Ok(Value::Null);
        };
        let c = hs_post::compare(self.run, other, self.o.wet)?;
        let scale = Scale::difference();
        let class: Vec<Option<u8>> = c
            .difference
            .data
            .iter()
            .map(|d| (!d.is_nan()).then(|| scale.class(*d as f64)))
            .collect();
        let m = map::draw(self.scene, &class, &scale, Overlay::default())?;
        let name = format!(
            "“{}” ({})",
            other.summary.model,
            text::date(other.summary.finished_utc)
        );
        let map = self.save(
            "mapa_comparacion.svg",
            "Cambio del tirante máximo respecto de esta corrida.".into(),
            "",
            m,
        );
        let mut notes = vec![
            "Diferencia entre los tirantes máximos: la otra corrida menos ésta. “Sube” es que la \
             otra tiene más agua"
                .to_string(),
        ];
        if c.resampled {
            notes.push(
                "Las mallas no coinciden: se compara cada celda de ésta con la que contiene su \
                 centro en la otra, y parte de la diferencia es de la malla"
                    .into(),
            );
        }
        if c.outside > 0.0 {
            notes.push(format!(
                "{} m² de ésta no tienen correspondencia en la otra",
                num(c.outside, 0)
            ));
        }
        let m2 = |v: f64| format!("{} m²", num(v, 0));
        Ok(json!({
            "nombre": name,
            "texto": sentence(&notes),
            "resumen": [
                row("Superficie con agua", format!("{} en ésta, {} en la otra", m2(c.wet[0]), m2(c.wet[1]))),
                row("Sube", format!("{}, hasta {} m", m2(c.deeper), num(c.most, 2))),
                row("Baja", format!("{}, hasta {} m", m2(c.shallower), num(-c.least, 2))),
                row("Con agua sólo en la otra", m2(c.newly_wet)),
                row("Con agua sólo en ésta", m2(c.newly_dry)),
            ],
            "mapa": map,
        }))
    }

    fn balance(&self) -> Value {
        let s = &self.run.summary;
        let (title, rows, e) = match &s.network {
            None => {
                let b = &s.balance;
                let rows = vec![
                    ("Lluvia", b.rain),
                    ("Entrada por bordes", b.inflow),
                    ("Infiltración", -b.infiltration),
                    ("Salida por bordes", -b.outflow),
                    ("Almacenado al final", -b.storage),
                    ("Diferencia", b.error),
                ];
                ("Balance de la superficie", rows, b.relative_error)
            }
            Some(n) => {
                let b = &n.balance;
                let rows = vec![
                    ("Lluvia", b.rain),
                    ("Entrada por bordes", b.surface_inflow),
                    ("Caudales directos a la red", b.network_inflow),
                    ("Infiltración", -b.infiltration),
                    ("Salida por bordes", -b.surface_outflow),
                    ("Descargas de la red fuera del terreno", -b.network_outflow),
                    ("Rebalse perdido", -b.flooded),
                    ("Almacenado en la superficie", -b.surface_storage),
                    ("Almacenado en la red", -b.network_storage),
                    ("En tránsito entre ambas", -b.transit),
                    ("Diferencia", b.error),
                ];
                (
                    "Balance conjunto de superficie y red",
                    rows,
                    b.relative_error,
                )
            }
        };
        let rows: Vec<Value> = rows
            .iter()
            .map(|(n, v)| {
                let small = *v != 0.0 && v.abs() < 5e-4;
                json!([
                    n,
                    if small {
                        text::scientific(*v)
                    } else {
                        num(*v, 3)
                    }
                ])
            })
            .collect();
        json!({
            "titulo": title,
            "filas": rows,
            "texto": format!(
                "Lo que entra va con signo positivo y lo que sale o queda, negativo. Error \
                 relativo: {}. Un balance cerrado indica que el cálculo no crea ni pierde agua; \
                 no dice si los datos de entrada son correctos.",
                text::scientific(e)
            ),
        })
    }

    fn limits(&self) -> Vec<String> {
        let (s, m) = (&self.run.summary, self.model);
        let mut out = vec![
            "Flujo promediado en la vertical: no representa remolinos verticales, impacto contra \
             paredes ni presión no hidrostática."
                .to_string(),
            format!(
                "Cada celda de {} m tiene una sola cota. {}",
                num(s.cell_size, 2),
                if m.crests.is_empty() {
                    "Cordones, muros y pasos más angostos que una celda no aparecen salvo que el \
                     terreno ya los incluya."
                } else {
                    "Los cordones y muros dibujados como líneas de quiebre ocupan una celda de \
                     ancho; los demás, y los pasos más angostos que una celda, no aparecen."
                }
            ),
            "Los valores de Manning e infiltración son datos de entrada. El programa no comprueba \
             que estén calibrados con mediciones."
                .into(),
            "Sin obstrucciones por vehículos, basura ni arrastre de sedimentos.".into(),
        ];
        if let Some(c) = &m.coarsening {
            out.push(format!(
                "Fuera de las zonas finas hay celdas de hasta {} m: ahí el agua se ve menos \
                 definida, aunque los mapas estén dibujados con la celda más chica.",
                num(s.cell_size * f64::from(c.factor()), 2)
            ));
        }
        if s.equations == hs_model::surface::Equations::LocalInertial {
            out.push(
                "Se usaron las ecuaciones de inercia local: aproximan el flujo lento y no son \
                 adecuadas con flujo rápido o resaltos."
                    .into(),
            );
        }
        if m.storm.is_some() {
            out.push("La lluvia es uniforme en todo el dominio.".into());
        }
        if !self.scene.buildings.is_empty() {
            out.push("Los edificios son obstáculos macizos: no entra agua.".into());
        }
        let inflow = |c: &BoundaryCondition| matches!(c, BoundaryCondition::Discharge(_));
        if m.boundaries.iter().any(|b| inflow(&b.condition)) {
            out.push(
                "Los caudales de entrada se reparten a lo ancho del borde según la conducción de \
                 cada celda."
                    .into(),
            );
        }
        if s.network.is_some() {
            out.push(
                "El intercambio entre superficie y red usa ecuaciones de vertedero y orificio en \
                 cada boca, con los coeficientes cargados."
                    .into(),
            );
        }
        let unused = |v: &&VectorLayer| {
            v.count(FeatureClass::Breakline) > 0 && !m.crests.iter().any(|c| c.layer == v.id)
        };
        let names: Vec<_> = self.project.vectors.iter().filter(unused).collect();
        if !names.is_empty() {
            let names: Vec<&str> = names.iter().map(|v| v.name.as_str()).collect();
            out.push(format!(
                "Las líneas de quiebre de {} no intervienen en la malla.",
                names.join(", ")
            ));
        }
        out.push(
            "La validación del programa, con los casos que cumple y los que no, está en su \
             documento VALIDATION_REPORT."
                .into(),
        );
        out
    }

    fn reproduction(&self, hash: &str) -> HsResult<Vec<Value>> {
        let s = &self.run.summary;
        let dir = self.run.dir.file_name().unwrap_or_default();
        let mut out = vec![
            row("Carpeta de la corrida", dir.to_string_lossy()),
            row("SHA-256 de corrida.json", hash),
        ];
        let bed = self.run.dir.join(Field::Bed.file());
        if bed.exists() {
            out.push(row("SHA-256 de fondo.tif", sha256(&bed)?));
        }
        out.push(row(
            "Cálculo",
            format!(
                "{} pasos (mínimo {} s) en {}",
                num(s.steps as f64, 0),
                num(s.dt_min, 4),
                duration(s.wall_s)
            ),
        ));
        out.push(row(
            "Para repetirla",
            "corrida.json guarda todos los datos del modelo; el terreno está en la carpeta del \
             proyecto. La misma corrida y las mismas opciones dan este mismo archivo.",
        ));
        Ok(out)
    }
}

fn row(name: &str, value: impl AsRef<str>) -> Value {
    json!([name, value.as_ref()])
}

fn listed(shown: usize, all: usize, title: &str) -> String {
    if shown < all {
        format!("{title} (los primeros {shown} de {all}).")
    } else {
        format!("{title}.")
    }
}
