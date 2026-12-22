//! The Kazeta installer, run from the install medium: installs Kazeta on a disk with frzr, in the same
//! steps as the installer script it replaces, and with the look and controls of the Kazeta bios, so it
//! can be used with a keyboard or a gamepad.
//!
//! Like the bios, it runs in gamescope in a 640 by 360 window, which gamescope scales to the display.
//!
//! `--dry-run` goes through every step without changing anything, with made up disks, in a larger
//! window that can be resized: the 640 by 360 screen is scaled up by whole steps to fit it.

use std::path::PathBuf;
use std::process;
use std::sync::{Arc, Mutex};

use gilrs::Gilrs;
use kazeta_ui::background::Background;
use kazeta_ui::*;
use macroquad::prelude::*;

mod system;
use system::{Disk, DryRun, InstallStatus, System, MIN_DISK_SIZE_GB, OS_NAME};

const USAGE: &str = "\
Usage: kazeta-installer [OPTIONS]

Installs Kazeta, from the system image (*.img.tar.xz) in the current directory.

Options:
  --image PATH         Install this system image instead
  --dry-run            Go through the install without changing anything, with made up disks
  --list-disks         Print the disks that would be offered to install to, and exit
  -h, --help           Show this help

Dry run options:
  --disks N            Pretend there are N disks, 0 to 7 (4 without it)
  --fail-bootstrap     Pretend preparing the disk fails
  --fail-install       Pretend installing the system image fails
  --no-image           Pretend there is no system image
";

struct Args {
    dry_run: Option<DryRun>,
    image: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args { dry_run: None, image: None };
    let mut dry_run = DryRun::default();
    let mut dry_run_options = false;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--dry-run" => args.dry_run = Some(DryRun::default()),
            "--image" => args.image = Some(iter.next().ok_or("--image needs a path")?.into()),
            "--disks" => {
                let count = iter.next().and_then(|count| count.parse().ok()).ok_or("--disks needs a number")?;
                dry_run.disks = Some(count);
                dry_run_options = true;
            }
            "--fail-bootstrap" => {
                dry_run.fail_bootstrap = true;
                dry_run_options = true;
            }
            "--fail-install" => {
                dry_run.fail_install = true;
                dry_run_options = true;
            }
            "--no-image" => {
                dry_run.no_image = true;
                dry_run_options = true;
            }
            "--list-disks" => {
                for disk in System::new(None).find_disks() {
                    let notes: Vec<&str> = [
                        (disk.too_small(), "too small"),
                        (disk.external, "external"),
                        (disk.installed, "has an installation"),
                    ].iter().filter(|(applies, _)| *applies).map(|(_, note)| *note).collect();
                    println!("{}{}", disk.label(), if notes.is_empty() { String::new() } else { format!(" ({})", notes.join(", ")) });
                }
                process::exit(0);
            }
            // not in the usage: the installer starts itself with this, see System::install
            system::REBOOT_WHEN_UNPLUGGED => {
                let device = iter.next().ok_or("--reboot-when-unplugged needs a device")?;
                eprintln!("Cannot reboot when {} is unplugged: {}", device, system::reboot_when_unplugged(&device));
                process::exit(1);
            }
            "-h" | "--help" => {
                print!("{}", USAGE);
                process::exit(0);
            }
            other => return Err(format!("Unknown argument {}", other)),
        }
    }
    match &mut args.dry_run {
        Some(options) => *options = dry_run,
        None if dry_run_options => return Err("--disks, --fail-bootstrap, --fail-install and --no-image need --dry-run".to_string()),
        None => {}
    }
    Ok(args)
}

fn window_conf(dry_run: bool) -> Conf {
    // gamescope scales the window to the display; a dry run is shown twice as large on a desktop
    let scale = if dry_run { 2 } else { 1 };
    Conf {
        window_title: "Kazeta Installer".to_owned(),
        window_width: SCREEN_WIDTH * scale,
        window_height: SCREEN_HEIGHT * scale,
        high_dpi: false,
        fullscreen: false,
        window_resizable: dry_run,
        ..Default::default()
    }
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{}\n\n{}", e, USAGE);
            process::exit(2);
        }
    };

    let dry_run = args.dry_run.is_some();
    if !dry_run && !system::is_root() {
        eprintln!("kazeta-installer must be run as root (or with --dry-run)");
        process::exit(1);
    }

    macroquad::Window::from_config(window_conf(dry_run), installer_main(args));
}

