//! The look and controls shared by the Kazeta bios and installer: a 640 by 360 screen in the Press
//! Start 2P pixel font, dark panels and menus over the animated background, a selection cursor tinted
//! with the background's color, and input from the keyboard or a gamepad.

use gilrs::{Axis, Button, Gilrs};
use macroquad::prelude::*;

pub mod background;

/// The pixel font, kept sharp when drawn
pub fn load_font() -> Font {
    let mut font = load_ttf_font_from_bytes(include_bytes!("../PressStart2P-Regular.ttf")).unwrap();
    font.set_filter(FilterMode::Nearest);
    font
}

/// The Kazeta logo
pub fn load_logo() -> Texture2D {
    Texture2D::from_file_with_format(include_bytes!("../logo.png"), Some(ImageFormat::Png))
}

pub const SCREEN_WIDTH: i32 = 640;
pub const SCREEN_HEIGHT: i32 = 360;

pub const PADDING: f32 = 16.0;
/// Press Start 2P is drawn on an 8 pixel grid, so it is only sharp at multiples of 8
pub const FONT_SIZE: u16 = 8;

// dims the background a little behind menus, towards indigo so warm colors do not turn muddy; the menus
// sit in their own dark panels, so the background can stay vivid
pub const UI_BG_COLOR: Color = Color {r: 0.04, g: 0.02, b: 0.10, a: 0.3 };

pub struct DrawContext {
    pub font: Font,
}

/// The width of logo.png, to center it
pub const LOGO_WIDTH: f32 = 172.0;
pub const LOGO_X: f32 = (SCREEN_WIDTH as f32 - LOGO_WIDTH) / 2.0;
pub const LOGO_MENU_Y: f32 = 30.0;
/// The title of a screen shown under the logo, well below the logo, which ends around y 80
pub const SCREEN_TITLE_Y: f32 = 128.0;
// the logo moves up first, then the menu text fades in; reversed when leaving the menu
pub const LOGO_MOVE_DURATION: f32 = 0.6;
pub const MENU_FADE_DURATION: f32 = 0.3;
pub const MENU_REVEAL_DURATION: f32 = LOGO_MOVE_DURATION + MENU_FADE_DURATION;

#[derive(Clone, Debug, PartialEq)]
pub enum ShakeTarget {
    None,
    LeftArrow,
    RightArrow,
    Dialog,
}

pub struct AnimationState {
    pub shake_time: f32,  // Current shake animation time
    pub shake_target: ShakeTarget, // Which element is currently shaking
    pub cursor_animation_time: f32, // Time counter for cursor animations
    pub cursor_transition_time: f32, // Time counter for cursor transition animation
    pub dialog_transition_time: f32, // Time counter for dialog transition animation
    pub dialog_transition_progress: f32, // Progress of dialog transition (0.0 to 1.0)
    pub dialog_transition_start_pos: Vec2, // Starting position for icon transition
    pub dialog_transition_end_pos: Vec2, // Ending position for icon transition
    pub accent: Color, // the background's current color, which tints the cursor
    pub progress_shown: f32, // the progress bar's value as drawn, easing towards the real progress
    pub progress_active: bool, // whether a progress bar was updated this frame
}

impl AnimationState {
    pub const SHAKE_DURATION: f32 = 0.2;    // Duration of shake animation in seconds
    pub const SHAKE_INTENSITY: f32 = 3.0;   // How far the arrow shakes
    pub const CURSOR_ANIMATION_SPEED: f32 = 10.0; // Speed of cursor color animation
    pub const CURSOR_TRANSITION_DURATION: f32 = 0.15; // Duration of cursor transition animation
    pub const DIALOG_TRANSITION_DURATION: f32 = 0.4; // Duration of dialog transition animation

    pub fn new() -> Self {
        AnimationState {
            shake_time: 0.0,
            shake_target: ShakeTarget::None,
            cursor_animation_time: 0.0,
            cursor_transition_time: 0.0,
            dialog_transition_time: 0.0,
            dialog_transition_progress: 0.0,
            dialog_transition_start_pos: Vec2::ZERO,
            dialog_transition_end_pos: Vec2::ZERO,
            accent: WHITE,
            progress_shown: 0.0,
            progress_active: false,
        }
    }

