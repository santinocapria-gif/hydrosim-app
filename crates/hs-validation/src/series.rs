//! Series en el tiempo y su comparación.

/// Valores en el tiempo; `None` = seco.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Series {
    pub t: Vec<f64>,
    pub v: Vec<Option<f64>>,
}

impl Series {
    pub fn push(&mut self, t: f64, v: Option<f64>) {
        self.t.push(t);
        self.v.push(v);
    }

    /// Interpolación lineal; sin dato fuera del rango o si un extremo es seco.
    pub fn at(&self, t: f64) -> Option<f64> {
        let k = self.t.partition_point(|x| *x < t);
        if k == self.t.len() {
            return None;
        }
        if self.t[k] == t {
            return self.v[k];
        }
        if k == 0 {
            return None;
        }
        let (a, b) = (self.v[k - 1]?, self.v[k]?);
        let r = (t - self.t[k - 1]) / (self.t[k] - self.t[k - 1]);
        Some(a + r * (b - a))
    }

    pub fn max(&self) -> Option<f64> {
        self.v.iter().flatten().copied().reduce(f64::max)
    }

    pub fn last(&self) -> Option<f64> {
        self.v.last().copied().flatten()
    }

    /// Primer instante en que el valor llega a `level`, interpolado.
    pub fn first_above(&self, level: f64) -> Option<f64> {
        let k = self.v.iter().position(|v| v.is_some_and(|v| v >= level))?;
        let Some(a) = k.checked_sub(1).and_then(|j| self.v[j]) else {
            return Some(self.t[k]);
        };
        let r = (level - a) / (self.v[k]? - a);
        Some(self.t[k - 1] + r * (self.t[k] - self.t[k - 1]))
    }
}

pub fn median(mut v: Vec<f64>) -> Option<f64> {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some(0.5 * (v[n / 2 - 1] + v[n / 2])),
    }
}

/// Raíz del error cuadrático medio de `a` contra la mediana de `others`, en los
/// instantes de `times` en que `a` y al menos dos de los otros tienen agua.
pub fn rmse_to_median(a: &Series, others: &[&Series], times: &[f64]) -> Option<f64> {
    let (mut sum, mut n) = (0.0, 0);
    for t in times {
        let Some(x) = a.at(*t) else { continue };
        let v: Vec<f64> = others.iter().filter_map(|s| s.at(*t)).collect();
        if v.len() < 2 {
            continue;
        }
        sum += (x - median(v)?).powi(2);
        n += 1;
    }
    (n > 0).then(|| (sum / n as f64).sqrt())
}

/// Error medio cuadrático entre dos series en los instantes de `b`.
pub fn rmse(a: &Series, b: &Series) -> Option<f64> {
    let e: Vec<f64> =
        b.t.iter()
            .zip(&b.v)
            .filter_map(|(t, v)| Some((a.at(*t)? - (*v)?).powi(2)))
            .collect();
    (!e.is_empty()).then(|| (e.iter().sum::<f64>() / e.len() as f64).sqrt())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(p: &[(f64, Option<f64>)]) -> Series {
        Series {
            t: p.iter().map(|p| p.0).collect(),
            v: p.iter().map(|p| p.1).collect(),
        }
    }

    #[test]
    fn interpolates_only_between_wet_values() {
        let a = s(&[(0.0, None), (10.0, Some(1.0)), (20.0, Some(3.0))]);
        assert_eq!(a.at(5.0), None);
        assert_eq!(a.at(10.0), Some(1.0));
        assert_eq!(a.at(15.0), Some(2.0));
        assert_eq!(a.at(21.0), None);
        assert_eq!(a.first_above(2.0), Some(15.0));
        assert_eq!(a.first_above(0.5), Some(10.0));
        assert_eq!(a.first_above(4.0), None);
    }

    #[test]
    fn an_outlier_is_farther_from_the_others_than_they_are() {
        let line = |c: f64| s(&[(0.0, Some(c)), (1.0, Some(c))]);
        let (a, b, c, out) = (line(1.0), line(1.1), line(1.2), line(3.0));
        let t = [0.0, 0.5, 1.0];
        assert!((rmse_to_median(&out, &[&a, &b, &c], &t).unwrap() - 1.9).abs() < 1e-12);
        assert!((rmse_to_median(&a, &[&b, &c, &out], &t).unwrap() - 0.2).abs() < 1e-12);
        assert_eq!(rmse_to_median(&a, &[&b], &t), None);
    }
}