/// What can be chosen on a screen
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    /// install to the disk at this index in the list
    Disk(usize),
    DifferentDisk,
    InstallAnyway,
    Erase,
    Repair,
    /// erase the disk, after a warning, rather than repair the installation on it
    CleanInstall,
    /// cancel the install and power off
    Cancel,
    /// look again for what was missing: the system image or a disk
    Retry,
    Reboot,
    PowerOff,
    /// show the install log, see Step::Log
    ViewLog,
    /// back from the install log to the screen it was viewed from
    CloseLog,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    SelectDisk,
    NoDisk,
    NoImage,
    TooSmall,
    External,
    ConfirmErase,
    RepairOrClean,
    Installing,
    BootstrapFailed,
    /// installed; `unplug_reboots` when unplugging the install medium reboots
    Finished { unplug_reboots: bool },
    InstallFailed,
    /// the install log, viewed from a screen saying something went wrong
    Log,
    /// waiting for the system to go down; `reboot` when restarting
    ShuttingDown { reboot: bool },
}

/// A line of text in a screen's message, or a gap between paragraphs when empty
struct Line {
    text: String,
    color: Color,
}

impl Line {
    fn text(text: impl Into<String>) -> Self {
        Line { text: text.into(), color: WHITE }
    }

    fn dim(text: impl Into<String>) -> Self {
        Line { text: text.into(), color: TEXT_DIM_COLOR }
    }

    fn gap() -> Self {
        Line { text: String::new(), color: WHITE }
    }
}

/// What a step shows: a title, a message and the options to choose from
struct Screen {
    title: String,
    lines: Vec<Line>,
    options: Vec<(String, Action)>,
    /// the option selected at first, the safe choice where there is one
    default: usize,
    /// the message is lines of a log, kept as they are and aligned left
    log: bool,
    /// the message scrolls, and there is more of it above or below
    more_above: bool,
    more_below: bool,
}

impl Screen {
    fn new(title: &str, lines: Vec<Line>) -> Self {
        Screen { title: title.to_string(), lines, options: Vec::new(), default: 0, log: false, more_above: false, more_below: false }
    }

    fn options(mut self, options: &[(&str, Action)]) -> Self {
        self.options = options.iter().map(|(label, action)| (label.to_string(), *action)).collect();
        self
    }
}

struct Installer {
    system: System,
    /// the system image given on the command line, if any
    given_image: Option<PathBuf>,
    /// the system image to install
    image: Option<PathBuf>,
    disks: Vec<Disk>,
    /// the disk being installed to
    disk: Option<Disk>,
    step: Step,
    /// seconds since the step was entered
    step_time: f32,
    selection: usize,
    status: Option<Arc<Mutex<InstallStatus>>>,
    /// the install log while it is viewed, broken into lines that fit, and the first line shown
    log: Vec<String>,
    log_scroll: usize,
    /// the screen the log was viewed from, and what was selected there, to go back to
    log_from: (Step, usize),
    /// set when the installer is done, with the exit code
    exit: Option<i32>,
}

impl Installer {
    fn new(system: System, given_image: Option<PathBuf>) -> Self {
        let mut installer = Installer {
            system,
            given_image,
            image: None,
            disks: Vec::new(),
            disk: None,
            step: Step::SelectDisk,
            step_time: 0.0,
            selection: 0,
            status: None,
            log: Vec::new(),
            log_scroll: 0,
            log_from: (Step::SelectDisk, 0),
            exit: None,
        };
        installer.find_image();
        installer
    }

    /// Find the system image, then offer the disks to install it to
    fn find_image(&mut self) {
        self.image = self.system.find_image(self.given_image.as_deref());
        if self.image.is_some() {
            self.select_disk();
        } else {
            self.go(Step::NoImage);
        }
    }

    fn go(&mut self, step: Step) {
        self.step = step;
        self.step_time = 0.0;
        self.selection = self.screen().default;
    }

