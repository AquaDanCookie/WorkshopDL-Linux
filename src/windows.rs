//! Windows-only system calls: the SteamCMD console, shell, sound and folders.

use std::ffi::{c_void, OsStr};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{LocalFree, HANDLE, STILL_ACTIVE, WAIT_TIMEOUT};
use windows_sys::Win32::Media::Multimedia::mciSendStringW;
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
use windows_sys::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows_sys::Win32::System::Console::{ClosePseudoConsole, CreatePseudoConsole, COORD, HPCON};
use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetCurrentProcess, GetExitCodeProcess,
    InitializeProcThreadAttributeList, OpenProcessToken, UpdateProcThreadAttribute,
    WaitForSingleObject, EXTENDED_STARTUPINFO_PRESENT, INFINITE, PROCESS_INFORMATION,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, STARTF_USESTDHANDLES,
    STARTUPINFOEXW,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{MB_OK, SW_SHOWNORMAL};

use crate::console_screen::{Screen, ScreenEvent, HEIGHT, WIDTH};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

unsafe fn from_wide(text: *const u16) -> PathBuf {
    let mut len = 0;
    while *text.add(len) != 0 {
        len += 1;
    }
    PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(
        text, len,
    )))
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// A process in a job object, so its children end with it and with this app.
pub struct Child {
    process: Arc<OwnedHandle>,
    job: Arc<OwnedHandle>,
}

impl Child {
    pub fn try_wait(&mut self) -> io::Result<Option<u32>> {
        let running = unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) };
        if running == WAIT_TIMEOUT || active_processes(&self.job) > 0 {
            return Ok(None);
        }
        self.exit_code().map(Some)
    }

    pub fn wait(&mut self) -> io::Result<u32> {
        wait_for_job(&self.process, &self.job);
        self.exit_code()
    }

    fn exit_code(&self) -> io::Result<u32> {
        let mut code = STILL_ACTIVE as u32;
        check(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) })?;
        Ok(code)
    }

    pub fn kill(&mut self) -> io::Result<()> {
        check(unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) })
    }
}

fn active_processes(job: &OwnedHandle) -> u32 {
    unsafe {
        let mut usage: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
        QueryInformationJobObject(
            job.as_raw_handle(),
            JobObjectBasicAccountingInformation,
            (&raw mut usage).cast(),
            size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            null_mut(),
        );
        usage.ActiveProcesses
    }
}

/// SteamCMD can replace itself with a new process after an update, so the end
/// of the first process is not the end of the program.
fn wait_for_job(process: &OwnedHandle, job: &OwnedHandle) {
    unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
    while active_processes(job) > 0 {
        thread::sleep(Duration::from_millis(50));
    }
}

/// The keyboard side of the pseudo console.
#[derive(Clone)]
pub struct ConsoleInput {
    pipe: Arc<Mutex<File>>,
    screen: Arc<Mutex<Screen>>,
}

impl ConsoleInput {
    pub fn send_line(&self, text: &str, secret: bool) -> io::Result<()> {
        // Registered first, because the echo can arrive before write returns.
        self.screen.lock().unwrap().typed(text, secret);
        self.write(&format!("{text}\r"))
    }

    fn write(&self, text: &str) -> io::Result<()> {
        let mut pipe = self.pipe.lock().unwrap();
        pipe.write_all(text.as_bytes())?;
        pipe.flush()
    }
}

pub struct ConsoleOutput {
    pipe: File,
    input: ConsoleInput,
}

impl ConsoleOutput {
    /// Read until the process ends, passing on every screen event.
    pub fn read_events(mut self, mut on_event: impl FnMut(ScreenEvent)) {
        let mut raw = Vec::new();
        let mut text = String::new();
        let mut chunk = [0u8; 16 * 1024];
        while let Ok(read) = self.pipe.read(&mut chunk) {
            if read == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..read]);
            crate::util::decode_utf8_prefix(&mut raw, &mut text);
            let events = self.input.screen.lock().unwrap().feed(&text);
            text.clear();
            for event in events {
                match event {
                    ScreenEvent::Reply(reply) => {
                        let _ = self.input.write(reply);
                    }
                    event => on_event(event),
                }
            }
        }
        let events = self.input.screen.lock().unwrap().finish();
        events.into_iter().for_each(on_event);
    }
}

struct PseudoConsole(HPCON);

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        unsafe { ClosePseudoConsole(self.0) };
    }
}

fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write): (HANDLE, HANDLE) = (null_mut(), null_mut());
    unsafe {
        check(CreatePipe(&mut read, &mut write, null(), 0))?;
        Ok((
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        ))
    }
}

