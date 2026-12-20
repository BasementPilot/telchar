//! Light on a surface whose height is the opacity of a picture: the
//! lighting effects of SVG (Filter Effects Module Level 1, 15.8, 15.14 and
//! the light sources 15.16 to 15.18) and bevels (ADR 0059).

use crate::grid::{Frame, Grid};

/// Where the light comes from, in the space of the frame, whose second
/// coordinate is that of rows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Light {
    /// Far away: the angle on the plane from the first axis to the second,
    /// and the angle above the plane, in degrees.
    Distant { azimuth: f64, elevation: f64 },
    /// At a point.
    Point([f64; 3]),
    /// At a point, shining to another one; `exponent` makes the cone of
    /// light narrow, which ends at `cone` degrees from its middle.
    Spot { at: [f64; 3], to: [f64; 3], exponent: f64, cone: Option<f64> },
}

/// How the surface reflects the light.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Reflection {
    /// Equally in all directions (`feDiffuseLighting`): an opaque picture.
    Diffuse { constant: f64 },
    /// Towards the eye above it (`feSpecularLighting`): the opacity is the
    /// strongest colour.
    Specular { constant: f64, exponent: f64 },
}

/// A light and a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lighting {
    pub(crate) light: Light,
    pub(crate) reflection: Reflection,
    /// The height of an opaque point.
    pub(crate) surface_scale: f64,
    /// The colour of the light, from 0 to 1.
    pub(crate) color: [f32; 3],
    /// The distance between the points whose heights give the direction
    /// of the surface, in units of the frame.
    pub(crate) unit: f64,
}

