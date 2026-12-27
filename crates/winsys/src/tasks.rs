//! Scheduled tasks: how a program that is not elevated has a fixed, narrow job done with
//! administrator rights, without a UAC prompt each time.
//!
//! An elevated process registers a task once (one UAC prompt). The task names an executable and
//! fixed arguments and runs as the current user with the highest rights the account has. From
//! then on the same user may start it on demand (`schtasks /Run`) without a prompt, and it does
//! exactly what it was registered to do: the caller cannot hand it arguments or a different
//! program. That is safe only while nobody but an administrator can replace the executable, so
//! callers register tasks only for a copy installed under Program Files.
//!
//! A second kind runs with the least rights: the elevated update helper uses one to start the app
//! again as the user, not elevated.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameSamCompatible};
use windows::core::PWSTR;

use crate::util::{system32_dir, xml_escape};

/// Process creation flag: no console window.
pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// File share mode: others may read, but not write, rename or delete.
const FILE_SHARE_READ: u32 = 0x1;

/// The rights a task runs with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunLevel {
    /// The highest the account has: elevated for an administrator.
    Highest,
    /// The user's ordinary rights, also when started from an elevated process.
    Least,
}

/// A task to register.
pub struct TaskSpec<'a> {
    /// The task's name in the root folder of the task library.
    pub name: &'a str,
    pub description: &'a str,
    pub exe: &'a Path,
    /// Fixed arguments.
    pub args: &'a str,
    pub run_level: RunLevel,
}

/// Whether a task of this name exists.
pub fn exists(name: &str) -> bool {
    schtasks().args(["/Query", "/TN", name]).output().is_ok_and(|output| output.status.success())
}

/// Registers (or replaces) a task that runs only when started. A [`RunLevel::Highest`] task
/// needs an elevated caller; on failure returns what `schtasks` reported.
pub fn register(spec: &TaskSpec<'_>) -> Result<(), String> {
    let user = current_user().ok_or("cannot determine the current user name")?;
    let definition = TaskFile::create(&task_xml(&user, spec))?;
    let output = schtasks()
        .args(["/Create", "/TN", spec.name, "/XML"])
        .arg(&definition.path)
        .arg("/F")
        .output()
        .map_err(|e| format!("cannot run schtasks.exe: {e}"))?;
    if output.status.success() { Ok(()) } else { Err(failure_text(&output)) }
}

/// Starts a registered task now and returns at once; the task runs on its own.
pub fn run(name: &str) -> Result<(), String> {
    let output = schtasks().args(["/Run", "/TN", name]).output().map_err(|e| format!("cannot run schtasks.exe: {e}"))?;
    if output.status.success() { Ok(()) } else { Err(failure_text(&output)) }
}

/// Removes a task. Succeeds if it did not exist.
pub fn delete(name: &str) -> Result<(), String> {
    let output = schtasks().args(["/Delete", "/TN", name, "/F"]).output().map_err(|e| format!("cannot run schtasks.exe: {e}"))?;
    if output.status.success() || !exists(name) { Ok(()) } else { Err(failure_text(&output)) }
}

/// `schtasks.exe` from the system directory, set up to run without a console window.
fn schtasks() -> Command {
    let mut command = Command::new(system32_dir().join("schtasks.exe"));
    command.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null());
    command
}

/// What the tool said when it failed: its error output, else its normal output, else the exit code.
pub(crate) fn failure_text(output: &Output) -> String {
    let text = [&output.stderr, &output.stdout].into_iter().map(|bytes| decode_oem(bytes).trim().to_owned()).find(|text| !text.is_empty());
    text.unwrap_or_else(|| format!("the tool failed ({})", output.status))
}

/// Decodes console output, which is in the system's OEM code page.
pub(crate) fn decode_oem(bytes: &[u8]) -> String {
    // More than enough for an error message, and keeps the lengths far inside what the API takes.
    let bytes = bytes.get(..bytes.len().min(64 * 1024)).unwrap_or_default();
    if bytes.is_empty() {
        return String::new();
    }
    // SAFETY: the input slice is valid for its length; without an output buffer the call only measures.
    let needed = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None) }.max(0) as usize;
    let mut text = vec![0u16; needed];
    // SAFETY: both slices are valid for their lengths, which the wrapper passes along.
    let written = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut text)) }.max(0) as usize;
    match text.get(..written) {
        Some(text) if written > 0 => String::from_utf16_lossy(text),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// The current user as `DOMAIN\user` (for a local account the domain is the computer name).
pub fn current_user() -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut len = buffer.len() as u32;
    // SAFETY: the buffer is valid for `len` UTF-16 units and `len` is a valid in/out pointer.
    let found = unsafe { GetUserNameExW(NameSamCompatible, Some(PWSTR(buffer.as_mut_ptr())), &mut len) };
    let name = String::from_utf16_lossy(buffer.get(..len as usize)?);
    (found != 0 && !name.is_empty()).then_some(name)
}

/// The task definition file, deleted when dropped.
///
/// The file lies in the user's temporary directory, where programs that are not elevated can write too. So after
/// writing, it is reopened in a way that denies writing, renaming and deleting, and its content is checked; the handle
/// stays open while `schtasks` reads the file, so nothing can swap in a different task for the elevated registration.
struct TaskFile {
    path: PathBuf,
    lock: Option<File>,
}

impl TaskFile {
    fn create(xml: &str) -> Result<Self, String> {
        // UTF-16 LE with a byte order mark, as the XML declaration says.
        let bytes: Vec<u8> = std::iter::once(0xFEFFu16).chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_nanos()).unwrap_or_default();
        let path = std::env::temp_dir().join(format!("pluginkeeper-task-{}-{stamp}.xml", std::process::id()));
        let describe = |e: std::io::Error| format!("cannot write the task definition to {}: {e}", path.display());

