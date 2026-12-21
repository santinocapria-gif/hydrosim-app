//! `hs-network`: envoltorio seguro del motor EPA SWMM 5.2.4.
//!
//! SWMM guarda su estado en variables globales: **sólo puede haber una
//! simulación abierta por proceso**. `SwmmEngine::open` toma un candado global
//! y falla si ya hay otra abierta. Para escenarios en paralelo, usar procesos
//! worker separados (ver ARCHITECTURE §1).
//!
//! [`inp`] traduce la red del proyecto al `.inp` del motor y viceversa.
//!
//! Unidades: este wrapper exige `FLOW_UNITS CMS` (m³/s, m) en el `.inp`.

pub mod inp;

use hs_core::{HsError, HsResult};
use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use swmm_sys as sys;

static ENGINE_OPEN: AtomicBool = AtomicBool::new(false);

/// Errores de continuidad reportados por SWMM (porcentaje).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwmmMassBalance {
    pub runoff_pct: f32,
    pub flow_routing_pct: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    Gage,
    Subcatchment,
    Node,
    Link,
}

impl ObjectKind {
    fn code(self) -> i32 {
        match self {
            ObjectKind::Gage => sys::SWMM_GAGE,
            ObjectKind::Subcatchment => sys::SWMM_SUBCATCH,
            ObjectKind::Node => sys::SWMM_NODE,
            ObjectKind::Link => sys::SWMM_LINK,
        }
    }
}

#[derive(PartialEq)]
enum State {
    Open,
    Running,
    Ended,
}

/// Simulación SWMM abierta. Se cierra al hacer `drop`.
pub struct SwmmEngine {
    state: State,
}

/// Versión del motor enlazado (p. ej. 52004 = 5.2.4).
pub fn engine_version() -> i32 {
    // SAFETY: función pura sin estado.
    unsafe { sys::swmm_getVersion() }
}

fn cpath(p: &Path) -> HsResult<CString> {
    let s = p
        .to_str()
        .ok_or_else(|| HsError::InvalidInput(format!("ruta no UTF-8: {}", p.display())))?;
    CString::new(s).map_err(|_| HsError::InvalidInput("ruta con byte nulo".into()))
}

fn last_error() -> String {
    let mut buf = vec![0 as std::os::raw::c_char; 512];
    // SAFETY: buffer válido de longitud conocida.
    let code = unsafe { sys::swmm_getError(buf.as_mut_ptr(), buf.len() as i32) };
    // SAFETY: SWMM termina la cadena en nulo dentro del buffer.
    let msg = unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .trim()
        .to_string();
    format!("SWMM error {code}: {msg}")
}

fn check(code: i32) -> HsResult<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(HsError::Engine(last_error()))
    }
}

