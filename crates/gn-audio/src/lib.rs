//! Audio del motor (Fase 6): mezclador de canales, caché de muestras en RAM
//! y sonido espacial 3D, sobre `rodio` sin exponer sus tipos (como
//! `gn-scene` con `hecs` o `gn-physics` con `rapier3d`, D44).
//!
//! El motor se crea al arrancar el Modo Play y se destruye al pararlo. Sin
//! dispositivo de salida (headless/CI) queda en **modo silencioso**: la
//! lógica de canales, caché y oyente sigue viva y testeable, y nada hace
//! `panic`.
//!
//! Cada canal activo es un [`rodio::Player`] (2D) o un
//! [`rodio::SpatialPlayer`] (3D). Las muestras se leen una vez del disco y se
//! guardan como `Arc<Vec<u8>>`: reproducir el mismo efecto otra vez no vuelve
//! a tocar el disco.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gn_log::{info, warn};
use gn_math::{Quat, Vec3};

/// Separación entre los dos oídos del oyente, en metros.
pub const EAR_SEPARATION: f32 = 0.18;

/// Distancia máxima de atenuación por defecto de un sonido 3D (metros).
pub const DEFAULT_MAX_DISTANCE: f32 = 25.0;

/// Oyente 3D: posición de la cabeza y de cada oído, sincronizada con la
/// cámara principal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    /// Posición de la cabeza (la cámara).
    pub position: Vec3,
    /// Oído izquierdo.
    pub left_ear: Vec3,
    /// Oído derecho.
    pub right_ear: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Self::from_camera(Vec3::ZERO, Quat::IDENTITY)
    }
}

impl Listener {
    /// Oyente de una cámara en `position` con su rotación global: un oído a
    /// cada lado, separados [`EAR_SEPARATION`], a lo largo del eje derecho
    /// (`+X` de la cámara) del mundo.
    pub fn from_camera(position: Vec3, rotation: Quat) -> Self {
        let right = (rotation * Vec3::X).normalize_or_zero();
        let half = right * (EAR_SEPARATION * 0.5);
        Self {
            position,
            left_ear: position - half,
            right_ear: position + half,
        }
    }
}

/// Opciones de un sonido: volumen base y distancia máxima de atenuación.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundOptions {
    /// Volumen 0.0..=1.0 pedido por el script.
    pub volume: f32,
    /// Distancia (m) a la que un sonido 3D deja de oírse.
    pub max_distance: f32,
}

impl Default for SoundOptions {
    fn default() -> Self {
        Self {
            volume: 1.0,
            max_distance: DEFAULT_MAX_DISTANCE,
        }
    }
}

impl SoundOptions {
    /// Opciones con los valores ya acotados a rangos válidos.
    pub fn new(volume: f32, max_distance: f32) -> Self {
        Self {
            volume: volume.clamp(0.0, 1.0),
            max_distance: max_distance.max(0.01),
        }
    }
}

/// Atenuación lineal por distancia: 1 en el oyente y 0 a `max_distance`.
pub fn attenuation(distance: f32, max_distance: f32) -> f32 {
    if max_distance <= 0.0 {
        return 0.0;
    }
    (1.0 - distance.max(0.0) / max_distance).clamp(0.0, 1.0)
}

/// Qué tipo de canal es un sonido activo (2D o espacial 3D).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundKind {
    /// Sonido plano, sin posición.
    Flat,
    /// Sonido direccional con posición en el mundo.
    Spatial,
}

/// Canal de reproducción: el reproductor real o el marcador del modo
/// silencioso (sin dispositivo de salida).
enum Channel {
    Flat(rodio::Player),
    Spatial(rodio::SpatialPlayer),
    Silent,
}

/// Un sonido activo del mezclador.
struct ActiveSound {
    channel: Channel,
    kind: SoundKind,
    /// Volumen base pedido (antes de la atenuación por distancia).
    volume: f32,
    max_distance: f32,
    /// Posición del emisor en los sonidos 3D (fija o de la entidad seguida).
    position: Option<Vec3>,
    /// Entidad que sigue este sonido (`play_on`/`loop_on`), si la hay.
    follow: Option<u64>,
    /// Suena en bucle hasta detenerlo (los puntuales se podan al acabar).
    looping: bool,
    /// Pausado por su handle (`pause`/`resume`), independiente de la pausa
    /// global del Modo Play.
    paused: bool,
}