    /// Called once a frame before drawing: a progress bar that was not shown last frame starts from empty
    pub fn update_progress(&mut self) {
        if !self.progress_active {
            self.progress_shown = 0.0;
        }
        self.progress_active = false;
    }

    /// Eases the progress bar towards `target` (0 to 1), so it glides between the coarse updates of a
    /// copy or an install rather than jumping, and returns the value to draw
    pub fn smooth_progress(&mut self, target: f32, delta_time: f32) -> f32 {
        const RATE: f32 = 6.0; // closes most of the gap in about a third of a second
        let target = target.clamp(0.0, 1.0);
        self.progress_shown += (target - self.progress_shown) * (1.0 - (-delta_time * RATE).exp());
        if (target - self.progress_shown).abs() < 0.0005 {
            self.progress_shown = target;
        }
        self.progress_active = true;
        self.progress_shown
    }

    pub fn calculate_shake_offset(&self, target: ShakeTarget) -> f32 {
        if self.shake_target == target && self.shake_time > 0.0 {
            (self.shake_time / Self::SHAKE_DURATION * std::f32::consts::PI * 8.0).sin() * Self::SHAKE_INTENSITY
        } else {
            0.0
        }
    }

    pub fn update_shake(&mut self, delta_time: f32) {
        // Update shake animation
        if self.shake_time > 0.0 {
            self.shake_time = (self.shake_time - delta_time).max(0.0);
            if self.shake_time <= 0.0 {
                self.shake_target = ShakeTarget::None;
            }
        }
    }

    pub fn update_cursor_animation(&mut self, delta_time: f32) {
        // Update cursor animation
        self.cursor_animation_time = (self.cursor_animation_time + delta_time * Self::CURSOR_ANIMATION_SPEED) % (2.0 * std::f32::consts::PI);
        // Update cursor transition
        if self.cursor_transition_time > 0.0 {
            self.cursor_transition_time = (self.cursor_transition_time - delta_time).max(0.0);
        }
    }

    pub fn trigger_shake(&mut self, is_left: bool) {
        if is_left {
            self.shake_target = ShakeTarget::LeftArrow;
            self.shake_time = Self::SHAKE_DURATION;
        } else {
            self.shake_target = ShakeTarget::RightArrow;
            self.shake_time = Self::SHAKE_DURATION;
        }
    }

    pub fn trigger_dialog_shake(&mut self) {
        self.shake_target = ShakeTarget::Dialog;
        self.shake_time = Self::SHAKE_DURATION;
    }

    pub fn trigger_transition(&mut self) {
        self.cursor_transition_time = Self::CURSOR_TRANSITION_DURATION;
    }

    pub fn get_cursor_scale(&self) -> f32 {
        if self.cursor_transition_time > 0.0 {
            let t = self.cursor_transition_time / Self::CURSOR_TRANSITION_DURATION;
            // Start at 1.5x size and smoothly transition to 1.0x
            1.0 + 0.5 * t
        } else {
            1.0
        }
    }

    pub fn update_dialog_transition(&mut self, delta_time: f32) {
        if self.dialog_transition_time > 0.0 {
            self.dialog_transition_time = (self.dialog_transition_time - delta_time).max(0.0);
            self.dialog_transition_progress = 1.0 - (self.dialog_transition_time / Self::DIALOG_TRANSITION_DURATION);
        }
    }

    pub fn trigger_dialog_transition(&mut self, start_pos: Vec2, end_pos: Vec2) {
        self.dialog_transition_time = Self::DIALOG_TRANSITION_DURATION;
        self.dialog_transition_progress = 0.0;
        self.dialog_transition_start_pos = start_pos;
        self.dialog_transition_end_pos = end_pos;
    }

    pub fn get_dialog_transition_pos(&self) -> Vec2 {
        let t = self.dialog_transition_progress;
        // Use smooth easing function
        let t = t * t * (3.0 - 2.0 * t);
        self.dialog_transition_start_pos.lerp(self.dialog_transition_end_pos, t)
    }
}

pub struct InputState {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub select: bool,
    pub next: bool,
    pub prev: bool,
    pub cycle: bool,
    pub back: bool,
    pub start: bool,
    pub analog_was_neutral: bool,
}

