//! Inundaciones reales con marcas de agua relevadas.

use crate::model::{mass_error, solver};
use crate::{Kind, Outcome, Table, data, num};
use anyhow::{Context, Result};
use hs_mesh::{Grid, MeshInput, build};
use hs_model::vector::Geometry;
use hs_surface::{Boundary, Params, Solver, TimeSeries};

fn polygon(exterior: Vec<[f64; 3]>) -> Geometry {
    Geometry::Polygon {
        exterior,
        holes: vec![],
    }
}

/// Nivel en la celda con agua más cercana y distancia hasta ella, como en el
/// ejemplo original de ANUGA.
fn level_near(s: &Solver, g: &Grid, p: [f64; 2]) -> Option<[f64; 2]> {
    (0..g.len())
        .filter(|c| g.active[*c] && s.depth(*c) > 0.01)
        .map(|c| {
            let [x, y] = g.center(c);
            ((x - p[0]).hypot(y - p[1]), c)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(d, c)| [s.bed(c) + s.depth(c), d])
}

/// Merewether, Newcastle (Australia), junio de 2007.
pub fn merewether() -> Result<Outcome> {
    let mut o = Outcome::new(
        "merewether",
        "Inundación urbana de Merewether, 2007",
        Kind::Field,
        "Barrio de Newcastle, Australia, inundado en junio de 2007 (proyecto ARR 15). 19,7 m³/s
         corren entre 58 casas. Manning 0,02 en calles y 0,04 en el resto. Se comparan los
         niveles con cinco marcas relevadas y con el modelo TUFLOW del mismo estudio.",
    );
    let dir = data::external("merewether");
    let dem = data::raster(std::path::Path::new(&format!(
        "/vsizip/{}/topography1.asc",
        dir.join("topography1.zip").display()
    )))?;
    let mut dem = dem;
    dem.crs = Some(hs_gis::Crs::from_epsg(32756)?);
    let mut files: Vec<_> = std::fs::read_dir(dir.join("houses"))
        .context("faltan las casas")?
        .map(|f| Ok(f?.path()))
        .collect::<Result<_>>()?;
    files.sort();
    let houses: Vec<Geometry> = files
        .iter()
        .map(|f| data::ring(f).map(polygon))
        .collect::<Result<_>>()?;
    let road = polygon(data::ring(&dir.join("RoadPolygon.csv"))?);
    let (x0, y0, x1, y1) = dem.bounds();
    // El agua entra por la esquina sudoeste, por donde llega la calle.
    let corner = Geometry::LineString(vec![
        [x0, y0 + 25.0, 0.0],
        [x0, y0, 0.0],
        [x0 + 25.0, y0, 0.0],
    ]);
    let outlet = Geometry::LineString(vec![[x0, y1, 0.0], [x1, y1, 0.0], [x1, y0, 0.0]]);
    let (_, marks) = data::table(&dir.join("ObservationPoints.csv"))?;

    let sizes = [4.0, 2.0, 1.0];
    let mut levels = Vec::new();
    for dx in sizes {
        let (g, _) = build(&MeshInput {
            dem: &dem,
            cell_size: dx,
            domain: None,
            buildings: houses.iter().collect(),
            crests: vec![],
            manning: vec![0.04, 0.02],
            default_material: 0,
            zones: vec![(vec![&road], 1)],
            boundaries: vec![&corner, &outlet],
            perimeter: false,
            coarsen: None,
        })?;
        let b = vec![
            Boundary::Discharge(TimeSeries::constant(19.7)),
            Boundary::FreeFall,
        ];
        let mut s = solver(&g, Params::default(), b)?;
        s.run_until(1000.0);
        o.mass.push(mass_error(&s));
        levels.push(
            marks
                .iter()
                .map(|m| level_near(&s, &g, [m[0], m[1]]).unwrap_or([f64::NAN; 2]))
                .collect::<Vec<_>>(),
        );
    }
    let mut t = Table::new(
        "Niveles (m)",
        &[
            "Marca",
            "Medido",
            "HYDROSIM 4 m",
            "HYDROSIM 2 m",
            "HYDROSIM 1 m",
            "Agua más cercana, 1 m",
            "TUFLOW",
        ],
    );
    let mut order: Vec<usize> = (0..marks.len()).collect();
    order.sort_by(|a, b| marks[*a][2].total_cmp(&marks[*b][2]));
    for k in order {
        let m = &marks[k];
        t.rows.push(vec![
            num(m[2], 0),
            num(m[4], 2),
            num(levels[0][k][0], 2),
            num(levels[1][k][0], 2),
            num(levels[2][k][0], 2),
            format!("a {} m", num(levels[2][k][1], 1)),
            num(m[5], 2),
        ]);
    }
    let worst = |v: &dyn Fn(usize) -> f64| {
        (0..marks.len())
            .map(v)
            .fold(0.0f64, |a, b| if b.is_nan() { f64::NAN } else { a.max(b) })
    };
    let fine = &levels[2];
    o.at_most(
        "Mayor diferencia con las marcas, 1 m",
        worst(&|k| (fine[k][0] - marks[k][4]).abs()),
        0.30,
        2,
        "m",
    );
    o.at_most(
        "Mayor diferencia con TUFLOW, 1 m",
        worst(&|k| (fine[k][0] - marks[k][5]).abs()),
        0.30,
        2,
        "m",
    );
    o.note(&format!(
        "Contra las mismas marcas, la mayor diferencia de TUFLOW es de {} m.",
        num(worst(&|k| (marks[k][5] - marks[k][4]).abs()), 2)
    ));
    o.tables.push(t);
    o.note(
        "La marca 2 está en la orilla: el terreno del modelo en ese punto (23,56 m) supera en 20 cm
         el nivel medido y coincide con el de TUFLOW. Se compara con el agua más cercana, como hace
         el ejemplo original. Un primer criterio propio, que descartaba el agua a más de 3 m, la
         dejaba sin dato.",
    );
    o.note(
        "El caudal es una estimación del estudio original y las marcas se relevaron después de la
         crecida: parte de la diferencia es de los datos, no del modelo.",
    );
    Ok(o)
}