/// Motor de audio del Modo Play: mezclador, caché de muestras y oyente.
pub struct AudioEngine {
    /// Salida real del sistema, o `None` mientras no haga falta (la salida
    /// se abre bajo demanda con el primer sonido) o en modo silencioso.
    output: Option<rodio::MixerDeviceSink>,
    /// ¿Intentar abrir el dispositivo cuando haga falta? `false` en el modo
    /// silencioso explícito (tests headless), que nunca toca el hardware.
    auto_device: bool,
    /// El dispositivo ya falló una vez: no se reintenta en cada sonido.
    device_failed: bool,
    /// Muestras crudas por ruta: la caché en RAM de efectos repetidos.
    cache: HashMap<PathBuf, Arc<Vec<u8>>>,
    /// Canales activos por handle.
    sounds: HashMap<u64, ActiveSound>,
    /// Siguiente handle que reparte el motor.
    next_handle: u64,
    listener: Listener,
    paused: bool,
}

impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioEngine {
    /// Motor del Modo Play: abre el dispositivo de salida por defecto la
    /// primera vez que suena algo. Sin dispositivo (headless, CI, máquina
    /// sin tarjeta) avisa una vez y sigue en silencio, sin panic.
    pub fn new() -> Self {
        Self {
            auto_device: true,
            ..Self::silent()
        }
    }

    /// Motor sin dispositivo de salida: la lógica (caché, canales, oyente)
    /// funciona y no se oye nada, sin tocar el hardware. Es lo que usan los
    /// tests headless.
    pub fn silent() -> Self {
        Self {
            output: None,
            auto_device: false,
            device_failed: false,
            cache: HashMap::new(),
            sounds: HashMap::new(),
            next_handle: 0,
            listener: Listener::default(),
            paused: false,
        }
    }

    /// Abre la salida si hace falta y se puede; devuelve si hay salida real.
    fn ensure_output(&mut self) -> bool {
        if self.output.is_some() {
            return true;
        }
        if !self.auto_device || self.device_failed {
            return false;
        }
        match rodio::DeviceSinkBuilder::open_default_sink() {
            Ok(output) => {
                info!("audio: dispositivo de salida abierto");
                self.output = Some(output);
                true
            }
            Err(error) => {
                warn!("audio: sin dispositivo de salida ({error}); se sigue en silencio");
                self.device_failed = true;
                false
            }
        }
    }

    /// ¿Hay dispositivo de salida abierto?
    pub fn is_available(&self) -> bool {
        self.output.is_some()
    }

    /// Oyente actual (lo fija el anfitrión con la cámara principal).
    pub fn listener(&self) -> Listener {
        self.listener
    }

    /// Actualiza el oyente y la posición de los oídos de todos los canales
    /// espaciales activos.
    pub fn set_listener(&mut self, listener: Listener) {
        self.listener = listener;
        for sound in self.sounds.values() {
            if let Channel::Spatial(player) = &sound.channel {
                player.set_left_ear_position(listener.left_ear.to_array());
                player.set_right_ear_position(listener.right_ear.to_array());
            }
        }
        self.apply_volumes();
    }

    /// ¿Las muestras de `path` están ya en la caché de RAM?
    pub fn is_cached(&self, path: &Path) -> bool {
        self.cache.contains_key(path)
    }

    /// Bytes de la muestra: de la caché o del disco la primera vez.
    fn samples(&mut self, path: &Path) -> Option<Arc<Vec<u8>>> {
        if let Some(cached) = self.cache.get(path) {
            return Some(cached.clone());
        }
        match std::fs::read(path) {
            Ok(bytes) => {
                let bytes = Arc::new(bytes);
                self.cache.insert(path.to_path_buf(), bytes.clone());
                Some(bytes)
            }
            Err(error) => {
                warn!("audio: no se pudo leer {}: {error}", path.display());
                None
            }
        }
    }

    /// Reproduce un sonido plano 2D una vez. Devuelve su handle.
    pub fn play(&mut self, path: &Path, volume: f32) -> Option<u64> {
        self.start(
            path,
            SoundOptions::new(volume, DEFAULT_MAX_DISTANCE),
            false,
            None,
            None,
        )
    }

    /// Reproduce un sonido plano 2D en bucle infinito hasta detenerlo.
    pub fn play_loop(&mut self, path: &Path, volume: f32) -> Option<u64> {
        self.start(
            path,
            SoundOptions::new(volume, DEFAULT_MAX_DISTANCE),
            true,
            None,
            None,
        )
    }

    /// Reproduce un sonido 3D en `position`.
    pub fn play_at(&mut self, path: &Path, position: Vec3, options: SoundOptions) -> Option<u64> {
        self.start(path, options, false, Some(position), None)
    }

    /// Reproduce un sonido 3D que sigue a la entidad `entity` (id del
    /// anfitrión) en cada actualización.
    pub fn play_on(
        &mut self,
        path: &Path,
        entity: u64,
        position: Vec3,
        options: SoundOptions,
    ) -> Option<u64> {
        self.start(path, options, false, Some(position), Some(entity))
    }

    /// Como [`Self::play_on`] pero en bucle.
    pub fn loop_on(
        &mut self,
        path: &Path,
        entity: u64,
        position: Vec3,
        options: SoundOptions,
    ) -> Option<u64> {
        self.start(path, options, true, Some(position), Some(entity))
    }

    fn start(
        &mut self,
        path: &Path,
        options: SoundOptions,
        looping: bool,
        position: Option<Vec3>,
        follow: Option<u64>,
    ) -> Option<u64> {
        let samples = self.samples(path)?;
        // La salida se abre bajo demanda: el primer sonido del Play paga el
        // coste de abrir el dispositivo (una vez por sesión).
        self.ensure_output();
        let channel = self.build_channel(&samples, looping, position, options)?;
        let handle = self.next_handle;
        self.next_handle += 1;
        self.sounds.insert(
            handle,
            ActiveSound {
                channel,
                kind: if position.is_some() {
                    SoundKind::Spatial
                } else {
                    SoundKind::Flat
                },
                volume: options.volume,
                max_distance: options.max_distance,
                position,
                follow,
                looping,
                paused: false,
            },
        );
        Some(handle)
    }

    /// Crea el reproductor (o el marcador silencioso) de un sonido.
    fn build_channel(
        &self,
        samples: &Arc<Vec<u8>>,
        looping: bool,
        position: Option<Vec3>,
        options: SoundOptions,
    ) -> Option<Channel> {
        let Some(output) = self.output.as_ref() else {
            return Some(Channel::Silent);
        };
        let mixer = output.mixer();
        let cursor = ArcCursor::new(samples.clone());
        match position {
            Some(position) => {
                let player = rodio::SpatialPlayer::connect_new(
                    mixer,
                    position.to_array(),
                    self.listener.left_ear.to_array(),
                    self.listener.right_ear.to_array(),
                );
                player.set_volume(self.spatial_volume(position, options));
                if looping {
                    player.append(rodio::Decoder::new_looped(cursor).ok()?);
                } else {
                    player.append(rodio::Decoder::new(cursor).ok()?);
                }
                if self.paused {
                    player.pause();
                }
                Some(Channel::Spatial(player))
            }
            None => {
                let player = rodio::Player::connect_new(mixer);
                player.set_volume(options.volume);
                if looping {
                    player.append(rodio::Decoder::new_looped(cursor).ok()?);
                } else {
                    player.append(rodio::Decoder::new(cursor).ok()?);
                }
                if self.paused {
                    player.pause();
                }
                Some(Channel::Flat(player))
            }
        }
    }

    /// Volumen efectivo de un sonido 3D: el pedido por la atenuación.
    fn spatial_volume(&self, position: Vec3, options: SoundOptions) -> f32 {
        let distance = (position - self.listener.position).length();
        options.volume * attenuation(distance, options.max_distance)
    }

    /// Reaplica el volumen (con atenuación) a todos los canales.
    fn apply_volumes(&mut self) {
        for sound in self.sounds.values() {
            let volume = match sound.position {
                Some(position) => {
                    let distance = (position - self.listener.position).length();
                    sound.volume * attenuation(distance, sound.max_distance)
                }
                None => sound.volume,
            };
            match &sound.channel {
                Channel::Flat(player) => player.set_volume(volume),
                Channel::Spatial(player) => player.set_volume(volume),
                Channel::Silent => {}
            }
        }
    }

    /// Actualiza la posición de los sonidos ligados a entidades (el
    /// anfitrión pasa la posición global de cada id en cada frame) y poda los
    /// canales puntuales que ya terminaron.
    pub fn update_followed(&mut self, positions: &HashMap<u64, Vec3>) {
        for sound in self.sounds.values_mut() {
            let Some(follow) = sound.follow else {
                continue;
            };
            let Some(position) = positions.get(&follow).copied() else {
                continue;
            };
            sound.position = Some(position);
            if let Channel::Spatial(player) = &sound.channel {
                player.set_emitter_position(position.to_array());
            }
        }
        // Un efecto de un solo uso que ya terminó no deja canal colgado (el
        // en bucle sigue hasta que lo paren). En silencio no hay cola real:
        // los canales se conservan para poder probarlos.
        self.sounds.retain(|_, sound| {
            if sound.looping {
                return true;
            }
            match &sound.channel {
                Channel::Flat(player) => !player.empty(),
                Channel::Spatial(player) => !player.empty(),
                Channel::Silent => true,
            }
        });
        self.apply_volumes();
    }

    /// Detiene y elimina un canal por su handle. Devuelve si existía.
    pub fn stop(&mut self, handle: u64) -> bool {
        let Some(sound) = self.sounds.remove(&handle) else {
            return false;
        };
        match sound.channel {
            Channel::Flat(player) => player.stop(),
            Channel::Spatial(player) => player.stop(),
            Channel::Silent => {}
        }
        true
    }

    /// Pausa un canal por su handle sin destruirlo: conserva su posición.
    /// Devuelve si el canal existía.
    pub fn pause(&mut self, handle: u64) -> bool {
        let Some(sound) = self.sounds.get_mut(&handle) else {
            return false;
        };
        sound.paused = true;
        match &sound.channel {
            Channel::Flat(player) => player.pause(),
            Channel::Spatial(player) => player.pause(),
            Channel::Silent => {}
        }
        true
    }

    /// Reanuda un canal pausado desde donde estaba. Con el Modo Play entero
    /// en pausa solo se levanta la pausa individual (el silencio global
    /// sigue mandando). Devuelve si el canal existía.
    pub fn resume(&mut self, handle: u64) -> bool {
        let global_pause = self.paused;
        let Some(sound) = self.sounds.get_mut(&handle) else {
            return false;
        };
        sound.paused = false;
        if global_pause {
            return true;
        }
        match &sound.channel {
            Channel::Flat(player) => player.play(),
            Channel::Spatial(player) => player.play(),
            Channel::Silent => {}
        }
        true
    }

    /// ¿Está pausado un canal por su handle? (None si no existe).
    pub fn is_paused(&self, handle: u64) -> Option<bool> {
        self.sounds.get(&handle).map(|sound| sound.paused)
    }

    /// Ajusta el volumen (0.0..=1.0) de un canal en tiempo real.
    pub fn set_volume(&mut self, handle: u64, volume: f32) {
        if let Some(sound) = self.sounds.get_mut(&handle) {
            sound.volume = volume.clamp(0.0, 1.0);
        }
        self.apply_volumes();
    }

    /// Detiene todos los sonidos en curso y vacía el mezclador.
    pub fn stop_all(&mut self) {
        let handles: Vec<u64> = self.sounds.keys().copied().collect();
        for handle in handles {
            self.stop(handle);
        }
    }

    /// Pausa o reanuda todos los canales (botón Pausa del Modo Play).
    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        for sound in self.sounds.values() {
            // La pausa individual de un canal se respeta al reanudar.
            let play = !paused && !sound.paused;
            match &sound.channel {
                Channel::Flat(player) => {
                    if paused {
                        player.pause();
                    } else if play {
                        player.play();
                    }
                }
                Channel::Spatial(player) => {
                    if paused {
                        player.pause();
                    } else if play {
                        player.play();
                    }
                }
                Channel::Silent => {}
            }
        }
    }

    /// Canales activos ahora mismo.
    pub fn active_count(&self) -> usize {
        self.sounds.len()
    }

    /// Tipo (2D o 3D) de un canal activo, si existe.
    pub fn kind_of(&self, handle: u64) -> Option<SoundKind> {
        self.sounds.get(&handle).map(|sound| sound.kind)
    }

    /// Volumen base guardado de un canal activo, si existe.
    pub fn volume_of(&self, handle: u64) -> Option<f32> {
        self.sounds.get(&handle).map(|sound| sound.volume)
    }

    /// Muestras ya cacheadas (para tests y diagnóstico).
    pub fn cached_samples(&self) -> usize {
        self.cache.len()
    }
}

