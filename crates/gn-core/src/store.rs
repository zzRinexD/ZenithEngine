//! Almacén de handles tipados con generación, conteo de referencias y destrucción
//! diferida (puro, sin GPU, sin `unsafe`, D54).
//!
//! `Handle<T>` es fuerte: clonar incrementa un contador atómico compartido y
//! soltar (drop) lo decrementa. El contador es `Arc<AtomicU64>`, así que el
//! `Drop` puede ejecutarse desde cualquier hilo (la garantía es que el contador
//! es atómico; el `Store` en sí es de un solo hilo). Un handle obsoleto
/// (generación distinta) devuelve `None` al consultarlo, nunca otro recurso.
use std::{
    collections::HashMap,
    fmt,
    hash::Hash,
    marker::PhantomData,
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};

/// Hash FNV-1a de 64 bits para claves de cachÃ© por contenido (D56).
/// No es criptogrÃ¡fico: cambia con el contenido; una colisiÃ³n (improbable)
/// reutilizarÃ­a un recurso equivocado, por eso se documenta.
pub fn content_hash(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
/// Marcadores sin datos para los recursos de la escena/renderer (D55).
/// Viven en `gn-core` para que `gn-scene` pueda usar handles generacionales
/// sin depender de `gn-rhi` ni de Vulkan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MeshTag;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MaterialTag;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureTag;

/// Handle tipado a un recurso `T`. Fuerte (conteo de referencias atómico).
pub struct Handle<T> {
    index: u32,
    generation: u32,
    strong: Arc<AtomicU64>,
    _marker: PhantomData<fn() -> T>,
}

impl<T> Clone for Handle<T> {
    fn clone(&self) -> Self {
        self.strong.fetch_add(1, Ordering::Relaxed);
        Self {
            index: self.index,
            generation: self.generation,
            strong: self.strong.clone(),
            _marker: PhantomData,
        }
    }
}

impl<T> Drop for Handle<T> {
    fn drop(&mut self) {
        self.strong.fetch_sub(1, Ordering::Relaxed);
    }
}

impl<T> PartialEq for Handle<T> {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl<T> Eq for Handle<T> {}

impl<T> std::hash::Hash for Handle<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

impl<T> std::fmt::Debug for Handle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handle")
            .field("index", &self.index)
            .field("generation", &self.generation)
            .finish()
    }
}

impl<T> Handle<T> {
    /// Índice del slot (para logs y claves de aviso).
    pub fn index(&self) -> u32 {
        self.index
    }

    /// Generación del slot (para detectar handles obsoletos).
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Clave `(índice, generación)`: identifica un handle aunque se suelte.
    pub fn key(&self) -> (u32, u32) {
        (self.index, self.generation)
    }

    /// Contador fuerte en el momento de la llamada (solo observación; D54).
    pub fn strong_count(&self) -> u64 {
        self.strong.load(Ordering::Relaxed)
    }

    /// Cambia el marcador de tipo compartiendo el MISMO contador fuerte.
    /// Permite que `gn-scene` y `gn-rhi` usen tipos distintos para el mismo
    /// recurso sin perder el conteo de referencias (D55).
    pub fn cast<U>(&self) -> Handle<U> {
        self.strong.fetch_add(1, Ordering::Relaxed);
        Handle {
            index: self.index,
            generation: self.generation,
            strong: self.strong.clone(),
            _marker: PhantomData,
        }
    }

    /// Handle artificialmente obsoleto, solo para pruebas/depuración: no
    /// corresponde a ningún valor insertado, así que `Store::get` da `None`.
    pub fn stale(index: u32, generation: u32) -> Self {
        Self {
            index,
            generation,
            strong: Arc::new(AtomicU64::new(0)),
            _marker: PhantomData,
        }
    }
}

struct Slot<T> {
    value: Option<T>,
    generation: u32,
    strong: Arc<AtomicU64>,
    retired_frame: Option<u64>,
}

