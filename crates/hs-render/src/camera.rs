//! Cámara orbital (Z arriba, coordenadas locales en metros).

use glam::{Mat4, Vec3};

#[derive(Debug, Clone, Copy)]
pub struct OrbitCamera {
    pub target: Vec3,
    /// Ángulo horizontal (rad), 0 = mirando hacia el norte (+Y).
    pub yaw: f32,
    /// Ángulo sobre el horizonte (rad), limitado a (5°, 89°).
    pub pitch: f32,
    pub distance: f32,
    pub fov_y: f32,
}

impl OrbitCamera {
    pub fn framing(extent: f32) -> Self {
        Self {
            target: Vec3::ZERO,
            yaw: 0.6,
            pitch: 0.6,
            distance: extent.max(1.0) * 1.4,
            fov_y: 45f32.to_radians(),
        }
    }

    pub fn eye(&self) -> Vec3 {
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        self.target + Vec3::new(-sy * cp, -cy * cp, sp) * self.distance
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let [near, far] = self.range();
        self.matrix(aspect, near, far)
    }

    /// Igual, con la profundidad invertida (1 cerca, 0 lejos): con `f32`
    /// distingue centímetros de agua sobre el fondo a kilómetros.
    pub fn view_proj_reversed(&self, aspect: f32) -> Mat4 {
        let [near, far] = self.range();
        self.matrix(aspect, far, near)
    }

    fn range(&self) -> [f32; 2] {
        [
            (self.distance * 0.001).max(0.05),
            self.distance * 20.0 + 1000.0,
        ]
    }

    fn matrix(&self, aspect: f32, near: f32, far: f32) -> Mat4 {
        // WebGPU: NDC Z en [0,1], Y hacia arriba (convención DirectX en glam).
        glam::camera::rh::proj::directx::perspective(self.fov_y, aspect.max(1e-3), near, far)
            * glam::camera::rh::view::look_at_mat4(self.eye(), self.target, Vec3::Z)
    }

    /// Tamaño en el terreno de un píxel, por metro de distancia.
    pub fn pixel_size(&self, viewport_h: u32) -> f32 {
        2.0 * (self.fov_y * 0.5).tan() / viewport_h.max(1) as f32
    }

    pub fn orbit(&mut self, dyaw: f32, dpitch: f32) {
        self.yaw += dyaw;
        self.pitch = (self.pitch + dpitch).clamp(5f32.to_radians(), 89f32.to_radians());
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(1.0, 1.0e6);
    }

    /// Desplaza el objetivo en el plano horizontal, en píxeles de pantalla.
    pub fn pan(&mut self, dx_px: f32, dy_px: f32, viewport_h: f32) {
        let scale = 2.0 * self.distance * (self.fov_y * 0.5).tan() / viewport_h.max(1.0);
        let (sy, cy) = self.yaw.sin_cos();
        let right = Vec3::new(cy, -sy, 0.0);
        let fwd = Vec3::new(sy, cy, 0.0);
        self.target += (-right * dx_px + fwd * dy_px) * scale;
    }

    /// Rayo (origen, dirección) desde coordenadas normalizadas de pantalla (-1..1).
    pub fn ray(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> (Vec3, Vec3) {
        let inv = self.view_proj(aspect).inverse();
        let a = inv.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let b = inv.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        (a, (b - a).normalize())
    }
}
