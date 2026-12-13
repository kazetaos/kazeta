// What the installer does to the machine: finding disks and the system image, installing with frzr,
// and powering off or rebooting. A dry run only pretends to, with made up disks, so the whole flow can
// be tried safely on any computer.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::{chown, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const OS_NAME: &str = "Kazeta";
/// Disks smaller than this, in lsblk's binary gigabytes, are too small to install to
pub const MIN_DISK_SIZE_GB: u64 = 28;
const USERNAME: &str = "gamer";
/// Where frzr-bootstrap mounts the new installation
const MOUNT_PATH: &str = "/tmp/frzr_root";
/// Where the installed system looks for updates
const UPDATE_SOURCE: &str = "kazetaos/kazeta";
/// The EFI system partition holds a kernel and initramfs for each of up to two deployments
const EFI_SIZE_MIB: u32 = 1024;
const IMAGE_SUFFIX: &str = ".img.tar.xz";

#[derive(Clone, Debug)]
pub struct Disk {
    /// the device name without /dev, like sda or nvme0n1
    pub name: String,
    /// like "[Internal] Samsung SSD 980 (931.5G)"
    pub description: String,
    pub size: u64,
    /// on a hotplug bus, like USB
    pub external: bool,
    /// holds a frzr installation that can be repaired instead of erased
    pub installed: bool,
}

impl Disk {
    pub fn too_small(&self) -> bool {
        self.size < MIN_DISK_SIZE_GB * 1024 * 1024 * 1024
    }

