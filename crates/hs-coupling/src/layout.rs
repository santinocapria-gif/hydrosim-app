//! Ubicación de las bocas y descargas de la red en la malla.

use crate::Opening;
use hs_core::{HsError, HsResult};
use hs_mesh::Grid;
use hs_model::network::*;

/// Hasta cuántas celdas se corre una boca que cae en una celda inactiva.
const REACH: f64 = 3.0;
/// Diferencia entre tapa y terreno que se avisa (m).
const RIM_TOLERANCE: f64 = 0.2;

#[derive(Debug, Clone, PartialEq)]
pub struct Connection {
    pub name: String,
    /// Índice en `Network::nodes`.
    pub node: usize,
    pub cell: usize,
    pub opening: Opening,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceOutfall {
    pub node: usize,
    pub cell: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    pub connections: Vec<Connection>,
    pub outfalls: Vec<SurfaceOutfall>,
    pub warnings: Vec<String>,
}

/// Ubica en la malla cada sumidero, tapa y descarga al terreno. Las posiciones
/// de la red deben estar en el CRS de la malla.
pub fn layout(n: &Network, g: &Grid) -> HsResult<Layout> {
    let mut out = Layout::default();
    let index = |id: u32| {
        n.nodes
            .iter()
            .position(|k| k.id == id)
            .ok_or_else(|| HsError::InvalidInput(format!("nodo {id} inexistente en la red")))
    };
    let mut moved = Vec::new();
    let mut place = |name: &str, p: [f64; 2]| {
        let c = g.cell_near(p, REACH)?;
        let [x, y] = g.center(c);
        if (x - p[0]).abs().max((y - p[1]).abs()) > 0.5001 * g.size(c) {
            moved.push(name.to_string());
        }
        Some(c)
    };

    let mut outside = Vec::new();
    for i in &n.inlets {
        match place(&i.name, i.position) {
            Some(cell) => out.connections.push(Connection {
                name: i.name.clone(),
                node: index(i.node)?,
                cell,
                opening: Opening::inlet(&i.kind, i.clogging),
            }),
            None => outside.push(i.name.clone()),
        }
    }
    let mut lids = Vec::new();
    let mut uneven: Vec<(String, f64)> = Vec::new();
    let mut buried = Vec::new();
    for (k, node) in n.nodes.iter().enumerate() {
        match &node.kind {
            NodeKind::Chamber { rim, cover, .. } => {
                let opening = match cover {
                    Cover::Sealed => continue,
                    Cover::Lid { diameter } => Opening::round(*diameter, false),
                    Cover::Open { diameter } => Opening::round(*diameter, true),
                };
                let Some(cell) = place(&node.name, node.position) else {
                    lids.push(node.name.clone());
                    continue;
                };
                let gap = rim - g.z[cell];
                if gap.abs() > RIM_TOLERANCE {
                    uneven.push((node.name.clone(), gap));
                }
                out.connections.push(Connection {
                    name: node.name.clone(),
                    node: k,
                    cell,
                    opening,
                });
            }
            NodeKind::Basin { .. } => {}
            NodeKind::Outfall { tailwater, .. } if *tailwater == Tailwater::Surface => {
                let Some(cell) = place(&node.name, node.position) else {
                    return Err(HsError::InvalidInput(format!(
                        "la descarga '{}' vuelca al terreno pero está fuera del dominio 2D",
                        node.name
                    )));
                };
                if node.invert < g.z[cell] - RIM_TOLERANCE {
                    buried.push(node.name.clone());
                }
                out.outfalls.push(SurfaceOutfall { node: k, cell });
            }
            NodeKind::Outfall { .. } => {}
        }
    }

    let mut warn = |names: &[String], text: &str| {
        if !names.is_empty() {
            out.warnings.push(format!("{text}: {}.", list(names)));
        }
    };
    warn(&moved, "Bocas corridas a la celda libre más cercana");
    warn(
        &outside,
        "Sumideros fuera del dominio 2D, no captan ni devuelven agua",
    );
    warn(
        &lids,
        "Cámaras fuera del dominio 2D: si rebalsan, esa agua se pierde (figura como desborde)",
    );
    warn(
        &buried,
        "Descargas por debajo del terreno de su celda: conviene ajustar la cota o el tamaño de celda",
    );
    if let Some(worst) = uneven.iter().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())) {
        out.warnings.push(format!(
            "{} tapas difieren más de {RIM_TOLERANCE} m del terreno de su celda; el intercambio usa la cota del terreno. La mayor: {} ({:+.2} m).",
            uneven.len(),
            worst.0,
            worst.1
        ));
    }
    Ok(out)
}

fn list(names: &[String]) -> String {
    const SHOWN: usize = 6;
    let head = names[..names.len().min(SHOWN)].join(", ");
    if names.len() > SHOWN {
        format!("{head} y {} más", names.len() - SHOWN)
    } else {
        head
    }
}