impl InputState {
    pub const ANALOG_DEADZONE: f32 = 0.5;  // Increased deadzone for less sensitivity

    pub fn new() -> Self {
        InputState {
            up: false,
            down: false,
            left: false,
            right: false,
            select: false,
            next: false,
            prev: false,
            cycle: false,
            back: false,
            start: false,
            analog_was_neutral: true,
        }
    }

    /// Whether any button was pressed this frame
    pub fn any(&self) -> bool {
        self.up || self.down || self.left || self.right || self.select
            || self.next || self.prev || self.cycle || self.back || self.start
    }

    pub fn update_keyboard(&mut self) {
        self.up = is_key_pressed(KeyCode::Up);
        self.down = is_key_pressed(KeyCode::Down);
        self.left = is_key_pressed(KeyCode::Left);
        self.right = is_key_pressed(KeyCode::Right);
        self.select = is_key_pressed(KeyCode::Enter);
        self.next = is_key_pressed(KeyCode::RightBracket);
        self.prev = is_key_pressed(KeyCode::LeftBracket);
        self.back = is_key_pressed(KeyCode::Backspace);
        self.cycle = is_key_pressed(KeyCode::Tab);
        self.start = is_key_pressed(KeyCode::Space);
    }

    pub fn update_controller(&mut self, gilrs: &mut Gilrs) {
        // Handle button events
        while let Some(ev) = gilrs.next_event() {
            match ev.event {
                gilrs::EventType::ButtonPressed(Button::DPadUp, _) => self.up = true,
                gilrs::EventType::ButtonReleased(Button::DPadUp, _) => self.up = false,
                gilrs::EventType::ButtonPressed(Button::DPadDown, _) => self.down = true,
                gilrs::EventType::ButtonReleased(Button::DPadDown, _) => self.down = false,
                gilrs::EventType::ButtonPressed(Button::DPadLeft, _) => self.left = true,
                gilrs::EventType::ButtonReleased(Button::DPadLeft, _) => self.left = false,
                gilrs::EventType::ButtonPressed(Button::DPadRight, _) => self.right = true,
                gilrs::EventType::ButtonReleased(Button::DPadRight, _) => self.right = false,
                gilrs::EventType::ButtonPressed(Button::South, _) => self.select = true,
                gilrs::EventType::ButtonReleased(Button::South, _) => self.select = false,
                gilrs::EventType::ButtonPressed(Button::RightTrigger, _) => self.next = true,
                gilrs::EventType::ButtonReleased(Button::RightTrigger, _) => self.next = false,
                gilrs::EventType::ButtonPressed(Button::LeftTrigger, _) => self.prev = true,
                gilrs::EventType::ButtonReleased(Button::LeftTrigger, _) => self.prev = false,
                gilrs::EventType::ButtonPressed(Button::East, _) => self.back = true,
                gilrs::EventType::ButtonReleased(Button::East, _) => self.back = false,
                gilrs::EventType::ButtonPressed(Button::Start, _) => self.start = true,
                gilrs::EventType::ButtonReleased(Button::Start, _) => self.start = false,
                _ => {}
            }
        }

        // Handle analog stick input
        for (_, gamepad) in gilrs.gamepads() {
            let x = gamepad.value(Axis::LeftStickX);
            let y = gamepad.value(Axis::LeftStickY);

            // Apply deadzone to analog values
            let apply_deadzone = |value: f32| {
                if value.abs() < Self::ANALOG_DEADZONE {
                    0.0
                } else {
                    value
                }
            };

            let x = apply_deadzone(x);
            let y = apply_deadzone(y);

            // Check if stick is in neutral position
            let is_neutral = x.abs() < Self::ANALOG_DEADZONE && y.abs() < Self::ANALOG_DEADZONE;

            // Only trigger movement if stick was in neutral position last frame
            if self.analog_was_neutral {
                self.up = self.up || y > Self::ANALOG_DEADZONE;
                self.down = self.down || y < -Self::ANALOG_DEADZONE;
                self.left = self.left || x < -Self::ANALOG_DEADZONE;
                self.right = self.right || x > Self::ANALOG_DEADZONE;
            }

            // Update neutral state for next frame
            self.analog_was_neutral = is_neutral;
        }
    }
}

