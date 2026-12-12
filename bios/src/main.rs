use macroquad::{audio, prelude::*};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time;
use std::collections::HashMap;
use gilrs::{Gilrs, Button, Axis};
use std::panic;
use futures;
use std::sync::atomic::{AtomicU16, Ordering, AtomicBool};
use std::fs;
use std::process;

mod background;
mod icons;
mod launcher;
mod mount;
mod power;
mod profile;
mod save;
mod session;
mod signals;
mod update;
mod volume;

const SCREEN_WIDTH: i32 = 640;
const SCREEN_HEIGHT: i32 = 360;
const TILE_SIZE: f32 = 32.0;
const PADDING: f32 = 16.0;
/// Press Start 2P is drawn on an 8 pixel grid, so it is only sharp at multiples of 8
const FONT_SIZE: u16 = 8;
const GRID_OFFSET: f32 = 52.0;
const GRID_WIDTH: usize = 13;
const GRID_HEIGHT: usize = 5;
// dims the background a little behind menus, towards indigo so warm colors do not turn muddy; the menus
// sit in their own dark panels, so the background can stay vivid
const UI_BG_COLOR: Color = Color {r: 0.04, g: 0.02, b: 0.10, a: 0.3 };
// how far the cursor reaches around a grid slot or storage button
const TILE_CURSOR_MARGIN: f32 = 5.0;

struct SoundEffects {
    cursor_move: audio::Sound,
    select: audio::Sound,
    reject: audio::Sound,
    back: audio::Sound,
}

impl SoundEffects {
    async fn new() -> Self {
        SoundEffects {
            cursor_move: audio::load_sound_from_bytes(include_bytes!("../move.wav")).await.unwrap(),
            select: audio::load_sound_from_bytes(include_bytes!("../select.wav")).await.unwrap(),
            reject: audio::load_sound_from_bytes(include_bytes!("../reject.wav")).await.unwrap(),
            back: audio::load_sound_from_bytes(include_bytes!("../back.wav")).await.unwrap(),
        }
    }

    fn play_cursor_move(&self) {
        audio::play_sound(&self.cursor_move, audio::PlaySoundParams {
            looped: false,
            volume: 0.25,
        });
    }

    fn play_select(&self) {
        audio::play_sound(&self.select, audio::PlaySoundParams {
            looped: false,
            volume: 0.75,
        });
    }

    fn play_reject(&self) {
        audio::play_sound(&self.reject, audio::PlaySoundParams {
            looped: false,
            volume: 0.75,
        });
    }

    fn play_back(&self) {
        audio::play_sound(&self.back, audio::PlaySoundParams {
            looped: false,
            volume: 0.5,
        });
    }
}

fn window_conf() -> Conf {
    Conf {
        window_title: "".to_owned(),
        window_resizable: false,
        window_width: SCREEN_WIDTH,
        window_height: SCREEN_HEIGHT,
        high_dpi: false,
        fullscreen: false,

        ..Default::default()
    }
}

#[derive(Clone, Debug)]
struct Memory {
    id: String,
    name: Option<String>,
    drive_name: String, // Store which drive this save is on
}

#[derive(Clone, Debug)]
struct StorageMedia {
    id: String,
    free: u32,
}

struct DialogOption {
    text: String,
    value: String,
    disabled: bool,
}

struct Dialog {
    id: String,
    desc: Option<String>,
    options: Vec<DialogOption>,
    selection: usize,
}

struct CopyOperationState {
    progress: u16,
    running: bool,
    should_clear_dialogs: bool,
    error_message: Option<String>,
}

struct DrawContext {
    font: Font,
}

#[derive(Clone, Debug, PartialEq)]
enum Screen {
    Launcher,
    MenuTransition,
    MainMenu,
    SaveData,
    Display,
    CartSelect,
    Update,
    FadingOut,
    Profiles,
    ProfileEdit,
    IconPicker,
}

/// A game that can be started with the inserted carts
#[derive(Clone)]
struct InsertedCart {
    /// identifies the game: the cart that runs, the base cart or DLC with its own Exec
    path: std::path::PathBuf,
    /// the base cart, then its DLC bottom to top
    carts: Vec<std::path::PathBuf>,
    name: String,
    // decoded off the main thread, the texture is created when it is first drawn
    icon: Option<Arc<Image>>,
}

/// The width of logo.png, to center it
const LOGO_WIDTH: f32 = 172.0;
const LOGO_X: f32 = (SCREEN_WIDTH as f32 - LOGO_WIDTH) / 2.0;
const LOGO_MENU_Y: f32 = 30.0;
/// The title of a screen shown under the logo, well below the logo, which ends around y 80
const SCREEN_TITLE_Y: f32 = 128.0;
// the logo moves up first, then the menu text fades in; reversed when leaving the menu
const LOGO_MOVE_DURATION: f32 = 0.6;
const MENU_FADE_DURATION: f32 = 0.3;
const MENU_REVEAL_DURATION: f32 = LOGO_MOVE_DURATION + MENU_FADE_DURATION;
const RESOLUTION_OPTIONS: [(&str, &str); 3] = [("NATIVE", "native"), ("1080P", "1080p"), ("720P", "720p")];

fn resolution_file_path() -> std::path::PathBuf {
    save::get_kazeta_data_dir().join("state/.resolution")
}

fn load_resolution_setting() -> usize {
    let value = fs::read_to_string(resolution_file_path()).unwrap_or_default();
    RESOLUTION_OPTIONS.iter()
        .position(|(_, v)| *v == value.trim())
        .unwrap_or(0)
}

fn save_resolution_setting(index: usize) {
    let path = resolution_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, format!("{}\n", RESOLUTION_OPTIONS[index].1));
}

// UI Focus for Save Data Screen
#[derive(Clone, Debug, PartialEq)]
enum UIFocus {
    Grid,
    StorageLeft,
    StorageRight,
}

#[derive(Clone, Debug, PartialEq)]
enum ShakeTarget {
    None,
    LeftArrow,
    RightArrow,
    Dialog,
}

struct AnimationState {
    shake_time: f32,  // Current shake animation time
    shake_target: ShakeTarget, // Which element is currently shaking
    cursor_animation_time: f32, // Time counter for cursor animations
    cursor_transition_time: f32, // Time counter for cursor transition animation
    dialog_transition_time: f32, // Time counter for dialog transition animation
    dialog_transition_progress: f32, // Progress of dialog transition (0.0 to 1.0)
    dialog_transition_start_pos: Vec2, // Starting position for icon transition
    dialog_transition_end_pos: Vec2, // Ending position for icon transition
    accent: Color, // the background's current color, which tints the cursor
    progress_shown: f32, // the progress bar's value as drawn, easing towards the real progress
    progress_active: bool, // whether a progress bar was updated this frame
}

impl AnimationState {
    const SHAKE_DURATION: f32 = 0.2;    // Duration of shake animation in seconds
    const SHAKE_INTENSITY: f32 = 3.0;   // How far the arrow shakes
    const CURSOR_ANIMATION_SPEED: f32 = 10.0; // Speed of cursor color animation
    const CURSOR_TRANSITION_DURATION: f32 = 0.15; // Duration of cursor transition animation
    const DIALOG_TRANSITION_DURATION: f32 = 0.4; // Duration of dialog transition animation

    fn new() -> Self {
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
    fn update_progress(&mut self) {
        if !self.progress_active {
            self.progress_shown = 0.0;
        }
        self.progress_active = false;
    }

    /// Eases the progress bar towards `target` (0 to 1), so it glides between the coarse updates of a
    /// copy or an install rather than jumping, and returns the value to draw
    fn smooth_progress(&mut self, target: f32, delta_time: f32) -> f32 {
        const RATE: f32 = 6.0; // closes most of the gap in about a third of a second
        let target = target.clamp(0.0, 1.0);
        self.progress_shown += (target - self.progress_shown) * (1.0 - (-delta_time * RATE).exp());
        if (target - self.progress_shown).abs() < 0.0005 {
            self.progress_shown = target;
        }
        self.progress_active = true;
        self.progress_shown
    }

    fn calculate_shake_offset(&self, target: ShakeTarget) -> f32 {
        if self.shake_target == target && self.shake_time > 0.0 {
            (self.shake_time / Self::SHAKE_DURATION * std::f32::consts::PI * 8.0).sin() * Self::SHAKE_INTENSITY
        } else {
            0.0
        }
    }

    fn update_shake(&mut self, delta_time: f32) {
        // Update shake animation
        if self.shake_time > 0.0 {
            self.shake_time = (self.shake_time - delta_time).max(0.0);
            if self.shake_time <= 0.0 {
                self.shake_target = ShakeTarget::None;
            }
        }
    }

    fn update_cursor_animation(&mut self, delta_time: f32) {
        // Update cursor animation
        self.cursor_animation_time = (self.cursor_animation_time + delta_time * Self::CURSOR_ANIMATION_SPEED) % (2.0 * std::f32::consts::PI);
        // Update cursor transition
        if self.cursor_transition_time > 0.0 {
            self.cursor_transition_time = (self.cursor_transition_time - delta_time).max(0.0);
        }
    }

    fn trigger_shake(&mut self, is_left: bool) {
        if is_left {
            self.shake_target = ShakeTarget::LeftArrow;
            self.shake_time = Self::SHAKE_DURATION;
        } else {
            self.shake_target = ShakeTarget::RightArrow;
            self.shake_time = Self::SHAKE_DURATION;
        }
    }

    fn trigger_dialog_shake(&mut self) {
        self.shake_target = ShakeTarget::Dialog;
        self.shake_time = Self::SHAKE_DURATION;
    }

    fn trigger_transition(&mut self) {
        self.cursor_transition_time = Self::CURSOR_TRANSITION_DURATION;
    }

    fn get_cursor_scale(&self) -> f32 {
        if self.cursor_transition_time > 0.0 {
            let t = self.cursor_transition_time / Self::CURSOR_TRANSITION_DURATION;
            // Start at 1.5x size and smoothly transition to 1.0x
            1.0 + 0.5 * t
        } else {
            1.0
        }
    }

    fn update_dialog_transition(&mut self, delta_time: f32) {
        if self.dialog_transition_time > 0.0 {
            self.dialog_transition_time = (self.dialog_transition_time - delta_time).max(0.0);
            self.dialog_transition_progress = 1.0 - (self.dialog_transition_time / Self::DIALOG_TRANSITION_DURATION);
        }
    }

    fn trigger_dialog_transition(&mut self, start_pos: Vec2, end_pos: Vec2) {
        self.dialog_transition_time = Self::DIALOG_TRANSITION_DURATION;
        self.dialog_transition_progress = 0.0;
        self.dialog_transition_start_pos = start_pos;
        self.dialog_transition_end_pos = end_pos;
    }

    fn get_dialog_transition_pos(&self) -> Vec2 {
        let t = self.dialog_transition_progress;
        // Use smooth easing function
        let t = t * t * (3.0 - 2.0 * t);
        self.dialog_transition_start_pos.lerp(self.dialog_transition_end_pos, t)
    }
}

struct InputState {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    select: bool,
    next: bool,
    prev: bool,
    cycle: bool,
    back: bool,
    start: bool,
    analog_was_neutral: bool,
    ui_focus: UIFocus,
}

impl InputState {
    const ANALOG_DEADZONE: f32 = 0.5;  // Increased deadzone for less sensitivity

    fn new() -> Self {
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
            ui_focus: UIFocus::Grid,
        }
    }

    /// Whether any button was pressed this frame
    fn any(&self) -> bool {
        self.up || self.down || self.left || self.right || self.select
            || self.next || self.prev || self.cycle || self.back || self.start
    }

