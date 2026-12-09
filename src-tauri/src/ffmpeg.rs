//! Trouver FFmpeg, le lancer sans fenêtre, et l'attacher à FlashRec (Job Object) :
//! si FlashRec s'arrête, même brutalement, FFmpeg s'arrête aussi.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn find_ffmpeg(custom: &str) -> Option<PathBuf> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if !custom.is_empty() {
        cands.push(PathBuf::from(custom));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            cands.push(d.join("ffmpeg.exe"));
            cands.push(d.join("ffmpeg").join("ffmpeg.exe"));
            cands.push(d.join("resources").join("ffmpeg.exe"));
        }
    }
    if let Ok(path) = std::env::var("PATH") {
        for p in std::env::split_paths(&path) {
            cands.push(p.join("ffmpeg.exe"));
        }
    }
    // installation winget (Gyan)
    if let Ok(la) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(la).join("Microsoft").join("WinGet").join("Packages");
        if let Ok(rd) = std::fs::read_dir(&base) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("Gyan.FFmpeg") {
                    if let Ok(sub) = std::fs::read_dir(e.path()) {
                        for s in sub.flatten() {
                            cands.push(s.path().join("bin").join("ffmpeg.exe"));
                        }
                    }
                }
            }
        }
    }
    cands.into_iter().find(|p| p.is_file())
}

pub fn command(ffmpeg: &PathBuf) -> Command {
    let mut c = Command::new(ffmpeg);
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Lance une commande courte et attend la fin (sortie capturée).
pub fn run(ffmpeg: &PathBuf, args: &[String]) -> std::io::Result<Output> {
    let child = command(ffmpeg).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    tie_to_app(&child);
    child.wait_with_output()
}

static JOB: OnceLock<usize> = OnceLock::new();

pub fn tie_to_app(child: &Child) {
    let job = *JOB.get_or_init(|| unsafe {
        match CreateJobObjectW(None, None) {
            Ok(h) => {
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                h.0 as usize
            }
            Err(_) => 0,
        }
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle() as *mut _));
        }
    }
}

/// Durée d'un fichier (s), lue dans la sortie de « ffmpeg -i ».
pub fn duration(ffmpeg: &PathBuf, file: &std::path::Path) -> Option<f64> {
    let out = run(ffmpeg, &["-hide_banner".into(), "-i".into(), file.to_string_lossy().into()]).ok()?;
    let err = String::from_utf8_lossy(&out.stderr);
    let re = regex::Regex::new(r"Duration: (\d+):(\d+):([\d.]+)").ok()?;
    let c = re.captures(&err)?;
    Some(c[1].parse::<f64>().ok()? * 3600.0 + c[2].parse::<f64>().ok()? * 60.0 + c[3].parse::<f64>().ok()?)
}

pub fn thumbnail(ffmpeg: &PathBuf, video: &std::path::Path, out: &std::path::Path, at: f64) -> bool {
    if let Some(d) = out.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let args: Vec<String> = vec![
        "-y".into(), "-v".into(), "error".into(), "-ss".into(), format!("{at:.2}"), "-i".into(),
        video.to_string_lossy().into(), "-frames:v".into(), "1".into(), "-vf".into(), "scale=544:-2".into(),
        "-q:v".into(), "4".into(), out.to_string_lossy().into(),
    ];
    run(ffmpeg, &args).map(|o| o.status.success()).unwrap_or(false)
}