pub fn text_with_alpha(ctx : &DrawContext, text : &str, x : f32, y: f32, alpha: f32) {
    text_colored(ctx, text, x, y, Color { a: alpha, ..WHITE });
}

// Shared look of the panels and selection cursor
pub const PANEL_COLOR: Color = Color { r: 0.06, g: 0.06, b: 0.09, a: 0.78 };
pub const PANEL_BORDER_COLOR: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.14 };
pub const PANEL_SHADOW_COLOR: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.35 };
pub const TEXT_DIM_COLOR: Color = Color { r: 0.62, g: 0.62, b: 0.68, a: 1.0 };
pub const TEXT_DISABLED_COLOR: Color = Color { r: 0.38, g: 0.38, b: 0.42, a: 1.0 };
pub const MENU_ROW_HEIGHT: f32 = 28.0;
pub const MENU_PANEL_PADDING: f32 = 6.0;
pub const MENU_MIN_WIDTH: f32 = 180.0;

pub fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: color.a * alpha, ..color }
}

/// Text in any color, snapped to whole pixels so the pixel font stays crisp
pub fn text_colored(ctx: &DrawContext, text: &str, x: f32, y: f32, color: Color) {
    let text = text.to_uppercase();
    let (x, y) = (x.round(), y.round());
    draw_text_ex(&text, x + 1.0, y + 1.0, TextParams {
        font: Some(&ctx.font),
        font_size: FONT_SIZE,
        color: Color { r: 0.0, g: 0.0, b: 0.0, a: 0.9 * color.a },
        ..Default::default()
    });
    draw_text_ex(&text, x, y, TextParams {
        font: Some(&ctx.font),
        font_size: FONT_SIZE,
        color,
        ..Default::default()
    });
}

pub fn text_width(ctx: &DrawContext, text: &str) -> f32 {
    measure_text(&text.to_uppercase(), Some(&ctx.font), FONT_SIZE, 1.0).width
}

/// Baseline that vertically centers a line of text in a box starting at `top`
pub fn text_baseline(ctx: &DrawContext, top: f32, height: f32) -> f32 {
    let cap = measure_text("A", Some(&ctx.font), FONT_SIZE, 1.0).offset_y;
    (top + (height + cap) / 2.0).round()
}

pub fn text_centered(ctx: &DrawContext, text: &str, y: f32, color: Color) {
    text_colored(ctx, text, (SCREEN_WIDTH as f32 - text_width(ctx, text)) / 2.0, y, color);
}

/// A filled rectangle with its corners cut by a pixel step, so it looks rounded at low resolution
pub fn draw_rounded_rect(x: f32, y: f32, w: f32, h: f32, color: Color) {
    let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
    draw_rectangle(x + 2.0, y, w - 4.0, 1.0, color);
    draw_rectangle(x + 1.0, y + 1.0, w - 2.0, 1.0, color);
    draw_rectangle(x, y + 2.0, w, h - 4.0, color);
    draw_rectangle(x + 1.0, y + h - 2.0, w - 2.0, 1.0, color);
    draw_rectangle(x + 2.0, y + h - 1.0, w - 4.0, 1.0, color);
}

/// `draw_rounded_rect` with `hole` left out, itself a rectangle with stepped corners, drawn in pieces
/// that do not overlap so a translucent color stays even. The hole must sit at least two pixels inside.
pub fn draw_rounded_rect_around(x: f32, y: f32, w: f32, h: f32, hole: Rect, color: Color) {
    let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
    let (hx, hy, hw, hh) = (hole.x.round(), hole.y.round(), hole.w.round(), hole.h.round());
    // above and below the hole, with the outer stepped corners
    draw_rectangle(x + 2.0, y, w - 4.0, 1.0, color);
    draw_rectangle(x + 1.0, y + 1.0, w - 2.0, 1.0, color);
    draw_rectangle(x, y + 2.0, w, hy - y - 2.0, color);
    draw_rectangle(x, hy + hh, w, y + h - 2.0 - hy - hh, color);
    draw_rectangle(x + 1.0, y + h - 2.0, w - 2.0, 1.0, color);
    draw_rectangle(x + 2.0, y + h - 1.0, w - 4.0, 1.0, color);
    // either side of it
    draw_rectangle(x, hy, hx - x, hh, color);
    draw_rectangle(hx + hw, hy, x + w - hx - hw, hh, color);
    // the three pixels cut from each of the hole's corners
    for (cx, dx) in [(hx, 1.0), (hx + hw - 1.0, -1.0)] {
        for (cy, dy) in [(hy, 1.0), (hy + hh - 1.0, -1.0)] {
            draw_rectangle(cx, cy, 1.0, 1.0, color);
            draw_rectangle(cx + dx, cy, 1.0, 1.0, color);
            draw_rectangle(cx, cy + dy, 1.0, 1.0, color);
        }
    }
}