    /// Offer the disks to install to; a single disk is taken without asking
    fn select_disk(&mut self) {
        self.disks = self.system.find_disks();
        match self.disks.len() {
            0 => self.go(Step::NoDisk),
            1 => self.choose_disk(0),
            _ => self.go(Step::SelectDisk),
        }
    }

    fn choose_disk(&mut self, index: usize) {
        let Some(disk) = self.disks.get(index).cloned() else {
            return;
        };
        let step = if disk.too_small() {
            Step::TooSmall
        } else if disk.external {
            Step::External
        } else {
            Self::install_step(&disk)
        };
        self.disk = Some(disk);
        self.go(step);
    }

    /// The step that asks how to install to `disk`: whether to repair the installation on it, or to
    /// erase it
    fn install_step(disk: &Disk) -> Step {
        if disk.installed { Step::RepairOrClean } else { Step::ConfirmErase }
    }

    /// Whether there are other disks to choose from than the one chosen
    fn other_disks(&self) -> bool {
        self.disks.len() > 1
    }

    /// The options of a screen about the chosen disk: `first`, then choosing a different disk when
    /// there is one, then `last`
    fn disk_options(&self, first: &[(&str, Action)], last: &[(&str, Action)]) -> Vec<(String, Action)> {
        let mut options: Vec<(&str, Action)> = first.to_vec();
        if self.other_disks() {
            options.push(("SELECT A DIFFERENT DISK", Action::DifferentDisk));
        }
        options.extend_from_slice(last);
        options.into_iter().map(|(label, action)| (label.to_string(), action)).collect()
    }

