//! Reglas de la red de drenaje.

use hs_model::network::*;

fn network() -> Network {
    let mut n = Network::new("R", String::new(), String::new());
    let ids: Vec<u32> = (0..4).map(|_| n.new_id()).collect();
    let node = |k: usize, name: &str, kind| Node {
        id: ids[k],
        name: name.into(),
        position: [k as f64, 0.0],
        invert: 9.0 - k as f64,
        initial_depth: 0.0,
        inflow: None,
        kind,
    };
    n.nodes = vec![
        node(
            0,
            "C1",
            NodeKind::Chamber {
                rim: 11.0,
                area: 1.0,
                cover: Cover::Sealed,
            },
        ),
        node(
            1,
            "D1",
            NodeKind::Outfall {
                tailwater: Tailwater::Free,
                flap: false,
            },
        ),
    ];
    n.links = vec![Link {
        id: ids[2],
        name: "T1".into(),
        from: ids[0],
        to: ids[1],
        kind: LinkKind::Conduit(Conduit::default()),
    }];
    n.inlets = vec![Inlet {
        id: ids[3],
        name: "S1".into(),
        position: [0.0, 1.0],
        node: ids[0],
        kind: InletKind::Curb {
            length: 1.0,
            height: 0.1,
        },
        clogging: 0.0,
    }];
    n
}

#[test]
fn a_half_drawn_network_can_be_saved_but_not_run() {
    let mut n = network();
    n.validate_to_run().unwrap();
    n.links.clear();
    n.validate().unwrap();
    let e = n.validate_to_run().unwrap_err().to_string();
    assert!(e.contains("'D1' debe tener exactamente un enlace"), "{e}");
}

#[test]
fn errors_name_the_element() {
    let error = |f: &dyn Fn(&mut Network)| {
        let mut n = network();
        f(&mut n);
        n.validate_to_run().unwrap_err().to_string()
    };
    let e = error(&|n| n.nodes[0].name = "con espacio".into());
    assert!(e.contains("espacios"), "{e}");
    let e = error(&|n| {
        n.nodes[0].kind = NodeKind::Chamber {
            rim: 0.0,
            area: 1.0,
            cover: Cover::Sealed,
        }
    });
    assert!(e.contains("'C1'") && e.contains("tapa"), "{e}");
    let e = error(&|n| n.inlets[0].node = n.nodes[1].id);
    assert!(e.contains("'S1'"), "{e}");
    let e = error(&|n| {
        n.links[0].kind = LinkKind::Conduit(Conduit {
            section: Section::Egg { height: 1.0 },
            blockage: 0.3,
            ..Default::default()
        })
    });
    assert!(e.contains("'T1'") && e.contains("obstrucción"), "{e}");
}

#[test]
fn removing_a_node_removes_what_hangs_from_it() {
    let mut n = network();
    let id = n.nodes[0].id;
    n.remove(id);
    assert!(n.links.is_empty() && n.inlets.is_empty() && n.nodes.len() == 1);
    n.validate().unwrap();
    // Los nombres libres miran toda la red, sin distinguir mayúsculas.
    assert_eq!(n.free_name("d"), "d2");
}

#[test]
fn slope_uses_offsets() {
    let mut n = network();
    n.links[0].kind = LinkKind::Conduit(Conduit {
        length: 20.0,
        offsets: [0.5, 0.1],
        ..Default::default()
    });
    // Fondos 9 y 8: (9,5 − 8,1) / 20.
    assert!((n.slope(&n.links[0]).unwrap() - 0.07).abs() < 1e-12);
}
