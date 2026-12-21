//! Ubicación de bocas y descargas en la malla.

use hs_coupling::*;
use hs_mesh::Grid;
use hs_model::network::*;

fn network() -> Network {
    let mut n = Network::new("Red", String::new(), String::new());
    let node = |id, name: &str, position, invert, kind| Node {
        id,
        name: name.into(),
        position,
        invert,
        initial_depth: 0.0,
        inflow: None,
        kind,
    };
    let chamber = |rim, cover| NodeKind::Chamber {
        rim,
        area: 1.0,
        cover,
    };
    let surface = NodeKind::Outfall {
        tailwater: Tailwater::Surface,
        flap: false,
    };
    n.nodes = vec![
        node(1, "Ciega", [2.5, 2.5], 8.0, chamber(10.0, Cover::Sealed)),
        node(
            2,
            "Tapa",
            [4.5, 4.5],
            8.0,
            chamber(10.5, Cover::Lid { diameter: 0.6 }),
        ),
        node(
            3,
            "Lejos",
            [80.0, 4.5],
            8.0,
            chamber(10.0, Cover::Lid { diameter: 0.6 }),
        ),
        node(4, "Salida", [7.5, 7.5], 10.0, surface),
    ];
    let inlet = |id, name: &str, position| Inlet {
        id,
        name: name.into(),
        position,
        node: 1,
        kind: InletKind::Curb {
            length: 1.0,
            height: 0.15,
        },
        clogging: 0.0,
    };
    n.inlets = vec![
        inlet(5, "S1", [1.5, 1.5]),
        inlet(6, "S2", [5.5, 1.5]),
        inlet(7, "S3", [-40.0, 1.5]),
    ];
    n
}

#[test]
fn openings_go_to_free_cells_and_problems_are_reported() {
    let mut g = Grid::rectangular(10, 10, 1.0, 0.03, |_, _| 10.0);
    // S2 cae en un edificio.
    let blocked = g.cell_near([5.5, 1.5], 0.0).unwrap();
    g.active[blocked] = false;
    let l = layout(&network(), &g).unwrap();
    let names: Vec<_> = l.connections.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["S1", "S2", "Tapa"]);
    assert_eq!(g.center(l.connections[0].cell), [1.5, 1.5]);
    assert!(g.active[l.connections[1].cell] && l.connections[1].cell != blocked);
    assert_eq!(l.outfalls.len(), 1);
    assert_eq!(g.center(l.outfalls[0].cell), [7.5, 7.5]);
    let has = |a: &str, b: &str| l.warnings.iter().any(|w| w.contains(a) && w.contains(b));
    assert!(has("corridas", "S2"), "{:?}", l.warnings);
    assert!(has("Sumideros fuera", "S3"));
    assert!(has("Cámaras fuera", "Lejos"));
    assert!(has("terreno de su celda", "Tapa"));
    assert_eq!(l.warnings.len(), 4);
}

#[test]
fn a_surface_outfall_outside_the_domain_is_an_error() {
    let g = Grid::rectangular(5, 5, 1.0, 0.03, |_, _| 10.0);
    let mut n = network();
    n.nodes[3].position = [500.0, 0.0];
    let e = layout(&n, &g).unwrap_err().to_string();
    assert!(e.contains("Salida"), "{e}");
}
