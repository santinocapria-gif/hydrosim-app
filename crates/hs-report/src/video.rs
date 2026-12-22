//! Video de una corrida: MP4 con el ffmpeg instalado en la computadora, o una
//! carpeta de imágenes PNG.
//!
//! ffmpeg corre como programa aparte; HYDROSIM no lo incluye.

use hs_core::{HsError, HsResult};
use hs_post::map::{self, Overlay, Scale};
use hs_post::num;
use hs_simulation::{Run, load_scene};
use resvg::tiny_skia::{Pixmap, PremultipliedColorU8, Transform};
use resvg::usvg;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, OnceLock};

/// Codificadores de H.264 en orden de preferencia; el último es MPEG-4.
const ENCODERS: [&str; 6] = [
    "libx264",
    "h264_nvenc",
    "h264_mf",
    "h264_qsv",
    "libopenh264",
    "mpeg4",
];

fn ffmpeg() -> Command {
    let program = std::env::var_os("HYDROSIM_FFMPEG").unwrap_or_else(|| "ffmpeg".into());
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Sin ventana de consola.
        c.creation_flags(0x0800_0000);
    }
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    c
}

/// Codificador que funciona en esta computadora; `None` si falta ffmpeg. Que
/// figure en la lista de ffmpeg no alcanza: los de placa de video sólo andan si
/// está la placa, así que se prueba con un cuadro.
pub fn encoder() -> Option<&'static str> {
    static FOUND: OnceLock<Option<&'static str>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        ffmpeg().arg("-version").output().ok()?;
        ENCODERS.into_iter().find(|e| {
            let run = || -> std::io::Result<bool> {
                let mut c = ffmpeg()
                    .args([
                        "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "256x256", "-i", "-",
                    ])
                    .args(["-c:v", e, "-pix_fmt", "yuv420p", "-f", "null", "-"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
                if let Some(mut i) = c.stdin.take() {
                    // Si no arranca, cierra la entrada antes de leerla.
                    let _ = i.write_all(&vec![255; 4 * 256 * 256]);
                }
                Ok(c.wait()?.success())
            };
            run().unwrap_or(false)
        })
    })
}

enum Target {
    Mp4 {
        child: Child,
        input: Option<BufWriter<ChildStdin>>,
        /// Lo que ffmpeg escribe en su salida de errores.
        errors: Option<std::thread::JoinHandle<String>>,
        /// Se escribe con otro nombre hasta terminar.
        partial: PathBuf,
    },
    Images,
}

/// Recibe cuadros RGBA del mismo tamaño.
pub struct Writer {
    target: Target,
    path: PathBuf,
    size: [u32; 2],
    count: usize,
    done: bool,
}

impl Writer {
    /// Con extensión `.mp4` usa ffmpeg; si no, `path` es una carpeta nueva para
    /// los PNG. `rate`: cuadros por segundo.
    pub fn create(path: &Path, size: [u32; 2], rate: f64) -> HsResult<Self> {
        let [w, h] = size;
        if w == 0 || h == 0 || w % 2 != 0 || h % 2 != 0 {
            return Err(HsError::InvalidInput(
                "el ancho y el alto del video tienen que ser pares".into(),
            ));
        }
        if !(0.1..=120.0).contains(&rate) {
            return Err(HsError::InvalidInput(
                "los cuadros por segundo tienen que estar entre 0,1 y 120".into(),
            ));
        }
        let mp4 = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
        let target = if mp4 {
            let codec = encoder().ok_or_else(|| {
                HsError::InvalidInput(
                    "para exportar MP4 hace falta ffmpeg instalado (por ejemplo, con \
                     \"winget install ffmpeg\"); sin él se pueden exportar imágenes PNG"
                        .into(),
                )
            })?;
            let partial = path.with_extension("parcial.mp4");
            let mut c = ffmpeg();
            c.args(["-y", "-f", "rawvideo", "-pix_fmt", "rgba"])
                .args(["-s", &format!("{w}x{h}"), "-framerate", &rate.to_string()])
                .args(["-i", "-", "-an", "-c:v", codec]);
            if codec == "libx264" {
                c.args(["-crf", "18", "-preset", "medium"]);
            } else {
                c.args(["-b:v", "12M"]);
            }
            // Con pocos cuadros por segundo algunos reproductores se traban.
            if rate < 24.0 {
                c.args(["-r", "24"]);
            }
            c.args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"])
                .arg(&partial)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            let mut child = c.spawn()?;
            let input = child.stdin.take().map(BufWriter::new);
            let errors = child.stderr.take().map(|mut e| {
                std::thread::spawn(move || {
                    let mut text = Vec::new();
                    let _ = e.read_to_end(&mut text);
                    String::from_utf8_lossy(&text).trim().to_string()
                })
            });
            Target::Mp4 {
                child,
                input,
                errors,
                partial,
            }
        } else {
            std::fs::create_dir_all(path)?;
            if std::fs::read_dir(path)?.next().is_some() {
                return Err(HsError::InvalidInput(
                    "la carpeta de las imágenes tiene que estar vacía".into(),
                ));
            }
            Target::Images
        };
        Ok(Self {
            target,
            path: path.into(),
            size,
            count: 0,
            done: false,
        })
    }

