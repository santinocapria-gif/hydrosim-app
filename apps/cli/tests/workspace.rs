//! Reglas del repositorio que el compilador no controla: licencias de las
//! dependencias (`docs/LICENSE_AUDIT.md`) y capas (`docs/ARCHITECTURE.md`).

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::sync::OnceLock;

/// Licencias que se aceptan enlazadas al binario.
const ALLOWED: [&str; 19] = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "0BSD",
    "ISC",
    "Zlib",
    "BSL-1.0",
    "MPL-2.0",
    "Unicode-3.0",
    "Unlicense",
    "CC0-1.0",
    "MIT-0",
    "NCSA",
    "bzip2-1.0.6",
    // Fuentes incluidas en la interfaz.
    "OFL-1.1",
    "Ubuntu-font-1.0",
    "LicenseRef-UFL-1.0",
    // El propio proyecto.
    "LicenseRef-Proprietary-Personal",
];

/// Paquetes sin licencia declarada, revisados a mano.
const REVIEWED: [&str; 1] = ["gdal-src"];

fn metadata() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| {
        let out = Command::new(env!("CARGO"))
            .args(["metadata", "--format-version", "1", "--locked"])
            .args(["--filter-platform", "x86_64-pc-windows-msvc"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("cargo metadata");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("JSON de cargo")
    })
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], |a| a)
}

/// Evalúa una expresión SPDX: `AND` exige las dos; `OR` y `/`, alguna.
fn accepted(expression: &str) -> bool {
    let spaced = expression
        .replace('(', " ( ")
        .replace(')', " ) ")
        .replace('/', " OR ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let mut at = 0;
    let ok = any(&tokens, &mut at);
    ok && at == tokens.len()
}

fn any(t: &[&str], at: &mut usize) -> bool {
    let mut ok = all(t, at);
    while t.get(*at) == Some(&"OR") {
        *at += 1;
        ok |= all(t, at);
    }
    ok
}

fn all(t: &[&str], at: &mut usize) -> bool {
    let mut ok = one(t, at);
    while t.get(*at) == Some(&"AND") {
        *at += 1;
        ok &= one(t, at);
    }
    ok
}

fn one(t: &[&str], at: &mut usize) -> bool {
    let Some(token) = t.get(*at) else {
        return false;
    };
    *at += 1;
    if *token == "(" {
        let ok = any(t, at);
        *at += 1;
        return ok;
    }
    // Una excepción (`WITH`) sólo da más permisos.
    if t.get(*at) == Some(&"WITH") {
        *at += 2;
    }
    ALLOWED.contains(token)
}

#[test]
fn reads_license_expressions() {
    for ok in [
        "MIT",
        "MIT OR GPL-3.0",
        "MIT/Apache-2.0",
        "(MIT OR Apache-2.0) AND OFL-1.1",
        "Apache-2.0 WITH LLVM-exception OR MIT",
    ] {
        assert!(accepted(ok), "{ok}");
    }
    for bad in [
        "",
        "GPL-3.0",
        "MIT AND GPL-3.0",
        "(GPL-2.0 OR LGPL-3.0) AND MIT",
    ] {
        assert!(!accepted(bad), "{bad}");
    }
}

/// Dependencias que terminan en el binario de Windows, de cada paquete.
fn links() -> BTreeMap<&'static str, Vec<&'static str>> {
    let m = metadata();
    list(&m["resolve"], "nodes")
        .iter()
        .map(|n| {
            let normal = |d: &&Value| list(d, "dep_kinds").iter().any(|k| k["kind"].is_null());
            let deps = list(n, "deps").iter().filter(normal);
            (text(n, "id"), deps.map(|d| text(d, "pkg")).collect())
        })
        .collect()
}

fn reachable(from: &str, links: &BTreeMap<&str, Vec<&'static str>>) -> BTreeSet<&'static str> {
    let mut seen = BTreeSet::new();
    let mut pending: Vec<&str> = links.get(from).into_iter().flatten().copied().collect();
    while let Some(id) = pending.pop() {
        let Some((key, deps)) = links.get_key_value(id) else {
            continue;
        };
        if seen.insert(id_of(key)) {
            pending.extend(deps);
        }
    }
    seen
}

/// La misma cadena, con la duración de los metadatos.
fn id_of(id: &str) -> &'static str {
    list(metadata(), "packages")
        .iter()
        .map(|p| text(p, "id"))
        .find(|p| *p == id)
        .expect("paquete conocido")
}

fn names() -> BTreeMap<&'static str, &'static str> {
    let packages = list(metadata(), "packages");
    packages
        .iter()
        .map(|p| (text(p, "id"), text(p, "name")))
        .collect()
}

#[test]
fn linked_dependencies_have_allowed_licenses() {
    let links = links();
    let mut linked = BTreeSet::new();
    for member in list(metadata(), "workspace_members") {
        linked.extend(reachable(member.as_str().expect("id"), &links));
    }
    let mut seen = 0;
    for p in list(metadata(), "packages") {
        if !linked.contains(text(p, "id")) || REVIEWED.contains(&text(p, "name")) {
            continue;
        }
        seen += 1;
        let license = text(p, "license");
        assert!(
            accepted(license),
            "{} {}: licencia '{license}' sin aprobar",
            text(p, "name"),
            text(p, "version")
        );
    }
    assert!(seen > 200, "{seen}");
}

/// El cálculo no conoce a la visualización, ni al revés.
#[test]
fn layers_do_not_mix() {
    let (links, names) = (links(), names());
    let id = |name: &str| {
        let found = names.iter().find(|(_, n)| **n == name);
        *found.unwrap_or_else(|| panic!("no existe {name}")).0
    };
    let screen = ["hs-render", "eframe", "egui", "hs-report"];
    let physics = [
        "hs-surface",
        "hs-gpu",
        "hs-coupling",
        "hs-network",
        "swmm-sys",
        "hs-simulation",
    ];
    let rules: [(&[&str], &[&str]); 4] = [
        (&["hs-render"], &physics),
        (&["hs-post", "hs-report"], &screen[..3]),
        (
            &[
                "hs-hydrology",
                "hs-mesh",
                "hs-surface",
                "hs-gpu",
                "hs-coupling",
                "hs-network",
                "hs-simulation",
                "hydrosim-worker",
            ],
            &screen,
        ),
        // Datos puros.
        (
            &["hs-core", "hs-model"],
            &["hs-gis", "hs-project", "rusqlite", "gdal"],
        ),
    ];
    for (from, never) in rules {
        for a in from {
            let all: BTreeSet<&str> = reachable(id(a), &links).iter().map(|i| names[i]).collect();
            for b in never {
                assert!(!all.contains(b), "{a} no puede depender de {b}");
            }
        }
    }
}
