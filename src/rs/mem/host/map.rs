//! Callback-owned registry for checked allocator/pool serials.
//!
//! Rust adaptation: VMA uses intrusive allocation identities; vk additionally
//! validates non-owning generation tokens. Keys are internal monotonic u64
//! serials and non-null native handles, never consumer-selected strings. Open
//! addressing keeps lookup independent of the number of previously freed
//! serials; no tombstones remain. Keys and values sit in parallel arrays so
//! each probe step scans compact keys without touching values; nonzero keys
//! occupy eight bytes per slot and values avoid Option discriminants.

use super::{AllocError, HostMemory, HostVec};
use std::{
	mem::MaybeUninit,
	num::NonZeroU64,
	ops::Index,
	sync::atomic::{AtomicUsize, Ordering},
};

pub(in crate::mem) trait MapKey: Copy + Eq + 'static {
	type Slot: Copy;
	const EMPTY: Self::Slot;

	fn from_u64(key: u64) -> Option<Self>;

	fn to_u64(self) -> u64;

	fn pack(self) -> Self::Slot;

	fn unpack(slot: Self::Slot) -> Option<Self>;

	fn unpack_ref(slot: &Self::Slot) -> Option<&Self>;
}

impl MapKey for u64 {
	type Slot = Option<u64>;
	const EMPTY: Self::Slot = None;

	#[inline(always)]
	fn from_u64(key: u64) -> Option<Self> {
		Some(key)
	}

	#[inline(always)]
	fn to_u64(self) -> u64 {
		self
	}

	#[inline(always)]
	fn pack(self) -> Self::Slot {
		Some(self)
	}

	#[inline(always)]
	fn unpack(slot: Self::Slot) -> Option<Self> {
		slot
	}

	#[inline(always)]
	fn unpack_ref(slot: &Self::Slot) -> Option<&Self> {
		slot.as_ref()
	}
}

impl MapKey for NonZeroU64 {
	type Slot = Option<NonZeroU64>;
	const EMPTY: Self::Slot = None;

	#[inline(always)]
	fn from_u64(key: u64) -> Option<Self> {
		NonZeroU64::new(key)
	}

	#[inline(always)]
	fn to_u64(self) -> u64 {
		self.get()
	}

	#[inline(always)]
	fn pack(self) -> Self::Slot {
		Some(self)
	}

	#[inline(always)]
	fn unpack(slot: Self::Slot) -> Option<Self> {
		slot
	}

	#[inline(always)]
	fn unpack_ref(slot: &Self::Slot) -> Option<&Self> {
		slot.as_ref()
	}
}

pub(in crate::mem) struct HostMap<'callbacks, V, K: MapKey = u64> {
	keys: HostVec<'callbacks, K::Slot>,
	values: HostVec<'callbacks, MaybeUninit<V>>,
	length: usize,
	// Cached 64 - log2(capacity) shift for Fibonacci hashing; 64 when empty.
	shift: u32,
	// A hint only: every read checks both the slot bounds and complete key.
	// Relaxed atomics preserve shared-read Sync; competing readers may replace
	// the hint, but cannot grant access to a different entry or stale value.
	last_slot: AtomicUsize,
}

impl<V, K: MapKey> Drop for HostMap<'_, V, K> {
	fn drop(&mut self) {
		if !std::mem::needs_drop::<V>() || self.length == 0 {
			return;
		}
		for slot in 0..self.keys.len() {
			if K::unpack(self.keys[slot]).is_some() {
				self.keys[slot] = K::EMPTY;
				// SAFETY: every occupied key slot owns an initialized value in `self.values[slot]`.
				unsafe { self.values[slot].assume_init_drop() };
			}
		}
		self.length = 0;
	}
}

// Fibonacci hashing: one odd-constant multiply, keeping the top log2(capacity)
// product bits. Those bits depend on every key bit, which spreads sequential
// serials and aligned native handles across the table. This is private
// registry indexing, not a hash for adversarial public keys or crypto.
#[inline(always)]
fn slot_index(key: u64, shift: u32) -> usize {
	(key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> shift) as usize
}