    pub fn frame(&mut self, rgba: &[u8]) -> HsResult<()> {
        let [w, h] = self.size;
        if rgba.len() != 4 * w as usize * h as usize {
            return Err(HsError::InvalidInput(
                "el cuadro no tiene el tamaño del video".into(),
            ));
        }
        let file = self.image(self.count);
        let failed = match &mut self.target {
            Target::Mp4 { input, .. } => input.as_mut().is_none_or(|i| i.write_all(rgba).is_err()),
            Target::Images => {
                map::save_png(&file, rgba, [w, h])?;
                false
            }
        };
        if failed {
            return Err(self.failure());
        }
        self.count += 1;
        Ok(())
    }

    /// Cierra el archivo. Sin esto no queda nada en `path`.
    pub fn finish(mut self) -> HsResult<()> {
        self.done = true;
        if self.count == 0 {
            self.discard();
            return Err(HsError::InvalidInput("el video no tiene cuadros".into()));
        }
        let ok = match &mut self.target {
            Target::Mp4 { child, input, .. } => {
                let flushed = input.take().is_none_or(|mut i| i.flush().is_ok());
                child.wait()?.success() && flushed
            }
            Target::Images => true,
        };
        if !ok {
            return Err(self.failure());
        }
        if let Target::Mp4 { partial, .. } = &self.target {
            std::fs::rename(partial, &self.path)?;
        }
        Ok(())
    }

    /// Error con lo que dijo ffmpeg; borra lo incompleto.
    fn failure(&mut self) -> HsError {
        let mut said = String::new();
        if let Target::Mp4 {
            child,
            input,
            errors,
            ..
        } = &mut self.target
        {
            *input = None;
            let _ = child.wait();
            if let Some(Ok(e)) = errors.take().map(|e| e.join()) {
                said = e;
            }
        }
        self.done = true;
        self.discard();
        HsError::Engine(format!("ffmpeg no pudo escribir el video: {said}"))
    }

    fn discard(&mut self) {
        if let Target::Mp4 {
            child,
            input,
            partial,
            ..
        } = &mut self.target
        {
            *input = None;
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(partial);
        } else {
            // Sólo lo que escribió: la carpeta puede ser de la persona.
            for k in 0..self.count {
                let _ = std::fs::remove_file(self.image(k));
            }
        }
    }

    fn image(&self, k: usize) -> PathBuf {
        self.path.join(format!("cuadro_{k:05}.png"))
    }
}

/// Cancelar es soltarlo.
impl Drop for Writer {
    fn drop(&mut self) {
        if !self.done {
            self.discard();
        }
    }
}

fn fonts() -> Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            for f in typst_assets::fonts() {
                db.load_font_data(f.to_vec());
            }
            Arc::new(db)
        })
        .clone()
}

fn parse(svg: &str) -> HsResult<usvg::Tree> {
    let o = usvg::Options {
        fontdb: fonts(),
        ..Default::default()
    };
    usvg::Tree::from_str(svg, &o).map_err(|e| HsError::Engine(format!("SVG: {e}")))
}