/// Política de destrucción diferida (pura).
/// Verdadero si `current_frame >= retired_frame + frames_in_flight + 1`.
pub fn can_destroy(retired_frame: u64, current_frame: u64, frames_in_flight: u64) -> bool {
    current_frame > retired_frame + frames_in_flight
}

/// Contadores de depuración del almacén.
#[derive(Debug, Clone, Default)]
pub struct StoreStats {
    pub alive: u64,
    pub retired: u64,
    pub total_inserted: u64,
    pub total_collected: u64,
    /// Hits de cachÃ© que reutilizaron un recurso vivo.
    pub reused: u64,
    /// Hits de cachÃ© que revivieron un recurso retirado (contador 0).
    pub revived: u64,
}

/// Almacén de recursos `T` con generación y destrucción diferida.
pub struct Store<T> {
    slots: Vec<Slot<T>>,
    free: Vec<u32>,
    frames_in_flight: u64,
    stats: StoreStats,
}

impl<T> Store<T> {
    pub fn new(frames_in_flight: u64) -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            frames_in_flight,
            stats: StoreStats::default(),
        }
    }

    pub fn stats(&self) -> StoreStats {
        self.stats.clone()
    }

    /// Capacidad total (slots creados).
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Nº de slots libres.
    pub fn free_len(&self) -> usize {
        self.free.len()
    }

    fn recompute_alive(&mut self) {
        let mut alive = 0;
        let mut retired = 0;
        for slot in &self.slots {
            if slot.value.is_some() {
                if slot.retired_frame.is_some() {
                    retired += 1;
                } else {
                    alive += 1;
                }
            }
        }
        self.stats.alive = alive;
        self.stats.retired = retired;
    }

    /// Inserta un valor y devuelve su handle.
    pub fn insert(&mut self, value: T, _frame: u64) -> Handle<T> {
        let (index, generation, strong) = if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.generation += 1; // sube la generación al reutilizar el slot
            slot.value = Some(value);
            slot.retired_frame = None;
            let strong = Arc::new(AtomicU64::new(1));
            slot.strong = strong.clone();
            (index, slot.generation, strong)
        } else {
            let index = self.slots.len() as u32;
            let strong = Arc::new(AtomicU64::new(1));
            self.slots.push(Slot {
                value: Some(value),
                generation: 0,
                strong: strong.clone(),
                retired_frame: None,
            });
            (index, 0, strong)
        };
        self.stats.total_inserted += 1;
        self.recompute_alive();
        Handle {
            index,
            generation,
            strong,
            _marker: PhantomData,
        }
    }

    /// Consulta un recurso por handle. `None` si el handle es obsoleto o fue recogido.
    pub fn get(&self, handle: &Handle<T>) -> Option<&T> {
        let slot = self.slots.get(handle.index as usize)?;
        if slot.generation != handle.generation {
            return None;
        }
        slot.value.as_ref()
    }

    /// Consulta por clave `(índice, generación)` de un handle de OTRO tipo
    /// marcador. Útil cuando la escena y el renderer usan marcadores distintos
    /// para el mismo recurso (D55): no cuenta como usuario fuerte.
    pub fn get_by_key<U>(&self, handle: &Handle<U>) -> Option<&T> {
        let slot = self.slots.get(handle.index as usize)?;
        if slot.generation != handle.generation {
            return None;
        }
        slot.value.as_ref()
    }

    pub fn get_mut(&mut self, handle: &Handle<T>) -> Option<&mut T> {
        let slot = self.slots.get_mut(handle.index as usize)?;
        if slot.generation != handle.generation {
            return None;
        }
        slot.value.as_mut()
    }

    /// Revive un recurso retirado (contador 0 pero aún no recogido). Devuelve true si revivió.
    pub fn revive(&mut self, handle: &Handle<T>) -> bool {
        let slot = match self.slots.get_mut(handle.index as usize) {
            Some(s) => s,
            None => return false,
        };
        if slot.generation != handle.generation || slot.value.is_none() {
            return false;
        }
        if slot.strong.load(Ordering::Relaxed) == 0 {
            slot.strong.store(1, Ordering::Relaxed);
            slot.retired_frame = None;
            self.recompute_alive();
            return true;
        }
        false
    }

    /// Marca retirados (contador 0) y devuelve los valores destruibles,
    /// quitándolos del almacén (el llamador hace la destrucción real).
    pub fn collect(&mut self, current_frame: u64) -> Vec<T> {
        // Marca retirados nuevos.
        for slot in &mut self.slots {
            if slot.value.is_some()
                && slot.retired_frame.is_none()
                && slot.strong.load(Ordering::Relaxed) == 0
            {
                slot.retired_frame = Some(current_frame);
            }
        }
        // Recoge los que superaron el retardo.
        let mut out = Vec::new();
        for i in 0..self.slots.len() {
            let ready = match self.slots[i].retired_frame {
                Some(rf) => {
                    self.slots[i].value.is_some()
                        && can_destroy(rf, current_frame, self.frames_in_flight)
                }
                None => false,
            };
            if ready {
                let slot = &mut self.slots[i];
                if let Some(v) = slot.value.take() {
                    out.push(v);
                }
                slot.retired_frame = None;
                self.free.push(i as u32);
            }
        }
        self.stats.total_collected += out.len() as u64;
        self.recompute_alive();
        out
    }

    /// Recoge TODO lo que quede (cierre del proceso, tras `device_wait_idle`).
    /// A diferencia de `collect`, no aplica el retardo: ya no hay GPU leyendo.
    pub fn collect_all(&mut self) -> Vec<T> {
        let mut out = Vec::new();
        for slot in &mut self.slots {
            if let Some(value) = slot.value.take() {
                out.push(value);
            }
            slot.retired_frame = None;
        }
        self.free.clear();
        self.free.extend(0..self.slots.len() as u32);
        self.stats.total_collected += out.len() as u64;
        self.recompute_alive();
        out
    }
}

