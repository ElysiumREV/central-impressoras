//! Digitalização via SANE (Linux e outros Unix).
//!
//! O SANE não é seguro para uso em várias threads, então todas as chamadas
//! acontecem numa única thread dedicada. O [`SaneBackend`] só envia pedidos
//! para ela por um canal e espera a resposta.
//!
//! Os bindings abaixo cobrem só o que usamos da API (veja `sane/sane.h`).

use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use super::{
    ColorMode, ProgressFn, Result, ScanBackend, ScanCapabilities, ScanDevice, ScanError,
    ScanSettings, ScannedImage, tidy_devices,
};

mod ffi {
    use std::ffi::{c_char, c_int, c_void};

    pub const STATUS_GOOD: c_int = 0;
    pub const STATUS_UNSUPPORTED: c_int = 1;
    pub const STATUS_CANCELLED: c_int = 2;
    pub const STATUS_DEVICE_BUSY: c_int = 3;
    pub const STATUS_INVAL: c_int = 4;
    pub const STATUS_EOF: c_int = 5;
    pub const STATUS_JAMMED: c_int = 6;
    pub const STATUS_NO_DOCS: c_int = 7;
    pub const STATUS_COVER_OPEN: c_int = 8;
    pub const STATUS_IO_ERROR: c_int = 9;
    pub const STATUS_NO_MEM: c_int = 10;
    pub const STATUS_ACCESS_DENIED: c_int = 11;
    pub const STATUS_WARMING_UP: c_int = 12;
    pub const STATUS_HW_LOCKED: c_int = 13;

    pub const TYPE_INT: c_int = 1;
    pub const TYPE_FIXED: c_int = 2;
    pub const TYPE_STRING: c_int = 3;

    pub const UNIT_PIXEL: c_int = 1;

    pub const CAP_SOFT_SELECT: c_int = 1 << 0;
    pub const CAP_INACTIVE: c_int = 1 << 5;

    pub const CONSTRAINT_RANGE: c_int = 1;
    pub const CONSTRAINT_WORD_LIST: c_int = 2;
    pub const CONSTRAINT_STRING_LIST: c_int = 3;

    pub const ACTION_GET_VALUE: c_int = 0;
    pub const ACTION_SET_VALUE: c_int = 1;

    pub const FRAME_GRAY: c_int = 0;
    pub const FRAME_RGB: c_int = 1;

    pub const FIXED_SCALE: f64 = (1 << 16) as f64;

    #[repr(C)]
    pub struct Device {
        pub name: *const c_char,
        pub vendor: *const c_char,
        pub model: *const c_char,
        pub kind: *const c_char,
    }

    #[repr(C)]
    pub struct Range {
        pub min: c_int,
        pub max: c_int,
        pub quant: c_int,
    }

    #[repr(C)]
    pub union Constraint {
        pub string_list: *const *const c_char,
        pub word_list: *const c_int,
        pub range: *const Range,
    }

    #[repr(C)]
    pub struct OptionDescriptor {
        pub name: *const c_char,
        pub title: *const c_char,
        pub desc: *const c_char,
        pub value_type: c_int,
        pub unit: c_int,
        pub size: c_int,
        pub cap: c_int,
        pub constraint_type: c_int,
        pub constraint: Constraint,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct Parameters {
        pub format: c_int,
        pub last_frame: c_int,
        pub bytes_per_line: c_int,
        pub pixels_per_line: c_int,
        pub lines: c_int,
        pub depth: c_int,
    }

    pub type AuthCallback = unsafe extern "C" fn(*const c_char, *mut c_char, *mut c_char);