/// Dibuja un SVG con `width` píxeles de ancho. El alto queda par.
pub fn rasterize(svg: &str, width: u32) -> HsResult<([u32; 2], Vec<u8>)> {
    let tree = parse(svg)?;
    let k = width as f32 / tree.size().width();
    let h = ((tree.size().height() * k / 2.0).ceil() as u32).max(1) * 2;
    let mut p = Pixmap::new(width, h)
        .ok_or_else(|| HsError::InvalidInput("tamaño de imagen inválido".into()))?;
    p.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, Transform::from_scale(k, k), &mut p.as_mut());
    Ok(([width, h], p.take_demultiplied()))
}

/// Barra de color de cero a `top`.
#[derive(Debug, Clone)]
pub struct Legend {
    pub title: String,
    pub top: f64,
    /// Color sRGB de 0 a 1 en `t` de 0 a 1.
    pub color: fn(f32) -> [f32; 3],
}

/// Escribe `text` y la escala abajo a la izquierda de un cuadro RGBA opaco.
pub fn caption(
    rgba: &mut [u8],
    [w, h]: [u32; 2],
    text: &str,
    legend: Option<&Legend>,
) -> HsResult<()> {
    let size = (h as f32 / 36.0).clamp(12.0, 40.0);
    let mut inner = String::new();
    let mut write = |x: f32, y: f32, anchor: &str, t: &str| {
        inner += &format!(
            r##"<text x="{x}" y="{y}" text-anchor="{anchor}" font-size="{size}" fill="#ffffff" stroke="#1f2328" stroke-width="{}" paint-order="stroke">{}</text>"##,
            size / 5.0,
            hs_post::chart::escape(t)
        );
    };
    let bottom = h as f32 - size;
    let Some(l) = legend else {
        write(size, bottom, "start", text);
        return blend(rgba, [w, h], &inner);
    };
    let (bar, thick) = (14.0 * size, 0.7 * size);
    let digits = if l.top < 10.0 { 2 } else { 0 };
    write(size, bottom, "start", "0");
    let top = format!("≥ {}", num(l.top, digits));
    write(size + bar, bottom, "end", &top);
    write(size, bottom - 2.2 * size, "start", &l.title);
    write(size, bottom - 3.5 * size, "start", text);
    const STEPS: usize = 48;
    let step = bar / STEPS as f32;
    for k in 0..STEPS {
        let c = (l.color)(k as f32 / (STEPS - 1) as f32).map(|c| (c * 255.0).round() as u8);
        inner += &format!(
            r##"<rect x="{}" y="{}" width="{}" height="{thick}" fill="#{:02x}{:02x}{:02x}" shape-rendering="crispEdges"/>"##,
            size + k as f32 * step,
            bottom - 1.8 * size,
            step + 0.5,
            c[0],
            c[1],
            c[2]
        );
    }
    blend(rgba, [w, h], &inner)
}

/// Dibuja elementos SVG encima de un cuadro opaco.
fn blend(rgba: &mut [u8], [w, h]: [u32; 2], inner: &str) -> HsResult<()> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" font-family="Libertinus Serif">{inner}</svg>"#
    );
    let mut p = Pixmap::new(w, h)
        .ok_or_else(|| HsError::InvalidInput("tamaño de imagen inválido".into()))?;
    resvg::render(&parse(&svg)?, Transform::identity(), &mut p.as_mut());
    for (out, over) in rgba.chunks_exact_mut(4).zip(p.pixels()) {
        let over: &PremultipliedColorU8 = over;
        let left = 255 - over.alpha() as u32;
        for (o, c) in out.iter_mut().zip([over.red(), over.green(), over.blue()]) {
            *o = (c as u32 + (*o as u32 * left + 127) / 255).min(255) as u8;
        }
    }
    Ok(())
}

