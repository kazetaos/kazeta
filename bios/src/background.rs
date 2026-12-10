//! The animated menu background, drawn by a shader: a vivid rainbow, like the logo's outline,
//! drifting slowly across the screen, with a grid of pixel dots that a ripple of light passes over.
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
uniform float time;
uniform vec2 resolution;
// how far the dot grid has drifted, within one cell
uniform vec2 dot_offset;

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
    float t = time;

    // the rainbow runs along the diagonal and drifts over time
    float hue = t * HUE_SPEED + (p.x + p.y * 1.5) / resolution.x * HUE_SPAN;
    vec3 col = palette(hue);

    // broad, slow bands of light
    float wave = sin(p.x * 0.011 + p.y * 0.006 + t * 0.30) + sin(p.y * 0.017 - p.x * 0.004 - t * 0.23);
    col += 0.035 * wave;

    // a grid of pixel dots drifting diagonally, lit by a ripple spreading from off screen
    // the dots move by fractions of a pixel, each pixel lit by how much of a dot covers it,
    // so they glide instead of stepping; the pixel is reduced to the cell before the offset
    // is applied, keeping the fraction precise with half precision floats
    vec2 cell = mod(mod(p, DOT_SPACING) - dot_offset, DOT_SPACING);
    vec2 cover = clamp(min(cell + 1.0, DOT_SIZE) - max(cell, 0.0), 0.0, 1.0)
        + clamp(min(cell + 1.0 - DOT_SPACING, DOT_SIZE) - max(cell - DOT_SPACING, 0.0), 0.0, 1.0);
    float dots = cover.x * cover.y;
    vec2 origin = resolution * vec2(0.15, 1.1);
    // scaled before measuring, the squared distance in pixels overflows half precision floats
    float ripple = 0.5 + 0.5 * sin(length((p - origin) * 0.045) - t * 1.4);
    // dots temporarily disabled
    // col = mix(col, vec3(1.0), dots * (0.1 + 0.7 * ripple * ripple));

    // a dense grid of faint dark lines, fixed in place, deepened by the same ripple as the dots
    vec2 grid_cell = mod(p, GRID_SPACING);
    float lines = max(step(grid_cell.x, 0.5), step(grid_cell.y, 0.5));
    col *= 1.0 - lines * mix(GRID_DARKEN_MIN, GRID_DARKEN_MAX, ripple * ripple);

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
/// How much of the rainbow fits across the screen
const HUE_SPAN: f32 = 0.2;
/// Each color channel swings by `PALETTE_SWING` around `PALETTE_BASE`: the wider the swing, the more
/// saturated the colors
const PALETTE_BASE: f32 = 0.6;
const PALETTE_SWING: f32 = 0.38;
/// Distance between the dots of the grid and the size of each dot, in pixels
const DOT_SPACING: f32 = 16.0;
const DOT_SIZE: f32 = 2.0;
/// The grid of lines: the distance between them in pixels, and how much darker they make the colors
/// between the crests of the ripple and at them
const GRID_SPACING: f32 = 8.0;
const GRID_DARKEN_MIN: f32 = 0.02;
const GRID_DARKEN_MAX: f32 = 0.08;
/// How fast the dot grid drifts, in pixels per second
const DOT_VELOCITY: (f32, f32) = (-8.0, -4.0);

pub struct Background {
    material: Material,
}

impl Background {
    pub fn new() -> Self {
        let fragment = FRAGMENT
            .replace("HUE_SPEED", &format!("{:.4}", HUE_SPEED))
            .replace("HUE_SPAN", &format!("{:.4}", HUE_SPAN))
            .replace("PALETTE_BASE", &format!("{:.4}", PALETTE_BASE))
            .replace("PALETTE_SWING", &format!("{:.4}", PALETTE_SWING))
            .replace("DOT_SPACING", &format!("{:.1}", DOT_SPACING))
            .replace("DOT_SIZE", &format!("{:.1}", DOT_SIZE))
            .replace("GRID_SPACING", &format!("{:.1}", GRID_SPACING))
            .replace("GRID_DARKEN_MIN", &format!("{:.3}", GRID_DARKEN_MIN))
            .replace("GRID_DARKEN_MAX", &format!("{:.3}", GRID_DARKEN_MAX));
        let material = load_material(
            ShaderSource::Glsl { vertex: VERTEX, fragment: &fragment },
            MaterialParams {
                uniforms: vec![
                    UniformDesc::new("time", UniformType::Float1),
                    UniformDesc::new("resolution", UniformType::Float2),
                    UniformDesc::new("dot_offset", UniformType::Float2),
                ],
                ..Default::default()
            },
        ).expect("background shader");
        Background { material }
    }

    pub fn draw(&self, time: f32, width: f32, height: f32) {
        // worked out from the unwrapped time so the dots never jump
        let dot_offset = (
            (time * DOT_VELOCITY.0).rem_euclid(DOT_SPACING),
            (time * DOT_VELOCITY.1).rem_euclid(DOT_SPACING),
        );
        self.material.set_uniform("dot_offset", dot_offset);

        // wrap the time so the shader's float precision holds up over long sessions;
        // after a full turn of the rainbow the colors repeat, the waves jump once
        let time = time % (1.0 / HUE_SPEED);
        self.material.set_uniform("time", time);
        self.material.set_uniform("resolution", (width, height));
        gl_use_material(&self.material);
        draw_rectangle(0.0, 0.0, width, height, WHITE);
        gl_use_default_material();
    }

    /// The color of the middle of the screen at `time`, for tinting the UI to match
    pub fn accent(time: f32) -> Color {
        let time = time % (1.0 / HUE_SPEED);
        // hue at the screen's center: half of the diagonal term in the shader
        let hue = time * HUE_SPEED + (0.5 + 0.5 * 1.5 * 360.0 / 640.0) * HUE_SPAN;
        palette(hue)
    }
}

fn palette(t: f32) -> Color {
    let channel = |offset: f32| PALETTE_BASE + PALETTE_SWING * (std::f32::consts::TAU * (t + offset)).cos();
    Color::new(channel(0.0), channel(0.33), channel(0.67), 1.0)
}