#[cfg(test)]
#[inline]
fn index(key: u64, mask: usize) -> usize {
	let product = key.wrapping_mul(0x9e37_79b9_7f4a_7c15);
	let bits = usize::BITS - mask.leading_zeros();
	(product.checked_shr(64 - bits).unwrap_or(0) as usize) & mask
}

impl<'callbacks, V> HostMap<'callbacks, V, u64> {
	pub fn new(host: HostMemory<'callbacks>) -> Self {
		Self::new_with_key(host)
	}
}

impl<'callbacks, V> HostMap<'callbacks, V, NonZeroU64> {
	pub fn new_nonzero(host: HostMemory<'callbacks>) -> Self {
		Self::new_with_key(host)
	}
}

impl<'callbacks, V, K: MapKey> HostMap<'callbacks, V, K> {
	fn new_with_key(host: HostMemory<'callbacks>) -> Self {
		Self {
			keys: HostVec::new(host),
			values: HostVec::new(host),
			length: 0,
			shift: 64,
			last_slot: AtomicUsize::new(usize::MAX),
		}
	}

	#[cfg(test)]
	pub fn capacity(&self) -> usize {
		self.keys.len() - self.keys.len() / 4
	}

	#[inline(always)]
	pub fn len(&self) -> usize {
		self.length
	}

	#[inline(always)]
	pub fn is_empty(&self) -> bool {
		self.length == 0
	}

	#[inline(always)]
	pub fn try_reserve(&mut self, additional: usize) -> Result<(), AllocError> {
		let required = self
			.length
			.checked_add(additional)
			.ok_or(AllocError::HostAllocationFailed)?;
		let capacity = self.keys.len();
		if required <= capacity - capacity / 4 {
			return Ok(());
		}
		self.grow(required)
	}

	#[cold]
	#[inline(never)]
	fn grow(&mut self, required: usize) -> Result<(), AllocError> {
		let mut capacity = self.keys.len().max(8);
		while required > capacity - capacity / 4 {
			capacity = capacity
				.checked_mul(2)
				.ok_or(AllocError::HostAllocationFailed)?;
		}
		let mut keys = HostVec::new(self.keys.host_memory());
		let mut values = HostVec::new(self.values.host_memory());
		keys.try_reserve_exact(capacity)?;
		values.try_reserve_exact(capacity)?;
		keys.resize_reserved(capacity, K::EMPTY);
		values.resize_uninit_reserved(capacity);
		// All fallible work precedes movement. No hashing/user callback or
		// allocation occurs while entries move into the new registry.
		let mask = capacity - 1;
		let shift = 64 - capacity.trailing_zeros();
		for slot_old in 0..self.keys.len() {
			let entry_slot = std::mem::replace(&mut self.keys[slot_old], K::EMPTY);
			let Some(key) = K::unpack(entry_slot) else {
				continue;
			};
			// SAFETY: occupied source slot holds one initialized value; key slot was cleared above.
			let value = unsafe { self.values[slot_old].assume_init_read() };
			let mut slot = slot_index(key.to_u64(), shift);
			while K::unpack(keys[slot]).is_some() {
				slot = (slot + 1) & mask;
			}
			keys[slot] = entry_slot;
			values[slot].write(value);
		}
		self.keys = keys;
		self.values = values;
		self.shift = shift;
		*self.last_slot.get_mut() = usize::MAX;
		Ok(())
	}

	// Merge only after the owner reserved the complete destination capacity.
	// No allocation, user code or fallible work occurs while values move.
	pub fn append_reserved(&mut self, other: &mut Self) {
		for slot in 0..other.keys.len() {
			let entry_slot = std::mem::replace(&mut other.keys[slot], K::EMPTY);
			if let Some(key) = K::unpack(entry_slot) {
				// SAFETY: occupied source slot holds one initialized value; key slot was cleared above.
				let value = unsafe { other.values[slot].assume_init_read() };
				self.insert_reserved(key.to_u64(), value);
			}
		}
		other.length = 0;
		*other.last_slot.get_mut() = usize::MAX;
	}