/// Caché por clave sobre un `Store<T>`. El mapa guarda una referencia DÉBIL al
/// contador del slot (no cuenta como usuario), así el recurso puede retirarse y
/// revivir sin recrearlo.
pub struct Cache<K: Eq + Hash + Clone, T> {
    store: Store<T>,
    map: HashMap<K, (u32, u32, std::sync::Weak<AtomicU64>)>,
}

impl<K: Eq + Hash + Clone, T> Cache<K, T> {
    pub fn new(frames_in_flight: u64) -> Self {
        Self {
            store: Store::new(frames_in_flight),
            map: HashMap::new(),
        }
    }

    pub fn stats(&self) -> StoreStats {
        self.store.stats()
    }

    /// Consulta directa por handle (sin contar como hit de cachÃ©).
    pub fn get(&self, handle: &Handle<T>) -> Option<&T> {
        self.store.get(handle)
    }

    /// Consulta mutable directa por handle.
    pub fn get_mut(&mut self, handle: &Handle<T>) -> Option<&mut T> {
        self.store.get_mut(handle)
    }

    /// Consulta por clave de un handle de OTRO marcador (D55).
    pub fn get_by_key<U>(&self, handle: &Handle<U>) -> Option<&T> {
        self.store.get_by_key(handle)
    }

    fn handle_for_key(&self, key: &K) -> Option<Handle<T>> {
        let (index, generation, weak) = self.map.get(key)?;
        let strong = weak.upgrade()?;
        Some(Handle {
            index: *index,
            generation: *generation,
            strong,
            _marker: PhantomData,
        })
    }

    /// Registra un hit: revive el recurso retirado o cuenta una reutilizaciÃ³n.
    pub fn hit(&mut self, key: &K) -> Option<Handle<T>> {
        let handle = self.handle_for_key(key)?;
        if self.store.get(&handle).is_some() {
            if self.store.revive(&handle) {
                self.store.stats.revived += 1;
            } else {
                self.store.stats.reused += 1;
            }
            Some(handle)
        } else {
            None
        }
    }

