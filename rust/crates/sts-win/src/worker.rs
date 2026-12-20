use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use sts_core::models::{OcrDocument, PointI, RawBgraImage};
use sts_core::ocr::{OcrEngine, OcrOptions, OcrOutcome};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
    FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Memory::{
    CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ,
    FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, OpenProcess, ResetEvent, SetEvent, TerminateProcess,
    WaitForSingleObject, CREATE_NO_WINDOW, INFINITE, PROCESS_SYNCHRONIZE,
};

use crate::win_util::{to_wide, trim_working_set};

const REQ_SHUTDOWN: u8 = 0;
const REQ_ENCODED: u8 = 1;
const REQ_RAW_SHARED: u8 = 2;

const RES_PARTIAL: u8 = 1;
const RES_FINAL: u8 = 2;
const RES_CANCELED: u8 = 3;
const RES_ERROR: u8 = 4;

const IDLE_TIMEOUT_SECS: u64 = 60;

struct PipeHandle(HANDLE);
unsafe impl Send for PipeHandle {}

impl PipeHandle {
    fn write_all(&self, mut buf: &[u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut written = 0u32;
            unsafe {
                WriteFile(self.0, Some(buf), Some(&mut written), None)
                    .map_err(|e| format!("WriteFile: {e}"))?;
            }
            if written == 0 {
                return Err("Pipe closed while writing".into());
            }
            buf = &buf[written as usize..];
        }
        Ok(())
    }

    fn read_exact(&self, mut buf: &mut [u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut read = 0u32;
            unsafe {
                ReadFile(self.0, Some(buf), Some(&mut read), None)
                    .map_err(|e| format!("ReadFile: {e}"))?;
            }
            if read == 0 {
                return Err("EOF".into());
            }
            buf = &mut buf[read as usize..];
        }
        Ok(())
    }

    fn write_u8(&self, v: u8) -> Result<(), String> { self.write_all(&[v]) }
    fn write_u32(&self, v: u32) -> Result<(), String> { self.write_all(&v.to_le_bytes()) }
    fn write_i32(&self, v: i32) -> Result<(), String> { self.write_all(&v.to_le_bytes()) }
    fn write_f32(&self, v: f32) -> Result<(), String> { self.write_all(&v.to_le_bytes()) }
    fn write_str(&self, s: &str) -> Result<(), String> {
        let b = s.as_bytes();
        self.write_u32(b.len() as u32)?;
        self.write_all(b)
    }

    fn read_u8(&self) -> Result<u8, String> { let mut b = [0u8; 1]; self.read_exact(&mut b)?; Ok(b[0]) }
    fn read_u32(&self) -> Result<u32, String> { let mut b = [0u8; 4]; self.read_exact(&mut b)?; Ok(u32::from_le_bytes(b)) }
    fn read_i32(&self) -> Result<i32, String> { let mut b = [0u8; 4]; self.read_exact(&mut b)?; Ok(i32::from_le_bytes(b)) }
    fn read_f32(&self) -> Result<f32, String> { let mut b = [0u8; 4]; self.read_exact(&mut b)?; Ok(f32::from_le_bytes(b)) }
    fn read_bytes(&self) -> Result<Vec<u8>, String> {
        let len = self.read_u32()? as usize;
        let mut buf = vec![0u8; len];
        self.read_exact(&mut buf)?;
        Ok(buf)
    }
    fn read_str(&self) -> Result<String, String> {
        let b = self.read_bytes()?;
        String::from_utf8(b).map_err(|e| format!("utf8: {e}"))
    }
}

impl Drop for PipeHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe { let _ = CloseHandle(self.0); }
        }
    }
}

struct EventHandle(HANDLE);
unsafe impl Send for EventHandle {}
unsafe impl Sync for EventHandle {}
impl Drop for EventHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe { let _ = CloseHandle(self.0); }
        }
    }
}

static HW_ACCEL_ENABLED: AtomicBool = AtomicBool::new(false);

pub fn set_hardware_acceleration(enabled: bool) {
    let prev = HW_ACCEL_ENABLED.swap(enabled, Ordering::Relaxed);
    if prev != enabled {
        shutdown_worker();
    }
}

struct WorkerClient {
    pipe: PipeHandle,
    cancel_event: Arc<EventHandle>,
    child: Child,
}

impl WorkerClient {
    fn spawn() -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let pipe_name = format!(r"\\.\pipe\ScreenToSearch.RustOcr.{pid}.{id}");
        let cancel_name = format!("ScreenToSearch.RustOcrCancel.{pid}.{id}");