        let mut created = OpenOptions::new().write(true).create_new(true).open(&path).map_err(describe)?;
        // From here on the file is ours to remove, also when a later step fails.
        let mut file = Self { path: path.clone(), lock: None };
        created.write_all(&bytes).map_err(describe)?;
        drop(created);

        let mut lock = OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path).map_err(describe)?;
        let mut on_disk = Vec::with_capacity(bytes.len());
        lock.read_to_end(&mut on_disk).map_err(describe)?;
        if on_disk != bytes {
            return Err(format!("the task definition {} was changed by another program", path.display()));
        }
        file.lock = Some(lock);
        Ok(file)
    }
}

impl Drop for TaskFile {
    fn drop(&mut self) {
        // Close our handle first: it denies deletion.
        self.lock = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The task definition: no trigger (it runs when started), as `user`, at the given run level.
fn task_xml(user: &str, spec: &TaskSpec<'_>) -> String {
    let user = xml_escape(user);
    let arguments = if spec.args.trim().is_empty() { String::new() } else { format!("\n      <Arguments>{}</Arguments>", xml_escape(spec.args)) };
    let run_level = match spec.run_level {
        RunLevel::Highest => "HighestAvailable",
        RunLevel::Least => "LeastPrivilege",
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>{description}</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>{run_level}</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>{arguments}
    </Exec>
  </Actions>
</Task>
"#,
        description = xml_escape(spec.description),
        command = xml_escape(&spec.exe.to_string_lossy()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec<'a>(exe: &'a Path, args: &'a str, run_level: RunLevel) -> TaskSpec<'a> {
        TaskSpec { name: "test", description: "Repairs <Typora> & more", exe, args, run_level }
    }

    #[test]
    fn task_definition_holds_the_escaped_values() {
        let exe = Path::new(r"C:\Program Files\R&D <x>\pluginkeeper.exe");
        let xml = task_xml(r"PC\Tom & Co", &spec(exe, "--elevated-repair", RunLevel::Highest));
        assert!(xml.starts_with(r#"<?xml version="1.0" encoding="UTF-16"?>"#));
        assert!(xml.contains(r"<UserId>PC\Tom &amp; Co</UserId>"));
        assert!(xml.contains(r"<Command>C:\Program Files\R&amp;D &lt;x&gt;\pluginkeeper.exe</Command>"));
        assert!(xml.contains("<Arguments>--elevated-repair</Arguments>"));
        assert!(xml.contains("<Description>Repairs &lt;Typora&gt; &amp; more</Description>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<Triggers />"), "runs only when started");
        assert!(task_xml("PC\\u", &spec(exe, "", RunLevel::Least)).contains("<RunLevel>LeastPrivilege</RunLevel>"));
        assert!(!task_xml("PC\\u", &spec(exe, "  ", RunLevel::Least)).contains("<Arguments>"));
        // Nothing unescaped from the inputs can open or close an element.
        assert!(!xml.contains("<x>") && !xml.contains("<Typora>"));
    }

    #[test]
    fn task_file_is_utf16_with_bom_and_removed_afterwards() {
        let file = TaskFile::create("<Task>ä</Task>").expect("temp file");
        let path = file.path.clone();
        let bytes = std::fs::read(&path).expect("readable while held");
        assert_eq!(bytes.get(..4), Some(&[0xFF, 0xFE, b'<', 0][..]));
        // While the definition is held nobody can replace it.
        assert!(std::fs::write(&path, b"other").is_err());
        assert!(std::fs::remove_file(&path).is_err());
        drop(file);
        assert!(!path.exists());
    }

    /// Lets the Task Scheduler parse the definition into an in-memory task, which checks it against the schema.
    /// Nothing is registered: `NewTask` only creates an empty definition object.
    #[test]
    #[ignore = "talks to the live system"]
    fn task_scheduler_accepts_the_definition() {
        let user = current_user().expect("user name");
        let exe = Path::new(r"C:\Program Files\Plugin Keeper for Typora\pluginkeeper.exe");
        for level in [RunLevel::Highest, RunLevel::Least] {
            let file = TaskFile::create(&task_xml(&user, &spec(exe, "--elevated-repair", level))).expect("temp file");
            let script = concat!(
                "$s = New-Object -ComObject Schedule.Service; $s.Connect(); $t = $s.NewTask(0); ",
                "$t.XmlText = [IO.File]::ReadAllText($env:PLUGINKEEPER_TASK_XML); ",
                "'path=' + $t.Actions.Item(1).Path; 'runlevel=' + $t.Principal.RunLevel; 'triggers=' + $t.Triggers.Count",
            );
            let output = Command::new(system32_dir().join(r"WindowsPowerShell\v1.0\powershell.exe"))
                .args(["-NoProfile", "-NonInteractive", "-Command", script])
                .env("PLUGINKEEPER_TASK_XML", &file.path)
                .output()
                .expect("powershell runs");
            let (stdout, stderr) = (decode_oem(&output.stdout), decode_oem(&output.stderr));
            println!("{stdout}{stderr}");
            assert!(output.status.success() && stderr.trim().is_empty(), "the Task Scheduler rejected the definition");
            assert!(stdout.contains(&format!("path={}", exe.display())));
            assert!(stdout.contains(if level == RunLevel::Highest { "runlevel=1" } else { "runlevel=0" }));
            assert!(stdout.contains("triggers=0"));
        }
    }

    #[test]
    fn oem_text_is_decoded() {
        assert_eq!(decode_oem(b"ERROR: Access is denied.\r\n").trim(), "ERROR: Access is denied.");
        assert_eq!(decode_oem(b""), "");
    }
}