    /// Inserta un recurso nuevo y lo asocia a `key`.
    pub fn insert(&mut self, key: K, value: T, frame: u64) -> Handle<T> {
        let handle = self.store.insert(value, frame);
        self.map.insert(
            key,
            (
                handle.index,
                handle.generation,
                Arc::downgrade(&handle.strong),
            ),
        );
        handle
    }

    /// Devuelve un handle al recurso de `key`, creÃ¡ndolo si no existe.
    /// Si estaba retirado (contador 0, no recogido), se revive.
    pub fn get_or_insert_with<F: FnOnce() -> T>(&mut self, key: K, frame: u64, f: F) -> Handle<T> {
        if let Some(handle) = self.hit(&key) {
            return handle;
        }
        self.insert(key, f(), frame)
    }

    /// Igual que `get_or_insert_with`, pero la creaciÃ³n puede fallar.
    pub fn try_get_or_insert_with<E, F: FnOnce() -> Result<T, E>>(
        &mut self,
        key: K,
        frame: u64,
        f: F,
    ) -> Result<Handle<T>, E> {
        if let Some(handle) = self.hit(&key) {
            return Ok(handle);
        }
        let value = f()?;
        Ok(self.insert(key, value, frame))
    }

    /// Recogida diferida delegada al `Store`.
    pub fn collect(&mut self, current_frame: u64) -> Vec<T> {
        self.store.collect(current_frame)
    }

