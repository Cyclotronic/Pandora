#![allow(non_snake_case, dead_code)]

use crate::{
    gate::check_gate, journal::BusMonitor, BusDirection, BusEvent, DiscoveredResource,
    EndpointConfig, GpibSession, TransportError, WriteGateMode,
};
use chrono::Utc;
use std::ffi::{c_char, CStr, CString};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Process-lifetime cache for the dynamically loaded host VISA runtime (`visa64.dll` / `libvisa`).
/// Unloading NI-VISA / Keysight VISA via `FreeLibrary` after `viOpenDefaultRM` / `viOpen` on
/// Windows can tear down internal COM / C++ runtime state and raise a foreign SEH/C++ exception
/// (`fatal runtime error: Rust cannot catch foreign exceptions, aborting`). Pinning the loaded
/// handle for the process lifetime prevents premature unloading while still allowing retries if
/// an initial load attempt failed before VISA was available.
static CACHED_VISA_LIBRARY: Mutex<Option<Arc<VisaLibrary>>> = Mutex::new(None);

pub type ViStatus = i32;
pub type ViSession = u32;
pub type ViObject = u32;
pub type ViAttr = u32;
pub type ViAttrState = usize;
pub type ViFindList = u32;

pub const VI_SUCCESS: i32 = 0;
pub const VI_SUCCESS_MAX_CNT: i32 = 0x3FFF_0006_u32 as i32;
pub const VI_SUCCESS_TERM_CHAR: i32 = 0x3FFF_0005_u32 as i32;
pub const VI_ERROR_TMO: i32 = 0xBFFF_0015_u32 as i32;
pub const VI_ERROR_RSRC_NFOUND: i32 = 0xBFFF_0011_u32 as i32;
pub const VI_ERROR_NSUP_OPER: i32 = 0xBFFF_0067_u32 as i32;

pub const VI_GPIB_REN_ADDRESS_GTL: u16 = 6;

pub const VI_ATTR_TMO_VALUE: u32 = 0x3FFF_001A;
pub const VI_ATTR_SEND_END_EN: u32 = 0x3FFF_0016;
pub const VI_ATTR_TERMCHAR: u32 = 0x3FFF_0018;
pub const VI_ATTR_TERMCHAR_EN: u32 = 0x3FFF_0038;

pub const VI_TRUE: usize = 1;
pub const VI_FALSE: usize = 0;

#[cfg(windows)]
fn ensure_worker_thread_com_initialized() {
    use std::cell::Cell;
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pvReserved: *const core::ffi::c_void, dwCoInit: u32) -> i32;
    }
    thread_local! {
        static COM_INIT_DONE: Cell<bool> = const { Cell::new(false) };
    }
    COM_INIT_DONE.with(|done| {
        if !done.get() {
            // COINIT_MULTITHREADED = 0x0. Required on Windows worker threads before loading or
            // opening NI-VISA / Keysight VISA Passports that rely on COM internally.
            unsafe {
                let _ = CoInitializeEx(core::ptr::null(), 0);
            }
            done.set(true);
        }
    });
}

#[cfg(not(windows))]
fn ensure_worker_thread_com_initialized() {}

fn target_uses_linefeed_framing(target_name: &str) -> bool {
    let up = target_name.to_ascii_uppercase();
    up.contains("3458")
}

type PfnViOpenDefaultRM = unsafe extern "system" fn(*mut ViSession) -> ViStatus;
type PfnViFindRsrc = unsafe extern "system" fn(
    ViSession,
    *const c_char,
    *mut ViFindList,
    *mut u32,
    *mut c_char,
) -> ViStatus;
type PfnViFindNext = unsafe extern "system" fn(ViFindList, *mut c_char) -> ViStatus;
type PfnViOpen =
    unsafe extern "system" fn(ViSession, *const c_char, u32, u32, *mut ViSession) -> ViStatus;
type PfnViClose = unsafe extern "system" fn(ViObject) -> ViStatus;
type PfnViWrite = unsafe extern "system" fn(ViSession, *const u8, u32, *mut u32) -> ViStatus;
type PfnViRead = unsafe extern "system" fn(ViSession, *mut u8, u32, *mut u32) -> ViStatus;
type PfnViReadSTB = unsafe extern "system" fn(ViSession, *mut u16) -> ViStatus;
type PfnViClear = unsafe extern "system" fn(ViSession) -> ViStatus;
type PfnViGpibControlREN = unsafe extern "system" fn(ViSession, u16) -> ViStatus;
type PfnViSetAttribute = unsafe extern "system" fn(ViSession, ViAttr, ViAttrState) -> ViStatus;
type PfnViStatusDesc = unsafe extern "system" fn(ViObject, ViStatus, *mut c_char) -> ViStatus;