    /// The disk as it is shown and named in messages
    pub fn label(&self) -> String {
        format!("{} - {}", self.name, self.description)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InstallStatus {
    /// partitioning and formatting the disk, or getting an existing installation ready for repair
    Preparing,
    /// percent of the system image installed
    Installing(u8),
    Done,
    BootstrapFailed,
    InstallFailed,
}

/// What a dry run pretends
#[derive(Clone, Debug, Default)]
pub struct DryRun {
    /// how many of the made up disks there are; all of them when not set
    pub disks: Option<usize>,
    pub fail_bootstrap: bool,
    pub fail_install: bool,
    /// pretend there is no system image on the install medium
    pub no_image: bool,
}

pub struct System {
    dry_run: Option<DryRun>,
    log_path: PathBuf,
}

impl System {
    pub fn new(dry_run: Option<DryRun>) -> Self {
        // a dry run writes a made up log of its own, apart from a real install's
        let log_name = if dry_run.is_some() { "kazeta-installer-dry-run.log" } else { "kazeta-installer.log" };
        System { dry_run, log_path: std::env::temp_dir().join(log_name) }
    }

    /// The last lines of the log of what the install did, at most `max`
    pub fn read_log(&self, max: usize) -> Vec<String> {
        let text = fs::read(&self.log_path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
        let lines: Vec<String> = text.lines().map(|line| line.replace('\t', "    ")).collect();
        lines[lines.len().saturating_sub(max)..].to_vec()
    }

    pub fn is_dry_run(&self) -> bool {
        self.dry_run.is_some()
    }

    /// See `find_image`
    pub fn find_image(&self, given: Option<&Path>) -> Option<PathBuf> {
        find_image(given, self.dry_run.as_ref())
    }

    /// The disks that can be installed to, leaving out the one the installer was started from
    pub fn find_disks(&self) -> Vec<Disk> {
        match &self.dry_run {
            Some(dry_run) => {
                let disks = fake_disks();
                let count = dry_run.disks.unwrap_or(DEFAULT_FAKE_DISKS).min(disks.len());
                disks.into_iter().take(count).collect()
            }
            None => find_disks(),
        }
    }

    /// Install to `disk` in the background, repairing the installation on it rather than erasing it
    /// with `repair`
    pub fn install(&self, disk: &Disk, image: &Path, repair: bool) -> Arc<Mutex<InstallStatus>> {
        let status = Arc::new(Mutex::new(InstallStatus::Preparing));
        let thread_status = status.clone();
        let disk = disk.clone();
        let image = image.to_path_buf();
        let dry_run = self.dry_run.clone();
        let log_path = self.log_path.clone();
        thread::spawn(move || {
            let set = |value: InstallStatus| {
                if let Ok(mut status) = thread_status.lock() {
                    *status = value;
                }
            };
            let result = match dry_run {
                Some(dry_run) => pretend_install(&dry_run, &disk, repair, &log_path, &set),
                None => install(&disk, &image, repair, &log_path, &set),
            };
            set(result);
        });
        status
    }

    pub fn reboot(&self) -> bool {
        self.power("reboot")
    }

    pub fn power_off(&self) -> bool {
        self.power("poweroff")
    }

    /// Whether `systemctl action` worked; a dry run only says it would
    fn power(&self, action: &str) -> bool {
        if self.is_dry_run() {
            eprintln!("dry run: would {}", action);
            return true;
        }
        eprintln!("+ systemctl {}", action);
        match Command::new("systemctl").arg(action).status() {
            Ok(status) if status.success() => true,
            Ok(status) => {
                eprintln!("systemctl {} failed: {}", action, status);
                false
            }
            Err(e) => {
                eprintln!("Failed to run systemctl {}: {}", action, e);
                false
            }
        }
    }
}

/// The system image to install: the one given, or the first in the current directory, which is the
/// root of the install medium. A dry run makes do without one.
pub fn find_image(given: Option<&Path>, dry_run: Option<&DryRun>) -> Option<PathBuf> {
    if dry_run.is_some_and(|dry_run| dry_run.no_image) {
        return None;
    }
    let dry_run = dry_run.is_some();
    if let Some(given) = given {
        return given.is_file().then(|| given.to_path_buf()).or_else(|| dry_run.then(|| given.to_path_buf()));
    }
    let mut images: Vec<PathBuf> = fs::read_dir(".")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.ends_with(IMAGE_SUFFIX)))
        .collect();
    images.sort();
    match images.into_iter().next() {
        Some(image) => Some(image),
        None if dry_run => Some(PathBuf::from("kazeta-2026-0.img.tar.xz")),
        None => None,
    }
}

/// Name of the deployment an image creates: the file name up to the first '.', like frzr-deploy
pub fn deployment_name(image: &Path) -> String {
    let name = image.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    name.split('.').next().unwrap_or_default().to_string()
}

/// Whether the installer runs as root, which a real install needs
pub fn is_root() -> bool {
    fs::metadata("/proc/self").map(|meta| meta.uid() == 0).unwrap_or(false)
}

/// How many of the made up disks a dry run offers, without --disks
const DEFAULT_FAKE_DISKS: usize = 4;

fn fake_disks() -> Vec<Disk> {
    const GB: u64 = 1024 * 1024 * 1024;
    let disk = |name: &str, description: &str, size: u64, external: bool, installed: bool| Disk {
        name: name.to_string(),
        description: description.to_string(),
        size,
        external,
        installed,
    };
    vec![
        disk("nvme0n1", "[Internal] Samsung SSD 980 PRO 1TB (931.5G)", 1000 * GB, false, false),
        disk("sda", "[Internal] ATA Crucial MX500 (232.9G)", 250 * GB, false, true),
        disk("sdb", "[USB] SanDisk Ultra Fit (14.3G)", 15 * GB, true, false),
        disk("sdc", "[USB] Samsung PSSD T7 (465.8G)", 500 * GB, true, false),
        // only with --disks, to show a list that scrolls
        disk("sdd", "[Internal] WDC WD20EZBX (1.8T)", 2000 * GB, false, false),
        disk("nvme1n1", "[Internal] WD_BLACK SN850X 2TB (1.8T)", 2000 * GB, false, false),
        disk("mmcblk0", "[SD card] SN128 (119.1G)", 128 * GB, false, false),
    ]
}

/// The disks lsblk lists, like the installer script: whole disks other than zram and the boot disk,
/// with a known size
fn find_disks() -> Vec<Disk> {
    let boot_disk = boot_disk();
    let output = match Command::new("lsblk").args(["--pairs", "--bytes", "--nodeps", "-o", "NAME,TYPE,SIZE,MODEL,VENDOR,TRAN,HOTPLUG"]).output() {
        Ok(output) => String::from_utf8_lossy(&output.stdout).into_owned(),
        Err(e) => {
            eprintln!("Failed to run lsblk: {}", e);
            return Vec::new();
        }
    };
    output.lines()
        .map(parse_pairs)
        .filter(|fields| field(fields, "TYPE") == "disk")
        .filter(|fields| !field(fields, "NAME").starts_with("zram"))
        .filter(|fields| boot_disk.as_deref() != Some(field(fields, "NAME")))
        .filter_map(|fields| {
            let name = field(&fields, "NAME").to_string();
            let size: u64 = field(&fields, "SIZE").parse().unwrap_or(0);
            if size == 0 {
                return None;
            }
            let description = describe(field(&fields, "TRAN"), field(&fields, "VENDOR"), field(&fields, "MODEL"), size);
            let installed = has_installation(&name);
            Some(Disk { name, description, size, external: field(&fields, "HOTPLUG") == "1", installed })
        })
        .collect()
}

/// "[USB] SanDisk Ultra (28.7G)", like the installer script
fn describe(transport: &str, vendor: &str, model: &str, size: u64) -> String {
    let transport = match transport {
        "usb" => "USB",
        "nvme" | "sata" | "ata" => "Internal",
        "mmc" => "SD card",
        other => other,
    };
    let model = if model.trim().is_empty() { "Unknown model" } else { model.trim() };
    let words: Vec<&str> = [vendor, model].iter().flat_map(|part| part.split_whitespace()).collect();
    let name = words.join(" ");
    if transport.is_empty() {
        format!("{} ({})", name, human_size(size))
    } else {
        format!("[{}] {} ({})", transport, name, human_size(size))
    }
}

/// A size the way lsblk shows it, in binary units with one decimal: 931.5G, 28G
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let text = format!("{:.1}", value);
    format!("{}{}", text.strip_suffix(".0").unwrap_or(&text), UNITS[unit])
}