	#[cfg(test)]
	pub fn extract_if_reserved(&mut self, target: &mut Self, mut selected: impl FnMut(&V) -> bool) {
		self.extract_to_reserved(
			|value| selected(value).then_some(0),
			|_, key, value| {
				target.insert_reserved(key, value);
			},
		);
	}

	pub fn extract_to_reserved(
		&mut self,
		mut selected: impl FnMut(&V) -> Option<usize>,
		mut accept: impl FnMut(usize, u64, V),
	) {
		let mut slot = 0;
		while slot < self.keys.len() {
			if let Some(key) = K::unpack(self.keys[slot]) {
				// SAFETY: occupied key slot holds one initialized value.
				let target = selected(unsafe { self.values[slot].assume_init_ref() });
				if let Some(target) = target {
					let value = self.remove_at(slot);
					accept(target, key.to_u64(), value);
					continue;
				}
			}
			slot += 1;
		}
	}

	#[inline]
	pub fn find_slot(&self, key: u64) -> Option<usize> {
		let key = K::from_u64(key)?;
		let cached = self.last_slot.load(Ordering::Relaxed);
		if let Some(&slot_key) = self.keys.get(cached)
			&& K::unpack(slot_key) == Some(key)
		{
			return Some(cached);
		}
		if self.keys.is_empty() {
			return None;
		}
		let mask = self.keys.len() - 1;
		let mut slot = slot_index(key.to_u64(), self.shift);
		loop {
			let entry = K::unpack(self.keys[slot])?;
			if entry == key {
				self.last_slot.store(slot, Ordering::Relaxed);
				return Some(slot);
			}
			slot = (slot + 1) & mask;
		}
	}

	#[inline(always)]
	pub fn get_slot(&self, slot: usize) -> &V {
		debug_assert!(K::unpack(self.keys[slot]).is_some());
		// SAFETY: caller passes an occupied slot returned by `find_slot` or `insert_new_reserved_slot`
		// with no intervening mutation of this map.
		unsafe { self.values[slot].assume_init_ref() }
	}

	#[inline(always)]
	pub fn get_slot_mut(&mut self, slot: usize) -> &mut V {
		debug_assert!(K::unpack(self.keys[slot]).is_some());
		// SAFETY: caller passes an occupied slot returned by `find_slot` or `insert_new_reserved_slot`
		// with no intervening mutation of this map.
		unsafe { self.values[slot].assume_init_mut() }
	}

	#[inline]
	pub fn get(&self, key: &u64) -> Option<&V> {
		self.find_slot(*key).map(|slot| self.get_slot(slot))
	}

	#[inline]
	pub fn get_mut(&mut self, key: &u64) -> Option<&mut V> {
		self.find_slot(*key).map(|slot| self.get_slot_mut(slot))
	}

	#[inline(always)]
	pub fn insert_new_reserved_slot(&mut self, key: u64, value: impl FnOnce() -> V) -> usize {
		let key = K::from_u64(key).expect("nonzero registry key");
		let capacity = self.keys.len();
		assert!(
			self.length < capacity - capacity / 4,
			"registry insertion requires reserved capacity"
		);
		let mask = capacity - 1;
		let mut slot = slot_index(key.to_u64(), self.shift);
		while let Some(entry) = K::unpack(self.keys[slot]) {
			assert!(entry != key, "registry insertion requires a fresh key");
			slot = (slot + 1) & mask;
		}
		// A panicking builder leaves keys, values and length unchanged.
		self.values[slot].write(value());
		self.keys[slot] = key.pack();
		*self.last_slot.get_mut() = slot;
		self.length += 1;
		slot
	}