/// A one pixel outline matching `draw_rounded_rect`
pub fn draw_rounded_outline(x: f32, y: f32, w: f32, h: f32, color: Color) {
    let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
    draw_rectangle(x + 2.0, y, w - 4.0, 1.0, color);
    draw_rectangle(x + 2.0, y + h - 1.0, w - 4.0, 1.0, color);
    draw_rectangle(x, y + 2.0, 1.0, h - 4.0, color);
    draw_rectangle(x + w - 1.0, y + 2.0, 1.0, h - 4.0, color);
    for (cx, cy) in [(x + 1.0, y + 1.0), (x + w - 2.0, y + 1.0), (x + 1.0, y + h - 2.0), (x + w - 2.0, y + h - 2.0)] {
        draw_rectangle(cx, cy, 1.0, 1.0, color);
    }
}

/// A dark translucent panel with a faint border and a drop shadow
pub fn draw_panel(x: f32, y: f32, w: f32, h: f32, alpha: f32) {
    draw_panel_filled(x, y, w, h, PANEL_COLOR, alpha);
}

/// A panel like `draw_panel` with its own fill
pub fn draw_panel_filled(x: f32, y: f32, w: f32, h: f32, fill: Color, alpha: f32) {
    draw_rounded_rect(x + 2.0, y + 2.0, w, h, with_alpha(PANEL_SHADOW_COLOR, alpha));
    draw_rounded_rect(x, y, w, h, with_alpha(fill, alpha));
    draw_rounded_outline(x, y, w, h, with_alpha(PANEL_BORDER_COLOR, alpha));
}

/// The selection cursor: a bar tinted with the background's current color and a pulsing white border,
/// popping out a little when the selection moves
pub fn draw_cursor(x: f32, y: f32, w: f32, h: f32, animation_state: &AnimationState, alpha: f32) {
    draw_cursor_scaled(x, y, w, h, animation_state.get_cursor_scale(), None, animation_state, alpha);
}

/// The selection cursor at a given pop-out scale, 1.0 being at rest
/// The fill leaves out `hole`, a rectangle with stepped corners like `draw_rounded_rect`'s, when there is one.
pub fn draw_cursor_scaled(x: f32, y: f32, w: f32, h: f32, scale: f32, hole: Option<Rect>, animation_state: &AnimationState, alpha: f32) {
    let grow_x = ((w * scale - w) / 2.0).min(6.0);
    let grow_y = ((h * scale - h) / 2.0).min(4.0);
    let (x, y, w, h) = (x - grow_x, y - grow_y, w + grow_x * 2.0, h + grow_y * 2.0);
    let pulse = animation_state.cursor_animation_time.sin() * 0.5 + 0.5;
    let accent = animation_state.accent;
    let fill = Color { a: (0.5 + 0.12 * pulse) * alpha, ..accent };
    match hole {
        Some(hole) => draw_rounded_rect_around(x, y, w, h, hole, fill),
        None => draw_rounded_rect(x, y, w, h, fill),
    }
    let border = Color { a: (0.7 + 0.3 * pulse) * alpha, ..WHITE };
    draw_rounded_ring(x, y, w, h, border);
}