/// Hora de la simulación, `h:mm:ss`.
pub fn clock(s: f64) -> String {
    let s = s.round() as u64;
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// Video del mapa de tirantes, un cuadro por instante guardado: no se inventan
/// intermedios. `rate`: instantes por segundo. `progress` recibe hechos y total,
/// y corta si devuelve `false`.
pub fn depth_map(
    run: &Run,
    path: &Path,
    wet: f64,
    rate: f64,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> HsResult<bool> {
    crate::check_wet(wet)?;
    let scene = load_scene(&run.dir)?;
    let frames = run.frames();
    let scale = Scale::depth(wet);
    let mut out: Option<Writer> = None;
    for (k, t) in frames.times.iter().enumerate() {
        if !progress(k, frames.times.len()) {
            return Ok(false);
        }
        let s = frames.load(k)?;
        let class: Vec<Option<u8>> = s
            .cells
            .iter()
            .map(|c| (c[0] as f64 >= wet).then(|| scale.class(c[0] as f64)))
            .collect();
        let m = map::draw(&scene, &class, &scale, Overlay::default())?;
        let title = format!("{} — tirante a {} del inicio", run.summary.model, clock(*t));
        let (size, rgba) = rasterize(&m.sheet(&title), 1280)?;
        let w = match &mut out {
            Some(w) => w,
            None => out.insert(Writer::create(path, size, rate)?),
        };
        w.frame(&rgba)?;
    }
    match out {
        Some(w) => w.finish()?,
        None => {
            return Err(HsError::InvalidInput(format!(
                "la corrida no tiene instantes guardados ({} s)",
                num(run.summary.duration_s, 0)
            )));
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(v: u8) -> Vec<u8> {
        vec![v; 4 * 64 * 32]
    }

    #[test]
    fn images_are_numbered_and_never_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("cuadros");
        let mut w = Writer::create(&dir, [64, 32], 5.0).unwrap();
        w.frame(&solid(10)).unwrap();
        w.frame(&solid(20)).unwrap();
        assert!(w.frame(&[0; 3]).is_err());
        w.finish().unwrap();
        assert!(dir.join("cuadro_00001.png").exists());
        assert!(Writer::create(&dir, [64, 32], 5.0).is_err());
        // Cancelado: no quedan imágenes sueltas.
        let other = d.path().join("otros");
        let mut w = Writer::create(&other, [64, 32], 5.0).unwrap();
        w.frame(&solid(10)).unwrap();
        drop(w);
        assert_eq!(std::fs::read_dir(&other).unwrap().count(), 0);
        assert!(Writer::create(&d.path().join("x"), [63, 32], 5.0).is_err());
    }

    #[test]
    fn mp4_appears_only_when_finished() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("v.mp4");
        if encoder().is_none() {
            // Sin ffmpeg el error lo explica.
            let e = Writer::create(&file, [64, 32], 5.0).err().unwrap();
            assert!(e.to_string().contains("ffmpeg"));
            return;
        }
        let mut w = Writer::create(&file, [256, 256], 5.0).unwrap();
        let frame = vec![128; 4 * 256 * 256];
        w.frame(&frame).unwrap();
        // Cancelado: no queda nada.
        drop(w);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);

        let mut w = Writer::create(&file, [256, 256], 5.0).unwrap();
        for _ in 0..5 {
            w.frame(&frame).unwrap();
        }
        assert!(!file.exists());
        w.finish().unwrap();
        assert!(std::fs::metadata(&file).unwrap().len() > 500);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    #[test]
    fn captions_change_only_the_corner() {
        let mut a = vec![200; 4 * 320 * 200];
        let l = Legend {
            title: "Tirante [m]".into(),
            top: 1.5,
            color: |t| [t, 0.0, 0.0],
        };
        caption(&mut a, [320, 200], "0:05:00", Some(&l)).unwrap();
        let row = |y: usize| &a[4 * 320 * y..4 * 320 * (y + 1)];
        assert!(row(20).iter().all(|v| *v == 200));
        // Barra: del negro al rojo pleno.
        let y = 200 - 12 - 18;
        assert_eq!(row(y)[4 * 13..4 * 13 + 3], [0, 0, 0]);
        assert_eq!(row(y)[4 * 178..4 * 178 + 3], [255, 0, 0]);
        assert_eq!(clock(3725.2), "1:02:05");
    }
}