	#[cfg(test)]
	#[inline(always)]
	pub fn insert_new_reserved_with(&mut self, key: u64, value: impl FnOnce() -> V) {
		self.insert_new_reserved_slot(key, value);
	}

	/// Return the value for `key`, inserting `value()` with one probe when it is
	/// absent. Capacity for a new key must already be reserved.
	pub fn get_or_insert_reserved_with(&mut self, key: u64, value: impl FnOnce() -> V) -> &mut V {
		let key = K::from_u64(key).expect("nonzero registry key");
		let capacity = self.keys.len();
		assert!(
			capacity != 0,
			"registry insertion requires reserved capacity"
		);
		let mask = capacity - 1;
		let mut slot = slot_index(key.to_u64(), self.shift);
		loop {
			match K::unpack(self.keys[slot]) {
				Some(entry) if entry == key => break,
				None => {
					assert!(
						self.length < capacity - capacity / 4,
						"registry insertion requires reserved capacity"
					);
					self.values[slot].write(value());
					self.keys[slot] = key.pack();
					self.length += 1;
					break;
				}
				Some(_) => slot = (slot + 1) & mask,
			}
		}
		*self.last_slot.get_mut() = slot;
		// SAFETY: `slot` is occupied either before or by the insertion above.
		unsafe { self.values[slot].assume_init_mut() }
	}

	/// Insert `value` only when `key` is absent, with one probe. Returns whether
	/// it was inserted; an existing entry is left unchanged. Capacity for a new
	/// key must already be reserved.
	#[inline]
	pub fn insert_absent_reserved(&mut self, key: u64, value: V) -> bool {
		let key = K::from_u64(key).expect("nonzero registry key");
		let capacity = self.keys.len();
		assert!(
			capacity != 0,
			"registry insertion requires reserved capacity"
		);
		let mask = capacity - 1;
		let mut slot = slot_index(key.to_u64(), self.shift);
		loop {
			match K::unpack(self.keys[slot]) {
				Some(entry) if entry == key => return false,
				Some(_) => slot = (slot + 1) & mask,
				None => {
					assert!(
						self.length < capacity - capacity / 4,
						"registry insertion requires reserved capacity"
					);
					self.values[slot].write(value);
					self.keys[slot] = key.pack();
					*self.last_slot.get_mut() = slot;
					self.length += 1;
					return true;
				}
			}
		}
	}

	pub fn insert_reserved(&mut self, key: u64, value: V) -> Option<V> {
		let key = K::from_u64(key).expect("nonzero registry key");
		let capacity = self.keys.len();
		assert!(
			capacity != 0,
			"registry insertion requires reserved capacity"
		);
		let mask = capacity - 1;
		let mut slot = slot_index(key.to_u64(), self.shift);
		loop {
			match K::unpack(self.keys[slot]) {
				Some(entry) if entry == key => {
					*self.last_slot.get_mut() = slot;
					// SAFETY: occupied key slot holds one initialized value.
					return Some(std::mem::replace(
						unsafe { self.values[slot].assume_init_mut() },
						value,
					));
				}
				None => {
					assert!(
						self.length < capacity - capacity / 4,
						"registry insertion requires reserved capacity"
					);
					self.values[slot].write(value);
					self.keys[slot] = key.pack();
					*self.last_slot.get_mut() = slot;
					self.length += 1;
					return None;
				}
				Some(_) => slot = (slot + 1) & mask,
			}
		}
	}

	pub fn remove(&mut self, key: &u64) -> Option<V> {
		let hole = self.find_slot(*key)?;
		Some(self.remove_at(hole))
	}

	// Association retirement changes one plane and conditionally drops the key.
	// Retain its already-found slot rather than hashing/probing it a second time.
	#[inline]
	pub fn remove_if(&mut self, key: &u64, remove: impl FnOnce(&mut V) -> bool) -> Option<V> {
		let hole = self.find_slot(*key)?;
		// SAFETY: `hole` was returned by `find_slot` and is occupied.
		if !remove(unsafe { self.values[hole].assume_init_mut() }) {
			return None;
		}
		Some(self.remove_at(hole))
	}