    fn update_keyboard(&mut self) {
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

    fn update_controller(&mut self, gilrs: &mut Gilrs) {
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

fn pixel_pos(v: f32) -> f32 {
    PADDING + v*TILE_SIZE + v*PADDING
}

fn copy_memory(memory: &Memory, from_media: &StorageMedia, to_media: &StorageMedia, state: Arc<Mutex<CopyOperationState>>) {
    // Initialize the copy operation state
    if let Ok(mut copy_state) = state.lock() {
        copy_state.progress = 0;
        copy_state.running = true;
        copy_state.error_message = None;
    }

    // Small delay to show the operation has started
    thread::sleep(time::Duration::from_millis(500));

    // Create progress tracking
    let progress = Arc::new(AtomicU16::new(0));
    let progress_clone = progress.clone();
    let state_clone = state.clone();

    // Spawn a thread to monitor progress from the copy operation
    let monitor_handle = thread::spawn(move || {
        loop {
            let current_progress = progress_clone.load(Ordering::SeqCst);

            // Update the UI state with the current progress
            if let Ok(mut copy_state) = state_clone.lock() {
                // Only update if the operation is still running
                if copy_state.running {
                    copy_state.progress = current_progress;
                } else {
                    // Operation completed, exit the monitoring loop
                    break;
                }
            }

            // If we've reached 100%, the copy operation should be finishing soon
            if current_progress >= 100 {
                break;
            }

            thread::sleep(time::Duration::from_millis(50));
        }
    });

    // Perform the actual copy operation
    let copy_result = save::copy_save(&memory.id, &from_media.id, &to_media.id, progress);

    // Handle the result
    match copy_result {
        Ok(_) => {
            // Ensure progress shows 100% on success
            if let Ok(mut copy_state) = state.lock() {
                copy_state.progress = 100;
            }

            // Pause for 1.5 seconds to show completion clearly while keeping the operation running
            thread::sleep(time::Duration::from_millis(1500));

            // Mark operation as complete (this will allow the monitoring thread to exit)
            if let Ok(mut copy_state) = state.lock() {
                copy_state.running = false;
                copy_state.should_clear_dialogs = true;
            }

            // Wait for the monitoring thread to finish
            monitor_handle.join().ok();
        },
        Err(e) => {
            // Handle error case (this will also stop the monitoring thread)
            if let Ok(mut copy_state) = state.lock() {
                copy_state.running = false;
                copy_state.should_clear_dialogs = true;
                copy_state.error_message = Some(format!("Failed to copy save: {}", e));
            }

            // Wait for the monitoring thread to finish
            monitor_handle.join().ok();
        }
    }
}

async fn load_memories(media: &StorageMedia, cache: &mut HashMap<String, Texture2D>, queue: &mut Vec<(String, String)>) -> Vec<Memory> {
    let mut memories = Vec::new();

    if let Ok(details) = save::get_save_details(&media.id) {
        for (cart_id, name, icon_path) in details {
            if !cache.contains_key(&cart_id) {
                queue.push((cart_id.clone(), icon_path.clone()));
            }

            let m = Memory {
                id: cart_id,
                name: Some(name),
                drive_name: media.id.clone(),
            };
            memories.push(m);
        }
    }

    memories
}

fn text_with_alpha(ctx : &DrawContext, text : &str, x : f32, y: f32, alpha: f32) {
    text_colored(ctx, text, x, y, Color { a: alpha, ..WHITE });
}

// Shared look of the panels and selection cursor
const PANEL_COLOR: Color = Color { r: 0.06, g: 0.06, b: 0.09, a: 0.78 };
const PANEL_BORDER_COLOR: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.14 };
const PANEL_SHADOW_COLOR: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.35 };
const TEXT_DIM_COLOR: Color = Color { r: 0.62, g: 0.62, b: 0.68, a: 1.0 };
const TEXT_DISABLED_COLOR: Color = Color { r: 0.38, g: 0.38, b: 0.42, a: 1.0 };
const MENU_ROW_HEIGHT: f32 = 28.0;
const MENU_PANEL_PADDING: f32 = 6.0;
const MENU_MIN_WIDTH: f32 = 180.0;

fn with_alpha(color: Color, alpha: f32) -> Color {
    Color { a: color.a * alpha, ..color }
}

/// Text in any color, snapped to whole pixels so the pixel font stays crisp
fn text_colored(ctx: &DrawContext, text: &str, x: f32, y: f32, color: Color) {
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

fn text_width(ctx: &DrawContext, text: &str) -> f32 {
    measure_text(&text.to_uppercase(), Some(&ctx.font), FONT_SIZE, 1.0).width
}

/// Baseline that vertically centers a line of text in a box starting at `top`
fn text_baseline(ctx: &DrawContext, top: f32, height: f32) -> f32 {
    let cap = measure_text("A", Some(&ctx.font), FONT_SIZE, 1.0).offset_y;
    (top + (height + cap) / 2.0).round()
}

fn text_centered(ctx: &DrawContext, text: &str, y: f32, color: Color) {
    text_colored(ctx, text, (SCREEN_WIDTH as f32 - text_width(ctx, text)) / 2.0, y, color);
}

/// A filled rectangle with its corners cut by a pixel step, so it looks rounded at low resolution
fn draw_rounded_rect(x: f32, y: f32, w: f32, h: f32, color: Color) {
    let (x, y, w, h) = (x.round(), y.round(), w.round(), h.round());
    draw_rectangle(x + 2.0, y, w - 4.0, 1.0, color);
    draw_rectangle(x + 1.0, y + 1.0, w - 2.0, 1.0, color);
    draw_rectangle(x, y + 2.0, w, h - 4.0, color);
    draw_rectangle(x + 1.0, y + h - 2.0, w - 2.0, 1.0, color);
    draw_rectangle(x + 2.0, y + h - 1.0, w - 4.0, 1.0, color);
}

/// `draw_rounded_rect` with `hole` left out, itself a rectangle with stepped corners, drawn in pieces
/// that do not overlap so a translucent color stays even. The hole must sit at least two pixels inside.
fn draw_rounded_rect_around(x: f32, y: f32, w: f32, h: f32, hole: Rect, color: Color) {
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
fn draw_rounded_outline(x: f32, y: f32, w: f32, h: f32, color: Color) {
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
fn draw_panel(x: f32, y: f32, w: f32, h: f32, alpha: f32) {
    draw_panel_filled(x, y, w, h, PANEL_COLOR, alpha);
}

/// A panel like `draw_panel` with its own fill
fn draw_panel_filled(x: f32, y: f32, w: f32, h: f32, fill: Color, alpha: f32) {
    draw_rounded_rect(x + 2.0, y + 2.0, w, h, with_alpha(PANEL_SHADOW_COLOR, alpha));
    draw_rounded_rect(x, y, w, h, with_alpha(fill, alpha));
    draw_rounded_outline(x, y, w, h, with_alpha(PANEL_BORDER_COLOR, alpha));
}

/// The selection cursor: a bar tinted with the background's current color and a pulsing white border,
/// popping out a little when the selection moves
fn draw_cursor(x: f32, y: f32, w: f32, h: f32, animation_state: &AnimationState, alpha: f32) {
    draw_cursor_scaled(x, y, w, h, animation_state.get_cursor_scale(), None, animation_state, alpha);
}

/// The selection cursor at a given pop-out scale, 1.0 being at rest
/// The fill leaves out `hole`, a rectangle with stepped corners like `draw_rounded_rect`'s, when there is one.
fn draw_cursor_scaled(x: f32, y: f32, w: f32, h: f32, scale: f32, hole: Option<Rect>, animation_state: &AnimationState, alpha: f32) {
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
fn draw_rounded_ring(x: f32, y: f32, w: f32, h: f32, color: Color) {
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
fn draw_title(ctx: &DrawContext, title: &str, y: f32, animation_state: &AnimationState, alpha: f32) {
    text_centered(ctx, title, y, with_alpha(WHITE, alpha));
    let w = text_width(ctx, title).max(48.0).round();
    draw_rectangle(((SCREEN_WIDTH as f32 - w) / 2.0).round(), y + 6.0, w, 2.0, Color { a: alpha, ..animation_state.accent });
}

struct MenuItem<'a> {
    label: &'a str,
    disabled: bool,
    /// marked with a dot, like the setting currently in use
    active: bool,
}

impl<'a> MenuItem<'a> {
    fn new(label: &'a str) -> Self {
        MenuItem { label, disabled: false, active: false }
    }
}

/// The dot marking the item in use, like the display mode, at `x` in a row at `row_y` `row_height` tall
fn draw_active_mark(x: f32, row_y: f32, row_height: f32, alpha: f32) {
    const SIZE: f32 = 6.0;
    let (x, y) = (x.round(), (row_y + (row_height - SIZE) / 2.0).round());
    draw_rectangle(x + 1.0, y + 1.0, SIZE, SIZE, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.9 * alpha });
    draw_rectangle(x, y, SIZE, SIZE, Color { a: alpha, ..WHITE });
}

/// A vertical menu in a panel centered on the screen, starting at `top`. At most `visible` items are
/// shown, scrolled so the selection stays visible. `shake` moves the selected item sideways.
fn draw_menu(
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
    const MARK_SPACE: f32 = 14.0;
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

/// Megabytes as a short human readable size
/// What a storage medium is called on screen
fn media_label(id: &str) -> String {
    if id == "internal" { "INTERNAL STORAGE".to_string() } else { id.to_string() }
}

fn format_size(mb: f32) -> String {
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{:.1} MB", mb)
    }
}

/// Hours as a short play time, in hours even under an hour
fn format_playtime(hours: f32) -> String {
    format!("{:.1} H", hours)
}

#[derive(Clone, Debug)]
struct StorageMediaState {

    // all storage media, including disabled media
    all_media: Vec<StorageMedia>,

    // media that can actually be used
    media: Vec<StorageMedia>,

    // the index of selection in 'media'
    selected: usize,

    needs_memory_refresh: bool,
}

impl StorageMediaState {
    fn new() -> Self {
        StorageMediaState {
            all_media: Vec::new(),
            media: Vec::new(),
            selected: 0,
            needs_memory_refresh: false,
        }
    }

    fn update_media(&mut self) {
        let mut all_new_media = Vec::new();

        if let Ok(devices) = save::list_devices() {
            for (id, free) in devices {
                all_new_media.push(StorageMedia {
                    id,
                    free,
                });
            }
        }

        // Done if media list has not changed
        if self.all_media.len() == all_new_media.len() &&
           !self.all_media.iter().zip(all_new_media.iter()).any(|(a, b)| a.id != b.id) {

            //  update free space
            self.all_media = all_new_media;
            for media in &mut self.media {
                if let Some(pos) = self.all_media.iter().position(|m| m.id == media.id) {
                    media.free = self.all_media.get(pos).unwrap().free
                }
            }

            return;
        }

        let new_media: Vec<StorageMedia> = all_new_media
            .clone()
            .into_iter()
            .filter(|m| save::has_save_dir(&m.id) && !save::is_cart(&m.id))
            .collect();

        // Try to keep the same device selected if it still exists
        let mut new_pos = 0;
        if let Some(old_selected_media) = self.media.get(self.selected) {
            if let Some(pos) = new_media.iter().position(|m| m.id == old_selected_media.id) {
                new_pos = pos;
            }
        }

        self.all_media = all_new_media;
        self.media = new_media;
        self.selected = new_pos;
        self.needs_memory_refresh = true;
    }
}

/// Get playtime for a specific game, using cache when available
fn get_game_playtime(memory: &Memory, playtime_cache: &mut PlaytimeCache) -> f32 {
    let cache_key = (memory.id.clone(), memory.drive_name.clone());

    if let Some(&cached_playtime) = playtime_cache.get(&cache_key) {
        cached_playtime
    } else {
        let calculated_playtime = save::calculate_playtime(&memory.id, &memory.drive_name);
        playtime_cache.insert(cache_key, calculated_playtime);
        calculated_playtime
    }
}

/// Get size for a specific game, using cache when available
fn get_game_size(memory: &Memory, size_cache: &mut SizeCache) -> f32 {
    let cache_key = (memory.id.clone(), memory.drive_name.clone());

    if let Some(&cached_size) = size_cache.get(&cache_key) {
        cached_size
    } else {
        let calculated_size = save::calculate_save_size(&memory.id, &memory.drive_name);
        size_cache.insert(cache_key, calculated_size);
        calculated_size
    }
}

// Playtime cache to avoid recalculating playtime for the same game on the same drive
type PlaytimeCacheKey = (String, String); // (cart_id, drive_name)
type PlaytimeCache = HashMap<PlaytimeCacheKey, f32>;

// Size cache to avoid recalculating size for the same game on the same drive
type SizeCacheKey = (String, String); // (cart_id, drive_name)
type SizeCache = HashMap<SizeCacheKey, f32>;

fn get_memory_index(selected_memory: usize, scroll_offset: usize) -> usize {
    selected_memory + GRID_WIDTH * scroll_offset
}

// the save data options open in a card in the middle of the screen, with the game's icon in its header
const DIALOG_X: f32 = 110.0;
const DIALOG_Y: f32 = 52.0;
const DIALOG_WIDTH: f32 = SCREEN_WIDTH as f32 - DIALOG_X * 2.0;
const DIALOG_ICON_INSET: f32 = 14.0;
const DIALOG_HEADER_HEIGHT: f32 = 60.0;
// the details of the selected save at the bottom of the save data screen
const FOOTER_Y: f32 = 306.0;
const FOOTER_HEIGHT: f32 = 40.0;
const DIALOG_DIM_COLOR: Color = Color { r: 0.02, g: 0.01, b: 0.05, a: 0.75 };
// the card is nearly opaque so the grid and background do not show through it
const DIALOG_COLOR: Color = Color { r: 0.07, g: 0.07, b: 0.10, a: 0.97 };
/// The storage switch buttons, opaque like the game icons so the cursor behind them does not tint them
const STORAGE_BUTTON_COLOR: Color = Color { r: 0.07, g: 0.07, b: 0.10, a: 1.0 };

fn calculate_icon_transition_positions(selected_memory: usize) -> (Vec2, Vec2) {
    let xp = (selected_memory % GRID_WIDTH) as f32;
    let yp = (selected_memory / GRID_WIDTH) as f32;
    let grid_pos = Vec2::new(
        pixel_pos(xp),
        pixel_pos(yp) + GRID_OFFSET
    );
    let dialog_pos = Vec2::new(DIALOG_X + DIALOG_ICON_INSET, DIALOG_Y + DIALOG_ICON_INSET);
    (grid_pos, dialog_pos)
}

fn draw_icon(icon: &Texture2D, x: f32, y: f32, size: f32, alpha: f32) {
    draw_texture_ex(icon, x.round(), y.round(), Color { a: alpha, ..WHITE }, DrawTextureParams {
        dest_size: Some(Vec2::new(size, size)),
        ..Default::default()
    });
}

/// The cursor around a grid slot or storage button at `x`, `y`. Its fill leaves out the slot, so the
/// slot's own background stays behind the icon rather than the cursor's color, which would show
/// through an icon's transparent parts. It stays still behind a dialog, whose own cursor movements
/// would otherwise make it pop as well.
fn draw_tile_cursor(x: f32, y: f32, behind_dialog: bool, animation_state: &AnimationState) {
    let scale = if behind_dialog { 1.0 } else { animation_state.get_cursor_scale() };
    let size = TILE_SIZE + TILE_CURSOR_MARGIN * 2.0;
    let slot = Rect::new(x - 2.0, y - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0);
    draw_cursor_scaled(x - TILE_CURSOR_MARGIN, y - TILE_CURSOR_MARGIN, size, size, scale, Some(slot), animation_state, 1.0);
}

/// A button holding an arrow that switches between storage media. When focused the cursor goes behind
/// the button, so the button stays visible on top of it the way a game icon does
fn draw_storage_arrow(x: f32, y: f32, dir: f32, enabled: bool, focused: bool, behind_dialog: bool, shake: f32, animation_state: &AnimationState) {
    let x = x + shake;
    let (bx, by, size) = (x - 2.0, y - 2.0, TILE_SIZE + 4.0);
    if focused {
        draw_tile_cursor(x, y, behind_dialog, animation_state);
        // no drop shadow here: it would darken one side of the cursor
        draw_rounded_rect(bx, by, size, size, STORAGE_BUTTON_COLOR);
        draw_rounded_outline(bx, by, size, size, PANEL_BORDER_COLOR);
    } else {
        draw_panel_filled(bx, by, size, size, STORAGE_BUTTON_COLOR, 1.0);
    }
    // Centered in the button, which spans 2 pixels around the tile: the 8 pixel long arrow covers
    // columns 12 to 19 of the tile and its 15 pixel wide base rows 8 to 22. It bobs a pixel either way
    // while focused and usable, and is faded when there is no storage that way.
    let bob = if focused && enabled { arrow_bob(animation_state) - 1.0 } else { 0.0 };
    let base = Vec2::new(x + (TILE_SIZE - 1.0) / 2.0 - dir * 3.5, y + TILE_SIZE / 2.0 - 1.0);
    let fade = if enabled { 1.0 } else { 0.3 };
    draw_pointer_arrow(base, Vec2::new(dir, 0.0), bob, fade, STORAGE_BUTTON_COLOR, animation_state, 1.0);
}

fn render_data_view(
    ctx: &DrawContext,
    selected_memory: usize,
    memories: &Vec<Memory>,
    icon_cache: &HashMap<String, Texture2D>,
    storage_state: &Arc<Mutex<StorageMediaState>>,
    placeholder: &Texture2D,
    scroll_offset: usize,
    input_state: &mut InputState,
    animation_state: &mut AnimationState,
    playtime_cache: &mut PlaytimeCache,
    size_cache: &mut SizeCache,
    behind_dialog: bool,
    profile_name: &str,
) {
    const STORAGE_INFO_X: f32 = TILE_SIZE*2.0;
    const STORAGE_INFO_Y: f32 = 14.0;
    const STORAGE_INFO_WIDTH: f32 = SCREEN_WIDTH as f32 - STORAGE_INFO_X * 2.0;
    const STORAGE_INFO_HEIGHT: f32 = 40.0;

    draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, UI_BG_COLOR);

    let grid_focused = input_state.ui_focus == UIFocus::Grid;
    let selected_x = selected_memory % GRID_WIDTH;
    let selected_y = selected_memory / GRID_WIDTH;

    for y in 0..GRID_HEIGHT {
        for x in 0..GRID_WIDTH {
            let px = pixel_pos(x as f32);
            let py = pixel_pos(y as f32) + GRID_OFFSET;
            let memory = memories.get(get_memory_index(x + GRID_WIDTH * y, scroll_offset));
            let selected = grid_focused && x == selected_x && y == selected_y;

            if memory.is_some() {
                draw_rounded_rect(px - 2.0, py - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.55 });
            } else {
                // empty slots are only hinted at
                draw_rounded_rect(px - 2.0, py - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.3 });
                draw_rounded_outline(px - 2.0, py - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.06 });
            }
            if selected {
                draw_tile_cursor(px, py, behind_dialog, animation_state);
            }

            let Some(mem) = memory else {
                continue;
            };

            // the selected icon is in the dialog, or flying to or from it, rather than in its slot
            if x == selected_x && y == selected_y && behind_dialog {
                continue;
            }

            let icon = icon_cache.get(&mem.id).unwrap_or(placeholder);
            draw_icon(icon, px, py, TILE_SIZE, 1.0);
        }
    }

    // Storage media header, between the buttons that switch media
    draw_panel(STORAGE_INFO_X, STORAGE_INFO_Y, STORAGE_INFO_WIDTH, STORAGE_INFO_HEIGHT, 1.0);

    if let Ok(state) = storage_state.lock() {
        if state.media.is_empty() {
            text_centered(ctx, "NO STORAGE", text_baseline(ctx, STORAGE_INFO_Y, STORAGE_INFO_HEIGHT), TEXT_DIM_COLOR);
        } else {
            let arrow_y = STORAGE_INFO_Y + STORAGE_INFO_HEIGHT / 2.0 - TILE_SIZE / 2.0;
            draw_storage_arrow(
                PADDING, arrow_y, -1.0,
                state.selected > 0,
                input_state.ui_focus == UIFocus::StorageLeft,
                behind_dialog,
                animation_state.calculate_shake_offset(ShakeTarget::LeftArrow),
                animation_state,
            );
            draw_storage_arrow(
                pixel_pos(GRID_WIDTH as f32 - 1.0), arrow_y, 1.0,
                state.selected < state.media.len() - 1,
                input_state.ui_focus == UIFocus::StorageRight,
                behind_dialog,
                animation_state.calculate_shake_offset(ShakeTarget::RightArrow),
                animation_state,
            );

            let media = &state.media[state.selected];
            // internal storage holds the saves of the active profile
            let name = if media.id == "internal" {
                format!("{}  /  {}", media_label(&media.id), profile_name)
            } else {
                media_label(&media.id)
            };
            let name = fit_text(ctx, &name, STORAGE_INFO_WIDTH - 96.0);
            // with several media, a row of dots below the text shows which of them this is, so the
            // text moves up to make room for it
            let show_dots = state.media.len() > 1;
            let (name_y, free_y) = if show_dots { (14.0, 27.0) } else { (18.0, 34.0) };
            text_centered(ctx, &name, STORAGE_INFO_Y + name_y, WHITE);
            text_centered(ctx, &format!("{} FREE", format_size(media.free as f32)), STORAGE_INFO_Y + free_y, TEXT_DIM_COLOR);

            if show_dots {
                let dot = 4.0;
                let gap = 4.0;
                let total = state.media.len() as f32 * (dot + gap) - gap;
                let x0 = (STORAGE_INFO_X + (STORAGE_INFO_WIDTH - total) / 2.0).round();
                // as far from the bottom as the text is from the top
                let dot_y = STORAGE_INFO_Y + STORAGE_INFO_HEIGHT - 6.0 - dot;
                for i in 0..state.media.len() {
                    let color = if i == state.selected { WHITE } else { Color { r: 1.0, g: 1.0, b: 1.0, a: 0.25 } };
                    draw_rectangle(x0 + i as f32 * (dot + gap), dot_y, dot, dot, color);
                }
            }
        }
    }