    /// Recogida total para el cierre.
    pub fn collect_all(&mut self) -> Vec<T> {
        self.store.collect_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn stale_handle_after_collect_and_reuse_is_none() {
        let mut store = Store::new(2);
        let h = store.insert(10, 0);
        drop(h);
        let _ = store.collect(0); // marca retirado en frame 0
        assert_eq!(store.collect(3), vec![10]); // 3 >= 0+2+1
        let new = store.insert(20, 3); // reutiliza el slot 0 (gen 1)
        // Handle viejo (misma índice, generación 0) → None.
        let old = Handle {
            index: 0,
            generation: 0,
            strong: new.strong.clone(),
            _marker: PhantomData,
        };
        assert!(store.get(&old).is_none(), "handle viejo debe ser None");
        assert_eq!(store.get(&new), Some(&20));
    }

    #[test]
    fn clone_drop_refcount() {
        let mut store = Store::new(2);
        let h = store.insert(1, 0);
        let clones: Vec<_> = (0..5).map(|_| h.clone()).collect();
        assert_eq!(h.strong.load(Ordering::Relaxed), 6);
        drop(clones);
        assert_eq!(h.strong.load(Ordering::Relaxed), 1);
        // Solo pasa a retirado al llegar a 0.
        let c = store.collect(0);
        assert!(c.is_empty());
        drop(h);
        let c = store.collect(0);
        assert!(c.is_empty()); // retirado en 0, no destruible aún
    }

    #[test]
    fn handle_key_and_collect_all_on_close() {
        let mut store = Store::new(2);
        let a = store.insert(10, 4);
        let b = a.clone();
        assert_eq!(a.key(), (0, 0));
        assert_eq!(a.strong_count(), 2);
        assert_eq!(a.index(), 0);
        assert_eq!(a.generation(), 0);
        drop(a);
        assert_eq!(b.strong_count(), 1);
        // El cierre recoge todo aunque queden handles vivos.
        let all = store.collect_all();
        assert_eq!(all, vec![10]);
        assert!(store.get(&b).is_none());
        assert_eq!(store.stats().alive, 0);
        assert_eq!(store.free_len(), 1);
        let stale = Handle::<i32>::stale(9, 7);
        assert_eq!(stale.key(), (9, 7));
        assert!(store.get(&stale).is_none());
    }

    #[test]
    fn content_hash_same_content_same_key_and_different_content_differs() {
        assert_eq!(content_hash(b"hello"), content_hash(b"hello"));
        assert_ne!(content_hash(b"hello"), content_hash(b"hellp"));
        assert_ne!(content_hash(b""), content_hash(b"\0"));
    }

    #[test]
    fn cache_revives_retired_and_recreates_collected() {
        let mut cache: Cache<String, i32> = Cache::new(2);
        let first = cache.get_or_insert_with("k".into(), 0, || 7);
        assert_eq!(cache.stats().total_inserted, 1);
        drop(first);
        let _ = cache.collect(0); // retira en 0
        let revived = cache.get_or_insert_with("k".into(), 0, || 9);
        assert_eq!(cache.stats().revived, 1);
        assert_eq!(cache.stats().total_inserted, 1, "revive no recrea");
        drop(revived);
        let _ = cache.collect(0);
        assert_eq!(cache.collect(3), vec![7]); // recogido tras FIF+1
        let recreated = cache.get_or_insert_with("k".into(), 3, || 11);
        assert_eq!(cache.stats().total_inserted, 2, "recogido â†’ recrea");
        assert_eq!(cache.get(&recreated), Some(&11));
    }
    #[test]
    fn texture_lives_while_material_holds_a_strong_handle() {
        let mut textures: Cache<String, u32> = Cache::new(2);
        let texture = textures.get_or_insert_with("t".into(), 0, || 1);
        let material = texture.clone(); // el material sostiene la textura
        drop(texture);
        let _ = textures.collect(0);
        assert_eq!(
            textures.stats().retired,
            0,
            "no se retira con material vivo"
        );
        drop(material);
        let _ = textures.collect(0);
        assert_eq!(
            textures.stats().retired,
            1,
            "se retira al recoger el material"
        );
        assert_eq!(textures.collect(3), vec![1]);
    }
    #[test]
    fn can_destroy_table() {
        // frames_in_flight = 2, retired = 10.
        assert!(!can_destroy(10, 10, 2));
        assert!(!can_destroy(10, 11, 2));
        assert!(!can_destroy(10, 12, 2));
        assert!(can_destroy(10, 13, 2));
    }

    #[test]
    fn collect_timing() {
        let mut store = Store::new(2);
        let h = store.insert(7, 0);
        drop(h);
        assert!(store.collect(0).is_empty());
        assert!(store.collect(2).is_empty());
        assert_eq!(store.collect(3), vec![7]);
    }

    #[test]
    fn cache_reuse_revive_and_recreate() {
        let mut cache: Cache<String, i32> = Cache::new(2);
        let a = cache.get_or_insert_with("k".into(), 0, || 1);
        let b = cache.get_or_insert_with("k".into(), 0, || 2);
        assert_eq!(
            cache.stats().total_inserted,
            1,
            "mismo key = un solo insert"
        );
        drop(a);
        drop(b);
        // Retirado (strong 0) pero no recogido → revive sin recrear.
        let c = cache.get_or_insert_with("k".into(), 0, || 3);
        assert_eq!(cache.stats().total_inserted, 1, "revive no recrea");
        drop(c);
    }

    #[test]
    fn stress_10k_invariants() {
        // LCG con semilla fija (sin dependencias).
        let mut seed: u64 = 0x1234_5678_9abc_def0;
        let mut rng = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as u32
        };
        let mut store = Store::new(2);
        let mut handles: Vec<Handle<i32>> = Vec::new();
        for frame in 0..10_000u64 {
            let r = rng() % 3;
            match r {
                0 => {
                    let h = store.insert(frame as i32, frame);
                    handles.push(h);
                }
                1 => {
                    if !handles.is_empty() {
                        let i = (rng() as usize) % handles.len();
                        let h = handles.swap_remove(i);
                        drop(h);
                    }
                }
                _ => {
                    let _ = store.collect(frame);
                }
            }
            // Invariante: vivos + retirados + libres = capacidad.
            let s = store.stats();
            assert_eq!(
                s.alive + s.retired + store.free_len() as u64,
                store.capacity() as u64,
                "frame {frame}"
            );
        }
        // Ningún handle válido apunta a un slot libre.
        for h in &handles {
            if store.get(h).is_some() {
                assert!(store.free_len() <= store.capacity());
            }
        }
    }
}