/// Low-level FFI abstraction over a loaded VISA runtime (`visa64.dll` / `libvisa`).
#[allow(clippy::missing_safety_doc)]
pub trait VisaBackend: Send + Sync {
    unsafe fn viOpenDefaultRM(&self, sesn: *mut ViSession) -> ViStatus;
    unsafe fn viFindRsrc(
        &self,
        sesn: ViSession,
        expr: *const c_char,
        vi: *mut ViFindList,
        retCnt: *mut u32,
        desc: *mut c_char,
    ) -> ViStatus;
    unsafe fn viFindNext(&self, vi: ViFindList, desc: *mut c_char) -> ViStatus;
    unsafe fn viOpen(
        &self,
        sesn: ViSession,
        name: *const c_char,
        mode: u32,
        timeout: u32,
        vi: *mut ViSession,
    ) -> ViStatus;
    unsafe fn viClose(&self, vi: ViObject) -> ViStatus;
    unsafe fn viWrite(&self, vi: ViSession, buf: *const u8, cnt: u32, retCnt: *mut u32)
        -> ViStatus;
    unsafe fn viRead(&self, vi: ViSession, buf: *mut u8, cnt: u32, retCnt: *mut u32) -> ViStatus;
    unsafe fn viReadSTB(&self, vi: ViSession, status: *mut u16) -> ViStatus;
    unsafe fn viClear(&self, vi: ViSession) -> ViStatus;
    unsafe fn viGpibControlREN(&self, vi: ViSession, mode: u16) -> ViStatus {
        let _ = (vi, mode);
        VI_SUCCESS
    }
    unsafe fn viSetAttribute(
        &self,
        vi: ViSession,
        attrName: ViAttr,
        attrValue: ViAttrState,
    ) -> ViStatus;
    fn describe_status(&self, vi: ViObject, status: ViStatus) -> String {
        let _ = vi;
        format!("{status} (0x{:08X})", status as u32)
    }
}

pub struct VisaLibrary {
    _lib: libloading::Library,
    p_viOpenDefaultRM: PfnViOpenDefaultRM,
    p_viFindRsrc: PfnViFindRsrc,
    p_viFindNext: PfnViFindNext,
    p_viOpen: PfnViOpen,
    p_viClose: PfnViClose,
    p_viWrite: PfnViWrite,
    p_viRead: PfnViRead,
    p_viReadSTB: PfnViReadSTB,
    p_viClear: PfnViClear,
    p_viGpibControlREN: Option<PfnViGpibControlREN>,
    p_viSetAttribute: PfnViSetAttribute,
    p_viStatusDesc: PfnViStatusDesc,
}