/// The KEY="value" pairs of a line of `lsblk --pairs`, which writes characters like quotes as \xHH
fn parse_pairs(line: &str) -> Vec<(String, String)> {
    let mut fields = Vec::new();
    let mut rest = line.trim();
    while let Some(eq) = rest.find("=\"") {
        let key = rest[..eq].trim().to_string();
        let value_start = eq + 2;
        let value_end = rest[value_start..].find('"').map(|end| value_start + end).unwrap_or(rest.len());
        fields.push((key, unescape(&rest[value_start..value_end])));
        rest = rest.get(value_end + 1..).unwrap_or("");
    }
    fields
}

fn unescape(value: &str) -> String {
    let mut bytes = Vec::new();
    let raw = value.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'\\' && raw.get(i + 1) == Some(&b'x') && i + 3 < raw.len() {
            if let Some(byte) = std::str::from_utf8(&raw[i + 2..i + 4]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                bytes.push(byte);
                i += 4;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> &'a str {
    fields.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str()).unwrap_or("")
}

/// Whether `disk` holds a frzr installation, which has an EFI partition labeled frzr_efi
fn has_installation(disk: &str) -> bool {
    Command::new("lsblk")
        .args(["-n", "-o", "LABEL"])
        .arg(format!("/dev/{}", disk))
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).lines().any(|label| label.trim() == "frzr_efi"))
        .unwrap_or(false)
}

/// The disk the installer was started from, which is not offered to install to: the disk holding the
/// mounted install medium, or else the one the firmware booted from
fn boot_disk() -> Option<String> {
    // the same steps as get_boot_disk in the installer script
    const SCRIPT: &str = r#"
media_dev=$(findmnt -n --first-only -o SOURCE /run/install-media 2>/dev/null)
if [ -n "$media_dev" ]; then
        media_disk=$(lsblk -n -o PKNAME "$media_dev" 2>/dev/null | head -1)
        echo "${media_disk:-$(basename "$media_dev")}"
        exit 0
fi
current_boot_id=$(efibootmgr | grep BootCurrent | head -1 | cut -d':' -f 2 | tr -d ' ')
boot_disk_info=$(efibootmgr | grep "Boot${current_boot_id}" | head -1)
part_uuid=$(echo $boot_disk_info | tr "/" "\n" | grep "HD(" | cut -d',' -f3 | head -1 | sed -e 's/^0x//')
[ -z "$part_uuid" ] && exit 0
part=$(blkid | grep $part_uuid | cut -d':' -f1 | head -1 | sed -e 's,/dev/,,')
part_path=$(readlink "/sys/class/block/$part")
basename `dirname $part_path`
"#;
    let output = Command::new("bash").args(["-c", SCRIPT]).stderr(Stdio::null()).output().ok()?;
    let disk = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!disk.is_empty() && disk != ".").then_some(disk)
}

fn open_log(path: &Path) -> Option<File> {
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(file) => Some(file),
        Err(e) => {
            eprintln!("Failed to open {}: {}", path.display(), e);
            None
        }
    }
}

