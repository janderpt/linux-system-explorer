//! Native volumes use UDisks2; authorization remains with the desktop's Polkit agent.
use std::{
    collections::HashMap,
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use zbus::{OwnedVariant, Variant, fdo::ManagedObjects};

const DESTINATION: &str = "org.freedesktop.UDisks2";
const ROOT: &str = "/org/freedesktop/UDisks2";
const BLOCK: &str = "org.freedesktop.UDisks2.Block";
const FILESYSTEM: &str = "org.freedesktop.UDisks2.Filesystem";
const DRIVE: &str = "org.freedesktop.UDisks2.Drive";
const JOB: &str = "org.freedesktop.UDisks2.Job";
type Properties = HashMap<String, OwnedVariant>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub available: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub id: String,
    pub device: PathBuf,
    pub name: String,
    pub filesystem: String,
    pub has_filesystem: bool,
    pub format_job: Option<FormatJob>,
    pub size: u64,
    pub mounts: Vec<PathBuf>,
    pub space: Option<Space>,
    pub visible: bool,
    pub removable: bool,
    pub optical: bool,
    pub protected: bool,
    pub ejectable: bool,
    pub power_off: bool,
    format_eligible: bool,
    drive: String,
    group: String,
    identity: String,
}
impl Volume {
    pub fn mount(&self) -> Option<&Path> {
        self.mounts.first().map(PathBuf::as_path)
    }
    pub fn can_unmount(&self) -> bool {
        !self.mounts.is_empty() && !self.protected
    }
    pub fn can_format(&self) -> bool {
        self.format_eligible
            && self.visible
            && self.removable
            && !self.optical
            && !self.protected
            && self.mounts.is_empty()
            && self.format_job.is_none()
    }
    pub fn can_eject(&self) -> bool {
        !self.protected && (self.ejectable || self.power_off)
    }
    pub fn capacity(&self) -> String {
        if let Some(space) = &self.space {
            crate::i18n::message(
                "{} livres de {}",
                &[
                    crate::filesystem::format_size(space.available),
                    crate::filesystem::format_size(space.total),
                ],
            )
        } else if self.mount().is_some() {
            crate::i18n::message(
                "{} · espaço livre indisponível",
                &[crate::filesystem::format_size(self.size)],
            )
        } else {
            crate::i18n::message(
                if self.has_filesystem {
                    "{} · Desmontado"
                } else {
                    "{} · Sem sistema de arquivos"
                },
                &[crate::filesystem::format_size(self.size)],
            )
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Mount,
    Format {
        filesystem: FormatFilesystem,
        label: String,
        mode: FormatMode,
    },
    Unmount,
    Eject,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatMode {
    Quick,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatFilesystem {
    Ext4,
    Exfat,
    Vfat,
}

impl FormatFilesystem {
    pub const ALL: [Self; 3] = [Self::Ext4, Self::Exfat, Self::Vfat];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ext4 => "ext4",
            Self::Exfat => "exFAT",
            Self::Vfat => "FAT (VFAT)",
        }
    }

    pub fn label_error(self, label: &str) -> Option<&'static str> {
        let label = label.trim();
        if label.starts_with('-') || label.chars().any(char::is_control) {
            return Some("Use um rótulo sem caracteres de controle e que não comece com hífen.");
        }
        if self != Self::Ext4 && label.contains(['"', '*', '/', ':', '<', '>', '?', '\\', '|'])
            || self == Self::Vfat && label.contains(['+', ',', '.', ';', '=', '[', ']'])
        {
            return Some("O rótulo contém caracteres que este sistema de arquivos não aceita.");
        }
        match self {
            Self::Ext4 if label.len() > 16 => Some("O rótulo ext4 pode ter até 16 bytes."),
            Self::Exfat if label.encode_utf16().count() > 11 => {
                Some("O rótulo exFAT pode ter até 11 unidades UTF-16.")
            }
            Self::Vfat if label.len() > 11 => Some("O rótulo FAT (VFAT) pode ter até 11 bytes."),
            _ => None,
        }
    }

    fn udisks_type(self) -> &'static str {
        match self {
            Self::Ext4 => "ext4",
            Self::Exfat => "exfat",
            Self::Vfat => "vfat",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FormatProgress {
    Waiting,
    Erasing {
        fraction: Option<f32>,
        remaining: Option<Duration>,
    },
    Creating(Option<f32>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormatJob {
    pub id: String,
    pub volume_id: String,
    pub started: u64,
    pub cancelable: bool,
    pub progress: FormatProgress,
}

fn format_job(objects: &ManagedObjects, volume_id: &str, now: SystemTime) -> Option<FormatJob> {
    objects
        .iter()
        .filter_map(|(id, interfaces)| {
            let job = interfaces.get(JOB)?;
            if !array::<zbus::OwnedObjectPath>(job, "Objects")
                .iter()
                .any(|id| id.as_str() == volume_id)
            {
                return None;
            }
            let progress = flag(job, "ProgressValid")
                .then(|| {
                    job.get("Progress")
                        .and_then(|value| f64::try_from(value).ok())
                })
                .flatten()
                .filter(|value| (0.0..=1.0).contains(value));
            let fraction = progress.map(|value| value as f32);
            let progress = match text(job, "Operation").as_str() {
                "format-mkfs" => FormatProgress::Creating(fraction),
                "format-erase" => FormatProgress::Erasing {
                    fraction,
                    remaining: erase_time_remaining(job, progress, now),
                },
                _ => return None,
            };
            Some(FormatJob {
                id: id.to_string(),
                volume_id: volume_id.to_owned(),
                started: number(job, "StartTime"),
                cancelable: flag(job, "Cancelable"),
                progress,
            })
        })
        .max_by_key(|job| {
            (
                matches!(job.progress, FormatProgress::Creating(_)),
                job.started,
            )
        })
}

fn erase_time_remaining(
    job: &Properties,
    progress: Option<f64>,
    now: SystemTime,
) -> Option<Duration> {
    let expected_end = number(job, "ExpectedEndTime");
    if expected_end != 0
        && let Some(end) = SystemTime::UNIX_EPOCH.checked_add(Duration::from_micros(expected_end))
        && let Ok(remaining) = end.duration_since(now)
        && !remaining.is_zero()
    {
        return Some(remaining);
    }
    let bytes = number(job, "Bytes");
    let rate = number(job, "Rate");
    let progress = progress?;
    if bytes == 0 || rate == 0 || progress >= 1.0 {
        return None;
    }
    Duration::try_from_secs_f64(bytes as f64 * (1.0 - progress) / rate as f64).ok()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Opened(PathBuf),
    Mounted,
    Formatted,
    FormatCancelled,
    Unmounted(Vec<PathBuf>),
    Ejected(Vec<PathBuf>),
    Cancelled,
}

impl Outcome {
    pub fn removed(&self) -> &[PathBuf] {
        match self {
            Self::Unmounted(paths) | Self::Ejected(paths) => paths,
            _ => &[],
        }
    }
}

fn text(p: &Properties, key: &str) -> String {
    p.get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .to_owned()
}
fn flag(p: &Properties, key: &str) -> bool {
    p.get(key)
        .and_then(|v| bool::try_from(v).ok())
        .unwrap_or(false)
}
fn number(p: &Properties, key: &str) -> u64 {
    p.get(key).and_then(|v| u64::try_from(v).ok()).unwrap_or(0)
}
fn object(p: &Properties, key: &str) -> String {
    p.get(key)
        .and_then(|v| <&zbus::ObjectPath>::try_from(v).ok())
        .map(|p| p.to_string())
        .unwrap_or_default()
}
fn array<T>(p: &Properties, key: &str) -> Vec<T>
where
    for<'a> T: TryFrom<Variant<'a>, Error = zbus::Error>,
{
    p.get(key)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| Vec::<T>::try_from(v).ok())
        .unwrap_or_default()
}
fn path(bytes: Vec<u8>) -> Option<PathBuf> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
    if bytes.contains(&0) {
        return None;
    }
    let path = PathBuf::from(OsString::from_vec(bytes.to_vec()));
    path.is_absolute().then_some(path)
}
fn essential(path: &Path) -> bool {
    [
        "/",
        "/home",
        "/usr",
        "/var",
        "/boot",
        "/boot/efi",
        "/etc",
        "/opt",
        "/bin",
        "/sbin",
        "/lib",
        "/lib64",
        "/run",
        "/tmp",
    ]
    .iter()
    .any(|p| path == Path::new(p))
        || dirs::home_dir().is_some_and(|home| path == home)
}
fn parse(objects: &ManagedObjects) -> Vec<Volume> {
    let mut volumes = Vec::new();
    let now = SystemTime::now();
    for (id, interfaces) in objects {
        let Some(block) = interfaces.get(BLOCK) else {
            continue;
        };
        let fs = interfaces.get(FILESYSTEM);
        let usage = text(block, "IdUsage");
        let has_filesystem = usage == "filesystem" && fs.is_some();
        if interfaces.contains_key("org.freedesktop.UDisks2.Loop")
            || interfaces.contains_key("org.freedesktop.UDisks2.PartitionTable")
        {
            continue;
        }
        let Some(device) = block
            .get("Device")
            .and_then(|v| v.try_clone().ok())
            .and_then(|v| Vec::<u8>::try_from(v).ok())
            .and_then(path)
        else {
            continue;
        };
        let mut drive = object(block, "Drive");
        let mut backing = object(block, "CryptoBackingDevice");
        for _ in 0..16 {
            if !drive.is_empty() && drive != "/" {
                break;
            }
            let Some(back) = objects
                .iter()
                .find(|(p, _)| p.as_str() == backing)
                .and_then(|(_, i)| i.get(BLOCK))
            else {
                break;
            };
            drive = object(back, "Drive");
            backing = object(back, "CryptoBackingDevice");
        }
        let properties = objects
            .iter()
            .find(|(p, _)| p.as_str() == drive)
            .and_then(|(_, i)| i.get(DRIVE));
        let empty = Properties::new();
        let d = properties.unwrap_or(&empty);
        let removable =
            flag(d, "Removable") || flag(d, "MediaRemovable") || text(d, "ConnectionBus") == "usb";
        let direct = properties.is_some() && object(block, "Drive") == drive;
        let stable_id = text(block, "Id");
        let blank_partition = usage.is_empty()
            && fs.is_none()
            && removable
            && direct
            && !stable_id.is_empty()
            && interfaces
                .get("org.freedesktop.UDisks2.Partition")
                .is_some_and(|p| !flag(p, "IsContainer"));
        let job = format_job(objects, id.as_str(), now);
        if !has_filesystem && !blank_partition && job.is_none() {
            continue;
        }
        let mut mounts: Vec<_> = fs
            .into_iter()
            .flat_map(|fs| array::<Vec<u8>>(fs, "MountPoints"))
            .filter_map(path)
            .collect();
        mounts.sort_by_key(|p| (p.components().count(), p.clone()));
        mounts.dedup();
        let label = text(block, "IdLabel");
        let hint = text(block, "HintName");
        let name = if !hint.is_empty() {
            hint
        } else if !label.is_empty() {
            label
        } else if mounts.first().is_some_and(|p| p == Path::new("/")) {
            crate::i18n::tr("Sistema de arquivos").into()
        } else if let Some(mount) = mounts.first() {
            mount
                .file_name()
                .unwrap_or(mount.as_os_str())
                .to_string_lossy()
                .into_owned()
        } else {
            device
                .file_name()
                .unwrap_or(device.as_os_str())
                .to_string_lossy()
                .into_owned()
        };
        let sibling = text(d, "SiblingId");
        volumes.push(Volume {
            id: id.to_string(),
            device,
            name,
            filesystem: text(block, "IdType"),
            has_filesystem,
            format_job: job,
            size: number(block, "Size"),
            protected: mounts.iter().any(|p| essential(p)),
            mounts,
            space: None,
            visible: !flag(block, "HintIgnore"),
            removable,
            optical: flag(d, "Optical"),
            ejectable: flag(d, "Ejectable"),
            power_off: flag(d, "CanPowerOff"),
            format_eligible: direct
                && !flag(block, "ReadOnly")
                && !flag(block, "HintSystem")
                && (blank_partition || has_filesystem && !text(block, "IdUUID").is_empty()),
            identity: format!(
                "{}|{}|{}|{}|{}",
                stable_id,
                text(block, "IdUUID"),
                text(d, "Id"),
                text(d, "Serial"),
                number(block, "Size")
            ),
            group: if sibling.is_empty() {
                drive.clone()
            } else {
                format!("sibling:{sibling}")
            },
            drive,
        });
    }
    // A drive-level action affects every partition, including hidden system volumes.
    let protected: Vec<_> = volumes
        .iter()
        .filter(|v| v.protected)
        .map(|v| v.group.clone())
        .collect();
    for v in &mut volumes {
        if protected.contains(&v.group) {
            v.ejectable = false;
            v.power_off = false;
            v.format_eligible = false;
        }
    }
    volumes.sort_by_key(|v| (v.name.to_lowercase(), v.device.clone()));
    volumes
}
fn space(path: &Path) -> Option<Space> {
    let stat = rustix::fs::statvfs(path).ok()?;
    let total = stat.f_blocks.saturating_mul(stat.f_frsize);
    let available = stat.f_bavail.saturating_mul(stat.f_frsize).min(total);
    Some(Space { total, available })
}
async fn objects(connection: &zbus::Connection, destination: &str) -> Result<ManagedObjects> {
    let proxy = zbus::Proxy::new(
        connection,
        destination,
        ROOT,
        "org.freedesktop.DBus.ObjectManager",
    )
    .await?;
    Ok(proxy.call("GetManagedObjects", &()).await?)
}
async fn system(timeout: Option<Duration>) -> Result<zbus::Connection> {
    if crate::sandbox::active() {
        return Err(crate::sandbox::host_operation_error().into());
    }
    let builder = zbus::connection::Builder::system();
    let builder = if let Some(timeout) = timeout {
        builder.method_timeout(timeout)
    } else {
        builder
    };
    Ok(builder.build().await?)
}
pub fn list() -> std::result::Result<Vec<Volume>, String> {
    zbus::block_on(async {
        let connection = system(Some(Duration::from_secs(10))).await?;
        let mut volumes = parse(&objects(&connection, DESTINATION).await?);
        volumes.retain(|v| v.visible);
        for volume in &mut volumes {
            volume.space = volume.mount().and_then(space);
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(volumes)
    })
    .map_err(|e| e.to_string())
}
async fn invoke(
    connection: &zbus::Connection,
    destination: &str,
    path: &str,
    interface: &str,
    method: &str,
) -> Result<()> {
    let proxy = zbus::Proxy::new(connection, destination, path, interface).await?;
    // Empty options allow normal interactive Polkit authorization. Never force unmount.
    let options = HashMap::<&str, Variant<'_>>::new();
    proxy
        .call_with_flags::<_, _, ()>(
            method,
            zbus::proxy::MethodFlags::ALLOW_INTERACTIVE_AUTH,
            &(options,),
        )
        .await?;
    Ok(())
}
async fn perform(
    connection: &zbus::Connection,
    destination: &str,
    selected: &Volume,
    action: Action,
) -> Result<Outcome> {
    let volumes = parse(&objects(connection, destination).await?);
    let current = volumes
        .iter()
        .find(|v| {
            v.id == selected.id && v.device == selected.device && v.identity == selected.identity
        })
        .ok_or_else(|| {
            std::io::Error::other(crate::i18n::tr(
                "A unidade mudou ou foi desconectada. Atualize a lista.",
            ))
        })?;
    if current.format_job.is_some() {
        return Err(
            std::io::Error::other(crate::i18n::tr("Este volume está sendo formatado.")).into(),
        );
    }
    match action {
        Action::Open | Action::Mount => {
            if !current.has_filesystem {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "Não há sistema de arquivos para montar.",
                ))
                .into());
            }
            if let Some(path) = current.mount() {
                return Ok(if action == Action::Open {
                    Outcome::Opened(path.to_owned())
                } else {
                    Outcome::Mounted
                });
            }
            let proxy =
                zbus::Proxy::new(connection, destination, current.id.as_str(), FILESYSTEM).await?;
            let mounted: String = proxy
                .call_with_flags(
                    "Mount",
                    zbus::proxy::MethodFlags::ALLOW_INTERACTIVE_AUTH,
                    &(HashMap::<&str, Variant<'_>>::new(),),
                )
                .await?
                .ok_or_else(|| {
                    std::io::Error::other(crate::i18n::tr(
                        "O sistema não retornou o ponto de montagem.",
                    ))
                })?;
            let path = PathBuf::from(mounted);
            if !path.is_absolute() {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "O sistema retornou um ponto de montagem inválido.",
                ))
                .into());
            }
            Ok(if action == Action::Open {
                Outcome::Opened(path)
            } else {
                Outcome::Mounted
            })
        }
        Action::Format {
            filesystem,
            label,
            mode,
        } => {
            if let Some(error) = filesystem.label_error(&label) {
                return Err(std::io::Error::other(crate::i18n::tr(error)).into());
            }
            if !current.can_format() {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "Este volume não pode ser formatado. Verifique se está desmontado e se a unidade é removível.",
                ))
                .into());
            }
            let kind = filesystem.udisks_type();
            let manager = zbus::Proxy::new(
                connection,
                destination,
                format!("{ROOT}/Manager"),
                "org.freedesktop.UDisks2.Manager",
            )
            .await?;
            let (supported, utility): (bool, String) = manager.call("CanFormat", &(kind,)).await?;
            if !supported {
                return Err(std::io::Error::other(crate::i18n::message(
                    "O sistema não pode formatar em {}. Utilitário necessário: {}",
                    &[filesystem.label().to_owned(), utility],
                ))
                .into());
            }

            let proxy =
                zbus::Proxy::new(connection, destination, current.id.as_str(), BLOCK).await?;
            let mut options = HashMap::from([("update-partition-type", Variant::from(true))]);
            if filesystem == FormatFilesystem::Ext4 {
                options.insert("take-ownership", Variant::from(true));
            }
            if mode == FormatMode::Full {
                options.insert("erase", Variant::from("zero"));
            }
            let label = label.trim();
            if !label.is_empty() {
                options.insert("label", Variant::from(label));
            }
            proxy
                .call_with_flags::<_, _, ()>(
                    "Format",
                    zbus::proxy::MethodFlags::ALLOW_INTERACTIVE_AUTH,
                    &(kind, options),
                )
                .await?;
            Ok(Outcome::Formatted)
        }
        Action::Unmount => {
            if !current.can_unmount() {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "Não é possível desmontar este volume do sistema.",
                ))
                .into());
            }
            invoke(connection, destination, &current.id, FILESYSTEM, "Unmount").await?;
            Ok(Outcome::Unmounted(current.mounts.clone()))
        }
        Action::Eject => {
            if !current.can_eject() {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "Esta unidade não permite ejeção segura.",
                ))
                .into());
            }
            let power_off = current.power_off && (!current.optical || !current.ejectable);
            let related: Vec<_> = volumes
                .iter()
                .filter(|v| {
                    if power_off {
                        v.group == current.group
                    } else {
                        v.drive == current.drive
                    }
                })
                .collect();
            if related.iter().any(|v| v.format_job.is_some()) {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "Esta unidade contém um volume em formatação.",
                ))
                .into());
            }
            if related.iter().any(|v| v.protected) {
                return Err(std::io::Error::other(crate::i18n::tr(
                    "Esta unidade contém volumes essenciais do sistema.",
                ))
                .into());
            }
            let removed = related.iter().flat_map(|v| v.mounts.clone()).collect();
            for volume in related {
                if volume.mount().is_some() {
                    invoke(connection, destination, &volume.id, FILESYSTEM, "Unmount").await?;
                }
            }
            invoke(
                connection,
                destination,
                &current.drive,
                DRIVE,
                if power_off { "PowerOff" } else { "Eject" },
            )
            .await?;
            Ok(Outcome::Ejected(removed))
        }
    }
}
async fn cancel_job(
    connection: &zbus::Connection,
    destination: &str,
    selected: &FormatJob,
) -> Result<()> {
    let current = objects(connection, destination).await?;
    let Some(job) = format_job(&current, &selected.volume_id, SystemTime::now()) else {
        return Ok(());
    };
    if job.id != selected.id || job.started != selected.started || !job.cancelable {
        return Err(std::io::Error::other(crate::i18n::tr(
            "A etapa atual da formatação não pode ser cancelada.",
        ))
        .into());
    }
    invoke(connection, destination, &job.id, JOB, "Cancel").await
}