impl VisaLibrary {
    pub fn load() -> Result<Arc<Self>, TransportError> {
        ensure_worker_thread_com_initialized();
        let mut guard = CACHED_VISA_LIBRARY
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(ref lib) = *guard {
            return Ok(Arc::clone(lib));
        }

        let paths = if cfg!(windows) {
            vec![
                "visa64.dll",
                "C:\\Windows\\System32\\visa64.dll",
                "visa32.dll",
            ]
        } else if cfg!(target_os = "macos") {
            vec![
                "/Library/Frameworks/VISA.framework/VISA",
                "/Library/Frameworks/VISA.framework/Versions/Current/VISA",
                "/Library/Frameworks/RsVisa.framework/RsVisa",
                "libvisa.dylib",
            ]
        } else {
            vec![
                "libvisa.so",
                "libvisa.so.24",
                "/usr/lib/x86_64-linux-gnu/libvisa.so",
                "/usr/lib/aarch64-linux-gnu/libvisa.so",
                "/usr/lib/i386-linux-gnu/libvisa.so",
                "/usr/lib/arm-linux-gnueabihf/libvisa.so",
            ]
        };

        let mut lib = None;
        for path in paths {
            if let Ok(l) = unsafe { libloading::Library::new(path) } {
                lib = Some(l);
                break;
            }
        }

        let lib =
            lib.ok_or_else(|| TransportError::VisaUnavailable("No VISA library found".into()))?;

        unsafe {
            let p_viOpenDefaultRM: libloading::Symbol<PfnViOpenDefaultRM> = lib
                .get(b"viOpenDefaultRM\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viFindRsrc: libloading::Symbol<PfnViFindRsrc> = lib
                .get(b"viFindRsrc\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viFindNext: libloading::Symbol<PfnViFindNext> = lib
                .get(b"viFindNext\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viOpen: libloading::Symbol<PfnViOpen> = lib
                .get(b"viOpen\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viClose: libloading::Symbol<PfnViClose> = lib
                .get(b"viClose\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viWrite: libloading::Symbol<PfnViWrite> = lib
                .get(b"viWrite\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viRead: libloading::Symbol<PfnViRead> = lib
                .get(b"viRead\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viReadSTB: libloading::Symbol<PfnViReadSTB> = lib
                .get(b"viReadSTB\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viClear: libloading::Symbol<PfnViClear> = lib
                .get(b"viClear\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viGpibControlREN: Option<PfnViGpibControlREN> = lib
                .get::<PfnViGpibControlREN>(b"viGpibControlREN\0")
                .ok()
                .map(|s| *s);
            let p_viSetAttribute: libloading::Symbol<PfnViSetAttribute> = lib
                .get(b"viSetAttribute\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;
            let p_viStatusDesc: libloading::Symbol<PfnViStatusDesc> = lib
                .get(b"viStatusDesc\0")
                .map_err(|e| TransportError::VisaUnavailable(e.to_string()))?;

            let loaded = Arc::new(Self {
                p_viOpenDefaultRM: *p_viOpenDefaultRM,
                p_viFindRsrc: *p_viFindRsrc,
                p_viFindNext: *p_viFindNext,
                p_viOpen: *p_viOpen,
                p_viClose: *p_viClose,
                p_viWrite: *p_viWrite,
                p_viRead: *p_viRead,
                p_viReadSTB: *p_viReadSTB,
                p_viClear: *p_viClear,
                p_viGpibControlREN,
                p_viSetAttribute: *p_viSetAttribute,
                p_viStatusDesc: *p_viStatusDesc,
                _lib: lib,
            });
            *guard = Some(Arc::clone(&loaded));
            Ok(loaded)
        }
    }
}

impl VisaBackend for VisaLibrary {
    unsafe fn viOpenDefaultRM(&self, sesn: *mut ViSession) -> ViStatus {
        (self.p_viOpenDefaultRM)(sesn)
    }
    unsafe fn viFindRsrc(
        &self,
        sesn: ViSession,
        expr: *const c_char,
        vi: *mut ViFindList,
        retCnt: *mut u32,
        desc: *mut c_char,
    ) -> ViStatus {
        (self.p_viFindRsrc)(sesn, expr, vi, retCnt, desc)
    }
    unsafe fn viFindNext(&self, vi: ViFindList, desc: *mut c_char) -> ViStatus {
        (self.p_viFindNext)(vi, desc)
    }
    unsafe fn viOpen(
        &self,
        sesn: ViSession,
        name: *const c_char,
        mode: u32,
        timeout: u32,
        vi: *mut ViSession,
    ) -> ViStatus {
        (self.p_viOpen)(sesn, name, mode, timeout, vi)
    }
    unsafe fn viClose(&self, vi: ViObject) -> ViStatus {
        (self.p_viClose)(vi)
    }
    unsafe fn viWrite(
        &self,
        vi: ViSession,
        buf: *const u8,
        cnt: u32,
        retCnt: *mut u32,
    ) -> ViStatus {
        (self.p_viWrite)(vi, buf, cnt, retCnt)
    }
    unsafe fn viRead(&self, vi: ViSession, buf: *mut u8, cnt: u32, retCnt: *mut u32) -> ViStatus {
        (self.p_viRead)(vi, buf, cnt, retCnt)
    }
    unsafe fn viReadSTB(&self, vi: ViSession, status: *mut u16) -> ViStatus {
        (self.p_viReadSTB)(vi, status)
    }
    unsafe fn viClear(&self, vi: ViSession) -> ViStatus {
        (self.p_viClear)(vi)
    }
    unsafe fn viGpibControlREN(&self, vi: ViSession, mode: u16) -> ViStatus {
        match self.p_viGpibControlREN {
            Some(f) => f(vi, mode),
            None => VI_SUCCESS,
        }
    }
    unsafe fn viSetAttribute(
        &self,
        vi: ViSession,
        attrName: ViAttr,
        attrValue: ViAttrState,
    ) -> ViStatus {
        (self.p_viSetAttribute)(vi, attrName, attrValue)
    }
    fn describe_status(&self, vi: ViObject, status: ViStatus) -> String {
        let mut desc = [0 as c_char; 256];
        let rc = unsafe { (self.p_viStatusDesc)(vi, status, desc.as_mut_ptr()) };
        if rc >= 0 {
            if let Ok(text) = unsafe { CStr::from_ptr(desc.as_ptr()) }.to_str() {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return format!("{status} (0x{:08X}: {trimmed})", status as u32);
                }
            }
        }
        format!("{status} (0x{:08X})", status as u32)
    }
}

pub fn scan_visa_resources() -> Result<Vec<DiscoveredResource>, TransportError> {
    let backend = VisaLibrary::load()?;
    let mut rm = 0;
    let status = unsafe { backend.viOpenDefaultRM(&mut rm) };
    if status < 0 {
        return Err(TransportError::VisaUnavailable(format!(
            "viOpenDefaultRM failed: {}",
            status
        )));
    }

    struct RmGuard<'a> {
        rm: ViSession,
        backend: &'a dyn VisaBackend,
    }
    impl<'a> Drop for RmGuard<'a> {
        fn drop(&mut self) {
            unsafe {
                self.backend.viClose(self.rm);
            }
        }
    }
    let _rm_guard = RmGuard {
        rm,
        backend: &*backend,
    };

    let mut vi = 0;
    let mut ret_cnt = 0;
    let mut desc = [0 as c_char; 256];
    let expr = b"?*::INSTR\0";
    let status = unsafe {
        backend.viFindRsrc(
            rm,
            expr.as_ptr() as *const c_char,
            &mut vi,
            &mut ret_cnt,
            desc.as_mut_ptr(),
        )
    };

    if status == VI_ERROR_RSRC_NFOUND {
        return Ok(vec![]);
    } else if status < 0 {
        return Err(TransportError::VisaUnavailable(format!(
            "viFindRsrc failed: {}",
            status
        )));
    }

    struct FindGuard<'a> {
        vi: ViFindList,
        backend: &'a dyn VisaBackend,
    }
    impl<'a> Drop for FindGuard<'a> {
        fn drop(&mut self) {
            unsafe {
                self.backend.viClose(self.vi);
            }
        }
    }
    let _find_guard = FindGuard {
        vi,
        backend: &*backend,
    };

    let mut resources = Vec::new();

    let cstr = unsafe { CStr::from_ptr(desc.as_ptr()) };
    if let Ok(s) = cstr.to_str() {
        resources.push(DiscoveredResource {
            endpoint: EndpointConfig::Visa {
                resource: s.to_string(),
            },
            label: s.to_string(),
            idn_preview: None,
        });
    }

    for _ in 1..ret_cnt {
        let status = unsafe { backend.viFindNext(vi, desc.as_mut_ptr()) };
        if status >= 0 {
            let cstr = unsafe { CStr::from_ptr(desc.as_ptr()) };
            if let Ok(s) = cstr.to_str() {
                resources.push(DiscoveredResource {
                    endpoint: EndpointConfig::Visa {
                        resource: s.to_string(),
                    },
                    label: s.to_string(),
                    idn_preview: None,
                });
            }
        }
    }

    Ok(resources)
}

pub struct VisaSession {
    backend: Arc<dyn VisaBackend>,
    rm: ViSession,
    vi: ViSession,
    target_name: String,
    endpoint: EndpointConfig,
    gate_mode: WriteGateMode,
    desync_suspected: bool,
    io_timeout: Duration,
    monitor: Option<BusMonitor>,
}

impl VisaSession {
    pub fn new(resource: &str, monitor: Option<BusMonitor>) -> Result<Self, TransportError> {
        Self::new_for_target(resource, resource, monitor)
    }

    pub fn new_for_target(
        target_name: &str,
        resource: &str,
        monitor: Option<BusMonitor>,
    ) -> Result<Self, TransportError> {
        let backend = VisaLibrary::load()?;
        Self::with_backend_for_target(
            target_name,
            resource,
            monitor,
            backend as Arc<dyn VisaBackend>,
        )
    }

    pub fn with_backend(
        resource: &str,
        monitor: Option<BusMonitor>,
        backend: Arc<dyn VisaBackend>,
    ) -> Result<Self, TransportError> {
        Self::with_backend_for_target(resource, resource, monitor, backend)
    }

    pub fn with_backend_for_target(
        target_name: &str,
        resource: &str,
        monitor: Option<BusMonitor>,
        backend: Arc<dyn VisaBackend>,
    ) -> Result<Self, TransportError> {
        let mut rm = 0;
        let status = unsafe { backend.viOpenDefaultRM(&mut rm) };
        if status < 0 {
            return Err(TransportError::VisaUnavailable(format!(
                "viOpenDefaultRM failed: {}",
                backend.describe_status(0, status)
            )));
        }

        let mut vi = 0;
        let c_resource = CString::new(resource.trim())
            .map_err(|e| TransportError::Io(format!("Invalid VISA resource `{resource}`: {e}")))?;
        let status = unsafe { backend.viOpen(rm, c_resource.as_ptr(), 0, 2000, &mut vi) };
        if status < 0 {
            let detail = backend.describe_status(rm, status);
            unsafe {
                backend.viClose(rm);
            }
            return Err(TransportError::Io(format!(
                "viOpen(`{resource}`) failed: {detail}"
            )));
        }

        // The HP 3458A powers up with `END OFF` (`END 0`): it terminates every single-line ASCII
        // reply with `\r\n` ONLY and does not assert hardware IEEE-488 EOI until `END ALWAYS` is
        // processed. Enabling `\n` (`0x0A`) termination on the 3458A VISA session lets `viRead`
        // finish cleanly on either LF or EOI from the very first `ID?` query, while keeping
        // `VI_ATTR_TERMCHAR_EN = VI_FALSE` on the 5700A/5720A/5730A so multi-line EOI-delimited
        // blocks (`CAL_CLST?`, `FATALITY?`, `CAL_RPT?`) never truncate at line 1.
        let use_lf_term = target_uses_linefeed_framing(target_name);
        unsafe {
            backend.viSetAttribute(vi, VI_ATTR_SEND_END_EN, VI_TRUE);
            if use_lf_term {
                backend.viSetAttribute(vi, VI_ATTR_TERMCHAR, b'\n' as usize);
                backend.viSetAttribute(vi, VI_ATTR_TERMCHAR_EN, VI_TRUE);
            } else {
                backend.viSetAttribute(vi, VI_ATTR_TERMCHAR_EN, VI_FALSE);
            }
        }

        Ok(Self {
            backend,
            rm,
            vi,
            target_name: target_name.to_string(),
            endpoint: EndpointConfig::Visa {
                resource: resource.trim().to_string(),
            },
            gate_mode: WriteGateMode::ReadOnly,
            desync_suspected: false,
            io_timeout: Duration::from_secs(10),
            monitor,
        })
    }
}

impl Drop for VisaSession {
    fn drop(&mut self) {
        unsafe {
            self.backend.viClose(self.vi);
            self.backend.viClose(self.rm);
        }
    }
}

impl GpibSession for VisaSession {
    fn target_name(&self) -> &str {
        &self.target_name
    }

    fn endpoint(&self) -> &EndpointConfig {
        &self.endpoint
    }

    fn gate_mode(&self) -> WriteGateMode {
        self.gate_mode
    }
    fn set_gate_mode(&mut self, mode: WriteGateMode) {
        self.gate_mode = mode;
    }
    fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_millis(100));
    }
    fn is_desync_suspected(&self) -> bool {
        self.desync_suspected
    }

    fn write(&mut self, cmd: &str, timeout: Duration) -> Result<(), TransportError> {
        let start = Instant::now();
        if let Err(e) = check_gate(cmd, self.gate_mode) {
            if let Some(m) = &self.monitor {
                m.broadcast(BusEvent {
                    seq: 0,
                    timestamp: Utc::now(),
                    backend: "VISA".to_string(),
                    target: self.target_name().to_string(),
                    direction: BusDirection::GateRefused,
                    payload: cmd.to_string(),
                    eoi: false,
                    stb: None,
                    elapsed_us: start.elapsed().as_micros() as u64,
                });
            }
            return Err(e);
        }

        let mut payload = cmd.to_string();
        if !payload.ends_with('\n') {
            payload.push('\n');
        }

        // Clamp to u32::MAX - 1 because 0xFFFF_FFFF (VI_TMO_INFINITE) means wait forever in IVI-VISA.
        let tmo_ms = (timeout.as_millis().min((u32::MAX - 1) as u128)) as u32;
        unsafe {
            self.backend
                .viSetAttribute(self.vi, VI_ATTR_TMO_VALUE, tmo_ms as usize);
        }

        let mut ret_cnt = 0;
        let status = unsafe {
            self.backend.viWrite(
                self.vi,
                payload.as_ptr(),
                payload.len() as u32,
                &mut ret_cnt,
            )
        };

        if let Some(m) = &self.monitor {
            m.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "VISA".to_string(),
                target: self.target_name().to_string(),
                direction: BusDirection::Tx,
                payload: payload.clone(),
                eoi: true,
                stb: None,
                elapsed_us: start.elapsed().as_micros() as u64,
            });
        }

        if status == VI_ERROR_TMO {
            self.desync_suspected = true;
            if let Some(m) = &self.monitor {
                m.broadcast(BusEvent {
                    seq: 0,
                    timestamp: Utc::now(),
                    backend: "VISA".to_string(),
                    target: self.target_name().to_string(),
                    direction: BusDirection::Error,
                    payload: "TIMEOUT".to_string(),
                    eoi: false,
                    stb: None,
                    elapsed_us: start.elapsed().as_micros() as u64,
                });
            }
            let _ = self.clear();
            return Err(TransportError::Timeout(timeout));
        } else if status < 0 {
            return Err(TransportError::Io(format!(
                "viWrite failed: {}",
                self.backend.describe_status(self.vi, status)
            )));
        }

        Ok(())
    }

    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }

        let start = Instant::now();
        // Clamp to u32::MAX - 1 because 0xFFFF_FFFF (VI_TMO_INFINITE) means wait forever in IVI-VISA.
        let tmo_ms = (timeout.as_millis().min((u32::MAX - 1) as u128)) as u32;
        unsafe {
            self.backend
                .viSetAttribute(self.vi, VI_ATTR_TMO_VALUE, tmo_ms as usize);
        }

        let mut out = Vec::new();
        let mut buf = vec![0u8; 16384];

        loop {
            let mut ret_cnt = 0;
            let status = unsafe {
                self.backend
                    .viRead(self.vi, buf.as_mut_ptr(), buf.len() as u32, &mut ret_cnt)
            };

            if status == VI_ERROR_TMO {
                self.desync_suspected = true;
                if let Some(m) = &self.monitor {
                    m.broadcast(BusEvent {
                        seq: 0,
                        timestamp: Utc::now(),
                        backend: "VISA".to_string(),
                        target: self.target_name().to_string(),
                        direction: BusDirection::Error,
                        payload: "TIMEOUT".to_string(),
                        eoi: false,
                        stb: None,
                        elapsed_us: start.elapsed().as_micros() as u64,
                    });
                }
                let _ = self.clear();
                return Err(TransportError::Timeout(timeout));
            } else if status < 0 {
                return Err(TransportError::Io(format!(
                    "viRead failed: {}",
                    self.backend.describe_status(self.vi, status)
                )));
            }

            out.extend_from_slice(&buf[..ret_cnt as usize]);

            if status == VI_SUCCESS
                || status == VI_SUCCESS_TERM_CHAR
                || status != VI_SUCCESS_MAX_CNT
            {
                break;
            }
        }

        if let Some(m) = &self.monitor {
            m.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "VISA".to_string(),
                target: self.target_name().to_string(),
                direction: BusDirection::Rx,
                payload: String::from_utf8_lossy(&out).to_string(),
                eoi: true,
                stb: None,
                elapsed_us: start.elapsed().as_micros() as u64,
            });
        }