    fn begin_install(&mut self, repair: bool) {
        let (Some(disk), Some(image)) = (&self.disk, &self.image) else {
            return;
        };
        self.status = Some(self.system.install(disk, image, repair));
        self.go(Step::Installing);
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Disk(index) => self.choose_disk(index),
            Action::DifferentDisk => self.select_disk(),
            Action::InstallAnyway => {
                if let Some(disk) = &self.disk {
                    let step = Self::install_step(disk);
                    self.go(step);
                }
            }
            Action::Erase => self.begin_install(false),
            Action::Repair => self.begin_install(true),
            Action::CleanInstall => self.go(Step::ConfirmErase),
            Action::Retry if self.step == Step::NoImage => self.find_image(),
            Action::Retry => self.select_disk(),
            Action::Reboot => self.shut_down(true),
            Action::Cancel | Action::PowerOff => self.shut_down(false),
            Action::ViewLog => {
                self.log = self.system.read_log(LOG_MAX_LINES).iter()
                    .flat_map(|line| break_line(line, LOG_LINE_CHARS))
                    .collect();
                if self.log.is_empty() {
                    self.log.push("The log is empty.".to_string());
                }
                // the end of the log, where it tells what went wrong
                self.log_scroll = self.log.len().saturating_sub(LOG_VISIBLE_LINES);
                self.log_from = (self.step, self.selection);
                self.go(Step::Log);
            }
            Action::CloseLog => {
                let (step, selection) = self.log_from;
                self.go(step);
                self.selection = selection;
            }
        }
    }

    /// Reboot, or power off; a dry run only pretends to, and ends once it has shown it
    fn shut_down(&mut self, reboot: bool) {
        let done = if reboot { self.system.reboot() } else { self.system.power_off() };
        if done {
            self.go(Step::ShuttingDown { reboot });
        } else {
            // leave it to the command prompt the installer was started from
            self.exit = Some(1);
        }
    }

    /// Follow the install running in the background
    fn update(&mut self, delta: f32) {
        // how long a dry run shows that it would reboot or power off
        const DRY_RUN_SHUT_DOWN_DURATION: f32 = 2.0;
        self.step_time += delta;
        if matches!(self.step, Step::ShuttingDown { .. }) && self.system.is_dry_run() && self.step_time >= DRY_RUN_SHUT_DOWN_DURATION {
            self.exit = Some(0);
        }
        if self.step != Step::Installing {
            return;
        }
        let status = self.install_status();
        match status {
            Some(InstallStatus::Done { unplug_reboots }) => self.go(Step::Finished { unplug_reboots }),
            Some(InstallStatus::InstallFailed) => self.go(Step::InstallFailed),
            Some(InstallStatus::BootstrapFailed) => self.go(Step::BootstrapFailed),
            _ => {}
        }
    }

    fn install_status(&self) -> Option<InstallStatus> {
        self.status.as_ref().and_then(|status| status.lock().ok().map(|status| *status))
    }

    fn disk_label(&self) -> String {
        self.disk.as_ref().map(Disk::label).unwrap_or_default()
    }

    fn screen(&self) -> Screen {
        let disk = self.disk_label();
        match self.step {
            Step::SelectDisk => {
                let mut screen = Screen::new("SELECT DISK", vec![Line::text(format!("Which disk should {} be installed on?", OS_NAME))]);
                screen.options = self.disks.iter().enumerate()
                    .map(|(i, disk)| (disk.label(), Action::Disk(i)))
                    .collect();
                screen
            }
            Step::NoDisk => Screen::new("NO DISK FOUND", vec![
                Line::text("Could not find a disk to install to."),
                Line::gap(),
                Line::text(format!("Connect a disk of at least {} GB and retry.", MIN_DISK_SIZE_GB)),
            ]).options(&[
                ("RETRY", Action::Retry),
                ("POWER OFF", Action::PowerOff),
            ]),
            Step::NoImage => Screen::new("NO SYSTEM IMAGE", vec![
                Line::text(format!("Could not find the {} system image on the install medium.", OS_NAME)),
            ]).options(&[
                ("RETRY", Action::Retry),
                ("POWER OFF", Action::PowerOff),
            ]),
            Step::TooSmall => {
                let mut lines = vec![
                    Line::dim(disk),
                    Line::gap(),
                    Line::text(format!("This disk is too small. {} requires at least {} GB.", OS_NAME, MIN_DISK_SIZE_GB)),
                ];
                if self.other_disks() {
                    Screen::new("DISK TOO SMALL", lines)
                        .options(&[("SELECT A DIFFERENT DISK", Action::DifferentDisk), ("CANCEL AND POWER OFF", Action::Cancel)])
                } else {
                    // nothing else to choose: another disk has to be connected first
                    lines.push(Line::text(format!("Connect a disk of at least {} GB and retry.", MIN_DISK_SIZE_GB)));
                    Screen::new("DISK TOO SMALL", lines)
                        .options(&[("RETRY", Action::DifferentDisk), ("CANCEL AND POWER OFF", Action::Cancel)])
                }
            }
            Step::External => {
                let mut screen = Screen::new("EXTERNAL DISK", vec![
                    Line::dim(disk),
                    Line::gap(),
                    Line::text(format!(
                        "This appears to be an external disk. Installing {} to an external disk is not officially supported \
                         and may result in poor performance and permanent damage to the disk.", OS_NAME)),
                ]);
                screen.options = self.disk_options(&[("INSTALL ANYWAY", Action::InstallAnyway)], &[("CANCEL AND POWER OFF", Action::Cancel)]);
                // the safe choice
                screen.default = 1;
                screen
            }
            Step::RepairOrClean => {
                let mut screen = Screen::new("EXISTING INSTALLATION", vec![
                    Line::dim(disk),
                    Line::gap(),
                    Line::text("This disk already has a system installed."),
                    Line::text("\"Repair or upgrade\" reinstalls the system, keeping user data."),
                    Line::text("\"Clean install\" erases the whole disk before installing."),
                ]);
                screen.options = self.disk_options(
                    &[("REPAIR OR UPGRADE", Action::Repair), ("CLEAN INSTALL", Action::CleanInstall)],
                    &[("CANCEL AND POWER OFF", Action::Cancel)],
                );
                screen
            }
            Step::ConfirmErase => {
                let mut screen = Screen::new("ERASE DISK", vec![
                    Line::dim(disk),
                    Line::gap(),
                    Line::text(format!("{} will be installed and all data on this disk will be lost.", OS_NAME)),
                ]);
                screen.options = self.disk_options(&[("ERASE DISK AND INSTALL", Action::Erase)], &[("CANCEL AND POWER OFF", Action::Cancel)]);
                // the safe choice
                screen.default = 1;
                screen
            }
            Step::Installing => match self.install_status() {
                Some(InstallStatus::Installing(_)) => {
                    let name = self.image.as_deref().map(system::deployment_name).unwrap_or_default();
                    Screen::new(&format!("INSTALLING {}", OS_NAME), vec![Line::dim(name)])
                }
                _ => {
                    // breathes, so it is clear the installer is busy
                    const BREATH_PERIOD: f64 = 1.6;
                    let breath = 0.5 - 0.5 * (get_time() * std::f64::consts::TAU / BREATH_PERIOD).cos();
                    Screen::new("PREPARING DISK", vec![
                        Line::dim(disk),
                        Line::gap(),
                        Line { text: "Please wait".to_string(), color: with_alpha(WHITE, 0.3 + 0.7 * breath as f32) },
                    ])
                }
            },
            Step::BootstrapFailed => Screen::new("PREPARING DISK FAILED", vec![Line::dim(disk)]).options(&[
                // with no other disk, choosing again tries the same disk again
                (if self.other_disks() { "SELECT A DIFFERENT DISK" } else { "RETRY" }, Action::DifferentDisk),
                ("VIEW INSTALL LOG", Action::ViewLog),
                ("POWER OFF", Action::PowerOff),
            ]),
            // The installer runs from the install media, so nothing can be chosen once that is gone:
            // disconnecting it is what reboots. The option is for media that cannot be disconnected.
            Step::Finished { unplug_reboots } => Screen::new("INSTALLATION COMPLETE", vec![
                Line::text(if unplug_reboots {
                    "Disconnect the install media to reboot."
                } else {
                    "Reboot, then disconnect the install media once the screen goes dark."
                }),
            ]).options(&[("REBOOT", Action::Reboot)]),
            Step::InstallFailed => Screen::new("INSTALLATION FAILED", Vec::new()).options(&[
                ("VIEW INSTALL LOG", Action::ViewLog),
                ("POWER OFF", Action::PowerOff),
            ]),
            Step::Log => {
                let end = (self.log_scroll + LOG_VISIBLE_LINES).min(self.log.len());
                let mut screen = Screen::new("INSTALL LOG", self.log[self.log_scroll..end].iter().map(Line::text).collect())
                    .options(&[("BACK", Action::CloseLog)]);
                screen.log = true;
                screen.more_above = self.log_scroll > 0;
                screen.more_below = end < self.log.len();
                screen
            }
            Step::ShuttingDown { reboot: true } => Screen::new("REBOOTING", Vec::new()),
            Step::ShuttingDown { reboot: false } => Screen::new("POWERING OFF", Vec::new()),
        }
    }
}