	#[inline]
	fn remove_at(&mut self, hole: usize) -> V {
		self.keys[hole] = K::EMPTY;
		// SAFETY: caller guarantees `hole` was occupied; key slot was cleared above.
		let value = unsafe { self.values[hole].assume_init_read() };
		self.close_hole(hole);
		value
	}

	/// Remove and drop an occupied slot without re-hashing or probing.
	#[inline]
	pub fn discard_at(&mut self, hole: usize) {
		debug_assert!(K::unpack(self.keys[hole]).is_some());
		self.keys[hole] = K::EMPTY;
		// SAFETY: caller guarantees `hole` was occupied; key slot was cleared above.
		unsafe { self.values[hole].assume_init_drop() };
		self.close_hole(hole);
	}

	/// Remove and drop an entry in its bucket, without moving the value out.
	/// Returns whether `key` was present.
	#[cfg(test)]
	#[inline]
	pub fn discard(&mut self, key: &u64) -> bool {
		let Some(hole) = self.find_slot(*key) else {
			return false;
		};
		self.discard_at(hole);
		true
	}

	// Backward-shift deletion after the caller vacated `hole`: no tombstones.
	#[inline]
	fn close_hole(&mut self, mut hole: usize) {
		self.length -= 1;
		let mask = self.keys.len() - 1;
		let shift = self.shift;
		let mut current = (hole + 1) & mask;
		loop {
			let entry_slot = self.keys[current];
			let Some(entry) = K::unpack(entry_slot) else {
				break;
			};
			let home = slot_index(entry.to_u64(), shift);
			if (current.wrapping_sub(home) & mask) > (hole.wrapping_sub(home) & mask) {
				self.keys[hole] = entry_slot;
				self.keys[current] = K::EMPTY;
				// SAFETY: `current` was occupied and `hole` was empty; key ownership moves with value.
				unsafe {
					let value = self.values[current].assume_init_read();
					self.values[hole].write(value);
				}
				hole = current;
			}
			current = (current + 1) & mask;
		}
	}

	pub fn iter(&self) -> Iter<'_, V, K> {
		Iter {
			keys: self.keys.iter(),
			values: self.values.iter(),
		}
	}

	pub fn values(&self) -> impl Iterator<Item = &V> {
		self.iter().map(|(_, value)| value)
	}
}

pub(in crate::mem) struct Iter<'borrow, V, K: MapKey = u64> {
	keys: std::slice::Iter<'borrow, K::Slot>,
	values: std::slice::Iter<'borrow, MaybeUninit<V>>,
}

impl<'borrow, V, K: MapKey> Iterator for Iter<'borrow, V, K> {
	type Item = (&'borrow K, &'borrow V);

	fn next(&mut self) -> Option<Self::Item> {
		for key in self.keys.by_ref() {
			let value = self.values.next().expect("registry key/value parity");
			if let Some(key) = K::unpack_ref(key) {
				// SAFETY: occupied key slot holds one initialized value.
				return Some((key, unsafe { value.assume_init_ref() }));
			}
		}
		None
	}
}

impl<'borrow, V, K: MapKey> IntoIterator for &'borrow HostMap<'_, V, K> {
	type Item = (&'borrow K, &'borrow V);
	type IntoIter = Iter<'borrow, V, K>;

	fn into_iter(self) -> Self::IntoIter {
		self.iter()
	}
}

impl<V, K: MapKey> Index<&u64> for HostMap<'_, V, K> {
	type Output = V;

	#[inline]
	fn index(&self, key: &u64) -> &V {
		self.get(key).expect("validated allocator registry key")
	}
}

#[cfg(test)]
#[path = "../../../../test/rs/mem/host/test_map.rs"]
mod tests;