fn normalized(v: [f64; 3]) -> [f64; 3] {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if length > 0.0 { v.map(|c| c / length) } else { [0.0, 0.0, 1.0] }
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Lighting {
    /// The direction of the surface at every pixel, upwards.
    pub(crate) fn normals(heights: &Grid, surface_scale: f64, unit_in_pixels: f64) -> Vec<[f64; 3]> {
        let (width, height) = (heights.width, heights.height);
        let at = |x: usize, y: usize| f64::from(heights.pixels[y * width + x][3]);
        // Heights one unit apart, as browsers take them.
        let step = unit_in_pixels.round().clamp(1.0, 64.0) as usize;
        let mut out = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                // The kernels of Sobel, with their forms at the edges (15.8):
                // all of them give twice the slope, weighted 1, 2, 1 across.
                let slope = |along_x: bool| {
                    let (own, length) = if along_x { (x, width) } else { (y, height) };
                    let (before, after) = (own.saturating_sub(step), (own + step).min(length - 1));
                    if after == before {
                        return 0.0;
                    }
                    let (other, other_length) = if along_x { (y, height) } else { (x, width) };
                    let (mut sum, mut weights) = (0.0, 0.0);
                    for (offset, weight) in [(-(step as isize), 1.0), (0, 2.0), (step as isize, 1.0)] {
                        let Some(across) = other.checked_add_signed(offset).filter(|v| *v < other_length) else {
                            continue;
                        };
                        let value = |along: usize| if along_x { at(along, across) } else { at(across, along) };
                        sum += weight * (value(after) - value(before)) / (after - before) as f64 * step as f64;
                        weights += weight;
                    }
                    2.0 * sum / weights
                };
                let scale = surface_scale * unit_in_pixels / step as f64;
                out.push(normalized([-scale * slope(true), -scale * slope(false), 1.0]));
            }
        }
        out
    }

    /// The lit surface. `heights` has the heights as its opacities.
    pub(crate) fn lit(&self, heights: &Grid, frame: &Frame) -> Grid {
        let normals = Self::normals(heights, self.surface_scale, self.unit * frame.scale);
        let mut out = Grid {
            width: heights.width,
            height: heights.height,
            pixels: Vec::with_capacity(normals.len()),
            softness: 0.0,
        };
        let place = |i: usize| {
            let (column, row) = ((i % heights.width) as f64 + 0.5, (i / heights.width) as f64 + 0.5);
            let z = self.surface_scale * f64::from(heights.pixels[i][3]);
            [frame.left + column / frame.scale, frame.top + row / frame.scale, z]
        };
        for (i, normal) in normals.iter().enumerate() {
            let (to_light, strength) = match self.light {
                Light::Distant { azimuth, elevation } => {
                    let (azimuth, elevation) = (azimuth.to_radians(), elevation.to_radians());
                    let flat = elevation.cos();
                    ([azimuth.cos() * flat, azimuth.sin() * flat, elevation.sin()], 1.0)
                }
                Light::Point(at) => {
                    let here = place(i);
                    (normalized([at[0] - here[0], at[1] - here[1], at[2] - here[2]]), 1.0)
                }
                Light::Spot { at, to, exponent, cone } => {
                    let here = place(i);
                    let l = normalized([at[0] - here[0], at[1] - here[1], at[2] - here[2]]);
                    let s = normalized([to[0] - at[0], to[1] - at[1], to[2] - at[2]]);
                    let cosine = -dot(l, s);
                    let inside = cone.is_none_or(|cone| cosine >= cone.to_radians().cos());
                    (l, if inside && cosine > 0.0 { cosine.powf(exponent) } else { 0.0 })
                }
            };
            let color = self.color.map(|c| f64::from(c) * strength);
            let pixel = match self.reflection {
                Reflection::Diffuse { constant } => {
                    let factor = constant * dot(*normal, to_light);
                    let [r, g, b] = color.map(|c| (factor * c).clamp(0.0, 1.0) as f32);
                    [r, g, b, 1.0]
                }
                Reflection::Specular { constant, exponent } => {
                    let half = normalized([to_light[0], to_light[1], to_light[2] + 1.0]);
                    let factor = constant * dot(*normal, half).max(0.0).powf(exponent);
                    let [r, g, b] = color.map(|c| (factor * c).clamp(0.0, 1.0) as f32);
                    [r, g, b, r.max(g).max(b)]
                }
            };
            out.pixels.push(pixel);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heights(values: &[f32], width: usize) -> Grid {
        Grid {
            width,
            height: values.len() / width,
            pixels: values.iter().map(|v| [0.0, 0.0, 0.0, *v]).collect(),
            softness: 0.0,
        }
    }

    #[test]
    fn slopes_at_edges_and_inside() {
        // A ramp along the first axis: the same slope everywhere.
        let ramp = heights(&[0.0, 0.25, 0.5, 0.75, 0.0, 0.25, 0.5, 0.75, 0.0, 0.25, 0.5, 0.75], 4);
        let normals = Lighting::normals(&ramp, 2.0, 1.0);
        let expected = normalized([-2.0 * 2.0 * 0.25, 0.0, 1.0]);
        for normal in &normals {
            for (a, b) in normal.iter().zip(expected) {
                assert!((a - b).abs() < 1e-9, "{normals:?}");
            }
        }
        // One pixel: flat.
        assert_eq!(Lighting::normals(&heights(&[1.0], 1), 5.0, 1.0), vec![[0.0, 0.0, 1.0]]);
    }

    #[test]
    fn diffuse_and_specular() {
        let flat = heights(&[0.5; 4], 2);
        let frame = Frame { left: 0.0, top: 0.0, scale: 1.0, width: 2, height: 2 };
        let light = Light::Distant { azimuth: 0.0, elevation: 30.0 };
        let diffuse = Lighting {
            light,
            reflection: Reflection::Diffuse { constant: 1.0 },
            surface_scale: 1.0,
            color: [1.0, 0.5, 0.0],
            unit: 1.0,
        };
        let pixel = diffuse.lit(&flat, &frame).pixels[0];
        assert!((pixel[0] - 0.5).abs() < 1e-6 && (pixel[1] - 0.25).abs() < 1e-6 && pixel[3] == 1.0, "{pixel:?}");
        let specular = Lighting { reflection: Reflection::Specular { constant: 1.0, exponent: 1.0 }, ..diffuse };
        let pixel = specular.lit(&flat, &frame).pixels[0];
        // Half way between the light and the eye, 60 degrees up.
        let expected = (60.0_f64).to_radians().sin() as f32;
        assert!((pixel[0] - expected).abs() < 1e-6 && pixel[3] == pixel[0], "{pixel:?}");
        // A spot that shines away from the surface.
        let spot = Lighting {
            light: Light::Spot { at: [1.0, 1.0, 10.0], to: [1.0, 1.0, 20.0], exponent: 1.0, cone: None },
            ..diffuse
        };
        assert_eq!(spot.lit(&flat, &frame).pixels[0], [0.0, 0.0, 0.0, 1.0]);
    }
}