// every step is shown in a card under the logo, so its text is easy to read on the background: the
// title, the message under it, then the menu or the progress bar. The card is centered in the space
// below the logo, and as tall as what it holds.
const CARD_X: f32 = 24.0;
const CARD_WIDTH: f32 = SCREEN_WIDTH as f32 - 2.0 * CARD_X;
const CARD_AREA_TOP: f32 = 94.0;
// clear of the label in the bottom left corner
const CARD_AREA_BOTTOM: f32 = SCREEN_HEIGHT as f32 - 30.0;
const CARD_TITLE_Y: f32 = 24.0;
const CARD_MESSAGE_TOP: f32 = 40.0;
const CARD_BOTTOM_PADDING: f32 = 14.0;
const MESSAGE_WIDTH: f32 = CARD_WIDTH - 4.0 * PADDING;
const LINE_HEIGHT: f32 = 14.0;
const PARAGRAPH_GAP: f32 = 6.0;
const MENU_GAP: f32 = 10.0;
// a divider between the message and the menu, like the one in the bios's game dialog, the menu's gap
// above and below it
const DIVIDER_INSET: f32 = 12.0;
const DIVIDER_HEIGHT: f32 = 1.0;
// room above and below a menu that scrolls, for its arrows
const MENU_ARROW_ROOM: f32 = 8.0;
const VISIBLE_OPTIONS: usize = 5;
// a progress bar, with the percentage under it
const PROGRESS_GAP: f32 = 14.0;
const PROGRESS_HEIGHT: f32 = 42.0;
const PROGRESS_WIDTH: f32 = SCREEN_WIDTH as f32 - 12.0 * PADDING;
// the install log: what is kept of it, how wide its lines are in the pixel font's 8 pixel wide characters,
// and how many show at once
const LOG_MAX_LINES: usize = 500;
const LOG_LINE_CHARS: usize = (MESSAGE_WIDTH / 8.0) as usize;
const LOG_VISIBLE_LINES: usize = 9;
// the screen fades in when it changes, and takes no input at first so a press meant for the screen
// before does not choose something on this one
const STEP_FADE_DURATION: f32 = 0.2;
const STEP_INPUT_DELAY: f32 = 0.3;