        let pipe_w = to_wide(&pipe_name);
        let cancel_w = to_wide(&cancel_name);

        let h_cancel = unsafe {
            CreateEventW(None, true, false, PCWSTR(cancel_w.as_ptr()))
                .map_err(|e| format!("CreateEventW: {e}"))?
        };
        let cancel_event = Arc::new(EventHandle(h_cancel));

        let h_pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(pipe_w.as_ptr()),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                262_144,
                262_144,
                0,
                None,
            )
        };
        if h_pipe == INVALID_HANDLE_VALUE {
            return Err("CreateNamedPipeW failed".into());
        }
        let pipe = PipeHandle(h_pipe);

        let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
        let hw_accel = if HW_ACCEL_ENABLED.load(Ordering::Relaxed) { "1" } else { "0" };
        let child = Command::new(exe)
            .arg("--ocr-worker")
            .arg(&pipe_name)
            .arg(&cancel_name)
            .arg(pid.to_string())
            .env("SCREEN_TO_SEARCH_HW_ACCEL", hw_accel)
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn()
            .map_err(|e| format!("spawn worker: {e}"))?;

        unsafe {
            let _ = ConnectNamedPipe(pipe.0, None);
        }

        Ok(Self { pipe, cancel_event, child })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn recognize_encoded(
        &self,
        bytes: &[u8],
        opts: OcrOptions,
        focus: Option<PointI>,
        on_partial: &mut Option<&mut dyn FnMut(OcrDocument)>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<OcrOutcome, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }
        unsafe { let _ = ResetEvent(self.cancel_event.0); }
        let stop_watch = Arc::new(AtomicBool::new(false));
        let watcher = start_cancel_forwarder(cancel.clone(), self.cancel_event.clone(), stop_watch.clone());

        self.pipe.write_u8(REQ_ENCODED)?;
        self.pipe.write_i32(opts.max_side)?;
        self.pipe.write_u8(if opts.include_characters { 1 } else { 0 })?;
        if let Some(fp) = focus {
            self.pipe.write_u8(1)?;
            self.pipe.write_i32(fp.x)?;
            self.pipe.write_i32(fp.y)?;
        } else {
            self.pipe.write_u8(0)?;
        }
        self.pipe.write_u32(bytes.len() as u32)?;
        self.pipe.write_all(bytes)?;

        let res = self.read_responses(on_partial, cancel);
        stop_watch.store(true, Ordering::Relaxed);
        let _ = watcher.join();
        res
    }

    fn recognize_raw(
        &self,
        img: &RawBgraImage,
        opts: OcrOptions,
        focus: Option<PointI>,
        on_partial: &mut Option<&mut dyn FnMut(OcrDocument)>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<OcrOutcome, String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("CANCELED".into());
        }
        unsafe { let _ = ResetEvent(self.cancel_event.0); }

        static MAP_ID: AtomicU64 = AtomicU64::new(1);
        let map_name = format!(
            "Local\\ScreenToSearch.Frame.{}.{}",
            std::process::id(),
            MAP_ID.fetch_add(1, Ordering::Relaxed)
        );
        let map_w = to_wide(&map_name);
        let byte_len = img.height as usize * img.stride;

        let hmap = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                (byte_len >> 32) as u32,
                (byte_len & 0xFFFF_FFFF) as u32,
                PCWSTR(map_w.as_ptr()),
            )
            .map_err(|e| format!("CreateFileMappingW: {e}"))?
        };
        let view = unsafe { MapViewOfFile(hmap, FILE_MAP_WRITE, 0, 0, byte_len) };
        if view.Value.is_null() {
            unsafe { let _ = CloseHandle(hmap); }
            return Err("MapViewOfFile failed".into());
        }
        unsafe {
            ptr::copy_nonoverlapping(img.data.as_ptr(), view.Value as *mut u8, byte_len);
            let _ = UnmapViewOfFile(view);
        }

        let stop_watch = Arc::new(AtomicBool::new(false));
        let watcher = start_cancel_forwarder(cancel.clone(), self.cancel_event.clone(), stop_watch.clone());

        let send_res = (|| -> Result<(), String> {
            self.pipe.write_u8(REQ_RAW_SHARED)?;
            self.pipe.write_i32(opts.max_side)?;
            self.pipe.write_u8(if opts.include_characters { 1 } else { 0 })?;
            if let Some(fp) = focus {
                self.pipe.write_u8(1)?;
                self.pipe.write_i32(fp.x)?;
                self.pipe.write_i32(fp.y)?;
            } else {
                self.pipe.write_u8(0)?;
            }
            self.pipe.write_str(&map_name)?;
            self.pipe.write_u32(img.width)?;
            self.pipe.write_u32(img.height)?;
            self.pipe.write_u32(img.stride as u32)?;
            Ok(())
        })();

        let res = match send_res {
            Ok(()) => self.read_responses(on_partial, cancel),
            Err(e) => Err(e),
        };

        stop_watch.store(true, Ordering::Relaxed);
        let _ = watcher.join();
        unsafe { let _ = CloseHandle(hmap); }
        res
    }

    fn read_responses(
        &self,
        on_partial: &mut Option<&mut dyn FnMut(OcrDocument)>,
        cancel: &Arc<AtomicBool>,
    ) -> Result<OcrOutcome, String> {
        loop {
            let tag = self.pipe.read_u8()?;
            match tag {
                RES_PARTIAL => {
                    let json = self.pipe.read_bytes()?;
                    let doc: OcrDocument =
                        serde_json::from_slice(&json).map_err(|e| format!("partial json: {e}"))?;
                    if !cancel.load(Ordering::Relaxed) {
                        if let Some(cb) = on_partial.as_mut() {
                            cb(doc);
                        }
                    }
                }
                RES_FINAL => {
                    let db_net_ms = self.pipe.read_f32()?;
                    let detect_ms = self.pipe.read_f32()?;
                    let block_count = self.pipe.read_u32()? as usize;
                    let json = self.pipe.read_bytes()?;
                    let doc: OcrDocument =
                        serde_json::from_slice(&json).map_err(|e| format!("final json: {e}"))?;
                    if cancel.load(Ordering::Relaxed) {
                        return Err("CANCELED".into());
                    }
                    return Ok(OcrOutcome {
                        document: doc,
                        db_net_ms,
                        detect_ms,
                        block_count,
                    });
                }
                RES_CANCELED => return Err("CANCELED".into()),
                RES_ERROR => {
                    let msg = self.pipe.read_str()?;
                    return Err(msg);
                }
                other => return Err(format!("Unknown worker response tag {other}")),
            }
        }
    }
}

