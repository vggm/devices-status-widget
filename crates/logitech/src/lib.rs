//! Lector de batería de dispositivos Logitech tras un receptor Bolt (C547) o Unifying (C52B).
//!
//! Windows no expone la batería de estos dispositivos (no son Bluetooth), así que se
//! consulta por HID++ 2.0 en la colección vendor usage_page 0xFF00 / usage 0x0002
//! (informes largos 0x11, 20 bytes). Verificado en el equipo: el MX Master 3S
//! responde en el índice de dispositivo 3 y los huecos vacíos no responden nada.
//!
//! SOLO LECTURA: ROOT getFeature, estado de batería y getters de DEVICE_NAME.
//! Nunca se envía ninguna función set/write (DPI, canal, ajustes, emparejado).
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use dsw_core::hid::{HidApi, HidDevice, HidInfo};
use dsw_core::{Kind, Reading};

pub const VID: u16 = 0x046D;
/// Bolt, Unifying.
pub const RECEIVER_PIDS: [u16; 2] = [0xC547, 0xC52B];
pub const USAGE_PAGE: u16 = 0xFF00;
pub const USAGE_LONG: u16 = 0x0002;
/// Por esta colección llegan los errores HID++ (0x10 .. 0x8F).
pub const USAGE_SHORT: u16 = 0x0001;

pub const FEAT_DEVICE_NAME: u16 = 0x0005;
pub const FEAT_UNIFIED_BATTERY: u16 = 0x1004;
pub const FEAT_BATTERY_STATUS: u16 = 0x1000;

pub const SW_ID: u8 = 0x0A;
pub const REPORT_LONG: u8 = 0x11;
pub const REPORT_SHORT: u8 = 0x10;
pub const LONG_LEN: usize = 20;

/// Medido en el equipo: el G502 en reposo tarda 1,0-1,6 s en contestar al ping. Los huecos
/// vacíos contestan al instante con error 0x08 por la colección corta, así que esta espera
/// solo la pagan los dispositivos que callan.
pub const PING_WINDOW: Duration = Duration::from_millis(2500);
/// Espera por consulta posterior (el dispositivo ya está despierto).
pub const STEP_WINDOW: Duration = Duration::from_millis(500);
/// Presupuesto total (lectura en segundo plano cada 60 s).
pub const TOTAL_BUDGET: Duration = Duration::from_secs(4);
/// Reposo != apagado: si un dispositivo conocido no contesta y el receptor NO da error,
/// se mantiene su última lectura (con su hora) durante este tiempo.
pub const SLEEP_GRACE: Duration = Duration::from_secs(600);

/// Errores HID++ del ping: 0x08 dispositivo desconocido = hueco vacío (o el dispositivo se
/// ha movido a otro índice); 0x04 conexión fallida y 0x09 error de recurso = emparejado pero
/// el receptor no lo alcanza (apagado / fuera de alcance). Otros (p. ej. 0x07 ocupado) no
/// dicen nada del dispositivo.
pub const ERR_UNREACHABLE: [u8; 2] = [0x04, 0x09];
pub const ERR_EMPTY: u8 = 0x08;

/// Tiempos de una consulta (por defecto, las constantes de arriba).
#[derive(Clone, Copy, Debug)]
pub struct Params {
    pub ping_window: Duration,
    pub step_window: Duration,
    pub total_budget: Duration,
    pub sleep_grace: Duration,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            ping_window: PING_WINDOW,
            step_window: STEP_WINDOW,
            total_budget: TOTAL_BUDGET,
            sleep_grace: SLEEP_GRACE,
        }
    }
}

/// Reloj inyectable: tiempo monotónico (para plazos) y hora de pared (para `read_at`).
pub trait Clock: Send + Sync {
    fn monotonic(&self) -> Duration;
    fn now(&self) -> SystemTime;
}

/// Reloj real.
pub struct SystemClock;

impl Clock for SystemClock {
    fn monotonic(&self) -> Duration {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed()
    }
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// Memoria por sesión (sustituye a `_KNOWN`, `_SLOT_ID` y `_LAST_OK`).
#[derive(Default, Debug)]
pub struct LogitechState {
    /// Dispositivos que ya han contestado, en orden de aparición: (id, nombre, tipo).
    known: Vec<(String, String, Kind)>,
    /// (pid, índice) -> id, para reconocer un hueco que calla.
    slot_id: HashMap<(u16, u8), String>,
    /// Última lectura buena de cada dispositivo.
    last_ok: HashMap<String, Reading>,
    /// (pid, índice de dispositivo) -> (índice de la feature de batería, feature 0x1004 o 0x1000),
    /// anotado cuando una consulta la descubre. Sirve para reconocer sus eventos espontáneos.
    battery_feat: HashMap<(u16, u8), (u8, u16)>,
}

impl LogitechState {
    fn known_name(&self, id: &str) -> Option<&str> {
        self.known.iter().find(|k| k.0 == id).map(|k| k.1.as_str())
    }

    fn remember(&mut self, id: &str, name: &str, kind: Kind) {
        match self.known.iter_mut().find(|k| k.0 == id) {
            Some(k) => {
                k.1 = name.to_string();
                k.2 = kind;
            }
            None => self.known.push((id.to_string(), name.to_string(), kind)),
        }
    }