fn kill_on_close_job() -> io::Result<OwnedHandle> {
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let job = OwnedHandle::from_raw_handle(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        check(SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ))?;
        Ok(job)
    }
}

/// SteamCMD has no escape for a double quote, so one cannot be passed on.
fn command_line(program: &Path, args: &[String]) -> io::Result<String> {
    let mut line = format!("\"{}\"", program.display());
    for arg in args {
        if arg.contains(['"', '\0', '\r', '\n']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the user name contains a character SteamCMD cannot take",
            ));
        }
        line.push(' ');
        if arg.is_empty() || arg.contains(char::is_whitespace) {
            line.push_str(&format!("\"{arg}\""));
        } else {
            line.push_str(arg);
        }
    }
    Ok(line)
}

/// Start a console program without a window. SteamCMD holds back its prompts
/// when it writes to a pipe, so it gets a pseudo console.
pub fn spawn_console(
    program: &Path,
    args: &[String],
    dir: &Path,
) -> io::Result<(Child, ConsoleInput, ConsoleOutput)> {
    let mut command = wide(command_line(program, args)?);
    let application = wide(program);
    let directory = wide(dir);
    let job = Arc::new(kill_on_close_job()?);
    let (input_read, input_write) = pipe()?;
    let (output_read, output_write) = pipe()?;

    let size = COORD {
        X: WIDTH as i16,
        Y: HEIGHT as i16,
    };
    let mut console: HPCON = 0;
    let result = unsafe {
        CreatePseudoConsole(
            size,
            input_read.as_raw_handle(),
            output_write.as_raw_handle(),
            0,
            &mut console,
        )
    };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    let console = PseudoConsole(console);
    drop((input_read, output_write));

    let input = ConsoleInput {
        pipe: Arc::new(Mutex::new(File::from(input_write))),
        screen: Arc::new(Mutex::new(Screen::new())),
    };
    let output = ConsoleOutput {
        pipe: File::from(output_read),
        input: input.clone(),
    };

    let mut attributes_size = 0;
    unsafe { InitializeProcThreadAttributeList(null_mut(), 2, 0, &mut attributes_size) };
    let mut attributes = vec![0usize; attributes_size.div_ceil(size_of::<usize>())];
    let attributes = attributes.as_mut_ptr().cast::<c_void>();
    let job_handle = job.as_raw_handle();
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    unsafe {
        check(InitializeProcThreadAttributeList(
            attributes,
            2,
            0,
            &mut attributes_size,
        ))?;
        let started = check(UpdateProcThreadAttribute(
            attributes,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            console.0 as *const c_void,
            size_of::<HPCON>(),
            null_mut(),
            null(),
        ))
        .and_then(|()| {
            check(UpdateProcThreadAttribute(
                attributes,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                (&raw const job_handle).cast(),
                size_of::<HANDLE>(),
                null_mut(),
                null(),
            ))
        })
        .and_then(|()| {
            let mut startup: STARTUPINFOEXW = std::mem::zeroed();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // Empty handles keep a redirected stdout of this app out of the child.
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.lpAttributeList = attributes;
            check(CreateProcessW(
                application.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT,
                null(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            ))
        });
        DeleteProcThreadAttributeList(attributes);
        started?;
        drop(OwnedHandle::from_raw_handle(info.hThread));
    }
    let process = Arc::new(unsafe { OwnedHandle::from_raw_handle(info.hProcess) });

    // The output pipe only reaches its end once the pseudo console is closed.
    let watched = (process.clone(), Arc::downgrade(&job));
    thread::Builder::new()
        .name("steamcmd-exit".to_string())
        .spawn(move || {
            let (process, job) = watched;
            unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
            // Only a weak reference, so that dropping Child still closes the job.
            while job.upgrade().is_some_and(|job| active_processes(&job) > 0) {
                thread::sleep(Duration::from_millis(50));
            }
            drop(console);
        })?;
    Ok((Child { process, job }, input, output))
}

/// Open a folder or an https link with the program Windows has set for it.
pub fn shell_open(target: &OsStr) {
    let target = wide(target);
    let _ = thread::Builder::new()
        .name("shell-open".to_string())
        .spawn(move || unsafe {
            CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
            ShellExecuteW(
                null_mut(),
                wide("open").as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        });
}

fn mci(command: &str) -> bool {
    unsafe { mciSendStringW(wide(command).as_ptr(), null_mut(), 0, null_mut()) == 0 }
}

/// Load a sound file into the Windows media interface on this thread.
fn open_sound(path: &Path) -> bool {
    mci(&format!(
        "open \"{}\" type mpegvideo alias finish",
        path.display()
    ))
}

pub fn play_sound(path: &Path) -> bool {
    if !open_sound(path) {
        return false;
    }
    let played = mci("play finish wait");
    mci("close finish");
    played
}

pub fn beep() {
    unsafe { MessageBeep(MB_OK) };
}

pub fn fonts_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("Fonts")
}

pub fn local_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(|value| PathBuf::from(value).join("WorkshopDL"))
}