/// Draw `screen` in its card. The card shows with `card_alpha` and what is in it with `alpha`, so the
/// card stays while the next step fades in. `progress` is drawn as a progress bar instead of a menu.
fn render_screen(ctx: &DrawContext, screen: &Screen, selection: usize, progress: Option<f32>, animation_state: &AnimationState, card_alpha: f32, alpha: f32) {
    if card_alpha <= 0.0 {
        return;
    }

    // lay out the message first to know how tall the card is: each line with where it starts
    let mut lines: Vec<(Option<String>, Color, f32)> = Vec::new();
    let mut message_height = 0.0;
    // a paragraph is the lines between gaps, wrapped; a log is aligned left, and a paragraph of
    // a message is centered as a block, its lines all starting where its widest one does
    for (i, paragraph) in screen.lines.split(|line| line.text.is_empty()).enumerate() {
        if i > 0 {
            lines.push((None, WHITE, 0.0));
            message_height += PARAGRAPH_GAP;
        }
        let wrapped: Vec<(String, Color)> = paragraph.iter()
            .flat_map(|line| {
                let wrapped = if screen.log { vec![line.text.clone()] } else { wrap_text(ctx, &line.text, MESSAGE_WIDTH) };
                wrapped.into_iter().map(|text| (text, line.color))
            })
            .collect();
        let x = if screen.log {
            (SCREEN_WIDTH as f32 - MESSAGE_WIDTH) / 2.0
        } else {
            let widest = wrapped.iter().map(|(text, _)| text_width(ctx, text)).fold(0.0, f32::max);
            ((SCREEN_WIDTH as f32 - widest) / 2.0).round()
        };
        for (text, color) in wrapped {
            lines.push((Some(text), color, x));
            message_height += LINE_HEIGHT;
        }
    }
    let shown = screen.options.len().min(VISIBLE_OPTIONS);
    let scrolls = screen.options.len() > VISIBLE_OPTIONS;
    let divider = shown > 0 && progress.is_none() && message_height > 0.0;
    let body_height = if progress.is_some() {
        PROGRESS_GAP + PROGRESS_HEIGHT
    } else if shown > 0 {
        (if divider { MENU_GAP + DIVIDER_HEIGHT } else { 0.0 }) + MENU_GAP + shown as f32 * MENU_ROW_HEIGHT + MENU_PANEL_PADDING * 2.0 + if scrolls { 2.0 * MENU_ARROW_ROOM } else { 0.0 }
    } else {
        0.0
    };
    let height = (CARD_MESSAGE_TOP + message_height + body_height + CARD_BOTTOM_PADDING).round();
    let top = (CARD_AREA_TOP + (CARD_AREA_BOTTOM - CARD_AREA_TOP - height).max(0.0) / 2.0).round();
    draw_panel_filled(CARD_X, top, CARD_WIDTH, height, DIALOG_COLOR, card_alpha);
    if alpha <= 0.0 {
        return;
    }

    draw_title(ctx, &screen.title, top + CARD_TITLE_Y, animation_state, alpha);
    let mut y = top + CARD_MESSAGE_TOP;
    for (text, color, x) in &lines {
        match text {
            Some(text) => {
                y += LINE_HEIGHT;
                text_colored(ctx, text, *x, y - 2.0, with_alpha(*color, alpha));
            }
            None => y += PARAGRAPH_GAP,
        }
    }
    // arrows by the right edge of a message that scrolls, bobbing the way there is more
    let arrow_x = (CARD_X + CARD_WIDTH - PADDING).round();
    let bob = arrow_bob(animation_state);
    if screen.more_above {
        draw_pointer_arrow(vec2(arrow_x, top + CARD_MESSAGE_TOP + 12.0), vec2(0.0, -1.0), bob, 1.0, DIALOG_COLOR, animation_state, alpha);
    }
    if screen.more_below {
        draw_pointer_arrow(vec2(arrow_x, y - 8.0), vec2(0.0, 1.0), bob, 1.0, DIALOG_COLOR, animation_state, alpha);
    }

    if let Some(progress) = progress {
        let bar_y = y + PROGRESS_GAP;
        draw_progress_bar_at((SCREEN_WIDTH as f32 - PROGRESS_WIDTH) / 2.0, bar_y, PROGRESS_WIDTH, progress, animation_state, alpha);
        text_centered(ctx, &format!("{}%", (progress * 100.0).round()), bar_y + 32.0, with_alpha(TEXT_DIM_COLOR, alpha));
    } else if shown > 0 {
        let items: Vec<MenuItem> = screen.options.iter().map(|(label, _)| MenuItem::new(label)).collect();
        let mut y = y;
        if divider {
            y += MENU_GAP;
            draw_rectangle(CARD_X + DIVIDER_INSET, y, CARD_WIDTH - 2.0 * DIVIDER_INSET, DIVIDER_HEIGHT, with_alpha(PANEL_BORDER_COLOR, alpha));
            y += DIVIDER_HEIGHT;
        }
        // the card is the menu's panel
        let menu_top = y + MENU_GAP + if scrolls { MENU_ARROW_ROOM } else { 0.0 };
        draw_menu(ctx, &items, selection, menu_top, VISIBLE_OPTIONS, animation_state, 0.0, alpha, false);
    }
}