/// A two pixel border following the stepped corners of `draw_rounded_rect`, drawn in pieces that
/// do not overlap so a translucent color stays even
pub fn draw_rounded_ring(x: f32, y: f32, w: f32, h: f32, color: Color) {
    let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
    // top and bottom, each a row inset by the corner step and a full row below or above it
    draw_rectangle(x + 2.0, y, w - 4.0, 1.0, color);
    draw_rectangle(x + 1.0, y + 1.0, w - 2.0, 1.0, color);
    draw_rectangle(x + 1.0, y + h - 2.0, w - 2.0, 1.0, color);
    draw_rectangle(x + 2.0, y + h - 1.0, w - 4.0, 1.0, color);
    // the sides between them
    draw_rectangle(x, y + 2.0, 2.0, h - 4.0, color);
    draw_rectangle(x + w - 2.0, y + 2.0, 2.0, h - 4.0, color);
}

/// A screen title underlined in the accent color, the line as wide as the title but never shorter than 48
/// pixels, so it reads as a divider between the title and what follows
pub fn draw_title(ctx: &DrawContext, title: &str, y: f32, animation_state: &AnimationState, alpha: f32) {
    text_centered(ctx, title, y, with_alpha(WHITE, alpha));
    let w = text_width(ctx, title).max(48.0).round();
    draw_rectangle(((SCREEN_WIDTH as f32 - w) / 2.0).round(), y + 6.0, w, 2.0, Color { a: alpha, ..animation_state.accent });
}

pub struct MenuItem<'a> {
    pub label: &'a str,
    pub disabled: bool,
    /// marked with a dot, like the setting currently in use
    pub active: bool,
}

impl<'a> MenuItem<'a> {
    pub fn new(label: &'a str) -> Self {
        MenuItem { label, disabled: false, active: false }
    }
}

/// The dot marking the item in use, like the display mode, at `x` in a row at `row_y` `row_height` tall
pub fn draw_active_mark(x: f32, row_y: f32, row_height: f32, alpha: f32) {
    pub const SIZE: f32 = 6.0;
    let (x, y) = (x.round(), (row_y + (row_height - SIZE) / 2.0).round());
    draw_rectangle(x + 1.0, y + 1.0, SIZE, SIZE, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.9 * alpha });
    draw_rectangle(x, y, SIZE, SIZE, Color { a: alpha, ..WHITE });
}

/// A vertical menu in a panel centered on the screen, starting at `top`. At most `visible` items are
/// shown, scrolled so the selection stays visible. `shake` moves the selected item sideways.
pub fn draw_menu(
    ctx: &DrawContext,
    items: &[MenuItem],
    selected: usize,
    top: f32,
    visible: usize,
    animation_state: &AnimationState,
    shake: f32,
    alpha: f32,
    framed: bool,
) {
    pub const MARK_SPACE: f32 = 14.0;
    if items.is_empty() || alpha <= 0.0 {
        return;
    }
    let max_label = SCREEN_WIDTH as f32 - 6.0 * PADDING;
    let labels: Vec<String> = items.iter().map(|item| fit_text(ctx, item.label, max_label)).collect();
    let has_marks = items.iter().any(|item| item.active);
    let widest = labels.iter().map(|label| text_width(ctx, label)).fold(0.0, f32::max);
    let width = (widest + 48.0 + if has_marks { MARK_SPACE * 2.0 } else { 0.0 }).max(MENU_MIN_WIDTH).round();
    let x = ((SCREEN_WIDTH as f32 - width) / 2.0).round();
    let shown = visible.min(items.len());
    let first = selected.saturating_sub(shown - 1).min(items.len() - shown);
    let height = shown as f32 * MENU_ROW_HEIGHT + MENU_PANEL_PADDING * 2.0;

    if framed {
        draw_panel(x, top, width, height, alpha);
    }

    for (row, i) in (first..first + shown).enumerate() {
        let item = &items[i];
        let row_y = top + MENU_PANEL_PADDING + row as f32 * MENU_ROW_HEIGHT;
        let offset = if i == selected { shake } else { 0.0 };
        if i == selected {
            draw_cursor(x + MENU_PANEL_PADDING + offset, row_y, width - MENU_PANEL_PADDING * 2.0, MENU_ROW_HEIGHT, animation_state, alpha);
        }
        let color = if item.disabled { TEXT_DISABLED_COLOR } else { WHITE };
        let label_x = (SCREEN_WIDTH as f32 - text_width(ctx, &labels[i])) / 2.0 + offset;
        let baseline = text_baseline(ctx, row_y, MENU_ROW_HEIGHT);
        text_colored(ctx, &labels[i], label_x, baseline, with_alpha(color, alpha));
        if item.active {
            draw_active_mark(x + MENU_PANEL_PADDING + 10.0 + offset, row_y, MENU_ROW_HEIGHT, alpha);
        }
    }

    // arrows above and below the panel when it scrolls
    draw_scroll_arrows(top, top + height, first > 0, first + shown < items.len(), animation_state, alpha);
}