/// SteamCMD refuses to run from a path with non-English characters, so a data
/// folder with such a path needs its SteamCMD somewhere else.
pub fn ascii_steamcmd_dir() -> Option<PathBuf> {
    if let Some(dir) = local_data_dir().filter(|dir| dir.to_string_lossy().is_ascii()) {
        return Some(dir.join("steamcmd"));
    }
    let shared = PathBuf::from(std::env::var_os("ProgramData")?);
    let sid = current_user_sid().ok()?;
    let dir = shared.join(format!("WorkshopDL-{sid}"));
    private_dir(&dir, &sid).ok()?;
    Some(dir.join("steamcmd"))
}

fn current_user_sid() -> io::Result<String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let token = OwnedHandle::from_raw_handle(token);
        let mut buffer = [0usize; 32];
        let mut size = 0;
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(&buffer) as u32,
            &mut size,
        ))?;
        sid_text((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

unsafe fn sid_text(sid: *mut c_void) -> io::Result<String> {
    let mut text = null_mut();
    check(ConvertSidToStringSidW(sid, &mut text))?;
    let sid = from_wide(text).to_string_lossy().into_owned();
    LocalFree(text.cast());
    Ok(sid)
}

/// Create a folder only this user can enter. ProgramData is open to every
/// account, so an existing folder has to belong to the user already.
fn private_dir(path: &Path, sid: &str) -> io::Result<()> {
    let name = wide(path);
    unsafe {
        let mut descriptor = null_mut();
        let rules = wide(format!(
            "O:{sid}D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})"
        ));
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            rules.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            null_mut(),
        ))?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let created = check(CreateDirectoryW(name.as_ptr(), &attributes));
        LocalFree(descriptor);
        match created {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }

        let mut owner = null_mut();
        let mut descriptor = null_mut();
        let status = GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        );
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let owner = sid_text(owner);
        LocalFree(descriptor);
        if owner? != sid || fs::symlink_metadata(path)?.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the folder belongs to another user",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Instant;

    fn cmd() -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe")
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn quotes_arguments_for_steamcmd() {
        let program = Path::new(r"C:\My Files\steamcmd.exe");
        assert_eq!(
            command_line(program, &args(&["+login", "some user"])).unwrap(),
            r#""C:\My Files\steamcmd.exe" +login "some user""#
        );
        assert!(command_line(program, &args(&["a\" +quit"])).is_err());
    }

    #[test]
    fn console_delivers_a_prompt_before_it_is_answered() {
        let args = args(&["/d", "/v:on", "/c", "set /p X=password: & echo done"]);
        let (mut child, input, output) =
            spawn_console(&cmd(), &args, &std::env::temp_dir()).unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || output.read_events(|event| drop(tx.send(event))));
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while let Ok(event) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            if event == ScreenEvent::Tail("password:".to_string()) {
                input.send_line("hunter22", true).unwrap();
            }
            seen.push(event);
        }
        assert_eq!(child.wait().unwrap(), 0);
        assert!(
            seen.contains(&ScreenEvent::Line("done".to_string())),
            "{seen:?}"
        );
        assert!(!format!("{seen:?}").contains("hunter22"), "{seen:?}");
    }

    #[test]
    fn killing_the_job_ends_child_processes() {
        let args = args(&["/d", "/c", "ping -n 60 127.0.0.1"]);
        let (mut child, _input, output) =
            spawn_console(&cmd(), &args, &std::env::temp_dir()).unwrap();
        let reader = thread::spawn(move || output.read_events(|_| {}));
        thread::sleep(Duration::from_secs(1));
        assert!(child.try_wait().unwrap().is_none());
        let started = Instant::now();
        child.kill().unwrap();
        child.wait().unwrap();
        reader.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn private_folder_can_be_created_and_reused() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
        let dir = std::env::temp_dir().join(format!("workshopdl-private-{}", std::process::id()));
        private_dir(&dir, &sid).unwrap();
        private_dir(&dir, &sid).unwrap();
        fs::write(dir.join("file"), b"x").unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finish_sound_is_a_file_windows_can_open() {
        let sound = Path::new(env!("CARGO_MANIFEST_DIR")).join("Project/sounds/finish.mp3");
        let opened = open_sound(&sound);
        mci("close finish");
        eprintln!("finish sound opened: {opened}");
    }
}