/// Lector `Read + Seek` sobre los bytes compartidos de la caché: el
/// decodificador de rodio lee la muestra desde RAM sin copiarla.
struct ArcCursor {
    bytes: Arc<Vec<u8>>,
    position: usize,
}

impl ArcCursor {
    fn new(bytes: Arc<Vec<u8>>) -> Self {
        Self { bytes, position: 0 }
    }
}

impl Read for ArcCursor {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let start = self.position.min(self.bytes.len());
        let available = &self.bytes[start..];
        let count = buffer.len().min(available.len());
        buffer[..count].copy_from_slice(&available[..count]);
        self.position += count;
        Ok(count)
    }
}

impl Seek for ArcCursor {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let position = match from {
            SeekFrom::Start(offset) => offset as i64,
            SeekFrom::Current(offset) => self.position as i64 + offset,
            SeekFrom::End(offset) => self.bytes.len() as i64 + offset,
        };
        if position < 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "posición de audio negativa",
            ));
        }
        self.position = (position as u64).min(self.bytes.len() as u64) as usize;
        Ok(self.position as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WAV PCM 16 bits mono de silencio (0.1 s a 44100 Hz).
    fn silent_wav() -> Vec<u8> {
        let samples = 4410u32;
        let data_size = samples * 2;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_size).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&44100u32.to_le_bytes());
        bytes.extend_from_slice(&(44100u32 * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_size.to_le_bytes());
        bytes.extend(std::iter::repeat_n(0u8, data_size as usize));
        bytes
    }

    fn temp_wav(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("gng_audio_{}_{name}.wav", std::process::id()));
        std::fs::write(&path, silent_wav()).expect("escribir el wav");
        path
    }

    #[test]
    fn ears_sit_at_each_side_of_the_camera_right_vector() {
        let listener = Listener::from_camera(Vec3::new(1.0, 2.0, 3.0), Quat::IDENTITY);
        assert_eq!(listener.position, Vec3::new(1.0, 2.0, 3.0));
        assert!((listener.left_ear - Vec3::new(1.0 - 0.09, 2.0, 3.0)).length() < 1e-5);
        assert!((listener.right_ear - Vec3::new(1.0 + 0.09, 2.0, 3.0)).length() < 1e-5);
        assert!(
            ((listener.right_ear - listener.left_ear).length() - EAR_SEPARATION).abs() < 1e-5,
            "separación exacta entre oídos"
        );
        // Girada 90° en Y, el eje derecho pasa a -Z.
        let turned = Listener::from_camera(
            Vec3::ZERO,
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        );
        assert!(
            (turned.right_ear - Vec3::new(0.0, 0.0, -0.09)).length() < 1e-4,
            "el oído derecho sigue al vector right de la cámara: {:?}",
            turned.right_ear
        );
    }

    #[test]
    fn attenuation_falls_linearly_with_distance() {
        assert!((attenuation(0.0, 25.0) - 1.0).abs() < 1e-6);
        assert!((attenuation(12.5, 25.0) - 0.5).abs() < 1e-6);
        assert_eq!(attenuation(25.0, 25.0), 0.0);
        assert_eq!(attenuation(30.0, 25.0), 0.0);
        assert_eq!(attenuation(1.0, 0.0), 0.0);
    }

    /// Sin hardware: los canales 2D y 3D se crean y se controlan igual; la
    /// caché guarda las muestras una sola vez aunque se pida el sonido dos
    /// veces (y aunque el archivo desaparezca después).
    #[test]
    fn silent_engine_keeps_channels_cache_and_control() {
        let path = temp_wav("cache");
        let mut engine = AudioEngine::silent();
        assert!(!engine.is_available());
        let first = engine.play(&path, 0.8).expect("canal 2D");
        assert!(engine.is_cached(&path), "la muestra queda en RAM");
        let second = engine.play_loop(&path, 0.5).expect("canal 2D en bucle");
        assert_eq!(engine.active_count(), 2);
        assert_eq!(engine.kind_of(first), Some(SoundKind::Flat));
        assert_eq!(engine.kind_of(second), Some(SoundKind::Flat));
        // Segunda reproducción desde caché: sin archivo en disco también.
        std::fs::remove_file(&path).expect("borrar el wav");
        let third = engine.play(&path, 1.0).expect("desde la caché");
        assert_eq!(engine.cached_samples(), 1, "una sola entrada por ruta");
        // Espaciales y de entidad.
        let spatial = engine
            .play_at(&path, Vec3::new(3.0, 0.0, 0.0), SoundOptions::default())
            .expect("canal 3D");
        let followed = engine
            .loop_on(&path, 7, Vec3::ZERO, SoundOptions::default())
            .expect("canal 3D de entidad");
        assert_eq!(engine.kind_of(spatial), Some(SoundKind::Spatial));
        assert_eq!(engine.kind_of(followed), Some(SoundKind::Spatial));
        assert_eq!(engine.active_count(), 5);
        // Control por handle.
        engine.set_volume(first, 0.25);
        assert_eq!(engine.volume_of(first), Some(0.25));
        assert!(engine.stop(second));
        assert!(!engine.stop(second), "ya no existe");
        engine.stop_all();
        assert_eq!(engine.active_count(), 0);
        let _ = third;
    }

    /// La pausa y la reanudación son por handle: solo afectan al canal
    /// pedido y sobreviven a la pausa global del Modo Play.
    #[test]
    fn pause_and_resume_are_per_handle() {
        let path = temp_wav("pause");
        let mut engine = AudioEngine::silent();
        let first = engine.play(&path, 1.0).expect("canal 2D");
        let second = engine.play(&path, 1.0).expect("canal 2D");
        assert_eq!(engine.is_paused(first), Some(false));
        assert!(engine.pause(first));
        assert_eq!(engine.is_paused(first), Some(true));
        assert_eq!(engine.is_paused(second), Some(false), "solo el pedido");
        assert!(engine.resume(first));
        assert_eq!(engine.is_paused(first), Some(false));
        assert!(!engine.pause(999), "handle inexistente");
        assert!(!engine.resume(999), "handle inexistente");
        // La pausa global no borra la individual al reanudar.
        engine.pause(second);
        engine.set_paused(true);
        engine.set_paused(false);
        assert_eq!(engine.is_paused(second), Some(true));
        // Un canal pausado se puede parar y desaparece.
        assert!(engine.stop(second));
        assert_eq!(engine.is_paused(second), None);
        let _ = std::fs::remove_file(&path);
    }

    /// La posición de los sonidos ligados a una entidad se refresca en cada
    /// actualización y el oyente mueve los oídos de los canales 3D.
    #[test]
    fn followed_sounds_track_their_entity_and_listener() {
        let path = temp_wav("follow");
        let mut engine = AudioEngine::silent();
        let _handle = engine.loop_on(&path, 7, Vec3::ZERO, SoundOptions::default());
        let mut positions = HashMap::new();
        positions.insert(7u64, Vec3::new(1.0, 2.0, 3.0));
        engine.update_followed(&positions);
        engine.set_listener(Listener::from_camera(
            Vec3::new(0.0, 0.0, 0.0),
            Quat::IDENTITY,
        ));
        assert_eq!(engine.listener().right_ear, Vec3::new(0.09, 0.0, 0.0));
        let _ = std::fs::remove_file(&path);
    }

    /// El decodificador lee de la caché en RAM (ArcCursor) sin dispositivo
    /// de salida: es la misma ruta que usan los canales reales.
    #[test]
    fn cached_bytes_decode_from_memory() {
        let cursor = ArcCursor::new(Arc::new(silent_wav()));
        let decoder = rodio::Decoder::new(cursor).expect("WAV válido desde RAM");
        assert!(decoder.count() > 0, "el decodificador produce muestras");
    }

    #[test]
    fn a_missing_file_leaves_no_channel() {
        let mut engine = AudioEngine::silent();
        let missing = std::env::temp_dir().join("gng_audio_no_existe.wav");
        assert_eq!(engine.play(&missing, 1.0), None);
        assert_eq!(engine.active_count(), 0);
    }
}