    /// Aplica un informe espontáneo (evento) del receptor `pid`. Devuelve la lectura
    /// actualizada solo si es un informe largo de un dispositivo conocido, de su feature de
    /// batería y con función 0 / sw_id 0 (las respuestas a nuestras peticiones llevan sw_id
    /// distinto de 0). Actualiza la caché de última lectura buena. Cualquier otra cosa -> `None`.
    pub fn apply_event(&mut self, pid: u16, report: &[u8], now: SystemTime) -> Option<Reading> {
        if report.len() != LONG_LEN || report[0] != REPORT_LONG || report[3] != 0x00 {
            return None;
        }
        let dev = report[1];
        let &(idx, feature) = self.battery_feat.get(&(pid, dev))?;
        if report[2] != idx {
            return None;
        }
        let id = self.slot_id.get(&(pid, dev))?;
        let last = self.last_ok.get(id)?;
        let (percent, charging) = match feature {
            FEAT_UNIFIED_BATTERY => parse_unified_battery(report)?,
            FEAT_BATTERY_STATUS => parse_battery_status(report)?,
            _ => return None,
        };
        let reading = Reading {
            id: last.id.clone(),
            name: last.name.clone(),
            kind: last.kind,
            percent: Some(percent),
            charging,
            connected: true,
            read_at: now,
        };
        self.last_ok.insert(reading.id.clone(), reading.clone());
        Some(reading)
    }
}

// --------------------------------------------------------------------- helpers puros
/// Informe largo HID++ de 20 bytes: 0x11, dev, feature, (función<<4)|sw_id, params.
/// Los params que no caben (más de 16 bytes) se recortan.
pub fn build_request_sw(
    dev_index: u8,
    feature_index: u8,
    function: u8,
    params: &[u8],
    sw_id: u8,
) -> [u8; LONG_LEN] {
    let mut out = [0u8; LONG_LEN];
    out[0] = REPORT_LONG;
    out[1] = dev_index;
    out[2] = feature_index;
    out[3] = ((function & 0x0F) << 4) | (sw_id & 0x0F);
    let n = params.len().min(LONG_LEN - 4);
    out[4..4 + n].copy_from_slice(&params[..n]);
    out
}

pub fn build_request(
    dev_index: u8,
    feature_index: u8,
    function: u8,
    params: &[u8],
) -> [u8; LONG_LEN] {
    build_request_sw(dev_index, feature_index, function, params, SW_ID)
}

fn params_of(resp: &[u8], minimum: usize) -> Option<&[u8]> {
    if resp.len() != LONG_LEN || resp[0] != REPORT_LONG || resp[2] == 0xFF {
        return None;
    }
    let p = &resp[4..];
    (p.len() >= minimum).then_some(p)
}

/// Feature 0x1004 get_status (función 1) -> (porcentaje, cargando).
///
/// params[0]=% de carga, [1]=flags de nivel, [2]=estado (0 descarga, 1 carga,
/// 2 carga lenta, 3 completa, 4 error). Estado 3 (completa) devuelve el % dado
/// con cargando=false. Si el % es 0 pero hay flags de nivel, se aproxima por flags.
pub fn parse_unified_battery(resp: &[u8]) -> Option<(u8, bool)> {
    let p = params_of(resp, 3)?;
    let (mut soc, flags, status) = (p[0], p[1], p[2]);
    if status > 3 || soc > 100 {
        return None;
    }
    if soc == 0 && flags != 0 {
        soc = if flags & 0x08 != 0 {
            100
        } else if flags & 0x04 != 0 {
            50
        } else if flags & 0x02 != 0 {
            15
        } else if flags & 0x01 != 0 {
            5
        } else {
            0
        };
    }
    Some((soc, status == 1 || status == 2))
}

/// Feature 0x1000 getBatteryLevelStatus (función 0) -> (porcentaje, cargando).
///
/// params[0]=nivel %, [2]=estado (0 descarga, 1/2 carga, 3 completa, 4 carga lenta).
pub fn parse_battery_status(resp: &[u8]) -> Option<(u8, bool)> {
    let p = params_of(resp, 3)?;
    let (level, status) = (p[0], p[2]);
    if level > 100 || status > 4 {
        return None;
    }
    Some((level, matches!(status, 1 | 2 | 4)))
}

const MOUSE_HINTS: [&str; 9] = [
    "mx master",
    "mx anywhere",
    "mx vertical",
    "g502",
    "g305",
    "g703",
    "g903",
    "g pro x superlight",
    "superlight",
];

pub fn kind_from_name(name: &str) -> Kind {
    let low = name.to_lowercase();
    if low.contains("mouse") || MOUSE_HINTS.iter().any(|k| low.contains(k)) {
        Kind::Mouse
    } else {
        Kind::Other
    }
}

pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
        } else {
            pending_space = true;
        }
    }
    out
}

// -------------------------------------------------------------------- transporte
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Ok,
    Err,
}

type Answer = Option<(Class, Vec<u8>)>;

/// "ok", "err" o None si el informe no corresponde a la petición.
fn match_resp(req: &[u8], resp: &[u8]) -> Option<Class> {
    if resp.len() < 5 || !matches!(resp[0], REPORT_SHORT | REPORT_LONG) || resp[1] != req[1] {
        return None;
    }
    if matches!(resp[2], 0xFF | 0x8F) && resp[3] == req[2] && resp[4] == req[3] {
        return Some(Class::Err);
    }
    if resp[0] == REPORT_LONG && resp[2] == req[2] && resp[3] == req[3] {
        return Some(Class::Ok);
    }
    None
}

/// Colección larga (peticiones y respuestas) + corta opcional (errores del receptor).
struct Link {
    long: Box<dyn HidDevice>,
    short: Option<Box<dyn HidDevice>>,
}

impl Link {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.long.write(data)
    }

    /// Lee de la larga y, si no llega nada, de la corta (10 ms como máximo cada una cuando
    /// hay colección corta). Un error de la larga se propaga; uno de la corta se ignora.
    fn read(&mut self, ms: i32) -> std::io::Result<Vec<u8>> {
        let mut buf = [0u8; 64];
        let first = if self.short.is_none() { ms } else { ms.min(10) };
        let n = self.long.read_timeout(&mut buf, first)?;
        if n > 0 {
            return Ok(buf[..n.min(64)].to_vec());
        }
        if let Some(short) = self.short.as_mut() {
            if let Ok(n) = short.read_timeout(&mut buf, ms.min(10)) {
                if n > 0 {
                    return Ok(buf[..n.min(64)].to_vec());
                }
            }
        }
        Ok(Vec::new())
    }
}

struct Ctx<'a> {
    clock: &'a dyn Clock,
    p: &'a Params,
    /// Contador de intercambios: cada uno usa su propio sw_id (1..=15, nunca 0, que es de
    /// las notificaciones), para que una respuesta tardía de una petición anterior no se
    /// confunda con la actual.
    seq: Cell<u8>,
}

impl Ctx<'_> {
    fn next_sw(&self) -> u8 {
        let n = self.seq.get();
        self.seq.set((n + 1) % 15);
        n + 1
    }
}

/// Envía todas las peticiones y recoge (estado, informe) por petición, o None.
fn exchange(
    ctx: &Ctx,
    link: &mut Link,
    reqs: &[[u8; LONG_LEN]],
    window: Duration,
    deadline: Duration,
) -> Vec<Answer> {
    let mut results: Vec<Answer> = vec![None; reqs.len()];
    if ctx.clock.monotonic() >= deadline {
        return results; // plazo agotado: no se envía nada más
    }
    let sw = ctx.next_sw();
    let reqs: Vec<[u8; LONG_LEN]> = reqs
        .iter()
        .map(|r| {
            let mut r = *r;
            r[3] = (r[3] & 0xF0) | sw;
            r
        })
        .collect();
    for r in &reqs {
        if link.write(r).is_err() {
            return results;
        }
    }
    let end = ctx.clock.monotonic().saturating_add(window).min(deadline);
    while ctx.clock.monotonic() < end && results.iter().any(Option::is_none) {
        let left = end.saturating_sub(ctx.clock.monotonic());
        let ms = (left.as_millis() as i32).max(1);
        let Ok(data) = link.read(ms.min(50)) else {
            return results; // el dispositivo se ha ido a mitad de lectura
        };
        if data.is_empty() {
            continue;
        }
        for (i, r) in reqs.iter().enumerate() {
            if results[i].is_none() {
                if let Some(kind) = match_resp(r, &data) {
                    results[i] = Some((kind, data));
                    break;
                }
            }
        }
    }
    results
}

fn one(ctx: &Ctx, link: &mut Link, req: [u8; LONG_LEN], deadline: Duration) -> Option<Vec<u8>> {
    match exchange(ctx, link, &[req], ctx.p.step_window, deadline).pop() {
        Some(Some((Class::Ok, resp))) => Some(resp),
        _ => None,
    }
}

/// Índice de la feature en el dispositivo; 0 si no existe o no responde.
fn feature_index(ctx: &Ctx, link: &mut Link, dev: u8, feature: u16, deadline: Duration) -> u8 {
    let req = build_request(dev, 0x00, 0, &[(feature >> 8) as u8, (feature & 0xFF) as u8]);
    one(ctx, link, req, deadline).map_or(0, |r| r[4])
}