/// Output of a command for the log, and the terminal when there is no log
fn log_stdio(log: &Option<File>) -> Stdio {
    log.as_ref().and_then(|file| file.try_clone().ok()).map(Stdio::from).unwrap_or_else(Stdio::inherit)
}

fn log_line(log: &mut Option<File>, line: &str) {
    eprintln!("{}", line);
    if let Some(file) = log {
        let _ = writeln!(file, "{}", line);
    }
}

/// The installer script's steps after the disk is confirmed: bootstrap the disk, make the kazeta data
/// directory, deploy the image and set where updates come from
fn install(disk: &Disk, image: &Path, repair: bool, log_path: &Path, set: &dyn Fn(InstallStatus)) -> InstallStatus {
    let mut log = open_log(log_path);
    let device = format!("/dev/{}", disk.name);

    let mut bootstrap = Command::new("frzr-bootstrap");
    bootstrap.args(["--efi-size", &EFI_SIZE_MIB.to_string()]);
    bootstrap.arg(if repair { "--repair" } else { "--clean" });
    bootstrap.args([USERNAME, &device]);
    log_line(&mut log, &format!("+ frzr-bootstrap --efi-size {} {} {} {}", EFI_SIZE_MIB, if repair { "--repair" } else { "--clean" }, USERNAME, device));
    let bootstrapped = bootstrap
        .stdin(Stdio::null())
        .stdout(log_stdio(&log))
        .stderr(log_stdio(&log))
        .status();
    match bootstrapped {
        Ok(status) if status.success() => {}
        Ok(status) => {
            log_line(&mut log, &format!("frzr-bootstrap failed: {}", status));
            return InstallStatus::BootstrapFailed;
        }
        Err(e) => {
            log_line(&mut log, &format!("Failed to run frzr-bootstrap: {}", e));
            return InstallStatus::BootstrapFailed;
        }
    }

    let kazeta_dir = Path::new(MOUNT_PATH).join("var/kazeta");
    if let Err(e) = fs::create_dir_all(&kazeta_dir).and_then(|_| chown(&kazeta_dir, Some(1000), Some(1000))) {
        log_line(&mut log, &format!("Failed to create {}: {}", kazeta_dir.display(), e));
    }

    set(InstallStatus::Installing(0));
    let deployed = deploy(image, &mut log, set);

    let source = Path::new(MOUNT_PATH).join("source");
    if let Err(e) = fs::write(&source, format!("{}\n", UPDATE_SOURCE)) {
        log_line(&mut log, &format!("Failed to write {}: {}", source.display(), e));
    }

    if deployed { InstallStatus::Done } else { InstallStatus::InstallFailed }
}

/// Run frzr-deploy, which reports progress with --install-progress as whole percentages on stderr,
/// one per line
fn deploy(image: &Path, log: &mut Option<File>, set: &dyn Fn(InstallStatus)) -> bool {
    log_line(log, &format!("+ frzr-deploy --install-progress {}", image.display()));
    let child = Command::new("frzr-deploy")
        .arg("--install-progress")
        .arg(image)
        .stdin(Stdio::null())
        .stdout(log_stdio(log))
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) => {
            log_line(log, &format!("Failed to run frzr-deploy: {}", e));
            return false;
        }
    };

    if let Some(stderr) = child.stderr.take() {
        for line in BufReader::new(stderr).lines().map_while(io::Result::ok) {
            match line.trim().parse::<u8>() {
                Ok(percent) => set(InstallStatus::Installing(percent.min(100))),
                // anything else is a message for the log
                Err(_) => log_line(log, &line),
            }
        }
    }

    match child.wait() {
        Ok(status) if status.success() => true,
        Ok(status) => {
            log_line(log, &format!("frzr-deploy failed: {}", status));
            false
        }
        Err(e) => {
            log_line(log, &format!("Failed to wait for frzr-deploy: {}", e));
            false
        }
    }
}