impl Drop for WorkerClient {
    fn drop(&mut self) {
        unsafe { let _ = SetEvent(self.cancel_event.0); }
        let _ = self.pipe.write_u8(REQ_SHUTDOWN);
        for _ in 0..25 {
            if !self.is_alive() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_cancel_forwarder(
    cancel: Arc<AtomicBool>,
    event: Arc<EventHandle>,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            if cancel.load(Ordering::Relaxed) {
                unsafe { let _ = SetEvent(event.0); }
                break;
            }
            std::thread::sleep(Duration::from_millis(8));
        }
    })
}

struct ServiceState {
    worker: Option<WorkerClient>,
    last_use: Instant,
    generation: u64,
}

static SERVICE: OnceLock<Mutex<ServiceState>> = OnceLock::new();

fn service() -> &'static Mutex<ServiceState> {
    SERVICE.get_or_init(|| {
        Mutex::new(ServiceState {
            worker: None,
            last_use: Instant::now(),
            generation: 0,
        })
    })
}

pub fn is_worker_loaded() -> bool {
    let mut guard = service().lock().unwrap();
    guard.worker.as_mut().is_some_and(|w| w.is_alive())
}

pub fn shutdown_worker() {
    let mut guard = service().lock().unwrap();
    guard.generation += 1;
    guard.worker = None;
}

/// Spawns the OCR worker process ahead of time on a background thread (e.g. while holding
/// the activation shortcut) so cold-start latency is hidden behind the hold duration.
pub fn prewarm_async() {
    std::thread::spawn(|| {
        let Ok(mut guard) = service().try_lock() else {
            return;
        };
        if guard.worker.as_mut().is_some_and(|w| w.is_alive()) {
            return;
        }
        if let Ok(client) = WorkerClient::spawn() {
            guard.worker = Some(client);
            guard.last_use = Instant::now();
            guard.generation += 1;
            let generation = guard.generation;
            drop(guard);
            schedule_idle_release(generation);
        }
    });
}

fn schedule_idle_release(generation: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(IDLE_TIMEOUT_SECS));
        let mut guard = service().lock().unwrap();
        if guard.generation == generation && guard.last_use.elapsed() >= Duration::from_secs(IDLE_TIMEOUT_SECS) {
            guard.worker = None;
            trim_working_set();
        }
    });
}