fn read_name(ctx: &Ctx, link: &mut Link, dev: u8, deadline: Duration) -> Option<String> {
    let idx = feature_index(ctx, link, dev, FEAT_DEVICE_NAME, deadline);
    if idx == 0 {
        return None;
    }
    let first = one(ctx, link, build_request(dev, idx, 0, &[]), deadline)?;
    let length = first[4] as usize;
    let mut name: Vec<u8> = Vec::new();
    while length > 0 && length > name.len() && ctx.clock.monotonic() < deadline {
        let req = build_request(dev, idx, 1, &[name.len() as u8]);
        let Some(r) = one(ctx, link, req, deadline) else {
            break;
        };
        let chunk: Vec<u8> = r[4..].iter().copied().take_while(|&b| b != 0).collect();
        if chunk.is_empty() {
            break;
        }
        name.extend(chunk);
    }
    name.truncate(length);
    let text: String = name.iter().filter(|b| b.is_ascii()).map(|&b| b as char).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// (porcentaje, cargando, índice de la feature, feature).
fn battery(ctx: &Ctx, link: &mut Link, dev: u8, deadline: Duration) -> Option<(u8, bool, u8, u16)> {
    type Parser = fn(&[u8]) -> Option<(u8, bool)>;
    let steps: [(u16, u8, Parser); 2] = [
        (FEAT_UNIFIED_BATTERY, 1, parse_unified_battery),
        (FEAT_BATTERY_STATUS, 0, parse_battery_status),
    ];
    for (feature, function, parser) in steps {
        let idx = feature_index(ctx, link, dev, feature, deadline);
        if idx == 0 {
            continue;
        }
        if let Some(resp) = one(ctx, link, build_request(dev, idx, function, &[]), deadline) {
            if let Some(parsed) = parser(&resp) {
                return Some((parsed.0, parsed.1, idx, feature));
            }
        }
    }
    None
}

struct Receiver {
    pid: u16,
    long_path: String,
    short_path: Option<String>,
}

/// Un receptor por cada colección larga; la corta (si existe) del mismo PID acompaña.
fn receivers(api: &dyn HidApi) -> Vec<Receiver> {
    let mut out = Vec::new();
    for pid in RECEIVER_PIDS {
        let infos: Vec<HidInfo> =
            api.enumerate(VID, pid).into_iter().filter(|d| d.usage_page == USAGE_PAGE).collect();
        let short = infos.iter().find(|d| d.usage == USAGE_SHORT).map(|d| d.path.clone());
        for d in infos.iter().filter(|d| d.usage == USAGE_LONG) {
            out.push(Receiver { pid, long_path: d.path.clone(), short_path: short.clone() });
        }
    }
    out
}

fn off_reading(ctx: &Ctx, id: &str, name: &str, kind: Kind) -> Reading {
    Reading {
        id: id.to_string(),
        name: name.to_string(),
        kind,
        percent: None,
        charging: false,
        connected: false,
        read_at: ctx.clock.now(),
    }
}

fn query_receiver(
    api: &dyn HidApi,
    ctx: &Ctx,
    state: &mut LogitechState,
    rx: &Receiver,
    deadline: Duration,
    unreachable: &mut Vec<String>,
) -> Vec<Reading> {
    let mut readings = Vec::new();
    let Ok(long) = api.open(&rx.long_path) else {
        return readings;
    };
    // Sin colección corta solo se espera más.
    let short = rx.short_path.as_ref().and_then(|p| api.open(p).ok());
    let mut link = Link { long, short };
    let pid = rx.pid;
    let feat = [(FEAT_UNIFIED_BATTERY >> 8) as u8, (FEAT_UNIFIED_BATTERY & 0xFF) as u8];
    let pings: Vec<[u8; LONG_LEN]> = (1u8..=6).map(|i| build_request(i, 0x00, 0, &feat)).collect();
    let results = exchange(ctx, &mut link, &pings, ctx.p.ping_window, deadline);
    for (i, res) in (1u8..=6).zip(results) {
        if ctx.clock.monotonic() >= deadline {
            break;
        }
        // Sin respuesta: hueco mudo o reposo profundo (lo decide fill_known).
        let Some((class, resp)) = res else { continue };
        if class == Class::Err {
            let code = resp.get(5).copied().unwrap_or(0);
            let known = state.slot_id.get(&(pid, i)).cloned();
            if code == ERR_EMPTY {
                state.slot_id.remove(&(pid, i)); // el dispositivo pudo cambiar de índice
            } else if ERR_UNREACHABLE.contains(&code) {
                match known {
                    Some(id) => unreachable.push(id),
                    None => readings.push(off_reading(
                        ctx,
                        &format!("logitech-{pid:04x}-{i}"),
                        &format!("Logitech {pid:04X}"),
                        Kind::Other,
                    )),
                }
            }
            continue;
        }
        let Some((percent, charging, bat_idx, bat_feature)) = battery(ctx, &mut link, i, deadline) else {
            continue;
        };
        let mut name_known = true;
        let cached = state
            .slot_id
            .get(&(pid, i))
            .and_then(|id| state.known_name(id))
            .map(str::to_string);
        let name = match cached {
            Some(n) => n, // nombre en caché: ahorra presupuesto
            None => read_name(ctx, &mut link, i, deadline).unwrap_or_default(),
        };
        if name.is_empty() {
            name_known = false; // fallo transitorio: se reintenta en la próxima consulta
        }
        // Nunca se re-etiqueta como otro modelo.
        let name = if name.is_empty() { format!("Logitech {pid:04X}") } else { name };
        let mut rid = slug(&name);
        if rid.is_empty() {
            rid = format!("logitech-{pid:04x}-{i}");
        }
        let kind = kind_from_name(&name);
        if name_known {
            state.remember(&rid, &name, kind);
            state.slot_id.insert((pid, i), rid.clone());
        }
        state.battery_feat.insert((pid, i), (bat_idx, bat_feature));
        let reading = Reading {
            id: rid.clone(),
            name,
            kind,
            percent: Some(percent),
            charging,
            connected: true,
            read_at: ctx.clock.now(),
        };
        if name_known {
            state.last_ok.insert(rid, reading.clone());
        }
        readings.push(reading);
    }
    readings
}

/// Completa los dispositivos ya vistos en esta sesión que ahora no han contestado.
///
/// - El receptor dijo que no lo alcanza (error) -> apagado.
/// - Silencio sin error -> en reposo: su última lectura buena, si es reciente.
/// - Si no -> apagado.
fn fill_known(
    ctx: &Ctx,
    state: &LogitechState,
    readings: Vec<Reading>,
    unreachable: &[String],
) -> Vec<Reading> {
    let mut out = readings.clone();
    let now = ctx.clock.now();
    for (rid, name, kind) in &state.known {
        if readings.iter().any(|r| &r.id == rid) {
            continue;
        }
        let fresh = state.last_ok.get(rid).filter(|last| {
            !unreachable.contains(rid)
                && now.duration_since(last.read_at).unwrap_or(Duration::ZERO) < ctx.p.sleep_grace
        });
        match fresh {
            Some(last) => out.push(last.clone()),
            None => out.push(off_reading(ctx, rid, name, *kind)),
        }
    }
    out
}

/// Una lectura por dispositivo Logitech que responda (más los conocidos que callan).
/// Nunca falla.
pub fn query_logitech(api: &dyn HidApi, state: &mut LogitechState) -> Vec<Reading> {
    query_logitech_with(api, state, &SystemClock, &Params::default())
}

/// Como [`query_logitech`], con reloj y tiempos explícitos (para pruebas).
pub fn query_logitech_with(
    api: &dyn HidApi,
    state: &mut LogitechState,
    clock: &dyn Clock,
    params: &Params,
) -> Vec<Reading> {
    let ctx = Ctx { clock, p: params, seq: Cell::new(0) };
    // Primero se enumeran los receptores (puede esperar en la puerta de SystemHid) y solo
    // después empieza a contar el presupuesto total.
    let rxs = receivers(api);
    let deadline = clock.monotonic().saturating_add(params.total_budget);
    let mut readings = Vec::new();
    let mut unreachable = Vec::new();
    for rx in rxs {
        if clock.monotonic() >= deadline {
            break;
        }
        readings.extend(query_receiver(api, &ctx, state, &rx, deadline, &mut unreachable));
    }
    fill_known(&ctx, state, readings, &unreachable)
}

/// Espera tras un error de lectura o sin receptor antes de volver a enumerar.
pub const LISTEN_RETRY: Duration = Duration::from_secs(5);

/// Duerme `total` en pasos cortos, saliendo en cuanto `stop` se activa.
fn sleep_unless_stopped(stop: &AtomicBool, total: Duration) {
    let end = Instant::now() + total;
    while !stop.load(Ordering::SeqCst) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

/// Escucha los eventos espontáneos de batería de todos los receptores hasta que `stop` se
/// active. SOLO ESCUCHA: abre únicamente la colección larga y nunca escribe. Cada informe pasa
/// por [`LogitechState::apply_event`] y las lecturas resultantes se entregan a `on_reading`.
/// Ante un error de lectura (receptor desenchufado) suelta los manejadores, espera `retry` y
/// vuelve a enumerar. Comprueba `stop` al menos cada segundo. Los manejadores se abren con
/// `open_untracked` para no bloquear la enumeración de los demás lectores.
pub fn listen_events(
    api: &dyn HidApi,
    state: &Mutex<LogitechState>,
    stop: &AtomicBool,
    clock: &dyn Clock,
    retry: Duration,
    on_reading: &mut dyn FnMut(Reading),
) {
    while !stop.load(Ordering::SeqCst) {
        let mut links: Vec<(u16, Box<dyn HidDevice>)> = receivers(api)
            .into_iter()
            .filter_map(|rx| api.open_untracked(&rx.long_path).ok().map(|d| (rx.pid, d)))
            .collect();
        if links.is_empty() {
            sleep_unless_stopped(stop, retry);
            continue;
        }
        // Reparte el segundo de comprobación de `stop` entre los receptores.
        let timeout = (1000 / links.len() as i32).clamp(50, 1000);
        let mut buf = [0u8; 64];
        'read: while !stop.load(Ordering::SeqCst) {
            for (pid, dev) in links.iter_mut() {
                let n = match dev.read_timeout(&mut buf, timeout) {
                    Ok(n) => n,
                    Err(_) => break 'read,
                };
                if n == 0 {
                    continue;
                }
                let reading = {
                    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                    st.apply_event(*pid, &buf[..n.min(buf.len())], clock.now())
                };
                if let Some(r) = reading {
                    on_reading(r);
                }
            }
        }
        drop(links);
        if !stop.load(Ordering::SeqCst) {
            sleep_unless_stopped(stop, retry);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    // ---- reloj falso: las lecturas vacías "consumen" su tiempo de espera
    #[derive(Clone, Default)]
    struct FakeClock(Arc<AtomicU64>);

    impl FakeClock {
        fn advance(&self, ms: u64) {
            self.0.fetch_add(ms, Ordering::SeqCst);
        }
        fn ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    impl Clock for FakeClock {
        fn monotonic(&self) -> Duration {
            Duration::from_millis(self.ms())
        }
        fn now(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000) + self.monotonic()
        }
    }

    fn resp(feature_index: u8, func_sw: u8, params: &[u8], dev: u8) -> Vec<u8> {
        let mut v = vec![0x11, dev, feature_index, func_sw];
        v.extend_from_slice(params);
        v.resize(20, 0);
        v
    }

    #[derive(Clone, Copy)]
    enum Mode {
        Silent,
        Mouse,
        /// Como `Mouse`, pero también contesta a DEVICE_NAME ("G502").
        NamedMouse,
        /// Error `code` en el hueco `dev`; el resto, hueco vacío (0x08).
        Err { code: u8, dev: u8 },
        /// No contesta a las escrituras (la cola se rellena a mano).
        Passive,
    }

    struct Fake {
        mode: Mode,
        queue: VecDeque<Vec<u8>>,
        clock: FakeClock,
        closed: Arc<AtomicBool>,
        delay_ms: u64,
        ready_at: Option<u64>,
    }

    impl Fake {
        fn new(mode: Mode, clock: &FakeClock) -> Fake {
            Fake {
                mode,
                queue: VecDeque::new(),
                clock: clock.clone(),
                closed: Arc::new(AtomicBool::new(false)),
                delay_ms: 0,
                ready_at: None,
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    impl HidDevice for Fake {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.ready_at.is_none() {
                self.ready_at = Some(self.clock.ms() + self.delay_ms);
            }
            let (dev, feat, fs) = (data[1], data[2], data[3]);
            match self.mode {
                Mode::Silent | Mode::Passive => {}
                Mode::Mouse | Mode::NamedMouse => {
                    let named = matches!(self.mode, Mode::NamedMouse);
                    if dev == 3 && feat == 0 && fs >> 4 == 0 {
                        let fid = ((data[4] as u16) << 8) | data[5] as u16;
                        let idx = match fid {
                            0x1004 => 6,
                            0x0005 if named => 7,
                            _ => 0,
                        };
                        self.queue.push_back(resp(0, fs, &[idx], 3));
                    } else if dev == 3 && feat == 6 && fs >> 4 == 1 {
                        self.queue.push_back(resp(6, fs, &[72, 4, 0], 3));
                    } else if dev == 3 && feat == 7 && fs >> 4 == 0 {
                        self.queue.push_back(resp(7, fs, &[4], 3));
                    } else if dev == 3 && feat == 7 && fs >> 4 == 1 {
                        let n = data[4] as usize;
                        let chunk = &b"G502"[n.min(4)..];
                        self.queue.push_back(resp(7, fs, chunk, 3));
                    } else if feat == 0 {
                        // hueco vacío: el receptor real contesta al instante con error 0x08
                        self.queue.push_back(vec![0x10, dev, 0x8F, 0x00, fs, 0x08, 0x00]);
                    }
                }
                Mode::Err { code, dev: edev } => {
                    if dev == edev {
                        let mut v = vec![0x11, dev, 0xFF, feat, fs, code];
                        v.resize(20, 0);
                        self.queue.push_back(v);
                    } else {
                        self.queue.push_back(vec![0x10, dev, 0x8F, feat, fs, 0x08, 0x00]);
                    }
                }
            }
            Ok(data.len())
        }

        fn read_timeout(&mut self, buf: &mut [u8], timeout_ms: i32) -> io::Result<usize> {
            let waking = self.ready_at.is_some_and(|t| self.clock.ms() < t);
            if !waking {
                if let Some(p) = self.queue.pop_front() {
                    buf[..p.len()].copy_from_slice(&p);
                    return Ok(p.len());
                }
            }
            self.clock.advance(timeout_ms.max(0) as u64);
            Ok(0)
        }
    }

    type Factory = Box<dyn FnMut(&str) -> io::Result<Box<dyn HidDevice>> + Send>;

    struct FakeApi {
        infos: Vec<HidInfo>,
        factory: Mutex<Factory>,
    }

    impl HidApi for FakeApi {
        fn enumerate(&self, vendor_id: u16, product_id: u16) -> Vec<HidInfo> {
            if vendor_id == VID && product_id == 0xC547 {
                self.infos.clone()
            } else {
                Vec::new()
            }
        }
        fn open(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
            (self.factory.lock().unwrap())(path)
        }
    }

    fn info(usage: u16, path: &str) -> HidInfo {
        HidInfo {
            path: path.to_string(),
            vendor_id: VID,
            product_id: 0xC547,
            usage_page: 0xFF00,
            usage,
            interface_number: 2,
        }
    }

    fn api_with(infos: Vec<HidInfo>, factory: Factory) -> FakeApi {
        FakeApi { infos, factory: Mutex::new(factory) }
    }

    fn api_mode(mode: Mode, clock: &FakeClock) -> FakeApi {
        let clock = clock.clone();
        api_with(
            vec![info(0x0002, "x")],
            Box::new(move |_| Ok(Box::new(Fake::new(mode, &clock)))),
        )
    }

    fn params(budget_ms: u64) -> Params {
        Params { total_budget: Duration::from_millis(budget_ms), ..Params::default() }
    }

    fn q(api: &FakeApi, st: &mut LogitechState, clock: &FakeClock, budget_ms: u64) -> Vec<Reading> {
        query_logitech_with(api, st, clock, &params(budget_ms))
    }

    // ------------------------------------------------------------------ puros
    #[test]
    fn build_request_exact() {
        let req = build_request(3, 0, 0, &[0x10, 0x04]);
        let mut want = vec![0x11, 3, 0, 0x0A, 0x10, 0x04];
        want.resize(20, 0);
        assert_eq!(req.to_vec(), want);
    }

    #[test]
    fn build_request_function_and_sw_id() {
        let req = build_request_sw(1, 6, 1, &[], 0x05);
        assert_eq!(req[..4], [0x11, 1, 6, 0x15]);
        assert_eq!(req.len(), 20);
    }

    #[test]
    fn unified_discharging() {
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[85, 4, 0], 3)), Some((85, false)));
    }

    #[test]
    fn unified_charging() {
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[40, 4, 1], 3)), Some((40, true)));
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[41, 4, 2], 3)), Some((41, true)));
    }

    #[test]
    fn unified_full_returns_given_percent_not_charging() {
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[100, 8, 3], 3)), Some((100, false)));
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[97, 8, 3], 3)), Some((97, false)));
    }

    #[test]
    fn unified_zero_percent_uses_level_flags() {
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[0, 0x08, 0], 3)), Some((100, false)));
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[0, 0x04, 0], 3)), Some((50, false)));
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[0, 0x02, 0], 3)), Some((15, false)));
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[0, 0x01, 1], 3)), Some((5, true)));
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[0, 0, 0], 3)), Some((0, false)));
    }

    #[test]
    fn unified_garbage_is_none() {
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[85, 4, 4], 3)), None); // error
        assert_eq!(parse_unified_battery(&resp(6, 0x1A, &[250, 4, 0], 3)), None); // % imposible
        assert_eq!(parse_unified_battery(&resp(0xFF, 0x1A, &[85, 4, 0], 3)), None); // error HID++
        assert_eq!(parse_unified_battery(b""), None);
        assert_eq!(parse_unified_battery(&[0x11, 3, 6, 0x1A, 85]), None); // corto
        let mut long = resp(6, 0x1A, &[85, 4, 0], 3);
        long.push(0);
        assert_eq!(parse_unified_battery(&long), None); // largo
        assert_eq!(parse_unified_battery(&[0u8; 20]), None);
    }

    #[test]
    fn battery_status_fallback() {
        assert_eq!(parse_battery_status(&resp(4, 0x0A, &[60, 50, 0], 3)), Some((60, false)));
        assert_eq!(parse_battery_status(&resp(4, 0x0A, &[60, 50, 1], 3)), Some((60, true)));
        assert_eq!(parse_battery_status(&resp(4, 0x0A, &[100, 50, 3], 3)), Some((100, false)));
        assert_eq!(parse_battery_status(&resp(4, 0x0A, &[60, 50, 4], 3)), Some((60, true)));
        assert_eq!(parse_battery_status(&resp(4, 0x0A, &[60, 50, 7], 3)), None);
        assert_eq!(parse_battery_status(&[0x11, 0x03]), None);
    }

    #[test]
    fn kind_from_name_cases() {
        assert_eq!(kind_from_name("G502 X PLUS"), Kind::Mouse);
        assert_eq!(kind_from_name("MX Master 3S"), Kind::Mouse);
        assert_eq!(kind_from_name("MX Keys"), Kind::Other);
    }

    #[test]
    fn slug_cases() {
        assert_eq!(slug("G502 X PLUS"), "g502 x plus");
        assert_eq!(slug("  MX Master-3S! "), "mx master 3s");
        assert_eq!(slug("¡¡"), "");
    }

    // ------------------------------------------------------------- consultas
    #[test]
    fn query_no_receivers() {
        let clock = FakeClock::default();
        let api = api_with(vec![], Box::new(|_| Err(io::Error::other("no"))));
        assert!(q(&api, &mut LogitechState::default(), &clock, 4000).is_empty());
    }

    #[test]
    fn query_silent_device_never_raises() {
        let clock = FakeClock::default();
        let closed = Arc::new(AtomicBool::new(false));
        let (c, cl) = (clock.clone(), closed.clone());
        let api = api_with(
            vec![info(0x0002, "x")],
            Box::new(move |_| {
                let mut d = Fake::new(Mode::Silent, &c);
                d.closed = cl.clone();
                Ok(Box::new(d))
            }),
        );
        let result = q(&api, &mut LogitechState::default(), &clock, 500);
        assert!(result.iter().all(|r| !r.connected && r.percent.is_none()));
        assert!(closed.load(Ordering::SeqCst));
    }

    #[test]
    fn query_open_failure_returns_empty() {
        let clock = FakeClock::default();
        let api = api_with(
            vec![info(0x0002, "x")],
            Box::new(|_| Err(io::Error::other("dispositivo ocupado"))),
        );
        assert!(q(&api, &mut LogitechState::default(), &clock, 4000).is_empty());
    }

    /// Dispositivo que se apaga: la lectura falla a mitad -> apagado, sin pánico ni cuelgue.
    struct Dying {
        reads: u32,
    }
    impl HidDevice for Dying {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            Ok(data.len())
        }
        fn read_timeout(&mut self, _b: &mut [u8], _t: i32) -> io::Result<usize> {
            self.reads += 1;
            Err(io::Error::other("desenchufado"))
        }
    }

    #[test]
    fn device_dying_mid_read_is_off_without_hang() {
        let clock = FakeClock::default();
        let api = api_with(
            vec![info(0x0002, "x")],
            Box::new(|_| Ok(Box::new(Dying { reads: 0 }))),
        );
        let mut st = LogitechState::default();
        st.remember("g502 x plus", "G502 X PLUS", Kind::Mouse);
        let out = q(&api, &mut st, &clock, 4000);
        assert_eq!(out.len(), 1);
        assert!(!out[0].connected && out[0].percent.is_none());
        assert_eq!(clock.ms(), 0); // salió al primer error, sin esperar
    }

    #[test]
    fn query_fake_mouse() {
        let clock = FakeClock::default();
        let api = api_mode(Mode::Mouse, &clock);
        let out = q(&api, &mut LogitechState::default(), &clock, 1000);
        assert_eq!(out.len(), 1);
        let r = &out[0];
        // sin nombre legible: nunca se re-etiqueta como otro modelo
        assert_eq!(
            (r.id.as_str(), r.name.as_str(), r.percent, r.charging, r.connected),
            ("logitech c547", "Logitech C547", Some(72), false, true)
        );
        assert_eq!(r.kind, Kind::Other);
    }

    fn seeded_state() -> LogitechState {
        let mut st = LogitechState::default();
        st.remember("g502 x plus", "G502 X PLUS", Kind::Mouse);
        st.slot_id.insert((0xC547, 3), "g502 x plus".to_string());
        st
    }

    #[test]
    fn known_device_that_goes_silent_is_returned_off() {
        let clock = FakeClock::default();
        let mut st = seeded_state();
        let p = Params { sleep_grace: Duration::ZERO, total_budget: Duration::from_secs(1), ..Params::default() };
        let first = query_logitech_with(&api_mode(Mode::Mouse, &clock), &mut st, &clock, &p);
        let got: Vec<_> = first
            .iter()
            .map(|r| (r.id.as_str(), r.name.as_str(), r.percent, r.connected))
            .collect();
        // nombre en caché, no se relee
        assert_eq!(got, [("g502 x plus", "G502 X PLUS", Some(72), true)]);
        let p = Params { total_budget: Duration::from_millis(500), ..p };
        let second = query_logitech_with(&api_mode(Mode::Silent, &clock), &mut st, &clock, &p);
        let got: Vec<_> = second
            .iter()
            .map(|r| (r.id.as_str(), r.name.as_str(), r.kind, r.percent, r.connected))
            .collect();
        assert_eq!(got, [("g502 x plus", "G502 X PLUS", Kind::Mouse, None, false)]);
    }

    /// Api cuya enumeración tarda (espera en la puerta de SystemHid): consume tiempo del reloj falso.
    struct SlowEnum<'a> {
        inner: FakeApi,
        clock: &'a FakeClock,
        ms: u64,
    }

    impl HidApi for SlowEnum<'_> {
        fn enumerate(&self, vendor_id: u16, product_id: u16) -> Vec<HidInfo> {
            self.clock.advance(self.ms);
            self.inner.enumerate(vendor_id, product_id)
        }
        fn open(&self, path: &str) -> io::Result<Box<dyn HidDevice>> {
            self.inner.open(path)
        }
    }

    #[test]
    fn budget_starts_after_enumeration() {
        let clock = FakeClock::default();
        let mut st = seeded_state();
        // 2 PID x 1,5 s = 3 s de espera al enumerar; con 4 s de presupuesto aún hay que leer.
        let api = SlowEnum { inner: api_mode(Mode::Mouse, &clock), clock: &clock, ms: 1500 };
        let out = query_logitech_with(&api, &mut st, &clock, &params(4000));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].percent, Some(72));
        assert!(out[0].connected);
    }

    #[test]
    fn known_device_returned_off_even_without_receiver() {
        let clock = FakeClock::default();
        let api = api_with(vec![], Box::new(|_| Err(io::Error::other("no"))));
        let mut st = LogitechState::default();
        st.remember("g502 x plus", "G502 X PLUS", Kind::Mouse);
        let out = q(&api, &mut st, &clock, 4000);
        assert!(out.len() == 1 && out[0].percent.is_none() && !out[0].connected);
    }

    #[test]
    fn error_codes_asleep_vs_empty() {
        let clock = FakeClock::default();
        let mut st = LogitechState::default();
        let out = q(&api_mode(Mode::Err { code: 0x09, dev: 2 }, &clock), &mut st, &clock, 1000);
        assert!(out.len() == 1 && !out[0].connected && out[0].percent.is_none());
        assert_eq!(out[0].id, "logitech-c547-2");
        // hueco vacío: nada
        let out = q(&api_mode(Mode::Err { code: 0x08, dev: 2 }, &clock), &mut st, &clock, 1000);
        assert!(out.is_empty());
        let out = q(&api_mode(Mode::Err { code: 0x05, dev: 2 }, &clock), &mut st, &clock, 1000);
        assert!(out.is_empty());
    }

    #[test]
    fn slow_waking_mouse_is_read() {
        let clock = FakeClock::default();
        let c = clock.clone();
        let api = api_with(
            vec![info(0x0002, "x")],
            Box::new(move |_| {
                let mut d = Fake::new(Mode::Mouse, &c);
                d.delay_ms = 1200;
                Ok(Box::new(d))
            }),
        );
        let out = query_logitech_with(&api, &mut LogitechState::default(), &clock, &Params::default());
        let got: Vec<_> = out.iter().map(|r| (r.percent, r.connected)).collect();
        assert_eq!(got, [(Some(72), true)]);
        assert!(clock.ms() >= 1200); // esperó de verdad (en tiempo simulado)
    }

    #[test]
    fn silent_known_device_keeps_last_value_while_asleep() {
        let clock = FakeClock::default();
        let mut st = LogitechState::default();
        let first = q(&api_mode(Mode::NamedMouse, &clock), &mut st, &clock, 1000);
        let got: Vec<_> = first.iter().map(|r| (r.percent, r.connected)).collect();
        assert_eq!(got, [(Some(72), true)]);
        let second = q(&api_mode(Mode::Silent, &clock), &mut st, &clock, 500);
        // en reposo: mismo valor y misma hora de lectura (el tooltip dice "leído hace N s")
        let got: Vec<_> = second.iter().map(|r| (r.percent, r.connected, r.read_at)).collect();
        assert_eq!(got, [(Some(72), true, first[0].read_at)]);
    }

    #[test]
    fn sleep_grace_expires() {
        let clock = FakeClock::default();
        let mut st = LogitechState::default();
        q(&api_mode(Mode::NamedMouse, &clock), &mut st, &clock, 1000);
        clock.advance(599_000);
        let still = q(&api_mode(Mode::Silent, &clock), &mut st, &clock, 500);
        assert_eq!(still[0].percent, Some(72)); // 599,5 s < 600 s
        clock.advance(2_000);
        let gone = q(&api_mode(Mode::Silent, &clock), &mut st, &clock, 500);
        assert!(!gone[0].connected && gone[0].percent.is_none());
    }

    #[test]
    fn explicit_error_on_known_slot_marks_off_even_within_grace() {
        let clock = FakeClock::default();
        let mut st = LogitechState::default();
        q(&api_mode(Mode::NamedMouse, &clock), &mut st, &clock, 1000);
        // el receptor no lo alcanza
        let out = q(&api_mode(Mode::Err { code: 0x04, dev: 3 }, &clock), &mut st, &clock, 1000);
        let got: Vec<_> = out.iter().map(|r| (r.percent, r.connected)).collect();
        assert_eq!(got, [(None, false)]);
    }

    #[test]
    fn short_collection_errors_are_heard() {
        // Los errores HID++ llegan por la colección corta (0x0001), no por la larga.
        let clock = FakeClock::default();
        let (lc, sc) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (lc2, sc2, c) = (lc.clone(), sc.clone(), clock.clone());
        let api = api_with(
            vec![info(0x0002, "long"), info(0x0001, "short")],
            Box::new(move |path| {
                let mut d = Fake::new(Mode::Passive, &c);
                if path == "short" {
                    d.closed = sc2.clone();
                    // respuesta de error del receptor al ping del hueco 2 (formato real; el primer
                    // intercambio usa sw_id 1)
                    d.queue.push_back(vec![0x10, 2, 0x8F, 0x00, 0x01, 0x09, 0x00]);
                } else {
                    d.closed = lc2.clone();
                }
                Ok(Box::new(d))
            }),
        );
        let out = query_logitech_with(&api, &mut LogitechState::default(), &clock, &Params::default());
        assert!(out.len() == 1 && !out[0].connected);
        assert!(lc.load(Ordering::SeqCst) && sc.load(Ordering::SeqCst));
    }

    /// Hardware real (solo lectura). Ejecutar a mano con `--ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_hardware_read() {
        let mut st = LogitechState::default();
        for n in 1..=2 {
            let t = Instant::now();
            let out = query_logitech(&dsw_hyperx::SystemHid, &mut st);
            println!("llamada {n}: {:?}", t.elapsed());
            for r in &out {
                println!(
                    "  {} | {} | {:?} | {:?} | carga={} | conectado={}",
                    r.id, r.name, r.kind, r.percent, r.charging, r.connected
                );
            }
            if out.is_empty() {
                println!("  (sin lecturas)");
            }
        }
    }

    #[test]
    fn stale_reply_to_earlier_request_is_discarded() {
        let clock = FakeClock::default();
        let c = clock.clone();
        let api = api_with(
            vec![info(0x0002, "x")],
            Box::new(move |_| {
                let mut d = Fake::new(Mode::Mouse, &c);
                // respuesta tardía de otra consulta (sw_id 0x0A) con un índice equivocado
                d.queue.push_back(resp(0, 0x0A, &[9], 3));
                Ok(Box::new(d))
            }),
        );
        let out = q(&api, &mut LogitechState::default(), &clock, 1000);
        let got: Vec<_> = out.iter().map(|r| (r.percent, r.connected)).collect();
        assert_eq!(got, [(Some(72), true)]);
    }

    #[test]
    fn each_exchange_uses_its_own_sw_id() {
        let mut seen = Vec::new();
        let clock = FakeClock::default();
        let ctx = Ctx { clock: &clock, p: &Params::default(), seq: Cell::new(0) };
        for _ in 0..40 {
            seen.push(ctx.next_sw());
        }
        assert!(seen.iter().all(|&s| (1..=15).contains(&s)));
        assert!(seen.windows(2).all(|w| w[0] != w[1]));
    }

    #[test]
    fn no_write_after_deadline() {
        let clock = FakeClock::default();
        clock.advance(10);
        let ctx = Ctx { clock: &clock, p: &Params::default(), seq: Cell::new(0) };
        let mut link = Link { long: Box::new(Dying { reads: 0 }), short: None };
        // Dying::write funcionaría; si escribiera y leyera, clock/lecturas lo delatarían
        let res = exchange(&ctx, &mut link, &[build_request(1, 0, 0, &[])], STEP_WINDOW, Duration::from_millis(5));
        assert!(res[0].is_none());
        assert_eq!(ctx.seq.get(), 0);
    }

    #[test]
    fn failed_name_read_is_not_cached() {
        let clock = FakeClock::default();
        let mut st = LogitechState::default();
        // DEVICE_NAME no existe: se muestra la etiqueta de reserva, pero no se recuerda
        let out = q(&api_mode(Mode::Mouse, &clock), &mut st, &clock, 2000);
        assert_eq!(out[0].name, "Logitech C547");
        assert!(st.known.is_empty() && st.slot_id.is_empty());
        // siguiente consulta: el nombre sí llega y ahora se guarda
        let out = q(&api_mode(Mode::NamedMouse, &clock), &mut st, &clock, 2000);
        assert_eq!((out[0].name.as_str(), out[0].id.as_str(), out[0].kind), ("G502", "g502", Kind::Mouse));
        assert_eq!(st.known.len(), 1);
        assert_eq!(st.slot_id.get(&(0xC547, 3)).map(String::as_str), Some("g502"));
    }

    // ------------------------------------------------------------- eventos
    fn event_state() -> LogitechState {
        let mut st = LogitechState::default();
        st.remember("g502 x plus", "G502 X PLUS", Kind::Mouse);
        st.slot_id.insert((0xC547, 1), "g502 x plus".to_string());
        st.battery_feat.insert((0xC547, 1), (6, FEAT_UNIFIED_BATTERY));
        st.last_ok.insert(
            "g502 x plus".to_string(),
            Reading {
                id: "g502 x plus".into(),
                name: "G502 X PLUS".into(),
                kind: Kind::Mouse,
                percent: Some(70),
                charging: false,
                connected: true,
                read_at: SystemTime::UNIX_EPOCH,
            },
        );
        st
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn event_charging_real_bytes() {
        let mut st = event_state();
        let ev = resp(6, 0x00, &[0x4f, 0x08, 0x01, 0x02], 1);
        let r = st.apply_event(0xC547, &ev, at(5)).unwrap();
        assert_eq!(
            (r.id.as_str(), r.name.as_str(), r.kind, r.percent, r.charging, r.connected, r.read_at),
            ("g502 x plus", "G502 X PLUS", Kind::Mouse, Some(79), true, true, at(5))
        );
        assert_eq!(st.last_ok["g502 x plus"], r);
    }

    #[test]
    fn event_discharging_real_bytes() {
        let mut st = event_state();
        let ev = resp(6, 0x00, &[0x50, 0x08, 0x00, 0x00], 1);
        let r = st.apply_event(0xC547, &ev, at(9)).unwrap();
        assert_eq!((r.percent, r.charging), (Some(80), false));
    }

    #[test]
    fn event_battery_status_feature() {
        let mut st = event_state();
        st.battery_feat.insert((0xC547, 1), (4, FEAT_BATTERY_STATUS));
        let r = st.apply_event(0xC547, &resp(4, 0x00, &[60, 50, 1], 1), at(1)).unwrap();
        assert_eq!((r.percent, r.charging), (Some(60), true));
    }

    #[test]
    fn event_rejects_non_events_and_strangers() {
        let mut st = event_state();
        let p = [0x4f, 0x08, 0x01, 0x02];
        assert!(st.apply_event(0xC547, &resp(6, 0x1A, &p, 1), at(1)).is_none()); // sw_id != 0
        assert!(st.apply_event(0xC547, &resp(6, 0x10, &p, 1), at(1)).is_none()); // función 1, sw 0
        assert!(st.apply_event(0xC547, &resp(6, 0x00, &p, 2), at(1)).is_none()); // dispositivo desconocido
        assert!(st.apply_event(0xC52B, &resp(6, 0x00, &p, 1), at(1)).is_none()); // otro receptor
        assert!(st.apply_event(0xC547, &resp(7, 0x00, &p, 1), at(1)).is_none()); // otra feature
        assert!(st.apply_event(0xC547, &resp(0xFF, 0x00, &p, 1), at(1)).is_none());
        assert!(st.apply_event(0xC547, &[0x10, 1, 6, 0, 0x4f, 8, 1], at(1)).is_none()); // corto
        assert!(st.apply_event(0xC547, &[], at(1)).is_none());
        let mut long = resp(6, 0x00, &p, 1);
        long.push(0);
        assert!(st.apply_event(0xC547, &long, at(1)).is_none()); // largo
        assert!(st.apply_event(0xC547, &resp(6, 0x00, &[250, 8, 0], 1), at(1)).is_none()); // basura
        assert_eq!(st.last_ok["g502 x plus"].percent, Some(70)); // la caché no cambió
    }

    #[test]
    fn event_needs_a_good_previous_reading() {
        let mut st = event_state();
        st.last_ok.clear();
        assert!(st.apply_event(0xC547, &resp(6, 0x00, &[50, 8, 0], 1), at(1)).is_none());
    }

    #[test]
    fn query_records_battery_feature() {
        let clock = FakeClock::default();
        let mut st = LogitechState::default();
        q(&api_mode(Mode::NamedMouse, &clock), &mut st, &clock, 1000);
        assert_eq!(st.battery_feat.get(&(0xC547, 3)), Some(&(6, FEAT_UNIFIED_BATTERY)));
        let ev = resp(6, 0x00, &[55, 8, 1], 3);
        let r = st.apply_event(0xC547, &ev, at(1)).unwrap();
        assert_eq!((r.id.as_str(), r.percent, r.charging), ("g502", Some(55), true));
    }

    // ------------------------------------------------------------- escucha
    /// Dispositivo que entrega una lista de informes (o un error) y luego calla.
    struct EvDev(VecDeque<io::Result<Vec<u8>>>);
    impl HidDevice for EvDev {
        fn write(&mut self, _d: &[u8]) -> io::Result<usize> {
            panic!("la escucha nunca escribe");
        }
        fn read_timeout(&mut self, buf: &mut [u8], _t: i32) -> io::Result<usize> {
            match self.0.pop_front() {
                Some(Ok(p)) => {
                    buf[..p.len()].copy_from_slice(&p);
                    Ok(p.len())
                }
                Some(Err(e)) => Err(e),
                None => {
                    std::thread::sleep(Duration::from_millis(2));
                    Ok(0)
                }
            }
        }
    }

    /// Api que solo admite `open_untracked` (y cuenta aperturas); `open` falla.
    struct ListenApi {
        infos: Vec<HidInfo>,
        devices: Mutex<VecDeque<EvDev>>,
        opens: AtomicU64,
    }
    impl HidApi for ListenApi {
        fn enumerate(&self, v: u16, p: u16) -> Vec<HidInfo> {
            if v == VID && p == 0xC547 { self.infos.clone() } else { Vec::new() }
        }
        fn open(&self, _p: &str) -> io::Result<Box<dyn HidDevice>> {
            Err(io::Error::other("la escucha debe usar open_untracked"))
        }
        fn open_untracked(&self, _p: &str) -> io::Result<Box<dyn HidDevice>> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            match self.devices.lock().unwrap().pop_front() {
                Some(d) => Ok(Box::new(d)),
                None => Err(io::Error::other("sin más")),
            }
        }
    }

    fn run_listen(devs: Vec<EvDev>, want: usize) -> (Vec<Reading>, u64, LogitechState) {
        let api = ListenApi {
            infos: vec![info(0x0002, "x"), info(0x0001, "short")],
            devices: Mutex::new(devs.into()),
            opens: AtomicU64::new(0),
        };
        let state = Mutex::new(event_state());
        let stop = AtomicBool::new(false);
        let mut got: Vec<Reading> = Vec::new();
        listen_events(&api, &state, &stop, &SystemClock, Duration::from_millis(10), &mut |r| {
            got.push(r);
            if got.len() >= want {
                stop.store(true, Ordering::SeqCst);
            }
        });
        let opens = api.opens.load(Ordering::SeqCst);
        (got, opens, state.into_inner().unwrap())
    }

    #[test]
    fn listen_delivers_only_events_and_updates_cache() {
        let dev = EvDev(VecDeque::from([
            Ok(resp(6, 0x1A, &[1, 8, 0], 1)), // respuesta a una petición: se ignora
            Ok(resp(6, 0x00, &[0x4f, 0x08, 0x01, 0x02], 1)),
            Ok(vec![0x10, 1, 0x8F, 0, 1, 9, 0]), // corto
            Ok(resp(6, 0x00, &[0x50, 0x08, 0x00, 0x00], 1)),
        ]));
        let (got, opens, st) = run_listen(vec![dev], 2);
        let v: Vec<_> = got.iter().map(|r| (r.percent, r.charging)).collect();
        assert_eq!(v, [(Some(79), true), (Some(80), false)]);
        assert_eq!(opens, 1); // solo la colección larga
        assert_eq!(st.last_ok["g502 x plus"].percent, Some(80));
    }

    #[test]
    fn listen_reopens_after_read_error() {
        let dead = EvDev(VecDeque::from([Err(io::Error::other("desenchufado"))]));
        let alive = EvDev(VecDeque::from([Ok(resp(6, 0x00, &[0x4f, 0x08, 0x01, 0x02], 1))]));
        let (got, opens, _) = run_listen(vec![dead, alive], 1);
        assert_eq!(got.len(), 1);
        assert_eq!(opens, 2);
    }

    #[test]
    fn listen_stops_promptly_without_receivers() {
        let api = ListenApi { infos: vec![], devices: Mutex::new(VecDeque::new()), opens: AtomicU64::new(0) };
        let state = Mutex::new(LogitechState::default());
        let stop = AtomicBool::new(false);
        let t = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(150));
                stop.store(true, Ordering::SeqCst);
            });
            listen_events(&api, &state, &stop, &SystemClock, LISTEN_RETRY, &mut |_| {});
        });
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    /// Hardware real (solo escucha, nunca escribe): ~20 s en la colección larga del receptor.
    /// Ejecutar a mano con `--ignored --nocapture`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_hardware_listen() {
        let api = dsw_hyperx::SystemHid;
        // El estado se rellena con una consulta normal (solo lectura) para conocer los índices.
        let mut st = LogitechState::default();
        for r in query_logitech(&api, &mut st) {
            println!("consulta: {} | {:?} | carga={} | conectado={}", r.id, r.percent, r.charging, r.connected);
        }
        let state = Mutex::new(st);
        let stop = AtomicBool::new(false);
        let t = Instant::now();
        let mut n = 0;
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_secs(20));
                stop.store(true, Ordering::SeqCst);
            });
            listen_events(&api, &state, &stop, &SystemClock, LISTEN_RETRY, &mut |r| {
                n += 1;
                println!(
                    "[{:>5} ms] evento: {} | {:?} | carga={} | conectado={}",
                    t.elapsed().as_millis(), r.id, r.percent, r.charging, r.connected
                );
            });
        });
        println!("eventos en 20 s: {n}");
    }

    #[test]
    fn ping_budget_is_respected() {
        let clock = FakeClock::default();
        let out = q(&api_mode(Mode::Silent, &clock), &mut LogitechState::default(), &clock, 4000);
        assert!(out.is_empty());
        assert_eq!(clock.ms(), 2500); // ventana de ping, no el presupuesto entero
    }
}