/// Break a line of the log into pieces at most `width` characters long, at spaces where it can
fn break_line(line: &str, width: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest: Vec<char> = line.trim_end().chars().collect();
    while rest.len() > width {
        let cut = rest[..=width].iter().rposition(|c| *c == ' ').filter(|cut| *cut > 0).unwrap_or(width);
        pieces.push(rest[..cut].iter().collect::<String>().trim_end().to_string());
        rest = rest[cut..].iter().copied().skip_while(|c| *c == ' ').collect();
    }
    pieces.push(rest.into_iter().collect());
    pieces
}

/// A label like DRY RUN in a small panel in the bottom left corner
fn render_corner_label(ctx: &DrawContext, text: &str, alpha: f32) {
    let baseline = SCREEN_HEIGHT as f32 - 12.0;
    draw_panel_filled(PADDING - 8.0, baseline - 14.0, text_width(ctx, text) + 16.0, 20.0, DIALOG_COLOR, alpha);
    text_colored(ctx, text, PADDING, baseline, with_alpha(TEXT_DIM_COLOR, alpha));
}

/// Draw the 640 by 360 screen in the window: as large as it fits in whole steps, and centered. Under
/// gamescope the window is exactly its size, and gamescope scales it to the display.
fn present(texture: &Texture2D) {
    let (width, height) = (screen_width(), screen_height());
    let mut scale = (width / SCREEN_WIDTH as f32).min(height / SCREEN_HEIGHT as f32);
    if scale >= 1.0 {
        scale = scale.floor();
    }
    let size = vec2(SCREEN_WIDTH as f32 * scale, SCREEN_HEIGHT as f32 * scale);
    let x = ((width - size.x) / 2.0).round();
    let y = ((height - size.y) / 2.0).round();
    draw_texture_ex(texture, x, y, WHITE, DrawTextureParams {
        dest_size: Some(size),
        // render targets come out upside down
        flip_y: true,
        ..Default::default()
    });
}