pub fn recognize_encoded(
    bytes: &[u8],
    opts: OcrOptions,
    focus: Option<PointI>,
    mut on_partial: Option<&mut dyn FnMut(OcrDocument)>,
    cancel: &Arc<AtomicBool>,
) -> Result<OcrOutcome, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("CANCELED".into());
    }
    let mut guard = service().lock().unwrap();
    guard.generation += 1;
    let generation = guard.generation;

    let res = (|| -> Result<OcrOutcome, String> {
        if !guard.worker.as_mut().is_some_and(|w| w.is_alive()) {
            guard.worker = Some(WorkerClient::spawn()?);
        }
        let r = guard
            .worker
            .as_ref()
            .unwrap()
            .recognize_encoded(bytes, opts, focus, &mut on_partial, cancel);
        match r {
            Ok(v) => Ok(v),
            Err(e) if e == "CANCELED" => Err(e),
            Err(_) if !cancel.load(Ordering::Relaxed) => {
                guard.worker = Some(WorkerClient::spawn()?);
                guard
                    .worker
                    .as_ref()
                    .unwrap()
                    .recognize_encoded(bytes, opts, focus, &mut on_partial, cancel)
            }
            Err(e) => Err(e),
        }
    })();

    guard.last_use = Instant::now();
    schedule_idle_release(generation);
    res
}

pub fn recognize_raw(
    img: &RawBgraImage,
    opts: OcrOptions,
    focus: Option<PointI>,
    mut on_partial: Option<&mut dyn FnMut(OcrDocument)>,
    cancel: &Arc<AtomicBool>,
) -> Result<OcrOutcome, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("CANCELED".into());
    }
    let mut guard = service().lock().unwrap();
    guard.generation += 1;
    let generation = guard.generation;

    let res = (|| -> Result<OcrOutcome, String> {
        if !guard.worker.as_mut().is_some_and(|w| w.is_alive()) {
            guard.worker = Some(WorkerClient::spawn()?);
        }
        let r = guard
            .worker
            .as_ref()
            .unwrap()
            .recognize_raw(img, opts, focus, &mut on_partial, cancel);
        match r {
            Ok(v) => Ok(v),
            Err(e) if e == "CANCELED" => Err(e),
            Err(_) if !cancel.load(Ordering::Relaxed) => {
                guard.worker = Some(WorkerClient::spawn()?);
                guard
                    .worker
                    .as_ref()
                    .unwrap()
                    .recognize_raw(img, opts, focus, &mut on_partial, cancel)
            }
            Err(e) => Err(e),
        }
    })();

    guard.last_use = Instant::now();
    schedule_idle_release(generation);
    res
}