    #[link(name = "sane")]
    unsafe extern "C" {
        pub fn sane_init(version_code: *mut c_int, authorize: Option<AuthCallback>) -> c_int;
        pub fn sane_exit();
        pub fn sane_get_devices(device_list: *mut *const *const Device, local_only: c_int)
        -> c_int;
        pub fn sane_open(name: *const c_char, handle: *mut *mut c_void) -> c_int;
        pub fn sane_close(handle: *mut c_void);
        pub fn sane_get_option_descriptor(
            handle: *mut c_void,
            option: c_int,
        ) -> *const OptionDescriptor;
        pub fn sane_control_option(
            handle: *mut c_void,
            option: c_int,
            action: c_int,
            value: *mut c_void,
            info: *mut c_int,
        ) -> c_int;
        pub fn sane_get_parameters(handle: *mut c_void, params: *mut Parameters) -> c_int;
        pub fn sane_start(handle: *mut c_void) -> c_int;
        pub fn sane_read(
            handle: *mut c_void,
            data: *mut u8,
            max_length: c_int,
            length: *mut c_int,
        ) -> c_int;
        pub fn sane_cancel(handle: *mut c_void);
        pub fn sane_strstatus(status: c_int) -> *const c_char;
    }
}

/// Resoluções comuns, usadas quando o scanner informa só um intervalo.
const COMMON_RESOLUTIONS: &[u32] = &[75, 100, 150, 200, 300, 600, 1200];

enum Command {
    Devices {
        refresh: bool,
        reply: mpsc::Sender<Result<Vec<ScanDevice>>>,
    },
    Capabilities {
        device_id: String,
        reply: mpsc::Sender<Result<ScanCapabilities>>,
    },
    Scan {
        device_id: String,
        settings: ScanSettings,
        progress: ProgressFn,
        cancel: Arc<AtomicBool>,
        reply: mpsc::Sender<Result<ScannedImage>>,
    },
}

/// Backend de digitalização via SANE.
pub struct SaneBackend {
    commands: Mutex<mpsc::Sender<Command>>,
}

impl SaneBackend {
    /// Inicia a thread do SANE. Erros de inicialização aparecem na primeira
    /// chamada, como [`ScanError::Unavailable`].
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("sane".into())
            .spawn(move || worker(rx))
            .expect("não foi possível criar a thread do SANE");
        Self {
            commands: Mutex::new(tx),
        }
    }

    fn request<T>(&self, make: impl FnOnce(mpsc::Sender<Result<T>>) -> Command) -> Result<T> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let sent = self
            .commands
            .lock()
            .map_err(|_| unavailable("thread do SANE travou"))?
            .send(make(reply_tx));
        if sent.is_err() {
            return Err(unavailable("thread do SANE encerrou"));
        }
        reply_rx
            .recv()
            .unwrap_or_else(|_| Err(unavailable("thread do SANE encerrou")))
    }
}

impl Default for SaneBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanBackend for SaneBackend {
    fn devices(&self, refresh: bool) -> Result<Vec<ScanDevice>> {
        self.request(|reply| Command::Devices { refresh, reply })
    }

    fn capabilities(&self, device_id: &str) -> Result<ScanCapabilities> {
        let device_id = device_id.to_owned();
        self.request(|reply| Command::Capabilities { device_id, reply })
    }

    fn scan(
        &self,
        device_id: &str,
        settings: ScanSettings,
        progress: ProgressFn,
        cancel: Arc<AtomicBool>,
    ) -> Result<ScannedImage> {
        let device_id = device_id.to_owned();
        self.request(|reply| Command::Scan {
            device_id,
            settings,
            progress,
            cancel,
            reply,
        })
    }
}

fn unavailable(message: &str) -> ScanError {
    ScanError::Unavailable(message.to_owned())
}

// --- Thread do SANE ------------------------------------------------------------

/// Quanto tempo um scanner fica aberto sem uso antes de ser fechado. Abrir
/// um scanner de rede leva vários segundos; fechar libera o aparelho para
/// outros computadores.
const IDLE_CLOSE_AFTER: Duration = Duration::from_secs(60);