    // Footer with the selected save's details
    draw_panel(PADDING, FOOTER_Y, SCREEN_WIDTH as f32 - PADDING * 2.0, FOOTER_HEIGHT, 1.0);
    let selected_mem = memories.get(get_memory_index(selected_memory, scroll_offset)).filter(|_| grid_focused);

    let text_x = PADDING + 12.0;
    if let Some(mem) = selected_mem {
        let desc = mem.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| mem.id.clone());
        let playtime = get_game_playtime(mem, playtime_cache);
        let size = get_game_size(mem, size_cache);
        text_colored(ctx, &fit_text(ctx, &desc, SCREEN_WIDTH as f32 - 2.0 * text_x), text_x, FOOTER_Y + 18.0, WHITE);
        text_colored(ctx, &format!("{}  /  {}", format_size(size), format_playtime(playtime)), text_x, FOOTER_Y + 34.0, TEXT_DIM_COLOR);
    } else {
        let message = match input_state.ui_focus {
            UIFocus::Grid if memories.is_empty() => "NO SAVE DATA",
            UIFocus::Grid => "",
            UIFocus::StorageLeft => "PREVIOUS STORAGE",
            UIFocus::StorageRight => "NEXT STORAGE",
        };
        text_colored(ctx, message, text_x, text_baseline(ctx, FOOTER_Y, FOOTER_HEIGHT), TEXT_DIM_COLOR);
    }

    // Draw scroll indicators last so they appear on top, in the gaps above and below the grid
    // the edges of the slot backings in the first and last rows
    let grid_top = GRID_OFFSET + PADDING - 2.0;
    let grid_bottom = grid_top + GRID_HEIGHT as f32 * (TILE_SIZE + PADDING) - PADDING + 4.0;
    let next_row_start = get_memory_index(GRID_WIDTH * GRID_HEIGHT, scroll_offset);
    draw_scroll_arrows(grid_top, grid_bottom, scroll_offset > 0, next_row_start < memories.len(), animation_state, 1.0);
}

/// How far the pointer arrows have bobbed, in whole pixels from 0 to 2, in time with the cursor's pulse
fn arrow_bob(animation_state: &AnimationState) -> f32 {
    ((animation_state.cursor_animation_time.sin() * 0.5 + 0.5) * 2.0).round()
}