/// Pretend to install, writing a log like a real install's to view
fn pretend_install(dry_run: &DryRun, disk: &Disk, repair: bool, log_path: &Path, set: &dyn Fn(InstallStatus)) -> InstallStatus {
    let mut log = File::create(log_path).map_err(|e| eprintln!("Failed to create {}: {}", log_path.display(), e)).ok();
    let mut write = |line: &str| {
        if let Some(file) = &mut log {
            let _ = writeln!(file, "{}", line);
        }
    };
    write(&format!("+ frzr-bootstrap --efi-size {} {} {} /dev/{}", EFI_SIZE_MIB, if repair { "--repair" } else { "--clean" }, USERNAME, disk.name));
    thread::sleep(Duration::from_secs(2));
    if dry_run.fail_bootstrap {
        write(&format!("Error: Partition(s) on /dev/{} are being used.", disk.name));
        write("frzr-bootstrap failed: exit status: 1");
        return InstallStatus::BootstrapFailed;
    }
    for line in [
        "btrfs-progs v6.17",
        "See https://btrfs.readthedocs.io for more information.",
        "Label:              frzr_root",
        "Node size:          16384",
        "Sector size:        4096",
        "Filesystem size:    930.51GiB",
        "Create subvolume '/tmp/frzr_root/var'",
        "Create subvolume '/tmp/frzr_root/home'",
        "mkfs.fat 4.2 (2021-01-31)",
        "Created \"/tmp/frzr_root/boot/EFI/systemd\".",
        "Copied \"/usr/lib/systemd/boot/efi/systemd-bootx64.efi\" to \"/tmp/frzr_root/boot/EFI/systemd/systemd-bootx64.efi\".",
        "Created EFI boot entry \"Linux Boot Manager\".",
        "+ frzr-deploy --install-progress kazeta-2026-0.img.tar.xz",
        "installing kazeta-2026-0...",
    ] {
        write(line);
    }
    // in coarse steps with pauses, like the real progress
    for percent in (0..=100).step_by(4) {
        set(InstallStatus::Installing(percent));
        thread::sleep(Duration::from_millis(250));
        if dry_run.fail_install && percent >= 60 {
            write("ERROR: write tmp/frzr_root/deployments/kazeta-2026-0/usr/lib/libLLVM.so.21.1 failed: No space left on device");
            write("frzr-deploy failed: exit status: 1");
            return InstallStatus::InstallFailed;
        }
    }
    write("deployment complete; restart to boot into kazeta-2026-0");
    thread::sleep(Duration::from_millis(500));
    InstallStatus::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lsblk_pairs() {
        let fields = parse_pairs(r#"NAME="sda" TYPE="disk" SIZE="500107862016" MODEL="Samsung SSD 870" VENDOR="ATA     " TRAN="sata" HOTPLUG="0""#);
        assert_eq!(field(&fields, "NAME"), "sda");
        assert_eq!(field(&fields, "MODEL"), "Samsung SSD 870");
        assert_eq!(field(&fields, "VENDOR"), "ATA     ");
        assert_eq!(field(&fields, "HOTPLUG"), "0");
        assert_eq!(field(&fields, "MISSING"), "");
    }

    #[test]
    fn unescapes_lsblk_values() {
        let fields = parse_pairs(r#"NAME="sdb" MODEL="Disk\x22Quoted\x22" TRAN="""#);
        assert_eq!(field(&fields, "MODEL"), "Disk\"Quoted\"");
        assert_eq!(field(&fields, "TRAN"), "");
    }

    #[test]
    fn describes_disks_like_the_script() {
        assert_eq!(describe("sata", "ATA     ", "Samsung SSD 870", 500107862016), "[Internal] ATA Samsung SSD 870 (465.8G)");
        assert_eq!(describe("usb", "SanDisk ", "", 30752636928), "[USB] SanDisk Unknown model (28.6G)");
        assert_eq!(describe("", "", "QEMU HARDDISK", 64 * 1024 * 1024 * 1024), "QEMU HARDDISK (64G)");
    }

    #[test]
    fn sizes_like_lsblk() {
        assert_eq!(human_size(512 * 1024 * 1024), "512M");
        assert_eq!(human_size(2 * 1024 * 1024 * 1024 * 1024), "2T");
        assert_eq!(human_size(1_000_204_886_016), "931.5G");
    }

    #[test]
    fn too_small_below_the_minimum() {
        let disk = |gb: u64| Disk { name: "sda".into(), description: String::new(), size: gb * 1024 * 1024 * 1024, external: false, installed: false };
        assert!(disk(27).too_small());
        assert!(!disk(28).too_small());
    }

    #[test]
    fn deployment_name_is_up_to_the_first_dot() {
        assert_eq!(deployment_name(Path::new("/run/install-media/kazeta-2026-0.img.tar.xz")), "kazeta-2026-0");
    }
}