fn worker(commands: mpsc::Receiver<Command>) {
    let mut version = 0;
    // SAFETY: primeira e única chamada a sane_init, nesta thread.
    let status = unsafe { ffi::sane_init(&mut version, None) };
    let init_error = (status != ffi::STATUS_GOOD)
        .then(|| format!("falha ao iniciar o SANE ({})", status_text(status)));

    let mut cached_devices: Option<Vec<ScanDevice>> = None;
    let mut open = OpenSession::default();

    loop {
        let command = match commands.recv_timeout(IDLE_CLOSE_AFTER) {
            Ok(command) => command,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                open.close();
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if let Some(error) = &init_error {
            reply_error(command, ScanError::Unavailable(error.clone()));
            continue;
        }
        match command {
            Command::Devices { refresh, reply } => {
                if refresh || cached_devices.is_none() {
                    cached_devices = list_devices().map(tidy_devices).ok();
                }
                let result = cached_devices
                    .clone()
                    .ok_or_else(|| ScanError::Io("não foi possível listar os scanners".into()));
                let _ = reply.send(result);
            }
            Command::Capabilities { device_id, reply } => {
                let result = open.get(&device_id).map(Session::capabilities);
                let _ = reply.send(result);
            }
            Command::Scan {
                device_id,
                settings,
                progress,
                cancel,
                reply,
            } => {
                let result = open
                    .get(&device_id)
                    .and_then(|session| session.scan(settings, progress, &cancel));
                // Depois de um erro de comunicação, reabre na próxima vez.
                if matches!(result, Err(ScanError::Io(_) | ScanError::DeviceNotFound)) {
                    open.close();
                }
                let _ = reply.send(result);
            }
        }
    }

    open.close();
    if init_error.is_none() {
        // SAFETY: nenhum handle continua aberto.
        unsafe { ffi::sane_exit() };
    }
}

/// O scanner aberto no momento, se houver (no máximo um por vez).
#[derive(Default)]
struct OpenSession(Option<(String, Session)>);

impl OpenSession {
    fn get(&mut self, device_id: &str) -> Result<&Session> {
        if self.0.as_ref().is_none_or(|(id, _)| id != device_id) {
            self.close();
            self.0 = Some((device_id.to_owned(), Session::open(device_id)?));
        }
        Ok(&self.0.as_ref().expect("acabou de ser aberto").1)
    }

    fn close(&mut self) {
        self.0 = None; // o Drop de Session fecha o handle
    }
}

fn reply_error(command: Command, error: ScanError) {
    let _ = match command {
        Command::Devices { reply, .. } => reply.send(Err(error)).is_ok(),
        Command::Capabilities { reply, .. } => reply.send(Err(error)).is_ok(),
        Command::Scan { reply, .. } => reply.send(Err(error)).is_ok(),
    };
}

fn list_devices() -> Result<Vec<ScanDevice>> {
    let mut list: *const *const ffi::Device = ptr::null();
    // SAFETY: SANE preenche `list` com um vetor terminado em NULL, válido até
    // a próxima chamada de sane_get_devices ou sane_exit. Copiamos tudo antes.
    let status = unsafe { ffi::sane_get_devices(&mut list, 0) };
    check(status)?;

    let mut devices = Vec::new();
    if list.is_null() {
        return Ok(devices);
    }
    let mut i = 0;
    loop {
        // SAFETY: percorremos até o NULL final, como define a API.
        let device = unsafe { *list.add(i) };
        if device.is_null() {
            break;
        }
        // SAFETY: `device` aponta para um SANE_Device válido.
        let device = unsafe { &*device };
        devices.push(ScanDevice {
            id: string(device.name),
            vendor: string(device.vendor),
            model: string(device.model),
            kind: string(device.kind),
        });
        i += 1;
    }
    Ok(devices)
}

/// Um scanner aberto. Fecha sozinho no `Drop`.
struct Session {
    handle: *mut c_void,
}

impl Session {
    fn open(device_id: &str) -> Result<Self> {
        let name = CString::new(device_id).map_err(|_| ScanError::DeviceNotFound)?;
        let mut handle = ptr::null_mut();
        // SAFETY: `name` é uma string C válida durante a chamada.
        let status = unsafe { ffi::sane_open(name.as_ptr(), &mut handle) };
        match status {
            ffi::STATUS_GOOD => Ok(Self { handle }),
            ffi::STATUS_INVAL => Err(ScanError::DeviceNotFound),
            other => Err(map_status(other)),
        }
    }

    // --- Opções ---

    /// Procura uma opção pelo nome. Busca de novo a cada vez, porque o SANE
    /// pode recarregar as opções depois de qualquer alteração.
    fn find(&self, name: &str) -> Option<(c_int, &ffi::OptionDescriptor)> {
        let count = self.option_count();
        (1..count).find_map(|index| {
            // SAFETY: índice dentro do total informado pelo próprio SANE.
            let desc = unsafe { ffi::sane_get_option_descriptor(self.handle, index) };
            // SAFETY: o descritor vale enquanto o handle estiver aberto.
            let desc = unsafe { desc.as_ref()? };
            (!desc.name.is_null() && string(desc.name) == name).then_some((index, desc))
        })
    }

    fn option_count(&self) -> c_int {
        let mut count: c_int = 0;
        // SAFETY: a opção 0 é sempre um inteiro com o total de opções.
        let status = unsafe {
            ffi::sane_control_option(
                self.handle,
                0,
                ffi::ACTION_GET_VALUE,
                (&mut count as *mut c_int).cast(),
                ptr::null_mut(),
            )
        };
        if status == ffi::STATUS_GOOD { count } else { 0 }
    }

    /// Opção que existe, está ativa e pode ser alterada.
    fn settable(&self, name: &str) -> Option<(c_int, &ffi::OptionDescriptor)> {
        self.find(name)
            .filter(|(_, d)| d.cap & ffi::CAP_INACTIVE == 0 && d.cap & ffi::CAP_SOFT_SELECT != 0)
    }

    fn set_number(&self, name: &str, value: f64) -> Result<()> {
        let Some((index, desc)) = self.settable(name) else {
            return Ok(()); // opção opcional: o scanner não tem, seguimos sem ela
        };
        if desc.size != size_of::<c_int>() as c_int {
            return Ok(()); // vetores de valores não são usados aqui
        }
        let mut word: c_int = match desc.value_type {
            ffi::TYPE_INT => value.round() as c_int,
            ffi::TYPE_FIXED => (value * ffi::FIXED_SCALE).round() as c_int,
            _ => return Ok(()),
        };
        self.set_raw(index, (&mut word as *mut c_int).cast())
    }

    fn set_string(&self, name: &str, value: &str) -> Result<()> {
        let Some((index, desc)) = self.settable(name) else {
            return Ok(());
        };
        if desc.value_type != ffi::TYPE_STRING {
            return Ok(());
        }
        let mut buffer = vec![0u8; desc.size.max(1) as usize];
        let len = value.len().min(buffer.len() - 1);
        buffer[..len].copy_from_slice(&value.as_bytes()[..len]);
        self.set_raw(index, buffer.as_mut_ptr().cast())
    }

    fn set_raw(&self, index: c_int, value: *mut c_void) -> Result<()> {
        // SAFETY: `value` aponta para um buffer do tamanho exigido pela opção.
        let status = unsafe {
            ffi::sane_control_option(
                self.handle,
                index,
                ffi::ACTION_SET_VALUE,
                value,
                ptr::null_mut(),
            )
        };
        check(status)
    }

    /// Mínimo e máximo de uma opção numérica com restrição de intervalo.
    fn range(&self, name: &str) -> Option<(f64, f64)> {
        let (_, desc) = self.find(name)?;
        if desc.constraint_type != ffi::CONSTRAINT_RANGE {
            return None;
        }
        // SAFETY: com CONSTRAINT_RANGE, o campo `range` é o válido.
        let range = unsafe { desc.constraint.range.as_ref()? };
        Some((unfix(desc, range.min), unfix(desc, range.max)))
    }

    fn number_choices(&self, name: &str) -> Vec<f64> {
        let Some((_, desc)) = self.find(name) else {
            return Vec::new();
        };
        match desc.constraint_type {
            ffi::CONSTRAINT_WORD_LIST => {
                // SAFETY: com WORD_LIST, o primeiro elemento é o tamanho da lista.
                unsafe {
                    let list = desc.constraint.word_list;
                    if list.is_null() {
                        return Vec::new();
                    }
                    let len = (*list).max(0) as usize;
                    (1..=len).map(|i| unfix(desc, *list.add(i))).collect()
                }
            }
            ffi::CONSTRAINT_RANGE => {
                let Some((min, max)) = self.range(name) else {
                    return Vec::new();
                };
                COMMON_RESOLUTIONS
                    .iter()
                    .map(|r| f64::from(*r))
                    .filter(|r| (min..=max).contains(r))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn string_choices(&self, name: &str) -> Vec<String> {
        let Some((_, desc)) = self.find(name) else {
            return Vec::new();
        };
        if desc.constraint_type != ffi::CONSTRAINT_STRING_LIST {
            return Vec::new();
        }
        let mut out = Vec::new();
        // SAFETY: com STRING_LIST, a lista termina em NULL.
        unsafe {
            let mut item = desc.constraint.string_list;
            if item.is_null() {
                return out;
            }
            while !(*item).is_null() {
                out.push(string(*item));
                item = item.add(1);
            }
        }
        out
    }

    /// Nome que este scanner usa para o modo pedido (cada backend escreve
    /// de um jeito: "Color", "color", "Colour", "Gray", "Grey"...).
    fn mode_name(&self, mode: ColorMode) -> Option<String> {
        self.string_choices("mode")
            .into_iter()
            .find(|name| mode_of(name) == Some(mode))
    }

    fn capabilities(&self) -> ScanCapabilities {
        let mut resolutions: Vec<u32> = self
            .number_choices("resolution")
            .into_iter()
            .filter(|r| *r > 0.0)
            .map(|r| r.round() as u32)
            .collect();
        resolutions.sort_unstable();
        resolutions.dedup();

        let mut modes: Vec<ColorMode> = self
            .string_choices("mode")
            .iter()
            .filter_map(|name| mode_of(name))
            .collect();
        modes.sort_by_key(|m| *m != ColorMode::Color);
        modes.dedup();

        ScanCapabilities { resolutions, modes }
    }

    // --- Digitalização ---

    fn configure(&self, settings: ScanSettings) -> Result<()> {
        if let Some(mode) = self.mode_name(settings.mode) {
            self.set_string("mode", &mode)?;
        }
        self.set_number("resolution", f64::from(settings.resolution))?;

        // Área: começa no canto e vai até o tamanho do papel (limitado ao vidro).
        let pixel_units = self
            .find("br-x")
            .is_some_and(|(_, d)| d.unit == ffi::UNIT_PIXEL);
        let to_units = |mm: f64| {
            if pixel_units {
                mm / 25.4 * f64::from(settings.resolution)
            } else {
                mm
            }
        };
        self.set_number("tl-x", 0.0)?;
        self.set_number("tl-y", 0.0)?;
        let max_x = self.range("br-x").map(|(_, max)| max);
        let max_y = self.range("br-y").map(|(_, max)| max);
        let (width, height) = match settings.area.size_mm() {
            Some((w, h)) => (Some(to_units(w)), Some(to_units(h))),
            None => (max_x, max_y),
        };
        if let Some(width) = width {
            self.set_number("br-x", max_x.map_or(width, |max| width.min(max)))?;
        }
        if let Some(height) = height {
            self.set_number("br-y", max_y.map_or(height, |max| height.min(max)))?;
        }
        Ok(())
    }

    fn scan(
        &self,
        settings: ScanSettings,
        progress: ProgressFn,
        cancel: &AtomicBool,
    ) -> Result<ScannedImage> {
        let result = self.read_image(settings, progress, cancel);
        // SAFETY: handle aberto. A API exige sane_cancel ao fim de cada
        // página (com sucesso ou não); isso deixa o scanner pronto para a próxima.
        unsafe { ffi::sane_cancel(self.handle) };
        result
    }

    fn read_image(
        &self,
        settings: ScanSettings,
        mut progress: ProgressFn,
        cancel: &AtomicBool,
    ) -> Result<ScannedImage> {
        self.configure(settings)?;
        progress(0.0);

        // SAFETY: handle aberto.
        check(unsafe { ffi::sane_start(self.handle) })?;
        let mut params = ffi::Parameters::default();
        // SAFETY: handle aberto e `params` com o layout de SANE_Parameters.
        check(unsafe { ffi::sane_get_parameters(self.handle, &mut params) })?;

        let channels = match params.format {
            ffi::FRAME_GRAY => 1,
            ffi::FRAME_RGB => 3,
            other => return Err(ScanError::Unsupported(format!("formato de quadro {other}"))),
        };
        if !matches!(params.depth, 1 | 8 | 16) {
            return Err(ScanError::Unsupported(format!(
                "profundidade de {} bits",
                params.depth
            )));
        }
        let bytes_per_line = params.bytes_per_line.max(1) as usize;
        let expected = (params.lines > 0).then(|| bytes_per_line * params.lines as usize);

        let mut raw = Vec::with_capacity(expected.unwrap_or(0));
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ScanError::Cancelled); // `scan` chama sane_cancel
            }
            let mut len: c_int = 0;
            // SAFETY: `chunk` tem o tamanho informado.
            let status = unsafe {
                ffi::sane_read(
                    self.handle,
                    chunk.as_mut_ptr(),
                    chunk.len() as c_int,
                    &mut len,
                )
            };
            match status {
                ffi::STATUS_GOOD => {
                    raw.extend_from_slice(&chunk[..len.max(0) as usize]);
                    if let Some(total) = expected {
                        progress((raw.len() as f32 / total as f32).min(1.0));
                    }
                }
                ffi::STATUS_EOF => break,
                other => return Err(map_status(other)),
            }
        }

        if params.last_frame == 0 {
            return Err(ScanError::Unsupported("imagem em vários quadros".into()));
        }
        progress(1.0);

        let width = params.pixels_per_line.max(0) as usize;
        let height = raw.len() / bytes_per_line;
        let mode = if channels == 3 {
            ColorMode::Color
        } else {
            ColorMode::Gray
        };
        let pixels = to_8bit(&raw, width, height, bytes_per_line, channels, params.depth);

        Ok(ScannedImage {
            width: width as u32,
            height: height as u32,
            mode,
            resolution: settings.resolution,
            pixels,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: handle aberto por sane_open e ainda não fechado. Cancelar
        // antes de fechar encerra qualquer digitalização em andamento.
        unsafe {
            ffi::sane_cancel(self.handle);
            ffi::sane_close(self.handle);
        }
    }
}

/// Converte as linhas do SANE (com possível preenchimento no fim e 1, 8 ou
/// 16 bits por amostra) em pixels de 8 bits contínuos.
fn to_8bit(
    raw: &[u8],
    width: usize,
    height: usize,
    bytes_per_line: usize,
    channels: usize,
    depth: c_int,
) -> Vec<u8> {
    let samples = width * channels;
    let mut out = Vec::with_capacity(samples * height);
    for line in raw.chunks_exact(bytes_per_line).take(height) {
        match depth {
            8 => out.extend_from_slice(&line[..samples.min(line.len())]),
            16 => out.extend(
                line.as_chunks::<2>()
                    .0
                    .iter()
                    .take(samples)
                    .map(|s| (u16::from_ne_bytes(*s) >> 8) as u8),
            ),
            // 1 bit: bit ligado é preto, do bit mais significativo para o menor.
            _ => out.extend((0..samples).map(|i| {
                let bit = line.get(i / 8).map_or(0, |b| (b >> (7 - i % 8)) & 1);
                if bit == 1 { 0 } else { 255 }
            })),
        }
    }
    out
}

fn mode_of(name: &str) -> Option<ColorMode> {
    let name = name.to_lowercase();
    if name.contains("color") || name.contains("colour") {
        Some(ColorMode::Color)
    } else if name.contains("gray") || name.contains("grey") {
        Some(ColorMode::Gray)
    } else {
        None
    }
}

fn unfix(desc: &ffi::OptionDescriptor, word: c_int) -> f64 {
    if desc.value_type == ffi::TYPE_FIXED {
        f64::from(word) / ffi::FIXED_SCALE
    } else {
        f64::from(word)
    }
}

fn string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: SANE só entrega strings C terminadas em NUL.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

fn status_text(status: c_int) -> String {
    // SAFETY: sane_strstatus devolve uma string estática.
    string(unsafe { ffi::sane_strstatus(status) })
}

fn check(status: c_int) -> Result<()> {
    if status == ffi::STATUS_GOOD {
        Ok(())
    } else {
        Err(map_status(status))
    }
}

fn map_status(status: c_int) -> ScanError {
    match status {
        ffi::STATUS_CANCELLED => ScanError::Cancelled,
        ffi::STATUS_DEVICE_BUSY | ffi::STATUS_WARMING_UP | ffi::STATUS_HW_LOCKED => ScanError::Busy,
        ffi::STATUS_JAMMED => ScanError::Jammed,
        ffi::STATUS_NO_DOCS => ScanError::NoDocuments,
        ffi::STATUS_COVER_OPEN => ScanError::CoverOpen,
        ffi::STATUS_ACCESS_DENIED => ScanError::AccessDenied,
        ffi::STATUS_UNSUPPORTED => ScanError::Unsupported(status_text(status)),
        ffi::STATUS_NO_MEM | ffi::STATUS_IO_ERROR | ffi::STATUS_INVAL => {
            ScanError::Io(status_text(status))
        }
        other => ScanError::Io(status_text(other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconhece_nomes_de_modo() {
        assert_eq!(mode_of("Color"), Some(ColorMode::Color));
        assert_eq!(mode_of("24bit Colour"), Some(ColorMode::Color));
        assert_eq!(mode_of("Grey"), Some(ColorMode::Gray));
        assert_eq!(mode_of("Lineart"), None);
    }

    #[test]
    fn converte_linhas_com_preenchimento() {
        // 2 pixels cinza de 8 bits por linha, com 2 bytes de preenchimento.
        let raw = [10, 20, 0, 0, 30, 40, 0, 0];
        assert_eq!(to_8bit(&raw, 2, 2, 4, 1, 8), vec![10, 20, 30, 40]);

        // 1 bit: 0b1010_0000 → preto, branco, preto, branco.
        assert_eq!(to_8bit(&[0b1010_0000], 4, 1, 1, 1, 1), vec![0, 255, 0, 255]);

        // 16 bits: fica o byte mais significativo.
        let raw: Vec<u8> = [0xAB00u16, 0x1200]
            .iter()
            .flat_map(|v| v.to_ne_bytes())
            .collect();
        assert_eq!(to_8bit(&raw, 2, 1, 4, 1, 16), vec![0xAB, 0x12]);
    }
}