pub fn cancel_format(job: &FormatJob) -> std::result::Result<(), String> {
    zbus::block_on(async {
        let connection = system(Some(Duration::from_secs(30))).await?;
        cancel_job(&connection, DESTINATION, job).await
    })
    .map_err(|error| error.to_string())
}

pub fn execute(volume: &Volume, action: Action) -> std::result::Result<Outcome, String> {
    zbus::block_on(async {
        // Wait for UDisks to finish before releasing the operation lock. A full
        // overwrite can take hours on large or slow drives.
        let timeout = if matches!(
            action,
            Action::Format {
                mode: FormatMode::Full,
                ..
            }
        ) {
            None
        } else {
            Some(Duration::from_secs(180))
        };
        let connection = system(timeout).await?;
        perform(&connection, DESTINATION, volume, action).await
    })
    .or_else(|e| {
        if let Some(zbus::Error::MethodError(name, _, _)) = e.downcast_ref::<zbus::Error>() {
            match name.as_str() {
                "org.freedesktop.UDisks2.Error.NotAuthorizedDismissed" => {
                    return Ok(Outcome::Cancelled);
                }
                "org.freedesktop.UDisks2.Error.Cancelled" => return Ok(Outcome::FormatCancelled),
                _ => {}
            }
        }
        Err(e)
    })
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) fn test_volume(mount: PathBuf) -> Volume {
    Volume {
        id: "/org/freedesktop/UDisks2/block_devices/test1".into(),
        device: "/dev/test1".into(),
        name: "Disco de teste".into(),
        filesystem: "ext4".into(),
        has_filesystem: true,
        format_job: None,
        size: 1024 * 1024 * 1024,
        mounts: vec![mount],
        space: Some(Space {
            total: 1024 * 1024 * 1024,
            available: 512 * 1024 * 1024,
        }),
        visible: true,
        removable: true,
        optical: false,
        protected: false,
        ejectable: false,
        power_off: true,
        format_eligible: true,
        drive: "/org/freedesktop/UDisks2/drives/test".into(),
        group: "test".into(),
        identity: "test".into(),
    }
}