        Ok(out)
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        let bytes = self.read_bytes_to_eoi(timeout)?;
        let mut s = String::from_utf8_lossy(&bytes).into_owned();
        while s.ends_with('\r') || s.ends_with('\n') {
            s.pop();
        }
        Ok(s)
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        let start = Instant::now();
        let tmo_ms = (self.io_timeout.as_millis().min((u32::MAX - 1) as u128)) as u32;
        unsafe {
            self.backend
                .viSetAttribute(self.vi, VI_ATTR_TMO_VALUE, tmo_ms as usize);
        }
        let mut stb = 0;
        let status = unsafe { self.backend.viReadSTB(self.vi, &mut stb) };

        if let Some(m) = &self.monitor {
            m.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "VISA".to_string(),
                target: self.target_name().to_string(),
                direction: BusDirection::Spoll,
                payload: "".to_string(),
                eoi: false,
                stb: Some(stb as u8),
                elapsed_us: start.elapsed().as_micros() as u64,
            });
        }

        if status < 0 {
            Err(TransportError::Io(format!("viReadSTB failed: {}", status)))
        } else {
            Ok(stb as u8)
        }
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        let tmo_ms = (self.io_timeout.as_millis().min((u32::MAX - 1) as u128)) as u32;
        unsafe {
            self.backend
                .viSetAttribute(self.vi, VI_ATTR_TMO_VALUE, tmo_ms as usize);
        }
        let status = unsafe { self.backend.viClear(self.vi) };
        if status >= 0 {
            self.desync_suspected = false;
        }

        if let Some(m) = &self.monitor {
            m.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "VISA".to_string(),
                target: self.target_name().to_string(),
                direction: BusDirection::Clear,
                payload: "".to_string(),
                eoi: false,
                stb: None,
                elapsed_us: start.elapsed().as_micros() as u64,
            });
        }

        if status < 0 {
            Err(TransportError::Io(format!(
                "viClear failed: {}",
                self.backend.describe_status(self.vi, status)
            )))
        } else {
            Ok(())
        }
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        let tmo_ms = (self.io_timeout.as_millis().min((u32::MAX - 1) as u128)) as u32;
        unsafe {
            self.backend
                .viSetAttribute(self.vi, VI_ATTR_TMO_VALUE, tmo_ms as usize);
        }
        let status = unsafe {
            self.backend
                .viGpibControlREN(self.vi, VI_GPIB_REN_ADDRESS_GTL)
        };
        if let Some(m) = &self.monitor {
            m.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "VISA".to_string(),
                target: self.target_name().to_string(),
                direction: BusDirection::Local,
                payload: "GTL".to_string(),
                eoi: false,
                stb: None,
                elapsed_us: start.elapsed().as_micros() as u64,
            });
        }
        if status < 0 && status != VI_ERROR_NSUP_OPER {
            Err(TransportError::Io(format!(
                "viGpibControlREN(GTL) failed: {}",
                self.backend.describe_status(self.vi, status)
            )))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    #[test]
    fn test_visa_library_load() {
        match VisaLibrary::load() {
            Ok(backend) => {
                let _ = backend.p_viOpenDefaultRM;
            }
            Err(TransportError::VisaUnavailable(_)) => {
                // Clean machines and CI runners without NI-VISA / Keysight IO Libraries
                // installed must degrade cleanly with `VisaUnavailable` rather than panicking.
            }
            Err(other) => panic!("Unexpected error from VisaLibrary::load(): {other}"),
        }
    }

    struct MockVisaBackend {
        read_chunks: Mutex<Vec<(ViStatus, Vec<u8>)>>,
        read_stb_val: Mutex<u16>,
        attrs_set: Mutex<Vec<(ViAttr, ViAttrState)>>,
        clear_count: Mutex<u32>,
    }

    impl VisaBackend for MockVisaBackend {
        unsafe fn viOpenDefaultRM(&self, _sesn: *mut ViSession) -> ViStatus {
            VI_SUCCESS
        }
        unsafe fn viFindRsrc(
            &self,
            _sesn: ViSession,
            _expr: *const c_char,
            vi: *mut ViFindList,
            retCnt: *mut u32,
            desc: *mut c_char,
        ) -> ViStatus {
            *retCnt = 1;
            *vi = 1;
            let s = b"GPIB0::9::INSTR\0";
            std::ptr::copy_nonoverlapping(s.as_ptr() as *const c_char, desc, s.len());
            VI_SUCCESS
        }
        unsafe fn viFindNext(&self, _vi: ViFindList, _desc: *mut c_char) -> ViStatus {
            VI_ERROR_RSRC_NFOUND
        }
        unsafe fn viOpen(
            &self,
            _sesn: ViSession,
            _name: *const c_char,
            _mode: u32,
            _timeout: u32,
            _vi: *mut ViSession,
        ) -> ViStatus {
            VI_SUCCESS
        }
        unsafe fn viClose(&self, _vi: ViObject) -> ViStatus {
            VI_SUCCESS
        }
        unsafe fn viWrite(
            &self,
            _vi: ViSession,
            _buf: *const u8,
            _cnt: u32,
            _retCnt: *mut u32,
        ) -> ViStatus {
            VI_SUCCESS
        }
        unsafe fn viRead(
            &self,
            _vi: ViSession,
            buf: *mut u8,
            cnt: u32,
            retCnt: *mut u32,
        ) -> ViStatus {
            let mut chunks = self.read_chunks.lock();
            if chunks.is_empty() {
                return VI_ERROR_TMO;
            }
            let (status, data) = chunks.remove(0);
            let len = data.len().min(cnt as usize);
            std::ptr::copy_nonoverlapping(data.as_ptr(), buf, len);
            *retCnt = len as u32;
            status
        }
        unsafe fn viReadSTB(&self, _vi: ViSession, status: *mut u16) -> ViStatus {
            *status = *self.read_stb_val.lock();
            VI_SUCCESS
        }
        unsafe fn viClear(&self, _vi: ViSession) -> ViStatus {
            *self.clear_count.lock() += 1;
            VI_SUCCESS
        }
        unsafe fn viSetAttribute(
            &self,
            _vi: ViSession,
            attrName: ViAttr,
            attrValue: ViAttrState,
        ) -> ViStatus {
            self.attrs_set.lock().push((attrName, attrValue));
            VI_SUCCESS
        }
    }

    #[test]
    fn test_visa_session_flow() {
        let backend = Arc::new(MockVisaBackend {
            read_chunks: Mutex::new(vec![
                (VI_SUCCESS_MAX_CNT, vec![b'A'; 16384]),
                (VI_SUCCESS, b"BC\n".to_vec()),
            ]),
            read_stb_val: Mutex::new(0x40),
            attrs_set: Mutex::new(Vec::new()),
            clear_count: Mutex::new(0),
        });

        let monitor = BusMonitor::new();
        let mut session = VisaSession::with_backend_for_target(
            "fluke5700",
            "GPIB0::4::INSTR",
            Some(monitor.clone()),
            backend.clone(),
        )
        .unwrap();

        // 0. Calibrator session keeps strict EOI-only framing (`VI_ATTR_TERMCHAR_EN = VI_FALSE`)
        assert!(backend
            .attrs_set
            .lock()
            .contains(&(VI_ATTR_TERMCHAR_EN, VI_FALSE)));

        // 1. WriteGate enforcement
        session.set_gate_mode(WriteGateMode::ReadOnly);
        let err = session
            .write("CAL_STORE", Duration::from_secs(1))
            .unwrap_err();
        assert!(matches!(err, TransportError::GateRefused { .. }));

        let events = monitor.recent_events(10);
        assert_eq!(events.last().unwrap().direction, BusDirection::GateRefused);

        // 2. Read with multi-chunk EOI
        let data = session.read_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(data.len(), 16384 + 2); // 'A'*16384 + "BC"
        assert!(data.ends_with("BC"));

        // 3. Timeout -> automatically invokes `viClear` (`clear()`) right away!
        let max_u32_dur = Duration::from_millis(u32::MAX as u64);
        let err = session.read_to_eoi(max_u32_dur).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert_eq!(*backend.clear_count.lock(), 1);
        assert!(!session.is_desync_suspected());
        // u32::MAX is VI_TMO_INFINITE in IVI-VISA, so timeouts must clamp to u32::MAX - 1.
        assert!(backend
            .attrs_set
            .lock()
            .contains(&(VI_ATTR_TMO_VALUE, (u32::MAX - 1) as usize)));

        // 4. explicit clear() also succeeds
        session.clear().unwrap();
        assert_eq!(*backend.clear_count.lock(), 2);
        assert!(!session.is_desync_suspected());

        // 5. read_stb
        let stb = session.read_stb().unwrap();
        assert_eq!(stb, 0x40);

        let events = monitor.recent_events(10);
        let has_spoll = events.iter().any(|e| e.direction == BusDirection::Spoll);
        assert!(has_spoll);
    }

    #[test]
    fn test_visa_3458a_enables_lf_termchar_for_cold_end_off_replies() {
        let backend = Arc::new(MockVisaBackend {
            read_chunks: Mutex::new(vec![(VI_SUCCESS_TERM_CHAR, b"HP3458A\r\n".to_vec())]),
            read_stb_val: Mutex::new(0x10),
            attrs_set: Mutex::new(Vec::new()),
            clear_count: Mutex::new(0),
        });
        let mut session = VisaSession::with_backend_for_target(
            "hp3458a",
            "GPIB0::22::INSTR",
            None,
            backend.clone(),
        )
        .unwrap();

        let attrs = backend.attrs_set.lock().clone();
        assert!(attrs.contains(&(VI_ATTR_TERMCHAR, b'\n' as usize)));
        assert!(attrs.contains(&(VI_ATTR_TERMCHAR_EN, VI_TRUE)));

        let id = session.read_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(id, "HP3458A");
    }
}