impl SwmmEngine {
    /// Abre un `.inp`. `rpt` y `out` son los archivos de reporte y binario.
    pub fn open(inp: &Path, rpt: &Path, out: &Path) -> HsResult<Self> {
        if ENGINE_OPEN.swap(true, Ordering::SeqCst) {
            return Err(HsError::Engine(
                "ya hay una simulación SWMM abierta en este proceso".into(),
            ));
        }
        let (i, r, o) = match (cpath(inp), cpath(rpt), cpath(out)) {
            (Ok(i), Ok(r), Ok(o)) => (i, r, o),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                ENGINE_OPEN.store(false, Ordering::SeqCst);
                return Err(e);
            }
        };
        sys::use_utf8_paths();
        // SAFETY: cadenas C válidas durante la llamada; acceso exclusivo garantizado por ENGINE_OPEN.
        let code = unsafe { sys::swmm_open(i.as_ptr(), r.as_ptr(), o.as_ptr()) };
        if code != 0 {
            let e = last_error();
            // SAFETY: cerrar tras un open fallido es seguro en SWMM.
            unsafe { sys::swmm_close() };
            ENGINE_OPEN.store(false, Ordering::SeqCst);
            return Err(HsError::Engine(e));
        }
        let engine = Self { state: State::Open };
        // SAFETY: proyecto abierto.
        let units = unsafe { sys::swmm_getValue(sys::SWMM_FLOWUNITS, 0) } as i32;
        if units != sys::SWMM_CMS {
            return Err(HsError::InvalidInput(format!(
                "el .inp debe usar FLOW_UNITS CMS (código {}), encontrado {units}",
                sys::SWMM_CMS
            )));
        }
        Ok(engine)
    }

    /// Inicia la simulación (`save_results` escribe el binario `.out`).
    pub fn start(&mut self, save_results: bool) -> HsResult<()> {
        if self.state != State::Open {
            return Err(HsError::Engine("start() en estado inválido".into()));
        }
        // SAFETY: proyecto abierto y no iniciado.
        check(unsafe { sys::swmm_start(save_results as i32) })?;
        self.state = State::Running;
        Ok(())
    }

    /// Avanza un paso de ruteo. Devuelve `Some(tiempo transcurrido [s])`
    /// o `None` cuando la simulación terminó.
    pub fn step(&mut self) -> HsResult<Option<f64>> {
        if self.state != State::Running {
            return Err(HsError::Engine("step() sin start()".into()));
        }
        let mut elapsed_days = 0.0f64;
        // SAFETY: simulación iniciada; puntero válido.
        check(unsafe { sys::swmm_step(&mut elapsed_days) })?;
        if elapsed_days <= 0.0 {
            return Ok(None);
        }
        Ok(Some(elapsed_days * 86_400.0))
    }

    /// Finaliza la simulación y devuelve los errores de continuidad.
    pub fn end(&mut self) -> HsResult<SwmmMassBalance> {
        if self.state != State::Running {
            return Err(HsError::Engine("end() sin start()".into()));
        }
        // SAFETY: simulación iniciada.
        check(unsafe { sys::swmm_end() })?;
        self.state = State::Ended;
        let (mut r, mut f, mut q) = (0f32, 0f32, 0f32);
        // SAFETY: punteros válidos; proyecto abierto y no iniciado.
        check(unsafe { sys::swmm_getMassBalErr(&mut r, &mut f, &mut q) })?;
        Ok(SwmmMassBalance {
            runoff_pct: r,
            flow_routing_pct: f,
        })
    }

    /// Escribe el reporte `.rpt` (después de `end`).
    pub fn report(&mut self) -> HsResult<()> {
        // SAFETY: proyecto abierto.
        check(unsafe { sys::swmm_report() })
    }

    pub fn count(&self, kind: ObjectKind) -> usize {
        // SAFETY: proyecto abierto.
        unsafe { sys::swmm_getCount(kind.code()) }.max(0) as usize
    }

    pub fn index_of(&self, kind: ObjectKind, name: &str) -> Option<usize> {
        let c = CString::new(name).ok()?;
        // SAFETY: cadena válida; proyecto abierto.
        let i = unsafe { sys::swmm_getIndex(kind.code(), c.as_ptr()) };
        (i >= 0).then_some(i as usize)
    }

    fn get(&self, prop: i32, index: usize) -> f64 {
        // SAFETY: proyecto abierto; SWMM valida el índice y devuelve 0 si es inválido.
        unsafe { sys::swmm_getValue(prop, index as i32) }
    }

    /// Cota de carga hidráulica del nodo [m].
    pub fn node_head(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_HEAD, i)
    }
    /// Profundidad en el nodo [m].
    pub fn node_depth(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_DEPTH, i)
    }
    /// Cota de fondo del nodo [m].
    pub fn node_invert(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_ELEV, i)
    }
    /// Volumen almacenado en el nodo [m³].
    pub fn node_volume(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_VOLUME, i)
    }
    /// Caudal total entrante al nodo (lateral + enlaces) [m³/s].
    pub fn node_total_inflow(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_INFLOW, i)
    }
    /// Caudal de desborde del nodo [m³/s].
    pub fn node_overflow(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_OVERFLOW, i)
    }
    /// Caudal en el enlace [m³/s].
    pub fn link_flow(&self, i: usize) -> f64 {
        self.get(sys::SWMM_LINK_FLOW, i)
    }

    /// Caudal lateral aplicado en el último paso: externo más el impuesto [m³/s].
    pub fn node_lateral_inflow(&self, i: usize) -> f64 {
        self.get(sys::SWMM_NODE_LATFLOW, i)
    }
    /// Tirante en el enlace [m].
    pub fn link_depth(&self, i: usize) -> f64 {
        self.get(sys::SWMM_LINK_DEPTH, i)
    }
    pub fn link_velocity(&self, i: usize) -> f64 {
        self.get(sys::SWMM_LINK_VELOCITY, i)
    }

    /// Agua dentro de la red, en nodos y enlaces [m³].
    pub fn storage(&self) -> f64 {
        if self.state != State::Running {
            return 0.0;
        }
        // SAFETY: simulación en curso; con 0 la función sólo lee.
        unsafe { sys::massbal_getStorage(0) * sys::M3_PER_FT3 }
    }

    /// Cambia el paso de ruteo desde el próximo `step` [s].
    pub fn set_routing_step(&mut self, dt: f64) -> HsResult<()> {
        if !(dt.is_finite() && dt > 0.0) {
            return Err(HsError::InvalidInput(format!("paso inválido: {dt}")));
        }
        // SAFETY: proyecto abierto.
        unsafe { sys::swmm_setValue(sys::SWMM_ROUTESTEP, 0, dt) };
        Ok(())
    }

    /// Fija la cota del agua en una descarga [m].
    pub fn set_outfall_stage(&mut self, i: usize, level: f64) -> HsResult<()> {
        if !level.is_finite() || i >= self.count(ObjectKind::Node) {
            return Err(HsError::InvalidInput(format!(
                "nivel de descarga inválido: nodo {i}, cota {level}"
            )));
        }
        // SAFETY: proyecto abierto; SWMM ignora los nodos que no son descarga.
        unsafe { sys::swmm_setValue(sys::SWMM_NODE_HEAD, i as i32, level) };
        Ok(())
    }

    /// Impone un caudal lateral externo en el nodo [m³/s] desde el próximo paso.
    /// Negativo = extracción (SWMM lo contabiliza como salida en su balance).
    pub fn set_node_lateral_inflow(&mut self, i: usize, q_m3s: f64) -> HsResult<()> {
        if !q_m3s.is_finite() {
            return Err(HsError::InvalidInput(format!("caudal no finito: {q_m3s}")));
        }
        if i >= self.count(ObjectKind::Node) {
            return Err(HsError::InvalidInput(format!("nodo inexistente: {i}")));
        }
        // SAFETY: proyecto abierto; índice validado.
        unsafe { sys::swmm_setValue(sys::SWMM_NODE_LATFLOW, i as i32, q_m3s) };
        Ok(())
    }
}

impl Drop for SwmmEngine {
    fn drop(&mut self) {
        // SAFETY: único dueño del motor; end/close son idempotentes respecto del estado.
        unsafe {
            if self.state == State::Running {
                sys::swmm_end();
            }
            sys::swmm_close();
        }
        ENGINE_OPEN.store(false, Ordering::SeqCst);
    }
}