async fn installer_main(args: Args) {
    const LOGO_FADE_IN_DURATION: f32 = 0.5;
    // the logo shows alone this long before it moves up and the first screen appears
    const LOGO_HOLD_DURATION: f32 = 1.0;

    let dry_run = args.dry_run.is_some();
    let mut installer = Installer::new(System::new(args.dry_run), args.image.clone());

    let ctx = DrawContext { font: load_font() };
    let logo = load_logo();
    let background = Background::new();
    let target = render_target(SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32);
    target.texture.set_filter(FilterMode::Nearest);
    let mut camera = Camera2D::from_display_rect(Rect::new(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32));
    camera.render_target = Some(target.clone());

    // gamepads may not be available, the keyboard still is
    let mut gilrs = match Gilrs::new() {
        Ok(gilrs) => Some(gilrs),
        Err(e) => {
            eprintln!("Gamepads are not available: {}", e);
            None
        }
    };
    let mut input_state = InputState::new();
    let mut animation_state = AnimationState::new();

    if !dry_run {
        show_mouse(false);
    }

    let start_time = get_time();
    let logo_center_y = ((SCREEN_HEIGHT as f32 - logo.height()) / 2.0).round();

    loop {
        let delta = get_frame_time();
        let time = (get_time() - start_time) as f32;

        input_state.update_keyboard();
        if let Some(gilrs) = &mut gilrs {
            input_state.update_controller(gilrs);
        }
        animation_state.update_shake(delta);
        animation_state.update_cursor_animation(delta);
        animation_state.update_progress();
        animation_state.accent = Background::accent(time as f64);
        installer.update(delta);

        // the logo fades in centered, then moves up as the background and the first screen fade in
        let logo_alpha = (time / LOGO_FADE_IN_DURATION).min(1.0);
        let reveal = (time - LOGO_FADE_IN_DURATION - LOGO_HOLD_DURATION).clamp(0.0, MENU_REVEAL_DURATION);
        let (logo_t, text_alpha) = menu_reveal_progress(reveal);
        let step_alpha = text_alpha * (installer.step_time / STEP_FADE_DURATION).min(1.0);

        set_camera(&camera);
        clear_background(BLACK);
        background.draw(time as f64, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32);
        draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, Color { a: 1.0 - logo_t, ..BLACK });
        draw_rectangle(0.0, 0.0, SCREEN_WIDTH as f32, SCREEN_HEIGHT as f32, Color { a: UI_BG_COLOR.a * logo_t, ..UI_BG_COLOR });

        let screen = installer.screen();
        // eases towards the install's real progress
        let progress = match installer.install_status() {
            Some(InstallStatus::Installing(percent)) if installer.step == Step::Installing => {
                Some(animation_state.smooth_progress(percent as f32 / 100.0, delta))
            }
            _ => None,
        };
        render_screen(&ctx, &screen, installer.selection, progress, &animation_state, text_alpha, step_alpha);
        if dry_run {
            render_corner_label(&ctx, "DRY RUN", text_alpha);
        }
        draw_logo(&logo, LOGO_X, logo_center_y + (LOGO_MENU_Y - logo_center_y) * logo_t, logo_alpha);

        set_default_camera();
        clear_background(BLACK);
        present(&target.texture);

        // choosing only once the screen is shown and has been for a moment
        let ready = reveal >= MENU_REVEAL_DURATION && installer.step_time >= STEP_INPUT_DELAY;
        // up and down scroll the log a line, left and right or the shoulder buttons a page
        if ready && installer.step == Step::Log {
            let last = installer.log.len().saturating_sub(LOG_VISIBLE_LINES);
            let scroll = installer.log_scroll;
            if input_state.up {
                installer.log_scroll = scroll.saturating_sub(1);
            }
            if input_state.down {
                installer.log_scroll = (scroll + 1).min(last);
            }
            if input_state.left || input_state.prev {
                installer.log_scroll = scroll.saturating_sub(LOG_VISIBLE_LINES);
            }
            if input_state.right || input_state.next {
                installer.log_scroll = (scroll + LOG_VISIBLE_LINES).min(last);
            }
        }
        if ready && !screen.options.is_empty() {
            let count = screen.options.len();
            if input_state.up && installer.selection > 0 {
                installer.selection -= 1;
                animation_state.trigger_transition();
            }
            if input_state.down && installer.selection + 1 < count {
                installer.selection += 1;
                animation_state.trigger_transition();
            }
            // there is no going back: every choice is on the screen
            if input_state.select || input_state.start {
                let action = screen.options[installer.selection.min(count - 1)].1;
                installer.act(action);
            }
        }

        if let Some(code) = installer.exit {
            process::exit(code);
        }

        next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_log_lines_at_spaces() {
        assert_eq!(break_line("one two three", 8), vec!["one two", "three"]);
        assert_eq!(break_line("short", 8), vec!["short"]);
        assert_eq!(break_line("", 8), vec![""]);
    }

    #[test]
    fn breaks_long_words_where_they_do_not_fit() {
        assert_eq!(break_line("/tmp/frzr_root/boot", 8), vec!["/tmp/frz", "r_root/b", "oot"]);
    }
}