/// A pixel triangle 15 pixels wide and 8 long, filled with the accent color and outlined in white, with
/// a drop shadow. `base` is the middle of its base row, `dir` the way it points (one of the four axis
/// directions) and `offset` how far it is moved that way. `fade` blends it towards `behind`, the color
/// it is drawn on, keeping it opaque so its shadow does not show through it.
fn draw_pointer_arrow(base: Vec2, dir: Vec2, offset: f32, fade: f32, behind: Color, animation_state: &AnimationState, alpha: f32) {
    const ROWS: i32 = 8;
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
fn draw_scroll_arrows(top: f32, bottom: f32, more_above: bool, more_below: bool, animation_state: &AnimationState, alpha: f32) {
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
fn wrap_text(ctx: &DrawContext, text: &str, max_width: f32) -> Vec<String> {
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
fn draw_progress_bar_at(x: f32, y: f32, width: f32, progress: f32, animation_state: &AnimationState, alpha: f32) {
    const HEIGHT: f32 = 12.0;
    const GLINT_WIDTH: f32 = 14.0;
    const GLINT_SPEED: f32 = 140.0; // pixels a second
    const GLINT_PAUSE: f32 = 0.5; // seconds between sweeps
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

fn render_dialog(
    ctx: &DrawContext,
    dialog: &Dialog,
    memories: &Vec<Memory>,
    selected_memory: usize,
    icon_cache: &HashMap<String, Texture2D>,
    copy_op_state: &Arc<Mutex<CopyOperationState>>,
    placeholder: &Texture2D,
    scroll_offset: usize,
    animation_state: &AnimationState,
    playtime_cache: &mut PlaytimeCache,
    size_cache: &mut SizeCache,
) {
    const VISIBLE_OPTIONS: usize = 4;
    const LINE_HEIGHT: f32 = 18.0;
    // a label, the bar and the percentage under it
    const COPY_PROGRESS_HEIGHT: f32 = 58.0;

    let copy_running = copy_op_state.lock().map(|state| state.running).unwrap_or(false);

    let mem = memories.get(get_memory_index(selected_memory, scroll_offset));

    // Only show the card when the icon has arrived in its header
    if animation_state.dialog_transition_progress >= 1.0 {
        draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, DIALOG_DIM_COLOR);

        // lay out the body first to know the card's height
        let body_top = DIALOG_Y + DIALOG_HEADER_HEIGHT + 14.0;
        let desc_lines = dialog.desc.as_ref()
            .map(|desc| wrap_text(ctx, desc, DIALOG_WIDTH - 40.0))
            .unwrap_or_default();
        let menu_top = body_top + desc_lines.len() as f32 * LINE_HEIGHT + if desc_lines.is_empty() { 0.0 } else { 8.0 };
        // the card keeps the menu's size while a copy runs in its place, so it does not jump
        let shown = dialog.options.len().min(VISIBLE_OPTIONS);
        let menu_bottom = menu_top + shown as f32 * MENU_ROW_HEIGHT + MENU_PANEL_PADDING * 2.0;
        let body_bottom = menu_bottom.max(body_top + COPY_PROGRESS_HEIGHT);
        // room below a scrolling menu for its down arrow, which bobs up to 11 pixels below it with its shadow
        let scrolls = !copy_running && dialog.options.len() > VISIBLE_OPTIONS;
        let height = body_bottom + if scrolls { 14.0 } else { 10.0 } - DIALOG_Y;
        draw_panel_filled(DIALOG_X, DIALOG_Y, DIALOG_WIDTH, height, DIALOG_COLOR, 1.0);

        // header: icon, name and details, then a divider
        if let Some(mem) = mem {
            let desc = mem.name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| mem.id.clone());
            let playtime = get_game_playtime(mem, playtime_cache);
            let size = get_game_size(mem, size_cache);
            let text_x = DIALOG_X + DIALOG_ICON_INSET + TILE_SIZE + 14.0;
            let max_width = DIALOG_X + DIALOG_WIDTH - 14.0 - text_x;
            text_colored(ctx, &fit_text(ctx, &desc, max_width), text_x, DIALOG_Y + 28.0, WHITE);
            text_colored(ctx, &format!("{}  /  {}", format_size(size), format_playtime(playtime)), text_x, DIALOG_Y + 44.0, TEXT_DIM_COLOR);
        }
        draw_rectangle(DIALOG_X + 12.0, DIALOG_Y + DIALOG_HEADER_HEIGHT, DIALOG_WIDTH - 24.0, 1.0, PANEL_BORDER_COLOR);

        if copy_running {
            // centered in the space the menu had; the value eases towards the copy's real progress
            let top = (body_top + (body_bottom - body_top - COPY_PROGRESS_HEIGHT) / 2.0).round();
            let progress = animation_state.progress_shown;
            text_centered(ctx, "COPYING SAVE DATA", top + 12.0, WHITE);
            draw_progress_bar_at(DIALOG_X + 28.0, top + 22.0, DIALOG_WIDTH - 56.0, progress, animation_state, 1.0);
            text_centered(ctx, &format!("{}%", (progress * 100.0).round()), top + 52.0, TEXT_DIM_COLOR);
        } else {
            for (i, line) in desc_lines.iter().enumerate() {
                text_centered(ctx, line, body_top + 12.0 + i as f32 * LINE_HEIGHT, WHITE);
            }
            let items: Vec<MenuItem> = dialog.options.iter()
                .map(|option| MenuItem { label: &option.text, disabled: option.disabled, active: false })
                .collect();
            let shake = if dialog.options[dialog.selection].disabled {
                animation_state.calculate_shake_offset(ShakeTarget::Dialog)
            } else {
                0.0
            };
            draw_menu(ctx, &items, dialog.selection, menu_top, VISIBLE_OPTIONS, animation_state, shake, 1.0, false);
        }
    }

    // the icon, flying between the grid and the card's header while the card opens or closes
    if let Some(mem) = mem {
        let icon = icon_cache.get(&mem.id).unwrap_or(placeholder);
        let icon_pos = animation_state.get_dialog_transition_pos();
        draw_icon(icon, icon_pos.x, icon_pos.y, TILE_SIZE, 1.0);
    }
}

fn create_confirm_delete_dialog() -> Dialog {
    Dialog {
        id: "confirm_delete".to_string(),
        desc: Some("PERMANENTLY DELETE THIS SAVE DATA?".to_string()),
        options: vec![
            DialogOption {
                text: "DELETE".to_string(),
                value: "DELETE".to_string(),
                disabled: false,
            },
            DialogOption {
                text: "CANCEL".to_string(),
                value: "CANCEL".to_string(),
                disabled: false,
            }
        ],
        selection: 1,
    }
}

fn create_copy_storage_dialog(storage_state: &Arc<Mutex<StorageMediaState>>) -> Dialog {
    let mut options = Vec::new();
    if let Ok(state) = storage_state.lock() {
        for drive in state.media.iter() {
            if drive.id == state.media[state.selected].id {
                continue;
            }
            options.push(DialogOption {
                text: format!("{}  ({} FREE)", media_label(&drive.id), format_size(drive.free as f32)),
                value: drive.id.clone(),
                disabled: false,
            });
        }
    }
    options.push(DialogOption {
        text: "CANCEL".to_string(),
        value: "CANCEL".to_string(),
        disabled: false,
    });

    Dialog {
        id: "copy_storage_select".to_string(),
        desc: Some("WHERE TO COPY THIS SAVE DATA?".to_string()),
        options,
        selection: 0,
    }
}

fn create_main_dialog(storage_state: &Arc<Mutex<StorageMediaState>>) -> Dialog {
    let has_external_devices = if let Ok(state) = storage_state.lock() {
        state.media.len() > 1
    } else {
        false
    };

    let options = vec![
        DialogOption {
            text: "COPY".to_string(),
            value: "COPY".to_string(),
            disabled: !has_external_devices,
        },
        DialogOption {
            text: "DELETE".to_string(),
            value: "DELETE".to_string(),
            disabled: false,
        },
        DialogOption {
            text: "CANCEL".to_string(),
            value: "CANCEL".to_string(),
            disabled: false,
        },
    ];

    Dialog {
        id: "main".to_string(),
        desc: None,
        options,
        selection: 0,
    }
}

async fn check_save_exists(memory: &Memory, target_media: &StorageMedia, icon_cache: &mut HashMap<String, Texture2D>, icon_queue: &mut Vec<(String, String)>) -> bool {
    let target_memories = load_memories(target_media, icon_cache, icon_queue).await;
    target_memories.iter().any(|m| m.id == memory.id)
}

fn create_save_exists_dialog() -> Dialog {
    Dialog {
        id: "save_exists".to_string(),
        desc: Some("THIS SAVE DATA ALREADY EXISTS AT THE SELECTED DESTINATION".to_string()),
        options: vec![
            DialogOption {
                text: "OK".to_string(),
                value: "OK".to_string(),
                disabled: false,
            }
        ],
        selection: 0,
    }
}

fn create_error_dialog(message: String) -> Dialog {
    Dialog {
        id: "error".to_string(),
        desc: Some(message),
        options: vec![
            DialogOption {
                text: "OK".to_string(),
                value: "OK".to_string(),
                disabled: false,
            }
        ],
        selection: 0,
    }
}

// Update disabled state of all dialog options that depend on storage media presence
fn update_dialog_options_disabled_state(dialogs: &mut Vec<Dialog>, media: &Vec<StorageMedia>) {
    let has_external_devices = media.len() > 1;
    for dialog in dialogs.iter_mut() {
        match dialog.id.as_str() {
            "main" => {
                if let Some(copy_option) = dialog.options.iter_mut().find(|o| o.value == "COPY") {
                    copy_option.disabled = !has_external_devices;
                }
            },
            "copy_storage_select" => {
                for option in dialog.options.iter_mut() {
                    if option.value == "CANCEL" {
                        continue;
                    }
                    option.disabled = !media.iter().any(|d| d.id == option.value);
                }
            },
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum DialogState {
    None,
    Opening,
    Open,
    Closing,
}

fn render_main_menu(
    ctx: &DrawContext,
    menu_options: &[&str],
    selected_option: usize,
    animation_state: &AnimationState,
    alpha: f32,
) {
    const MENU_START_Y: f32 = 118.0;

    // the background dimming and the logo are drawn by the caller so they can be animated separately
    let items: Vec<MenuItem> = menu_options.iter().map(|option| MenuItem::new(option)).collect();
    draw_menu(ctx, &items, selected_option, MENU_START_Y, items.len(), animation_state, 0.0, alpha, true);

    text_colored(ctx, "V2026.0", PADDING, SCREEN_HEIGHT as f32 - 12.0, with_alpha(WHITE, alpha));
}

fn render_display_menu(
    ctx: &DrawContext,
    selected_option: usize,
    active_option: usize,
    animation_state: &AnimationState,
) {
    const MENU_START_Y: f32 = 118.0;

    // Draw background
    draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, UI_BG_COLOR);

    draw_title(ctx, "DISPLAY", 56.0, animation_state, 1.0);

    let items: Vec<MenuItem> = RESOLUTION_OPTIONS.iter().enumerate()
        .map(|(i, (label, _))| MenuItem { label, disabled: false, active: i == active_option })
        .collect();
    draw_menu(ctx, &items, selected_option, MENU_START_Y, items.len(), animation_state, 0.0, 1.0, true);
}

/// An icon as a texture that keeps its pixels sharp when drawn larger than it is: icons are pixel art
/// as often as not, and blur when filtered. Icons larger than the largest they are drawn at, which
/// are only ever drawn smaller, stay filtered so they do not turn jagged.
fn icon_texture(image: &Image) -> Texture2D {
    let texture = Texture2D::from_image(image);
    sharpen_icon(&texture);
    texture
}

fn sharpen_icon(texture: &Texture2D) {
    if texture.width() <= PROFILE_ICON_SIZE && texture.height() <= PROFILE_ICON_SIZE {
        texture.set_filter(FilterMode::Nearest);
    }
}

/// The profiles, with their icons ready to draw
struct Profiles {
    list: Vec<profile::Profile>,
    /// the name of the active profile
    active: String,
    builtin: Vec<Texture2D>,
    /// each profile's icon, by name, loaded from its own file even when it is a copy of a built-in
    /// icon; a profile without one shows the gamepad
    icons: HashMap<String, Texture2D>,
}

impl Profiles {
    fn load() -> Self {
        let builtin = icons::ICONS.iter()
            .map(|icon| {
                let texture = Texture2D::from_file_with_format(icon.png, Some(ImageFormat::Png));
                texture.set_filter(FilterMode::Nearest);
                texture
            })
            .collect();
        let mut profiles = Profiles {
            list: Vec::new(),
            active: String::new(),
            builtin,
            icons: HashMap::new(),
        };
        profiles.reload();
        profiles
    }

    /// Read the profiles again after they changed
    fn reload(&mut self) {
        self.list = profile::list();
        self.active = profile::active().name;
        self.icons.clear();
        for p in &self.list {
            let Ok(bytes) = fs::read(profile::icon_path(&p.name)) else {
                continue;
            };
            if let Ok(image) = Image::from_file_with_format(&bytes, None) {
                self.icons.insert(p.name.clone(), icon_texture(&image));
            }
        }
    }

    fn active(&self) -> &profile::Profile {
        self.list.iter().find(|p| p.name == self.active).unwrap_or(&self.list[0])
    }

    fn active_index(&self) -> usize {
        self.list.iter().position(|p| p.name == self.active).unwrap_or(0)
    }

    fn texture(&self, p: &profile::Profile) -> &Texture2D {
        self.icons.get(&p.name).unwrap_or(&self.builtin[icons::GAMEPAD])
    }
}

// the profile's icon shown at the bottom of the launcher screen, switched with left and right
const PROFILE_CHIP_Y: f32 = 296.0;
const PROFILE_CHIP_SIZE: f32 = TILE_SIZE + 12.0;
const PROFILE_SWITCH_DURATION: f32 = 0.18;
// how long the name of the profile switched to shows above its icon, the last part fading out
const PROFILE_NAME_FLASH_DURATION: f32 = 1.2;
const PROFILE_NAME_FADE_DURATION: f32 = 0.3;

/// The active profile's icon on the launcher screen, with arrows either side, when there are
/// profiles to switch between. `switched` is how long ago the profile was switched and `dir` which
/// way, to slide the new one in and flash its name above it.
fn render_profile_chip(
    ctx: &DrawContext,
    profiles: &Profiles,
    switched: f32,
    dir: f32,
    animation_state: &AnimationState,
    alpha: f32,
) {
    if alpha <= 0.0 || profiles.list.len() < 2 {
        return;
    }
    let profile = profiles.active();
    let icon = profiles.texture(profile);
    let (y, size) = (PROFILE_CHIP_Y, PROFILE_CHIP_SIZE);
    let x = ((SCREEN_WIDTH as f32 - size) / 2.0).round();
    draw_panel(x, y, size, size, alpha);

    // the new profile slides in from the side it was switched towards
    let t = (switched / PROFILE_SWITCH_DURATION).clamp(0.0, 1.0);
    let t = t * (2.0 - t);
    let slide = (dir * 6.0 * (1.0 - t)).round();
    let content_alpha = alpha * (0.25 + 0.75 * t);
    draw_icon(icon, x + 6.0 + slide, y + 6.0, TILE_SIZE, content_alpha);

    // its name shows above it for a moment, then fades out
    let name_alpha = ((PROFILE_NAME_FLASH_DURATION - switched) / PROFILE_NAME_FADE_DURATION).clamp(0.0, 1.0);
    if name_alpha > 0.0 {
        let name = fit_text(ctx, &profile.name, SCREEN_WIDTH as f32 - 4.0 * PADDING);
        text_centered(ctx, &name, y - 10.0, with_alpha(WHITE, alpha * name_alpha * t));
    }

    let bob = arrow_bob(animation_state);
    let mid = y + (size / 2.0).floor();
    draw_pointer_arrow(Vec2::new(x - 4.0, mid), Vec2::new(-1.0, 0.0), bob, 1.0, BLACK, animation_state, alpha);
    draw_pointer_arrow(Vec2::new(x + size + 3.0, mid), Vec2::new(1.0, 0.0), bob, 1.0, BLACK, animation_state, alpha);
}

/// How visible the profile on the launcher screen is while the logo moves up to `logo_t`: it is gone
/// by the time the logo is halfway
fn launcher_chip_alpha(logo_alpha: f32, logo_t: f32) -> f32 {
    logo_alpha * (1.0 - logo_t * 2.0).max(0.0)
}

/// The cursor around a slot `w` by `h` at `x`, `y`, leaving out the slot like `draw_tile_cursor`
fn draw_slot_cursor(x: f32, y: f32, w: f32, h: f32, pop: bool, animation_state: &AnimationState, alpha: f32) {
    let scale = if pop { animation_state.get_cursor_scale() } else { 1.0 };
    let slot = Rect::new(x - 2.0, y - 2.0, w + 4.0, h + 4.0);
    draw_cursor_scaled(x - TILE_CURSOR_MARGIN, y - TILE_CURSOR_MARGIN, w + TILE_CURSOR_MARGIN * 2.0, h + TILE_CURSOR_MARGIN * 2.0, scale, Some(slot), animation_state, alpha);
}

// the largest a profile's icon is drawn, in the editor
const PROFILE_ICON_SIZE: f32 = 64.0;
// the profiles screen: a row to create a new profile, then one for each profile, scrolling when there
// are more than fit
const PROFILE_LIST_TOP: f32 = 96.0;
const PROFILE_VISIBLE_ROWS: usize = 5;

/// How many rows the profiles screen has: the one to create a profile, then one for each profile
fn profile_row_count(profiles: &Profiles) -> usize {
    profiles.list.len() + 1
}

/// The profile of a row, which is `None` for the row to create a profile
fn row_profile(profiles: &Profiles, index: usize) -> Option<&profile::Profile> {
    index.checked_sub(1).and_then(|i| profiles.list.get(i))
}

/// The row of the profile at `index` in the list of profiles
fn profile_row(index: usize) -> usize {
    index + 1
}

/// A plus sign, centered on `center`, `size` pixels across with strokes `stroke` thick
fn draw_plus(center: Vec2, size: f32, stroke: f32, color: Color) {
    let (cx, cy) = (center.x.round(), center.y.round());
    let half = (size / 2.0).round();
    let half_stroke = (stroke / 2.0).round();
    let shadow = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.9 * color.a };
    for (offset, color) in [(1.0, shadow), (0.0, color)] {
        draw_rectangle(cx - half + offset, cy - half_stroke + offset, size, stroke, color);
        draw_rectangle(cx - half_stroke + offset, cy - half + offset, stroke, size, color);
    }
}

fn render_profiles(
    ctx: &DrawContext,
    profiles: &Profiles,
    selected: usize,
    animation_state: &AnimationState,
) {
    draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, UI_BG_COLOR);
    draw_title(ctx, "PROFILES", 56.0, animation_state, 1.0);

    let labels: Vec<&str> = (0..profile_row_count(profiles))
        .map(|i| row_profile(profiles, i).map_or("NEW PROFILE", |p| p.name.as_str()))
        .collect();
    let draw_row_icon = |i: usize, x: f32, y: f32, alpha: f32| match row_profile(profiles, i) {
        Some(p) => draw_icon(profiles.texture(p), x, y, TILE_SIZE, alpha),
        None => {
            let faint = Color { r: 1.0, g: 1.0, b: 1.0, a: 0.14 * alpha };
            draw_rounded_outline(x, y, TILE_SIZE, TILE_SIZE, faint);
            let color = if i == selected { WHITE } else { TEXT_DIM_COLOR };
            draw_plus(Vec2::new(x + TILE_SIZE / 2.0, y + TILE_SIZE / 2.0), 12.0, 2.0, with_alpha(color, alpha));
        },
    };
    // as wide as the longest name a profile can have, the font's characters all being as wide
    let longest_name = "W".repeat(profile::MAX_NAME_LEN);
    let label_width = labels.iter().map(|label| text_width(ctx, label)).fold(text_width(ctx, &longest_name), f32::max);
    let active = profile_row(profiles.active_index());
    draw_icon_list(ctx, &labels, label_width, selected, Some(active), PROFILE_LIST_TOP, PROFILE_VISIBLE_ROWS, draw_row_icon, animation_state, 1.0);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ProfileDialogKind {
    Main,
    ConfirmDelete,
    Error,
}

/// A card over the profiles screen with what can be done with a profile
struct ProfileDialog {
    kind: ProfileDialogKind,
    desc: Option<String>,
    options: Vec<DialogOption>,
    selection: usize,
    /// how many games the profile has save data for
    saves: usize,
    /// how long it has been open, to fade it in
    shown: f32,
}

const PROFILE_DIALOG_FADE_DURATION: f32 = 0.12;

fn dialog_option(text: &str, disabled: bool) -> DialogOption {
    DialogOption { text: text.to_string(), value: text.to_string(), disabled }
}

fn create_profile_dialog(profiles: &Profiles, index: usize) -> ProfileDialog {
    let profile = &profiles.list[index];
    let active = profile.name == profiles.active;
    let options = vec![
        dialog_option("USE", active),
        dialog_option("EDIT", false),
        // the profile in use is not deleted from under its games; switch to another first
        dialog_option("DELETE", active),
        dialog_option("CANCEL", false),
    ];
    ProfileDialog {
        kind: ProfileDialogKind::Main,
        desc: None,
        options,
        selection: if active { 1 } else { 0 },
        saves: profile::save_count(&profile.name),
        shown: 0.0,
    }
}

fn games_text(count: usize) -> String {
    format!("{} GAME{}", count, if count == 1 { "" } else { "S" })
}

fn create_profile_delete_dialog(saves: usize) -> ProfileDialog {
    let desc = if saves == 0 {
        "DELETE THIS PROFILE?".to_string()
    } else {
        format!("DELETE THIS PROFILE AND ITS SAVE DATA FOR {}? THIS CANNOT BE UNDONE.", games_text(saves))
    };
    ProfileDialog {
        kind: ProfileDialogKind::ConfirmDelete,
        desc: Some(desc),
        options: vec![dialog_option("DELETE", false), dialog_option("CANCEL", false)],
        selection: 1,
        saves,
        shown: PROFILE_DIALOG_FADE_DURATION,
    }
}

fn create_profile_error_dialog(message: String, saves: usize) -> ProfileDialog {
    ProfileDialog {
        kind: ProfileDialogKind::Error,
        desc: Some(message),
        options: vec![dialog_option("OK", false)],
        selection: 0,
        saves,
        shown: PROFILE_DIALOG_FADE_DURATION,
    }
}

/// The dialog's card, laid out like the save data card: the profile's icon and name in the header,
/// then what it asks and its options
fn render_profile_dialog(
    ctx: &DrawContext,
    dialog: &ProfileDialog,
    profile: &profile::Profile,
    icon: &Texture2D,
    active: bool,
    animation_state: &AnimationState,
) {
    const VISIBLE_OPTIONS: usize = 4;
    const LINE_HEIGHT: f32 = 18.0;
    let alpha = (dialog.shown / PROFILE_DIALOG_FADE_DURATION).clamp(0.0, 1.0);
    draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, with_alpha(DIALOG_DIM_COLOR, alpha));

    let body_top = DIALOG_Y + DIALOG_HEADER_HEIGHT + 14.0;
    let desc_lines = dialog.desc.as_ref()
        .map(|desc| wrap_text(ctx, desc, DIALOG_WIDTH - 40.0))
        .unwrap_or_default();
    let menu_top = body_top + desc_lines.len() as f32 * LINE_HEIGHT + if desc_lines.is_empty() { 0.0 } else { 8.0 };
    let shown = dialog.options.len().min(VISIBLE_OPTIONS);
    let menu_bottom = menu_top + shown as f32 * MENU_ROW_HEIGHT + MENU_PANEL_PADDING * 2.0;
    let height = menu_bottom + 10.0 - DIALOG_Y;
    draw_panel_filled(DIALOG_X, DIALOG_Y, DIALOG_WIDTH, height, DIALOG_COLOR, alpha);

    draw_icon(icon, DIALOG_X + DIALOG_ICON_INSET, DIALOG_Y + DIALOG_ICON_INSET, TILE_SIZE, alpha);
    let text_x = DIALOG_X + DIALOG_ICON_INSET + TILE_SIZE + 14.0;
    text_colored(ctx, &profile.name, text_x, DIALOG_Y + 28.0, with_alpha(WHITE, alpha));
    let saves = format!("SAVE DATA FOR {}", games_text(dialog.saves));
    let details = if active { format!("ACTIVE  /  {}", saves) } else { saves };
    text_colored(ctx, &details, text_x, DIALOG_Y + 44.0, with_alpha(TEXT_DIM_COLOR, alpha));
    draw_rectangle(DIALOG_X + 12.0, DIALOG_Y + DIALOG_HEADER_HEIGHT, DIALOG_WIDTH - 24.0, 1.0, with_alpha(PANEL_BORDER_COLOR, alpha));

    for (i, line) in desc_lines.iter().enumerate() {
        text_centered(ctx, line, body_top + 12.0 + i as f32 * LINE_HEIGHT, with_alpha(WHITE, alpha));
    }
    let items: Vec<MenuItem> = dialog.options.iter()
        .map(|option| MenuItem { label: &option.text, disabled: option.disabled, active: false })
        .collect();
    let shake = if dialog.options[dialog.selection].disabled {
        animation_state.calculate_shake_offset(ShakeTarget::Dialog)
    } else {
        0.0
    };
    draw_menu(ctx, &items, dialog.selection, menu_top, VISIBLE_OPTIONS, animation_state, shake, alpha, false);
}

/// The icon a profile is being given in the editor
#[derive(Clone, Debug, PartialEq)]
enum EditorIcon {
    Builtin(usize),
    /// the image the profile has now
    Current,
    /// a game's icon, by cart id
    Game(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EditorFocus {
    Icon,
    /// a key of the keyboard, by row and the column it starts in
    Key(usize, usize),
}

/// Creating or changing a profile: its icon and a name typed on the keyboard on screen
struct ProfileEditor {
    /// the name of the profile being changed, or `None` for a new profile
    current: Option<String>,
    name: String,
    icon: EditorIcon,
    focus: EditorFocus,
    /// the key that had focus before the icon, to go back to
    last_key: (usize, usize),
    message: Option<&'static str>,
}

impl ProfileEditor {
    fn new() -> Self {
        ProfileEditor {
            current: None,
            name: String::new(),
            icon: EditorIcon::Builtin(icons::GAMEPAD),
            // on the A, below the digits
            focus: EditorFocus::Key(1, 0),
            last_key: (1, 0),
            message: None,
        }
    }

    fn edit(p: &profile::Profile) -> Self {
        ProfileEditor {
            current: Some(p.name.clone()),
            // in capitals, like the keyboard types
            name: p.name.to_uppercase(),
            // whatever icon it has, even one copied from a built-in icon
            icon: EditorIcon::Current,
            // on the A, below the digits, like a new profile
            focus: EditorFocus::Key(1, 0),
            last_key: (1, 0),
            message: None,
        }
    }

    fn texture<'a>(&self, profiles: &'a Profiles, icon_cache: &'a HashMap<String, Texture2D>, placeholder: &'a Texture2D) -> &'a Texture2D {
        match &self.icon {
            EditorIcon::Builtin(i) => &profiles.builtin[*i],
            EditorIcon::Current => self.current.as_ref().and_then(|name| profiles.icons.get(name)).unwrap_or(&profiles.builtin[icons::GAMEPAD]),
            EditorIcon::Game(id) => icon_cache.get(id).unwrap_or(placeholder),
        }
    }
}

// the keyboard on screen: the digits along the top as on a real keyboard, then the letters, then keys
// to delete a character and to save
const KEYBOARD_ROWS: [&str; 4] = ["1234567890", "ABCDEFGHIJ", "KLMNOPQRST", "UVWXYZ"];
const KEYBOARD_COLUMNS: usize = 10;
const KEY_WIDTH: f32 = 26.0;
const KEY_HEIGHT: f32 = 24.0;
const KEY_GAP: f32 = 4.0;
const KEYBOARD_Y: f32 = 182.0;
const KEYBOARD_WIDTH: f32 = KEYBOARD_COLUMNS as f32 * (KEY_WIDTH + KEY_GAP) - KEY_GAP;
// the icon and the name field above the keyboard
const EDITOR_ROW_Y: f32 = 82.0;
const EDITOR_FIELD_WIDTH: f32 = 232.0;
const EDITOR_FIELD_HEIGHT: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Key {
    Char(char),
    Delete,
    Save,
}

/// The key at a row and column, and the columns it spans: the last row ends with two wide keys
fn keyboard_key(row: usize, col: usize) -> (Key, usize, usize) {
    let chars: Vec<char> = KEYBOARD_ROWS[row].chars().collect();
    if col < chars.len() {
        (Key::Char(chars[col]), col, 1)
    } else if col < chars.len() + 2 {
        (Key::Delete, chars.len(), 2)
    } else {
        (Key::Save, chars.len() + 2, 2)
    }
}

fn key_rect(row: usize, col: usize) -> Rect {
    let (_, start, span) = keyboard_key(row, col);
    let x0 = ((SCREEN_WIDTH as f32 - KEYBOARD_WIDTH) / 2.0).round();
    Rect::new(
        x0 + start as f32 * (KEY_WIDTH + KEY_GAP),
        KEYBOARD_Y + row as f32 * (KEY_HEIGHT + KEY_GAP),
        span as f32 * (KEY_WIDTH + KEY_GAP) - KEY_GAP,
        KEY_HEIGHT,
    )
}

fn render_profile_editor(ctx: &DrawContext, editor: &ProfileEditor, icon: &Texture2D, animation_state: &AnimationState) {
    draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, UI_BG_COLOR);
    let title = if editor.current.is_some() { "EDIT PROFILE" } else { "NEW PROFILE" };
    draw_title(ctx, title, 48.0, animation_state, 1.0);

    // the icon, which opens the icon picker, and the name beside it
    let group_width = PROFILE_ICON_SIZE + 18.0 + EDITOR_FIELD_WIDTH;
    let icon_x = ((SCREEN_WIDTH as f32 - group_width) / 2.0).round();
    let icon_y = EDITOR_ROW_Y;
    if editor.focus == EditorFocus::Icon {
        draw_slot_cursor(icon_x, icon_y, PROFILE_ICON_SIZE, PROFILE_ICON_SIZE, true, animation_state, 1.0);
    }
    draw_rounded_rect(icon_x - 2.0, icon_y - 2.0, PROFILE_ICON_SIZE + 4.0, PROFILE_ICON_SIZE + 4.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.55 });
    draw_icon(icon, icon_x, icon_y, PROFILE_ICON_SIZE, 1.0);

    let field_x = icon_x + PROFILE_ICON_SIZE + 18.0 + animation_state.calculate_shake_offset(ShakeTarget::Dialog);
    let field_y = icon_y + 18.0;
    let label = if editor.focus == EditorFocus::Icon { "CHANGE ICON" } else { "NAME" };
    text_colored(ctx, label, field_x, icon_y + 8.0, WHITE);
    draw_panel(field_x, field_y, EDITOR_FIELD_WIDTH, EDITOR_FIELD_HEIGHT, 1.0);
    let baseline = text_baseline(ctx, field_y, EDITOR_FIELD_HEIGHT);
    text_colored(ctx, &editor.name, field_x + 10.0, baseline, WHITE);
    // a blinking caret where the next character goes, while there is room for one
    if editor.name.len() < profile::MAX_NAME_LEN && get_time() % 1.0 < 0.6 {
        let caret_x = field_x + 10.0 + text_width(ctx, &editor.name) + if editor.name.is_empty() { 0.0 } else { 1.0 };
        draw_rectangle(caret_x.round() + 1.0, baseline + 3.0, 7.0, 2.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.9 });
        draw_rectangle(caret_x.round(), baseline + 2.0, 7.0, 2.0, animation_state.accent);
        draw_rectangle(caret_x.round(), baseline + 2.0, 7.0, 1.0, WHITE);
    }
    let count = format!("{}/{}", editor.name.len(), profile::MAX_NAME_LEN);
    text_colored(ctx, &count, field_x + EDITOR_FIELD_WIDTH - text_width(ctx, &count), field_y + EDITOR_FIELD_HEIGHT + 14.0, WHITE);
    if let Some(message) = editor.message {
        text_colored(ctx, message, field_x, field_y + EDITOR_FIELD_HEIGHT + 14.0, Color { r: 1.0, g: 0.45, b: 0.45, a: 1.0 });
    }

    // the keyboard in a panel of its own
    let x0 = ((SCREEN_WIDTH as f32 - KEYBOARD_WIDTH) / 2.0).round();
    let rows = KEYBOARD_ROWS.len() as f32;
    draw_panel(x0 - 10.0, KEYBOARD_Y - 10.0, KEYBOARD_WIDTH + 20.0, rows * (KEY_HEIGHT + KEY_GAP) - KEY_GAP + 20.0, 1.0);
    for row in 0..KEYBOARD_ROWS.len() {
        let mut col = 0;
        while col < KEYBOARD_COLUMNS {
            let (key, start, span) = keyboard_key(row, col);
            let rect = key_rect(row, col);
            let focused = editor.focus == EditorFocus::Key(row, start);
            if focused {
                draw_cursor(rect.x, rect.y, rect.w, rect.h, animation_state, 1.0);
            } else {
                draw_rounded_rect(rect.x, rect.y, rect.w, rect.h, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.06 });
                draw_rounded_outline(rect.x, rect.y, rect.w, rect.h, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.08 });
            }
            let label = match key {
                Key::Char(c) => c.to_string(),
                Key::Delete => "DEL".to_string(),
                Key::Save => "SAVE".to_string(),
            };
            text_colored(ctx, &label, rect.x + ((rect.w - text_width(ctx, &label)) / 2.0).round(), text_baseline(ctx, rect.y, rect.h), WHITE);
            col = start + span;
        }
    }
}

