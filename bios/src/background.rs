//! The animated menu background, drawn by a shader: a vivid rainbow, like the logo's outline,
//! drifting slowly across the screen, under a faint checkerboard that a ripple passes over.
//! Colors are dithered to a few levels per channel, for a retro look without banding.

use macroquad::prelude::*;

const VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
varying lowp vec2 uv;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1.0);
    uv = texcoord;
}
"#;

const FRAGMENT: &str = r#"#version 100
precision mediump float;
varying lowp vec2 uv;
// where each moving part is in its cycle, each wrapped on its own so nothing ever jumps:
// the rainbow in turns, the two bands of light and the ripple in radians
uniform vec4 phase;
uniform vec2 resolution;

// keep in step with palette() in background.rs
vec3 palette(float t) {
    return PALETTE_BASE + PALETTE_SWING * cos(6.28318 * (t + vec3(0.0, 0.33, 0.67)));
}

// 4x4 ordered dither threshold in [0, 1); the coordinates are reduced first, as squaring
// whole screen coordinates overflows half precision floats
float bayer2(vec2 a) {
    a = mod(floor(a), 2.0);
    return fract(a.x / 2.0 + a.y * a.y * 0.75);
}
float bayer4(vec2 a) {
    return bayer2(0.5 * a) * 0.25 + bayer2(a);
}

void main() {
    vec2 p = floor(uv * resolution);

    // the rainbow runs along the diagonal and drifts over time
    float hue = phase.x + (p.x + p.y * 1.5) / resolution.x * HUE_SPAN;
    vec3 col = palette(hue);

    // broad, slow bands of light
    float wave = sin(p.x * 0.011 + p.y * 0.006 + phase.y) + sin(p.y * 0.017 - p.x * 0.004 - phase.z);
    col += 0.035 * wave;

    // a ripple spreading from off screen
    vec2 origin = resolution * vec2(0.15, 1.1);
    // scaled before measuring, the squared distance in pixels overflows half precision floats
    float ripple = 0.5 + 0.5 * sin(length((p - origin) * 0.045) - phase.w);

    // a checkerboard of faintly darker squares, fixed in place, deepened as the ripple passes
    vec2 square = floor(p / CHECKER_SIZE);
    float dark = mod(square.x + square.y, 2.0);
    col *= 1.0 - dark * mix(CHECKER_DARKEN_MIN, CHECKER_DARKEN_MAX, ripple * ripple);

    // darker towards the corners
    vec2 q = uv - 0.5;
    col *= 1.0 - 0.45 * dot(q, q);

    float levels = 32.0;
    col = floor(col * levels + bayer4(p)) / levels;
    gl_FragColor = vec4(col, 1.0);
}
"#;

/// How far through the rainbow the background moves per second
const HUE_SPEED: f32 = 0.012;
/// How fast the two broad bands of light and the ripple move, in radians per second
const BAND_SPEEDS: (f64, f64) = (0.30, 0.23);
const RIPPLE_SPEED: f64 = 1.4;
/// How much of the rainbow fits across the screen
const HUE_SPAN: f32 = 0.2;
/// Each color channel swings by `PALETTE_SWING` around `PALETTE_BASE`: the wider the swing, the more
/// saturated the colors
const PALETTE_BASE: f32 = 0.6;
const PALETTE_SWING: f32 = 0.38;
/// The checkerboard: the size of its squares in pixels, and how much darker its dark squares make the
/// colors between the crests of the ripple and at them
const CHECKER_SIZE: f32 = 8.0;
const CHECKER_DARKEN_MIN: f32 = 0.02;
const CHECKER_DARKEN_MAX: f32 = 0.08;

pub struct Background {
    material: Material,
}

impl Background {
    pub fn new() -> Self {
        let fragment = FRAGMENT
            .replace("HUE_SPAN", &format!("{:.4}", HUE_SPAN))
            .replace("PALETTE_BASE", &format!("{:.4}", PALETTE_BASE))
            .replace("PALETTE_SWING", &format!("{:.4}", PALETTE_SWING))
            .replace("CHECKER_SIZE", &format!("{:.1}", CHECKER_SIZE))
            .replace("CHECKER_DARKEN_MIN", &format!("{:.3}", CHECKER_DARKEN_MIN))
            .replace("CHECKER_DARKEN_MAX", &format!("{:.3}", CHECKER_DARKEN_MAX));
        let material = load_material(
            ShaderSource::Glsl { vertex: VERTEX, fragment: &fragment },
            MaterialParams {
                uniforms: vec![
                    UniformDesc::new("phase", UniformType::Float4),
                    UniformDesc::new("resolution", UniformType::Float2),
                ],
                ..Default::default()
            },
        ).expect("background shader");
        Background { material }
    }

    /// `time` in seconds, kept in double precision: each moving part's position in its cycle is worked
    /// out from it and wrapped separately, so the shader's floats stay small and precise however long
    /// the bios runs, and every part carries on smoothly across its wrap
    pub fn draw(&self, time: f64, width: f32, height: f32) {
        let tau = std::f64::consts::TAU;
        let phase = (
            (time * HUE_SPEED as f64).rem_euclid(1.0) as f32,
            (time * BAND_SPEEDS.0).rem_euclid(tau) as f32,
            (time * BAND_SPEEDS.1).rem_euclid(tau) as f32,
            (time * RIPPLE_SPEED).rem_euclid(tau) as f32,
        );
        self.material.set_uniform("phase", phase);
        self.material.set_uniform("resolution", (width, height));
        gl_use_material(&self.material);
        draw_rectangle(0.0, 0.0, width, height, WHITE);
        gl_use_default_material();
    }

    /// The color of the middle of the screen at `time`, for tinting the UI to match
    pub fn accent(time: f64) -> Color {
        // hue at the screen's center: half of the diagonal term in the shader
        let hue = (time * HUE_SPEED as f64).rem_euclid(1.0) as f32 + (0.5 + 0.5 * 1.5 * 360.0 / 640.0) * HUE_SPAN;
        palette(hue)
    }
}

fn palette(t: f32) -> Color {
    let channel = |offset: f32| PALETTE_BASE + PALETTE_SWING * (std::f32::consts::TAU * (t + offset)).cos();
    Color::new(channel(0.0), channel(0.33), channel(0.67), 1.0)
}