pub const DIALOG_DIM_COLOR: Color = Color { r: 0.02, g: 0.01, b: 0.05, a: 0.75 };
// the card is nearly opaque so the grid and background do not show through it
pub const DIALOG_COLOR: Color = Color { r: 0.07, g: 0.07, b: 0.10, a: 0.97 };

/// How far the pointer arrows have bobbed, in whole pixels from 0 to 2, in time with the cursor's pulse
pub fn arrow_bob(animation_state: &AnimationState) -> f32 {
    ((animation_state.cursor_animation_time.sin() * 0.5 + 0.5) * 2.0).round()
}

/// A pixel triangle 15 pixels wide and 8 long, filled with the accent color and outlined in white, with
/// a drop shadow. `base` is the middle of its base row, `dir` the way it points (one of the four axis
/// directions) and `offset` how far it is moved that way. `fade` blends it towards `behind`, the color
/// it is drawn on, keeping it opaque so its shadow does not show through it.
pub fn draw_pointer_arrow(base: Vec2, dir: Vec2, offset: f32, fade: f32, behind: Color, animation_state: &AnimationState, alpha: f32) {
    pub const ROWS: i32 = 8;
    let base = (base + dir * offset).round();
    let blend = |c: Color| Color {
        r: behind.r + (c.r - behind.r) * fade,
        g: behind.g + (c.g - behind.g) * fade,
        b: behind.b + (c.b - behind.b) * fade,
        a: alpha,
    };
    let outline = blend(WHITE);
    let fill = blend(animation_state.accent);
    let shadow = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 * alpha * fade };
    // a run of pixels `along` rows from the base towards the tip, from `from` across it for `len` pixels
    let run = |along: f32, from: f32, len: f32, shift: f32, color: Color| {
        if dir.x == 0.0 {
            draw_rectangle(base.x + from + shift, base.y + dir.y * along + shift, len, 1.0, color);
        } else {
            draw_rectangle(base.x + dir.x * along + shift, base.y + from + shift, 1.0, len, color);
        }
    };
    // the shadow first, so the next rows of the arrow cover its inner part
    for i in 0..ROWS {
        let half = (ROWS - 1 - i) as f32;
        run(i as f32, -half, half * 2.0 + 1.0, 1.0, shadow);
    }
    // the base row, then each row towards the tip one pixel narrower on both sides
    for i in 0..ROWS {
        let half = (ROWS - 1 - i) as f32;
        if i == 0 || i == ROWS - 1 {
            run(i as f32, -half, half * 2.0 + 1.0, 0.0, outline);
        } else {
            run(i as f32, -half, 1.0, 0.0, outline);
            run(i as f32, -half + 1.0, half * 2.0 - 1.0, 0.0, fill);
            run(i as f32, half, 1.0, 0.0, outline);
        }
    }
}

/// Arrows above and below a list when there is more to scroll to, bobbing in the direction they point.
/// Their bases sit 3 pixels from `top` and `bottom`, the edges of what scrolls.
pub fn draw_scroll_arrows(top: f32, bottom: f32, more_above: bool, more_below: bool, animation_state: &AnimationState, alpha: f32) {
    let center_x = (SCREEN_WIDTH as f32 / 2.0).floor();
    let bob = arrow_bob(animation_state);
    if more_above {
        draw_pointer_arrow(Vec2::new(center_x, top - 3.0), Vec2::new(0.0, -1.0), bob, 1.0, BLACK, animation_state, alpha);
    }
    if more_below {
        draw_pointer_arrow(Vec2::new(center_x, bottom + 1.0), Vec2::new(0.0, 1.0), bob, 1.0, BLACK, animation_state, alpha);
    }
}