/// An icon that can be chosen for a profile
#[derive(Clone, Debug)]
enum PickerItem {
    Builtin(usize),
    /// a game's icon from the cache: its cart id and the game's name
    Game(String, String),
}

/// The built-in icons, then the icons of the games played on this system, by name
fn picker_items() -> Vec<PickerItem> {
    let mut games: Vec<PickerItem> = fs::read_dir(save::get_kazeta_data_dir().join("cache"))
        .map(|entries| {
            entries.filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().join("icon.png").is_file())
                .map(|entry| {
                    let id = entry.file_name().to_string_lossy().into_owned();
                    let name = save::get_attribute(&entry.path().join("metadata.kzi"), "Name").unwrap_or_default();
                    let name = if name.trim().is_empty() { id.clone() } else { name.trim().to_string() };
                    PickerItem::Game(id, name)
                })
                .collect()
        })
        .unwrap_or_default();
    games.sort_by_key(|item| match item {
        PickerItem::Game(_, name) => name.to_lowercase(),
        PickerItem::Builtin(_) => String::new(),
    });
    (0..icons::ICONS.len()).map(PickerItem::Builtin).chain(games).collect()
}

fn render_icon_picker(
    ctx: &DrawContext,
    items: &[PickerItem],
    selected: usize,
    scroll_offset: usize,
    profiles: &Profiles,
    icon_cache: &HashMap<String, Texture2D>,
    placeholder: &Texture2D,
    animation_state: &AnimationState,
) {
    const HEADER_X: f32 = TILE_SIZE * 2.0;
    const HEADER_Y: f32 = 14.0;
    const HEADER_HEIGHT: f32 = 40.0;
    draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, UI_BG_COLOR);
    draw_panel(HEADER_X, HEADER_Y, SCREEN_WIDTH as f32 - HEADER_X * 2.0, HEADER_HEIGHT, 1.0);
    text_centered(ctx, "CHOOSE AN ICON", text_baseline(ctx, HEADER_Y, HEADER_HEIGHT), WHITE);

    let first = scroll_offset * GRID_WIDTH;
    for slot in 0..GRID_WIDTH * GRID_HEIGHT {
        let (x, y) = (slot % GRID_WIDTH, slot / GRID_WIDTH);
        let px = pixel_pos(x as f32);
        let py = pixel_pos(y as f32) + GRID_OFFSET;
        let item = items.get(first + slot);
        if item.is_some() {
            draw_rounded_rect(px - 2.0, py - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.55 });
        } else {
            draw_rounded_rect(px - 2.0, py - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.3 });
            draw_rounded_outline(px - 2.0, py - 2.0, TILE_SIZE + 4.0, TILE_SIZE + 4.0, Color { r: 1.0, g: 1.0, b: 1.0, a: 0.06 });
        }
        if first + slot == selected {
            draw_tile_cursor(px, py, false, animation_state);
        }
        let texture = match item {
            Some(PickerItem::Builtin(i)) => &profiles.builtin[*i],
            Some(PickerItem::Game(id, _)) => icon_cache.get(id).unwrap_or(placeholder),
            None => continue,
        };
        draw_icon(texture, px, py, TILE_SIZE, 1.0);
    }

    draw_panel(PADDING, FOOTER_Y, SCREEN_WIDTH as f32 - PADDING * 2.0, FOOTER_HEIGHT, 1.0);
    let text_x = PADDING + 12.0;
    let (name, kind) = match items.get(selected) {
        Some(PickerItem::Builtin(i)) => (icons::ICONS[*i].name.to_string(), "BUILT-IN ICON"),
        Some(PickerItem::Game(_, name)) => (name.clone(), "GAME ICON"),
        None => (String::new(), ""),
    };
    text_colored(ctx, &fit_text(ctx, &name, SCREEN_WIDTH as f32 - 2.0 * text_x), text_x, FOOTER_Y + 18.0, WHITE);
    text_colored(ctx, kind, text_x, FOOTER_Y + 34.0, TEXT_DIM_COLOR);

    let grid_top = GRID_OFFSET + PADDING - 2.0;
    let grid_bottom = grid_top + GRID_HEIGHT as f32 * (TILE_SIZE + PADDING) - PADDING + 4.0;
    draw_scroll_arrows(grid_top, grid_bottom, scroll_offset > 0, first + GRID_WIDTH * GRID_HEIGHT < items.len(), animation_state, 1.0);
}

/// Hand a game's carts to the launcher, which starts it while the bios shows that it is starting,
/// and stops the bios once the game shows a window
fn hand_over_cart(cart: &InsertedCart) -> bool {
    let boot_cart_file = launcher::boot_cart_file();
    // written in one go, as the launcher picks it up while the bios is running
    let tmp = boot_cart_file.with_extension("tmp");
    let contents: String = cart.carts.iter().map(|path| format!("{}\n", path.to_string_lossy())).collect();
    match fs::write(&tmp, contents.as_bytes()).and_then(|_| fs::rename(&tmp, &boot_cart_file)) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("Failed to write {}: {}", boot_cart_file.display(), e);
            false
        }
    }
}

/// Shorten `text` with an ellipsis so it fits in `max_width`
fn fit_text(ctx: &DrawContext, text: &str, max_width: f32) -> String {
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
fn draw_logo(logo: &Texture2D, x: f32, y: f32, alpha: f32) {
    const SHADOW_OFFSET: Vec2 = Vec2::new(2.0, 3.0);
    let (x, y) = (x.round(), y.round());
    draw_texture(logo, x + SHADOW_OFFSET.x, y + SHADOW_OFFSET.y, Color { r: 0.0, g: 0.0, b: 0.0, a: 0.6 * alpha });
    draw_texture(logo, x, y, Color { a: alpha, ..WHITE });
}

/// Eased logo movement (0 centered, 1 at the menu position) and menu text alpha
/// for a menu revealed for `reveal` seconds
fn menu_reveal_progress(reveal: f32) -> (f32, f32) {
    let logo_progress = (reveal / LOGO_MOVE_DURATION).min(1.0);
    let logo_t = logo_progress * logo_progress * (3.0 - 2.0 * logo_progress);
    let text_alpha = ((reveal - LOGO_MOVE_DURATION) / MENU_FADE_DURATION).clamp(0.0, 1.0);
    (logo_t, text_alpha)
}

// a list of rows, each an icon and a label, in a panel: the carts to choose from and the profiles
const ICON_LIST_ROW_HEIGHT: f32 = 40.0;
const ICON_LIST_ICON_GAP: f32 = 12.0;
const ICON_LIST_ROW_PADDING: f32 = 10.0;

/// A list of rows, each an icon and a label, in a panel centered on the screen starting at `top`. At
/// most `visible` rows are shown, scrolled so the selection stays visible. The panel has room for
/// labels `label_width` wide, and longer ones are shortened. `marked` is the row marked as the one in
/// use, like the display mode in the display menu, if any. `draw_row_icon` draws the icon of the row
/// at an index, `TILE_SIZE` across at a position, with an alpha.
fn draw_icon_list(
    ctx: &DrawContext,
    labels: &[&str],
    label_width: f32,
    selected: usize,
    marked: Option<usize>,
    top: f32,
    visible: usize,
    draw_row_icon: impl Fn(usize, f32, f32, f32),
    animation_state: &AnimationState,
    alpha: f32,
) {
    if alpha <= 0.0 || labels.is_empty() {
        return;
    }

    let shown = visible.min(labels.len());
    let first = selected.saturating_sub(shown - 1).min(labels.len() - shown);
    // room for the mark before the icons, when a row is marked
    let mark_space = if marked.is_some() { 14.0 } else { 0.0 };
    let max_text_width = SCREEN_WIDTH as f32 - 8.0 * PADDING - mark_space - TILE_SIZE - ICON_LIST_ICON_GAP;
    let label_width = label_width.min(max_text_width);
    let labels: Vec<String> = labels.iter().map(|label| fit_text(ctx, label, label_width)).collect();
    let width = (ICON_LIST_ROW_PADDING * 2.0 + mark_space + TILE_SIZE + ICON_LIST_ICON_GAP + label_width + 24.0 + MENU_PANEL_PADDING * 2.0).round();
    let x = ((SCREEN_WIDTH as f32 - width) / 2.0).round();
    let height = shown as f32 * ICON_LIST_ROW_HEIGHT + MENU_PANEL_PADDING * 2.0;
    draw_panel(x, top, width, height, alpha);

    for (row, i) in (first..first + shown).enumerate() {
        let row_y = top + MENU_PANEL_PADDING + row as f32 * ICON_LIST_ROW_HEIGHT;
        let row_x = x + MENU_PANEL_PADDING;

        if i == selected {
            draw_cursor(row_x, row_y, width - MENU_PANEL_PADDING * 2.0, ICON_LIST_ROW_HEIGHT, animation_state, alpha);
        }

        if marked == Some(i) {
            draw_active_mark(row_x + ICON_LIST_ROW_PADDING, row_y, ICON_LIST_ROW_HEIGHT, alpha);
        }
        let icon_x = row_x + ICON_LIST_ROW_PADDING + mark_space;
        let icon_y = row_y + (ICON_LIST_ROW_HEIGHT - TILE_SIZE) / 2.0;
        draw_row_icon(i, icon_x, icon_y, alpha);

        let color = if i == selected { WHITE } else { Color { r: 0.85, g: 0.85, b: 0.9, a: 1.0 } };
        text_colored(ctx, &labels[i], icon_x + TILE_SIZE + ICON_LIST_ICON_GAP, text_baseline(ctx, row_y, ICON_LIST_ROW_HEIGHT), with_alpha(color, alpha));
    }

    // arrows above and below the panel when it scrolls
    draw_scroll_arrows(top, top + height, first > 0, first + shown < labels.len(), animation_state, alpha);
}

fn render_cart_select(
    ctx: &DrawContext,
    carts: &[InsertedCart],
    selected_option: usize,
    cart_icons: &HashMap<std::path::PathBuf, Texture2D>,
    placeholder: &Texture2D,
    animation_state: &AnimationState,
    alpha: f32,
) {
    // clear of the logo, which ends around y 80, with room for the arrow that shows when the list is
    // scrolled
    const MENU_START_Y: f32 = 112.0;
    // as many as fit with the arrow below them still clear of the bottom of the screen: the panel
    // ends at y 324 and the arrow bobs down to 335
    const VISIBLE_OPTIONS: usize = 5;

    // room for the narrowest names to sit in a panel 260 pixels wide
    const MIN_LABEL_WIDTH: f32 = 260.0 - 2.0 * (ICON_LIST_ROW_PADDING + MENU_PANEL_PADDING) - TILE_SIZE - ICON_LIST_ICON_GAP - 24.0;

    let labels: Vec<&str> = carts.iter().map(|cart| cart.name.as_str()).collect();
    // all names count for the width so the panel does not change while scrolling
    let widest = labels.iter().map(|label| text_width(ctx, label)).fold(MIN_LABEL_WIDTH, f32::max);
    let draw_row_icon = |i: usize, x: f32, y: f32, alpha: f32| {
        draw_icon(cart_icons.get(&carts[i].path).unwrap_or(placeholder), x, y, TILE_SIZE, alpha);
    };
    draw_icon_list(ctx, &labels, widest, selected_option, None, MENU_START_Y, VISIBLE_OPTIONS, draw_row_icon, animation_state, alpha);
}

/// The update screen: a title and the update's name, then either the options or a progress bar.
/// Without a name the options start right below the title; they scroll when they do not fit.
fn render_update(
    ctx: &DrawContext,
    title: &str,
    name: Option<&str>,
    options: &[String],
    selected_option: usize,
    progress: Option<f32>,
    animation_state: &AnimationState,
    alpha: f32,
) {
    const TITLE_Y: f32 = SCREEN_TITLE_Y;
    // clear of the title's underline
    const NAME_Y: f32 = 162.0;
    // from the last line of text to the progress bar
    const BAR_GAP: f32 = 30.0;
    const MENU_GAP: f32 = 18.0;
    const VISIBLE_OPTIONS: usize = 4;

    if alpha <= 0.0 {
        return;
    }

    draw_title(ctx, title, TITLE_Y, animation_state, alpha);
    if let Some(name) = name {
        let name = fit_text(ctx, name, SCREEN_WIDTH as f32 - 4.0 * PADDING);
        text_centered(ctx, &name, NAME_Y, with_alpha(TEXT_DIM_COLOR, alpha));
    }

    if let Some(progress) = progress {
        let width = SCREEN_WIDTH as f32 - 12.0 * PADDING;
        let bar_y = if name.is_some() { NAME_Y } else { TITLE_Y } + BAR_GAP;
        draw_progress_bar_at((SCREEN_WIDTH as f32 - width) / 2.0, bar_y, width, progress, animation_state, alpha);
        text_centered(ctx, &format!("{}%", (progress.clamp(0.0, 1.0) * 100.0).round()), bar_y + 32.0, with_alpha(TEXT_DIM_COLOR, alpha));
        return;
    }

    let menu_start_y = if name.is_some() { NAME_Y } else { TITLE_Y } + MENU_GAP;
    let items: Vec<MenuItem> = options.iter().map(|option| MenuItem::new(option)).collect();
    draw_menu(ctx, &items, selected_option, menu_start_y, VISIBLE_OPTIONS, animation_state, 0.0, alpha, true);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        // started by the launcher under gamescope
        Some(launcher::UI_ARG) => macroquad::Window::from_config(window_conf(), bios_main(args.get(2).map(std::path::PathBuf::from))),
        // gamescope's primary child for the session, reports gamescope's environment and exits
        Some(session::HOLD_ARG) => process::exit(args.get(2).map_or(1, |file| session::hold(file))),
        // run as root by pkexec to mount and unmount carts, see mount.rs
        Some(mount::HELPER_ARG) => process::exit(mount::helper_main(&args[2..])),
        // run the given cart and its DLC, or the bios which waits for one
        _ => process::exit(launcher::run(&args[1..])),
    }
}