/// Entry point when launched as `ScreenToSearch.exe --ocr-worker <pipe> <cancelEvent> <parentPid>`.
pub fn run_worker_process(pipe_name: &str, cancel_name: &str, parent_pid: u32) -> i32 {
    // Watch parent PID so the worker can never linger as an orphan.
    std::thread::spawn(move || unsafe {
        if let Ok(hparent) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) {
            WaitForSingleObject(hparent, INFINITE);
            let _ = CloseHandle(hparent);
        }
        let _ = TerminateProcess(GetCurrentProcess(), 0);
    });

    let pipe_w = to_wide(pipe_name);
    let cancel_w = to_wide(cancel_name);
    let h_cancel = match unsafe { CreateEventW(None, true, false, PCWSTR(cancel_w.as_ptr())) } {
        Ok(h) => Arc::new(EventHandle(h)),
        Err(_) => return 1,
    };

    let mut h_pipe = INVALID_HANDLE_VALUE;
    for _ in 0..50 {
        if let Ok(h) = unsafe {
            CreateFileW(
                PCWSTR(pipe_w.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        } {
            h_pipe = h;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if h_pipe == INVALID_HANDLE_VALUE {
        return 1;
    }
    let pipe = PipeHandle(h_pipe);
    let mut engine: Option<OcrEngine> = None;

    loop {
        let op = match pipe.read_u8() {
            Ok(v) => v,
            Err(_) => break,
        };
        if op == REQ_SHUTDOWN {
            // Exit immediately so the OS reclaims worker memory in <1 ms without waiting
            // for ONNX Runtime DllMain / threadpool destructors.
            unsafe { let _ = TerminateProcess(GetCurrentProcess(), 0); }
            break;
        }
        let max_side = match pipe.read_i32() { Ok(v) => v, Err(_) => break };
        let include_characters = match pipe.read_u8() { Ok(v) => v != 0, Err(_) => break };
        let has_focus = match pipe.read_u8() { Ok(v) => v != 0, Err(_) => break };
        let focus = if has_focus {
            let x = match pipe.read_i32() { Ok(v) => v, Err(_) => break };
            let y = match pipe.read_i32() { Ok(v) => v, Err(_) => break };
            Some(PointI::new(x, y))
        } else {
            None
        };

        let img_res: Result<RawBgraImage, String> = match op {
            REQ_ENCODED => match pipe.read_bytes() {
                Ok(b) => RawBgraImage::from_encoded(&b),
                Err(_) => break,
            },
            REQ_RAW_SHARED => {
                let map_name = match pipe.read_str() { Ok(v) => v, Err(_) => break };
                let width = match pipe.read_u32() { Ok(v) => v, Err(_) => break };
                let height = match pipe.read_u32() { Ok(v) => v, Err(_) => break };
                let stride = match pipe.read_u32() { Ok(v) => v as usize, Err(_) => break };
                read_shared_bgra(&map_name, width, height, stride)
            }
            _ => break,
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let stop_watch = Arc::new(AtomicBool::new(false));
        let cf = cancel_flag.clone();
        let ev = h_cancel.clone();
        let sw = stop_watch.clone();
        let watch_handle = std::thread::spawn(move || {
            while !sw.load(Ordering::Relaxed) {
                let wait = unsafe { WaitForSingleObject(ev.0, 10) };
                if wait.0 == 0 {
                    cf.store(true, Ordering::Relaxed);
                    break;
                }
            }
        });

        let opts = OcrOptions {
            max_side,
            include_characters,
            ..Default::default()
        };

        let outcome: Result<OcrOutcome, String> = (|| {
            let img = img_res?;
            if cancel_flag.load(Ordering::Relaxed) {
                return Err("CANCELED".into());
            }
            if engine.is_none() {
                let models_dir = OcrEngine::default_models_dir();
                engine = Some(OcrEngine::init(&models_dir, None)?);
            }
            let eng = engine.as_mut().unwrap();
            let mut send_partial = |doc: OcrDocument| {
                if let Ok(json) = serde_json::to_vec(&doc) {
                    let _ = pipe.write_u8(RES_PARTIAL);
                    let _ = pipe.write_u32(json.len() as u32);
                    let _ = pipe.write_all(&json);
                }
            };
            let cb: Option<&mut dyn FnMut(OcrDocument)> = if has_focus {
                Some(&mut send_partial)
            } else {
                None
            };
            eng.recognize_single_pass(&img, opts, focus, cb, &cancel_flag)
        })();

        stop_watch.store(true, Ordering::Relaxed);
        let _ = watch_handle.join();

        match outcome {
            Ok(out) => {
                if let Ok(json) = serde_json::to_vec(&out.document) {
                    let _ = pipe.write_u8(RES_FINAL);
                    let _ = pipe.write_f32(out.db_net_ms);
                    let _ = pipe.write_f32(out.detect_ms);
                    let _ = pipe.write_u32(out.block_count as u32);
                    let _ = pipe.write_u32(json.len() as u32);
                    let _ = pipe.write_all(&json);
                }
            }
            Err(e) if e == "CANCELED" => {
                let _ = pipe.write_u8(RES_CANCELED);
            }
            Err(e) => {
                let _ = pipe.write_u8(RES_ERROR);
                let _ = pipe.write_str(&e);
            }
        }
    }

    unsafe { let _ = TerminateProcess(GetCurrentProcess(), 0); }
    0
}

fn read_shared_bgra(map_name: &str, width: u32, height: u32, stride: usize) -> Result<RawBgraImage, String> {
    let name_w = to_wide(map_name);
    let byte_len = height as usize * stride;
    unsafe {
        let hmap = OpenFileMappingW(FILE_MAP_READ.0, false, PCWSTR(name_w.as_ptr()))
            .map_err(|e| format!("OpenFileMappingW: {e}"))?;
        let view: MEMORY_MAPPED_VIEW_ADDRESS = MapViewOfFile(hmap, FILE_MAP_READ, 0, 0, byte_len);
        if view.Value.is_null() {
            let _ = CloseHandle(hmap);
            return Err("MapViewOfFile(read) failed".into());
        }
        let mut data = vec![0u8; byte_len];
        ptr::copy_nonoverlapping(view.Value as *const u8, data.as_mut_ptr(), byte_len);
        let _ = UnmapViewOfFile(view);
        let _ = CloseHandle(hmap);
        Ok(RawBgraImage { data, width, height, stride })
    }
}

#[allow(dead_code)]
fn _keep_io_imports(_: Option<&mut dyn Read>, _: Option<&mut dyn Write>) {}