/// Break `text` into lines that fit in `max_width`
pub fn wrap_text(ctx: &DrawContext, text: &str, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() { word.to_string() } else { format!("{} {}", line, word) };
        if !line.is_empty() && text_width(ctx, &candidate) > max_width {
            lines.push(std::mem::replace(&mut line, word.to_string()));
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines.into_iter().map(|line| fit_text(ctx, &line, max_width)).collect()
}

/// Draw a progress bar `width` wide, starting at `x`, `y`
/// A progress bar: a dark track holding a fill in the accent color, lit along its top, with a glint that
/// sweeps along the fill over and over so the bar looks busy even while the progress holds still
pub fn draw_progress_bar_at(x: f32, y: f32, width: f32, progress: f32, animation_state: &AnimationState, alpha: f32) {
    pub const HEIGHT: f32 = 12.0;
    pub const GLINT_WIDTH: f32 = 14.0;
    pub const GLINT_SPEED: f32 = 140.0; // pixels a second
    pub const GLINT_PAUSE: f32 = 0.5; // seconds between sweeps
    let (x, y) = (x.round(), y.round());
    draw_rounded_rect(x, y, width, HEIGHT, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.5 * alpha });
    draw_rounded_outline(x, y, width, HEIGHT, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.35 * alpha });
    let fill = ((width - 6.0) * progress.clamp(0.0, 1.0)).round();
    if fill < 1.0 {
        return;
    }
    let (fx, fy, fh) = (x + 3.0, y + 3.0, HEIGHT - 6.0);
    draw_rectangle(fx, fy, fill, fh, Color { a: alpha, ..animation_state.accent });
    draw_rectangle(fx, fy, fill, 1.0, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.6 * alpha });

    // the glint crosses the whole track, so it keeps one speed however full the bar is, and shows
    // only over the fill: a column brightest in its middle and fading towards its edges
    let period = (width + GLINT_WIDTH) / GLINT_SPEED + GLINT_PAUSE;
    let glint_x = (get_time() as f32 % period) * GLINT_SPEED - GLINT_WIDTH;
    for i in 0..GLINT_WIDTH as i32 {
        let column = (glint_x + i as f32).floor();
        if column < 0.0 || column >= fill {
            continue;
        }
        let strength = 1.0 - ((i as f32 + 0.5) / GLINT_WIDTH * 2.0 - 1.0).abs();
        draw_rectangle(fx + column, fy, 1.0, fh, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.55 * strength * alpha });
    }
}

/// Shorten `text` with an ellipsis so it fits in `max_width`
pub fn fit_text(ctx: &DrawContext, text: &str, max_width: f32) -> String {
    let text = text.to_uppercase();
    if measure_text(&text, Some(&ctx.font), FONT_SIZE, 1.0).width <= max_width {
        return text;
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let shortened = format!("{}...", chars.iter().collect::<String>().trim_end());
        if measure_text(&shortened, Some(&ctx.font), FONT_SIZE, 1.0).width <= max_width {
            return shortened;
        }
    }
    String::new()
}

/// The logo with a drop shadow, snapped to whole pixels
pub fn draw_logo(logo: &Texture2D, x: f32, y: f32, alpha: f32) {
    pub const SHADOW_OFFSET: Vec2 = Vec2::new(2.0, 3.0);
    let (x, y) = (x.round(), y.round());
    draw_texture(logo, x + SHADOW_OFFSET.x, y + SHADOW_OFFSET.y, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 * alpha });
    draw_texture(logo, x, y, Color { a: alpha, ..WHITE });
}

/// Eased logo movement (0 centered, 1 at the menu position) and menu text alpha
/// for a menu revealed for `reveal` seconds
pub fn menu_reveal_progress(reveal: f32) -> (f32, f32) {
    let logo_progress = (reveal / LOGO_MOVE_DURATION).min(1.0);
    let logo_t = logo_progress * logo_progress * (3.0 - 2.0 * logo_progress);
    let text_alpha = ((reveal - LOGO_MOVE_DURATION) / MENU_FADE_DURATION).clamp(0.0, 1.0);
    (logo_t, text_alpha)
}