/// `ignored_cart` is the cart that was just played; it is not started again until it is removed
async fn bios_main(ignored_cart: Option<std::path::PathBuf>) {
    let mut dialogs: Vec<Dialog> = Vec::new();
    let mut dialog_state = DialogState::None;
    let mut font = load_ttf_font_from_bytes(include_bytes!("../PressStart2P-Regular.ttf")).unwrap();
    font.set_filter(FilterMode::Nearest);
    let background = background::Background::new();
    let logo = Texture2D::from_file_with_format(include_bytes!("../logo.png"), Some(ImageFormat::Png));
    let placeholder = Texture2D::from_file_with_format(include_bytes!("../placeholder.png"), Some(ImageFormat::Png));
    let mut icon_cache: HashMap<String, Texture2D> = HashMap::new();
    let mut icon_queue: Vec<(String, String)> = Vec::new();
    let mut playtime_cache: PlaytimeCache = HashMap::new();
    let mut size_cache: SizeCache = HashMap::new();
    let mut scroll_offset = 0;

    let ctx : DrawContext = DrawContext {
        font: font,
    };

    // Initialize sound effects
    let sound_effects = SoundEffects::new().await;

    // Initialize gamepad support
    let mut gilrs = Gilrs::new().unwrap();
    let mut input_state = InputState::new();
    let mut animation_state = AnimationState::new();

    // Screen state
    const MAIN_MENU_OPTIONS: [&str; 3] = ["DATA", "PROFILES", "DISPLAY"];
    let mut current_screen = Screen::Launcher;
    let mut main_menu_selection: usize = 0;
    let mut display_menu_selection: usize = 0;
    let mut active_resolution: usize = load_resolution_setting();

    // profiles: the one in use is switched from the main menu, and managed on the profiles screen
    let mut profiles = Profiles::load();
    // the selected row, the first being the one to create a profile
    let mut profile_selection: usize = 0;
    let mut profile_dialog: Option<ProfileDialog> = None;
    let mut profile_editor = ProfileEditor::new();
    let mut picker_list: Vec<PickerItem> = Vec::new();
    let mut picker_selection: usize = 0;
    let mut picker_scroll: usize = 0;
    // how long ago the profile was switched from the main menu, and which way
    let mut profile_switched: f32 = PROFILE_NAME_FLASH_DURATION;
    let mut profile_switch_dir: f32 = 0.0;

    // Launcher screen state
    const LOGO_FADE_IN_DURATION: f64 = 0.5;
    // minimum time the logo is shown at startup before an inserted cart is started
    const LOGO_MIN_DISPLAY_DURATION: f64 = 3.0;
    // time on the launcher screen before prompting for a cart, and the prompt's blink period
    const INSERT_CART_PROMPT_DELAY: f64 = 20.0;
    const INSERT_CART_BLINK_PERIOD: f64 = 1.0;
    // after this long without input the logo starts bouncing around the screen
    const LOGO_BOUNCE_IDLE_DELAY: f64 = 60.0;
    const LOGO_BOUNCE_SPEED: f32 = 60.0; // pixels per second on each axis
    let logo_center_y = ((SCREEN_HEIGHT as f32 - logo.height()) / 2.0).round();
    let mut logo_alpha: f32 = 0.0;
    // seconds into the transition: 0.0 shows only the centered logo, the end the full main menu
    let mut menu_reveal: f32 = 0.0;
    let mut transition_to_menu = false;

    // Fade state
    let mut fade_start_time: Option<f64> = None;
    const FADE_DURATION: f64 = 1.0; // 1 second fade
    const FADE_LINGER_DURATION: f64 = 0.5; // 0.5 seconds to linger on black screen
    const STARTING_PULSE_PERIOD: f64 = 2.0; // one breath of the logo while a game starts

    // Watch for carts and system updates while the launcher, cart selection or update screen is shown
    let inserted_carts: Arc<Mutex<Vec<InsertedCart>>> = Arc::new(Mutex::new(Vec::new()));
    let available_updates: Arc<Mutex<Vec<std::path::PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
    let cart_watch = Arc::new(AtomicBool::new(true));
    {
        let inserted_carts = inserted_carts.clone();
        let available_updates = available_updates.clone();
        let cart_watch = cart_watch.clone();
        let mut ignored_cart = ignored_cart;
        let mut known_paths: Vec<std::path::PathBuf> = Vec::new();
        // cart details by path, so only newly inserted carts are read
        let mut known_details: HashMap<std::path::PathBuf, launcher::CartDetails> = HashMap::new();
        thread::spawn(move || loop {
            let mut paths = Vec::new();
            if cart_watch.load(Ordering::Relaxed) {
                let updates = update::find_updates();
                if let Ok(mut available) = available_updates.lock() {
                    *available = updates;
                }
                paths = launcher::find_carts();
                // the media of the cart that was just played counts as removed until it is actually removed
                if ignored_cart.as_ref().is_some_and(|ignored| paths.contains(ignored)) {
                    paths.clear();
                } else {
                    ignored_cart = None;
                }
            }
            // only read cart info when the carts change, which may be slow on optical media
            if paths != known_paths {
                known_details.retain(|path, _| paths.contains(path));
                let details: Vec<(std::path::PathBuf, launcher::CartDetails)> = paths.iter()
                    .map(|path| {
                        let details = known_details.entry(path.clone()).or_insert_with(|| launcher::cart_details(path));
                        (path.clone(), details.clone())
                    })
                    .collect();
                // DLC is played with its base game, or is a game of its own when it has its own Exec
                let games: Vec<InsertedCart> = launcher::launch_entries(&details).into_iter()
                    .map(|entry| {
                        let icon = entry.icon
                            .and_then(|bytes| Image::from_file_with_format(&bytes, None).ok())
                            .map(Arc::new);
                        let path = entry.carts.last().cloned().unwrap_or_default();
                        InsertedCart { path, carts: entry.carts, name: entry.name, icon }
                    })
                    .collect();
                known_paths = paths;
                if let Ok(mut inserted) = inserted_carts.lock() {
                    *inserted = games;
                }
            }
            thread::sleep(time::Duration::from_millis(250));
        });
    }
    // cart selection screen state; the list is kept while leaving so it can fade out
    let mut cart_selection: usize = 0;
    let mut cart_select_list: Vec<InsertedCart> = Vec::new();
    let mut cart_select_reveal: f32 = 0.0;
    let mut cart_select_leaving = false;
    let mut cart_chosen = false;
    let mut cart_icons: HashMap<std::path::PathBuf, Texture2D> = HashMap::new();

    // update screen state; like the cart selection it reveals with the logo moving up
    // the updates offered, and the one being installed
    let mut update_list: Vec<std::path::PathBuf> = Vec::new();
    let mut update_path = std::path::PathBuf::new();
    let mut update_selection: usize = 0;
    let mut update_reveal: f32 = 0.0;
    let mut update_leaving = false;
    let mut update_status: Option<Arc<Mutex<update::UpdateStatus>>> = None;

    // Create thread-safe storage media state
    let storage_state = Arc::new(Mutex::new(StorageMediaState::new()));

    // Initialize storage media list
    if let Ok(mut state) = storage_state.lock() {
        state.update_media();
    };

    // Spawn background thread for storage media detection
    let thread_storage_state = storage_state.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(time::Duration::from_secs(1));
            if let Ok(mut state) = thread_storage_state.lock() {
                state.update_media();
            }
        }
    });

    let mut memories = Vec::new();
    let mut selected_memory = 0;

    let copy_op_state = Arc::new(Mutex::new(CopyOperationState {
        progress: 0,
        running: false,
        should_clear_dialogs: false,
        error_message: None,
    }));


    let launcher_start_time = get_time();
    // reset whenever the launcher screen is entered again from the main menu
    let mut launcher_screen_time = launcher_start_time;
    let mut last_activity_time = launcher_start_time;
    // position and velocity of the bouncing logo while idle
    let mut logo_bounce: Option<(Vec2, Vec2)> = None;

    loop {
        clear_background(BLACK);
        let background_time = get_time() - launcher_start_time;
        if menu_reveal > 0.0 {
            background.draw(background_time, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
        }

        let mut action_dialog_id = String::new();
        // the active profile changed, so the save data shown is another profile's
        let mut profile_changed = false;
        profile_switched = (profile_switched + get_frame_time()).min(PROFILE_NAME_FLASH_DURATION);
        let mut action_option_value = String::new();

        // Update input state from both keyboard and controller
        input_state.update_keyboard();
        input_state.update_controller(&mut gilrs);

        // Update animations
        animation_state.update_shake(get_frame_time());
        animation_state.update_cursor_animation(get_frame_time());
        animation_state.update_dialog_transition(get_frame_time());
        animation_state.update_progress();
        animation_state.accent = background::Background::accent(background_time);

        cart_watch.store(matches!(current_screen, Screen::Launcher | Screen::CartSelect | Screen::Update), Ordering::Relaxed);

        // Update dialog state based on animation
        if animation_state.dialog_transition_time <= 0.0 {
            match dialog_state {
                DialogState::Opening => {
                    dialog_state = DialogState::Open;
                },
                DialogState::Closing => {
                    dialog_state = DialogState::None;
                    dialogs.clear();
                },
                _ => {}
            }
        }

        // Handle screen-specific rendering and input
        match current_screen {
            Screen::Launcher => {
                logo_alpha = ((get_time() - launcher_start_time) / LOGO_FADE_IN_DURATION).min(1.0) as f32;
                let carts = inserted_carts.lock().map(|carts| carts.clone()).unwrap_or_default();
                let cart_inserted = !carts.is_empty();
                let found_updates = available_updates.lock().map(|updates| updates.clone()).unwrap_or_default();

                // input, a cart or an update ends the bouncing logo; the press that ends it does nothing else
                let mut woken = false;
                if input_state.any() || cart_inserted || !found_updates.is_empty() {
                    woken = logo_bounce.take().is_some();
                    last_activity_time = get_time();
                }
                if logo_bounce.is_none() && get_time() - last_activity_time >= LOGO_BOUNCE_IDLE_DELAY {
                    logo_bounce = Some((
                        Vec2::new(LOGO_X, logo_center_y),
                        Vec2::new(LOGO_BOUNCE_SPEED, LOGO_BOUNCE_SPEED),
                    ));
                }

                if let Some((position, velocity)) = logo_bounce.as_mut() {
                    *position += *velocity * get_frame_time();
                    // bounce off the screen edges
                    let max = Vec2::new(SCREEN_WIDTH as f32 - logo.width(), SCREEN_HEIGHT as f32 - logo.height());
                    if position.x <= 0.0 {
                        velocity.x = velocity.x.abs();
                    } else if position.x >= max.x {
                        velocity.x = -velocity.x.abs();
                    }
                    if position.y <= 0.0 {
                        velocity.y = velocity.y.abs();
                    } else if position.y >= max.y {
                        velocity.y = -velocity.y.abs();
                    }
                    *position = position.clamp(Vec2::ZERO, max);
                    draw_logo(&logo, position.x, position.y, logo_alpha);
                } else {
                    draw_logo(&logo, LOGO_X, logo_center_y, logo_alpha);
                    render_profile_chip(&ctx, &profiles, profile_switched, profile_switch_dir, &animation_state, logo_alpha);
                }

                // left and right switch the profile games are played with
                let switch = input_state.left || input_state.right || input_state.prev || input_state.next;
                if switch && !woken && profiles.list.len() > 1 {
                    let count = profiles.list.len();
                    let forward = input_state.right || input_state.next;
                    let current = profiles.active_index();
                    let next = if forward { (current + 1) % count } else { (current + count - 1) % count };
                    let name = profiles.list[next].name.clone();
                    if let Err(e) = profile::set_active(&name) {
                        eprintln!("Failed to switch to profile {}: {}", name, e);
                    }
                    profiles.active = name;
                    profile_changed = true;
                    profile_switched = 0.0;
                    profile_switch_dir = if forward { 1.0 } else { -1.0 };
                    sound_effects.play_cursor_move();
                }

                // show the logo for a minimum time at startup before starting an inserted cart
                let logo_shown_long_enough = get_time() - launcher_start_time >= LOGO_MIN_DISPLAY_DURATION;
                if logo_shown_long_enough {
                    if !found_updates.is_empty() {
                        // updates are offered before any cart is started
                        update_list = found_updates;
                        update_selection = 0;
                        update_reveal = 0.0;
                        update_leaving = false;
                        update_status = None;
                        current_screen = Screen::Update;
                    } else if carts.len() == 1 {
                        if hand_over_cart(&carts[0]) {
                            sound_effects.play_select();
                            fade_start_time = Some(get_time());
                            current_screen = Screen::FadingOut;
                        }
                    } else if carts.len() > 1 {
                        // several games inserted, let the user pick one
                        cart_selection = 0;
                        cart_select_list = carts;
                        cart_select_reveal = 0.0;
                        cart_select_leaving = false;
                        cart_chosen = false;
                        cart_icons.clear();
                        current_screen = Screen::CartSelect;
                    }
                }

                let launcher_elapsed = get_time() - launcher_screen_time;
                if !cart_inserted && logo_bounce.is_none() && launcher_elapsed >= INSERT_CART_PROMPT_DELAY {
                    let blink_time = (launcher_elapsed - INSERT_CART_PROMPT_DELAY) % INSERT_CART_BLINK_PERIOD;
                    if blink_time < INSERT_CART_BLINK_PERIOD / 2.0 {
                        let text = "INSERT CART";
                        let text_width = measure_text(text, Some(&ctx.font), FONT_SIZE, 1.0).width;
                        let x = ((SCREEN_WIDTH as f32 - text_width) / 2.0).round();
                        text_with_alpha(&ctx, text, x, logo_center_y + logo.height() + 40.0, 1.0);
                    }
                }

                if !cart_inserted && !woken && (input_state.select || input_state.start) {
                    sound_effects.play_select();
                    transition_to_menu = true;
                    current_screen = Screen::MenuTransition;
                }
            },
            Screen::MenuTransition => {
                let step = get_frame_time();
                menu_reveal = if transition_to_menu { (menu_reveal + step).min(MENU_REVEAL_DURATION) } else { (menu_reveal - step).max(0.0) };
                let (logo_t, text_alpha) = menu_reveal_progress(menu_reveal);

                // black fading to the usual dimmed background
                draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32,
                    Color { a: 1.0 - logo_t * (1.0 - UI_BG_COLOR.a), ..UI_BG_COLOR });
                render_main_menu(&ctx, &MAIN_MENU_OPTIONS, main_menu_selection, &animation_state, text_alpha);
                render_profile_chip(&ctx, &profiles, profile_switched, profile_switch_dir, &animation_state, launcher_chip_alpha(logo_alpha, logo_t));
                let logo_y = logo_center_y + (LOGO_MENU_Y - logo_center_y) * logo_t;
                draw_logo(&logo, LOGO_X, logo_y, logo_alpha);

                if transition_to_menu && menu_reveal >= MENU_REVEAL_DURATION {
                    current_screen = Screen::MainMenu;
                } else if !transition_to_menu && menu_reveal <= 0.0 {
                    current_screen = Screen::Launcher;
                    launcher_screen_time = get_time();
                    last_activity_time = launcher_screen_time;
                }
            },
            Screen::CartSelect => {
                if !cart_select_leaving {
                    let carts = inserted_carts.lock().map(|carts| carts.clone()).unwrap_or_default();
                    if carts.is_empty() {
                        // the carts were removed, go back to the logo
                        cart_select_leaving = true;
                    } else {
                        cart_select_list = carts;
                    }
                }

                let step = get_frame_time();
                cart_select_reveal = if cart_select_leaving {
                    (cart_select_reveal - step).max(0.0)
                } else {
                    (cart_select_reveal + step).min(MENU_REVEAL_DURATION)
                };
                let (logo_t, text_alpha) = menu_reveal_progress(cart_select_reveal);

                cart_selection = cart_selection.min(cart_select_list.len().saturating_sub(1));
                for cart in &cart_select_list {
                    if let (Some(icon), false) = (&cart.icon, cart_icons.contains_key(&cart.path)) {
                        cart_icons.insert(cart.path.clone(), icon_texture(icon));
                    }
                }
                render_cart_select(&ctx, &cart_select_list, cart_selection, &cart_icons, &placeholder, &animation_state, text_alpha);
                render_profile_chip(&ctx, &profiles, profile_switched, profile_switch_dir, &animation_state, launcher_chip_alpha(logo_alpha, logo_t));
                let logo_y = logo_center_y + (LOGO_MENU_Y - logo_center_y) * logo_t;
                draw_logo(&logo, LOGO_X, logo_y, logo_alpha);

                if cart_select_leaving {
                    if cart_select_reveal <= 0.0 {
                        if cart_chosen {
                            fade_start_time = Some(get_time());
                            current_screen = Screen::FadingOut;
                        } else {
                            current_screen = Screen::Launcher;
                            launcher_screen_time = get_time();
                            last_activity_time = launcher_screen_time;
                        }
                    }
                } else if cart_select_reveal >= MENU_REVEAL_DURATION {
                    let count = cart_select_list.len();
                    // the selection stops at the ends of the list
                    if input_state.up && cart_selection > 0 {
                        cart_selection -= 1;
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    }
                    if input_state.down && cart_selection + 1 < count {
                        cart_selection += 1;
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    }
                    if (input_state.select || input_state.start) && hand_over_cart(&cart_select_list[cart_selection]) {
                        sound_effects.play_select();
                        cart_select_leaving = true;
                        cart_chosen = true;
                    }
                }
            },
            Screen::Update => {
                let status = update_status.as_ref().and_then(|status| status.lock().ok().map(|status| *status));
                if status.is_none() && !update_leaving {
                    let updates = available_updates.lock().map(|updates| updates.clone()).unwrap_or_default();
                    if updates.is_empty() {
                        // the updates were removed, go back to the logo
                        update_leaving = true;
                    } else {
                        update_list = updates;
                    }
                }

                let step = get_frame_time();
                update_reveal = if update_leaving {
                    (update_reveal - step).max(0.0)
                } else {
                    (update_reveal + step).min(MENU_REVEAL_DURATION)
                };
                let (logo_t, text_alpha) = menu_reveal_progress(update_reveal);

                // a single update is confirmed by name; with several, choosing one installs it
                let choosing = status.is_none() && update_list.len() > 1;
                if status.is_none() && update_list.len() == 1 {
                    update_path = update_list[0].clone();
                }
                let (title, options, progress): (&str, Vec<String>, Option<f32>) = match status {
                    None if choosing => (
                        "SYSTEM UPDATES AVAILABLE",
                        update_list.iter().map(|update| update::deployment_name(update)).chain(["CANCEL".to_string()]).collect(),
                        None,
                    ),
                    None => ("SYSTEM UPDATE AVAILABLE", vec!["UPDATE".to_string(), "CANCEL".to_string()], None),
                    Some(update::UpdateStatus::Running(percent)) => ("INSTALLING SYSTEM UPDATE", Vec::new(), Some(percent as f32 / 100.0)),
                    Some(update::UpdateStatus::Done) => ("UPDATE COMPLETE", vec!["RESTART".to_string()], None),
                    Some(update::UpdateStatus::Failed) => ("UPDATE FAILED", vec!["OK".to_string()], None),
                };
                update_selection = update_selection.min(options.len().saturating_sub(1));
                let name = (!choosing).then(|| update::deployment_name(&update_path));
                let progress = progress.map(|progress| animation_state.smooth_progress(progress, get_frame_time()));
                render_update(&ctx, title, name.as_deref(), &options, update_selection, progress, &animation_state, text_alpha);
                render_profile_chip(&ctx, &profiles, profile_switched, profile_switch_dir, &animation_state, launcher_chip_alpha(logo_alpha, logo_t));
                let logo_y = logo_center_y + (LOGO_MENU_Y - logo_center_y) * logo_t;
                draw_logo(&logo, LOGO_X, logo_y, logo_alpha);

                if update_leaving {
                    if update_reveal <= 0.0 {
                        current_screen = Screen::Launcher;
                        launcher_screen_time = get_time();
                        last_activity_time = launcher_screen_time;
                    }
                } else if update_reveal >= MENU_REVEAL_DURATION && !options.is_empty() {
                    // the selection stops at the ends of the list
                    if input_state.up && update_selection > 0 {
                        update_selection -= 1;
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    }
                    if input_state.down && update_selection + 1 < options.len() {
                        update_selection += 1;
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    }

                    // cancel is always the last option
                    let cancel = options.len() - 1;
                    let chosen = if input_state.select || input_state.start {
                        Some(update_selection)
                    } else if input_state.back && status.is_none() {
                        Some(cancel)
                    } else {
                        None
                    };
                    match (status, chosen) {
                        (None, Some(i)) if i != cancel => {
                            if choosing {
                                update_path = update_list[i].clone();
                            }
                            sound_effects.play_select();
                            update_status = Some(update::install(update_path.clone()));
                        },
                        (Some(update::UpdateStatus::Done), Some(_)) => {
                            sound_effects.play_select();
                            update::reboot();
                        },
                        (_, Some(_)) => {
                            // not offered again until they are removed, also after a failure
                            update::decline(&update_list);
                            sound_effects.play_back();
                            update_leaving = true;
                        },
                        (_, None) => {},
                    }
                }
            },
            Screen::FadingOut => {
                // During fade, only render, don't process input
                if let Some(start_time) = fade_start_time {
                    let elapsed = get_time() - start_time;
                    let fade_progress = (elapsed / FADE_DURATION).min(1.0) as f32;
                    draw_logo(&logo, LOGO_X, logo_center_y, logo_alpha * (1.0 - fade_progress));
                    // the game starts with this profile, so it stays until the logo is gone
                    render_profile_chip(&ctx, &profiles, profile_switched, profile_switch_dir, &animation_state, logo_alpha * (1.0 - fade_progress));

                    // once faded out and lingered, the logo breathes until the game shows a window
                    // and the launcher stops the bios
                    let starting = elapsed - FADE_DURATION - FADE_LINGER_DURATION;
                    if starting > 0.0 {
                        let alpha = 0.5 - 0.5 * (starting * std::f64::consts::TAU / STARTING_PULSE_PERIOD).cos();
                        draw_logo(&logo, LOGO_X, logo_center_y, alpha as f32);
                    }
                }
            },
            Screen::MainMenu => {
                draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, UI_BG_COLOR);
                render_main_menu(&ctx, &MAIN_MENU_OPTIONS, main_menu_selection, &animation_state, 1.0);
                draw_logo(&logo, LOGO_X, LOGO_MENU_Y, 1.0);

                // Handle main menu navigation
                if input_state.up {
                    if main_menu_selection == 0 {
                        main_menu_selection = MAIN_MENU_OPTIONS.len() - 1;
                    } else {
                        main_menu_selection = (main_menu_selection - 1) % MAIN_MENU_OPTIONS.len();
                    }
                    animation_state.trigger_transition();
                    sound_effects.play_cursor_move();
                }
                if input_state.down {
                    main_menu_selection = (main_menu_selection + 1) % MAIN_MENU_OPTIONS.len();
                    animation_state.trigger_transition();
                    sound_effects.play_cursor_move();
                }
                if input_state.select {
                    match main_menu_selection {
                        0 => {
                            current_screen = Screen::SaveData;
                            input_state.ui_focus = UIFocus::Grid;
                            sound_effects.play_select();
                        },
                        1 => {
                            current_screen = Screen::Profiles;
                            profile_selection = profile_row(profiles.active_index());
                            profile_dialog = None;
                            sound_effects.play_select();
                        },
                        2 => {
                            current_screen = Screen::Display;
                            display_menu_selection = active_resolution;
                            sound_effects.play_select();
                        },
                        _ => {}
                    }
                } else if input_state.back {
                    sound_effects.play_back();
                    transition_to_menu = false;
                    current_screen = Screen::MenuTransition;
                }
            },
            Screen::Display => {
                render_display_menu(&ctx, display_menu_selection, active_resolution, &animation_state);

                if input_state.up {
                    if display_menu_selection == 0 {
                        display_menu_selection = RESOLUTION_OPTIONS.len() - 1;
                    } else {
                        display_menu_selection -= 1;
                    }
                    animation_state.trigger_transition();
                    sound_effects.play_cursor_move();
                }
                if input_state.down {
                    display_menu_selection = (display_menu_selection + 1) % RESOLUTION_OPTIONS.len();
                    animation_state.trigger_transition();
                    sound_effects.play_cursor_move();
                }
                if input_state.select {
                    active_resolution = display_menu_selection;
                    save_resolution_setting(active_resolution);
                    sound_effects.play_select();
                }
                if input_state.back {
                    current_screen = Screen::MainMenu;
                    sound_effects.play_back();
                }
            },
            Screen::Profiles => {
                let count = profile_row_count(&profiles);
                profile_selection = profile_selection.min(count - 1);
                render_profiles(&ctx, &profiles, profile_selection, &animation_state);

                // what was chosen in the dialog, acted on once it is no longer borrowed
                let mut dialog_choice: Option<(ProfileDialogKind, String, usize)> = None;
                if let Some(dialog) = profile_dialog.as_mut() {
                    dialog.shown += get_frame_time();
                    let selected = row_profile(&profiles, profile_selection).expect("a dialog is only open on a profile's row");
                    render_profile_dialog(&ctx, dialog, selected, profiles.texture(selected), selected.name == profiles.active, &animation_state);

                    let count = dialog.options.len();
                    if input_state.up {
                        dialog.selection = (dialog.selection + count - 1) % count;
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    } else if input_state.down {
                        dialog.selection = (dialog.selection + 1) % count;
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    } else if input_state.select {
                        let option = &dialog.options[dialog.selection];
                        if option.disabled {
                            animation_state.trigger_dialog_shake();
                            sound_effects.play_reject();
                        } else {
                            dialog_choice = Some((dialog.kind, option.value.clone(), dialog.saves));
                        }
                    } else if input_state.back {
                        dialog_choice = Some((dialog.kind, "CANCEL".to_string(), dialog.saves));
                    }
                } else {
                    let moved = if input_state.up && profile_selection > 0 {
                        profile_selection -= 1;
                        true
                    } else if input_state.down && profile_selection + 1 < count {
                        profile_selection += 1;
                        true
                    } else {
                        false
                    };
                    if moved {
                        animation_state.trigger_transition();
                        sound_effects.play_cursor_move();
                    }

                    if input_state.select {
                        if profile_selection > 0 {
                            profile_dialog = Some(create_profile_dialog(&profiles, profile_selection - 1));
                        } else {
                            profile_editor = ProfileEditor::new();
                            current_screen = Screen::ProfileEdit;
                        }
                        sound_effects.play_select();
                    } else if input_state.back {
                        current_screen = Screen::MainMenu;
                        sound_effects.play_back();
                    }
                }

                if let Some((kind, choice, saves)) = dialog_choice {
                    let selected = row_profile(&profiles, profile_selection).expect("a dialog is only open on a profile's row").clone();
                    match (kind, choice.as_str()) {
                        (ProfileDialogKind::Main, "USE") => {
                            if let Err(e) = profile::set_active(&selected.name) {
                                eprintln!("Failed to switch to profile {}: {}", selected.name, e);
                            }
                            profiles.active = selected.name.clone();
                            profile_changed = true;
                            profile_dialog = None;
                            sound_effects.play_select();
                        },
                        (ProfileDialogKind::Main, "EDIT") => {
                            profile_editor = ProfileEditor::edit(&selected);
                            profile_dialog = None;
                            current_screen = Screen::ProfileEdit;
                            sound_effects.play_select();
                        },
                        (ProfileDialogKind::Main, "DELETE") => {
                            profile_dialog = Some(create_profile_delete_dialog(saves));
                            sound_effects.play_select();
                        },
                        (ProfileDialogKind::ConfirmDelete, "DELETE") => {
                            match profile::delete(&selected.name) {
                                Ok(()) => {
                                    profiles.reload();
                                    profile_changed = true;
                                    profile_dialog = None;
                                    sound_effects.play_back();
                                },
                                Err(e) => {
                                    eprintln!("Failed to delete profile {}: {}", selected.name, e);
                                    profile_dialog = Some(create_profile_error_dialog(format!("COULD NOT DELETE THE PROFILE: {}", e), saves));
                                    sound_effects.play_reject();
                                },
                            }
                        },
                        _ => {
                            // cancel, or ok after an error
                            profile_dialog = None;
                            sound_effects.play_back();
                        },
                    }
                }
            },
            Screen::ProfileEdit => {
                let icon = profile_editor.texture(&profiles, &icon_cache, &placeholder);
                render_profile_editor(&ctx, &profile_editor, icon, &animation_state);

                // characters are typed with the keyboard on screen; start finishes, and back leaves
                // without saving
                let mut typed: Vec<char> = Vec::new();
                let mut done = input_state.start;
                let mut delete = false;

                let editor = &mut profile_editor;
                let focus = editor.focus;
                match focus {
                    EditorFocus::Icon => {
                        if input_state.down {
                            editor.focus = EditorFocus::Key(editor.last_key.0, editor.last_key.1);
                            animation_state.trigger_transition();
                            sound_effects.play_cursor_move();
                        } else if input_state.select {
                            picker_list = picker_items();
                            for item in &picker_list {
                                if let PickerItem::Game(id, _) = item {
                                    if !icon_cache.contains_key(id) {
                                        let path = save::get_kazeta_data_dir().join("cache").join(id).join("icon.png");
                                        icon_queue.push((id.clone(), path.to_string_lossy().into_owned()));
                                    }
                                }
                            }
                            // starting at the icon the profile has
                            picker_selection = picker_list.iter().position(|item| match (item, &editor.icon) {
                                (PickerItem::Builtin(a), EditorIcon::Builtin(b)) => a == b,
                                (PickerItem::Game(a, _), EditorIcon::Game(b)) => a == b,
                                _ => false,
                            }).unwrap_or(0);
                            picker_scroll = (picker_selection / GRID_WIDTH).saturating_sub(GRID_HEIGHT - 1);
                            current_screen = Screen::IconPicker;
                            sound_effects.play_select();
                        }
                    },
                    EditorFocus::Key(row, col) => {
                        let (key, start, span) = keyboard_key(row, col);
                        let target = if input_state.left {
                            Some(EditorFocus::Key(row, keyboard_key(row, (start + KEYBOARD_COLUMNS - 1) % KEYBOARD_COLUMNS).1))
                        } else if input_state.right {
                            Some(EditorFocus::Key(row, keyboard_key(row, (start + span) % KEYBOARD_COLUMNS).1))
                        } else if input_state.up && row == 0 {
                            editor.last_key = (row, start);
                            Some(EditorFocus::Icon)
                        } else if input_state.up {
                            Some(EditorFocus::Key(row - 1, keyboard_key(row - 1, start).1))
                        } else if input_state.down && row + 1 < KEYBOARD_ROWS.len() {
                            Some(EditorFocus::Key(row + 1, keyboard_key(row + 1, start).1))
                        } else {
                            None
                        };
                        if let Some(target) = target {
                            editor.focus = target;
                            animation_state.trigger_transition();
                            sound_effects.play_cursor_move();
                        }
                        if input_state.select {
                            match key {
                                Key::Char(c) => typed.push(c),
                                Key::Delete => delete = true,
                                Key::Save => done = true,
                            }
                        }
                    },
                }

                for c in typed {
                    if editor.name.len() < profile::MAX_NAME_LEN {
                        editor.name.push(c);
                        editor.message = None;
                        sound_effects.play_select();
                    } else {
                        animation_state.trigger_dialog_shake();
                        sound_effects.play_reject();
                    }
                }
                if delete {
                    if editor.name.pop().is_some() {
                        editor.message = None;
                        sound_effects.play_back();
                    } else {
                        sound_effects.play_reject();
                    }
                }
                if input_state.back {
                    current_screen = Screen::Profiles;
                    sound_effects.play_back();
                }

                if done && current_screen == Screen::ProfileEdit {
                    let taken = profiles.list.iter()
                        .any(|p| Some(&p.name) != editor.current.as_ref() && profile::same_name(&p.name, &editor.name));
                    let problem = if editor.name.is_empty() {
                        Some("ENTER A NAME")
                    } else if taken {
                        Some("NAME ALREADY IN USE")
                    } else {
                        let icon = match &editor.icon {
                            EditorIcon::Builtin(i) => profile::IconChoice::Builtin(*i),
                            EditorIcon::Current => profile::IconChoice::Keep,
                            EditorIcon::Game(id) => profile::IconChoice::Image(save::get_kazeta_data_dir().join("cache").join(id).join("icon.png")),
                        };
                        match profile::save(editor.current.as_deref(), &editor.name, icon) {
                            Ok(saved) => {
                                profiles.reload();
                                profile_selection = profile_row(profiles.list.iter().position(|p| p.name == saved.name).unwrap_or(0));
                                current_screen = Screen::Profiles;
                                sound_effects.play_select();
                                None
                            },
                            Err(e) => {
                                eprintln!("Failed to save profile {}: {}", editor.name, e);
                                Some("COULD NOT SAVE")
                            },
                        }
                    };
                    if problem.is_some() {
                        editor.message = problem;
                        animation_state.trigger_dialog_shake();
                        sound_effects.play_reject();
                    }
                }
            },
            Screen::IconPicker => {
                render_icon_picker(&ctx, &picker_list, picker_selection, picker_scroll, &profiles, &icon_cache, &placeholder, &animation_state);

                let count = picker_list.len();
                let moved = if input_state.left && picker_selection > 0 {
                    picker_selection -= 1;
                    true
                } else if input_state.right && picker_selection + 1 < count {
                    picker_selection += 1;
                    true
                } else if input_state.up && picker_selection >= GRID_WIDTH {
                    picker_selection -= GRID_WIDTH;
                    true
                } else if input_state.down && picker_selection / GRID_WIDTH < (count - 1) / GRID_WIDTH {
                    // to the last icon when the row below is shorter
                    picker_selection = (picker_selection + GRID_WIDTH).min(count - 1);
                    true
                } else {
                    false
                };
                if moved {
                    // scrolled so the selection stays on screen
                    let row = picker_selection / GRID_WIDTH;
                    picker_scroll = picker_scroll.min(row).max((row + 1).saturating_sub(GRID_HEIGHT));
                    animation_state.trigger_transition();
                    sound_effects.play_cursor_move();
                }

                if input_state.select {
                    profile_editor.icon = match &picker_list[picker_selection] {
                        PickerItem::Builtin(i) => EditorIcon::Builtin(*i),
                        PickerItem::Game(id, _) => EditorIcon::Game(id.clone()),
                    };
                    current_screen = Screen::ProfileEdit;
                    sound_effects.play_select();
                } else if input_state.back {
                    current_screen = Screen::ProfileEdit;
                    sound_effects.play_back();
                }
            },
            Screen::SaveData => {
                // Check if memories need to be refreshed due to storage media changes
                if let Ok(mut state) = storage_state.lock() {
                    if state.needs_memory_refresh {
                        if !state.media.is_empty() {
                            memories = load_memories(&state.media[state.selected], &mut icon_cache, &mut icon_queue).await;
                        } else {
                            memories = Vec::new();
                        }
                        state.needs_memory_refresh = false;

                        // Piggy backing on the lock we already have
                        update_dialog_options_disabled_state(&mut dialogs, &state.media);
                    }
                }

                match dialog_state {
                    DialogState::None => {
                        render_data_view(&ctx, selected_memory, &memories, &icon_cache, &storage_state, &placeholder, scroll_offset, &mut input_state, &mut animation_state, &mut playtime_cache, &mut size_cache, false, &profiles.active().name);

                        // Handle back navigation
                        if input_state.back {
                           current_screen = Screen::MainMenu;
                           sound_effects.play_back();
                        }

                        // Handle storage media switching with tab/bumpers regardless of focus
                        if input_state.cycle || input_state.next || input_state.prev {
                            if let Ok(mut state) = storage_state.lock() {
                                if input_state.cycle {
                                    if state.media.len() > 1 {
                                        // Cycle wraps around
                                        state.selected = (state.selected + 1) % state.media.len();
                                        memories = load_memories(&state.media[state.selected], &mut icon_cache, &mut icon_queue).await;
                                        scroll_offset = 0;
                                        sound_effects.play_select();
                                    }
                                } else if input_state.next {
                                    // Next stops at end
                                    if state.selected < state.media.len() - 1 {
                                        state.selected += 1;
                                        memories = load_memories(&state.media[state.selected], &mut icon_cache, &mut icon_queue).await;
                                        scroll_offset = 0;
                                        sound_effects.play_select();
                                    } else {
                                        animation_state.trigger_shake(false); // Shake right arrow when can't go next
                                        sound_effects.play_reject();
                                    }
                                } else if input_state.prev {
                                    // Prev stops at beginning
                                    if state.selected > 0 {
                                        state.selected -= 1;
                                        memories = load_memories(&state.media[state.selected], &mut icon_cache, &mut icon_queue).await;
                                        scroll_offset = 0;
                                        sound_effects.play_select();
                                    } else {
                                        animation_state.trigger_shake(true); // Shake left arrow when can't go prev
                                        sound_effects.play_reject();
                                    }
                                }
                            }
                        }

                        match input_state.ui_focus {
                            UIFocus::Grid => {
                                if input_state.select {
                                    let memory_index = get_memory_index(selected_memory, scroll_offset);
                                    if let Some(_) = memories.get(memory_index) {
                                        let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                                        animation_state.trigger_dialog_transition(grid_pos, dialog_pos);
                                        dialogs.push(create_main_dialog(&storage_state));
                                        dialog_state = DialogState::Opening;
                                        sound_effects.play_select();
                                    }
                                }
                                if input_state.right && selected_memory < GRID_WIDTH * GRID_HEIGHT - 1 {
                                    selected_memory += 1;
                                    animation_state.trigger_transition();
                                    sound_effects.play_cursor_move();
                                }
                                if input_state.left && selected_memory >= 1 {
                                    selected_memory -= 1;
                                    animation_state.trigger_transition();
                                    sound_effects.play_cursor_move();
                                }
                                if input_state.down {
                                    if selected_memory < GRID_WIDTH * GRID_HEIGHT - GRID_WIDTH {
                                        selected_memory += GRID_WIDTH;
                                        animation_state.trigger_transition();
                                        sound_effects.play_cursor_move();
                                    } else {
                                        // Check if there are any saves in the next row
                                        let next_row_start = get_memory_index(GRID_WIDTH * GRID_HEIGHT, scroll_offset);
                                        if next_row_start < memories.len() {
                                            scroll_offset += 1;
                                            animation_state.trigger_transition();
                                            sound_effects.play_cursor_move();
                                        }
                                    }
                                }
                                if input_state.up {
                                    if selected_memory >= GRID_WIDTH {
                                        selected_memory -= GRID_WIDTH;
                                        animation_state.trigger_transition();
                                        sound_effects.play_cursor_move();
                                    } else if scroll_offset > 0 {
                                        scroll_offset -= 1;
                                        animation_state.trigger_transition();
                                        sound_effects.play_cursor_move();
                                    } else {
                                        // Allow moving to storage navigation from leftmost or rightmost column
                                        if selected_memory % GRID_WIDTH == 0 {
                                            input_state.ui_focus = UIFocus::StorageLeft;
                                            animation_state.trigger_transition();
                                            sound_effects.play_cursor_move();
                                        } else if selected_memory % GRID_WIDTH == GRID_WIDTH - 1 {
                                            input_state.ui_focus = UIFocus::StorageRight;
                                            animation_state.trigger_transition();
                                            sound_effects.play_cursor_move();
                                        }
                                    }
                                }
                            },
                            UIFocus::StorageLeft => {
                                if input_state.right {
                                    input_state.ui_focus = UIFocus::StorageRight;
                                    animation_state.trigger_transition();
                                    sound_effects.play_cursor_move();
                                }
                                if input_state.down {
                                    input_state.ui_focus = UIFocus::Grid;
                                    selected_memory = 0; // Move to leftmost grid position
                                    animation_state.trigger_transition();
                                    sound_effects.play_cursor_move();
                                }
                                if input_state.select {
                                    if let Ok(mut state) = storage_state.lock() {
                                        if state.selected > 0 {
                                            state.selected -= 1;
                                            memories = load_memories(&state.media[state.selected], &mut icon_cache, &mut icon_queue).await;
                                            scroll_offset = 0;
                                            sound_effects.play_select();
                                        } else {
                                            animation_state.trigger_shake(true);
                                            sound_effects.play_reject();
                                        }
                                    }
                                }
                            },
                            UIFocus::StorageRight => {
                                if input_state.left {
                                    input_state.ui_focus = UIFocus::StorageLeft;
                                    animation_state.trigger_transition();
                                    sound_effects.play_cursor_move();
                                }
                                if input_state.down {
                                    input_state.ui_focus = UIFocus::Grid;
                                    selected_memory = GRID_WIDTH - 1; // Move to rightmost grid position
                                    animation_state.trigger_transition();
                                    sound_effects.play_cursor_move();
                                }
                                if input_state.select {
                                    if let Ok(mut state) = storage_state.lock() {
                                        if state.selected < state.media.len() - 1 {
                                            state.selected += 1;
                                            memories = load_memories(&state.media[state.selected], &mut icon_cache, &mut icon_queue).await;
                                            scroll_offset = 0;
                                            sound_effects.play_select();
                                        } else {
                                            animation_state.trigger_shake(false);
                                            sound_effects.play_reject();
                                        }
                                    }
                                }
                            },
                        }
                    },
                    DialogState::Opening | DialogState::Closing => {
                        // render the grid and the icon flying between it and the card, while the screen dims
                        render_data_view(&ctx, selected_memory, &memories, &icon_cache, &storage_state, &placeholder, scroll_offset, &mut input_state, &mut animation_state, &mut playtime_cache, &mut size_cache, true, &profiles.active().name);
                        let t = animation_state.dialog_transition_progress;
                        let dim = if dialog_state == DialogState::Opening { t } else { 1.0 - t };
                        draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, with_alpha(DIALOG_DIM_COLOR, dim));
                        let memory_index = get_memory_index(selected_memory, scroll_offset);
                        if let Some(mem) = memories.get(memory_index) {
                            let icon = icon_cache.get(&mem.id).unwrap_or(&placeholder);
                            let icon_pos = animation_state.get_dialog_transition_pos();
                            draw_icon(icon, icon_pos.x, icon_pos.y, TILE_SIZE, 1.0);
                        }
                    },
                    DialogState::Open => {
                        // the card over the dimmed grid
                        render_data_view(&ctx, selected_memory, &memories, &icon_cache, &storage_state, &placeholder, scroll_offset, &mut input_state, &mut animation_state, &mut playtime_cache, &mut size_cache, true, &profiles.active().name);
                        if let Ok(state) = copy_op_state.lock() {
                            if state.running {
                                animation_state.smooth_progress(state.progress as f32 / 100.0, get_frame_time());
                            }
                        }
                        if let Some(dialog) = dialogs.last_mut() {
                            render_dialog(&ctx, dialog, &memories, selected_memory, &icon_cache, &copy_op_state, &placeholder, scroll_offset, &animation_state, &mut playtime_cache, &mut size_cache);

                            let mut selection: i32 = dialog.selection as i32 + dialog.options.len() as i32;
                            if input_state.up {
                                selection -= 1;
                                animation_state.trigger_transition();
                                sound_effects.play_cursor_move();
                            }

                            if input_state.down {
                                selection += 1;
                                animation_state.trigger_transition();
                                sound_effects.play_cursor_move();
                            }

                            let mut cancel = false;
                            if input_state.back {
                                cancel = true;
                            }

                            let next_selection = selection as usize % dialog.options.len();
                            if next_selection != dialog.selection {
                                // Store the new selection to apply after we're done with the immutable borrow
                                let new_selection = next_selection;
                                dialog.selection = new_selection;
                            } else {
                                // We need to handle the select input
                                if input_state.select {
                                    let selected_option = &dialog.options[dialog.selection];
                                    if !selected_option.disabled {
                                        action_dialog_id = dialog.id.clone();
                                        action_option_value = selected_option.value.clone();

                                        if selected_option.value == "CANCEL" || selected_option.value == "OK" {
                                            cancel = true;
                                        } else {
                                            sound_effects.play_select();
                                        }
                                    } else {
                                        animation_state.trigger_dialog_shake();
                                        sound_effects.play_reject();
                                    }
                                }
                            }

                            if cancel {
                                let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                                animation_state.trigger_dialog_transition(dialog_pos, grid_pos);
                                dialog_state = DialogState::Closing;
                                sound_effects.play_back();
                            }
                        }
                    },
                }
            },
        }

        // Handle dialog actions
        match (action_dialog_id.as_str(), action_option_value.as_str()) {
            ("main", "COPY") => {
                dialogs.push(create_copy_storage_dialog(&storage_state));
            },
            ("main", "DELETE") => {
                dialogs.push(create_confirm_delete_dialog());
            },
            ("main", "CANCEL") => {
                let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                animation_state.trigger_dialog_transition(dialog_pos, grid_pos);
                dialog_state = DialogState::Closing;
                sound_effects.play_back();
            },
            ("confirm_delete", "DELETE") => {
                if let Ok(mut state) = storage_state.lock() {
                    let memory_index = get_memory_index(selected_memory, scroll_offset);
                    if let Some(mem) = memories.get(memory_index) {
                        if let Err(e) = save::delete_save(&mem.id, &state.media[state.selected].id) {
                            dialogs.push(create_error_dialog(format!("ERROR: {}", e)));
                        } else {
                            state.needs_memory_refresh = true;
                            dialog_state = DialogState::None;
                            dialogs.clear();
                            sound_effects.play_back();
                        }
                    }
                }
            },
            ("confirm_delete", "CANCEL") => {
                let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                animation_state.trigger_dialog_transition(dialog_pos, grid_pos);
                dialog_state = DialogState::Closing;
                sound_effects.play_back();
            },
            ("copy_storage_select", target_id) if target_id != "CANCEL" => {
                let memory_index = get_memory_index(selected_memory, scroll_offset);
                let mem = memories[memory_index].clone();
                let target_id = target_id.to_string();
                if let Ok(state) = storage_state.lock() {
                    let to_media = StorageMedia { id: target_id, free: 0 };

                    // Check if save already exists
                    if check_save_exists(&mem, &to_media, &mut icon_cache, &mut icon_queue).await {
                        dialogs.push(create_save_exists_dialog());
                    } else {
                        let thread_state = copy_op_state.clone();
                        let from_media = state.media[state.selected].clone();
                        thread::spawn(move || {
                            copy_memory(&mem, &from_media, &to_media, thread_state);
                        });
                    }
                }
            },
            ("copy_storage_select", "CANCEL") => {
                let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                animation_state.trigger_dialog_transition(dialog_pos, grid_pos);
                dialog_state = DialogState::Closing;
                sound_effects.play_back();
            },
            ("save_exists", "OK") => {
                let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                animation_state.trigger_dialog_transition(dialog_pos, grid_pos);
                dialog_state = DialogState::Closing;
                sound_effects.play_back();
            },
            ("error", "OK") => {
                let (grid_pos, dialog_pos) = calculate_icon_transition_positions(selected_memory);
                animation_state.trigger_dialog_transition(dialog_pos, grid_pos);
                dialog_state = DialogState::Closing;
                sound_effects.play_back();
            },
            _ => {}
        }

        if profile_changed {
            // the save data on internal storage is now another profile's
            playtime_cache.clear();
            size_cache.clear();
            selected_memory = 0;
            scroll_offset = 0;
            if let Ok(mut state) = storage_state.lock() {
                state.needs_memory_refresh = true;
            }
        }

        if !icon_queue.is_empty() {
            let (cart_id, icon_path) = icon_queue.remove(0);
            let texture_future = load_texture(&icon_path);
            let texture_result = panic::catch_unwind(|| {
                futures::executor::block_on(texture_future)
            });

            if let Ok(Ok(texture)) = texture_result {
                sharpen_icon(&texture);
                icon_cache.insert(cart_id.clone(), texture);
            }
        }

        // Display any copy operation errors
        if let Ok(mut copy_state) = copy_op_state.lock() {
            if let Some(error_msg) = copy_state.error_message.take() {
                dialogs.push(create_error_dialog(error_msg));
                dialog_state = DialogState::Opening;
            }
            if copy_state.should_clear_dialogs {
                dialog_state = DialogState::Closing;
                copy_state.should_clear_dialogs = false;
            }
        }

        next_frame().await
    }
}
